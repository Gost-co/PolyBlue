//! Persistent state (`state.json`) mirroring `engine/store.ts` field-for-field:
//! settings, sync options, device scenes (groups), per-device prefs, and the
//! last-connected id list — with the same sanitizers, defaults, 160ms write
//! coalescing, and atomic temp-file+rename writes.

use crate::domain::{eq_preset, is_valid_codec, is_valid_quality_mode, js_round, new_group_id, now_ms};
use crate::json::Json;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

const VALID_DRIVERS: &[&str] = &["auto", "linux", "windows", "macos", "virtual"];
const VALID_ACCENTS: &[&str] = &["cyan", "emerald", "violet", "amber", "rose"];
const VALID_ROUTING: &[&str] = &["stereo", "left", "right", "mono", "subwoofer"];

// ---------------------------------------------------------------------------
// Sanitizer primitives (store.ts: clampFinite / clampFiniteStep / isPlainObject)
// ---------------------------------------------------------------------------

fn is_plain_object(v: &Json) -> bool {
    matches!(v, Json::Obj(_))
}

fn finite_num(v: Option<&Json>) -> Option<f64> {
    match v {
        Some(Json::Num(n)) if n.is_finite() => Some(*n),
        _ => None,
    }
}

/// `Math.max(min, Math.min(max, Math.round(value)))` with fallback.
fn clamp_finite(v: Option<&Json>, fallback: f64, min: f64, max: f64) -> f64 {
    match finite_num(v) {
        Some(n) => js_round(n).max(min).min(max),
        None => fallback,
    }
}

/// `Math.max(min, Math.min(max, Math.round(value / step) * step))` with fallback.
fn clamp_finite_step(v: Option<&Json>, fallback: f64, min: f64, max: f64, step: f64) -> f64 {
    match finite_num(v) {
        Some(n) => (js_round(n / step) * step).max(min).min(max),
        None => fallback,
    }
}

