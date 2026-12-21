//! Virtual Radio Lab driver — a faithful port of `drivers/virtual.ts`.
//! Simulates realistic multi-link Bluetooth RF physics: 11 seed devices,
//! staggered scan discovery, staged connection handshakes, codec latencies,
//! crystal clock drift, and live telemetry (incl. the Polar H10 heart-rate
//! characteristic updates).

use super::detector::virtual_platform;
use super::{adapter_info, upsert_device, BluetoothDriver, PhaseCallback};
use crate::domain::{
    audio_state, clamp, codec_spec, effective_codec_params, estimate_distance_meters, flat_eq,
    js_round, lookup_vendor, normalize_mac, now_ms, proximity_state, rand_f64, round2_display,
    DeviceExt,
};
use crate::json::Json;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const AUDIO_BACKEND: &str = "Virtual RF Piconet + Web Audio Multi-Stream Engine";
const DRIVER_NOTES: &[&str] = &[
    "Virtual Radio Lab simulates real multi-link Bluetooth 5.4 RF physics, codec latencies, crystal clock drift, and parallel HCI paging.",
    "Connect real physical BLE devices right from Chromium/Edge using the Web Bluetooth button, or run on a machine with a Bluetooth adapter for native OS control.",
];

struct Seed {
    address: &'static str,
    name: &'static str,
    category: &'static str,
    transport: &'static str,
    bluetooth_version: &'static str,
    paired: bool,
    connected: bool,
    favorite: bool,
    base_rssi: i64,
    battery: Option<i64>,
    radar_angle_deg: i64,
    supports_audio: bool,
    codec: &'static str,
    supported_codecs: Vec<&'static str>,
    routing: Option<&'static str>,
    volume: Option<f64>,
    discoverable_only: bool,
    gatt_services: Vec<Json>,
}

fn chr(uuid: &str, name: &str, props: &[&str], value_hex: &str, value_decoded: &str) -> Json {
    let mut c = Json::new_obj();
    c.obj_set("uuid", Json::str(uuid));
    c.obj_set("name", Json::str(name));
    c.obj_set(
        "properties",
        Json::Arr(props.iter().map(|p| Json::str(*p)).collect()),
    );
    c.obj_set("valueHex", Json::str(value_hex));
    c.obj_set("valueDecoded", Json::str(value_decoded));
    c
}

fn svc(uuid: &str, name: &str, characteristics: Vec<Json>) -> Json {
    let mut s = Json::new_obj();
    s.obj_set("uuid", Json::str(uuid));
    s.obj_set("name", Json::str(name));
    s.obj_set("primary", Json::Bool(true));
    s.obj_set("characteristics", Json::Arr(characteristics));
    s
}

fn battery_svc(hex: &str, decoded: &str) -> Json {
    svc(
        "0x180F",
        "Battery Service",
        vec![chr("0x2A19", "Battery Level", &["read", "notify"], hex, decoded)],
    )
}

