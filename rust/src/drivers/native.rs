//! Native OS drivers ported from `drivers/linux.ts`, `drivers/windows.ts`,
//! and `drivers/macos.ts`. They shell out to the same platform tools as the
//! TypeScript originals (bluetoothctl/pactl, powershell.exe, blueutil/
//! system_profiler/swift) so behavior — including failure modes — matches.

use super::{
    adapter_info, btctl_battery, btctl_rssi, btctl_uuids, btctl_value, btctl_yes, btctl_yes_no,
    find_mac, helper_script_path, infer_category_linux, infer_category_macos, infer_category_windows,
    is_audio_category, run_command, spawn_detached, upsert_device, BluetoothDriver, PhaseCallback,
};
use crate::domain::{
    audio_state, clamp, codec_spec, effective_codec_params, estimate_distance_meters, is_valid_mac,
    js_round, lookup_vendor, normalize_mac, now_ms, proximity_state, stable_angle, DeviceExt,
};
use crate::json::Json;
use std::process::Child;
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn push_note(notes: &mut Vec<String>, message: &str) {
    // The TS drivers push unconditionally (repeated failures spam the notes
    // list); dedupe so the diagnostics panel stays readable.
    if !notes.iter().any(|n| n == message) {
        notes.push(message.to_string());
    }
}

fn fresh_audio(supports_audio: bool, codec: &str, supported: &[&str]) -> Json {
    let spec = codec_spec(codec);
    audio_state(
        supports_audio,
        80.0,
        "stereo",
        codec,
        supported,
        spec.base_latency_ms,
        spec.base_latency_ms,
        0.0,
    )
}

fn existing_audio(dev: &Json) -> Option<Json> {
    dev.get("audio").cloned()
}

fn existing_proximity(dev: &Json) -> Option<Json> {
    dev.get("proximity").cloned()
}

fn existing_telemetry_plus(dev: Option<&Json>, sample: Json) -> Json {
    let mut telemetry: Vec<Json> = dev
        .and_then(|d| d.get("telemetry"))
        .and_then(|t| t.as_arr())
        .cloned()
        .unwrap_or_default();
    telemetry.push(sample);
    let len = telemetry.len();
    if len > 40 {
        telemetry.drain(..len - 40);
    }
    Json::Arr(telemetry)
}

// ---------------------------------------------------------------------------
// Linux — BlueZ (bluetoothctl) + PipeWire/PulseAudio (pactl)
// ---------------------------------------------------------------------------

struct LinuxState {
    devices: Vec<Json>,
    discovering: bool,
    powered: bool,
    hardware_detected: bool,
    audio_backend: String,
    adapter_address: String,
    adapter_name: String,
    combine_module_id: Option<String>,
    last_combined_key: String,
    notes: Vec<String>,
    scan_generation: u64,
    /// TTL cache for `bluetoothctl info` output (mac -> (fetchedMs, stdout)),
    /// so fast watchdog ticks don't respawn a process per device per tick.
    inspect_cache: std::collections::HashMap<String, (i64, String)>,
}

pub struct LinuxDriver {
    state: Arc<Mutex<LinuxState>>,
    scan_child: Arc<Mutex<Option<Child>>>,
}

const A2DP_UUID: &str = "0000110b-0000-1000-8000-00805f9b34fb";
const LE_AUDIO_UUID: &str = "0000184e-0000-1000-8000-00805f9b34fb";

impl LinuxDriver {
    pub fn new() -> Self {
        LinuxDriver {
            state: Arc::new(Mutex::new(LinuxState {
                devices: Vec::new(),
                discovering: false,
                powered: true,
                hardware_detected: false,
                audio_backend: "BlueZ + PipeWire / PulseAudio".to_string(),
                adapter_address: "00:00:00:00:00:00".to_string(),
                adapter_name: "hci0 (BlueZ)".to_string(),
                combine_module_id: None,
                last_combined_key: String::new(),
                notes: Vec::new(),
                scan_generation: 0,
                inspect_cache: std::collections::HashMap::new(),
            })),
            scan_child: Arc::new(Mutex::new(None)),
        }
    }

    fn run_btctl(args: &[&str], timeout_ms: u64) -> Result<String, String> {
        run_command("bluetoothctl", args, timeout_ms)
    }

    fn refresh_adapter(&self) {
        match Self::run_btctl(&["show"], 8000) {
            Ok(out) => {
                {
                    let mut st = self.state.lock().unwrap();
                    if let Some(ci) = super::find_ci(&out, "Controller") {
                        if let Some(mac) = find_mac(&out[ci..]) {
                            st.hardware_detected = true;
                            st.adapter_address = normalize_mac(&mac);
                        }
                    }
                    if let Some(alias) = btctl_value(&out, "Alias") {
                        if !alias.is_empty() {
                            st.adapter_name = alias;
                        }
                    }
                    if let Some(p) = btctl_yes_no(&out, "Powered") {
                        st.powered = p;
                    }
                    if let Some(d) = btctl_yes_no(&out, "Discovering") {
                        st.discovering = d;
                    }
                }
                let backend = match run_command("pactl", &["info"], 3000) {
                    Ok(o) if o.to_lowercase().contains("pipewire") => {
                        "BlueZ + PipeWire (Multi-Sink Sync)".to_string()
                    }
                    Ok(_) => "BlueZ + PulseAudio (module-combine-sink)".to_string(),
                    Err(_) => "BlueZ (Audio router inactive)".to_string(),
                };
                self.state.lock().unwrap().audio_backend = backend;
            }
            Err(_) => {
                let mut st = self.state.lock().unwrap();
                st.hardware_detected = false;
                push_note(
                    &mut st.notes,
                    "BlueZ bluetoothctl unavailable or no HCI adapter found.",
                );
            }
        }
    }

    fn inspect_device(&self, mac: &str, fallback_name: &str) {
        if !is_valid_mac(mac) {
            return;
        }
        // 1.2s TTL cache on raw `bluetoothctl info` output.
        let info_out = {
            let now = now_ms();
            let hit = self
                .state
                .lock()
                .unwrap()
                .inspect_cache
                .get(mac)
                .filter(|(ts, _)| now - *ts < 1200)
                .map(|(_, out)| out.clone());
            match hit {
                Some(out) => out,
                None => match Self::run_btctl(&["info", mac], 3500) {
                    Ok(o) => {
                        self.state
                            .lock()
                            .unwrap()
                            .inspect_cache
                            .insert(mac.to_string(), (now, o.clone()));
                        o
                    }
                    Err(_) => return,
                },
            }
        };

        let existing = self
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned();

        let name = btctl_value(&info_out, "Name")
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback_name.to_string());
        let alias = btctl_value(&info_out, "Alias").filter(|s| !s.is_empty());
        let icon = btctl_value(&info_out, "Icon").unwrap_or_default();
        let paired = btctl_yes(&info_out, "Paired");
        let trusted = btctl_yes(&info_out, "Trusted");
        let connected = btctl_yes(&info_out, "Connected");

        let uuids = btctl_uuids(&info_out);