fn str_field(v: &Json, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn bool_or(v: Option<&Json>, fallback: bool) -> bool {
    match v {
        Some(Json::Bool(b)) => *b,
        _ => fallback,
    }
}

// ---------------------------------------------------------------------------
// Sanitizers
// ---------------------------------------------------------------------------

pub fn sanitize_equalizer_bands(raw: Option<&Json>) -> Option<Json> {
    let raw = raw?;
    if !is_plain_object(raw) {
        return None;
    }
    let preset_raw = str_field(raw, "preset");
    let preset = match preset_raw.as_deref() {
        Some(p) if p == "custom" || eq_preset(p).is_some() => p.to_string(),
        _ => "custom".to_string(),
    };
    let mut eq = Json::new_obj();
    eq.obj_set("preset", Json::str(preset));
    eq.obj_set("bassDb", Json::Num(clamp_finite_step(raw.get("bassDb"), 0.0, -12.0, 12.0, 0.5)));
    eq.obj_set("midDb", Json::Num(clamp_finite_step(raw.get("midDb"), 0.0, -12.0, 12.0, 0.5)));
    eq.obj_set("trebleDb", Json::Num(clamp_finite_step(raw.get("trebleDb"), 0.0, -12.0, 12.0, 0.5)));
    Some(eq)
}

/// Imported profiles are untrusted local JSON. Sanitize every scene so a
/// malformed member can never reach the render layer.
pub fn sanitize_group_members(raw: Option<&Json>) -> Vec<Json> {
    let arr = match raw {
        Some(Json::Arr(items)) => items,
        _ => return Vec::new(),
    };
    let mut members = Vec::new();
    for entry in arr {
        if !is_plain_object(entry) {
            continue;
        }
        let device_id = str_field(entry, "deviceId").unwrap_or_default();
        let device_id = device_id.trim().to_string();
        if device_id.is_empty() {
            continue;
        }
        let routing_raw = str_field(entry, "routing").unwrap_or_default();
        let routing = if VALID_ROUTING.contains(&routing_raw.as_str()) {
            routing_raw
        } else {
            "stereo".to_string()
        };
        let codec = str_field(entry, "codec").filter(|c| is_valid_codec(c));
        let eq = sanitize_equalizer_bands(entry.get("eq"));

        let mut member = Json::new_obj();
        member.obj_set("deviceId", Json::str(device_id));
        member.obj_set("volume", Json::Num(clamp_finite(entry.get("volume"), 80.0, 0.0, 100.0)));
        member.obj_set("routing", Json::str(routing));
        member.obj_set(
            "manualOffsetMs",
            Json::Num(clamp_finite_step(entry.get("manualOffsetMs"), 0.0, -250.0, 250.0, 0.1)),
        );
        if let Some(codec) = codec {
            member.obj_set("codec", Json::str(codec));
        }
        if let Some(eq) = eq {
            member.obj_set("eq", eq);
        }
        members.push(member);
    }
    members
}

pub fn sanitize_group(raw: Option<&Json>) -> Option<Json> {
    let raw = raw?;
    if !is_plain_object(raw) {
        return None;
    }
    let members = sanitize_group_members(raw.get("members"));
    if members.is_empty() {
        return None;
    }
    let now = now_ms();
    let name_raw = str_field(raw, "name").unwrap_or_default();
    let name = if name_raw.trim().is_empty() {
        "Untitled Scene".to_string()
    } else {
        name_raw.trim().to_string()
    };
    let id_raw = str_field(raw, "id").unwrap_or_default();
    let id = if id_raw.trim().is_empty() {
        new_group_id(now)
    } else {
        id_raw.trim().to_string()
    };
    let accent_raw = str_field(raw, "accent").unwrap_or_default();
    let accent = if VALID_ACCENTS.contains(&accent_raw.as_str()) {
        accent_raw
    } else {
        "cyan".to_string()
    };
    let description = str_field(raw, "description").unwrap_or_default();
    let created_at = match finite_num(raw.get("createdAt")) {
        Some(n) if n > 0.0 => Json::Num(js_round(n)),
        _ => Json::Num(now as f64),
    };
    let last_activated = match finite_num(raw.get("lastActivatedAt")) {
        Some(n) if n > 0.0 => Json::Num(js_round(n)),
        _ => Json::Null,
    };

    let mut group = Json::new_obj();
    group.obj_set("id", Json::str(id));
    group.obj_set("name", Json::str(name));
    group.obj_set("description", Json::str(description));
    group.obj_set("accent", Json::str(accent));
    group.obj_set("members", Json::Arr(members));
    group.obj_set("createdAt", created_at);
    group.obj_set("lastActivatedAt", last_activated);
    Some(group)
}

fn sanitize_groups(raw: Option<&Json>, fallback: &[Json]) -> Vec<Json> {
    match raw {
        Some(Json::Arr(items)) => items.iter().filter_map(|item| sanitize_group(Some(item))).collect(),
        _ => fallback.to_vec(),
    }
}

fn sanitize_device_prefs(raw: Option<&Json>) -> Json {
    let mut prefs = Json::new_obj();
    let entries = match raw {
        Some(Json::Obj(entries)) => entries,
        _ => return prefs,
    };
    for (device_id, value) in entries {
        if device_id.trim().is_empty() || !is_plain_object(value) {
            continue;
        }
        let mut pref = Json::new_obj();
        if let Some(alias) = str_field(value, "alias") {
            let trimmed = alias.trim().to_string();
            if !trimmed.is_empty() {
                pref.obj_set("alias", Json::str(trimmed));
            }
        }
        if let Some(Json::Bool(b)) = value.get("favorite") {
            pref.obj_set("favorite", Json::Bool(*b));
        }
        if finite_num(value.get("volume")).is_some() {
            pref.obj_set("volume", Json::Num(clamp_finite(value.get("volume"), 80.0, 0.0, 100.0)));
        }
        if let Some(routing) = str_field(value, "routing") {
            if VALID_ROUTING.contains(&routing.as_str()) {
                pref.obj_set("routing", Json::str(routing));
            }
        }
        if finite_num(value.get("manualOffsetMs")).is_some() {
            pref.obj_set(
                "manualOffsetMs",
                Json::Num(clamp_finite_step(value.get("manualOffsetMs"), 0.0, -250.0, 250.0, 0.1)),
            );
        }
        if let Some(codec) = str_field(value, "codec") {
            if is_valid_codec(&codec) {
                pref.obj_set("codec", Json::str(codec));
            }
        }
        if let Some(qm) = str_field(value, "qualityMode") {
            if is_valid_quality_mode(&qm) {
                pref.obj_set("qualityMode", Json::str(qm));
            }
        }
        if let Some(m) = finite_num(value.get("measuredLatencyMs")) {
            if (5.0..=500.0).contains(&m) {
                pref.obj_set("measuredLatencyMs", Json::Num(m));
            }
        }
        // Calibration timestamp (epoch ms) so freshness/staleness survives
        // restarts; only meaningful alongside a measured latency.
        if let Some(ts) = finite_num(value.get("measuredAtMs")) {
            if ts > 0.0 {
                pref.obj_set("measuredAtMs", Json::Num(ts));
            }
        }
        if let Some(eq) = sanitize_equalizer_bands(value.get("eq")) {
            pref.obj_set("eq", eq);
        }
        if let Some(prox) = value.get("proximity") {
            if is_plain_object(prox) {
                let mut p = Json::new_obj();
                p.obj_set("enabled", Json::Bool(bool_or(prox.get("enabled"), false)));
                p.obj_set(
                    "autoConnectRssi",
                    Json::Num(clamp_finite(prox.get("autoConnectRssi"), -60.0, -90.0, -30.0)),
                );
                p.obj_set(
                    "autoDisconnectRssi",
                    Json::Num(clamp_finite(prox.get("autoDisconnectRssi"), -88.0, -100.0, -55.0)),
                );
                p.obj_set("autoReconnect", Json::Bool(bool_or(prox.get("autoReconnect"), true)));
                pref.obj_set("proximity", p);
            }
        }
        if let Some(entries) = pref.as_obj() {
            if !entries.is_empty() {
                prefs.obj_set(device_id.trim(), pref);
            }
        }
    }
    prefs
}

fn sanitize_settings(raw: Option<&Json>, fallback: &Json) -> Json {
    let fb_mode = fallback
        .get("driverMode")
        .and_then(|v| v.as_str())
        .unwrap_or("auto")
        .to_string();
    let mode_raw = raw.and_then(|r| str_field(r, "driverMode"));
    let mode = match mode_raw {
        Some(m) if VALID_DRIVERS.contains(&m.as_str()) => m,
        _ => fb_mode,
    };
    let fb_lan = fallback.get("lanRemoteEnabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let fb_stagger = fallback.get("staggerPagingMs").and_then(|v| v.as_f64()).unwrap_or(140.0);
    let fb_reconnect = fallback
        .get("autoReconnectOnStartup")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let fb_watchdog = fallback.get("watchdogIntervalMs").and_then(|v| v.as_f64()).unwrap_or(2200.0);

    let mut s = Json::new_obj();
    s.obj_set("driverMode", Json::str(mode));
    s.obj_set("lanRemoteEnabled", Json::Bool(bool_or(raw.and_then(|r| r.get("lanRemoteEnabled")), fb_lan)));
    s.obj_set(
        "staggerPagingMs",
        Json::Num(clamp_finite(raw.and_then(|r| r.get("staggerPagingMs")), fb_stagger, 40.0, 600.0)),
    );
    s.obj_set(
        "autoReconnectOnStartup",
        Json::Bool(bool_or(raw.and_then(|r| r.get("autoReconnectOnStartup")), fb_reconnect)),
    );
    s.obj_set(
        "watchdogIntervalMs",
        Json::Num(clamp_finite(raw.and_then(|r| r.get("watchdogIntervalMs")), fb_watchdog, 1000.0, 30000.0)),
    );
    let fb_cal = fallback
        .get("autoCalibrateOnConnect")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    s.obj_set(
        "autoCalibrateOnConnect",
        Json::Bool(bool_or(raw.and_then(|r| r.get("autoCalibrateOnConnect")), fb_cal)),
    );
    let fb_safety = fallback
        .get("autoSafetyBuffer")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    s.obj_set(
        "autoSafetyBuffer",
        Json::Bool(bool_or(raw.and_then(|r| r.get("autoSafetyBuffer")), fb_safety)),
    );
    s
}

fn sanitize_sync_options(raw: Option<&Json>, fallback: &Json) -> Json {
    let fb = |k: &str, d: bool| fallback.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
    let fbf = |k: &str, d: f64| fallback.get(k).and_then(|v| v.as_f64()).unwrap_or(d);
    let mut s = Json::new_obj();
    s.obj_set("enabled", Json::Bool(bool_or(raw.and_then(|r| r.get("enabled")), fb("enabled", true))));
    s.obj_set("autoAlign", Json::Bool(bool_or(raw.and_then(|r| r.get("autoAlign")), fb("autoAlign", true))));
    s.obj_set(
        "driftCorrection",
        Json::Bool(bool_or(raw.and_then(|r| r.get("driftCorrection")), fb("driftCorrection", true))),
    );
    s.obj_set(
        "safetyBufferMs",
        Json::Num(clamp_finite(raw.and_then(|r| r.get("safetyBufferMs")), fbf("safetyBufferMs", 12.0), 0.0, 80.0)),
    );
    s.obj_set(
        "masterVolume",
        Json::Num(clamp_finite(raw.and_then(|r| r.get("masterVolume")), fbf("masterVolume", 82.0), 0.0, 100.0)),
    );
    s.obj_set("linkedVolume", Json::Bool(bool_or(raw.and_then(|r| r.get("linkedVolume")), fb("linkedVolume", true))));
    s
}

// ---------------------------------------------------------------------------
// Defaults
// ---------------------------------------------------------------------------

fn member(device_id: &str, volume: f64, routing: &str, offset: f64, codec: Option<&str>) -> Json {
    let mut m = Json::new_obj();
    m.obj_set("deviceId", Json::str(device_id));
    m.obj_set("volume", Json::Num(volume));
    m.obj_set("routing", Json::str(routing));
    m.obj_set("manualOffsetMs", Json::Num(offset));
    if let Some(codec) = codec {
        m.obj_set("codec", Json::str(codec));
    }
    m
}

fn group(id: &str, name: &str, description: &str, accent: &str, members: Vec<Json>, created_at: i64, last_activated: Option<i64>) -> Json {
    let mut g = Json::new_obj();
    g.obj_set("id", Json::str(id));
    g.obj_set("name", Json::str(name));
    g.obj_set("description", Json::str(description));
    g.obj_set("accent", Json::str(accent));
    g.obj_set("members", Json::Arr(members));
    g.obj_set("createdAt", Json::Num(created_at as f64));
    g.obj_set(
        "lastActivatedAt",
        last_activated.map(|t| Json::Num(t as f64)).unwrap_or(Json::Null),
    );
    g
}

pub fn default_groups(now: i64) -> Vec<Json> {
    vec![
        group(
            "grp-cinema-duo",
            "Cinema Night Duo",
            "Simultaneous dual-headphone listening locked to 0.0 ms phase difference",
            "cyan",
            vec![
                member("7C:96:D2:4A:1B:88", 82.0, "stereo", 0.0, Some("LDAC")),
                member("40:98:AD:9E:33:12", 78.0, "stereo", 0.0, Some("LC3")),
            ],
            now - 86_400_000 * 5,
            Some(now - 180_000),
        ),
        group(
            "grp-party-stereo",
            "Split Stereo Speakers",
            "Turns two independent Bluetooth speakers into a synced Left / Right stereo stage",
            "emerald",
            vec![
                member("58:FC:C6:81:F0:2A", 88.0, "left", 0.0, Some("AAC")),
                member("E8:AB:FA:55:19:7D", 88.0, "right", 0.0, Some("AAC")),
            ],
            now - 86_400_000 * 3,
            None,
        ),
        group(
            "grp-workstation",
            "Focus Workstation",
            "Low-latency headphones + BLE keyboard, mouse, and biometric sensor",
            "violet",
            vec![
                member("2C:41:A1:67:C4:09", 74.0, "stereo", 0.0, Some("APTX_LL")),
                member("DC:2C:26:A3:44:10", 0.0, "stereo", 0.0, None),
                member("D0:8A:55:77:8E:3C", 0.0, "stereo", 0.0, None),
            ],
            now - 86_400_000 * 2,
            None,
        ),
    ]
}

pub fn create_default_state() -> Json {
    let now = now_ms();
    let mut settings = Json::new_obj();
    settings.obj_set("driverMode", Json::str("auto"));
    settings.obj_set("lanRemoteEnabled", Json::Bool(true));
    settings.obj_set("staggerPagingMs", Json::Num(140.0));
    settings.obj_set("autoReconnectOnStartup", Json::Bool(true));
    settings.obj_set("watchdogIntervalMs", Json::Num(2200.0));
    settings.obj_set("autoCalibrateOnConnect", Json::Bool(false));
    settings.obj_set("autoSafetyBuffer", Json::Bool(false));

    let mut sync_options = Json::new_obj();
    sync_options.obj_set("enabled", Json::Bool(true));
    sync_options.obj_set("autoAlign", Json::Bool(true));
    sync_options.obj_set("driftCorrection", Json::Bool(true));
    sync_options.obj_set("safetyBufferMs", Json::Num(12.0));
    sync_options.obj_set("masterVolume", Json::Num(82.0));
    sync_options.obj_set("linkedVolume", Json::Bool(true));

    let mut state = Json::new_obj();
    state.obj_set("version", Json::Num(1.0));
    state.obj_set("settings", settings);
    state.obj_set("syncOptions", sync_options);
    state.obj_set("groups", Json::Arr(default_groups(now)));
    state.obj_set("devicePrefs", Json::new_obj());
    state.obj_set("lastConnectedIds", Json::Arr(vec![]));
    state
}

fn sanitize_loaded(parsed: &Json, defaults: &Json) -> Json {
    let groups_fallback: Vec<Json> = defaults
        .get("groups")
        .and_then(|g| g.as_arr())
        .cloned()
        .unwrap_or_default();
    let last_ids: Vec<Json> = match parsed.get("lastConnectedIds") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter(|x| matches!(x, Json::Str(s) if !s.is_empty()))
            .cloned()
            .collect(),
        _ => Vec::new(),
    };
    let mut state = Json::new_obj();
    state.obj_set("version", Json::Num(1.0));
    state.obj_set(
        "settings",
        sanitize_settings(parsed.get("settings"), defaults.get("settings").unwrap()),
    );
    state.obj_set(
        "syncOptions",
        sanitize_sync_options(parsed.get("syncOptions"), defaults.get("syncOptions").unwrap()),
    );
    state.obj_set("groups", Json::Arr(sanitize_groups(parsed.get("groups"), &groups_fallback)));
    state.obj_set("devicePrefs", sanitize_device_prefs(parsed.get("devicePrefs")));
    state.obj_set("lastConnectedIds", Json::Arr(last_ids));
    state
}

// ---------------------------------------------------------------------------
// Pretty printing (JSON.stringify(state, null, 2) parity)
// ---------------------------------------------------------------------------

fn pretty(v: &Json, indent: usize) -> String {
    match v {
        Json::Obj(entries) => {
            if entries.is_empty() {
                return "{}".to_string();
            }
            let pad = "  ".repeat(indent + 1);
            let closing = "  ".repeat(indent);
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, val)| format!("{}{}: {}", pad, Json::Str(k.clone()).to_string_compact(), pretty(val, indent + 1)))
                .collect();
            format!("{{\n{}\n{}}}", inner.join(",\n"), closing)
        }
        Json::Arr(items) => {
            if items.is_empty() {
                return "[]".to_string();
            }
            let pad = "  ".repeat(indent + 1);
            let closing = "  ".repeat(indent);
            let inner: Vec<String> = items.iter().map(|item| format!("{}{}", pad, pretty(item, indent + 1))).collect();
            format!("[\n{}\n{}]", inner.join(",\n"), closing)
        }
        _ => v.to_string_compact(),
    }
}