fn seed_devices() -> &'static Vec<Seed> {
    static SEEDS: OnceLock<Vec<Seed>> = OnceLock::new();
    SEEDS.get_or_init(|| {
        vec![
            Seed {
                address: "7C:96:D2:4A:1B:88",
                name: "Sony WH-1000XM5",
                category: "headphones",
                transport: "dual",
                bluetooth_version: "5.2",
                paired: true,
                connected: true,
                favorite: true,
                base_rssi: -47,
                battery: Some(88),
                radar_angle_deg: 38,
                supports_audio: true,
                codec: "LDAC",
                supported_codecs: vec!["LDAC", "AAC", "SBC"],
                routing: Some("stereo"),
                volume: Some(82.0),
                discoverable_only: false,
                gatt_services: vec![
                    battery_svc("58", "88%"),
                    svc(
                        "0x180A",
                        "Device Information",
                        vec![
                            chr("0x2A29", "Manufacturer Name", &["read"], "536F6E79", "Sony Corporation"),
                            chr("0x2A26", "Firmware Revision", &["read"], "322E332E31", "2.3.1"),
                        ],
                    ),
                ],
            },
            Seed {
                address: "40:98:AD:9E:33:12",
                name: "AirPods Pro 2",
                category: "earbuds",
                transport: "le-audio",
                bluetooth_version: "5.3",
                paired: true,
                connected: true,
                favorite: true,
                base_rssi: -51,
                battery: Some(76),
                radar_angle_deg: 146,
                supports_audio: true,
                codec: "LC3",
                supported_codecs: vec!["LC3", "AAC", "SBC"],
                routing: Some("stereo"),
                volume: Some(78.0),
                discoverable_only: false,
                gatt_services: vec![
                    battery_svc("4C", "76% (L:78% R:74%)"),
                    svc(
                        "0x184E",
                        "Audio Stream Control (ASCS)",
                        vec![chr("0x2BC4", "ASE Control Point", &["write", "notify"], "010030", "LC3 48kHz 10ms frame")],
                    ),
                ],
            },
            Seed {
                address: "58:FC:C6:81:F0:2A",
                name: "JBL Charge 5",
                category: "speaker",
                transport: "classic",
                bluetooth_version: "5.1",
                paired: true,
                connected: false,
                favorite: true,
                base_rssi: -58,
                battery: Some(94),
                radar_angle_deg: 225,
                supports_audio: true,
                codec: "SBC",
                supported_codecs: vec!["AAC", "SBC"],
                routing: Some("left"),
                volume: Some(85.0),
                discoverable_only: false,
                gatt_services: vec![battery_svc("5E", "94%")],
            },
            Seed {
                address: "2C:41:A1:67:C4:09",
                name: "Bose QuietComfort Ultra",
                category: "headphones",
                transport: "dual",
                bluetooth_version: "5.3",
                paired: true,
                connected: false,
                favorite: true,
                base_rssi: -55,
                battery: Some(63),
                radar_angle_deg: 302,
                supports_audio: true,
                codec: "APTX_ADAPTIVE",
                supported_codecs: vec!["APTX_ADAPTIVE", "APTX_LL", "AAC", "SBC"],
                routing: Some("stereo"),
                volume: Some(80.0),
                discoverable_only: false,
                gatt_services: vec![
                    battery_svc("3F", "63%"),
                    svc(
                        "0xFDDF",
                        "Bose Spatial Control",
                        vec![chr("0x2B7D", "ANC Mode", &["read", "write"], "01", "Quiet Mode (Max ANC)")],
                    ),
                ],
            },
            Seed {
                address: "E8:AB:FA:55:19:7D",
                name: "Soundcore Motion X600",
                category: "speaker",
                transport: "dual",
                bluetooth_version: "5.3",
                paired: true,
                connected: false,
                favorite: false,
                base_rssi: -63,
                battery: Some(81),
                radar_angle_deg: 268,
                supports_audio: true,
                codec: "AAC",
                supported_codecs: vec!["LDAC", "AAC", "SBC"],
                routing: Some("right"),
                volume: Some(85.0),
                discoverable_only: false,
                gatt_services: vec![battery_svc("51", "81%")],
            },
            Seed {
                address: "80:99:E7:2F:B9:41",
                name: "Sennheiser Momentum 4",
                category: "headphones",
                transport: "dual",
                bluetooth_version: "5.2",
                paired: true,
                connected: false,
                favorite: false,
                base_rssi: -66,
                battery: Some(91),
                radar_angle_deg: 95,
                supports_audio: true,
                codec: "APTX_HD",
                supported_codecs: vec!["APTX_ADAPTIVE", "APTX_HD", "APTX", "AAC", "SBC"],
                routing: Some("stereo"),
                volume: Some(76.0),
                discoverable_only: false,
                gatt_services: vec![battery_svc("5B", "91%")],
            },
            Seed {
                address: "DC:2C:26:A3:44:10",
                name: "Keychron Q1 Pro",
                category: "keyboard",
                transport: "ble",
                bluetooth_version: "5.1",
                paired: true,
                connected: true,
                favorite: false,
                base_rssi: -43,
                battery: Some(69),
                radar_angle_deg: 14,
                supports_audio: false,
                codec: "SBC",
                supported_codecs: vec![],
                routing: None,
                volume: None,
                discoverable_only: false,
                gatt_services: vec![
                    svc(
                        "0x1812",
                        "Human Interface Device",
                        vec![chr("0x2A4D", "HID Report", &["read", "notify"], "00000400", "NKRO 90Hz Polling")],
                    ),
                    battery_svc("45", "69%"),
                ],
            },
            Seed {
                address: "D0:8A:55:77:8E:3C",
                name: "Logitech MX Master 3S",
                category: "mouse",
                transport: "ble",
                bluetooth_version: "5.0",
                paired: true,
                connected: false,
                favorite: false,
                base_rssi: -46,
                battery: Some(84),
                radar_angle_deg: 342,
                supports_audio: false,
                codec: "SBC",
                supported_codecs: vec![],
                routing: None,
                volume: None,
                discoverable_only: false,
                gatt_services: vec![svc(
                    "0x1812",
                    "Human Interface Device",
                    vec![chr("0x2A4D", "HID Report", &["read", "notify"], "0100FF", "8000 DPI 125Hz")],
                )],
            },
            Seed {
                address: "F0:13:C3:18:62:9F",
                name: "Polar H10 Sensor",
                category: "sensor",
                transport: "ble",
                bluetooth_version: "5.0",
                paired: true,
                connected: false,
                favorite: false,
                base_rssi: -60,
                battery: Some(72),
                radar_angle_deg: 185,
                supports_audio: false,
                codec: "SBC",
                supported_codecs: vec![],
                routing: None,
                volume: None,
                discoverable_only: false,
                gatt_services: vec![
                    svc(
                        "0x180D",
                        "Heart Rate",
                        vec![chr("0x2A37", "Heart Rate Measurement", &["notify"], "0048", "72 bpm (RR 833ms)")],
                    ),
                    svc(
                        "0x180F",
                        "Battery Service",
                        vec![chr("0x2A19", "Battery Level", &["read"], "48", "72%")],
                    ),
                ],
            },
            Seed {
                address: "64:A2:F9:31:AA:07",
                name: "Marshall Emberton II",
                category: "speaker",
                transport: "dual",
                bluetooth_version: "5.1",
                paired: false,
                connected: false,
                favorite: false,
                base_rssi: -68,
                battery: Some(58),
                radar_angle_deg: 122,
                supports_audio: true,
                codec: "SBC",
                supported_codecs: vec!["SBC"],
                routing: Some("stereo"),
                volume: Some(75.0),
                discoverable_only: true,
                gatt_services: vec![svc(
                    "0x180F",
                    "Battery Service",
                    vec![chr("0x2A19", "Battery Level", &["read"], "3A", "58%")],
                )],
            },
            Seed {
                address: "C4:9D:ED:88:12:F4",
                name: "Xbox Wireless Controller",
                category: "gamepad",
                transport: "ble",
                bluetooth_version: "5.1",
                paired: false,
                connected: false,
                favorite: false,
                base_rssi: -61,
                battery: Some(90),
                radar_angle_deg: 205,
                supports_audio: false,
                codec: "SBC",
                supported_codecs: vec![],
                routing: None,
                volume: None,
                discoverable_only: true,
                gatt_services: vec![svc(
                    "0x1812",
                    "Human Interface Device",
                    vec![chr("0x2A4D", "Gamepad HID", &["read", "notify"], "008080", "Low-Latency BLE HID")],
                )],
            },
        ]
    })
}