        let category = infer_category_linux(&icon, &name);
        let supports_audio = uuids.iter().any(|(n, u)| {
            u == A2DP_UUID || u == LE_AUDIO_UUID || n.to_lowercase().contains("audio")
        }) || is_audio_category(category);
        let has_le_audio = uuids.iter().any(|(_, u)| u == LE_AUDIO_UUID);

        let now = now_ms();
        let rssi = btctl_rssi(&info_out).unwrap_or_else(|| {
            existing
                .as_ref()
                .and_then(|d| d.get("rssi"))
                .and_then(|v| v.as_f64())
                .map(|n| n as i64)
                .unwrap_or(if connected { -54 } else { -72 })
        });
        let battery_level = match btctl_battery(&info_out) {
            Some(b) => Json::Num(b as f64),
            None => existing
                .as_ref()
                .and_then(|d| d.get("batteryLevel"))
                .cloned()
                .unwrap_or(Json::Null),
        };
        let codec = existing
            .as_ref()
            .and_then(|d| {
                d.get("audio")
                    .and_then(|a| a.get("codec"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| if has_le_audio { "LC3".into() } else { "AAC".into() });
        let spec = codec_spec(&codec);

        let gatt_services: Vec<Json> = uuids
            .iter()
            .take(8)
            .map(|(name, uuid)| {
                let mut s = Json::new_obj();
                s.obj_set("uuid", Json::str(uuid.as_str()));
                s.obj_set("name", Json::str(name.as_str()));
                s.obj_set("primary", Json::Bool(true));
                s.obj_set("characteristics", Json::Arr(vec![]));
                s
            })
            .collect();

        let mut sample = Json::new_obj();
        sample.obj_set("timestamp", Json::Num(now as f64));
        sample.obj_set("rssi", Json::Num(rssi as f64));
        sample.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
        sample.obj_set(
            "driftPpm",
            existing
                .as_ref()
                .and_then(|d| d.get("audio"))
                .and_then(|a| a.get("clockDriftPpm"))
                .cloned()
                .unwrap_or(Json::Num(0.0)),
        );
        sample.obj_set("packetLossPct", Json::Num(if connected { 0.1 } else { 0.0 }));
        let telemetry = existing_telemetry_plus(existing.as_ref(), sample);

        let favorite = existing
            .as_ref()
            .and_then(|d| d.get("favorite"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let connected_at = if connected {
            match existing.as_ref().and_then(|d| d.get("connectedAt")) {
                Some(Json::Num(n)) => Json::Num(*n),
                _ => Json::Num(now as f64),
            }
        } else {
            Json::Null
        };
        let radar = existing
            .as_ref()
            .and_then(|d| d.get("radarAngleDeg"))
            .and_then(|v| v.as_f64())
            .map(|n| n as i64)
            .unwrap_or_else(|| stable_angle(mac));
        let audio = existing
            .as_ref()
            .and_then(existing_audio)
            .unwrap_or_else(|| {
                if has_le_audio {
                    fresh_audio(supports_audio, &codec, &["LC3", "AAC", "SBC"])
                } else {
                    fresh_audio(supports_audio, &codec, &["LDAC", "APTX_HD", "APTX", "AAC", "SBC"])
                }
            });
        let proximity = existing
            .as_ref()
            .and_then(existing_proximity)
            .unwrap_or_else(|| proximity_state(-62.0, -88.0));

        let mut dev = Json::new_obj();
        dev.obj_set("id", Json::str(mac));
        dev.obj_set("address", Json::str(mac));
        dev.obj_set("name", Json::str(name));
        if let Some(alias) = alias {
            dev.obj_set("alias", Json::str(alias));
        }
        dev.obj_set("vendor", Json::str(lookup_vendor(mac)));
        dev.obj_set("category", Json::str(category));
        dev.obj_set("transport", Json::str(if has_le_audio { "le-audio" } else { "dual" }));
        dev.obj_set("bluetoothVersion", Json::str(if has_le_audio { "5.3" } else { "5.2" }));
        dev.obj_set("paired", Json::Bool(paired));
        dev.obj_set("trusted", Json::Bool(trusted));
        dev.obj_set("favorite", Json::Bool(favorite));
        dev.obj_set("connected", Json::Bool(connected));
        dev.obj_set("phase", Json::str(if connected { "connected" } else { "disconnected" }));
        dev.obj_set("phaseProgress", Json::Num(if connected { 100.0 } else { 0.0 }));
        dev.obj_set("rssi", Json::Num(rssi as f64));
        dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi as f64)));
        dev.obj_set("batteryLevel", battery_level);
        dev.obj_set(
            "linkQuality",
            Json::Num(clamp(js_round((rssi as f64 + 100.0) * 1.6), 20.0, 100.0)),
        );
        dev.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
        dev.obj_set("packetLossPct", Json::Num(if connected { 0.1 } else { 0.0 }));
        dev.obj_set(
            "bitrateKbps",
            Json::Num(if connected && supports_audio { spec.bitrate_kbps } else { 0.0 }),
        );
        dev.obj_set("connectedAt", connected_at);
        dev.obj_set("lastSeenAt", Json::Num(now as f64));
        dev.obj_set("radarAngleDeg", Json::Num(radar as f64));
        dev.obj_set("audio", audio);
        dev.obj_set("proximity", proximity);
        dev.obj_set("gattServices", Json::Arr(gatt_services));
        dev.obj_set("telemetry", telemetry);

        let mut st = self.state.lock().unwrap();
        upsert_device(&mut st.devices, dev);
    }

    fn find_sink_for_mac(&self, mac: &str) -> Option<String> {
        let token = mac.replace(':', "_").to_uppercase();
        let out = run_command("pactl", &["list", "short", "sinks"], 3000).ok()?;
        for line in out.lines() {
            let cols: Vec<&str> = line.split('\t').collect();
            if let Some(sink) = cols.get(1) {
                if sink.to_uppercase().contains(&token) {
                    return Some((*sink).to_string());
                }
            }
        }
        None
    }

    fn rebuild_combined_sink(&self) {
        let sinks_out = match run_command("pactl", &["list", "short", "sinks"], 3000) {
            Ok(o) => o,
            Err(_) => return,
        };
        let mut bt_sinks: Vec<String> = sinks_out
            .lines()
            .filter_map(|line| line.split('\t').nth(1))
            .filter(|name| name.starts_with("bluez_output.") || name.starts_with("bluez_sink."))
            .map(|s| s.to_string())
            .collect();
        bt_sinks.sort();

        let next_key = if bt_sinks.len() >= 2 {
            bt_sinks.join(",")
        } else {
            String::new()
        };
        {
            let st = self.state.lock().unwrap();
            if next_key == st.last_combined_key
                && (next_key.is_empty() || st.combine_module_id.is_some())
            {
                return;
            }
        }

        // Clean up any stale polyblue combine modules left from prior daemon runs
        if let Ok(mod_list) = run_command("pactl", &["list", "short", "modules"], 3000) {
            for line in mod_list.lines() {
                if line.contains("polyblue_multi_output") {
                    if let Some(stale_id) = line.split('\t').next().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        let _ = run_command("pactl", &["unload-module", stale_id], 3000);
                    }
                }
            }
        }
        self.state.lock().unwrap().combine_module_id = None;

        if bt_sinks.len() >= 2 {
            let slaves = format!("slaves={}", bt_sinks.join(","));
            match run_command(
                "pactl",
                &[
                    "load-module",
                    "module-combine-sink",
                    "sink_name=polyblue_multi_output",
                    "sink_properties=device.description=PolyBlue_Multi_Bluetooth_Sync",
                    &slaves,
                    "adjust_time=2",
                ],
                4000,
            ) {
                Ok(mod_out) => {
                    {
                        let mut st = self.state.lock().unwrap();
                        st.combine_module_id = Some(mod_out.trim().to_string());
                        st.last_combined_key = next_key;
                    }
                    let _ = run_command(
                        "pactl",
                        &["set-default-sink", "polyblue_multi_output"],
                        3000,
                    );
                }
                Err(_) => {
                    // TS outer catch swallows; combineModuleId stays null and
                    // the next sync attempt retries.
                }
            }
        } else {
            self.state.lock().unwrap().last_combined_key = String::new();
        }
    }
}