// ---------------------------------------------------------------------------
// StateStore
// ---------------------------------------------------------------------------

struct Shared {
    state: Mutex<Json>,
    dirty: Mutex<bool>,
    cond: Condvar,
    stop: AtomicBool,
}

pub struct StateStore {
    file_path: PathBuf,
    shared: Arc<Shared>,
}

fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h);
        }
    }
    if let Ok(u) = std::env::var("USERPROFILE") {
        if !u.is_empty() {
            return PathBuf::from(u);
        }
    }
    PathBuf::from(".")
}

fn default_base_dir() -> PathBuf {
    match std::env::var_os("POLYBLUE_DATA_DIR") {
        Some(v) => PathBuf::from(v),
        None => home_dir().join(".config").join("polyblue"),
    }
}

impl StateStore {
    pub fn new(custom_dir: Option<PathBuf>) -> StateStore {
        let base_dir = custom_dir.unwrap_or_else(default_base_dir);
        let file_path = base_dir.join("state.json");
        let state = Self::load(&file_path);
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            dirty: Mutex::new(false),
            cond: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let writer_shared = Arc::clone(&shared);
        let writer_path = file_path.clone();
        std::thread::Builder::new()
            .name("polyblue-store-writer".to_string())
            .spawn(move || writer_loop(writer_shared, writer_path))
            .ok();
        StateStore { file_path, shared }
    }