struct VirtualState {
    devices: Vec<Json>,
    base_rssi: HashMap<String, i64>,
    clock_skew_seed: HashMap<String, f64>,
    powered: bool,
    discovering: bool,
    tick_count: i64,
    scan_generation: u64,
    /// Simulated RF interference level 0.0–1.0 (lab feature).
    interference: f64,
}

pub struct VirtualDriver {
    state: Arc<Mutex<VirtualState>>,
}

impl VirtualDriver {
    pub fn new() -> Self {
        VirtualDriver {
            state: Arc::new(Mutex::new(VirtualState {
                devices: Vec::new(),
                base_rssi: HashMap::new(),
                clock_skew_seed: HashMap::new(),
                powered: true,
                discovering: false,
                tick_count: 0,
                scan_generation: 0,
                interference: 0.0,
            })),
        }
    }

    fn resolve_idx(state: &VirtualState, device_id: &str) -> Option<usize> {
        state
            .devices
            .iter()
            .position(|d| d.dev_id() == device_id)
            .or_else(|| {
                let normalized = normalize_mac(device_id);
                state.devices.iter().position(|d| d.dev_id() == normalized)
            })
    }

    fn insert_seed(state: &mut VirtualState, seed: &Seed, now: i64) {
        let spec = codec_spec(seed.codec);
        let mac = normalize_mac(seed.address);
        state.base_rssi.insert(mac.clone(), seed.base_rssi);
        // Realistic ±18 ppm quartz oscillator drift per hardware device
        let code15 = mac.chars().nth(15).map(|c| c as i64).unwrap_or(0);
        let skew = ((code15 % 37) - 18) as f64 * 0.9;
        state.clock_skew_seed.insert(mac.clone(), skew);

        let history: Vec<Json> = (0..16)
            .map(|idx| {
                let wave = ((idx as f64) * 0.65 + seed.radar_angle_deg as f64).sin() * 2.2;
                let rssi = js_round(seed.base_rssi as f64 + wave);
                let mut sample = Json::new_obj();
                sample.obj_set("timestamp", Json::Num((now - (16 - idx) * 2000) as f64));
                sample.obj_set("rssi", Json::Num(rssi));
                sample.obj_set(
                    "jitterMs",
                    Json::Num(if seed.connected {
                        round2_display(spec.typical_jitter_ms + (idx as f64).cos() * 0.4).max(0.4)
                    } else {
                        0.0
                    }),
                );
                sample.obj_set("driftPpm", Json::Num(if seed.connected { round2_display(skew) } else { 0.0 }));
                sample.obj_set(
                    "packetLossPct",
                    Json::Num(if seed.connected {
                        round2_display((0.06 + (idx as f64).sin().abs() * 0.08).max(0.0))
                    } else {
                        0.0
                    }),
                );
                sample
            })
            .collect();

        let intrinsic = if seed.supports_audio { spec.base_latency_ms } else { 0.0 };
        let audio = audio_state(
            seed.supports_audio,
            seed.volume.unwrap_or(80.0),
            seed.routing.unwrap_or("stereo"),
            seed.codec,
            &seed.supported_codecs,
            intrinsic,
            intrinsic,
            if seed.connected { skew } else { 0.0 },
        );

        let mut dev = Json::new_obj();
        dev.obj_set("id", Json::str(mac.clone()));
        dev.obj_set("address", Json::str(mac.clone()));
        dev.obj_set("name", Json::str(seed.name));
        dev.obj_set("vendor", Json::str(lookup_vendor(&mac)));
        dev.obj_set("category", Json::str(seed.category));
        dev.obj_set("transport", Json::str(seed.transport));
        dev.obj_set("bluetoothVersion", Json::str(seed.bluetooth_version));
        dev.obj_set("paired", Json::Bool(seed.paired));
        dev.obj_set("trusted", Json::Bool(seed.paired));
        dev.obj_set("favorite", Json::Bool(seed.favorite));
        dev.obj_set("connected", Json::Bool(seed.connected));
        dev.obj_set("phase", Json::str(if seed.connected { "connected" } else { "disconnected" }));
        dev.obj_set("phaseProgress", Json::Num(if seed.connected { 100.0 } else { 0.0 }));
        dev.obj_set("rssi", Json::Num(seed.base_rssi as f64));
        dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(seed.base_rssi as f64)));
        dev.obj_set(
            "batteryLevel",
            seed.battery.map(|b| Json::Num(b as f64)).unwrap_or(Json::Null),
        );
        dev.obj_set(
            "linkQuality",
            Json::Num(if seed.connected {
                clamp(js_round((seed.base_rssi as f64 + 100.0) * 1.8), 72.0, 99.0)
            } else {
                0.0
            }),
        );
        dev.obj_set("jitterMs", Json::Num(if seed.connected { spec.typical_jitter_ms } else { 0.0 }));
        dev.obj_set("packetLossPct", Json::Num(if seed.connected { 0.08 } else { 0.0 }));
        dev.obj_set(
            "bitrateKbps",
            Json::Num(if seed.connected && seed.supports_audio {
                spec.bitrate_kbps
            } else if seed.connected {
                16.0
            } else {
                0.0
            }),
        );
        dev.obj_set(
            "connectedAt",
            if seed.connected {
                Json::Num((now - 145_000) as f64)
            } else {
                Json::Null
            },
        );
        dev.obj_set("lastSeenAt", Json::Num(now as f64));
        dev.obj_set("radarAngleDeg", Json::Num(seed.radar_angle_deg as f64));
        dev.obj_set("audio", audio);
        dev.obj_set("proximity", proximity_state(-60.0, -88.0));
        dev.obj_set("gattServices", Json::Arr(seed.gatt_services.clone()));
        dev.obj_set("telemetry", Json::Arr(history));

        upsert_device(&mut state.devices, dev);
    }
}