impl BluetoothDriver for LinuxDriver {
    fn mode(&self) -> &'static str {
        "linux"
    }

    fn audio_backend(&self) -> String {
        self.state.lock().unwrap().audio_backend.clone()
    }

    fn driver_notes(&self) -> Vec<String> {
        self.state.lock().unwrap().notes.clone()
    }

    fn initialize(&self) -> Result<(), String> {
        self.refresh_adapter();
        let _ = self.poll_telemetry();
        Ok(())
    }

    fn shutdown(&self) -> Result<(), String> {
        self.stop_scan()
    }

    fn active_links(&self) -> i64 {
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| d.dev_connected())
            .count() as i64
    }

    fn get_adapter_info(&self) -> Json {
        let st = self.state.lock().unwrap();
        adapter_info(
            "hci0",
            &st.adapter_name,
            &st.adapter_address,
            "linux",
            "linux",
            st.hardware_detected,
            &st.audio_backend.clone(),
            st.powered,
            st.discovering,
            "5.3",
            st.audio_backend.contains("PipeWire"),
            &st.devices,
        )
    }

    fn set_powered(&self, powered: bool) -> Result<(), String> {
        Self::run_btctl(&["power", if powered { "on" } else { "off" }], 8000)?;
        self.state.lock().unwrap().powered = powered;
        Ok(())
    }

    fn start_scan(&self, duration_ms: i64) -> Result<(), String> {
        self.stop_scan()?;
        let generation = {
            let mut st = self.state.lock().unwrap();
            st.discovering = true;
            st.scan_generation += 1;
            st.scan_generation
        };
        let seconds = ((duration_ms.max(0) + 999) / 1000).max(1);
        match spawn_detached(
            "bluetoothctl",
            &["--timeout", &seconds.to_string(), "scan", "on"],
        ) {
            Some(child) => {
                *self.scan_child.lock().unwrap() = Some(child);
                // Exit watcher: mirrors the TS `scanProcess.on('exit')` handler.
                let child_slot = Arc::clone(&self.scan_child);
                let state = Arc::clone(&self.state);
                std::thread::Builder::new()
                    .name("polyblue-linux-scan-watcher".to_string())
                    .spawn(move || loop {
                        let mut exited = false;
                        {
                            let mut slot = child_slot.lock().unwrap();
                            match slot.as_mut() {
                                Some(c) => match c.try_wait() {
                                    Ok(Some(_)) => {
                                        slot.take();
                                        exited = true;
                                    }
                                    Ok(None) => {}
                                    Err(_) => {
                                        slot.take();
                                        exited = true;
                                    }
                                },
                                None => break,
                            }
                        }
                        if exited {
                            let mut st = state.lock().unwrap();
                            if st.scan_generation == generation {
                                st.discovering = false;
                            }
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    })
                    .ok();
            }
            None => {
                self.state.lock().unwrap().discovering = false;
            }
        }
        // Auto-stop timer (durationMs + 500), generation-guarded.
        let state = Arc::clone(&self.state);
        let child_slot = Arc::clone(&self.scan_child);
        std::thread::Builder::new()
            .name("polyblue-linux-scan-timer".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis((duration_ms.max(0) as u64) + 500));
                let current = state.lock().unwrap().scan_generation;
                if current == generation {
                    stop_scan_state(&state, &child_slot);
                }
            })
            .ok();
        Ok(())
    }

    fn stop_scan(&self) -> Result<(), String> {
        stop_scan_state(&self.state, &self.scan_child);
        Ok(())
    }

    fn get_devices(&self) -> Vec<Json> {
        self.state.lock().unwrap().devices.clone()
    }

    fn pair_device(&self, device_id: &str) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid Bluetooth MAC address: {}", device_id));
        }
        Self::run_btctl(&["pair", &mac], 15000)?;
        Self::run_btctl(&["trust", &mac], 5000)?;
        self.inspect_device(&mac, &mac);
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} not found after pairing", mac))
    }

    fn connect_device(&self, device_id: &str, on_phase: PhaseCallback) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid Bluetooth MAC address: {}", device_id));
        }
        on_phase("paging", 25);
        let existing_name = self
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .map(|d| {
                (
                    d.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    d.get("paired").and_then(|v| v.as_bool()).unwrap_or(false),
                )
            });
        if let Some((_, paired)) = &existing_name {
            if !paired {
                on_phase("authenticating", 45);
                Self::run_btctl(&["pair", &mac], 15000)?;
                Self::run_btctl(&["trust", &mac], 5000)?;
            }
        }

        on_phase("negotiating", 70);
        Self::run_btctl(&["connect", &mac], 15000)?;

        on_phase("syncing", 90);
        let fallback = existing_name.map(|(n, _)| n).unwrap_or_else(|| mac.clone());
        self.inspect_device(&mac, &fallback);
        self.rebuild_combined_sink();

        on_phase("connected", 100);
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} unavailable after connect", mac))
    }

    fn disconnect_device(&self, device_id: &str) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid Bluetooth MAC address: {}", device_id));
        }
        Self::run_btctl(&["disconnect", &mac], 10000)?;
        let fallback = self
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .and_then(|d| d.get("name"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| mac.clone());
        self.inspect_device(&mac, &fallback);
        self.rebuild_combined_sink();
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} not found", mac))
    }

    fn remove_device(&self, device_id: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid Bluetooth MAC address: {}", device_id));
        }
        Self::run_btctl(&["remove", &mac], 8000)?;
        self.state.lock().unwrap().devices.retain(|d| d.dev_id() != mac);
        Ok(())
    }

    fn set_device_volume(&self, device_id: &str, volume: f64, muted: bool) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let sink = self.find_sink_for_mac(&mac);
        {
            let mut st = self.state.lock().unwrap();
            if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
                crate::domain::audio_set(dev, "volume", Json::Num(volume));
                crate::domain::audio_set(dev, "muted", Json::Bool(muted));
            }
        }
        if let Some(sink) = sink {
            let pct = format!("{}%", crate::domain::format_num(js_round(volume)));
            let _ = run_command("pactl", &["set-sink-volume", &sink, &pct], 3000);
            let _ = run_command(
                "pactl",
                &["set-sink-mute", &sink, if muted { "1" } else { "0" }],
                3000,
            );
        }
        Ok(())
    }

    fn set_device_codec(&self, device_id: &str, codec: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        {
            let mut st = self.state.lock().unwrap();
            if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
                crate::domain::audio_set(dev, "codec", Json::str(codec));
                crate::domain::audio_set(
                    dev,
                    "intrinsicLatencyMs",
                    Json::Num(codec_spec(codec).base_latency_ms),
                );
            }
        }
        let profile = match codec {
            "LC3" => Some("bap-sink"),
            "LDAC" => Some("a2dp-sink-ldac"),
            "APTX_HD" => Some("a2dp-sink-aptx_hd"),
            "APTX_LL" => Some("a2dp-sink-aptx_ll"),
            "APTX_ADAPTIVE" => Some("a2dp-sink-aptx_adaptive"),
            "APTX" => Some("a2dp-sink-aptx"),
            "AAC" => Some("a2dp-sink-aac"),
            "SBC" => Some("a2dp-sink-sbc"),
            "MSBC" => Some("headset-head-unit-msbc"),
            _ => None,
        };
        if let Some(profile) = profile {
            let card = format!("bluez_card.{}", mac.replace(':', "_"));
            let _ = run_command("pactl", &["set-card-profile", &card, profile], 4000);
        }
        Ok(())
    }

    fn set_device_codec_quality(
        &self,
        device_id: &str,
        codec: &str,
        quality_mode: &str,
    ) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let (latency, _jitter, _bitrate, _air) = effective_codec_params(codec, quality_mode);
        {
            let mut st = self.state.lock().unwrap();
            if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
                crate::domain::audio_set(dev, "qualityTier", Json::str(quality_mode));
                crate::domain::audio_set(dev, "intrinsicLatencyMs", Json::Num(latency));
            }
        }
        // Best-effort runtime tuning where the stack exposes bluez5
        // properties (PipeWire/WirePlumber via pw-cli). Where properties
        // are negotiated only at profile-select time, the recorded tier
        // above still drives engine accounting and applies on reconnect.
        let props: &[(&str, &str)] = match (codec, quality_mode) {
            ("SBC", "standard") => &[("bluez5.a2dp.sbc.bitpool", "51")],
            ("SBC", "high") => &[("bluez5.a2dp.sbc.bitpool", "63")],
            ("SBC", "max") => &[("bluez5.a2dp.sbc.bitpool", "75")],
            ("LDAC", "standard") => &[("bluez5.a2dp.ldac.abr", "false"), ("bluez5.a2dp.ldac.hq", "false")],
            ("LDAC", "high") => &[("bluez5.a2dp.ldac.abr", "true")],
            ("LDAC", "max") => &[("bluez5.a2dp.ldac.abr", "false"), ("bluez5.a2dp.ldac.hq", "true")],
            ("AAC", "high") => &[("bluez5.a2dp.aac.afterburner", "true")],
            _ => &[],
        };
        for (key, value) in props {
            let _ = run_command("pw-cli", &["set-property", "bluez5", key, value], 1500);
        }
        Ok(())
    }

    fn apply_sync_delays(
        &self,
        delays_ms: &[(String, f64)],
        _routing: &[(String, String)],
    ) -> Result<(), String> {
        self.rebuild_combined_sink();

        let entries: Vec<&(String, f64)> = delays_ms
            .iter()
            .filter(|(mac, ms)| is_valid_mac(mac) && ms.is_finite())
            .collect();
        if entries.is_empty() {
            return Ok(());
        }

        let cards_out = match run_command("pactl", &["list", "cards"], 3500) {
            Ok(o) => o,
            Err(_) => return Ok(()),
        };

        for (mac, delay_ms) in entries {
            let card_name = format!("bluez_card.{}", mac.replace(':', "_"));
            let offset_usec = crate::domain::format_num(js_round(delay_ms.max(0.0) * 1000.0));
            let port_name = find_card_port(&cards_out, &card_name)
                .unwrap_or_else(|| "headphone-output".to_string());
            let _ = run_command(
                "pactl",
                &["set-port-latency-offset", &card_name, &port_name, &offset_usec],
                3000,
            );
        }
        Ok(())
    }

    fn poll_telemetry(&self) -> Result<Vec<Json>, String> {
        if let Ok(list_out) = Self::run_btctl(&["devices"], 8000) {
            let mut targets: Vec<(String, String)> = Vec::new();
            for line in list_out.lines() {
                let Some(rest) = line.strip_prefix("Device ") else {
                    continue;
                };
                let rest = rest.trim_start();
                if rest.len() > 17 {
                    let mac_candidate = &rest[..17];
                    if is_valid_mac(mac_candidate) {
                        let name = rest[17..].trim().to_string();
                        if !name.is_empty() {
                            targets.push((normalize_mac(mac_candidate), name));
                        }
                    }
                }
            }
            // Inspect concurrently — each inspection spawns `bluetoothctl`.
            std::thread::scope(|scope| {
                for (mac, name) in &targets {
                    let driver = self;
                    let mac = mac.clone();
                    let name = name.clone();
                    scope.spawn(move || driver.inspect_device(&mac, &name));
                }
            });
        }
        Ok(self.state.lock().unwrap().devices.clone())
    }
}