    fn load(file_path: &Path) -> Json {
        let defaults = create_default_state();
        if let Ok(raw) = std::fs::read_to_string(file_path) {
            if let Ok(parsed) = Json::parse(&raw) {
                return sanitize_loaded(&parsed, &defaults);
            }
        }
        defaults
    }

    pub fn get(&self) -> Json {
        self.shared.state.lock().unwrap().clone()
    }

    /// Clones only one top-level subtree (hot path for per-request settings
    /// lookups — avoids deep-cloning the whole persisted state).
    pub fn get_field(&self, key: &str) -> Option<Json> {
        self.shared.state.lock().unwrap().get(key).cloned()
    }

    /// Serializes one top-level subtree compactly without cloning it.
    /// Writes `fallback` when the key is absent.
    pub fn serialize_field(&self, key: &str, out: &mut String, fallback: &str) {
        let state = self.shared.state.lock().unwrap();
        match state.get(key) {
            Some(v) => v.write_compact(out),
            None => out.push_str(fallback),
        }
    }

    /// Mutate the persisted state in place. Call `save` afterwards (same
    /// contract as the TS store where mutations go through `store.get()`).
    pub fn update<F: FnOnce(&mut Json)>(&self, f: F) {
        let mut state = self.shared.state.lock().unwrap();
        f(&mut state);
    }

