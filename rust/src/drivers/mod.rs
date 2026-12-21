//! Bluetooth driver abstraction mirroring `drivers/types.ts`, plus the
//! shared process/parsing helpers the native drivers need. All drivers are
//! synchronous `&self` objects with interior state locks, so the engine can
//! call them from many threads (parallel multi-connect, telemetry ticks).

pub mod detector;
pub mod native;
pub mod virtual_driver;

use crate::domain::{piconet_budget, DeviceExt};
use crate::json::Json;
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub type PhaseCallback<'a> = &'a (dyn Fn(&str, i64) + Send + Sync);

pub trait BluetoothDriver: Send + Sync {
    fn mode(&self) -> &'static str;
    fn audio_backend(&self) -> String;
    fn driver_notes(&self) -> Vec<String>;

    fn initialize(&self) -> Result<(), String>;
    fn shutdown(&self) -> Result<(), String>;

    fn get_adapter_info(&self) -> Json;
    fn set_powered(&self, powered: bool) -> Result<(), String>;

    fn start_scan(&self, duration_ms: i64) -> Result<(), String>;
    fn stop_scan(&self) -> Result<(), String>;

    fn get_devices(&self) -> Vec<Json>;
    fn connect_device(&self, device_id: &str, on_phase: PhaseCallback) -> Result<Json, String>;
    fn disconnect_device(&self, device_id: &str) -> Result<Json, String>;
    fn pair_device(&self, device_id: &str) -> Result<Json, String>;
    fn remove_device(&self, device_id: &str) -> Result<(), String>;

    fn set_device_volume(&self, device_id: &str, volume: f64, muted: bool) -> Result<(), String>;
    fn set_device_codec(&self, device_id: &str, codec: &str) -> Result<(), String>;

    /// Applies a codec quality-tier change (bitpool / LDAC bitrate mode…)
    /// on top of an already-negotiated codec. Default: no-op — stacks that
    /// negotiate their own parameters (Windows/macOS) simply record the
    /// tier in engine state.
    fn set_device_codec_quality(
        &self,
        _device_id: &str,
        _codec: &str,
        _quality_mode: &str,
    ) -> Result<(), String> {
        Ok(())
    }
    fn apply_sync_delays(
        &self,
        delays_ms: &[(String, f64)],
        routing: &[(String, String)],
    ) -> Result<(), String>;

    fn poll_telemetry(&self) -> Result<Vec<Json>, String>;

    fn register_external_device(&self, _input: &Json) -> Result<Json, String> {
        Err("Current driver does not accept browser-paired external devices directly.".to_string())
    }

    /// Creates a brand-new (audio-capable) device from a name/category.
    /// Real stacks discover hardware instead of inventing it, so only the
    /// virtual lab driver implements this.
    fn create_device(&self, _input: &Json) -> Result<Json, String> {
        Err("Manual device creation is only supported by the Virtual driver.".to_string())
    }

    /// Sets a simulated RF interference level (0.0–1.0) for lab testing.
    /// Only the virtual driver models interference; real stacks are
    /// unaffected (their RF environment is what it is). Default: no-op.
    fn set_interference(&self, _level: f64) -> Result<(), String> {
        Ok(())
    }

    /// Measures a device's true pipeline latency (ms) for calibration.
    /// Default: unsupported — the engine falls back to nominal spec values.
    fn measure_latency(&self, _device_id: &str) -> Result<f64, String> {
        Err("Latency calibration is not supported by this driver.".to_string())
    }

    /// Number of currently connected links (any kind), matching the
    /// `activeLinks` field of `get_adapter_info()`. Drivers override with a
    /// direct count so health checks needn't build a full adapter object
    /// (and run the piconet-budget computation) per request.
    fn active_links(&self) -> i64 {
        self.get_adapter_info()
            .get("activeLinks")
            .and_then(|v| v.as_f64())
            .map(|n| n as i64)
            .unwrap_or(0)
    }
}

/// Runs a command capturing stdout, with a hard timeout (kills on expiry).
/// Mirrors `execFileAsync` semantics: non-zero exit or timeout is an error.
pub fn run_command(cmd: &str, args: &[&str], timeout_ms: u64) -> Result<String, String> {
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Command failed: {} {}\n{}", cmd, args.join(" "), e))?;

    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = out_thread.join();
                    let _ = err_thread.join();
                    return Err(format!("Command failed: {} {}", cmd, args.join(" ")));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = out_thread.join();
                let _ = err_thread.join();
                return Err(format!("Command failed: {} {}\n{}", cmd, args.join(" "), e));
            }
        }
    };
    let stdout = out_thread.join().unwrap_or_default();
    let stderr = err_thread.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(format!("Command failed: {} {}\n{}", cmd, args.join(" "), stderr.trim()))
    }
}