/// Shared stop-scan logic (also used by the auto-stop timer thread).
fn stop_scan_state(state: &Arc<Mutex<LinuxState>>, child_slot: &Arc<Mutex<Option<Child>>>) {
    {
        let mut st = state.lock().unwrap();
        st.scan_generation += 1;
        st.discovering = false;
    }
    if let Some(mut child) = child_slot.lock().unwrap().take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let _ = run_command("bluetoothctl", &["scan", "off"], 2500);
}

/// Finds the first port name under a card's `Ports:` section in
/// `pactl list cards` output (TS regex equivalent).
fn find_card_port(cards_out: &str, card_name: &str) -> Option<String> {
    let needle = format!("Name: {}", card_name);
    let start = cards_out.find(&needle)?;
    let rest = &cards_out[start..];
    let ports_idx = rest.find("Ports:")?;
    let rest2 = &rest[ports_idx..];
    let tabs_idx = rest2.find("\t\t")?;
    let rest3 = &rest2[tabs_idx + 2..];
    let mut end = 0;
    for (i, c) in rest3.char_indices() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == ':' || c == '-' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    if !rest3[end..].starts_with(':') {
        return None;
    }
    Some(rest3[..end].to_string())
}

impl Default for LinuxDriver {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Windows — PowerShell / WinRT + WASAPI bridge script
// ---------------------------------------------------------------------------

struct WinState {
    devices: Vec<Json>,
    adapter_name: String,
    adapter_address: String,
    powered: bool,
    discovering: bool,
    hardware_detected: bool,
    notes: Vec<String>,
    scan_generation: u64,
}

pub struct WindowsDriver {
    state: Arc<Mutex<WinState>>,
}

const WIN_AUDIO_BACKEND: &str = "WinRT Bluetooth + WASAPI Multi-Endpoint Sync";

fn run_powershell(script: &str, timeout_ms: u64) -> Result<String, String> {
    run_command(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script],
        timeout_ms,
    )
    .map(|s| s.trim().to_string())
}