    fn write_atomic(path: &Path, snapshot: &Json) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let tmp_path = {
            let mut s = path.as_os_str().to_os_string();
            s.push(format!(".tmp-{}", std::process::id()));
            PathBuf::from(s)
        };
        let content = pretty(snapshot, 0);
        let write_result = (|| -> std::io::Result<()> {
            let mut file = std::fs::File::create(&tmp_path)?;
            file.write_all(content.as_bytes())?;
            file.sync_all().ok();
            std::fs::rename(&tmp_path, path)
        })();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
    }

    fn write_now(&self) {
        {
            let mut dirty = self.shared.dirty.lock().unwrap();
            *dirty = false;
        }
        let snapshot = self.shared.state.lock().unwrap().clone();
        Self::write_atomic(&self.file_path, &snapshot);
    }

    /// Coalesces rapid mutations (slider drags) so disk I/O never stalls the
    /// request path, while guaranteeing persistence within 160ms.
    pub fn save(&self, immediate: bool) {
        if immediate {
            self.write_now();
            return;
        }
        {
            let mut dirty = self.shared.dirty.lock().unwrap();
            *dirty = true;
        }
        self.shared.cond.notify_one();
    }

    pub fn flush(&self) {
        let is_dirty = *self.shared.dirty.lock().unwrap();
        if is_dirty {
            self.write_now();
        }
    }

    pub fn export_config(&self) -> Json {
        self.get()
    }

    pub fn import_config(&self, incoming: &Json) -> Json {
        let defaults = create_default_state();
        let current = self.get();
        let current_groups: Vec<Json> = current
            .get("groups")
            .and_then(|g| g.as_arr())
            .cloned()
            .unwrap_or_default();
        let current_last = current
            .get("lastConnectedIds")
            .cloned()
            .unwrap_or_else(|| Json::Arr(vec![]));

        let last_ids = match incoming.get("lastConnectedIds") {
            Some(Json::Arr(items)) => Json::Arr(
                items
                    .iter()
                    .filter(|x| matches!(x, Json::Str(s) if !s.is_empty()))
                    .cloned()
                    .collect(),
            ),
            _ => current_last,
        };

        let mut state = Json::new_obj();
        state.obj_set("version", Json::Num(1.0));
        state.obj_set(
            "settings",
            sanitize_settings(incoming.get("settings"), defaults.get("settings").unwrap()),
        );
        state.obj_set(
            "syncOptions",
            sanitize_sync_options(incoming.get("syncOptions"), defaults.get("syncOptions").unwrap()),
        );
        state.obj_set("groups", Json::Arr(sanitize_groups(incoming.get("groups"), &current_groups)));
        state.obj_set("devicePrefs", sanitize_device_prefs(incoming.get("devicePrefs")));
        state.obj_set("lastConnectedIds", last_ids);

        {
            let mut slot = self.shared.state.lock().unwrap();
            *slot = state;
        }
        self.save(true);
        self.get()
    }

    pub fn reset(&self) -> Json {
        {
            let mut slot = self.shared.state.lock().unwrap();
            *slot = create_default_state();
        }
        self.save(true);
        self.get()
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }
}