/// Spawns a fire-and-forget child (scan discovery process).
pub fn spawn_detached(cmd: &str, args: &[&str]) -> Option<Child> {
    Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// Builds a HostAdapterInfo object in TS field order, deriving link counts
/// and the piconet budget from the device list.
#[allow(clippy::too_many_arguments)]
pub fn adapter_info(
    id: &str,
    name: &str,
    address: &str,
    platform: &str,
    driver: &str,
    hardware_detected: bool,
    audio_backend: &str,
    powered: bool,
    discovering: bool,
    bluetooth_version: &str,
    le_audio_supported: bool,
    devices: &[Json],
) -> Json {
    let active_links = devices.iter().filter(|d| d.dev_connected()).count();
    let active_audio_links = devices
        .iter()
        .filter(|d| d.dev_connected() && d.audio_supports_audio())
        .count();
    let (load_pct, total_bitrate, warning) = piconet_budget(devices);

    let mut a = Json::new_obj();
    a.obj_set("id", Json::str(id));
    a.obj_set("name", Json::str(name));
    a.obj_set("address", Json::str(address));
    a.obj_set("platform", Json::str(platform));
    a.obj_set("driver", Json::str(driver));
    a.obj_set("hardwareDetected", Json::Bool(hardware_detected));
    a.obj_set("audioBackend", Json::str(audio_backend));
    a.obj_set("powered", Json::Bool(powered));
    a.obj_set("discovering", Json::Bool(discovering));
    a.obj_set("bluetoothVersion", Json::str(bluetooth_version));
    a.obj_set("leAudioSupported", Json::Bool(le_audio_supported));
    a.obj_set("maxSimultaneousLinks", Json::Num(7.0));
    a.obj_set("activeLinks", Json::Num(active_links as f64));
    a.obj_set("activeAudioLinks", Json::Num(active_audio_links as f64));
    a.obj_set("piconetLoadPct", Json::Num(load_pct as f64));
    a.obj_set("totalBitrateKbps", Json::Num(total_bitrate as f64));
    a.obj_set(
        "airtimeWarning",
        warning.map(Json::str).unwrap_or(Json::Null),
    );
    a
}

/// Upserts a device into an insertion-ordered device list (JS Map semantics:
/// replacing an existing key keeps its original position).
pub fn upsert_device(devices: &mut Vec<Json>, dev: Json) {
    let id = dev.dev_id();
    if let Some(slot) = devices.iter_mut().find(|d| d.dev_id() == id) {
        *slot = dev;
    } else {
        devices.push(dev);
    }
}

pub fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let hay = haystack.as_bytes();
    let needle = needle.as_bytes();
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (0..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()].eq_ignore_ascii_case(needle))
}

/// Finds the first `XX:XX:XX:XX:XX:XX` MAC inside a string.
pub fn find_mac(text: &str) -> Option<String> {
    let b = text.as_bytes();
    if b.len() < 17 {
        return None;
    }
    let mut i = 0;
    while i + 17 <= b.len() {
        let mut ok = true;
        for g in 0..6 {
            let base = i + g * 3;
            if !b[base].is_ascii_hexdigit() || !b[base + 1].is_ascii_hexdigit() {
                ok = false;
                break;
            }
            if g < 5 && b[base + 2] != b':' {
                ok = false;
                break;
            }
        }
        if ok {
            return Some(text[i..i + 17].to_string());
        }
        i += 1;
    }
    None
}

/// Extracts the rest-of-line value after `Key:` (first occurrence, trimmed),
/// mirroring the TS regex `/Key:\s+(.+)/` captures used for bluetoothctl.
pub fn btctl_value(out: &str, key: &str) -> Option<String> {
    let needle = format!("{}:", key);
    let idx = find_ci(out, &needle)?;
    let rest = &out[idx + needle.len()..];
    let line_end = rest.find('\n').unwrap_or(rest.len());
    Some(rest[..line_end].trim().to_string())
}

pub fn btctl_yes(out: &str, key: &str) -> bool {
    match btctl_value(out, key) {
        Some(v) => v.to_lowercase().starts_with("yes"),
        None => false,
    }
}

pub fn btctl_yes_no(out: &str, key: &str) -> Option<bool> {
    let v = btctl_value(out, key)?.to_lowercase();
    if v.starts_with("yes") {
        Some(true)
    } else if v.starts_with("no") {
        Some(false)
    } else {
        None
    }
}

/// Parses `RSSI:` values like `RSSI: -52` or `RSSI: 0xffffffd4 (-44)`.
pub fn btctl_rssi(out: &str) -> Option<i64> {
    let idx = find_ci(out, "RSSI:")?;
    let mut rest = out[idx + 5..].trim_start();
    // Optional `0x<hex> (` prefix group.
    if rest.len() > 2 && (rest.starts_with("0x") || rest.starts_with("0X")) {
        let after = &rest[2..];
        let hex_len = after.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        if hex_len > 0 {
            let tail = after[hex_len..].trim_start();
            if let Some(stripped) = tail.strip_prefix('(') {
                rest = stripped;
            }
        }
    }
    let rest = rest.trim_start();
    let mut end = 0;
    let bytes = rest.as_bytes();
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
    rest[..end].parse::<i64>().ok()
}