impl WindowsDriver {
    pub fn new() -> Self {
        WindowsDriver {
            state: Arc::new(Mutex::new(WinState {
                devices: Vec::new(),
                adapter_name: "Windows Bluetooth Radio".to_string(),
                adapter_address: "00:00:00:00:00:00".to_string(),
                powered: true,
                discovering: false,
                hardware_detected: false,
                notes: Vec::new(),
                scan_generation: 0,
            })),
        }
    }
}

impl BluetoothDriver for WindowsDriver {
    fn mode(&self) -> &'static str {
        "windows"
    }

    fn audio_backend(&self) -> String {
        WIN_AUDIO_BACKEND.to_string()
    }

    fn driver_notes(&self) -> Vec<String> {
        self.state.lock().unwrap().notes.clone()
    }

    fn initialize(&self) -> Result<(), String> {
        let _ = self.poll_telemetry();
        Ok(())
    }

    fn shutdown(&self) -> Result<(), String> {
        self.state.lock().unwrap().discovering = false;
        Ok(())
    }

    fn active_links(&self) -> i64 {
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| d.dev_connected())
            .count() as i64
    }

    fn get_adapter_info(&self) -> Json {
        let st = self.state.lock().unwrap();
        adapter_info(
            "win-bt-0",
            &st.adapter_name,
            &st.adapter_address,
            "windows",
            "windows",
            st.hardware_detected,
            WIN_AUDIO_BACKEND,
            st.powered,
            st.discovering,
            "5.3",
            true,
            &st.devices,
        )
    }

    fn set_powered(&self, powered: bool) -> Result<(), String> {
        self.state.lock().unwrap().powered = powered;
        let state = if powered { "On" } else { "Off" };
        let script = r#"
      Add-Type -AssemblyName System.Runtime.WindowsRuntime
      [Windows.Devices.Radios.Radio,Windows.System.Devices,ContentType=WindowsRuntime] | Out-Null
      $op = [Windows.Devices.Radios.Radio]::GetRadiosAsync()
      $radios = [System.WindowsRuntimeSystemExtensions]::AsTask($op).GetAwaiter().GetResult()
      foreach ($r in $radios) {
        if ($r.Kind -eq 'Bluetooth') {
          [System.WindowsRuntimeSystemExtensions]::AsTask($r.SetStateAsync('__STATE__')).GetAwaiter().GetResult() | Out-Null
        }
      }
    "#
        .replace("__STATE__", state);
        if run_powershell(&script, 12000).is_err() {
            let mut st = self.state.lock().unwrap();
            push_note(
                &mut st.notes,
                "WinRT Radio state toggle requires Windows 10/11 permissions.",
            );
        }
        Ok(())
    }

    fn start_scan(&self, _duration_ms: i64) -> Result<(), String> {
        let generation = {
            let mut st = self.state.lock().unwrap();
            st.discovering = true;
            st.scan_generation += 1;
            st.scan_generation
        };
        let _ = self.poll_telemetry();
        let state = Arc::clone(&self.state);
        std::thread::Builder::new()
            .name("polyblue-win-scan-timer".to_string())
            .spawn(move || {
                std::thread::sleep(Duration::from_millis(6000));
                let mut st = state.lock().unwrap();
                if st.scan_generation == generation {
                    st.discovering = false;
                }
            })
            .ok();
        Ok(())
    }

    fn stop_scan(&self) -> Result<(), String> {
        let mut st = self.state.lock().unwrap();
        st.scan_generation += 1;
        st.discovering = false;
        Ok(())
    }

    fn get_devices(&self) -> Vec<Json> {
        self.state.lock().unwrap().devices.clone()
    }

    fn poll_telemetry(&self) -> Result<Vec<Json>, String> {
        let script = r#"
      $items = Get-PnpDevice -Class Bluetooth -ErrorAction SilentlyContinue |
        Where-Object { $_.InstanceId -match 'DEV_([0-9A-F]{12})' } |
        ForEach-Object {
          $mac = ($Matches[1] -replace '(.{2})(?!$)', '$1:')
          [PSCustomObject]@{
            Name = $_.FriendlyName
            Address = $mac
            Status = $_.Status
            Connected = ($_.Status -eq 'OK')
            InstanceId = $_.InstanceId
          }
        }
      $items | ConvertTo-Json -Compress
    "#;
        match run_powershell(script, 12000) {
            Ok(raw) => {
                self.state.lock().unwrap().hardware_detected = true;
                if raw.is_empty() {
                    return Ok(self.state.lock().unwrap().devices.clone());
                }
                let parsed = match Json::parse(&raw) {
                    Ok(p) => p,
                    Err(_) => return Ok(self.state.lock().unwrap().devices.clone()),
                };
                let list: Vec<Json> = match &parsed {
                    Json::Arr(items) => items.clone(),
                    other => vec![other.clone()],
                };
                let now = now_ms();
                let mut st = self.state.lock().unwrap();
                for item in &list {
                    let address = item.get("Address").and_then(|v| v.as_str()).unwrap_or("");
                    if address.is_empty() || !is_valid_mac(address) {
                        continue;
                    }
                    let mac = normalize_mac(address);
                    let existing = st.devices.iter().find(|d| d.dev_id() == mac).cloned();
                    let item_name = item
                        .get("Name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let category = infer_category_windows(if item_name.is_empty() { &mac } else { &item_name });
                    let supports_audio = is_audio_category(category);
                    let connected = item.get("Connected").and_then(|v| v.as_bool()).unwrap_or(false);
                    let codec = existing
                        .as_ref()
                        .and_then(|d| d.get("audio"))
                        .and_then(|a| a.get("codec"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("AAC")
                        .to_string();
                    let spec = codec_spec(&codec);
                    let rssi = existing
                        .as_ref()
                        .and_then(|d| d.get("rssi"))
                        .and_then(|v| v.as_f64())
                        .map(|n| n as i64)
                        .unwrap_or(if connected { -54 } else { -72 });
                    let name = if item_name.is_empty() { mac.clone() } else { item_name };
                    let favorite = existing
                        .as_ref()
                        .and_then(|d| d.get("favorite"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let battery = existing
                        .as_ref()
                        .and_then(|d| d.get("batteryLevel"))
                        .cloned()
                        .unwrap_or(Json::Null);
                    let connected_at = if connected {
                        match existing.as_ref().and_then(|d| d.get("connectedAt")) {
                            Some(Json::Num(n)) => Json::Num(*n),
                            _ => Json::Num(now as f64),
                        }
                    } else {
                        Json::Null
                    };
                    let radar = existing
                        .as_ref()
                        .and_then(|d| d.get("radarAngleDeg"))
                        .and_then(|v| v.as_f64())
                        .map(|n| n as i64)
                        .unwrap_or_else(|| stable_angle(&mac));
                    let audio = existing
                        .as_ref()
                        .and_then(existing_audio)
                        .unwrap_or_else(|| {
                            fresh_audio(supports_audio, &codec, &["APTX_ADAPTIVE", "APTX", "AAC", "SBC"])
                        });
                    let proximity = existing
                        .as_ref()
                        .and_then(existing_proximity)
                        .unwrap_or_else(|| proximity_state(-62.0, -88.0));
                    let gatt = existing
                        .as_ref()
                        .and_then(|d| d.get("gattServices"))
                        .cloned()
                        .unwrap_or_else(|| Json::Arr(vec![]));

                    let mut sample = Json::new_obj();
                    sample.obj_set("timestamp", Json::Num(now as f64));
                    sample.obj_set("rssi", Json::Num(rssi as f64));
                    sample.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
                    sample.obj_set("driftPpm", Json::Num(0.0));
                    sample.obj_set("packetLossPct", Json::Num(0.0));
                    let telemetry = existing_telemetry_plus(existing.as_ref(), sample);

                    let mut dev = Json::new_obj();
                    dev.obj_set("id", Json::str(mac.clone()));
                    dev.obj_set("address", Json::str(mac.clone()));
                    dev.obj_set("name", Json::str(name));
                    dev.obj_set("vendor", Json::str(lookup_vendor(&mac)));
                    dev.obj_set("category", Json::str(category));
                    dev.obj_set("transport", Json::str("dual"));
                    dev.obj_set("bluetoothVersion", Json::str("5.2"));
                    dev.obj_set("paired", Json::Bool(true));
                    dev.obj_set("trusted", Json::Bool(true));
                    dev.obj_set("favorite", Json::Bool(favorite));
                    dev.obj_set("connected", Json::Bool(connected));
                    dev.obj_set("phase", Json::str(if connected { "connected" } else { "disconnected" }));
                    dev.obj_set("phaseProgress", Json::Num(if connected { 100.0 } else { 0.0 }));
                    dev.obj_set("rssi", Json::Num(rssi as f64));
                    dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi as f64)));
                    dev.obj_set("batteryLevel", battery);
                    dev.obj_set("linkQuality", Json::Num(if connected { 92.0 } else { 0.0 }));
                    dev.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
                    dev.obj_set("packetLossPct", Json::Num(if connected { 0.1 } else { 0.0 }));
                    dev.obj_set(
                        "bitrateKbps",
                        Json::Num(if connected && supports_audio { spec.bitrate_kbps } else { 0.0 }),
                    );
                    dev.obj_set("connectedAt", connected_at);
                    dev.obj_set("lastSeenAt", Json::Num(now as f64));
                    dev.obj_set("radarAngleDeg", Json::Num(radar as f64));
                    dev.obj_set("audio", audio);
                    dev.obj_set("proximity", proximity);
                    dev.obj_set("gattServices", gatt);
                    dev.obj_set("telemetry", telemetry);
                    upsert_device(&mut st.devices, dev);
                }
                Ok(st.devices.clone())
            }
            Err(_) => {
                self.state.lock().unwrap().hardware_detected = false;
                Ok(self.state.lock().unwrap().devices.clone())
            }
        }
    }

    fn pair_device(&self, device_id: &str) -> Result<Json, String> {
        let mut st = self.state.lock().unwrap();
        let mac = normalize_mac(device_id);
        let dev = st
            .devices
            .iter_mut()
            .find(|d| d.dev_id() == mac)
            .ok_or_else(|| format!("Device {} not found", device_id))?;
        dev.obj_set("paired", Json::Bool(true));
        Ok(dev.clone())
    }

    fn connect_device(&self, device_id: &str, on_phase: PhaseCallback) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        let hex_id = mac.replace(':', "");
        on_phase("paging", 30);
        let script = format!(
            "\n      $dev = Get-PnpDevice -Class Bluetooth | Where-Object {{ $_.InstanceId -match '{hex}' }} | Select-Object -First 1\n      if ($dev) {{ Enable-PnpDevice -InstanceId $dev.InstanceId -Confirm:$false -ErrorAction SilentlyContinue }}\n    ",
            hex = hex_id
        );
        on_phase("negotiating", 65);
        run_powershell(&script, 12000)?;
        on_phase("syncing", 90);
        let _ = self.poll_telemetry();
        on_phase("connected", 100);
        let mut st = self.state.lock().unwrap();
        let dev = st
            .devices
            .iter_mut()
            .find(|d| d.dev_id() == mac)
            .ok_or_else(|| format!("Device {} not available", mac))?;
        dev.obj_set("connected", Json::Bool(true));
        dev.obj_set("phase", Json::str("connected"));
        Ok(dev.clone())
    }

    fn disconnect_device(&self, device_id: &str) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        let hex_id = mac.replace(':', "");
        let script = format!(
            "\n      $dev = Get-PnpDevice -Class Bluetooth | Where-Object {{ $_.InstanceId -match '{hex}' }} | Select-Object -First 1\n      if ($dev) {{ Disable-PnpDevice -InstanceId $dev.InstanceId -Confirm:$false -ErrorAction SilentlyContinue }}\n    ",
            hex = hex_id
        );
        run_powershell(&script, 12000)?;
        let mut st = self.state.lock().unwrap();
        let dev = st
            .devices
            .iter_mut()
            .find(|d| d.dev_id() == mac)
            .ok_or_else(|| format!("Device {} not found", mac))?;
        dev.obj_set("connected", Json::Bool(false));
        dev.obj_set("phase", Json::str("disconnected"));
        Ok(dev.clone())
    }

    fn remove_device(&self, device_id: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        self.state.lock().unwrap().devices.retain(|d| d.dev_id() != mac);
        Ok(())
    }

    fn set_device_volume(&self, device_id: &str, volume: f64, muted: bool) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let mut st = self.state.lock().unwrap();
        if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
            crate::domain::audio_set(dev, "volume", Json::Num(volume));
            crate::domain::audio_set(dev, "muted", Json::Bool(muted));
        }
        Ok(())
    }

    fn set_device_codec(&self, device_id: &str, codec: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let mut st = self.state.lock().unwrap();
        if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
            crate::domain::audio_set(dev, "codec", Json::str(codec));
            crate::domain::audio_set(
                dev,
                "intrinsicLatencyMs",
                Json::Num(codec_spec(codec).base_latency_ms),
            );
        }
        Ok(())
    }

    fn apply_sync_delays(
        &self,
        delays_ms: &[(String, f64)],
        routing: &[(String, String)],
    ) -> Result<(), String> {
        let bridge_script = helper_script_path("windows-wasapi-bridge.ps1");
        let mut delays_obj = Json::new_obj();
        for (id, ms) in delays_ms {
            delays_obj.obj_set(id.as_str(), Json::Num(*ms));
        }
        let mut routing_obj = Json::new_obj();
        for (id, channel) in routing {
            routing_obj.obj_set(id.as_str(), Json::str(channel.as_str()));
        }
        let mut payload = Json::new_obj();
        payload.obj_set("delaysMs", delays_obj);
        payload.obj_set("routing", routing_obj);
        let payload_text = payload.to_string_compact();
        let _ = run_command(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-File",
                &bridge_script,
                "-ConfigJson",
                &payload_text,
            ],
            6000,
        );
        Ok(())
    }
}

