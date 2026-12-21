//! PolyBlueEngine — a faithful port of `engine/connection-manager.ts`.
//!
//! The TS engine is single-threaded async; here the engine state lives behind
//! a mutex with short critical sections, drivers are `Arc<dyn BluetoothDriver>`
//! (callable without holding the engine lock), connects run on per-device
//! worker threads with the same stagger semantics, and a telemetry thread
//! replaces the `setInterval` watchdog.

use crate::domain::{
    audio_get_f64, audio_set, base_latency_ms, best_free_tier, clamp, codec_spec, codec_tier,
    compute_sync_plan,
    drift_compensation_ms, effective_codec_params, eq_obj, eq_preset, format_num, is_valid_quality_mode,
    js_round, new_group_id, now_ms, proximity_state, round2, DeviceExt, KalmanDriftEstimator,
};
use crate::drivers::detector::{probe_environment, EnvironmentProbe};
use crate::drivers::native::{LinuxDriver, MacOSDriver, WindowsDriver};
use crate::drivers::virtual_driver::VirtualDriver;
use crate::drivers::{upsert_device, BluetoothDriver};
use crate::json::Json;
use crate::store::{sanitize_group_members, StateStore};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, Weak};

const VALID_ROUTING: &[&str] = &["stereo", "left", "right", "mono", "subwoofer"];
const VALID_DRIVERS: &[&str] = &["auto", "linux", "windows", "macos", "virtual"];

fn finite(v: Option<&Json>) -> Option<f64> {
    match v {
        Some(Json::Num(n)) if n.is_finite() => Some(*n),
        _ => None,
    }
}

fn remove_key(obj: &mut Json, key: &str) {
    if let Json::Obj(entries) = obj {
        entries.retain(|(k, _)| k != key);
    }
}

fn event_obj(ty: &str, payload: Json) -> Json {
    let mut e = Json::new_obj();
    e.obj_set("type", Json::str(ty));
    e.obj_set("payload", payload);
    e
}

fn broadcast(subscribers: &Arc<Mutex<Vec<mpsc::Sender<String>>>>, event: &Json) {
    broadcast_str(subscribers, &event.to_string_compact());
}

/// Sends a pre-serialized event string (hot path for snapshot broadcasts:
/// no JSON tree clone or re-serialization per emit).
fn broadcast_str(subscribers: &Arc<Mutex<Vec<mpsc::Sender<String>>>>, serialized: &str) {
    let mut subs = subscribers.lock().unwrap();
    subs.retain(|tx| tx.send(serialized.to_string()).is_ok());
}

fn dedupe_filter(ids: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for id in ids {
        if id.trim().is_empty() {
            continue;
        }
        if seen.insert(id.clone()) {
            out.push(id.clone());
        }
    }
    out
}

/// One stability-history sample (recorded per telemetry tick).
#[derive(Clone)]
struct StabilitySample {
    ts_ms: i64,
    target_ms: f64,
    phase_error_ms: f64,
    avg_jitter_ms: f64,
    avg_loss_pct: f64,
    confidence: f64,
}

struct Inner {
    devices_cache: Vec<Json>,
    sync_state: Json,
    drift: HashMap<String, KalmanDriftEstimator>,
    /// Accumulated clock-drift phase error per device (ms), integrated from
    /// Kalman-filtered skew each telemetry tick and compensated against the
    /// plan's applied delays so outputs stay phase-locked over time.
    drift_accum: HashMap<String, f64>,
    last_tick_ms: i64,
    /// Simulated RF interference level (lab, virtual driver only).
    lab_interference: f64,
    /// Per-device quality-tier ceilings imposed by RF protection (auto mode).
    tier_cap: HashMap<String, String>,
    rf_bad_ticks: u32,
    rf_good_ticks: u32,
    /// Rolling sync-stability history (last ~180 ticks).
    stability: VecDeque<StabilitySample>,
    safety_bad_ticks: u32,
    safety_good_ticks: u32,
    connecting_ids: HashSet<String>,
    proximity_cooldown: HashMap<String, i64>,
}