impl BluetoothDriver for VirtualDriver {
    fn mode(&self) -> &'static str {
        "virtual"
    }

    fn audio_backend(&self) -> String {
        AUDIO_BACKEND.to_string()
    }

    fn driver_notes(&self) -> Vec<String> {
        DRIVER_NOTES.iter().map(|s| s.to_string()).collect()
    }

    fn initialize(&self) -> Result<(), String> {
        let now = now_ms();
        let mut state = self.state.lock().unwrap();
        for seed in seed_devices().iter() {
            if seed.discoverable_only {
                continue;
            }
            Self::insert_seed(&mut state, seed, now);
        }
        Ok(())
    }

    fn shutdown(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.scan_generation += 1;
        state.discovering = false;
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
        let state = self.state.lock().unwrap();
        adapter_info(
            "virtual-hci0",
            "PolyBlue Virtual BT 5.4 Controller",
            "B8:27:EB:54:00:01",
            virtual_platform(),
            "virtual",
            false,
            AUDIO_BACKEND,
            state.powered,
            state.discovering,
            "5.4",
            true,
            &state.devices,
        )
    }

    fn set_powered(&self, powered: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.powered = powered;
        if !powered {
            state.scan_generation += 1;
            state.discovering = false;
            for dev in state.devices.iter_mut() {
                dev.obj_set("connected", Json::Bool(false));
                dev.obj_set("phase", Json::str("disconnected"));
                dev.obj_set("phaseProgress", Json::Num(0.0));
                dev.obj_set("bitrateKbps", Json::Num(0.0));
                dev.obj_set("connectedAt", Json::Null);
            }
        }
        Ok(())
    }

    fn start_scan(&self, duration_ms: i64) -> Result<(), String> {
        let (generation, undiscovered): (u64, Vec<&'static Seed>) = {
            let mut state = self.state.lock().unwrap();
            if !state.powered {
                return Err("Bluetooth adapter is powered off".to_string());
            }
            state.scan_generation += 1;
            let generation = state.scan_generation;
            state.discovering = true;
            let undiscovered: Vec<&'static Seed> = seed_devices()
                .iter()
                .filter(|s| {
                    let mac = normalize_mac(s.address);
                    !state.devices.iter().any(|d| d.dev_id() == mac)
                })
                .collect();
            (generation, undiscovered)
        };

        let clamped_ms = duration_ms.clamp(1000, 15000);
        let shared = Arc::clone(&self.state);
        std::thread::Builder::new()
            .name("polyblue-virtual-scan".to_string())
            .spawn(move || {
                let started = Instant::now();
                for (idx, seed) in undiscovered.iter().enumerate() {
                    let deadline = started + Duration::from_millis(650 * (idx as u64 + 1));
                    let now = Instant::now();
                    if deadline > now {
                        std::thread::sleep(deadline - now);
                    }
                    let mut state = shared.lock().unwrap();
                    if state.scan_generation != generation || !state.discovering {
                        return;
                    }
                    Self::insert_seed(&mut state, seed, now_ms());
                }
                let deadline = started + Duration::from_millis(clamped_ms as u64);
                let now = Instant::now();
                if deadline > now {
                    std::thread::sleep(deadline - now);
                }
                let mut state = shared.lock().unwrap();
                if state.scan_generation == generation {
                    state.discovering = false;
                }
            })
            .ok();
        Ok(())
    }

    fn stop_scan(&self) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.scan_generation += 1;
        state.discovering = false;
        Ok(())
    }

    fn get_devices(&self) -> Vec<Json> {
        self.state.lock().unwrap().devices.clone()
    }

    fn pair_device(&self, device_id: &str) -> Result<Json, String> {
        let mut state = self.state.lock().unwrap();
        let idx = Self::resolve_idx(&state, device_id)
            .ok_or_else(|| format!("Device {} not found", device_id))?;
        state.devices[idx].obj_set("paired", Json::Bool(true));
        state.devices[idx].obj_set("trusted", Json::Bool(true));
        Ok(state.devices[idx].clone())
    }

    fn connect_device(&self, device_id: &str, on_phase: PhaseCallback) -> Result<Json, String> {
        {
            let state = self.state.lock().unwrap();
            if !state.powered {
                return Err("Bluetooth adapter is powered off".to_string());
            }
            let idx = Self::resolve_idx(&state, device_id)
                .ok_or_else(|| format!("Device {} not found", device_id))?;
            if state.devices[idx].dev_connected() {
                return Ok(state.devices[idx].clone());
            }
        }

        const STAGES: &[(&str, i64, u64)] = &[
            ("paging", 22, 160),
            ("authenticating", 48, 170),
            ("negotiating", 74, 180),
            ("syncing", 92, 150),
        ];
        for (phase, progress, wait_ms) in STAGES {
            {
                let mut state = self.state.lock().unwrap();
                if !state.powered {
                    return Err("Bluetooth adapter powered off during connection".to_string());
                }
                let idx = Self::resolve_idx(&state, device_id)
                    .ok_or_else(|| format!("Device {} not found", device_id))?;
                state.devices[idx].obj_set("phase", Json::str(*phase));
                state.devices[idx].obj_set("phaseProgress", Json::Num(*progress as f64));
            }
            on_phase(phase, *progress);
            std::thread::sleep(Duration::from_millis(*wait_ms));
        }

        let result = {
            let mut state = self.state.lock().unwrap();
            let idx = Self::resolve_idx(&state, device_id)
                .ok_or_else(|| format!("Device {} not found", device_id))?;
            let dev = &mut state.devices[idx];
            let codec = dev
                .get("audio")
                .and_then(|a| a.get("codec"))
                .and_then(|v| v.as_str())
                .unwrap_or("SBC")
                .to_string();
            let tier_mode = dev
                .get("audio")
                .and_then(|a| a.get("qualityTier"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let (_lat, tier_jitter, tier_bitrate, _air) =
                effective_codec_params(&codec, tier_mode.as_deref().unwrap_or("auto"));
            let supports_audio = dev.audio_supports_audio();
            let rssi = dev.get("rssi").and_then(|v| v.as_f64()).unwrap_or(-60.0);

            dev.obj_set("paired", Json::Bool(true));
            dev.obj_set("trusted", Json::Bool(true));
            dev.obj_set("connected", Json::Bool(true));
            dev.obj_set("phase", Json::str("connected"));
            dev.obj_set("phaseProgress", Json::Num(100.0));
            if let Json::Obj(entries) = dev {
                entries.retain(|(k, _)| k != "lastError");
            }
            dev.obj_set("connectedAt", Json::Num(now_ms() as f64));
            dev.obj_set("bitrateKbps", Json::Num(if supports_audio { tier_bitrate } else { 16.0 }));
            dev.obj_set("linkQuality", Json::Num(clamp(js_round((rssi + 100.0) * 1.8), 76.0, 99.0)));
            dev.obj_set("jitterMs", Json::Num(if supports_audio { tier_jitter } else { 1.1 }));
            dev.obj_set("packetLossPct", Json::Num(0.06));
            dev.clone()
        };
        on_phase("connected", 100);
        Ok(result)
    }

    fn disconnect_device(&self, device_id: &str) -> Result<Json, String> {
        {
            let mut state = self.state.lock().unwrap();
            let idx = Self::resolve_idx(&state, device_id)
                .ok_or_else(|| format!("Device {} not found", device_id))?;
            state.devices[idx].obj_set("phase", Json::str("disconnecting"));
        }
        std::thread::sleep(Duration::from_millis(120));
        let mut state = self.state.lock().unwrap();
        let idx = Self::resolve_idx(&state, device_id)
            .ok_or_else(|| format!("Device {} not found", device_id))?;
        let dev = &mut state.devices[idx];
        dev.obj_set("connected", Json::Bool(false));
        dev.obj_set("phase", Json::str("disconnected"));
        dev.obj_set("phaseProgress", Json::Num(0.0));
        dev.obj_set("bitrateKbps", Json::Num(0.0));
        dev.obj_set("jitterMs", Json::Num(0.0));
        dev.obj_set("packetLossPct", Json::Num(0.0));
        dev.obj_set("linkQuality", Json::Num(0.0));
        dev.obj_set("connectedAt", Json::Null);
        crate::domain::audio_set(dev, "appliedDelayMs", Json::Num(0.0));
        crate::domain::audio_set(dev, "phaseDeltaMs", Json::Num(0.0));
        Ok(dev.clone())
    }

    fn remove_device(&self, device_id: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if let Some(idx) = Self::resolve_idx(&state, device_id) {
            let dev = state.devices.remove(idx);
            let id = dev.dev_id();
            state.base_rssi.remove(&id);
            state.clock_skew_seed.remove(&id);
        }
        Ok(())
    }

    fn set_device_volume(&self, device_id: &str, volume: f64, muted: bool) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if let Some(idx) = Self::resolve_idx(&state, device_id) {
            let clamped = clamp(js_round(volume), 0.0, 100.0);
            crate::domain::audio_set(&mut state.devices[idx], "volume", Json::Num(clamped));
            crate::domain::audio_set(&mut state.devices[idx], "muted", Json::Bool(muted));
        }
        Ok(())
    }

    fn set_device_codec(&self, device_id: &str, codec: &str) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let Some(idx) = Self::resolve_idx(&state, device_id) else {
            return Ok(());
        };
        if !state.devices[idx].audio_supports_audio() {
            return Ok(());
        }
        // Respect the device's current quality tier when re-negotiating.
        let tier_mode = state.devices[idx]
            .get("audio")
            .and_then(|a| a.get("qualityTier"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let (latency, jitter, bitrate, _air) =
            effective_codec_params(codec, tier_mode.as_deref().unwrap_or("auto"));
        let connected = state.devices[idx].dev_connected();
        crate::domain::audio_set(&mut state.devices[idx], "codec", Json::str(codec));
        crate::domain::audio_set(
            &mut state.devices[idx],
            "intrinsicLatencyMs",
            Json::Num(latency),
        );
        if connected {
            state.devices[idx].obj_set("bitrateKbps", Json::Num(bitrate));
            state.devices[idx].obj_set("jitterMs", Json::Num(jitter));
        }
        Ok(())
    }

    fn set_device_codec_quality(
        &self,
        device_id: &str,
        codec: &str,
        quality_mode: &str,
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        let Some(idx) = Self::resolve_idx(&state, device_id) else {
            return Ok(());
        };
        if !state.devices[idx].audio_supports_audio() {
            return Ok(());
        }
        let (latency, jitter, bitrate, _air) = effective_codec_params(codec, quality_mode);
        crate::domain::audio_set(
            &mut state.devices[idx],
            "codec",
            Json::str(codec),
        );
        crate::domain::audio_set(
            &mut state.devices[idx],
            "qualityTier",
            Json::str(quality_mode),
        );
        crate::domain::audio_set(
            &mut state.devices[idx],
            "intrinsicLatencyMs",
            Json::Num(latency),
        );
        if state.devices[idx].dev_connected() {
            state.devices[idx].obj_set("bitrateKbps", Json::Num(bitrate));
            state.devices[idx].obj_set("jitterMs", Json::Num(jitter));
        }
        Ok(())
    }

    fn set_interference(&self, level: f64) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        state.interference = clamp(level, 0.0, 1.0);
        Ok(())
    }

    fn measure_latency(&self, device_id: &str) -> Result<f64, String> {
        let state = self.state.lock().unwrap();
        let Some(idx) = Self::resolve_idx(&state, device_id) else {
            return Err(format!("Device {} not found", device_id));
        };
        let dev = &state.devices[idx];
        if !dev.audio_supports_audio() {
            return Err(format!(
                "Device {} has no audio output to measure",
                device_id
            ));
        }
        let codec = dev
            .get("audio")
            .and_then(|a| a.get("codec"))
            .and_then(|v| v.as_str())
            .unwrap_or("SBC")
            .to_string();
        let tier_mode = dev
            .get("audio")
            .and_then(|a| a.get("qualityTier"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let (nominal, _j, _b, _a) =
            effective_codec_params(&codec, tier_mode.as_deref().unwrap_or("auto"));
        // Simulated probe: ±3% measurement noise around the nominal point
        // (clock + buffer quantization of a real loopback measurement).
        Ok(crate::domain::round2(nominal * (0.97 + rand_f64() * 0.06)))
    }

    fn apply_sync_delays(
        &self,
        delays_ms: &[(String, f64)],
        routing: &[(String, String)],
    ) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        for (id, delay) in delays_ms {
            if let Some(dev) = state.devices.iter_mut().find(|d| d.dev_id() == *id) {
                crate::domain::audio_set(dev, "appliedDelayMs", Json::Num(*delay));
            }
        }
        for (id, channel) in routing {
            if let Some(dev) = state.devices.iter_mut().find(|d| d.dev_id() == *id) {
                crate::domain::audio_set(dev, "routing", Json::str(channel.as_str()));
            }
        }
        Ok(())
    }

    fn poll_telemetry(&self) -> Result<Vec<Json>, String> {
        let mut state = self.state.lock().unwrap();
        if !state.powered {
            return Ok(state.devices.clone());
        }
        state.tick_count += 1;
        let tick = state.tick_count;
        let interference = state.interference;
        let now = now_ms();

        for idx in 0..state.devices.len() {
            let (id, fallback_base, radar) = {
                let dev = &state.devices[idx];
                (
                    dev.dev_id(),
                    dev.get("rssi").and_then(|v| v.as_f64()).unwrap_or(-60.0) as i64,
                    dev.get("radarAngleDeg").and_then(|v| v.as_f64()).unwrap_or(0.0),
                )
            };
            let base_skew = state.clock_skew_seed.get(&id).copied().unwrap_or(0.0);
            let base = state.base_rssi.get(&id).copied().unwrap_or(fallback_base);
            let dev = &mut state.devices[idx];
            let oscillation = (tick as f64 * 0.45 + radar * 0.08).sin() * 2.5 + (rand_f64() - 0.5) * 1.4;
            // RF interference drags effective signal strength down.
            let rssi =
                js_round(clamp(base as f64 + oscillation - interference * 10.0, -95.0, -32.0)) as i64;
            dev.obj_set("rssi", Json::Num(rssi as f64));
            dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi as f64)));
            dev.obj_set("lastSeenAt", Json::Num(now as f64));

            if dev.dev_connected() {
                let codec = dev
                    .get("audio")
                    .and_then(|a| a.get("codec"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("SBC")
                    .to_string();
                let tier_mode = dev
                    .get("audio")
                    .and_then(|a| a.get("qualityTier"))
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let (_lat, tier_jitter, _br, _air) =
                    effective_codec_params(&codec, tier_mode.as_deref().unwrap_or("auto"));
                let supports_audio = dev.audio_supports_audio();
                let jitter_noise = (rand_f64() - 0.5) * 0.8;
                let jitter_base = if supports_audio { tier_jitter } else { 1.0 };
                // Interference adds bursty jitter on top of the codec base.
                let jitter_base = jitter_base + interference * (3.0 + rand_f64() * 4.0);
                let jitter = round2_display((jitter_base + jitter_noise).max(0.4));
                dev.obj_set("jitterMs", Json::Num(jitter));
                dev.obj_set(
                    "linkQuality",
                    Json::Num(clamp(js_round((rssi as f64 + 100.0) * 1.85), 60.0, 99.0)),
                );
                let loss_base = if rssi < -72 { 0.45 } else { 0.05 };
                // Interference-driven retransmissions: 2.5–4.5% extra loss
                // at full level — enough to trip engine RF protection.
                let loss = round2_display(
                    (loss_base + rand_f64() * 0.08 + interference * (2.5 + rand_f64() * 2.0)).max(0.0),
                );
                dev.obj_set("packetLossPct", Json::Num(loss));

                let measured_skew = round2_display(base_skew + (tick as f64 * 0.3).sin() * 0.4);
                crate::domain::audio_set(dev, "clockDriftPpm", Json::Num(measured_skew));

                // Live Heart Rate sensor simulation (Polar H10)
                if dev.get("category").and_then(|v| v.as_str()) == Some("sensor") {
                    let bpm = js_round(70.0 + (tick as f64 * 0.5).sin() * 6.0) as i64;
                    let rr = js_round(60000.0 / bpm as f64) as i64;
                    if let Some(services) = dev.get_mut("gattServices").and_then(|v| v.as_arr_mut()) {
                        for service in services.iter_mut() {
                            if service.get("uuid").and_then(|v| v.as_str()) == Some("0x180D") {
                                if let Some(chars) = service.get_mut("characteristics").and_then(|v| v.as_arr_mut()) {
                                    if let Some(first) = chars.first_mut() {
                                        first.obj_set("valueHex", Json::str(format!("00{:02X}", bpm)));
                                        first.obj_set(
                                            "valueDecoded",
                                            Json::str(format!("{} bpm (RR {}ms)", bpm, rr)),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }

            let sample = {
                let mut s = Json::new_obj();
                s.obj_set("timestamp", Json::Num(now as f64));
                s.obj_set("rssi", Json::Num(rssi as f64));
                s.obj_set(
                    "jitterMs",
                    dev.get("jitterMs").cloned().unwrap_or(Json::Num(0.0)),
                );
                s.obj_set(
                    "driftPpm",
                    dev.get("audio")
                        .and_then(|a| a.get("clockDriftPpm"))
                        .cloned()
                        .unwrap_or(Json::Num(0.0)),
                );
                s.obj_set(
                    "packetLossPct",
                    dev.get("packetLossPct").cloned().unwrap_or(Json::Num(0.0)),
                );
                s
            };
            if let Some(telemetry) = dev.get_mut("telemetry").and_then(|v| v.as_arr_mut()) {
                telemetry.push(sample);
                let len = telemetry.len();
                if len > 40 {
                    telemetry.drain(..len - 40);
                }
            }
        }

        Ok(state.devices.clone())
    }

    fn register_external_device(&self, input: &Json) -> Result<Json, String> {
        let now = now_ms();
        let id = input
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let address = match input.get("address") {
            Some(Json::Str(s)) => s.clone(),
            _ => "FE:ED:00:00:00:01".to_string(),
        };
        let rssi = input.get("rssi").and_then(|v| v.as_f64()).unwrap_or(-50.0);
        let name = input.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();

        let mut state = self.state.lock().unwrap();
        let existing = state.devices.iter().find(|d| d.dev_id() == id).cloned();
        let existing_favorite = existing
            .as_ref()
            .and_then(|d| d.get("favorite"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let radar_angle = existing
            .as_ref()
            .and_then(|d| d.get("radarAngleDeg"))
            .and_then(|v| v.as_f64())
            .map(|n| n as i64)
            .unwrap_or_else(|| (rand_f64() * 360.0).floor() as i64);

        let vendor = match input.get("vendor") {
            Some(Json::Str(s)) => s.clone(),
            _ => "Web Bluetooth BLE".to_string(),
        };
        let category = match input.get("category") {
            Some(Json::Str(s)) => s.clone(),
            _ => "sensor".to_string(),
        };
        let connected = match input.get("connected") {
            Some(Json::Bool(b)) => *b,
            _ => true,
        };
        let battery = match input.get("batteryLevel") {
            Some(Json::Num(n)) => Json::Num(*n),
            _ => Json::Null,
        };
        let gatt = match input.get("gattServices") {
            Some(Json::Arr(items)) => Json::Arr(items.clone()),
            _ => Json::Arr(vec![]),
        };

        let mut audio = Json::new_obj();
        audio.obj_set("supportsAudio", Json::Bool(false));
        audio.obj_set("volume", Json::Num(80.0));
        audio.obj_set("muted", Json::Bool(false));
        audio.obj_set("solo", Json::Bool(false));
        audio.obj_set("routing", Json::str("stereo"));
        audio.obj_set("eq", flat_eq());
        audio.obj_set("codec", Json::str("LC3"));
        audio.obj_set("supportedCodecs", Json::Arr(vec![]));
        audio.obj_set("intrinsicLatencyMs", Json::Num(0.0));
        audio.obj_set("manualOffsetMs", Json::Num(0.0));
        audio.obj_set("appliedDelayMs", Json::Num(0.0));
        audio.obj_set("effectiveLatencyMs", Json::Num(0.0));
        audio.obj_set("clockDriftPpm", Json::Num(0.0));
        audio.obj_set("phaseDeltaMs", Json::Num(0.0));

        let mut telemetry_sample = Json::new_obj();
        telemetry_sample.obj_set("timestamp", Json::Num(now as f64));
        telemetry_sample.obj_set("rssi", Json::Num(rssi));
        telemetry_sample.obj_set("jitterMs", Json::Num(1.2));
        telemetry_sample.obj_set("driftPpm", Json::Num(0.0));
        telemetry_sample.obj_set("packetLossPct", Json::Num(0.02));

        let mut dev = Json::new_obj();
        dev.obj_set("id", Json::str(id.clone()));
        dev.obj_set("address", Json::str(address));
        dev.obj_set("name", Json::str(name));
        dev.obj_set("vendor", Json::str(vendor));
        dev.obj_set("category", Json::str(category));
        dev.obj_set("transport", Json::str("ble"));
        dev.obj_set("bluetoothVersion", Json::str("5.3"));
        dev.obj_set("paired", Json::Bool(true));
        dev.obj_set("trusted", Json::Bool(true));
        dev.obj_set("favorite", Json::Bool(existing_favorite));
        dev.obj_set("connected", Json::Bool(connected));
        dev.obj_set("phase", Json::str("connected"));
        dev.obj_set("phaseProgress", Json::Num(100.0));
        dev.obj_set("rssi", Json::Num(rssi));
        dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi)));
        dev.obj_set("batteryLevel", battery);
        dev.obj_set("linkQuality", Json::Num(95.0));
        dev.obj_set("jitterMs", Json::Num(1.2));
        dev.obj_set("packetLossPct", Json::Num(0.02));
        dev.obj_set("bitrateKbps", Json::Num(24.0));
        dev.obj_set("connectedAt", Json::Num(now as f64));
        dev.obj_set("lastSeenAt", Json::Num(now as f64));
        dev.obj_set("radarAngleDeg", Json::Num(radar_angle as f64));
        dev.obj_set("audio", audio);
        dev.obj_set("proximity", proximity_state(-62.0, -88.0));
        dev.obj_set("gattServices", gatt);
        dev.obj_set("telemetry", Json::Arr(vec![telemetry_sample]));

        state.base_rssi.insert(id.clone(), rssi as i64);
        upsert_device(&mut state.devices, dev.clone());
        Ok(dev)
    }

    fn create_device(&self, input: &Json) -> Result<Json, String> {
        let name = input
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            return Err("Device name is required".to_string());
        }
        let category_raw = input
            .get("category")
            .and_then(|v| v.as_str())
            .unwrap_or("speaker")
            .trim()
            .to_lowercase();
        let category = match category_raw.as_str() {
            "speaker" | "headphones" | "buds" | "earbuds" | "soundbar" | "unknown" => {
                category_raw.clone()
            }
            _ => "speaker".to_string(),
        };
        let rssi = input
            .get("rssi")
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite())
            .map(|n| clamp(n, -95.0, -30.0))
            .unwrap_or(-58.0);
        let now = now_ms();
        let mut state = self.state.lock().unwrap();

        // Generate a unique locally-administered MAC for the new device.
        let mac = loop {
            let octet = |shift: u32| -> u64 {
                (((now as u64) >> shift) ^ ((rand_f64() * 65536.0) as u64)) & 0xff
            };
            let candidate = format!(
                "F2:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                octet(0),
                octet(8),
                octet(16),
                octet(24),
                octet(5)
            );
            if !state.devices.iter().any(|d| d.dev_id() == candidate) {
                break normalize_mac(&candidate);
            }
        };

        let codec = "SBC";
        let supported: Vec<&str> = vec!["SBC", "AAC"];
        let spec = codec_spec(codec);
        let skew = ((rand_f64() * 36.0) - 18.0).round() * 0.9;
        state.base_rssi.insert(mac.clone(), rssi as i64);
        state.clock_skew_seed.insert(mac.clone(), skew);

        let history: Vec<Json> = (0..8)
            .map(|idx| {
                let mut sample = Json::new_obj();
                sample.obj_set("timestamp", Json::Num((now - (8 - idx) * 2000) as f64));
                sample.obj_set("rssi", Json::Num(rssi));
                sample.obj_set("jitterMs", Json::Num(0.0));
                sample.obj_set("driftPpm", Json::Num(0.0));
                sample.obj_set("packetLossPct", Json::Num(0.0));
                sample
            })
            .collect();

        let audio = audio_state(
            true,
            80.0,
            "stereo",
            codec,
            &supported,
            spec.base_latency_ms,
            spec.base_latency_ms,
            0.0,
        );

        let radar_angle = (rand_f64() * 360.0).floor() as i64;
        let mut dev = Json::new_obj();
        dev.obj_set("id", Json::str(mac.clone()));
        dev.obj_set("address", Json::str(mac.clone()));
        dev.obj_set("name", Json::str(name));
        dev.obj_set("vendor", Json::str("PolyBlue Virtual"));
        dev.obj_set("category", Json::str(category));
        dev.obj_set("transport", Json::str("dual"));
        dev.obj_set("bluetoothVersion", Json::str("5.4"));
        dev.obj_set("paired", Json::Bool(true));
        dev.obj_set("trusted", Json::Bool(true));
        dev.obj_set("favorite", Json::Bool(false));
        dev.obj_set("connected", Json::Bool(false));
        dev.obj_set("phase", Json::str("disconnected"));
        dev.obj_set("phaseProgress", Json::Num(0.0));
        dev.obj_set("rssi", Json::Num(rssi));
        dev.obj_set("estimatedDistanceM", Json::Num(estimate_distance_meters(rssi)));
        dev.obj_set("batteryLevel", Json::Num(85.0));
        dev.obj_set("linkQuality", Json::Num(0.0));
        dev.obj_set("jitterMs", Json::Num(0.0));
        dev.obj_set("packetLossPct", Json::Num(0.0));
        dev.obj_set("bitrateKbps", Json::Num(0.0));
        dev.obj_set("connectedAt", Json::Null);
        dev.obj_set("lastSeenAt", Json::Num(now as f64));
        dev.obj_set("radarAngleDeg", Json::Num(radar_angle as f64));
        dev.obj_set("audio", audio);
        dev.obj_set("proximity", proximity_state(-60.0, -88.0));
        dev.obj_set("gattServices", Json::Arr(vec![battery_svc("55", "85%")]));
        dev.obj_set("telemetry", Json::Arr(history));

        upsert_device(&mut state.devices, dev.clone());
        Ok(dev)
    }
}

impl Default for VirtualDriver {
    fn default() -> Self {
        Self::new()
    }
}