impl Default for WindowsDriver {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// macOS — blueutil + system_profiler + CoreAudio Swift helper
// ---------------------------------------------------------------------------

struct MacState {
    devices: Vec<Json>,
    adapter_name: String,
    adapter_address: String,
    powered: bool,
    discovering: bool,
    hardware_detected: bool,
    notes: Vec<String>,
}

pub struct MacOSDriver {
    state: Arc<Mutex<MacState>>,
}

const MAC_AUDIO_BACKEND: &str = "CoreBluetooth + CoreAudio Multi-Output Aggregate";

fn parse_leading_int(text: &str) -> Option<i64> {
    let t = text.trim_start();
    let bytes = t.as_bytes();
    let mut end = 0;
    if end < bytes.len() && bytes[end] == b'-' {
        end += 1;
    }
    let digits_start = end;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    if end == digits_start {
        return None;
    }
    t[..end].parse::<i64>().ok()
}

fn first_digit_run(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let start = bytes.iter().position(|b| b.is_ascii_digit())?;
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    text[start..end].parse::<i64>().ok()
}

impl MacOSDriver {
    pub fn new() -> Self {
        MacOSDriver {
            state: Arc::new(Mutex::new(MacState {
                devices: Vec::new(),
                adapter_name: "Apple Bluetooth Controller".to_string(),
                adapter_address: "00:00:00:00:00:00".to_string(),
                powered: true,
                discovering: false,
                hardware_detected: false,
                notes: Vec::new(),
            })),
        }
    }