/// Group stress snapshot over connected audio outputs:
/// (combined stress, avg |phase error|, avg jitter, avg packet loss).
/// Stress folds phase error with jitter/loss so RF congestion counts even
/// before it shows up as phase drift.
fn group_stress(inner: &Inner) -> (f64, f64, f64, f64) {
    let (mut phase, mut jitter, mut loss, mut n) = (0.0f64, 0.0f64, 0.0f64, 0usize);
    for dev in inner.devices_cache.iter() {
        if dev.dev_connected() && dev.audio_supports_audio() {
            phase += audio_get_f64(dev, "phaseDeltaMs").abs();
            jitter += dev.get("jitterMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
            loss += dev
                .get("packetLossPct")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            n += 1;
        }
    }
    if n == 0 {
        return (0.0, 0.0, 0.0, 0.0);
    }
    let (p, j, l) = (phase / n as f64, jitter / n as f64, loss / n as f64);
    (p + j * 0.25 + l * 0.75, p, j, l)
}

/// A measured latency calibration is considered stale after 30 minutes
/// (codec pipelines, firmware DSP paths, and radio conditions drift over
/// time). Legacy calibrations recorded before 1.3 carry no timestamp and
/// count as stale until refreshed once.
const CALIBRATION_STALE_MS: i64 = 30 * 60 * 1000;

/// Calibration freshness for one device: `(calibrated, ageSecs, stale)`.
/// `ageSecs` is `None` when the calibration predates timestamping.
fn calibration_state(dev: &Json, now: i64) -> (bool, Option<f64>, bool) {
    let audio = dev.get("audio");
    let measured = audio
        .and_then(|a| a.get("measuredLatencyMs"))
        .and_then(|v| v.as_f64());
    match measured {
        None => (false, None, false),
        Some(_) => match audio
            .and_then(|a| a.get("measuredAtMs"))
            .and_then(|v| v.as_f64())
        {
            Some(ts) if ts > 0.0 => {
                let age_ms = (now as f64 - ts).max(0.0);
                (
                    true,
                    Some(round2(age_ms / 1000.0)),
                    age_ms > CALIBRATION_STALE_MS as f64,
                )
            }
            _ => (true, None, true),
        },
    }
}

/// Resolves effective codec quality tiers for connected audio devices.
/// Explicit modes apply as-is; `auto` (the default) picks the
/// highest-fidelity tier that still fits the group's current latency
/// budget, so quality upgrades never raise the sync target. Returns the
/// (deviceId, codec, tierMode) changes for driver application.
fn resolve_quality_tiers(inner: &mut Inner) -> Vec<(String, String, String)> {
    let mut budget = 0.0f64;
    for dev in inner.devices_cache.iter() {
        if dev.dev_connected() && dev.audio_supports_audio() {
            let manual = audio_get_f64(dev, "manualOffsetMs");
            let intrinsic = audio_get_f64(dev, "intrinsicLatencyMs");
            budget = budget.max((intrinsic + manual).max(5.0));
        }
    }
    if budget <= 0.0 {
        return Vec::new();
    }
    let caps = inner.tier_cap.clone();

    let mut changes = Vec::new();
    for dev in inner.devices_cache.iter_mut() {
        if !dev.dev_connected() || !dev.audio_supports_audio() {
            continue;
        }
        let codec = dev
            .get("audio")
            .and_then(|a| a.get("codec"))
            .and_then(|v| v.as_str())
            .unwrap_or("SBC")
            .to_string();
        let spec = codec_spec(&codec);
        let manual = audio_get_f64(dev, "manualOffsetMs");
        let mode = dev
            .get("audio")
            .and_then(|a| a.get("qualityMode"))
            .and_then(|v| v.as_str())
            .filter(|m| is_valid_quality_mode(m))
            .unwrap_or("auto")
            .to_string();

        let (tier_mode, latency, bitrate) = if mode == "auto" {
            match best_free_tier(spec, budget, manual) {
                Some(t) => (
                    t.mode.to_string(),
                    spec.base_latency_ms + t.latency_delta_ms,
                    t.bitrate_kbps,
                ),
                None => {
                    let (lat, _j, br, _a) = effective_codec_params(&codec, "standard");
                    ("standard".to_string(), lat, br)
                }
            }
        } else {
            match codec_tier(&codec, &mode) {
                Some(t) => (mode.clone(), spec.base_latency_ms + t.latency_delta_ms, t.bitrate_kbps),
                None => (mode.clone(), spec.base_latency_ms, spec.bitrate_kbps),
            }
        };

        // RF-protection ceiling (auto mode only): never exceed the cap the
        // protection loop imposed after sustained packet loss.
        let mut tier_mode = tier_mode;
        let mut latency = latency;
        let mut bitrate = bitrate;
        if mode == "auto" {
            if let Some(cap) = caps.get(&dev.dev_id()) {
                let rank = |m: &str| match m {
                    "max" => 2,
                    "high" => 1,
                    _ => 0,
                };
                if rank(&tier_mode) > rank(cap) {
                    let (lat, _j, br, _a) = effective_codec_params(&codec, cap);
                    tier_mode = cap.clone();
                    latency = lat;
                    bitrate = br;
                }
            }
        }
        // A calibrated measurement overrides the nominal tier latency.
        if let Some(m) = dev
            .get("audio")
            .and_then(|a| a.get("measuredLatencyMs"))
            .and_then(|v| v.as_f64())
            .filter(|n| *n >= 5.0 && *n <= 500.0)
        {
            latency = m;
        }

        let cur_tier = dev
            .get("audio")
            .and_then(|a| a.get("qualityTier"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let cur_latency = audio_get_f64(dev, "intrinsicLatencyMs");
        if cur_tier != tier_mode || (cur_latency - latency).abs() > 1e-9 {
            audio_set(dev, "qualityTier", Json::str(tier_mode.as_str()));
            audio_set(dev, "intrinsicLatencyMs", Json::Num(latency));
            dev.obj_set("bitrateKbps", Json::Num(bitrate));
            changes.push((dev.dev_id(), codec.clone(), tier_mode));
        }
    }
    changes
}

pub struct ConnectOutcome {
    pub connected: Vec<String>,
    pub failed: Vec<(String, String)>,
}

impl ConnectOutcome {
    pub fn to_json(&self) -> Json {
        let mut o = Json::new_obj();
        o.obj_set(
            "connected",
            Json::Arr(self.connected.iter().map(|id| Json::str(id.as_str())).collect()),
        );
        o.obj_set(
            "failed",
            Json::Arr(
                self.failed
                    .iter()
                    .map(|(id, error)| {
                        let mut f = Json::new_obj();
                        f.obj_set("id", Json::str(id.as_str()));
                        f.obj_set("error", Json::str(error.as_str()));
                        f
                    })
                    .collect(),
            ),
        );
        o
    }
}

pub struct Engine {
    store: Arc<StateStore>,
    port: i64,
    started_at: i64,
    inner: Arc<Mutex<Inner>>,
    driver_slot: Arc<Mutex<Option<Arc<dyn BluetoothDriver>>>>,
    load_lock: Mutex<()>,
    probe_slot: Mutex<Option<EnvironmentProbe>>,
    subscribers: Arc<Mutex<Vec<mpsc::Sender<String>>>>,
    telemetry_stop: Arc<AtomicBool>,
    telemetry_busy: Arc<AtomicBool>,
    self_ref: Mutex<Option<Weak<Engine>>>,
}

fn node_version_string() -> String {
    match option_env!("POLYBLUE_RUSTC_VERSION") {
        Some(v) => format!("rustc {}", v),
        None => "rustc unknown".to_string(),
    }
}

impl Engine {
    pub fn new_arc(data_dir: Option<PathBuf>, port: i64, forced_driver: Option<&str>) -> Arc<Engine> {
        let store = Arc::new(StateStore::new(data_dir));
        if let Some(forced) = forced_driver {
            store.update(|s| {
                if let Some(settings) = s.get_mut("settings") {
                    settings.obj_set("driverMode", Json::str(forced));
                }
            });
        }
        let saved_sync = store
            .get()
            .get("syncOptions")
            .cloned()
            .unwrap_or_else(Json::new_obj);
        let mut sync_state = Json::new_obj();
        for key in ["enabled", "autoAlign", "driftCorrection", "safetyBufferMs", "masterVolume", "linkedVolume"] {
            if let Some(v) = saved_sync.get(key) {
                sync_state.obj_set(key, v.clone());
            }
        }
        sync_state.obj_set("masterTargetLatencyMs", Json::Num(0.0));
        sync_state.obj_set("maxPhaseErrorMs", Json::Num(0.0));
        sync_state.obj_set("syncLocked", Json::Bool(true));
        sync_state.obj_set("calibratedAt", Json::Null);

        let engine = Arc::new(Engine {
            store,
            port,
            started_at: now_ms(),
            inner: Arc::new(Mutex::new(Inner {
                devices_cache: Vec::new(),
                sync_state,
                drift: HashMap::new(),
                drift_accum: HashMap::new(),
                last_tick_ms: 0,
                lab_interference: 0.0,
                tier_cap: HashMap::new(),
                rf_bad_ticks: 0,
                rf_good_ticks: 0,
                stability: VecDeque::new(),
                safety_bad_ticks: 0,
                safety_good_ticks: 0,
                connecting_ids: HashSet::new(),
                proximity_cooldown: HashMap::new(),
            })),
            driver_slot: Arc::new(Mutex::new(None)),
            load_lock: Mutex::new(()),
            probe_slot: Mutex::new(None),
            subscribers: Arc::new(Mutex::new(Vec::new())),
            telemetry_stop: Arc::new(AtomicBool::new(false)),
            telemetry_busy: Arc::new(AtomicBool::new(false)),
            self_ref: Mutex::new(None),
        });
        *engine.self_ref.lock().unwrap() = Some(Arc::downgrade(&engine));
        engine
    }

    fn strong_self(&self) -> Option<Arc<Engine>> {
        self.self_ref.lock().unwrap().as_ref().and_then(|w| w.upgrade())
    }

    fn driver(&self) -> Result<Arc<dyn BluetoothDriver>, String> {
        self.driver_slot
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| "driver not initialized".to_string())
    }

    pub fn subscribe(&self) -> mpsc::Receiver<String> {
        let (tx, rx) = mpsc::channel::<String>();
        self.subscribers.lock().unwrap().push(tx);
        rx
    }

    fn emit(&self, event: &Json) {
        broadcast(&self.subscribers, event);
    }

    fn log(&self, level: &str, message: &str) {
        let mut payload = Json::new_obj();
        payload.obj_set("timestamp", Json::Num(now_ms() as f64));
        payload.obj_set("level", Json::str(level));
        payload.obj_set("message", Json::str(message));
        self.emit(&event_obj("log", payload));
    }

    fn emit_device_updated(&self, dev: &Json) {
        self.emit(&event_obj("device:updated", dev.clone()));
    }

    fn emit_snapshot(&self) -> Result<(), String> {
        let snap_text = self.snapshot_string()?;
        let frame = format!("{{\"type\":\"snapshot\",\"payload\":{}}}", snap_text);
        broadcast_str(&self.subscribers, &frame);
        Ok(())
    }

    pub fn get_settings(&self) -> Json {
        self.store
            .get_field("settings")
            .unwrap_or_else(Json::new_obj)
    }

    pub fn get_snapshot(&self) -> Result<Json, String> {
        let driver = self.driver()?;
        let adapter = driver.get_adapter_info();
        let (devices, sync) = {
            let inner = self.inner.lock().unwrap();
            (inner.devices_cache.clone(), inner.sync_state.clone())
        };
        let state = self.store.get();
        let settings = state.get("settings").cloned().unwrap_or_else(Json::new_obj);
        let groups = state
            .get("groups")
            .cloned()
            .unwrap_or_else(|| Json::Arr(vec![]));

        let probe = self.probe_slot.lock().unwrap().clone();
        let (platform, os_release, detected_tools, lan_addresses, probe_notes) = match &probe {
            Some(p) => (
                p.platform.clone(),
                p.os_release.clone(),
                p.detected_tools.clone(),
                p.lan_addresses.clone(),
                p.notes.clone(),
            ),
            None => ("other".to_string(), String::new(), Json::new_obj(), Vec::new(), Vec::new()),
        };
        let mut driver_notes = probe_notes;
        driver_notes.extend(driver.driver_notes());

        let mut diagnostics = Json::new_obj();
        diagnostics.obj_set("platform", Json::str(platform));
        diagnostics.obj_set("osRelease", Json::str(os_release));
        diagnostics.obj_set("nodeVersion", Json::str(node_version_string()));
        diagnostics.obj_set(
            "uptimeSec",
            Json::Num(js_round((now_ms() - self.started_at) as f64 / 1000.0)),
        );
        diagnostics.obj_set("detectedTools", detected_tools);
        diagnostics.obj_set(
            "lanAddresses",
            Json::Arr(lan_addresses.iter().map(|a| Json::str(a.as_str())).collect()),
        );
        diagnostics.obj_set("port", Json::Num(self.port as f64));
        diagnostics.obj_set(
            "driverNotes",
            Json::Arr(driver_notes.iter().map(|n| Json::str(n.as_str())).collect()),
        );
        diagnostics.obj_set(
            "labInterference",
            Json::Num(self.inner.lock().unwrap().lab_interference),
        );

        let mut snap = Json::new_obj();
        snap.obj_set("adapter", adapter);
        snap.obj_set("sync", sync);
        snap.obj_set("settings", settings);
        snap.obj_set("devices", Json::Arr(devices));
        snap.obj_set("groups", groups);
        snap.obj_set("diagnostics", diagnostics);
        snap.obj_set("serverTime", Json::Num(now_ms() as f64));
        Ok(snap)
    }

    /// Fast path for `/api/health`: only the four reported fields, no
    /// devices/store deep clones.
    pub fn health_fast(&self) -> Result<(String, i64, bool, i64), String> {
        let driver = self.driver()?;
        // mode() equals the adapter "driver" string for every driver, and
        // links are counted directly — no adapter-info build (or piconet
        // budget computation) per health poll.
        let driver_name = driver.mode().to_string();
        let active_links = driver.active_links();
        let sync_locked = {
            let inner = self.inner.lock().unwrap();
            inner
                .sync_state
                .get("syncLocked")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
        };
        let uptime_sec = js_round((now_ms() - self.started_at) as f64 / 1000.0) as i64;
        Ok((driver_name, active_links, sync_locked, uptime_sec))
    }

    /// Serializes the snapshot directly into one string — devices and sync
    /// state are formatted under the engine lock by reference instead of
    /// deep-cloning the whole JSON tree first. Byte-identical output to
    /// `get_snapshot().to_string_compact()` (same key order).
    pub fn snapshot_string(&self) -> Result<String, String> {
        let driver = self.driver()?;
        let adapter = driver.get_adapter_info();
        let lab_interference = self.inner.lock().unwrap().lab_interference;

        // Store-backed sections first (store lock never nested in engine lock).
        let mut settings_str = String::with_capacity(256);
        self.store.serialize_field("settings", &mut settings_str, "{}");
        let mut groups_str = String::with_capacity(1024);
        self.store.serialize_field("groups", &mut groups_str, "[]");

        let mut out = String::with_capacity(32 * 1024);
        out.push_str("{\"adapter\":");
        adapter.write_compact(&mut out);
        out.push_str(",\"sync\":");
        {
            let inner = self.inner.lock().unwrap();
            inner.sync_state.write_compact(&mut out);
            out.push_str(",\"settings\":");
            out.push_str(&settings_str);
            out.push_str(",\"devices\":[");
            for (i, d) in inner.devices_cache.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                d.write_compact(&mut out);
            }
            out.push_str("],\"groups\":");
            out.push_str(&groups_str);
        }

        out.push_str(",\"diagnostics\":{");
        {
            let probe_slot = self.probe_slot.lock().unwrap();
            let (platform, os_release) = match &*probe_slot {
                Some(p) => (p.platform.as_str(), p.os_release.as_str()),
                None => ("other", ""),
            };
            out.push_str("\"platform\":");
            Json::str(platform).write_compact(&mut out);
            out.push_str(",\"osRelease\":");
            Json::str(os_release).write_compact(&mut out);
            out.push_str(",\"nodeVersion\":");
            Json::str(&node_version_string()).write_compact(&mut out);
            out.push_str(",\"uptimeSec\":");
            Json::Num(js_round((now_ms() - self.started_at) as f64 / 1000.0)).write_compact(&mut out);
            out.push_str(",\"detectedTools\":");
            match &*probe_slot {
                Some(p) => p.detected_tools.write_compact(&mut out),
                None => out.push_str("{}"),
            }
            out.push_str(",\"lanAddresses\":[");
            if let Some(p) = &*probe_slot {
                for (i, a) in p.lan_addresses.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    Json::str(a.as_str()).write_compact(&mut out);
                }
            }
            out.push_str("],\"port\":");
            Json::Num(self.port as f64).write_compact(&mut out);
            out.push_str(",\"driverNotes\":[");
            let mut first = true;
            if let Some(p) = &*probe_slot {
                for n in &p.notes {
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    Json::str(n.as_str()).write_compact(&mut out);
                }
            }
            for n in driver.driver_notes() {
                if !first {
                    out.push(',');
                }
                first = false;
                Json::str(n.as_str()).write_compact(&mut out);
            }
            out.push_str("],\"labInterference\":");
            Json::Num(lab_interference).write_compact(&mut out);
            out.push('}');
        }
        out.push_str(",\"serverTime\":");
        Json::Num(now_ms() as f64).write_compact(&mut out);
        out.push('}');
        Ok(out)
    }

    pub fn initialize(&self) -> Result<(), String> {
        let probe = probe_environment();
        *self.probe_slot.lock().unwrap() = Some(probe);

        let mode = self
            .get_settings()
            .get("driverMode")
            .and_then(|v| v.as_str())
            .unwrap_or("auto")
            .to_string();
        self.load_driver(&mode)?;

        let settings = self.get_settings();
        let auto_reconnect = settings
            .get("autoReconnectOnStartup")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let last_ids: Vec<String> = self
            .store
            .get()
            .get("lastConnectedIds")
            .and_then(|v| v.as_arr())
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();

        if auto_reconnect && !last_ids.is_empty() {
            let to_reconnect: Vec<String> = {
                let inner = self.inner.lock().unwrap();
                last_ids
                    .iter()
                    .filter(|id| {
                        inner.devices_cache.iter().any(|d| {
                            d.dev_id() == **id
                                && d.get("paired").and_then(|v| v.as_bool()).unwrap_or(false)
                                && !d.dev_connected()
                        })
                    })
                    .cloned()
                    .collect()
            };
            if !to_reconnect.is_empty() {
                self.log(
                    "info",
                    &format!(
                        "Auto-reconnecting {} previously active device(s)...",
                        to_reconnect.len()
                    ),
                );
                self.connect_many(to_reconnect)?;
            }
        }

        self.start_telemetry_thread();
        Ok(())
    }

    fn start_telemetry_thread(&self) {
        let Some(engine) = self.strong_self() else {
            return;
        };
        let stop = Arc::clone(&self.telemetry_stop);
        std::thread::Builder::new()
            .name("polyblue-telemetry".to_string())
            .spawn(move || loop {
                let interval_ms = engine
                    .get_settings()
                    .get("watchdogIntervalMs")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(2200.0)
                    .clamp(1000.0, 30000.0) as u64;
                std::thread::sleep(std::time::Duration::from_millis(interval_ms));
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                engine.tick_telemetry();
            })
            .ok();
    }

    pub fn shutdown(&self) {
        self.telemetry_stop.store(true, Ordering::Relaxed);
        self.store.flush();
        if let Ok(driver) = self.driver() {
            let _ = driver.shutdown();
        }
    }

    fn instantiate_driver(mode: &str) -> Arc<dyn BluetoothDriver> {
        match mode {
            "linux" => Arc::new(LinuxDriver::new()),
            "windows" => Arc::new(WindowsDriver::new()),
            "macos" => Arc::new(MacOSDriver::new()),
            _ => Arc::new(VirtualDriver::new()),
        }
    }

    pub fn load_driver(&self, requested: &str) -> Result<(), String> {
        let _guard = self.load_lock.lock().unwrap();
        if let Some(old) = self.driver_slot.lock().unwrap().take() {
            old.shutdown()?;
        }
        let target: String = if requested == "auto" {
            self.probe_slot
                .lock()
                .unwrap()
                .as_ref()
                .map(|p| p.recommended_driver.clone())
                .unwrap_or_else(|| "virtual".to_string())
        } else {
            requested.to_string()
        };

        let driver = Self::instantiate_driver(&target);
        driver.initialize()?;
        *self.driver_slot.lock().unwrap() = Some(Arc::clone(&driver));

        self.store.update(|s| {
            if let Some(settings) = s.get_mut("settings") {
                settings.obj_set("driverMode", Json::str(requested));
            }
        });
        self.store.save(false);

        {
            let mut inner = self.inner.lock().unwrap();
            inner.drift.clear();
            inner.devices_cache = driver.get_devices();
        }
        self.apply_saved_device_prefs();
        self.recompute_sync(true)?;

        self.log(
            "info",
            &format!(
                "Initialized {} driver ({}).",
                driver.mode().to_uppercase(),
                driver.audio_backend()
            ),
        );
        self.emit_snapshot()?;
        Ok(())
    }

    fn apply_saved_device_prefs(&self) {
        let prefs = self
            .store
            .get_field("devicePrefs")
            .unwrap_or_else(Json::new_obj);
        let mut inner = self.inner.lock().unwrap();
        for dev in inner.devices_cache.iter_mut() {
            let Some(p) = prefs.get(&dev.dev_id()).cloned() else {
                continue;
            };
            if let Some(alias) = p.get("alias").and_then(|v| v.as_str()) {
                dev.obj_set("alias", Json::str(alias));
            }
            if let Some(Json::Bool(b)) = p.get("favorite") {
                dev.obj_set("favorite", Json::Bool(*b));
            }
            if let Some(Json::Num(n)) = p.get("volume") {
                audio_set(dev, "volume", Json::Num(*n));
            }
            if let Some(routing) = p.get("routing").and_then(|v| v.as_str()) {
                audio_set(dev, "routing", Json::str(routing));
            }
            if let Some(Json::Num(n)) = p.get("manualOffsetMs") {
                audio_set(dev, "manualOffsetMs", Json::Num(*n));
            }
            if p.get("eq").is_some() {
                let eq = p.get("eq").unwrap().clone();
                audio_set(dev, "eq", eq);
            }
            if p.get("proximity").is_some() {
                let prox = p.get("proximity").unwrap().clone();
                dev.obj_set("proximity", prox);
            }
            if let Some(qm) = p.get("qualityMode").and_then(|v| v.as_str()) {
                if is_valid_quality_mode(qm) {
                    audio_set(dev, "qualityMode", Json::str(qm));
                    if qm != "auto" {
                        audio_set(dev, "qualityTier", Json::str(qm));
                    }
                }
            }
            if let Some(codec) = p.get("codec").and_then(|v| v.as_str()) {
                let supported = dev
                    .get("audio")
                    .and_then(|a| a.get("supportedCodecs"))
                    .and_then(|v| v.as_arr())
                    .map(|arr| arr.iter().any(|c| c.as_str() == Some(codec)))
                    .unwrap_or(false);
                if supported {
                    let qm = p
                        .get("qualityMode")
                        .and_then(|v| v.as_str())
                        .unwrap_or("auto");
                    let (latency, _j, _b, _a) = effective_codec_params(codec, qm);
                    audio_set(dev, "codec", Json::str(codec));
                    audio_set(dev, "intrinsicLatencyMs", Json::Num(latency));
                    if qm != "auto" {
                        audio_set(dev, "qualityTier", Json::str(qm));
                    }
                }
            }
            if let Some(m) = p.get("measuredLatencyMs").and_then(|v| v.as_f64()) {
                if (5.0..=500.0).contains(&m) {
                    audio_set(dev, "measuredLatencyMs", Json::Num(m));
                    audio_set(dev, "intrinsicLatencyMs", Json::Num(m));
                    if let Some(ts) = p.get("measuredAtMs").and_then(|v| v.as_f64()) {
                        if ts > 0.0 {
                            audio_set(dev, "measuredAtMs", Json::Num(ts));
                        }
                    }
                }
            }
        }
    }

    fn save_device_pref(&self, dev: &Json) {
        let id = dev.dev_id();
        let audio = dev.get("audio").cloned().unwrap_or_else(Json::new_obj);
        let mut pref = Json::new_obj();
        if let Some(Json::Str(alias)) = dev.get("alias") {
            pref.obj_set("alias", Json::str(alias.as_str()));
        }
        if let Some(fav) = dev.get("favorite") {
            pref.obj_set("favorite", fav.clone());
        }
        for key in ["volume", "routing", "manualOffsetMs", "codec", "qualityMode", "measuredLatencyMs", "measuredAtMs", "eq"] {
            if let Some(v) = audio.get(key) {
                pref.obj_set(key, v.clone());
            }
        }
        if let Some(prox) = dev.get("proximity") {
            pref.obj_set("proximity", prox.clone());
        }
        self.store.update(|s| {
            if let Some(prefs) = s.get_mut("devicePrefs") {
                prefs.obj_set(id.as_str(), pref);
            }
        });
        self.store.save(false);
    }

    fn sync_last_connected_ids(&self) {
        let ids: Vec<Json> = {
            let inner = self.inner.lock().unwrap();
            inner
                .devices_cache
                .iter()
                .filter(|d| d.dev_connected())
                .map(|d| Json::str(d.dev_id().as_str()))
                .collect()
        };
        self.store.update(|s| {
            s.obj_set("lastConnectedIds", Json::Arr(ids));
        });
        self.store.save(false);
    }

    fn persist_sync_options(&self) {
        let sync = self.inner.lock().unwrap().sync_state.clone();
        let mut so = Json::new_obj();
        for key in ["enabled", "autoAlign", "driftCorrection", "safetyBufferMs", "masterVolume", "linkedVolume"] {
            if let Some(v) = sync.get(key) {
                so.obj_set(key, v.clone());
            }
        }
        self.store.update(|s| {
            s.obj_set("syncOptions", so);
        });
        self.store.save(false);
    }

    pub fn set_adapter_power(&self, powered: bool) -> Result<Json, String> {
        let driver = self.driver()?;
        driver.set_powered(powered)?;
        let fresh = driver.get_devices();
        {
            self.inner.lock().unwrap().devices_cache = fresh;
        }
        self.recompute_sync(true)?;
        let adapter = driver.get_adapter_info();
        self.log(
            "info",
            &format!("Bluetooth radio powered {}.", if powered { "ON" } else { "OFF" }),
        );
        self.emit_snapshot()?;
        Ok(adapter)
    }

    pub fn start_scan(&self, duration_ms: f64) -> Result<Json, String> {
        let driver = self.driver()?;
        let safe = finite(Some(&Json::Num(duration_ms)))
            .unwrap_or(8000.0)
            .clamp(1000.0, 30000.0);
        driver.start_scan(safe as i64)?;
        self.log(
            "info",
            &format!(
                "Scanning for nearby Classic BT, BLE, and LE Audio devices ({}s)...",
                format_num(js_round(safe / 1000.0))
            ),
        );
        let adapter = driver.get_adapter_info();
        self.emit(&event_obj("adapter:updated", adapter.clone()));
        Ok(adapter)
    }

    pub fn stop_scan(&self) -> Result<Json, String> {
        let driver = self.driver()?;
        driver.stop_scan()?;
        let adapter = driver.get_adapter_info();
        self.emit(&event_obj("adapter:updated", adapter.clone()));
        Ok(adapter)
    }

    pub fn connect_many(&self, device_ids: Vec<String>) -> Result<ConnectOutcome, String> {
        let driver = self.driver()?;
        let unique = dedupe_filter(&device_ids);
        let stagger_ms = self
            .get_settings()
            .get("staggerPagingMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(140.0)
            .clamp(40.0, 600.0) as u64;

        let mut outcome = ConnectOutcome {
            connected: Vec::new(),
            failed: Vec::new(),
        };
        if unique.is_empty() {
            return Ok(outcome);
        }

        if unique.len() > 1 {
            self.log(
                "info",
                &format!(
                    "Initiating parallel multi-link connect for {} devices (stagger {}ms)...",
                    unique.len(),
                    stagger_ms
                ),
            );
        } else {
            self.log("info", &format!("Connecting to {}...", unique[0]));
        }

        // Reserve + mark queued immediately (mirrors TS pre-task behavior).
        let mut to_run: Vec<(String, usize)> = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            for id in &unique {
                let mark = inner
                    .devices_cache
                    .iter_mut()
                    .find(|d| d.dev_id() == *id)
                    .filter(|d| !d.dev_connected());
                if let Some(dev) = mark {
                    dev.obj_set("phase", Json::str("queued"));
                    dev.obj_set("phaseProgress", Json::Num(10.0));
                    let payload = dev.clone();
                    drop(inner);
                    self.emit_device_updated(&payload);
                    inner = self.inner.lock().unwrap();
                }
            }
            for (index, id) in unique.iter().enumerate() {
                if inner.connecting_ids.insert(id.clone()) {
                    to_run.push((id.clone(), index));
                }
            }
        }

        let (tx, rx) = mpsc::channel::<(String, Result<Json, String>)>();
        for (id, index) in &to_run {
            let tx = tx.clone();
            let tx_fallback = tx.clone();
            let driver = Arc::clone(&driver);
            let inner_arc = Arc::clone(&self.inner);
            let subs = Arc::clone(&self.subscribers);
            let id_clone = id.clone();
            let index = *index;
            let spawn_result = std::thread::Builder::new()
                .name("polyblue-connect".to_string())
                .spawn(move || {
                    if index > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(stagger_ms * index as u64));
                    }
                    let inner_cb = Arc::clone(&inner_arc);
                    let subs_cb = Arc::clone(&subs);
                    let id_cb = id_clone.clone();
                    let cb = move |phase: &str, progress: i64| {
                        let payload: Option<Json> = {
                            let mut inner = inner_cb.lock().unwrap();
                            inner
                                .devices_cache
                                .iter_mut()
                                .find(|d| d.dev_id() == id_cb)
                                .map(|dev| {
                                    dev.obj_set("phase", Json::str(phase));
                                    dev.obj_set("phaseProgress", Json::Num(progress as f64));
                                    dev.clone()
                                })
                        };
                        if let Some(payload) = payload {
                            broadcast(&subs_cb, &event_obj("device:updated", payload));
                        }
                    };
                    let result = driver.connect_device(&id_clone, &cb);
                    let _ = tx.send((id_clone, result));
                });
            if spawn_result.is_err() {
                let _ = tx_fallback.send((id.clone(), Err("failed to spawn connect worker".to_string())));
            }
        }
        drop(tx);

        for _ in 0..to_run.len() {
            let Ok((id, result)) = rx.recv() else {
                break;
            };
            let mut inner = self.inner.lock().unwrap();
            inner.connecting_ids.remove(&id);
            match result {
                Ok(dev) => {
                    let name = dev.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let supports = dev.audio_supports_audio();
                    let codec_or_transport = if supports {
                        dev.get("audio")
                            .and_then(|a| a.get("codec"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string()
                    } else {
                        dev.get("transport")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_uppercase()
                    };
                    upsert_device(&mut inner.devices_cache, dev);
                    outcome.connected.push(id);
                    drop(inner);
                    self.log("info", &format!("Connected {} ({}).", name, codec_or_transport));
                }
                Err(message) => {
                    outcome.failed.push((id.clone(), message.clone()));
                    let failed_payload = inner
                        .devices_cache
                        .iter_mut()
                        .find(|d| d.dev_id() == id)
                        .map(|cached| {
                            cached.obj_set("phase", Json::str("error"));
                            cached.obj_set("lastError", Json::str(message.as_str()));
                            cached.clone()
                        });
                    drop(inner);
                    if let Some(payload) = failed_payload {
                        self.emit_device_updated(&payload);
                    }
                    self.log("error", &format!("Failed to connect {}: {}", id, message));
                }
            }
        }

        let fresh = driver.get_devices();
        {
            self.inner.lock().unwrap().devices_cache = fresh;
        }
        self.apply_saved_device_prefs();
        self.sync_last_connected_ids();

        let mut enable_sync = false;
        {
            let mut inner = self.inner.lock().unwrap();
            let auto_align = inner
                .sync_state
                .get("autoAlign")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !outcome.connected.is_empty() && auto_align {
                inner.sync_state.obj_set("enabled", Json::Bool(true));
                enable_sync = true;
            }
        }
        if enable_sync {
            self.store.update(|s| {
                if let Some(so) = s.get_mut("syncOptions") {
                    so.obj_set("enabled", Json::Bool(true));
                }
            });
            self.store.save(false);
        }

        self.recompute_sync(true)?;

        // Optional self-tuning: measure true latency for freshly connected
        // audio devices that have no calibration yet (virtual driver
        // loopback; unsupported drivers simply keep spec values).
        let auto_calibrate = self
            .get_settings()
            .get("autoCalibrateOnConnect")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if auto_calibrate {
            for id in &outcome.connected {
                let needs = {
                    let inner = self.inner.lock().unwrap();
                    inner
                        .devices_cache
                        .iter()
                        .find(|d| d.dev_id() == *id)
                        .map(|d| {
                            d.audio_supports_audio()
                                && !matches!(
                                    d.get("audio").and_then(|a| a.get("measuredLatencyMs")),
                                    Some(Json::Num(_))
                                )
                        })
                        .unwrap_or(false)
                };
                if needs {
                    let _ = self.calibrate_device(id);
                }
            }
        }

        self.emit_snapshot()?;
        Ok(outcome)
    }

    pub fn disconnect_many(&self, device_ids: Vec<String>) -> Result<(), String> {
        let driver = self.driver()?;
        let unique = dedupe_filter(&device_ids);
        let now = now_ms();

        let engine = self.strong_self();
        let mut handles = Vec::new();
        for id in unique {
            // Proximity cooldown so manually disconnected devices do not
            // immediately auto-reconnect.
            {
                self.inner
                    .lock()
                    .unwrap()
                    .proximity_cooldown
                    .insert(id.clone(), now);
            }
            let driver = Arc::clone(&driver);
            let inner_arc = Arc::clone(&self.inner);
            let engine_for_log = engine.clone();
            let handle = std::thread::Builder::new()
                .name("polyblue-disconnect".to_string())
                .spawn(move || match driver.disconnect_device(&id) {
                    Ok(dev) => {
                        {
                            let mut inner = inner_arc.lock().unwrap();
                            upsert_device(&mut inner.devices_cache, dev.clone());
                            inner.drift.remove(&id);
                        }
                        let name = dev.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        if let Some(e) = &engine_for_log {
                            e.log("info", &format!("Disconnected {}.", name));
                        }
                    }
                    Err(message) => {
                        if let Some(e) = &engine_for_log {
                            e.log("warn", &format!("Disconnect error on {}: {}", id, message));
                        }
                    }
                });
            if let Ok(h) = handle {
                handles.push(h);
            }
        }
        for h in handles {
            let _ = h.join();
        }

        let fresh = driver.get_devices();
        {
            self.inner.lock().unwrap().devices_cache = fresh;
        }
        self.apply_saved_device_prefs();
        self.sync_last_connected_ids();
        self.recompute_sync(true)?;
        self.emit_snapshot()?;
        Ok(())
    }

    pub fn pair_device(&self, device_id: &str) -> Result<Json, String> {
        let driver = self.driver()?;
        let updated = driver.pair_device(device_id)?;
        {
            let mut inner = self.inner.lock().unwrap();
            upsert_device(&mut inner.devices_cache, updated.clone());
        }
        let name = updated.get("name").and_then(|v| v.as_str()).unwrap_or("");
        self.log("info", &format!("Paired & trusted {}.", name));
        self.emit_device_updated(&updated);
        Ok(updated)
    }

    pub fn remove_device(&self, device_id: &str) -> Result<(), String> {
        let driver = self.driver()?;
        driver.remove_device(device_id)?;
        {
            let mut inner = self.inner.lock().unwrap();
            inner.devices_cache.retain(|d| d.dev_id() != device_id);
            inner.drift.remove(device_id);
        }
        self.store.update(|s| {
            if let Some(prefs) = s.get_mut("devicePrefs") {
                if let Json::Obj(entries) = prefs {
                    entries.retain(|(k, _)| k != device_id);
                }
            }
            if let Some(ids) = s.get_mut("lastConnectedIds").and_then(|v| v.as_arr_mut()) {
                ids.retain(|x| x.as_str() != Some(device_id));
            }
        });
        self.store.save(false);
        self.recompute_sync(true)?;
        let mut payload = Json::new_obj();
        payload.obj_set("id", Json::str(device_id));
        self.emit(&event_obj("device:removed", payload));
        let adapter = driver.get_adapter_info();
        self.emit(&event_obj("adapter:updated", adapter));
        Ok(())
    }

    pub fn register_external_device(&self, input: &Json) -> Result<Json, String> {
        let driver = self.driver()?;
        let dev = driver.register_external_device(input)?;
        {
            let mut inner = self.inner.lock().unwrap();
            upsert_device(&mut inner.devices_cache, dev.clone());
        }
        let name = dev.get("name").and_then(|v| v.as_str()).unwrap_or("");
        self.log("info", &format!("Registered live Web Bluetooth device: {}.", name));
        self.emit_snapshot()?;
        Ok(dev)
    }

    pub fn create_device(&self, input: &Json) -> Result<Json, String> {
        let driver = self.driver()?;
        let dev = driver.create_device(input)?;
        {
            let mut inner = self.inner.lock().unwrap();
            upsert_device(&mut inner.devices_cache, dev.clone());
        }
        self.apply_saved_device_prefs();
        let stored = {
            let inner = self.inner.lock().unwrap();
            inner
                .devices_cache
                .iter()
                .find(|d| d.dev_id() == dev.dev_id())
                .cloned()
                .unwrap_or(dev.clone())
        };
        let name = stored.get("name").and_then(|v| v.as_str()).unwrap_or("");
        self.log("info", &format!("Created device: {}.", name));
        self.emit_snapshot()?;
        Ok(stored)
    }

    pub fn update_device_audio(&self, device_id: &str, patch: &Json) -> Result<Json, String> {
        let driver = self.driver()?;
        let mut volume_action: Option<(f64, bool)> = None;
        let mut codec_action: Option<String> = None;
        let mut reset_drift = false;

        {
            let mut inner = self.inner.lock().unwrap();
            let Some(idx) = inner.devices_cache.iter().position(|d| d.dev_id() == device_id) else {
                return Err(format!("Device {} not found", device_id));
            };
            let dev = &mut inner.devices_cache[idx];

            if let Some(Json::Bool(b)) = patch.get("favorite") {
                dev.obj_set("favorite", Json::Bool(*b));
            }

            if patch.get("alias").is_some() {
                let cleaned = match patch.get("alias") {
                    Some(Json::Str(s)) => s.trim().to_string(),
                    _ => String::new(),
                };
                if cleaned.is_empty() {
                    remove_key(dev, "alias");
                } else {
                    dev.obj_set("alias", Json::str(cleaned));
                }
            }

            if patch.get("proximity").is_some() {
                let empty = Json::new_obj();
                let prox_patch = match patch.get("proximity") {
                    Some(p @ Json::Obj(_)) => p.clone(),
                    _ => empty,
                };
                let mut next = dev
                    .get("proximity")
                    .cloned()
                    .unwrap_or_else(|| proximity_state(-62.0, -88.0));
                if let Some(Json::Bool(b)) = prox_patch.get("enabled") {
                    next.obj_set("enabled", Json::Bool(*b));
                }
                if let Some(Json::Bool(b)) = prox_patch.get("autoReconnect") {
                    next.obj_set("autoReconnect", Json::Bool(*b));
                }
                if let Some(ac) = finite(prox_patch.get("autoConnectRssi")) {
                    next.obj_set("autoConnectRssi", Json::Num(clamp(js_round(ac), -90.0, -30.0)));
                }
                if let Some(ad) = finite(prox_patch.get("autoDisconnectRssi")) {
                    next.obj_set("autoDisconnectRssi", Json::Num(clamp(js_round(ad), -100.0, -55.0)));
                }
                // Prevent hysteresis inversion (disconnect >= connect threshold).
                let ac = next.get("autoConnectRssi").and_then(|v| v.as_f64()).unwrap_or(-62.0);
                let ad = next.get("autoDisconnectRssi").and_then(|v| v.as_f64()).unwrap_or(-88.0);
                if ad > ac - 5.0 {
                    next.obj_set("autoDisconnectRssi", Json::Num((ac - 5.0).max(-100.0)));
                }
                     let ad = next.get("autoDisconnectRssi").and_then(|v| v.as_f64()).unwrap_or(-88.0);
                if ad > ac - 5.0 {
                    next.obj_set("autoDisconnectRssi", Json::Num((ac - 5.0).max(-100.0)));
                }
                dev.obj_set("proximity", next);
            }

            let vol_num = finite(patch.get("volume"));
            let muted_patch = match patch.get("muted") {
                Some(Json::Bool(b)) => Some(*b),
                _ => None,
            };
            if vol_num.is_some() || muted_patch.is_some() {
                let cur_vol = audio_get_f64(dev, "volume");
                let cur_muted = dev
                    .get("audio")
                    .and_then(|a| a.get("muted"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let vol = clamp(js_round(vol_num.unwrap_or(cur_vol)), 0.0, 100.0);
                let muted_v = muted_patch.unwrap_or(cur_muted);
                audio_set(dev, "volume", Json::Num(vol));
                audio_set(dev, "muted", Json::Bool(muted_v));
                volume_action = Some((vol, muted_v));
            }

            if let Some(Json::Bool(b)) = patch.get("solo") {
                audio_set(dev, "solo", Json::Bool(*b));
            }

            if let Some(routing) = patch.get("routing").and_then(|v| v.as_str()) {
                if VALID_ROUTING.contains(&routing) {
                    audio_set(dev, "routing", Json::str(routing));
                }
            }

            if let Some(offset) = finite(patch.get("manualOffsetMs")) {
                let stepped = clamp(js_round(offset * 10.0) / 10.0, -250.0, 250.0);
                audio_set(dev, "manualOffsetMs", Json::Num(stepped));
            }

            if let Some(eq_patch) = patch.get("eq") {
                let preset_str = eq_patch.get("preset").and_then(|v| v.as_str()).unwrap_or("");
                if !preset_str.is_empty() && preset_str != "custom" {
                    if let Some(preset) = eq_preset(preset_str) {
                        let eq = eq_obj(preset.id, preset.bass_db, preset.mid_db, preset.treble_db);
                        audio_set(dev, "eq", eq);
                    } else {
                        apply_custom_eq(dev, eq_patch);
                    }
                } else {
                    apply_custom_eq(dev, eq_patch);
                }
            }

            if let Some(codec) = patch.get("codec").and_then(|v| v.as_str()) {
                let supported = dev
                    .get("audio")
                    .and_then(|a| a.get("supportedCodecs"))
                    .and_then(|v| v.as_arr())
                    .map(|arr| arr.iter().any(|c| c.as_str() == Some(codec)))
                    .unwrap_or(false);
                if supported {
                    codec_action = Some(codec.to_string());
                    // A codec switch re-negotiates the clock path; restart
                    // drift integration for this device (deferred to the
                    // end of the locked section — `dev` is still borrowed).
                    reset_drift = true;
                }
            }

            if let Some(qm) = patch.get("qualityMode").and_then(|v| v.as_str()) {
                if is_valid_quality_mode(qm) && dev.audio_supports_audio() {
                    let codec = dev
                        .get("audio")
                        .and_then(|a| a.get("codec"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("SBC")
                        .to_string();
                    audio_set(dev, "qualityMode", Json::str(qm));
                    if qm == "auto" {
                        // Continuous resolution happens in recompute_sync;
                        // until then the device sits at the spec base point.
                        audio_set(dev, "qualityTier", Json::str("auto"));
                        audio_set(
                            dev,
                            "intrinsicLatencyMs",
                            Json::Num(codec_spec(&codec).base_latency_ms),
                        );
                    } else {
                        let (latency, _j, bitrate, _a) =
                            effective_codec_params(&codec, qm);
                        audio_set(dev, "qualityTier", Json::str(qm));
                        audio_set(dev, "intrinsicLatencyMs", Json::Num(latency));
                        if dev.dev_connected() {
                            dev.obj_set("bitrateKbps", Json::Num(bitrate));
                        }
                    }
                    reset_drift = true;
                }
            }

            if reset_drift {
                inner.drift_accum.remove(device_id);
            }
        }

        if let Some((vol, muted)) = volume_action {
            let _ = driver.set_device_volume(device_id, vol, muted);
        }

        if let Some(codec) = &codec_action {
            let _ = driver.set_device_codec(device_id, codec);
            let spec = codec_spec(codec);
            let name = {
                let mut inner = self.inner.lock().unwrap();
                let pos = inner.devices_cache.iter().position(|d| d.dev_id() == device_id);
                match pos {
                    Some(idx) => {
                        let (latency, _j, bitrate, _a) = {
                            let dev = &inner.devices_cache[idx];
                            let tier_mode = dev
                                .get("audio")
                                .and_then(|a| a.get("qualityTier"))
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            effective_codec_params(codec, tier_mode.as_deref().unwrap_or("auto"))
                        };
                        let dev = &mut inner.devices_cache[idx];
                        audio_set(dev, "codec", Json::str(codec.as_str()));
                        audio_set(dev, "intrinsicLatencyMs", Json::Num(latency));
                        // A calibration belongs to the previous codec's
                        // pipeline — drop it on codec switch.
                        if let Some(a) = dev.get_mut("audio") {
                            remove_key(a, "measuredLatencyMs");
                            remove_key(a, "measuredAtMs");
                        }
                        if dev.dev_connected() {
                            dev.obj_set("bitrateKbps", Json::Num(bitrate));
                        }
                        dev.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string()
                    }
                    None => String::new(),
                }
            };
            self.log(
                "sync",
                &format!(
                    "Switched {} codec to {} (native {}ms).",
                    name,
                    spec.label,
                    format_num(spec.base_latency_ms)
                ),
            );
        }

        let final_dev = {
            let inner = self.inner.lock().unwrap();
            inner
                .devices_cache
                .iter()
                .find(|d| d.dev_id() == device_id)
                .cloned()
                .ok_or_else(|| format!("Device {} not found", device_id))?
        };
        self.save_device_pref(&final_dev);

        let affects_sync = patch.get("codec").is_some()
            || patch.get("qualityMode").is_some()
            || patch.get("manualOffsetMs").is_some()
            || patch.get("routing").is_some();
        if affects_sync {
            self.recompute_sync(true)?;
            let others: Vec<Json> = {
                let inner = self.inner.lock().unwrap();
                inner
                    .devices_cache
                    .iter()
                    .filter(|d| d.dev_connected() && d.audio_supports_audio() && d.dev_id() != device_id)
                    .cloned()
                    .collect()
            };
            for other in &others {
                self.emit_device_updated(other);
            }
        }

        self.emit_device_updated(&final_dev);
        if patch.get("codec").is_some() {
            let adapter = driver.get_adapter_info();
            self.emit(&event_obj("adapter:updated", adapter));
        }
        Ok(final_dev)
    }

    pub fn update_sync_config(&self, patch: &Json) -> Result<Json, String> {
        let driver = self.driver()?;
        let mut updated_ids: Vec<String> = Vec::new();
        let mut volume_actions: Vec<(String, f64, bool, Json)> = Vec::new();

        {
            let mut inner = self.inner.lock().unwrap();
            let prev_master_vol = inner
                .sync_state
                .get("masterVolume")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);

            for key in ["enabled", "autoAlign", "driftCorrection", "linkedVolume"] {
                if let Some(Json::Bool(b)) = patch.get(key) {
                    inner.sync_state.obj_set(key, Json::Bool(*b));
                }
            }
            if let Some(buf) = finite(patch.get("safetyBufferMs")) {
                inner
                    .sync_state
                    .obj_set("safetyBufferMs", Json::Num(clamp(js_round(buf), 0.0, 80.0)));
            }

            if let Some(mv) = finite(patch.get("masterVolume")) {
                let next_vol = clamp(js_round(mv), 0.0, 100.0);
                inner.sync_state.obj_set("masterVolume", Json::Num(next_vol));
                let linked = inner
                    .sync_state
                    .get("linkedVolume")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if linked && next_vol != prev_master_vol {
                    let delta = next_vol - prev_master_vol;
                    for dev in inner.devices_cache.iter_mut() {
                        if dev.dev_connected() && dev.audio_supports_audio() {
                            let cur = audio_get_f64(dev, "volume");
                            let new_vol = clamp(js_round(cur + delta), 0.0, 100.0);
                            let muted = dev
                                .get("audio")
                                .and_then(|a| a.get("muted"))
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            audio_set(dev, "volume", Json::Num(new_vol));
                            let id = dev.dev_id();
                            volume_actions.push((id.clone(), new_vol, muted, dev.clone()));
                            if !updated_ids.contains(&id) {
                                updated_ids.push(id);
                            }
                        }
                    }
                }
            }
        }

        for (id, vol, muted, dev_clone) in &volume_actions {
            let _ = driver.set_device_volume(id, *vol, *muted);
            self.save_device_pref(dev_clone);
        }

        self.persist_sync_options();

        let sync_plan_changed = patch.get("enabled").is_some() || patch.get("safetyBufferMs").is_some();
        if sync_plan_changed {
            self.recompute_sync(true)?;
            let inner = self.inner.lock().unwrap();
            for dev in inner.devices_cache.iter() {
                if dev.dev_connected() && dev.audio_supports_audio() {
                    let id = dev.dev_id();
                    if !updated_ids.contains(&id) {
                        updated_ids.push(id);
                    }
                }
            }
        } else {
            let sync_copy = self.inner.lock().unwrap().sync_state.clone();
            self.emit(&event_obj("sync:updated", sync_copy));
        }

        for id in &updated_ids {
            let dev_clone = {
                let inner = self.inner.lock().unwrap();
                inner.devices_cache.iter().find(|d| &d.dev_id() == id).cloned()
            };
            if let Some(dev) = dev_clone {
                self.emit_device_updated(&dev);
            }
        }

        Ok(self.inner.lock().unwrap().sync_state.clone())
    }

    pub fn auto_align_all(&self) -> Result<Json, String> {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.sync_state.obj_set("enabled", Json::Bool(true));
            inner.sync_state.obj_set("autoAlign", Json::Bool(true));
        }
        self.persist_sync_options();
        {
            let mut inner = self.inner.lock().unwrap();
            inner.drift.clear();
            inner.drift_accum.clear();
            inner.last_tick_ms = now_ms();
            inner.sync_state.obj_set("calibratedAt", Json::Num(now_ms() as f64));
        }
        self.recompute_sync(true)?;

        let (active_count, target, max_err) = {
            let inner = self.inner.lock().unwrap();
            let count = inner
                .devices_cache
                .iter()
                .filter(|d| d.dev_connected() && d.audio_supports_audio())
                .count();
            let target = inner
                .sync_state
                .get("masterTargetLatencyMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let err = inner
                .sync_state
                .get("maxPhaseErrorMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            (count, target, err)
        };
        self.log(
            "sync",
            &format!(
                "Auto-Aligned {} active audio outputs to {}ms master clock (Δ {}ms).",
                active_count,
                format_num(target),
                format_num(max_err)
            ),
        );
        self.emit_snapshot()?;
        Ok(self.inner.lock().unwrap().sync_state.clone())
    }

    /// Integrates per-device clock-skew error (Kalman-filtered) since the
    /// last tick and folds it into the applied delays so phase stays locked
    /// between sync-plan recomputes. When drift correction is off, the
    /// accumulated error is still reported in phaseDeltaMs (truthful drift).
    fn apply_drift_compensation(&self, skews: &HashMap<String, f64>, now: i64) {
        let mut inner = self.inner.lock().unwrap();
        let dt_ms = if inner.last_tick_ms == 0 {
            inner.last_tick_ms = now;
            0.0
        } else {
            let dt = (now - inner.last_tick_ms) as f64;
            inner.last_tick_ms = now;
            dt.clamp(0.0, 120_000.0)
        };
        if dt_ms <= 0.0 {
            return;
        }
        let correction = inner
            .sync_state
            .get("driftCorrection")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);

        // Reference clock = mean filtered skew across connected audio outputs.
        let mut ref_sum = 0.0f64;
        let mut ref_n = 0usize;
        for dev in inner.devices_cache.iter() {
            if dev.dev_connected() && dev.audio_supports_audio() {
                if let Some(s) = skews.get(&dev.dev_id()) {
                    ref_sum += *s;
                    ref_n += 1;
                }
            }
        }
        if ref_n == 0 {
            return;
        }
        let ref_skew = ref_sum / ref_n as f64;

        // Phase 1 (read-only): clone the small accumulator map so the cache
        // borrow stays disjoint, compute new accumulators and adjustments.
        let mut accum_map = inner.drift_accum.clone();
        let mut writes: Vec<(usize, f64, f64, f64, f64)> = Vec::new(); // idx, accum, adjApplied, adjEffective, adjPhase
        let mut stale: Vec<String> = Vec::new();
        for (idx, dev) in inner.devices_cache.iter().enumerate() {
            let id = dev.dev_id();
            if !dev.dev_connected() || !dev.audio_supports_audio() {
                stale.push(id);
                continue;
            }
            let skew = skews
                .get(&id)
                .copied()
                .unwrap_or_else(|| audio_get_f64(dev, "clockDriftPpm"));
            let accum_entry = accum_map.entry(id.clone()).or_insert(0.0);
            *accum_entry =
                (*accum_entry + drift_compensation_ms(skew, ref_skew, dt_ms)).clamp(-40.0, 40.0);
            let accum = *accum_entry;
            let plan_applied = audio_get_f64(dev, "appliedDelayMs");
            let adj_applied = if correction {
                (plan_applied - accum).max(0.0)
            } else {
                plan_applied
            };
            let delta = adj_applied - plan_applied;
            writes.push((
                idx,
                accum,
                round2(adj_applied),
                round2(audio_get_f64(dev, "effectiveLatencyMs") + delta),
                round2(audio_get_f64(dev, "phaseDeltaMs") + accum + delta),
            ));
        }

        // Phase 2 (apply): persist accumulators, prune stale devices, patch.
        inner.drift_accum = accum_map;
        for id in stale {
            inner.drift_accum.remove(&id);
        }
        for (idx, accum, adj_applied, adj_effective, adj_phase) in writes {
            let dev = &mut inner.devices_cache[idx];
            let _ = accum;
            audio_set(dev, "appliedDelayMs", Json::Num(adj_applied));
            audio_set(dev, "effectiveLatencyMs", Json::Num(adj_effective));
            audio_set(dev, "phaseDeltaMs", Json::Num(adj_phase));
        }
    }

    /// Closed-loop RF protection: sustained packet loss across connected
    /// audio outputs caps codec quality tiers (auto mode only) until the
    /// link recovers. Hysteresis: 2 bad ticks to engage, 3 good ticks to
    /// release one notch per step.
    fn update_rf_protection(&self) {
        let (avg_loss, targets): (f64, Vec<(String, String)>) = {
            let inner = self.inner.lock().unwrap();
            let mut sum = 0.0f64;
            let mut n = 0usize;
            let mut targets = Vec::new();
            for dev in inner.devices_cache.iter() {
                if dev.dev_connected() && dev.audio_supports_audio() {
                    sum += dev
                        .get("packetLossPct")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0);
                    n += 1;
                    let mode = dev
                        .get("audio")
                        .and_then(|a| a.get("qualityMode"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("auto")
                        .to_string();
                    if mode == "auto" {
                        let tier = dev
                            .get("audio")
                            .and_then(|a| a.get("qualityTier"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("standard")
                            .to_string();
                        targets.push((dev.dev_id(), tier));
                    }
                }
            }
            if n == 0 {
                return;
            }
            (sum / n as f64, targets)
        };

        let mut logs: Vec<String> = Vec::new();
        {
            let mut inner = self.inner.lock().unwrap();
            if avg_loss > 2.5 {
                inner.rf_bad_ticks += 1;
                inner.rf_good_ticks = 0;
            } else {
                inner.rf_good_ticks += 1;
                inner.rf_bad_ticks = 0;
            }
            if inner.rf_bad_ticks >= 2 {
                inner.rf_bad_ticks = 0;
                for (id, tier) in &targets {
                    let current = inner
                        .tier_cap
                        .get(id)
                        .map(|s| s.as_str())
                        .unwrap_or(tier.as_str());
                    let lowered = match current {
                        "max" => "high",
                        _ => "standard",
                    };
                    inner.tier_cap.insert(id.clone(), lowered.to_string());
                    logs.push(format!(
                        "RF protection engaged for {}: quality capped at {} (avg packet loss {:.2}%).",
                        id, lowered, avg_loss
                    ));
                }
            } else if inner.rf_good_ticks >= 3 && !inner.tier_cap.is_empty() {
                inner.rf_good_ticks = 0;
                let ids: Vec<String> = inner.tier_cap.keys().cloned().collect();
                for id in ids {
                    match inner.tier_cap.get(&id).map(|s| s.as_str()) {
                        Some("standard") => {
                            inner.tier_cap.insert(id.clone(), "high".to_string());
                        }
                        _ => {
                            inner.tier_cap.remove(&id);
                            logs.push(format!(
                                "RF protection lifted for {}: full quality restored.",
                                id
                            ));
                        }
                    }
                }
            }
        }
        for msg in &logs {
            self.log("warn", msg);
        }
    }

    /// Auto safety-buffer governor (opt-in `autoSafetyBuffer` setting):
    /// sustained group stress raises the safety buffer in small steps;
    /// a long calm stretch decays it 1ms at a time toward a 4ms floor so
    /// overall latency stays lean without manual babysitting.
    fn update_auto_safety(&self) {
        let enabled = self
            .get_settings()
            .get("autoSafetyBuffer")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !enabled {
            return;
        }
        let (next, stress) = {
            let mut inner = self.inner.lock().unwrap();
            let (stress, ..) = group_stress(&inner);
            let safety = inner
                .sync_state
                .get("safetyBufferMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(12.0);
            // Predictive (1.3): a rising stress trend over recent samples
            // counts as stressed even before the 3.0 threshold trips, so
            // the buffer starts growing ahead of audible drift.
            fn sample_stress(x: &StabilitySample) -> f64 {
                x.phase_error_ms + x.avg_jitter_ms * 0.25 + x.avg_loss_pct * 0.75
            }
            let rising = {
                let s = &inner.stability;
                if s.len() >= 6 {
                    let n = s.len();
                    let recent: f64 =
                        s.iter().skip(n - 3).map(sample_stress).sum::<f64>() / 3.0;
                    let prior: f64 =
                        s.iter().skip(n - 6).take(3).map(sample_stress).sum::<f64>() / 3.0;
                    recent > prior + 0.3
                } else {
                    false
                }
            };
            let stressed = stress > 3.0 || (stress > 2.0 && rising);
            let next = if stressed {
                inner.safety_bad_ticks += 1;
                inner.safety_good_ticks = 0;
                if inner.safety_bad_ticks >= 2 && safety < 80.0 {
                    inner.safety_bad_ticks = 0;
                    let bump = stress.ceil().clamp(1.0, 5.0);
                    Some(clamp(safety + bump, 0.0, 80.0))
                } else {
                    None
                }
            } else if stress <= 1.5 {
                inner.safety_good_ticks += 1;
                inner.safety_bad_ticks = 0;
                if inner.safety_good_ticks >= 12 && safety > 4.0 {
                    inner.safety_good_ticks = 0;
                    Some((safety - 1.0).max(4.0))
                } else {
                    None
                }
            } else {
                inner.safety_bad_ticks = 0;
                inner.safety_good_ticks = 0;
                None
            };
            (next, stress)
        };
        if let Some(next) = next {
            let mut patch = Json::new_obj();
            patch.obj_set("safetyBufferMs", Json::Num(next));
            let _ = self.update_sync_config(&patch);
            self.log(
                "sync",
                &format!(
                    "Auto safety buffer adjusted to {}ms (group stress {:.1}).",
                    format_num(next),
                    stress
                ),
            );
        }
    }

    /// Records one stability sample from current group state.
    fn sample_stability(&self, now: i64) {
        let mut inner = self.inner.lock().unwrap();
        let (_, phase, jitter, loss) = group_stress(&inner);
        let sample = StabilitySample {
            ts_ms: now,
            target_ms: inner
                .sync_state
                .get("masterTargetLatencyMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
            phase_error_ms: round2(phase),
            avg_jitter_ms: round2(jitter),
            avg_loss_pct: round2(loss),
            confidence: inner
                .sync_state
                .get("syncConfidence")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0),
        };
        inner.stability.push_back(sample);
        while inner.stability.len() > 180 {
            inner.stability.pop_front();
        }
    }

    /// Rolling sync-stability analytics over the sampled tick history:
    /// distribution stats for phase error / jitter / loss / confidence and
    /// the phase-error trend per minute.
    pub fn sync_stability(&self) -> Json {
        let (samples, safety) = {
            let inner = self.inner.lock().unwrap();
            (
                inner.stability.iter().cloned().collect::<Vec<_>>(),
                inner
                    .sync_state
                    .get("safetyBufferMs")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(12.0),
            )
        };

        fn stats(values: &[f64]) -> Json {
            let mut o = Json::new_obj();
            if values.is_empty() {
                for k in ["mean", "p95", "max", "min", "last"] {
                    o.obj_set(k, Json::Num(0.0));
                }
                return o;
            }
            let mut sorted = values.to_vec();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            let mean = values.iter().sum::<f64>() / values.len() as f64;
            let p95 = sorted[((values.len() as f64 - 1.0) * 0.95) as usize];
            o.obj_set("mean", Json::Num(round2(mean)));
            o.obj_set("p95", Json::Num(round2(p95)));
            o.obj_set("max", Json::Num(round2(*sorted.last().unwrap())));
            o.obj_set("min", Json::Num(round2(sorted[0])));
            o.obj_set("last", Json::Num(round2(*values.last().unwrap())));
            o
        }

        let pick = |f: &dyn Fn(&StabilitySample) -> f64| {
            samples.iter().map(|s| f(s)).collect::<Vec<_>>()
        };

        // Least-squares phase-error slope (ms per minute).
        let slope = if samples.len() >= 2 {
            let t0 = samples[0].ts_ms as f64;
            let xs: Vec<f64> = samples.iter().map(|s| (s.ts_ms as f64 - t0) / 60_000.0).collect();
            let ys = pick(&|s| s.phase_error_ms);
            let n = xs.len() as f64;
            let mx = xs.iter().sum::<f64>() / n;
            let my = ys.iter().sum::<f64>() / n;
            let (mut num, mut den) = (0.0f64, 0.0f64);
            for (x, y) in xs.iter().zip(ys.iter()) {
                num += (x - mx) * (y - my);
                den += (x - mx) * (x - mx);
            }
            if den > 0.0 {
                num / den
            } else {
                0.0
            }
        } else {
            0.0
        };

        let window_seconds = if samples.len() >= 2 {
            round2((samples.last().unwrap().ts_ms - samples[0].ts_ms) as f64 / 1000.0)
        } else {
            0.0
        };

        let mut out = Json::new_obj();
        out.obj_set("samples", Json::Num(samples.len() as f64));
        out.obj_set("windowSeconds", Json::Num(window_seconds));
        out.obj_set("safetyBufferMs", Json::Num(safety));
        out.obj_set(
            "targetMs",
            Json::Num(
                samples
                    .last()
                    .map(|s| round2(s.target_ms))
                    .unwrap_or(0.0),
            ),
        );
        out.obj_set("phaseErrorMs", stats(&pick(&|s| s.phase_error_ms)));
        out.obj_set("jitterMs", stats(&pick(&|s| s.avg_jitter_ms)));
        out.obj_set("packetLossPct", stats(&pick(&|s| s.avg_loss_pct)));
        out.obj_set("confidence", stats(&pick(&|s| s.confidence)));
        out.obj_set("phaseTrendMsPerMin", Json::Num(round2(slope)));
        out
    }

    /// Sets the lab RF-interference level (virtual driver simulation).
    pub fn set_lab_interference(&self, level: f64) -> Result<Json, String> {
        let driver = self.driver()?;
        let level = clamp(level, 0.0, 1.0);
        driver.set_interference(level)?;
        let applied = driver
            .get_adapter_info()
            .get("driver")
            .and_then(|v| v.as_str())
            == Some("virtual");
        {
            let mut inner = self.inner.lock().unwrap();
            inner.lab_interference = level;
            if level == 0.0 {
                inner.rf_bad_ticks = 0;
                inner.rf_good_ticks = 0;
            }
        }
        let mut o = Json::new_obj();
        o.obj_set("ok", Json::Bool(true));
        o.obj_set("level", Json::Num(level));
        o.obj_set("applied", Json::Bool(applied));
        Ok(o)
    }

    /// Measures a device's true pipeline latency and adopts it as the
    /// device's intrinsic latency (persisted + used by the sync plan).
    pub fn calibrate_device(&self, device_id: &str) -> Result<Json, String> {
        let driver = self.driver()?;
        let measured = round2(driver.measure_latency(device_id)?);
        let dev = {
            let mut inner = self.inner.lock().unwrap();
            let Some(idx) = inner
                .devices_cache
                .iter()
                .position(|d| d.dev_id() == device_id)
            else {
                return Err(format!("Device {} not found", device_id));
            };
            let cloned = {
                let dev = &mut inner.devices_cache[idx];
                audio_set(dev, "measuredLatencyMs", Json::Num(measured));
                audio_set(dev, "measuredAtMs", Json::Num(now_ms() as f64));
                audio_set(dev, "intrinsicLatencyMs", Json::Num(measured));
                dev.clone()
            };
            inner.drift_accum.remove(device_id);
            cloned
        };
        self.save_device_pref(&dev);
        self.recompute_sync(true)?;
        self.log(
            "sync",
            &format!(
                "Calibrated {} measured latency {}ms.",
                device_id,
                format_num(measured)
            ),
        );
        let final_dev = {
            let inner = self.inner.lock().unwrap();
            inner
                .devices_cache
                .iter()
                .find(|d| d.dev_id() == device_id)
                .cloned()
                .ok_or_else(|| format!("Device {} not found", device_id))?
        };
        self.emit_device_updated(&final_dev);
        Ok(final_dev)
    }

    /// Read-only "what if" analysis of the current sync group: who the
    /// bottleneck (slowest base latency) is, what the master target would
    /// become without it, each device's share of the target, and a safety
    /// buffer suggestion when the group is drifting past the lock threshold.
    pub fn sync_analysis(&self) -> Json {
        let (devices, safety, enabled, max_error, skews, now) = {
            let inner = self.inner.lock().unwrap();
            let skews: HashMap<String, f64> = inner
                .drift
                .iter()
                .map(|(id, est)| (id.clone(), est.skew_ppm()))
                .collect();
            (
                inner.devices_cache.clone(),
                inner
                    .sync_state
                    .get("safetyBufferMs")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(12.0),
                inner
                    .sync_state
                    .get("enabled")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
                inner
                    .sync_state
                    .get("maxPhaseErrorMs")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0),
                skews,
                now_ms(),
            )
        };
        let plan = compute_sync_plan(&devices, enabled, safety);
        let target = plan
            .get("masterTargetLatencyMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        // (id, name, codec, baseMs, linkScore, linkGrade, rssi, jitterMs, packetLossPct)
        let mut rows: Vec<(String, String, String, f64, f64, String, f64, f64, f64)> = Vec::new();
        for d in devices
            .iter()
            .filter(|d| d.dev_connected() && d.audio_supports_audio())
        {
            let rssi = d.get("rssi").and_then(|v| v.as_f64()).unwrap_or(-70.0);
            let jitter = d.get("jitterMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let loss = d.get("packetLossPct").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let score = round2(clamp(
                62.0 + (rssi + 70.0) * 0.9 - jitter * 1.8 - loss * 6.0,
                0.0,
                100.0,
            ));
            let grade = if score >= 85.0 {
                "A"
            } else if score >= 70.0 {
                "B"
            } else if score >= 50.0 {
                "C"
            } else {
                "D"
            }
            .to_string();
            rows.push((
                d.dev_id(),
                d.get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                d.get("audio")
                    .and_then(|a| a.get("codec"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string(),
                base_latency_ms(d),
                score,
                grade,
                rssi,
                jitter,
                loss,
            ));
        }
        rows.sort_by(|a, b| b.3.partial_cmp(&a.3).unwrap_or(std::cmp::Ordering::Equal));
        let bottleneck = rows.first().cloned();

        let without_ms = match &bottleneck {
            Some((bid, _, _, _, _, _, _, _, _)) => {
                let rest: Vec<Json> = devices
                    .iter()
                    .filter(|d| d.dev_id() != *bid)
                    .cloned()
                    .collect();
                compute_sync_plan(&rest, enabled, safety)
                    .get("masterTargetLatencyMs")
                    .and_then(|v| v.as_f64())
                    .unwrap_or(0.0)
            }
            None => 0.0,
        };

        let suggested_safety = if max_error <= 1.0 {
            safety
        } else {
            clamp(safety + max_error.ceil(), 0.0, 80.0)
        };

        let mut out = Json::new_obj();
        out.obj_set("masterTargetLatencyMs", Json::Num(target));
        out.obj_set("syncEnabled", Json::Bool(enabled));
        out.obj_set("safetyBufferMs", Json::Num(safety));
        out.obj_set("suggestedSafetyMs", Json::Num(round2(suggested_safety)));
        out.obj_set("maxPhaseErrorMs", Json::Num(max_error));
        match &bottleneck {
            Some((bid, bname, bcodec, bbase, bscore, bgrade, _, _, _)) => {
                let mut b = Json::new_obj();
                b.obj_set("id", Json::str(bid));
                b.obj_set("name", Json::str(bname));
                b.obj_set("codec", Json::str(bcodec));
                b.obj_set("baseLatencyMs", Json::Num(round2(*bbase)));
                b.obj_set("linkScore", Json::Num(*bscore));
                b.obj_set("linkGrade", Json::str(bgrade));
                out.obj_set("bottleneck", b);
            }
            None => out.obj_set("bottleneck", Json::Null),
        }
        out.obj_set("targetWithoutBottleneckMs", Json::Num(round2(without_ms)));

        // Calibration freshness per device (1.3).
        let calib: HashMap<String, (bool, Option<f64>, bool)> = devices
            .iter()
            .map(|d| (d.dev_id(), calibration_state(d, now)))
            .collect();

        // Predictive drift (1.3): worst-case relative clock wander over a
        // 10-minute horizon vs the group reference skew, and the master
        // target including that headroom. 1 ppm over 600 s = 0.6 ms.
        let (reference_skew, worst_pred_ms) = {
            let vals: Vec<f64> = rows
                .iter()
                .filter_map(|r| skews.get(&r.0))
                .copied()
                .collect();
            if vals.is_empty() {
                (0.0, 0.0)
            } else {
                let mean = vals.iter().sum::<f64>() / vals.len() as f64;
                let worst = vals
                    .iter()
                    .map(|s| (s - mean).abs() * 0.6)
                    .fold(0.0f64, f64::max);
                (mean, worst)
            }
        };
        out.obj_set("driftHorizonMin", Json::Num(10.0));
        out.obj_set("referenceSkewPpm", Json::Num(round2(reference_skew)));
        out.obj_set("worstPredictedDriftMs", Json::Num(round2(worst_pred_ms)));
        out.obj_set(
            "predictedTargetLatencyMs",
            Json::Num(round2(target + worst_pred_ms)),
        );

        let per: Vec<Json> = rows
            .iter()
            .map(|(id, name, codec, base, score, grade, rssi, jitter, loss)| {
                let mut o = Json::new_obj();
                o.obj_set("id", Json::str(id));
                o.obj_set("name", Json::str(name));
                o.obj_set("codec", Json::str(codec));
                o.obj_set("baseLatencyMs", Json::Num(round2(*base)));
                o.obj_set(
                    "sharePct",
                    Json::Num(if target > 0.0 {
                        round2(base / target * 100.0)
                    } else {
                        0.0
                    }),
                );
                o.obj_set("linkScore", Json::Num(*score));
                o.obj_set("linkGrade", Json::str(grade));
                o.obj_set("rssiDbm", Json::Num(round2(*rssi)));
                o.obj_set("jitterMs", Json::Num(round2(*jitter)));
                o.obj_set("packetLossPct", Json::Num(round2(*loss)));
                let (calibrated, age_secs, stale) =
                    calib.get(id).copied().unwrap_or((false, None, false));
                o.obj_set("calibrated", Json::Bool(calibrated));
                o.obj_set(
                    "calibrationAgeSec",
                    match age_secs {
                        Some(a) => Json::Num(a),
                        None => Json::Null,
                    },
                );
                o.obj_set("calibrationStale", Json::Bool(stale));
                o
            })
            .collect();
        out.obj_set("devices", Json::Arr(per));
        out
    }

    /// Per-device clock-drift report (1.3): Kalman-filtered skew for
    /// every connected audio output, skew relative to the group
    /// reference clock, drift already compensated, a 10-minute drift
    /// prediction vs the reference, and calibration freshness.
    pub fn drift_report(&self) -> Json {
        let inner = self.inner.lock().unwrap();
        let now = now_ms();
        let connected: Vec<&Json> = inner
            .devices_cache
            .iter()
            .filter(|d| d.dev_connected() && d.audio_supports_audio())
            .collect();
        let skew_of = |id: &str| -> Option<f64> {
            inner.drift.get(id).map(|est| est.skew_ppm())
        };
        let known: Vec<f64> = connected
            .iter()
            .filter_map(|d| skew_of(&d.dev_id()))
            .collect();
        let reference = if known.is_empty() {
            0.0
        } else {
            known.iter().sum::<f64>() / known.len() as f64
        };

        let mut rows: Vec<(f64, Json)> = Vec::new();
        for dev in &connected {
            let id = dev.dev_id();
            let skew = skew_of(&id).unwrap_or(0.0);
            let rel = skew - reference;
            let compensated = inner.drift_accum.get(&id).copied().unwrap_or(0.0);
            let (calibrated, age_secs, stale) = calibration_state(dev, now);
            let mut o = Json::new_obj();
            o.obj_set("id", Json::str(&id));
            o.obj_set(
                "name",
                Json::str(dev.get("name").and_then(|v| v.as_str()).unwrap_or("")),
            );
            o.obj_set(
                "codec",
                Json::str(
                    dev.get("audio")
                        .and_then(|a| a.get("codec"))
                        .and_then(|v| v.as_str())
                        .unwrap_or(""),
                ),
            );
            o.obj_set("skewPpm", Json::Num(round2(skew)));
            o.obj_set("skewVsRefPpm", Json::Num(round2(rel)));
            o.obj_set("compensatedMs", Json::Num(round2(compensated)));
            o.obj_set("predictedDrift10mMs", Json::Num(round2(rel * 0.6)));
            o.obj_set("calibrated", Json::Bool(calibrated));
            o.obj_set(
                "calibrationAgeSec",
                match age_secs {
                    Some(a) => Json::Num(a),
                    None => Json::Null,
                },
            );
            o.obj_set("calibrationStale", Json::Bool(stale));
            rows.push((rel.abs(), o));
        }
        rows.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        let worst = rows.first().map(|r| r.0 * 0.6).unwrap_or(0.0);

        let mut out = Json::new_obj();
        out.obj_set("ok", Json::Bool(true));
        out.obj_set("horizonMin", Json::Num(10.0));
        out.obj_set("referenceSkewPpm", Json::Num(round2(reference)));
        out.obj_set("worstPredictedDriftMs", Json::Num(round2(worst)));
        out.obj_set(
            "devices",
            Json::Arr(rows.into_iter().map(|(_, o)| o).collect()),
        );
        out
    }

    /// One-click self-tuning: calibrates any connected audio device that
    /// has no measured latency yet (or whose calibration is stale),
    /// adopts the suggested safety buffer
    /// while the group is drifting, and re-aligns the group. Drivers
    /// without calibration support simply keep their spec values.
    pub fn optimize_sync(&self) -> Result<Json, String> {
        let before = self.sync_analysis();
        let mut actions: Vec<String> = Vec::new();
        let mut calibrated: Vec<String> = Vec::new();

        // Candidates: never calibrated, or calibration is stale (>30 min,
        // or predates timestamping). Fresh calibrations are left alone so
        // the optimizer stays idempotent.
        let opt_now = now_ms();
        let candidates: Vec<(String, bool)> = {
            let inner = self.inner.lock().unwrap();
            inner
                .devices_cache
                .iter()
                .filter(|d| d.dev_connected() && d.audio_supports_audio())
                .filter_map(|d| {
                    let (calibrated, _, stale) = calibration_state(d, opt_now);
                    if calibrated && !stale {
                        None
                    } else {
                        Some((d.dev_id(), stale))
                    }
                })
                .collect()
        };
        let mut stale_refreshed: Vec<String> = Vec::new();
        for (id, was_stale) in &candidates {
            if self.calibrate_device(id).is_ok() {
                calibrated.push(id.clone());
                if *was_stale {
                    stale_refreshed.push(id.clone());
                }
            }
        }
        if !calibrated.is_empty() {
            let mut msg = format!(
                "Calibrated {} device(s): {}",
                calibrated.len(),
                calibrated.join(", ")
            );
            if !stale_refreshed.is_empty() {
                msg.push_str(&format!(
                    " ({} refreshed — calibration was stale)",
                    stale_refreshed.len()
                ));
            }
            actions.push(msg);
        }

        let safety_before = before
            .get("safetyBufferMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(12.0);
        let suggested = before
            .get("suggestedSafetyMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(safety_before);
        if suggested > safety_before {
            let mut patch = Json::new_obj();
            patch.obj_set("safetyBufferMs", Json::Num(suggested));
            self.update_sync_config(&patch)?;
            actions.push(format!(
                "Raised safety buffer {}ms → {}ms",
                format_num(safety_before),
                format_num(suggested)
            ));
        }

        let has_audio = before
            .get("devices")
            .and_then(|v| v.as_arr())
            .map(|a| !a.is_empty())
            .unwrap_or(false);
        let sync_on = before
            .get("syncEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let drifting = before
            .get("maxPhaseErrorMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            > 1.0;
        if has_audio && (!sync_on || drifting || !actions.is_empty()) {
            self.auto_align_all()?;
            actions.push("Auto-aligned group to the master clock".to_string());
        } else {
            self.recompute_sync(true)?;
        }

        let after = self.sync_analysis();
        let safety_after = after
            .get("safetyBufferMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(safety_before);
        self.log(
            "sync",
            &format!(
                "Sync optimizer: {} action(s) — target {}ms, Δ {}ms.",
                actions.len(),
                format_num(
                    after
                        .get("masterTargetLatencyMs")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                ),
                format_num(
                    after
                        .get("maxPhaseErrorMs")
                        .and_then(|v| v.as_f64())
                        .unwrap_or(0.0)
                )
            ),
        );
        self.emit_snapshot()?;

        let mut out = Json::new_obj();
        out.obj_set(
            "actions",
            Json::Arr(actions.iter().map(|a| Json::str(a)).collect()),
        );
        out.obj_set(
            "calibratedDeviceIds",
            Json::Arr(calibrated.iter().map(|c| Json::str(c)).collect()),
        );
        out.obj_set("safetyBeforeMs", Json::Num(safety_before));
        out.obj_set("safetyAfterMs", Json::Num(safety_after));
        out.obj_set("analysisBefore", before);
        out.obj_set("analysisAfter", after);
        Ok(out)
    }

    /// Emits an audit/security log event to subscribers (used by the
    /// server for rejected unauthenticated requests).
    pub fn audit(&self, level: &str, message: &str) {
        self.log(level, message);
    }

    /// Path of the persisted state file (parent dir hosts audit.log).
    pub fn state_path(&self) -> PathBuf {
        self.store.file_path().to_path_buf()
    }

    pub fn subscriber_count(&self) -> usize {
        self.subscribers.lock().unwrap().len()
    }

    pub fn recompute_sync(&self, apply_to_driver: bool) -> Result<(), String> {
        let (delays, routing, sync_copy, quality_changes) = {
            let mut inner = self.inner.lock().unwrap();
            let quality_changes = resolve_quality_tiers(&mut inner);
            let enabled = inner
                .sync_state
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let safety = inner
                .sync_state
                .get("safetyBufferMs")
                .and_then(|v| v.as_f64())
                .unwrap_or(0.0);
            let plan = compute_sync_plan(&inner.devices_cache, enabled, safety);

            if let Some(v) = plan.get("masterTargetLatencyMs") {
                inner.sync_state.obj_set("masterTargetLatencyMs", v.clone());
            }
            if let Some(v) = plan.get("maxPhaseErrorMs") {
                inner.sync_state.obj_set("maxPhaseErrorMs", v.clone());
            }
            if let Some(v) = plan.get("syncLocked") {
                inner.sync_state.obj_set("syncLocked", v.clone());
            }

            // Sync confidence (0–100 + A–D grade): penalizes residual phase
            // error, jitter, packet loss, and simulated RF interference.
            // Computed from pre-plan device values so telemetry drift the
            // plan is about to absorb still counts against the score.
            {
                let (_, avg_phase, avg_jitter, avg_loss) = group_stress(&inner);
                let has_audio = inner
                    .devices_cache
                    .iter()
                    .any(|d| d.dev_connected() && d.audio_supports_audio());
                let mut confidence = 100.0
                    - avg_phase.min(20.0) * 3.0
                    - avg_jitter.min(12.0) * 2.0
                    - avg_loss.min(12.0) * 2.5
                    - inner.lab_interference * 10.0;
                if !has_audio {
                    confidence = 100.0;
                } else if !enabled {
                    confidence = confidence.min(40.0);
                }
                let confidence = round2(clamp(confidence, 0.0, 100.0));
                let grade = if confidence >= 85.0 {
                    "A"
                } else if confidence >= 70.0 {
                    "B"
                } else if confidence >= 50.0 {
                    "C"
                } else {
                    "D"
                };
                inner.sync_state.obj_set("syncConfidence", Json::Num(confidence));
                inner.sync_state.obj_set("syncHealth", Json::str(grade));
            }

            let solutions = plan.get("solutions").cloned().unwrap_or_else(Json::new_obj);
            let mut delays: Vec<(String, f64)> = Vec::new();
            let mut routing: Vec<(String, String)> = Vec::new();
            for dev in inner.devices_cache.iter_mut() {
                let id = dev.dev_id();
                if let Some(sol) = solutions.get(&id) {
                    let applied = sol.get("appliedDelayMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let effective = sol.get("effectiveLatencyMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    let phase_delta = sol.get("phaseDeltaMs").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    audio_set(dev, "appliedDelayMs", Json::Num(applied));
                    audio_set(dev, "effectiveLatencyMs", Json::Num(effective));
                    audio_set(dev, "phaseDeltaMs", Json::Num(phase_delta));
                    delays.push((id.clone(), applied));
                    let routing_str = dev
                        .get("audio")
                        .and_then(|a| a.get("routing"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("stereo")
                        .to_string();
                    routing.push((id, routing_str));
                } else {
                    let intrinsic = audio_get_f64(dev, "intrinsicLatencyMs");
                    audio_set(dev, "appliedDelayMs", Json::Num(0.0));
                    audio_set(dev, "effectiveLatencyMs", Json::Num(intrinsic));
                    audio_set(dev, "phaseDeltaMs", Json::Num(0.0));
                }
            }
            (delays, routing, inner.sync_state.clone(), quality_changes)
        };

        if apply_to_driver {
            if let Ok(driver) = self.driver() {
                let _ = driver.apply_sync_delays(&delays, &routing);
                for (id, codec, tier) in &quality_changes {
                    let _ = driver.set_device_codec_quality(id, codec, tier);
                }
            }
        }

        self.emit(&event_obj("sync:updated", sync_copy));
        Ok(())
    }

    pub fn create_group(&self, input: &Json) -> Result<Json, String> {
        let members = sanitize_group_members(input.get("members"));
        if members.is_empty() {
            return Err("Scene must contain at least one valid device member.".to_string());
        }
        let name_raw = input.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let name = if name_raw.trim().is_empty() {
            "Untitled Scene".to_string()
        } else {
            name_raw.trim().to_string()
        };
        let description = input
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let accent = input
            .get("accent")
            .and_then(|v| v.as_str())
            .unwrap_or("cyan")
            .to_string();
        let now = now_ms();

        // TS spread order: {...input(name, description, accent, members), name, members, id, createdAt, lastActivatedAt}
        let mut group = Json::new_obj();
        group.obj_set("name", Json::str(name.clone()));
        group.obj_set("description", Json::str(description));
        group.obj_set("accent", Json::str(accent));
        group.obj_set("members", Json::Arr(members.clone()));
        group.obj_set("id", Json::str(new_group_id(now)));
        group.obj_set("createdAt", Json::Num(now as f64));
        group.obj_set("lastActivatedAt", Json::Null);

        self.store.update(|s| {
            if let Some(groups) = s.get_mut("groups").and_then(|v| v.as_arr_mut()) {
                groups.push(group.clone());
            }
        });
        self.store.save(false);
        self.log(
            "info",
            &format!("Created device scene \"{}\" ({} devices).", name, members.len()),
        );
        let groups = self
            .store
            .get()
            .get("groups")
            .cloned()
            .unwrap_or_else(|| Json::Arr(vec![]));
        self.emit(&event_obj("groups:updated", groups));
        Ok(group)
    }

    pub fn delete_group(&self, group_id: &str) -> Result<(), String> {
        let removed_name = {
            let state = self.store.get();
            let groups = state.get("groups").and_then(|v| v.as_arr());
            let found = groups.and_then(|gs| {
                gs.iter()
                    .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(group_id))
            });
            match found {
                Some(g) => g.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                None => return Err(format!("Group {} not found", group_id)),
            }
        };
        self.store.update(|s| {
            if let Some(groups) = s.get_mut("groups").and_then(|v| v.as_arr_mut()) {
                groups.retain(|g| g.get("id").and_then(|v| v.as_str()) != Some(group_id));
            }
        });
        self.store.save(false);
        self.log("info", &format!("Deleted device scene \"{}\".", removed_name));
        let groups = self
            .store
            .get()
            .get("groups")
            .cloned()
            .unwrap_or_else(|| Json::Arr(vec![]));
        self.emit(&event_obj("groups:updated", groups));
        Ok(())
    }

    pub fn activate_group(&self, group_id: &str, exclusive: bool) -> Result<Json, String> {
        let group = {
            let state = self.store.get();
            state
                .get("groups")
                .and_then(|v| v.as_arr())
                .and_then(|gs| {
                    gs.iter()
                        .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(group_id))
                        .cloned()
                })
                .ok_or_else(|| format!("Group {} not found", group_id))?
        };
        let members = group
            .get("members")
            .and_then(|v| v.as_arr())
            .cloned()
            .unwrap_or_default();
        let member_ids: Vec<String> = members
            .iter()
            .filter_map(|m| m.get("deviceId").and_then(|v| v.as_str()).map(|s| s.to_string()))
            .collect();
        let group_name = group.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string();

        if exclusive {
            let to_disconnect: Vec<String> = {
                let inner = self.inner.lock().unwrap();
                inner
                    .devices_cache
                    .iter()
                    .filter(|d| d.dev_connected() && !member_ids.contains(&d.dev_id()))
                    .map(|d| d.dev_id())
                    .collect()
            };
            if !to_disconnect.is_empty() {
                self.disconnect_many(to_disconnect)?;
            }
        }

        self.log(
            "info",
            &format!(
                "Launching scene \"{}\" ({} simultaneous devices)...",
                group_name,
                member_ids.len()
            ),
        );
        self.connect_many(member_ids)?;

        for member in &members {
            let member_id = member
                .get("deviceId")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let eligible = {
                let inner = self.inner.lock().unwrap();
                inner
                    .devices_cache
                    .iter()
                    .find(|d| d.dev_id() == member_id)
                    .map(|d| d.audio_supports_audio())
                    .unwrap_or(false)
            };
            if !eligible {
                continue;
            }
            let mut patch = Json::new_obj();
            if let Some(v) = member.get("volume") {
                patch.obj_set("volume", v.clone());
            }
            if let Some(v) = member.get("routing") {
                patch.obj_set("routing", v.clone());
            }
            if let Some(v) = member.get("manualOffsetMs") {
                patch.obj_set("manualOffsetMs", v.clone());
            }
            if let Some(v) = member.get("codec") {
                patch.obj_set("codec", v.clone());
            }
            if let Some(v) = member.get("eq") {
                patch.obj_set("eq", v.clone());
            }
            self.update_device_audio(&member_id, &patch)?;
        }

        let now = now_ms();
        self.store.update(|s| {
            if let Some(groups) = s.get_mut("groups").and_then(|v| v.as_arr_mut()) {
                for g in groups.iter_mut() {
                    if g.get("id").and_then(|v| v.as_str()) == Some(group_id) {
                        g.obj_set("lastActivatedAt", Json::Num(now as f64));
                    }
                }
            }
        });
        self.store.save(false);
        self.recompute_sync(true)?;
        self.emit_snapshot()?;

        let refreshed = self
            .store
            .get()
            .get("groups")
            .and_then(|v| v.as_arr())
            .and_then(|gs| {
                gs.iter()
                    .find(|g| g.get("id").and_then(|v| v.as_str()) == Some(group_id))
                    .cloned()
            })
            .unwrap_or(group);
        Ok(refreshed)
    }

    pub fn update_settings(&self, patch: &Json) -> Result<Json, String> {
        let current = self.get_settings();
        let current_mode = current
            .get("driverMode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let patch_mode = patch
            .get("driverMode")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let driver_changed = patch_mode.is_some() && patch_mode.as_deref() != Some(current_mode.as_str());
        let prev_watchdog = current
            .get("watchdogIntervalMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(2200.0);

        self.store.update(|s| {
            if let Some(settings) = s.get_mut("settings") {
                if let Some(mode) = patch.get("driverMode").and_then(|v| v.as_str()) {
                    if VALID_DRIVERS.contains(&mode) {
                        settings.obj_set("driverMode", Json::str(mode));
                    }
                }
                if let Some(Json::Bool(b)) = patch.get("lanRemoteEnabled") {
                    settings.obj_set("lanRemoteEnabled", Json::Bool(*b));
                }
                if let Some(Json::Bool(b)) = patch.get("autoReconnectOnStartup") {
                    settings.obj_set("autoReconnectOnStartup", Json::Bool(*b));
                }
                if let Some(Json::Bool(b)) = patch.get("autoCalibrateOnConnect") {
                    settings.obj_set("autoCalibrateOnConnect", Json::Bool(*b));
                }
                if let Some(Json::Bool(b)) = patch.get("autoSafetyBuffer") {
                    settings.obj_set("autoSafetyBuffer", Json::Bool(*b));
                }
                if let Some(stagger) = finite(patch.get("staggerPagingMs")) {
                    settings.obj_set(
                        "staggerPagingMs",
                        Json::Num(clamp(js_round(stagger), 40.0, 600.0)),
                    );
                }
                if let Some(watchdog) = finite(patch.get("watchdogIntervalMs")) {
                    settings.obj_set(
                        "watchdogIntervalMs",
                        Json::Num(clamp(js_round(watchdog), 1000.0, 30000.0)),
                    );
                }
            }
        });
        self.store.save(false);

        let updated = self.get_settings();
        let new_watchdog = updated
            .get("watchdogIntervalMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(2200.0);
        if new_watchdog != prev_watchdog {
            self.log(
                "info",
                &format!(
                    "Updated telemetry & proximity watchdog cadence to {:.1}s.",
                    new_watchdog / 1000.0
                ),
            );
        }

        if driver_changed {
            if let Some(mode) = &patch_mode {
                self.load_driver(mode)?;
            }
        }
        self.emit_snapshot()?;
        Ok(self.get_settings())
    }

    pub fn export_config(&self) -> Json {
        self.store.export_config()
    }

    pub fn import_config(&self, incoming: &Json) -> Result<Json, String> {
        let prev = self.store.get();
        let prev_driver = prev
            .get("settings")
            .and_then(|s| s.get("driverMode"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();

        self.store.import_config(incoming);

        let saved_sync = self
            .store
            .get()
            .get("syncOptions")
            .cloned()
            .unwrap_or_else(Json::new_obj);
        {
            let mut inner = self.inner.lock().unwrap();
            for key in ["enabled", "autoAlign", "driftCorrection", "safetyBufferMs", "masterVolume", "linkedVolume"] {
                if let Some(v) = saved_sync.get(key) {
                    inner.sync_state.obj_set(key, v.clone());
                }
            }
        }

        let next_settings = self.get_settings();
        let next_driver = next_settings
            .get("driverMode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if next_driver != prev_driver {
            self.load_driver(&next_driver)?;
        } else {
            self.apply_saved_device_prefs();
            self.recompute_sync(true)?;
        }

        let snap = self.get_snapshot()?;
        self.emit(&event_obj("snapshot", snap.clone()));
        self.log("info", "Imported PolyBlue configuration profile.");
        Ok(snap)
    }

    pub fn reset_to_defaults(&self) -> Result<Json, String> {
        self.store.reset();
        let saved_sync = self
            .store
            .get()
            .get("syncOptions")
            .cloned()
            .unwrap_or_else(Json::new_obj);
        {
            let mut inner = self.inner.lock().unwrap();
            let mut fresh = Json::new_obj();
            for key in ["enabled", "autoAlign", "driftCorrection", "safetyBufferMs", "masterVolume", "linkedVolume"] {
                if let Some(v) = saved_sync.get(key) {
                    fresh.obj_set(key, v.clone());
                }
            }
            fresh.obj_set("masterTargetLatencyMs", Json::Num(0.0));
            fresh.obj_set("maxPhaseErrorMs", Json::Num(0.0));
            fresh.obj_set("syncLocked", Json::Bool(true));
            fresh.obj_set("calibratedAt", Json::Null);
            inner.sync_state = fresh;
            inner.drift.clear();
            inner.proximity_cooldown.clear();
        }
        let mode = self
            .get_settings()
            .get("driverMode")
            .and_then(|v| v.as_str())
            .unwrap_or("auto")
            .to_string();
        self.load_driver(&mode)?;

        let snap = self.get_snapshot()?;
        self.emit(&event_obj("snapshot", snap.clone()));
        self.log(
            "info",
            "Reset all PolyBlue settings, scenes, and calibrations to factory defaults.",
        );
        Ok(snap)
    }

    fn tick_telemetry(&self) {
        struct BusyGuard(Arc<AtomicBool>);
        impl Drop for BusyGuard {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        if self.telemetry_busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let _guard = BusyGuard(Arc::clone(&self.telemetry_busy));
        self.tick_telemetry_inner();
    }

    fn tick_telemetry_inner(&self) {
        // Snapshot in-flight connection phases so polling never resets
        // progress bars mid-handshake.
        let in_flight: HashMap<String, (String, f64)> = {
            let inner = self.inner.lock().unwrap();
            let mut map = HashMap::new();
            for id in &inner.connecting_ids {
                if let Some(dev) = inner.devices_cache.iter().find(|d| &d.dev_id() == id) {
                    let phase = dev.get("phase").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let progress = dev.get("phaseProgress").and_then(|v| v.as_f64()).unwrap_or(0.0);
                    map.insert(id.clone(), (phase, progress));
                }
            }
            map
        };

        let driver = match self.driver() {
            Ok(d) => d,
            Err(_) => return,
        };
        let mut updated = match driver.poll_telemetry() {
            Ok(u) => u,
            Err(_) => return,
        };
        for dev in updated.iter_mut() {
            if let Some((phase, progress)) = in_flight.get(&dev.dev_id()) {
                if !dev.dev_connected() {
                    dev.obj_set("phase", Json::str(phase.as_str()));
                    dev.obj_set("phaseProgress", Json::Num(*progress));
                }
            }
        }

        {
            self.inner.lock().unwrap().devices_cache = updated;
        }
        self.apply_saved_device_prefs();

        let now = now_ms();
        let mut auto_connect_batch: Vec<String> = Vec::new();
        let mut disconnect_batch: Vec<String> = Vec::new();
        let mut warn_logs: Vec<String> = Vec::new();
        let mut tick_skews: HashMap<String, f64> = HashMap::new();

        {
            let mut inner = self.inner.lock().unwrap();
            let drift_correction = inner
                .sync_state
                .get("driftCorrection")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            for idx in 0..inner.devices_cache.len() {
                let (id, filtered_skew, cur_drift, prox_snapshot) = {
                    let dev = &inner.devices_cache[idx];
                    let id = dev.dev_id();
                    let mut filtered_skew = None;
                    if dev.dev_connected() && dev.audio_supports_audio() {
                        let synthetic_offset =
                            crate::domain::audio_get_f64(dev, "phaseDeltaMs")
                                + crate::domain::audio_get_f64(dev, "clockDriftPpm") * 0.002;
                        filtered_skew = Some(synthetic_offset);
                    }
                    let cur_drift = crate::domain::audio_get_f64(dev, "clockDriftPpm");
                    let prox_enabled = dev
                        .get("proximity")
                        .and_then(|p| p.get("enabled"))
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    let connecting = inner.connecting_ids.contains(&id);
                    let snapshot = if prox_enabled && !connecting {
                        Some((
                            inner.proximity_cooldown.get(&id).copied().unwrap_or(0),
                            dev.get("rssi").and_then(|v| v.as_f64()).unwrap_or(0.0),
                            dev.get("proximity")
                                .and_then(|p| p.get("autoDisconnectRssi"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(-88.0),
                            dev.get("proximity")
                                .and_then(|p| p.get("autoConnectRssi"))
                                .and_then(|v| v.as_f64())
                                .unwrap_or(-62.0),
                            dev.get("proximity")
                                .and_then(|p| p.get("autoReconnect"))
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false),
                            dev.get("paired").and_then(|v| v.as_bool()).unwrap_or(false),
                            dev.get("name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            dev.dev_connected(),
                        ))
                    } else {
                        None
                    };
                    (id, filtered_skew, cur_drift, snapshot)
                };

                if let Some(synthetic_offset) = filtered_skew {
                    // Integrate the driver-reported skew rate into the
                    // measurement (1.3): a constant offset input teaches
                    // the Kalman nothing, whereas the accumulated offset
                    // ∫skew·dt + phase error lets the skew state actually
                    // converge to each device's clock rate.
                    let dt_s = (((now - inner.last_tick_ms) as f64) / 1000.0).clamp(0.05, 30.0);
                    let estimator = inner
                        .drift
                        .entry(id.clone())
                        .or_insert_with(KalmanDriftEstimator::new);
                    let integrated = synthetic_offset
                        + estimator.offset_ms()
                        + cur_drift * dt_s * 0.001;
                    let (_offset, skew) = estimator.update(integrated, now);
                    tick_skews.insert(id.clone(), skew);
                    if drift_correction {
                        let blended = round2(cur_drift * 0.85 + skew * 0.15);
                        let dev = &mut inner.devices_cache[idx];
                        audio_set(dev, "clockDriftPpm", Json::Num(blended));
                    }
                }

                // Bidirectional Proximity Watchdog
                if let Some((last_act, rssi, auto_disconnect_rssi, auto_connect_rssi, auto_reconnect, paired, name, connected)) =
                    prox_snapshot
                {
                    if connected && rssi <= auto_disconnect_rssi && now - last_act > 15_000 {
                        inner.proximity_cooldown.insert(id.clone(), now);
                        warn_logs.push(format!(
                            "{} signal dropped to {} dBm; auto-pausing link.",
                            name,
                            format_num(rssi)
                        ));
                        disconnect_batch.push(id.clone());
                    } else if !connected
                        && paired
                        && auto_reconnect
                        && rssi >= auto_connect_rssi
                        && now - last_act > 30_000
                    {
                        inner.proximity_cooldown.insert(id.clone(), now);
                        auto_connect_batch.push(id.clone());
                    }
                }
            }
        }

        for msg in &warn_logs {
            self.log("warn", msg);
        }

        // Fire-and-forget proximity actions on detached threads (TS `void`).
        if let Some(engine) = self.strong_self() {
            for id in disconnect_batch {
                let e = Arc::clone(&engine);
                std::thread::Builder::new()
                    .name("polyblue-proximity".to_string())
                    .spawn(move || {
                        let _ = e.disconnect_many(vec![id]);
                    })
                    .ok();
            }
            if !auto_connect_batch.is_empty() {
                self.log(
                    "info",
                    &format!(
                        "Proximity watchdog detected {} paired device(s) in range.",
                        auto_connect_batch.len()
                    ),
                );
                let e = Arc::clone(&engine);
                std::thread::Builder::new()
                    .name("polyblue-proximity".to_string())
                    .spawn(move || {
                        let _ = e.connect_many(auto_connect_batch);
                    })
                    .ok();
            }
        }

        self.update_rf_protection();
        self.update_auto_safety();
        let _ = self.recompute_sync(false);
        self.apply_drift_compensation(&tick_skews, now);
        self.sample_stability(now);
        let _ = self.emit_snapshot();
    }
}

fn apply_custom_eq(dev: &mut Json, eq_patch: &Json) {
    let cur_bass = dev
        .get("audio")
        .and_then(|a| a.get("eq"))
        .and_then(|e| e.get("bassDb"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let cur_mid = dev
        .get("audio")
        .and_then(|a| a.get("eq"))
        .and_then(|e| e.get("midDb"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let cur_treble = dev
        .get("audio")
        .and_then(|a| a.get("eq"))
        .and_then(|e| e.get("trebleDb"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    let bass = finite(eq_patch.get("bassDb"))
        .map(|v| clamp(v, -12.0, 12.0))
        .unwrap_or(cur_bass);
    let mid = finite(eq_patch.get("midDb"))
        .map(|v| clamp(v, -12.0, 12.0))
        .unwrap_or(cur_mid);
    let treble = finite(eq_patch.get("trebleDb"))
        .map(|v| clamp(v, -12.0, 12.0))
        .unwrap_or(cur_treble);
    audio_set(dev, "eq", eq_obj("custom", bass, mid, treble));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_engine() -> Arc<Engine> {
        let dir = std::env::temp_dir().join(format!("polyblue-engine-test-{}", now_ms()));
        let settings = {
            let mut s = Json::new_obj();
            s.obj_set("driverMode", Json::str("virtual"));
            s.obj_set("autoReconnectOnStartup", Json::Bool(false));
            s
        };
        let engine = Engine::new_arc(Some(dir), 4720, None);
        engine.store.update(|st| {
            st.obj_set("settings", settings.clone());
        });
        engine.initialize().expect("initialize");
        engine
    }

    #[test]
    fn virtual_boot_and_sync_lock() {
        let engine = test_engine();
        let snap = engine.get_snapshot().expect("snapshot");
        let devices = snap.get("devices").unwrap().as_arr().unwrap();
        // 9 seeds visible initially (Marshall + Xbox are discoverable-only)
        assert!(devices.len() >= 9, "expected >=9 devices, got {}", devices.len());
        let ids: Vec<String> = devices.iter().map(|d| d.dev_id()).collect();
        assert!(ids.contains(&"7C:96:D2:4A:1B:88".to_string()));

        let outcome = engine
            .connect_many(vec![
                "58:FC:C6:81:F0:2A".to_string(),
                "2C:41:A1:67:C4:09".to_string(),
                "D0:8A:55:77:8E:3C".to_string(),
            ])
            .expect("connect");
        assert_eq!(outcome.failed.len(), 0);
        assert_eq!(outcome.connected.len(), 3);

        let snap = engine.get_snapshot().unwrap();
        let sync = snap.get("sync").unwrap();
        assert_eq!(sync.get("syncLocked").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(sync.get("maxPhaseErrorMs").and_then(|v| v.as_f64()), Some(0.0));
        // Sony (pre-connected LDAC 196) sets the target: 196 + 12 = 208
        assert_eq!(sync.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(208.0));
        assert_eq!(snap.get("adapter").unwrap().get("activeLinks").and_then(|v| v.as_f64()), Some(6.0));
    }

    #[test]
    fn sync_confidence_and_stability_recorded() {
        let engine = test_engine();
        engine.tick_telemetry_inner();
        let stability = engine.sync_stability();
        let n = stability.get("samples").and_then(|v| v.as_f64()).unwrap_or(0.0);
        assert!(n >= 1.0, "expected at least one stability sample, got {n}");
        let snap = engine.get_snapshot().expect("snapshot");
        let sync = snap.get("sync").expect("sync state");
        let conf = sync
            .get("syncConfidence")
            .and_then(|v| v.as_f64())
            .expect("syncConfidence present after recompute");
        assert!((0.0..=100.0).contains(&conf), "confidence in range: {conf}");
        assert!(matches!(
            sync.get("syncHealth").and_then(|v| v.as_str()),
            Some("A" | "B" | "C" | "D")
        ));
    }

    #[test]
    fn auto_safety_governor_raises_buffer_under_stress() {
        let engine = test_engine();
        let mut patch = Json::new_obj();
        patch.obj_set("autoSafetyBuffer", Json::Bool(true));
        engine.update_settings(&patch).expect("enable governor");
        {
            let mut inner = engine.inner.lock().unwrap();
            inner.sync_state.obj_set("safetyBufferMs", Json::Num(12.0));
            inner.safety_bad_ticks = 1;
            for dev in inner.devices_cache.iter_mut() {
                if dev.dev_connected() && dev.audio_supports_audio() {
                    dev.obj_set("jitterMs", Json::Num(14.0));
                    dev.obj_set("packetLossPct", Json::Num(6.0));
                }
            }
        }
        engine.update_auto_safety();
        let inner = engine.inner.lock().unwrap();
        let safety = inner
            .sync_state
            .get("safetyBufferMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        assert!(safety > 12.0, "governor should raise safety under stress, got {safety}");
    }

    #[test]
    fn kalman_skew_getter_tracks_rising_offsets() {
        let mut est = KalmanDriftEstimator::new();
        let mut t = 0i64;
        for i in 0..40 {
            t += 1000;
            est.update(i as f64 * 0.5, t);
        }
        assert!(
            est.skew_ppm() > 0.0,
            "rising offsets should yield positive skew, got {}",
            est.skew_ppm()
        );
        assert!(est.offset_ms() > 0.0);
    }

    #[test]
    fn drift_report_and_calibration_freshness() {
        let engine = test_engine();
        let report = engine.drift_report();
        assert_eq!(report.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            report.get("horizonMin").and_then(|v| v.as_f64()),
            Some(10.0)
        );
        let devices = report
            .get("devices")
            .and_then(|v| v.as_arr())
            .expect("devices array");
        assert!(
            !devices.is_empty(),
            "expected connected audio devices in drift report"
        );
        for d in devices {
            assert!(d.get("skewVsRefPpm").is_some());
            assert!(d.get("predictedDrift10mMs").is_some());
            assert!(d.get("calibrated").is_some());
        }

        let target_id = devices[0]
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap()
            .to_string();
        engine.calibrate_device(&target_id).expect("calibrate");

        let find_row = |e: &Engine| -> Json {
            e.sync_analysis()
                .get("devices")
                .and_then(|v| v.as_arr())
                .unwrap()
                .iter()
                .find(|d| d.get("id").and_then(|v| v.as_str()) == Some(target_id.as_str()))
                .expect("analysis row")
                .clone()
        };
        let row = find_row(&engine);
        assert_eq!(row.get("calibrated").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            row.get("calibrationStale").and_then(|v| v.as_bool()),
            Some(false)
        );
        let age = row
            .get("calibrationAgeSec")
            .and_then(|v| v.as_f64())
            .expect("age secs");
        assert!(age >= 0.0 && age < 60.0, "fresh calibration age, got {age}");

        // Backdate the calibration by an hour: it must report stale.
        {
            let mut inner = engine.inner.lock().unwrap();
            for dev in inner.devices_cache.iter_mut() {
                if dev.dev_id() == target_id {
                    audio_set(
                        dev,
                        "measuredAtMs",
                        Json::Num((now_ms() - 3_600_000) as f64),
                    );
                }
            }
        }
        let row = find_row(&engine);
        assert_eq!(
            row.get("calibrationStale").and_then(|v| v.as_bool()),
            Some(true)
        );
    }

    #[test]
    fn auto_safety_governor_predictive_on_rising_trend() {
        let engine = test_engine();
        let mut patch = Json::new_obj();
        patch.obj_set("autoSafetyBuffer", Json::Bool(true));
        engine.update_settings(&patch).expect("enable governor");
        {
            let mut inner = engine.inner.lock().unwrap();
            inner.sync_state.obj_set("safetyBufferMs", Json::Num(12.0));
            inner.safety_bad_ticks = 1;
            // Stress ≈ 2.4 — below the 3.0 threshold, inside the
            // predictive band (> 2.0 with a rising trend).
            for dev in inner.devices_cache.iter_mut() {
                if dev.dev_connected() && dev.audio_supports_audio() {
                    dev.obj_set("jitterMs", Json::Num(6.0));
                    dev.obj_set("packetLossPct", Json::Num(1.2));
                }
            }
            for i in 0..6i64 {
                inner.stability.push_back(StabilitySample {
                    ts_ms: now_ms() + i,
                    target_ms: 208.0,
                    phase_error_ms: 0.2 + i as f64 * 0.3,
                    avg_jitter_ms: 1.0 + i as f64 * 0.5,
                    avg_loss_pct: 0.2,
                    confidence: 90.0,
                });
            }
        }
        engine.update_auto_safety();
        let inner = engine.inner.lock().unwrap();
        let safety = inner
            .sync_state
            .get("safetyBufferMs")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        assert!(
            safety > 12.0,
            "predictive governor should raise safety on rising trend, got {safety}"
        );
    }

    #[test]
    fn default_scenes_exist() {
        let engine = test_engine();
        let snap = engine.get_snapshot().unwrap();
        let groups = snap.get("groups").unwrap().as_arr().unwrap();
        let party = groups.iter().find(|g| g.get("id").and_then(|v| v.as_str()) == Some("grp-party-stereo")).expect("party scene");
        let members = party.get("members").unwrap().as_arr().unwrap();
        assert_eq!(members[0].get("routing").and_then(|v| v.as_str()), Some("left"));
        assert_eq!(members[0].get("deviceId").and_then(|v| v.as_str()), Some("58:FC:C6:81:F0:2A"));
        assert_eq!(members[1].get("routing").and_then(|v| v.as_str()), Some("right"));
    }

    #[test]
    fn auto_align_preserves_manual_offsets() {
        let engine = test_engine();
        engine
            .update_device_audio(
                "7C:96:D2:4A:1B:88",
                &Json::parse(r#"{"manualOffsetMs":7.5}"#).unwrap(),
            )
            .unwrap();
        let sync = engine.auto_align_all().unwrap();
        assert_eq!(sync.get("enabled").and_then(|v| v.as_bool()), Some(true));
        let snap = engine.get_snapshot().unwrap();
        let sony = snap
            .get("devices")
            .unwrap()
            .as_arr()
            .unwrap()
            .iter()
            .find(|d| d.dev_id() == "7C:96:D2:4A:1B:88")
            .unwrap();
        assert_eq!(
            sony.get("audio").unwrap().get("manualOffsetMs").and_then(|v| v.as_f64()),
            Some(7.5)
        );
    }

    #[test]
    fn codec_switch_respects_supported_list() {
        let engine = test_engine();
        // Sony supports LDAC/AAC/SBC — APTX_HD must be rejected silently.
        let dev = engine
            .update_device_audio("7C:96:D2:4A:1B:88", &Json::parse(r#"{"codec":"APTX_HD"}"#).unwrap())
            .unwrap();
        assert_eq!(
            dev.get("audio").unwrap().get("codec").and_then(|v| v.as_str()),
            Some("LDAC")
        );
        let dev = engine
            .update_device_audio("7C:96:D2:4A:1B:88", &Json::parse(r#"{"codec":"AAC"}"#).unwrap())
            .unwrap();
        assert_eq!(
            dev.get("audio").unwrap().get("codec").and_then(|v| v.as_str()),
            Some("AAC")
        );
        assert_eq!(
            dev.get("audio").unwrap().get("intrinsicLatencyMs").and_then(|v| v.as_f64()),
            Some(148.0)
        );
    }

    #[test]
    fn auto_quality_upgrades_within_sync_budget() {
        let engine = test_engine();
        // Sony (LDAC, 196ms intrinsic) is pre-connected and sets the budget.
        engine
            .connect_many(vec!["58:FC:C6:81:F0:2A".to_string()])
            .expect("connect jbl");
        let snap = engine.get_snapshot().unwrap();
        let devices = snap.get("devices").unwrap().as_arr().unwrap();
        let jbl = devices
            .iter()
            .find(|d| d.dev_id() == "58:FC:C6:81:F0:2A")
            .unwrap();
        let audio = jbl.get("audio").unwrap();
        // SBC max tier (bitpool 75): 482 kbps at 194ms — fits Sony's 196ms
        // budget, so the upgrade is free (sync target stays 208ms).
        assert_eq!(audio.get("qualityTier").and_then(|v| v.as_str()), Some("max"));
        assert_eq!(
            audio.get("intrinsicLatencyMs").and_then(|v| v.as_f64()),
            Some(194.0)
        );
        assert_eq!(jbl.get("bitrateKbps").and_then(|v| v.as_f64()), Some(482.0));
        let sony = devices
            .iter()
            .find(|d| d.dev_id() == "7C:96:D2:4A:1B:88")
            .unwrap();
        assert_eq!(
            sony.get("audio")
                .unwrap()
                .get("qualityTier")
                .and_then(|v| v.as_str()),
            Some("max")
        );
        assert_eq!(
            snap.get("sync")
                .unwrap()
                .get("masterTargetLatencyMs")
                .and_then(|v| v.as_f64()),
            Some(208.0)
        );
    }

    #[test]
    fn explicit_quality_mode_sets_tier() {
        let engine = test_engine();
        engine
            .connect_many(vec!["58:FC:C6:81:F0:2A".to_string()])
            .expect("connect jbl");
        let patch = Json::parse(r#"{"qualityMode":"standard"}"#).unwrap();
        let dev = engine
            .update_device_audio("58:FC:C6:81:F0:2A", &patch)
            .expect("patch standard");
        let audio = dev.get("audio").unwrap();
        assert_eq!(audio.get("qualityMode").and_then(|v| v.as_str()), Some("standard"));
        assert_eq!(audio.get("qualityTier").and_then(|v| v.as_str()), Some("standard"));
        assert_eq!(
            audio.get("intrinsicLatencyMs").and_then(|v| v.as_f64()),
            Some(186.0)
        );
        assert_eq!(dev.get("bitrateKbps").and_then(|v| v.as_f64()), Some(328.0));

        let patch = Json::parse(r#"{"qualityMode":"high"}"#).unwrap();
        let dev = engine
            .update_device_audio("58:FC:C6:81:F0:2A", &patch)
            .expect("patch high");
        let audio = dev.get("audio").unwrap();
        assert_eq!(audio.get("qualityTier").and_then(|v| v.as_str()), Some("high"));
        assert_eq!(
            audio.get("intrinsicLatencyMs").and_then(|v| v.as_f64()),
            Some(190.0)
        );
        assert_eq!(dev.get("bitrateKbps").and_then(|v| v.as_f64()), Some(405.0));
    }

    #[test]
    fn drift_compensation_folds_skew_into_delays() {
        let engine = test_engine();
        engine
            .connect_many(vec!["58:FC:C6:81:F0:2A".to_string()])
            .expect("connect jbl");
        engine.recompute_sync(true).expect("recompute");
        let plan_applied = {
            let snap = engine.get_snapshot().unwrap();
            let sony = snap
                .get("devices")
                .unwrap()
                .as_arr()
                .unwrap()
                .iter()
                .find(|d| d.dev_id() == "7C:96:D2:4A:1B:88")
                .unwrap()
                .clone();
            audio_get_f64(&sony, "appliedDelayMs")
        };
        assert_eq!(plan_applied, 12.0);

        // Simulate 60s of clock skew against the group reference clock.
        let mut skews = HashMap::new();
        skews.insert("7C:96:D2:4A:1B:88".to_string(), 25.0);
        skews.insert("40:98:AD:9E:33:12".to_string(), -15.0);
        skews.insert("58:FC:C6:81:F0:2A".to_string(), 5.0);
        {
            let mut inner = engine.inner.lock().unwrap();
            inner.last_tick_ms = now_ms() - 60_000;
        }
        engine.apply_drift_compensation(&skews, now_ms());

        let snap = engine.get_snapshot().unwrap();
        let sony = snap
            .get("devices")
            .unwrap()
            .as_arr()
            .unwrap()
            .iter()
            .find(|d| d.dev_id() == "7C:96:D2:4A:1B:88")
            .unwrap();
        // ref = mean(25, -15, 5) = 5ppm → Sony accum = (25-5)*60000e-6 = 1.2ms.
        // Compensated applied delay = 12 - 1.2 = 10.8ms, phase error stays 0.
        assert_eq!(audio_get_f64(sony, "appliedDelayMs"), 10.8);
        assert_eq!(audio_get_f64(sony, "phaseDeltaMs"), 0.0);
    }

    #[test]
    fn unknown_device_errors_carry_not_found() {
        let engine = test_engine();
        let err = engine
            .update_device_audio("00:11:22:33:44:55", &Json::new_obj())
            .unwrap_err();
        assert!(err.contains("not found"), "got: {}", err);
        let err = engine.delete_group("grp-nope").unwrap_err();
        assert!(err.contains("not found"), "got: {}", err);
    }

    #[test]
    fn external_device_registers_on_virtual() {
        let engine = test_engine();
        let input = Json::parse(r#"{"id":"FE:ED:00:00:00:09","name":"Web Sensor","rssi":-44,"batteryLevel":55}"#).unwrap();
        let dev = engine.register_external_device(&input).unwrap();
        assert_eq!(dev.get("vendor").and_then(|v| v.as_str()), Some("Web Bluetooth BLE"));
        assert_eq!(dev.get("batteryLevel").and_then(|v| v.as_f64()), Some(55.0));
    }
}