/// Parses `Battery Percentage: 0x64 (100)`.
pub fn btctl_battery(out: &str) -> Option<i64> {
    let idx = find_ci(out, "Battery Percentage:")?;
    let rest = &out[idx + "Battery Percentage:".len()..];
    let open = rest.find('(')?;
    let close = rest[open..].find(')')? + open;
    let digits: String = rest[open + 1..close].chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    // Ensure the text before '(' looks like a hex value (TS regex requires it).
    let before = rest[..open].trim().to_lowercase();
    if before.len() <= 2 || !before.starts_with("0x") {
        return None;
    }
    digits.parse::<i64>().ok()
}

/// Parses `UUID: Audio Sink (0000110b-0000-1000-8000-00805f9b34fb)` lines.
pub fn btctl_uuids(out: &str) -> Vec<(String, String)> {
    let mut uuids = Vec::new();
    for line in out.lines() {
        let Some(pos) = find_ci(line, "UUID:") else {
            continue;
        };
        let rest = line[pos + 5..].trim();
        let Some(open) = rest.rfind('(') else {
            continue;
        };
        if !rest.ends_with(')') {
            continue;
        }
        let name = rest[..open].trim().to_string();
        let uuid = rest[open + 1..rest.len() - 1].trim().to_lowercase();
        if !uuid.is_empty() && uuid.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
            uuids.push((name, uuid));
        }
    }
    uuids
}

// ---------------------------------------------------------------------------
// Category inference (per-driver variants from the TS drivers)
// ---------------------------------------------------------------------------

pub fn infer_category_linux(icon: &str, name: &str) -> &'static str {
    let hay = format!("{} {}", icon, name).to_lowercase();
    if hay.contains("earbud") || hay.contains("airpods") || hay.contains("buds") {
        "earbuds"
    } else if hay.contains("headphone") || hay.contains("headset") || hay.contains("wh-1000") || hay.contains("quietcomfort") {
        "headphones"
    } else if hay.contains("soundbar") {
        "soundbar"
    } else if hay.contains("speaker") || hay.contains("audio-card") || hay.contains("jbl") || hay.contains("boom") {
        "speaker"
    } else if hay.contains("keyboard") {
        "keyboard"
    } else if hay.contains("mouse") {
        "mouse"
    } else if hay.contains("gaming") || hay.contains("gamepad") || hay.contains("controller") {
        "gamepad"
    } else if hay.contains("watch") || hay.contains("band") {
        "wearable"
    } else if hay.contains("heart") || hay.contains("sensor") {
        "sensor"
    } else if hay.contains("phone") {
        "phone"
    } else {
        "unknown"
    }
}

pub fn infer_category_windows(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    if lower.contains("airpods") || lower.contains("buds") || lower.contains("earbud") {
        "earbuds"
    } else if lower.contains("headphone") || lower.contains("headset") || lower.contains("wh-1000") || lower.contains("qc") {
        "headphones"
    } else if lower.contains("soundbar") {
        "soundbar"
    } else if lower.contains("speaker") || lower.contains("jbl") || lower.contains("bose") || lower.contains("boom") {
        "speaker"
    } else if lower.contains("keyboard") {
        "keyboard"
    } else if lower.contains("mouse") {
        "mouse"
    } else if lower.contains("xbox") || lower.contains("controller") || lower.contains("gamepad") {
        "gamepad"
    } else if lower.contains("watch") || lower.contains("band") {
        "wearable"
    } else {
        "unknown"
    }
}

pub fn infer_category_macos(minor_type: &str, name: &str) -> &'static str {
    let hay = format!("{} {}", minor_type, name).to_lowercase();
    if hay.contains("airpods") || hay.contains("buds") {
        "earbuds"
    } else if hay.contains("headphone") || hay.contains("headset") {
        "headphones"
    } else if hay.contains("speaker") || hay.contains("homepod") || hay.contains("jbl") {
        "speaker"
    } else if hay.contains("keyboard") {
        "keyboard"
    } else if hay.contains("mouse") || hay.contains("trackpad") {
        "mouse"
    } else if hay.contains("gamepad") || hay.contains("controller") {
        "gamepad"
    } else {
        "unknown"
    }
}

pub fn is_audio_category(category: &str) -> bool {
    matches!(category, "headphones" | "earbuds" | "speaker" | "soundbar")
}

/// Path to a bundled helper script next to the executable layout
/// (`<exe>/../../../scripts/<name>` in repo builds), best-effort.
pub fn helper_script_path(name: &str) -> String {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join("../../../scripts").join(name);
            return candidate.to_string_lossy().into_owned();
        }
    }
    format!("scripts/{}", name)
}