    fn blueutil(args: &[&str], timeout_ms: u64) -> Result<String, String> {
        run_command("blueutil", args, timeout_ms)
    }
}

impl BluetoothDriver for MacOSDriver {
    fn mode(&self) -> &'static str {
        "macos"
    }

    fn audio_backend(&self) -> String {
        MAC_AUDIO_BACKEND.to_string()
    }

    fn driver_notes(&self) -> Vec<String> {
        self.state.lock().unwrap().notes.clone()
    }

    fn initialize(&self) -> Result<(), String> {
        let _ = self.poll_telemetry();
        Ok(())
    }

    fn shutdown(&self) -> Result<(), String> {
        self.state.lock().unwrap().discovering = false;
        Ok(())
    }

    fn active_links(&self) -> i64 {
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| d.dev_connected())
            .count() as i64
    }

    fn get_adapter_info(&self) -> Json {
        let st = self.state.lock().unwrap();
        adapter_info(
            "macos-bt-0",
            &st.adapter_name,
            &st.adapter_address,
            "macos",
            "macos",
            st.hardware_detected,
            MAC_AUDIO_BACKEND,
            st.powered,
            st.discovering,
            "5.3",
            false,
            &st.devices,
        )
    }

    fn set_powered(&self, powered: bool) -> Result<(), String> {
        match Self::blueutil(&["--power", if powered { "1" } else { "0" }], 4000) {
            Ok(_) => {
                self.state.lock().unwrap().powered = powered;
            }
            Err(_) => {
                let mut st = self.state.lock().unwrap();
                push_note(
                    &mut st.notes,
                    "Install blueutil (`brew install blueutil`) to toggle macOS radio power programmatically.",
                );
            }
        }
        Ok(())
    }

    fn start_scan(&self, _duration_ms: i64) -> Result<(), String> {
        self.state.lock().unwrap().discovering = true;
        let _ = Self::blueutil(&["--inquiry", "6"], 10000);
        let _ = self.poll_telemetry();
        self.state.lock().unwrap().discovering = false;
        Ok(())
    }

    fn stop_scan(&self) -> Result<(), String> {
        self.state.lock().unwrap().discovering = false;
        Ok(())
    }

    fn get_devices(&self) -> Vec<Json> {
        self.state.lock().unwrap().devices.clone()
    }

    fn poll_telemetry(&self) -> Result<Vec<Json>, String> {
        let out = match run_command("system_profiler", &["SPBluetoothDataType", "-json"], 6000) {
            Ok(o) => o,
            Err(_) => {
                self.state.lock().unwrap().hardware_detected = false;
                return Ok(self.state.lock().unwrap().devices.clone());
            }
        };
        let parsed = match Json::parse(&out) {
            Ok(p) => p,
            Err(_) => {
                self.state.lock().unwrap().hardware_detected = false;
                return Ok(self.state.lock().unwrap().devices.clone());
            }
        };
        let root = parsed
            .get("SPBluetoothDataType")
            .and_then(|v| v.as_arr())
            .and_then(|a| a.first())
            .cloned();
        let Some(root) = root else {
            return Ok(self.state.lock().unwrap().devices.clone());
        };

        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        st.hardware_detected = true;

        if let Some(ctrl) = root.get("controller_properties") {
            if let Some(addr) = ctrl.get("controller_address").and_then(|v| v.as_str()) {
                st.adapter_address = normalize_mac(addr);
            }
            if let Some(state) = ctrl.get("controller_state").and_then(|v| v.as_str()) {
                st.powered = state.to_lowercase().contains("on");
            }
        }

        for (group_key, connected) in [("device_connected", true), ("device_not_connected", false)] {
            let Some(group) = root.get(group_key).and_then(|v| v.as_arr()) else {
                continue;
            };
            for entry in group {
                let Some(entries) = entry.as_obj() else {
                    continue;
                };
                for (name, meta) in entries.iter() {
                    let addr = meta.get("device_address").and_then(|v| v.as_str()).unwrap_or("");
                    if addr.is_empty() || !is_valid_mac(addr) {
                        continue;
                    }
                    let mac = normalize_mac(addr);
                    let existing = st.devices.iter().find(|d| d.dev_id() == mac).cloned();
                    let minor = meta
                        .get("device_minorType")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let category = infer_category_macos(minor, name);
                    let supports_audio = is_audio_category(category);

                    let rssi = match meta.get("device_rssi") {
                        Some(Json::Num(n)) => *n as i64,
                        Some(Json::Str(s)) if !s.is_empty() => {
                            parse_leading_int(s).unwrap_or(0)
                        }
                        _ => existing
                            .as_ref()
                            .and_then(|d| d.get("rssi"))
                            .and_then(|v| v.as_f64())
                            .map(|n| n as i64)
                            .unwrap_or(-55),
                    };
                    let battery = meta
                        .get("device_batteryLevelMain")
                        .and_then(|v| v.as_str())
                        .and_then(first_digit_run)
                        .map(|b| Json::Num(b as f64))
                        .or_else(|| {
                            existing
                                .as_ref()
                                .and_then(|d| d.get("batteryLevel"))
                                .cloned()
                        })
                        .unwrap_or(Json::Null);
                    let codec = existing
                        .as_ref()
                        .and_then(|d| d.get("audio"))
                        .and_then(|a| a.get("codec"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("AAC")
                        .to_string();
                    let spec = codec_spec(&codec);
                    let favorite = existing
                        .as_ref()
                        .and_then(|d| d.get("favorite"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let connected_at = if connected {
                        match existing.as_ref().and_then(|d| d.get("connectedAt")) {
                            Some(Json::Num(n)) => Json::Num(*n),
                            _ => Json::Num(now as f64),
                        }
                    } else {
                        Json::Null
                    };
                    let radar = existing
                        .as_ref()
                        .and_then(|d| d.get("radarAngleDeg"))
                        .and_then(|v| v.as_f64())
                        .map(|n| n as i64)
                        .unwrap_or_else(|| stable_angle(&mac));
                    let audio = existing
                        .as_ref()
                        .and_then(existing_audio)
                        .unwrap_or_else(|| fresh_audio(supports_audio, &codec, &["AAC", "SBC"]));
                    let proximity = existing
                        .as_ref()
                        .and_then(existing_proximity)
                        .unwrap_or_else(|| proximity_state(-62.0, -88.0));
                    let gatt = existing
                        .as_ref()
                        .and_then(|d| d.get("gattServices"))
                        .cloned()
                        .unwrap_or_else(|| Json::Arr(vec![]));

                    let mut sample = Json::new_obj();
                    sample.obj_set("timestamp", Json::Num(now as f64));
                    sample.obj_set("rssi", Json::Num(rssi as f64));
                    sample.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
                    sample.obj_set("driftPpm", Json::Num(0.0));
                    sample.obj_set("packetLossPct", Json::Num(0.0));
                    let telemetry = existing_telemetry_plus(existing.as_ref(), sample);

                    let mut dev = Json::new_obj();
                    dev.obj_set("id", Json::str(mac.clone()));
                    dev.obj_set("address", Json::str(mac.clone()));
                    dev.obj_set("name", Json::str(name.as_str()));
                    dev.obj_set("vendor", Json::str(lookup_vendor(&mac)));
                    dev.obj_set("category", Json::str(category));
                    dev.obj_set("transport", Json::str("dual"));
                    dev.obj_set("bluetoothVersion", Json::str("5.3"));
                    dev.obj_set("paired", Json::Bool(true));
                    dev.obj_set("trusted", Json::Bool(true));
                    dev.obj_set("favorite", Json::Bool(favorite));
                    dev.obj_set("connected", Json::Bool(connected));
                    dev.obj_set("phase", Json::str(if connected { "connected" } else { "disconnected" }));
                    dev.obj_set("phaseProgress", Json::Num(if connected { 100.0 } else { 0.0 }));
                    dev.obj_set("rssi", Json::Num(rssi as f64));
                    dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi as f64)));
                    dev.obj_set("batteryLevel", battery);
                    dev.obj_set("linkQuality", Json::Num(if connected { 94.0 } else { 0.0 }));
                    dev.obj_set("jitterMs", Json::Num(if connected { spec.typical_jitter_ms } else { 0.0 }));
                    dev.obj_set("packetLossPct", Json::Num(if connected { 0.08 } else { 0.0 }));
                    dev.obj_set(
                        "bitrateKbps",
                        Json::Num(if connected && supports_audio { spec.bitrate_kbps } else { 0.0 }),
                    );
                    dev.obj_set("connectedAt", connected_at);
                    dev.obj_set("lastSeenAt", Json::Num(now as f64));
                    dev.obj_set("radarAngleDeg", Json::Num(radar as f64));
                    dev.obj_set("audio", audio);
                    dev.obj_set("proximity", proximity);
                    dev.obj_set("gattServices", gatt);
                    dev.obj_set("telemetry", telemetry);
                    upsert_device(&mut st.devices, dev);
                }
            }
        }
        Ok(st.devices.clone())
    }

    fn pair_device(&self, device_id: &str) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        Self::blueutil(&["--pair", &mac], 12000)?;
        let _ = self.poll_telemetry();
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} not found", mac))
    }

    fn connect_device(&self, device_id: &str, on_phase: PhaseCallback) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        on_phase("paging", 30);
        Self::blueutil(&["--connect", &mac], 12000)?;
        on_phase("syncing", 85);
        let _ = self.poll_telemetry();
        on_phase("connected", 100);
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} unavailable after connect", mac))
    }

    fn disconnect_device(&self, device_id: &str) -> Result<Json, String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        Self::blueutil(&["--disconnect", &mac], 10000)?;
        let _ = self.poll_telemetry();
        self.state
            .lock()
            .unwrap()
            .devices
            .iter()
            .find(|d| d.dev_id() == mac)
            .cloned()
            .ok_or_else(|| format!("Device {} not found", mac))
    }

    fn remove_device(&self, device_id: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        if !is_valid_mac(&mac) {
            return Err(format!("Invalid MAC address: {}", device_id));
        }
        let _ = Self::blueutil(&["--unpair", &mac], 8000);
        self.state.lock().unwrap().devices.retain(|d| d.dev_id() != mac);
        Ok(())
    }

    fn set_device_volume(&self, device_id: &str, volume: f64, muted: bool) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let mut st = self.state.lock().unwrap();
        if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
            crate::domain::audio_set(dev, "volume", Json::Num(volume));
            crate::domain::audio_set(dev, "muted", Json::Bool(muted));
        }
        Ok(())
    }

    fn set_device_codec(&self, device_id: &str, codec: &str) -> Result<(), String> {
        let mac = normalize_mac(device_id);
        let mut st = self.state.lock().unwrap();
        if let Some(dev) = st.devices.iter_mut().find(|d| d.dev_id() == mac) {
            crate::domain::audio_set(dev, "codec", Json::str(codec));
            crate::domain::audio_set(
                dev,
                "intrinsicLatencyMs",
                Json::Num(codec_spec(codec).base_latency_ms),
            );
        }
        Ok(())
    }

    fn apply_sync_delays(
        &self,
        delays_ms: &[(String, f64)],
        _routing: &[(String, String)],
    ) -> Result<(), String> {
        let names: Vec<String> = self
            .state
            .lock()
            .unwrap()
            .devices
            .iter()
            .filter(|d| d.dev_connected() && d.audio_supports_audio())
            .map(|d| d.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string())
            .collect();
        if names.len() < 2 {
            return Ok(());
        }
        let swift_helper = helper_script_path("macos-coreaudio-sync.swift");
        let mut delays_obj = Json::new_obj();
        for (id, ms) in delays_ms {
            delays_obj.obj_set(id.as_str(), Json::Num(*ms));
        }
        let mut payload = Json::new_obj();
        payload.obj_set(
            "devices",
            Json::Arr(names.iter().map(|n| Json::str(n.as_str())).collect()),
        );
        payload.obj_set("delaysMs", delays_obj);
        let payload_text = payload.to_string_compact();
        let _ = run_command("swift", &[&swift_helper, &payload_text], 10000);
        Ok(())
    }
}

impl Default for MacOSDriver {
    fn default() -> Self {
        Self::new()
    }
}