impl Drop for StateStore {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.cond.notify_all();
    }
}

fn writer_loop(shared: Arc<Shared>, path: PathBuf) {
    loop {
        {
            let mut dirty = shared.dirty.lock().unwrap();
            while !*dirty {
                if shared.stop.load(Ordering::Relaxed) {
                    return;
                }
                dirty = shared.cond.wait(dirty).unwrap();
            }
            if shared.stop.load(Ordering::Relaxed) {
                return;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(160));
        let still_dirty = *shared.dirty.lock().unwrap();
        if !still_dirty {
            continue;
        }
        let snapshot = shared.state.lock().unwrap().clone();
        {
            let mut dirty = shared.dirty.lock().unwrap();
            *dirty = false;
        }
        StateStore::write_atomic(&path, &snapshot);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::now_ms;

    #[test]
    fn defaults_have_expected_shape() {
        let s = create_default_state();
        assert_eq!(s.get("version").and_then(|v| v.as_f64()), Some(1.0));
        let settings = s.get("settings").unwrap();
        assert_eq!(settings.get("driverMode").and_then(|v| v.as_str()), Some("auto"));
        assert_eq!(settings.get("staggerPagingMs").and_then(|v| v.as_f64()), Some(140.0));
        let sync = s.get("syncOptions").unwrap();
        assert_eq!(sync.get("safetyBufferMs").and_then(|v| v.as_f64()), Some(12.0));
        assert_eq!(sync.get("masterVolume").and_then(|v| v.as_f64()), Some(82.0));
        let groups = s.get("groups").unwrap().as_arr().unwrap();
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[1].get("id").and_then(|v| v.as_str()), Some("grp-party-stereo"));
        let members = groups[1].get("members").unwrap().as_arr().unwrap();
        assert_eq!(members[0].get("routing").and_then(|v| v.as_str()), Some("left"));
        assert_eq!(members[1].get("routing").and_then(|v| v.as_str()), Some("right"));
    }

    #[test]
    fn sanitize_group_members_clamps_and_drops_junk() {
        let raw = Json::parse(
            r#"[
              {"deviceId":" AA:BB:CC:DD:EE:FF ","volume":250,"routing":"surround","manualOffsetMs":999.97,"codec":"OPUS","eq":{"preset":"bogus","bassDb":99,"midDb":-99,"trebleDb":1.3}},
              "junk",
              {"deviceId":"","volume":10},
              {"deviceId":"11:22:33:44:55:66","volume":-5,"routing":"mono","manualOffsetMs":-300,"codec":"LDAC"}
            ]"#,
        )
        .unwrap();
        let members = sanitize_group_members(Some(&raw));
        assert_eq!(members.len(), 2);
        let m0 = &members[0];
        assert_eq!(m0.get("deviceId").and_then(|v| v.as_str()), Some("AA:BB:CC:DD:EE:FF"));
        assert_eq!(m0.get("volume").and_then(|v| v.as_f64()), Some(100.0));
        assert_eq!(m0.get("routing").and_then(|v| v.as_str()), Some("stereo"));
        assert_eq!(m0.get("manualOffsetMs").and_then(|v| v.as_f64()), Some(250.0));
        assert!(m0.get("codec").is_none());
        let eq = m0.get("eq").unwrap();
        assert_eq!(eq.get("preset").and_then(|v| v.as_str()), Some("custom"));
        assert_eq!(eq.get("bassDb").and_then(|v| v.as_f64()), Some(12.0));
        assert_eq!(eq.get("midDb").and_then(|v| v.as_f64()), Some(-12.0));
        assert_eq!(eq.get("trebleDb").and_then(|v| v.as_f64()), Some(1.5));
        let m1 = &members[1];
        assert_eq!(m1.get("volume").and_then(|v| v.as_f64()), Some(0.0));
        assert_eq!(m1.get("manualOffsetMs").and_then(|v| v.as_f64()), Some(-250.0));
        assert_eq!(m1.get("codec").and_then(|v| v.as_str()), Some("LDAC"));
    }

    #[test]
    fn sanitize_prefs_and_settings() {
        let raw = Json::parse(
            r#"{"AA:BB:CC:DD:EE:FF":{"alias":"  Desk cans ","favorite":true,"volume":101.6,"routing":"left","codec":"NOPE","qualityMode":"high","proximity":{"enabled":true,"autoConnectRssi":-120,"autoDisconnectRssi":-10}},"empty":{},"CC:DD:EE:FF:00:11":{"qualityMode":"ludicrous-max"}}"#,
        )
        .unwrap();
        let prefs = sanitize_device_prefs(Some(&raw));
        let p = prefs.get("AA:BB:CC:DD:EE:FF").unwrap();
        assert_eq!(p.get("alias").and_then(|v| v.as_str()), Some("Desk cans"));
        assert_eq!(p.get("volume").and_then(|v| v.as_f64()), Some(100.0));
        assert!(p.get("codec").is_none());
        assert_eq!(p.get("qualityMode").and_then(|v| v.as_str()), Some("high"));
        assert!(prefs.get("CC:DD:EE:FF:00:11").is_none());
        let prox = p.get("proximity").unwrap();
        assert_eq!(prox.get("autoConnectRssi").and_then(|v| v.as_f64()), Some(-90.0));
        assert_eq!(prox.get("autoDisconnectRssi").and_then(|v| v.as_f64()), Some(-55.0));
        assert_eq!(prox.get("autoReconnect").and_then(|v| v.as_bool()), Some(true));
        assert!(prefs.get("empty").is_none());

        let defaults = create_default_state();
        let bad = Json::parse(r#"{"driverMode":"bogus","staggerPagingMs":99999,"watchdogIntervalMs":5}"#).unwrap();
        let s = sanitize_settings(Some(&bad), defaults.get("settings").unwrap());
        assert_eq!(s.get("driverMode").and_then(|v| v.as_str()), Some("auto"));
        assert_eq!(s.get("staggerPagingMs").and_then(|v| v.as_f64()), Some(600.0));
        assert_eq!(s.get("watchdogIntervalMs").and_then(|v| v.as_f64()), Some(1000.0));
    }

    #[test]
    fn store_round_trips_and_survives_corruption() {
        let dir = std::env::temp_dir().join(format!("polyblue-store-test-{}", now_ms()));
        let store = StateStore::new(Some(dir.clone()));
        store.update(|s| {
            s.obj_set("lastConnectedIds", Json::Arr(vec![Json::str("AA:BB:CC:DD:EE:FF")]));
        });
        store.save(true);
        assert!(dir.join("state.json").exists());

        let reloaded = StateStore::new(Some(dir.clone()));
        let ids = reloaded.get();
        assert_eq!(
            ids.get("lastConnectedIds").and_then(|v| v.as_arr()).map(|a| a.len()),
            Some(1)
        );

        // Corrupt file -> clean defaults, no panic.
        std::fs::write(dir.join("state.json"), "{not json").unwrap();
        let recovered = StateStore::new(Some(dir.clone()));
        let recovered = recovered.get();
        assert_eq!(recovered.get("version").and_then(|v| v.as_f64()), Some(1.0));
        assert_eq!(
            recovered.get("groups").and_then(|g| g.as_arr()).map(|a| a.len()),
            Some(3)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
