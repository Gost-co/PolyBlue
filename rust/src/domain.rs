//! Domain model mirroring `@polyblue/shared` exactly: codec table, GATT/MAC
//! helpers, distance estimation, zero-drift sync math (incl. the Kalman
//! drift estimator), and the piconet RF budget. Devices/profile/groups are
//! held as insertion-ordered JSON objects exactly like the TypeScript
//! originals so the wire/state formats are byte-compatible.

use crate::json::Json;
use std::sync::atomic::{AtomicU64, Ordering};

// ---------------------------------------------------------------------------
// Numeric helpers mirroring JS semantics
// ---------------------------------------------------------------------------

/// JS `Math.round`: rounds half toward +infinity.
pub fn js_round(x: f64) -> f64 {
    (x + 0.5).floor()
}

/// JS `Math.round(n * 100) / 100`
pub fn round2(x: f64) -> f64 {
    js_round(x * 100.0) / 100.0
}

/// JS `Number(x.toFixed(2))` — cosmetic 2-decimal rounding for telemetry.
pub fn round2_display(x: f64) -> f64 {
    round2(x)
}

pub fn clamp(x: f64, lo: f64, hi: f64) -> f64 {
    x.max(lo).min(hi)
}

pub fn now_ms() -> i64 {
    let d = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    d.as_millis() as i64
}

/// Formats a number the way JS template literals / JSON.stringify do
/// (shortest round-trip, integers without a decimal point).
pub fn format_num(x: f64) -> String {
    if x.is_finite() && x == x.trunc() && x.abs() < 9.007_199_254_740_992e15 {
        format!("{}", x as i64)
    } else if x.is_finite() {
        format!("{}", x)
    } else {
        "null".to_string()
    }
}

// ---------------------------------------------------------------------------
// Small deterministic RNG (std has no rand) — xorshift64*
// ---------------------------------------------------------------------------

static RNG_STATE: AtomicU64 = AtomicU64::new(0);

fn rng_next_u64() -> u64 {
    let mut seed = RNG_STATE.load(Ordering::Relaxed);
    if seed == 0 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        seed = nanos ^ ((std::process::id() as u64) << 32) ^ 0xA076_1D64_78BD_642F;
        if seed == 0 {
            seed = 0x9E37_79B9_7F4A_7C15;
        }
        let _ = RNG_STATE.compare_exchange(0, seed, Ordering::Relaxed, Ordering::Relaxed);
        return rng_next_u64();
    }
    loop {
        let mut x = seed;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let next = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        match RNG_STATE.compare_exchange_weak(seed, x, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(cur) => seed = cur,
        }
    }
}

/// Uniform in [0, 1) like `Math.random()`.
pub fn rand_f64() -> f64 {
    (rng_next_u64() >> 11) as f64 / (1u64 << 53) as f64
}

pub fn to_base36(mut n: u64) -> String {
    if n == 0 {
        return "0".to_string();
    }
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    let mut out = Vec::new();
    while n > 0 {
        out.push(digits[(n % 36) as usize]);
        n /= 36;
    }
    out.reverse();
    String::from_utf8(out).unwrap()
}

/// Mirrors `grp-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`.
pub fn new_group_id(now: i64) -> String {
    let mut suffix = String::with_capacity(6);
    let mut v = rng_next_u64();
    let digits = b"0123456789abcdefghijklmnopqrstuvwxyz";
    for _ in 0..6 {
        suffix.push(digits[(v % 36) as usize] as char);
        v /= 36;
    }
    format!("grp-{}-{}", to_base36(now.max(0) as u64), suffix)
}

// ---------------------------------------------------------------------------
// Codecs (shared/src/codecs.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct CodecSpec {
    pub id: &'static str,
    pub label: &'static str,
    pub family: &'static str,
    pub base_latency_ms: f64,
    pub typical_jitter_ms: f64,
    pub bitrate_kbps: f64,
    pub sample_rate_hz: f64,
    pub airtime_weight: f64,
    pub description: &'static str,
}

impl CodecSpec {
    pub fn to_json(&self) -> Json {
        let mut o = Json::new_obj();
        o.obj_set("id", Json::str(self.id));
        o.obj_set("label", Json::str(self.label));
        o.obj_set("family", Json::str(self.family));
        o.obj_set("baseLatencyMs", Json::Num(self.base_latency_ms));
        o.obj_set("typicalJitterMs", Json::Num(self.typical_jitter_ms));
        o.obj_set("bitrateKbps", Json::Num(self.bitrate_kbps));
        o.obj_set("sampleRateHz", Json::Num(self.sample_rate_hz));
        o.obj_set("airtimeWeight", Json::Num(self.airtime_weight));
        o.obj_set("description", Json::str(self.description));
        o
    }
}

/// Key order matches the TS `CODEC_SPECS` record literal.
pub const CODEC_SPECS: &[CodecSpec] = &[
    CodecSpec { id: "LC3", label: "LC3 (LE Audio)", family: "LE Audio", base_latency_ms: 22.0, typical_jitter_ms: 1.4, bitrate_kbps: 192.0, sample_rate_hz: 48000.0, airtime_weight: 10.0, description: "Isochronous LE Audio codec with ultra-low latency and multi-stream broadcast support." },
    CodecSpec { id: "APTX_LL", label: "aptX Low Latency", family: "Qualcomm", base_latency_ms: 38.0, typical_jitter_ms: 2.0, bitrate_kbps: 352.0, sample_rate_hz: 48000.0, airtime_weight: 18.0, description: "Low-latency A2DP transport optimized for lip-sync video and real-time audio." },
    CodecSpec { id: "APTX_ADAPTIVE", label: "aptX Adaptive", family: "Qualcomm", base_latency_ms: 68.0, typical_jitter_ms: 2.8, bitrate_kbps: 420.0, sample_rate_hz: 96000.0, airtime_weight: 22.0, description: "Dynamically scales bitrate and buffer depth based on RF link conditions." },
    CodecSpec { id: "APTX", label: "aptX Classic", family: "Qualcomm", base_latency_ms: 128.0, typical_jitter_ms: 3.5, bitrate_kbps: 352.0, sample_rate_hz: 48000.0, airtime_weight: 19.0, description: "Fixed-ratio ADPCM codec with reliable multi-link compatibility." },
    CodecSpec { id: "APTX_HD", label: "aptX HD", family: "Qualcomm", base_latency_ms: 162.0, typical_jitter_ms: 4.1, bitrate_kbps: 576.0, sample_rate_hz: 48000.0, airtime_weight: 31.0, description: "24-bit high-definition A2DP stream for critical listening." },
    CodecSpec { id: "AAC", label: "AAC", family: "Apple/AAC", base_latency_ms: 148.0, typical_jitter_ms: 3.8, bitrate_kbps: 256.0, sample_rate_hz: 44100.0, airtime_weight: 15.0, description: "Efficient psychoacoustic codec widely supported on macOS, iOS, and modern headsets." },
    CodecSpec { id: "SBC", label: "SBC", family: "Bluetooth SIG", base_latency_ms: 186.0, typical_jitter_ms: 5.2, bitrate_kbps: 328.0, sample_rate_hz: 44100.0, airtime_weight: 18.0, description: "Universal mandatory A2DP codec supported by virtually all Bluetooth audio sinks." },
    CodecSpec { id: "LDAC", label: "LDAC", family: "Sony", base_latency_ms: 196.0, typical_jitter_ms: 4.6, bitrate_kbps: 990.0, sample_rate_hz: 96000.0, airtime_weight: 48.0, description: "High-resolution 990 kbps stream; uses substantial shared radio airtime in multi-link mode." },
    CodecSpec { id: "MSBC", label: "mSBC (Hands-Free)", family: "Bluetooth SIG", base_latency_ms: 52.0, typical_jitter_ms: 2.5, bitrate_kbps: 64.0, sample_rate_hz: 16000.0, airtime_weight: 8.0, description: "Wideband voice codec for bidirectional HFP headset communication." },
];

pub fn codec_spec(id: &str) -> &'static CodecSpec {
    CODEC_SPECS
        .iter()
        .find(|s| s.id == id)
        .unwrap_or_else(|| CODEC_SPECS.iter().find(|s| s.id == "SBC").unwrap())
}

pub fn is_valid_codec(id: &str) -> bool {
    CODEC_SPECS.iter().any(|s| s.id == id)
}

// ---------------------------------------------------------------------------
// Per-codec quality tiers
//
// The base `CODEC_SPECS` values model each codec's maximum-quality operating
// point. Many codecs can trade fidelity for latency/airtime (SBC bitpool,
// LDAC SQ/HQ/MQ bitrates, LC3 frame bitrate, AAC bitpool, aptX Adaptive
// leg). A tier adjusts bitrate/latency/jitter/airtime relative to the spec
// base. `standard` is the codec's default negotiation point; `max` is the
// spec base itself (delta 0) except where noted.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct CodecTier {
    pub mode: &'static str,
    pub bitrate_kbps: f64,
    pub latency_delta_ms: f64,
    pub jitter_delta_ms: f64,
    pub airtime_delta: f64,
    pub note: &'static str,
}

const LC3_TIERS: &[CodecTier] = &[
    CodecTier { mode: "standard", bitrate_kbps: 192.0, latency_delta_ms: 0.0, jitter_delta_ms: 0.0, airtime_delta: 0.0, note: "96 kbps/channel" },
    CodecTier { mode: "high", bitrate_kbps: 256.0, latency_delta_ms: 2.0, jitter_delta_ms: 0.2, airtime_delta: 3.0, note: "128 kbps/channel" },
    CodecTier { mode: "max", bitrate_kbps: 320.0, latency_delta_ms: 4.0, jitter_delta_ms: 0.4, airtime_delta: 6.0, note: "160 kbps/channel" },
];
const AAC_TIERS: &[CodecTier] = &[
    CodecTier { mode: "standard", bitrate_kbps: 256.0, latency_delta_ms: 0.0, jitter_delta_ms: 0.0, airtime_delta: 0.0, note: "Bitpool 250" },
    CodecTier { mode: "high", bitrate_kbps: 320.0, latency_delta_ms: 4.0, jitter_delta_ms: 0.3, airtime_delta: 3.0, note: "Bitpool 255 + afterburner" },
];
const SBC_TIERS: &[CodecTier] = &[
    CodecTier { mode: "standard", bitrate_kbps: 328.0, latency_delta_ms: 0.0, jitter_delta_ms: 0.0, airtime_delta: 0.0, note: "Bitpool 51" },
    CodecTier { mode: "high", bitrate_kbps: 405.0, latency_delta_ms: 4.0, jitter_delta_ms: 0.4, airtime_delta: 3.0, note: "Bitpool 63" },
    CodecTier { mode: "max", bitrate_kbps: 482.0, latency_delta_ms: 8.0, jitter_delta_ms: 0.8, airtime_delta: 6.0, note: "Bitpool 75 (near SBC-HD)" },
];
const LDAC_TIERS: &[CodecTier] = &[
    CodecTier { mode: "standard", bitrate_kbps: 330.0, latency_delta_ms: -8.0, jitter_delta_ms: -0.6, airtime_delta: -18.0, note: "SQ 330 kbps" },
    CodecTier { mode: "high", bitrate_kbps: 660.0, latency_delta_ms: -3.0, jitter_delta_ms: -0.2, airtime_delta: -9.0, note: "HQ 660 kbps" },
    CodecTier { mode: "max", bitrate_kbps: 990.0, latency_delta_ms: 0.0, jitter_delta_ms: 0.0, airtime_delta: 0.0, note: "MQ 990 kbps" },
];
const APTX_ADAPTIVE_TIERS: &[CodecTier] = &[
    CodecTier { mode: "standard", bitrate_kbps: 252.0, latency_delta_ms: -8.0, jitter_delta_ms: -0.5, airtime_delta: -8.0, note: "aptX 252 kbps leg" },
    CodecTier { mode: "high", bitrate_kbps: 420.0, latency_delta_ms: 0.0, jitter_delta_ms: 0.0, airtime_delta: 0.0, note: "aptX HD 420 kbps leg" },
    CodecTier { mode: "max", bitrate_kbps: 576.0, latency_delta_ms: 6.0, jitter_delta_ms: 0.4, airtime_delta: 8.0, note: "aptX HD 576 kbps leg" },
];

pub const QUALITY_MODES: [&str; 4] = ["auto", "standard", "high", "max"];

pub fn is_valid_quality_mode(mode: &str) -> bool {
    QUALITY_MODES.contains(&mode)
}

pub fn codec_tiers(codec_id: &str) -> &'static [CodecTier] {
    match codec_id {
        "LC3" => LC3_TIERS,
        "AAC" => AAC_TIERS,
        "SBC" => SBC_TIERS,
        "LDAC" => LDAC_TIERS,
        "APTX_ADAPTIVE" => APTX_ADAPTIVE_TIERS,
        _ => &[],
    }
}

pub fn codec_tier(codec_id: &str, mode: &str) -> Option<&'static CodecTier> {
    codec_tiers(codec_id).iter().find(|t| t.mode == mode)
}

/// Effective `(latencyMs, jitterMs, bitrateKbps, airtime)` for a codec at a
/// quality mode. `auto`/unknown modes and tier-less codecs return the spec
/// base values (the engine resolves `auto` against the group budget first).
pub fn effective_codec_params(codec_id: &str, mode: &str) -> (f64, f64, f64, f64) {
    let spec = codec_spec(codec_id);
    match codec_tier(codec_id, mode) {
        Some(t) => (
            spec.base_latency_ms + t.latency_delta_ms,
            (spec.typical_jitter_ms + t.jitter_delta_ms).max(0.1),
            t.bitrate_kbps,
            (spec.airtime_weight + t.airtime_delta).max(1.0),
        ),
        None => (
            spec.base_latency_ms,
            spec.typical_jitter_ms,
            spec.bitrate_kbps,
            spec.airtime_weight,
        ),
    }
}

/// Highest-fidelity tier whose latency still fits the group's existing sync
/// budget — i.e. a quality upgrade that costs zero additional master
/// latency. Returns `None` when no tier beats the standard operating point.
pub fn best_free_tier(spec: &CodecSpec, budget_base_ms: f64, manual_offset_ms: f64) -> Option<&'static CodecTier> {
    let mut best: Option<&CodecTier> = None;
    for tier in codec_tiers(spec.id) {
        let base = (spec.base_latency_ms + tier.latency_delta_ms + manual_offset_ms).max(5.0);
        if base <= budget_base_ms + 1e-9 {
            match best {
                Some(b) if b.bitrate_kbps >= tier.bitrate_kbps => {}
                _ => best = Some(tier),
            }
        }
    }
    match best {
        Some(t) if t.mode != "standard" => Some(t),
        _ => None,
    }
}

/// Phase-error accumulated (ms) when a device clock skews `skew_ppm` against
/// the reference clock over `dt_ms` — ppm is µs/s, so ms = ppm·dt·1e-6.
pub fn drift_compensation_ms(skew_ppm: f64, ref_skew_ppm: f64, dt_ms: f64) -> f64 {
    (skew_ppm - ref_skew_ppm) * dt_ms * 1e-6
}

// ---------------------------------------------------------------------------
// EQ presets (shared/src/codecs.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
pub struct EqPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub bass_db: f64,
    pub mid_db: f64,
    pub treble_db: f64,
}

pub const EQ_PRESETS: &[EqPreset] = &[
    EqPreset { id: "flat", label: "Flat Reference", bass_db: 0.0, mid_db: 0.0, treble_db: 0.0 },
    EqPreset { id: "bass_boost", label: "Deep Bass", bass_db: 6.0, mid_db: -1.0, treble_db: 2.0 },
    EqPreset { id: "vocal", label: "Vocal Clarity", bass_db: -2.0, mid_db: 4.5, treble_db: 2.5 },
    EqPreset { id: "studio", label: "Studio Monitor", bass_db: 1.0, mid_db: 0.5, treble_db: 1.5 },
    EqPreset { id: "night", label: "Late Night", bass_db: -4.0, mid_db: 2.0, treble_db: -2.0 },
];

pub fn eq_preset(id: &str) -> Option<&'static EqPreset> {
    EQ_PRESETS.iter().find(|p| p.id == id)
}

pub fn eq_obj(preset: &str, bass_db: f64, mid_db: f64, treble_db: f64) -> Json {
    let mut eq = Json::new_obj();
    eq.obj_set("preset", Json::str(preset));
    eq.obj_set("bassDb", Json::Num(bass_db));
    eq.obj_set("midDb", Json::Num(mid_db));
    eq.obj_set("trebleDb", Json::Num(treble_db));
    eq
}

pub fn flat_eq() -> Json {
    eq_obj("flat", 0.0, 0.0, 0.0)
}

// ---------------------------------------------------------------------------
// MAC helpers + vendor lookup (shared/src/gatt.ts)
// ---------------------------------------------------------------------------

pub fn normalize_mac(input: &str) -> String {
    input.trim().to_uppercase().replace('-', ":")
}

pub fn is_valid_mac(input: &str) -> bool {
    let normalized = normalize_mac(input);
    let parts: Vec<&str> = normalized.split(':').collect();
    parts.len() == 6
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()))
}

const OUI_VENDORS: &[(&str, &str)] = &[
    ("00:1A:7D", "Cyber-Blue / Generic HCI"),
    ("04:52:C7", "Bose Corporation"),
    ("14:3F:A6", "Sony Corporation"),
    ("28:11:A5", "Bose Corporation"),
    ("2C:41:A1", "Bose Corporation"),
    ("38:18:4C", "Sony Corporation"),
    ("40:98:AD", "Apple Inc."),
    ("58:FC:C6", "JBL / Harman"),
    ("64:A2:F9", "JBL / Harman"),
    ("70:26:05", "Sony Corporation"),
    ("7C:96:D2", "Sony Corporation"),
    ("80:99:E7", "Sennheiser"),
    ("94:DB:56", "Sony Corporation"),
    ("A4:5E:60", "Apple Inc."),
    ("B8:27:EB", "Raspberry Pi"),
    ("C4:9D:ED", "Microsoft Corporation"),
    ("D0:8A:55", "Logitech"),
    ("DC:2C:26", "Keychron"),
    ("E4:17:D8", "8BitDo / HID"),
    ("E8:AB:FA", "Anker Soundcore"),
    ("F0:13:C3", "Polar Electro"),
    ("F4:4E:FC", "Samsung Electronics"),
];

pub fn lookup_vendor(mac: &str) -> String {
    let normalized = normalize_mac(mac);
    let prefix: String = normalized.chars().take(8).collect();
    for (oui, vendor) in OUI_VENDORS {
        if prefix == *oui {
            return (*vendor).to_string();
        }
    }
    "Bluetooth Device".to_string()
}

/// Estimates physical distance in meters from RSSI using the log-distance
/// path loss model (txPower = -59 dBm at 1m, path-loss exponent 2.4).
pub fn estimate_distance_meters(rssi: f64) -> f64 {
    if rssi >= 0.0 {
        return 0.2;
    }
    let ratio = (-59.0 - rssi) / (10.0 * 2.4);
    let meters = 10f64.powf(ratio);
    js_round(clamp(meters, 0.2, 30.0) * 10.0) / 10.0
}

/// Stable radar angle from an id string: `h = (h * 31 + code) % 360`.
pub fn stable_angle(id: &str) -> i64 {
    let mut hash: i64 = 0;
    for c in id.chars() {
        hash = (hash * 31 + c as i64) % 360;
    }
    hash
}

// ---------------------------------------------------------------------------
// JSON-object accessors for the device/profile shapes
// ---------------------------------------------------------------------------

pub trait DeviceExt {
    fn dev_id(&self) -> String;
    fn dev_connected(&self) -> bool;
    fn audio_supports_audio(&self) -> bool;
}

impl DeviceExt for Json {
    fn dev_id(&self) -> String {
        self.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string()
    }
    fn dev_connected(&self) -> bool {
        self.get("connected").and_then(|v| v.as_bool()).unwrap_or(false)
    }
    fn audio_supports_audio(&self) -> bool {
        self.get("audio")
            .and_then(|a| a.get("supportsAudio"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
    }
}

pub fn audio_get_str(dev: &Json, key: &str) -> String {
    dev.get("audio")
        .and_then(|a| a.get(key))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string()
}

pub fn audio_get_f64(dev: &Json, key: &str) -> f64 {
    dev.get("audio")
        .and_then(|a| a.get(key))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

pub fn audio_set(dev: &mut Json, key: &str, value: Json) {
    if let Some(audio) = dev.get_mut("audio") {
        audio.obj_set(key, value);
    }
}

/// Effective planning base of a device: `max(5, intrinsic + manual)` (sync-math.ts).
pub fn base_latency_ms(dev: &Json) -> f64 {
    let intrinsic = audio_get_f64(dev, "intrinsicLatencyMs");
    let manual = audio_get_f64(dev, "manualOffsetMs");
    (intrinsic + manual).max(5.0)
}

// ---------------------------------------------------------------------------
// Device construction helpers used by all drivers
// ---------------------------------------------------------------------------

/// Builds a DeviceAudioState in TS field order.
#[allow(clippy::too_many_arguments)]
pub fn audio_state(
    supports_audio: bool,
    volume: f64,
    routing: &str,
    codec: &str,
    supported_codecs: &[&str],
    intrinsic_latency_ms: f64,
    effective_latency_ms: f64,
    clock_drift_ppm: f64,
) -> Json {
    let mut audio = Json::new_obj();
    audio.obj_set("supportsAudio", Json::Bool(supports_audio));
    audio.obj_set("volume", Json::Num(volume));
    audio.obj_set("muted", Json::Bool(false));
    audio.obj_set("solo", Json::Bool(false));
    audio.obj_set("routing", Json::str(routing));
    audio.obj_set("eq", flat_eq());
    audio.obj_set("codec", Json::str(codec));
    audio.obj_set(
        "supportedCodecs",
        Json::Arr(supported_codecs.iter().map(|c| Json::str(*c)).collect()),
    );
    audio.obj_set("intrinsicLatencyMs", Json::Num(intrinsic_latency_ms));
    audio.obj_set("manualOffsetMs", Json::Num(0.0));
    audio.obj_set("appliedDelayMs", Json::Num(0.0));
    audio.obj_set("effectiveLatencyMs", Json::Num(effective_latency_ms));
    audio.obj_set("clockDriftPpm", Json::Num(clock_drift_ppm));
    audio.obj_set("phaseDeltaMs", Json::Num(0.0));
    audio
}

pub fn proximity_state(auto_connect_rssi: f64, auto_disconnect_rssi: f64) -> Json {
    let mut p = Json::new_obj();
    p.obj_set("enabled", Json::Bool(false));
    p.obj_set("autoConnectRssi", Json::Num(auto_connect_rssi));
    p.obj_set("autoDisconnectRssi", Json::Num(auto_disconnect_rssi));
    p.obj_set("autoReconnect", Json::Bool(true));
    p
}

// ---------------------------------------------------------------------------
// Sync math (shared/src/sync-math.ts)
// ---------------------------------------------------------------------------

/// Computes exact per-device delay compensation so all active Bluetooth audio
/// outputs align to a single wall-clock arrival target (zero echo).
/// Mirrors `computeSyncPlan` field-for-field.
pub fn compute_sync_plan(devices: &[Json], enabled: bool, safety_buffer_ms: f64) -> Json {
    let connected_audio: Vec<&Json> = devices
        .iter()
        .filter(|d| d.dev_connected() && d.audio_supports_audio())
        .collect();

    if connected_audio.is_empty() {
        let mut plan = Json::new_obj();
        plan.obj_set("masterTargetLatencyMs", Json::Num(0.0));
        plan.obj_set("maxPhaseErrorMs", Json::Num(0.0));
        plan.obj_set("syncLocked", Json::Bool(true));
        plan.obj_set("solutions", Json::new_obj());
        return plan;
    }

    let raw_safety = if safety_buffer_ms.is_finite() {
        safety_buffer_ms
    } else {
        0.0
    };
    let safety = clamp(raw_safety, 0.0, 100.0);

    let bases: Vec<f64> = connected_audio.iter().map(|d| base_latency_ms(d)).collect();
    let slowest = bases.iter().cloned().fold(0.0f64, f64::max);
    let master_target = round2(slowest + if enabled { safety } else { 0.0 });

    let mut max_error = 0.0f64;
    let mut solutions = Json::new_obj();
    for (dev, base) in connected_audio.iter().zip(bases.iter()) {
        let applied = if enabled {
            round2((master_target - base).max(0.0))
        } else {
            0.0
        };
        let effective = round2(base + applied);
        let residual = if enabled {
            round2(effective - master_target)
        } else {
            round2(base - slowest)
        };
        max_error = max_error.max(residual.abs());

        let mut sol = Json::new_obj();
        sol.obj_set("deviceId", Json::str(dev.dev_id()));
        sol.obj_set(
            "intrinsicLatencyMs",
            dev.get("audio")
                .and_then(|a| a.get("intrinsicLatencyMs"))
                .cloned()
                .unwrap_or(Json::Num(0.0)),
        );
        sol.obj_set(
            "manualOffsetMs",
            dev.get("audio")
                .and_then(|a| a.get("manualOffsetMs"))
                .cloned()
                .unwrap_or(Json::Num(0.0)),
        );
        sol.obj_set("appliedDelayMs", Json::Num(applied));
        sol.obj_set("effectiveLatencyMs", Json::Num(effective));
        sol.obj_set("phaseDeltaMs", Json::Num(residual));
        solutions.obj_set(dev.dev_id(), sol);
    }

    let mut plan = Json::new_obj();
    plan.obj_set("masterTargetLatencyMs", Json::Num(master_target));
    plan.obj_set("maxPhaseErrorMs", Json::Num(round2(max_error)));
    plan.obj_set("syncLocked", Json::Bool(enabled && max_error <= 1.0));
    plan.obj_set("solutions", solutions);
    plan
}

/// 2-state Kalman filter tracking per-device Bluetooth clock offset (ms)
/// and crystal clock skew (ppm) while rejecting wireless RF packet jitter.
#[derive(Debug, Clone)]
pub struct KalmanDriftEstimator {
    offset_ms: f64,
    skew_ppm: f64,
    p00: f64,
    p01: f64,
    p10: f64,
    p11: f64,
    last_timestamp_ms: Option<i64>,
    process_noise_offset: f64,
    process_noise_skew: f64,
    measurement_noise: f64,
}

impl Default for KalmanDriftEstimator {
    fn default() -> Self {
        Self::new()
    }
}

impl KalmanDriftEstimator {
    pub fn new() -> Self {
        KalmanDriftEstimator {
            offset_ms: 0.0,
            skew_ppm: 0.0,
            p00: 4.0,
            p01: 0.0,
            p10: 0.0,
            p11: 2500.0,
            last_timestamp_ms: None,
            process_noise_offset: 0.002,
            process_noise_skew: 2.0,
            measurement_noise: 0.35,
        }
    }

    pub fn reset(&mut self) {
        *self = KalmanDriftEstimator::new();
    }

    /// Returns `(offsetMs, skewPpm)` rounded to 2 decimals, like the TS class.
    pub fn update(&mut self, measured_offset_ms: f64, timestamp_ms: i64) -> (f64, f64) {
        let last = match self.last_timestamp_ms {
            None => {
                self.offset_ms = measured_offset_ms;
                self.last_timestamp_ms = Some(timestamp_ms);
                return (round2(self.offset_ms), round2(self.skew_ppm));
            }
            Some(t) => t,
        };

        let dt_sec = ((timestamp_ms - last) as f64 / 1000.0).max(0.05);
        self.last_timestamp_ms = Some(timestamp_ms);

        let f = dt_sec * 1e-3;
        let pred_offset = self.offset_ms + self.skew_ppm * f;
        let pred_skew = self.skew_ppm;

        let p00 = self.p00 + f * (self.p10 + self.p01) + f * f * self.p11 + self.process_noise_offset * dt_sec;
        let p01 = self.p01 + f * self.p11;
        let p10 = self.p10 + f * self.p11;
        let p11 = self.p11 + self.process_noise_skew * dt_sec;

        let y = measured_offset_ms - pred_offset;
        // Innovation gating: a measurement far outside the predicted
        // covariance (RF glitch, buffer reset) is trusted less this step,
        // which keeps single-sample outliers from whipping the skew state.
        let mut r_eff = self.measurement_noise;
        let s0 = p00 + r_eff;
        if y.abs() > 4.0 * s0.sqrt() {
            r_eff *= 9.0;
        }
        let s = p00 + r_eff;
        let k0 = p00 / s;
        let k1 = p10 / s;

        self.offset_ms = pred_offset + k0 * y;
        self.skew_ppm = clamp(pred_skew + k1 * y, -150.0, 150.0);

        self.p00 = (1.0 - k0) * p00;
        self.p01 = (1.0 - k0) * p01;
        self.p10 = p10 - k1 * p00;
        self.p11 = p11 - k1 * p01;

        (round2(self.offset_ms), round2(self.skew_ppm))
    }

    /// Current filtered clock skew (ppm) — authoritative drift rate used
    /// by the drift report / prediction features (1.3).
    pub fn skew_ppm(&self) -> f64 {
        self.skew_ppm
    }

    /// Current filtered phase offset estimate (ms).
    pub fn offset_ms(&self) -> f64 {
        self.offset_ms
    }
}

/// Estimates shared Bluetooth piconet RF airtime utilization across all active
/// simultaneous links. Returns `(loadPct, totalBitrateKbps, warning)`.
pub fn piconet_budget(devices: &[Json]) -> (i64, i64, Option<String>) {
    let mut load_pct = 0.0f64;
    let mut total_bitrate = 0.0f64;

    for device in devices.iter().filter(|d| d.dev_connected()) {
        if device.audio_supports_audio() {
            // Tier-aware accounting: a max-tier SBC/LDAC stream costs more
            // airtime and bitrate than the spec base point.
            let codec_id = audio_get_str(device, "codec");
            let tier = device
                .get("audio")
                .and_then(|a| a.get("qualityTier"))
                .and_then(|v| v.as_str())
                .unwrap_or("auto");
            let (_lat, _jit, bitrate, airtime) = effective_codec_params(&codec_id, tier);
            let rssi = device.get("rssi").and_then(|v| v.as_f64()).unwrap_or(0.0);
            let retransmit = if rssi < -75.0 {
                1.3
            } else if rssi < -65.0 {
                1.12
            } else {
                1.0
            };
            load_pct += airtime * retransmit;
            total_bitrate += bitrate;
        } else if device.get("category").and_then(|v| v.as_str()) == Some("gamepad") {
            load_pct += 6.0;
            total_bitrate += 32.0;
        } else {
            load_pct += 3.0;
            total_bitrate += 12.0;
        }
    }

    let clamped_load = js_round(load_pct).min(100.0) as i64;
    let warning = if clamped_load >= 85 {
        Some("High RF airtime utilization detected. Switch high-bitrate LDAC/aptX HD links to AAC, aptX Adaptive, or LC3 for rock-solid multi-link stability.".to_string())
    } else if clamped_load >= 70 {
        Some("Moderate multi-link RF load. Keep devices within 8 meters of the host adapter.".to_string())
    } else {
        None
    };

    (clamped_load, js_round(total_bitrate) as i64, warning)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, intrinsic: f64, trim: f64, connected: bool) -> Json {
        let mut d = Json::new_obj();
        d.obj_set("id", Json::str(id));
        d.obj_set("connected", Json::Bool(connected));
        let mut a = audio_state(true, 80.0, "stereo", "SBC", &["SBC"], intrinsic, intrinsic, 0.0);
        a.obj_set("manualOffsetMs", Json::Num(trim));
        d.obj_set("audio", a);
        d
    }

    #[test]
    fn mac_helpers_match_ts() {
        assert_eq!(normalize_mac(" aa-bb-cc-dd-ee-ff "), "AA:BB:CC:DD:EE:FF");
        assert!(is_valid_mac("AA:BB:CC:DD:EE:FF"));
        assert!(!is_valid_mac("AA:BB:CC"));
        assert!(!is_valid_mac("AA.BB.CC.DD.EE.FF"));
        assert_eq!(lookup_vendor("58:FC:C6:81:F0:2A"), "JBL / Harman");
        assert_eq!(lookup_vendor("de:ad:be:ef:00:00"), "Bluetooth Device");
        assert_eq!(estimate_distance_meters(0.0), 0.2);
        assert_eq!(estimate_distance_meters(-59.0), 1.0);
        assert_eq!(estimate_distance_meters(-83.0), 10.0);
        assert_eq!(estimate_distance_meters(-131.0), 30.0);
    }

    #[test]
    fn codec_table_matches_ts() {
        let ldac = codec_spec("LDAC");
        assert_eq!(ldac.base_latency_ms, 196.0);
        assert_eq!(ldac.bitrate_kbps, 990.0);
        assert_eq!(ldac.airtime_weight, 48.0);
        let lc3 = codec_spec("LC3");
        assert_eq!(lc3.base_latency_ms, 22.0);
        assert_eq!(lc3.typical_jitter_ms, 1.4);
        assert_eq!(codec_spec("BOGUS").id, "SBC");
        assert!(is_valid_codec("APTX_ADAPTIVE"));
        assert!(!is_valid_codec("opus"));
        assert_eq!(CODEC_SPECS.len(), 9);
        assert_eq!(CODEC_SPECS[0].id, "LC3");
    }

    #[test]
    fn sync_plan_empty_is_locked_at_zero() {
        let plan = compute_sync_plan(&[], true, 12.0);
        assert_eq!(plan.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(0.0));
        assert_eq!(plan.get("syncLocked").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(plan.get("solutions").unwrap().as_obj().unwrap().len(), 0);
    }

    #[test]
    fn sync_plan_zeroes_phase_error_when_enabled() {
        let devices = vec![dev("a", 186.0, 0.0, true), dev("b", 22.0, 10.0, true), dev("c", 40.0, 0.0, false)];
        let plan = compute_sync_plan(&devices, true, 12.0);
        assert_eq!(plan.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(198.0));
        assert_eq!(plan.get("maxPhaseErrorMs").and_then(|v| v.as_f64()), Some(0.0));
        assert_eq!(plan.get("syncLocked").and_then(|v| v.as_bool()), Some(true));
        let sols = plan.get("solutions").unwrap();
        assert!(sols.get("c").is_none());
        let a = sols.get("a").unwrap();
        assert_eq!(a.get("appliedDelayMs").and_then(|v| v.as_f64()), Some(12.0));
        let b = sols.get("b").unwrap();
        assert_eq!(b.get("appliedDelayMs").and_then(|v| v.as_f64()), Some(166.0));
        assert_eq!(b.get("effectiveLatencyMs").and_then(|v| v.as_f64()), Some(198.0));
    }

    #[test]
    fn sync_plan_disabled_reports_residuals() {
        let devices = vec![dev("a", 186.0, 0.0, true), dev("b", 22.0, 10.0, true)];
        let plan = compute_sync_plan(&devices, false, 12.0);
        assert_eq!(plan.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(186.0));
        assert_eq!(plan.get("maxPhaseErrorMs").and_then(|v| v.as_f64()), Some(154.0));
        assert_eq!(plan.get("syncLocked").and_then(|v| v.as_bool()), Some(false));
        let b = plan.get("solutions").unwrap().get("b").unwrap();
        assert_eq!(b.get("appliedDelayMs").and_then(|v| v.as_f64()), Some(0.0));
        assert_eq!(b.get("phaseDeltaMs").and_then(|v| v.as_f64()), Some(-154.0));
    }

    #[test]
    fn sync_plan_floors_base_at_5ms_and_clamps_safety() {
        let devices = vec![dev("a", 0.0, 0.0, true)];
        let plan = compute_sync_plan(&devices, true, 250.0);
        // base floored to 5, safety clamped to 100 -> target 105
        assert_eq!(plan.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(105.0));
        let plan2 = compute_sync_plan(&devices, true, -5.0);
        assert_eq!(plan2.get("masterTargetLatencyMs").and_then(|v| v.as_f64()), Some(5.0));
    }

    #[test]
    fn kalman_first_update_echoes_measurement() {
        let mut k = KalmanDriftEstimator::new();
        let (off, skew) = k.update(3.5, 1000);
        assert_eq!(off, 3.5);
        assert_eq!(skew, 0.0);
        let mut last = (off, skew);
        for i in 1..50 {
            last = k.update(3.5 + (i as f64) * 0.01, 1000 + i * 2200);
        }
        assert!(last.0.abs() < 20.0);
        assert!(last.1.abs() <= 150.0);
    }

    #[test]
    fn quality_tiers_adjust_effective_params() {
        let (lat, _j, br, _a) = effective_codec_params("SBC", "max");
        assert_eq!(lat, 194.0);
        assert_eq!(br, 482.0);
        let (lat, _j, br, _a) = effective_codec_params("LDAC", "standard");
        assert_eq!(lat, 188.0);
        assert_eq!(br, 330.0);
        let (lat, _j, br, _a) = effective_codec_params("LC3", "high");
        assert_eq!(lat, 24.0);
        assert_eq!(br, 256.0);
        // Tier-less codecs and `auto` fall back to the spec base point.
        let (lat, _j, br, _a) = effective_codec_params("APTX_HD", "max");
        assert_eq!(lat, 162.0);
        assert_eq!(br, 576.0);
        let (lat, _j, br, _a) = effective_codec_params("SBC", "auto");
        assert_eq!(lat, 186.0);
        assert_eq!(br, 328.0);
    }

    #[test]
    fn best_free_tier_respects_latency_budget() {
        let sbc = codec_spec("SBC");
        // A 196ms group budget (e.g. LDAC bottleneck) leaves room for SBC max.
        let t = best_free_tier(sbc, 196.0, 0.0).expect("free tier");
        assert_eq!(t.mode, "max");
        assert_eq!(t.bitrate_kbps, 482.0);
        // SBC alone defines the budget: any upgrade costs latency → none free.
        assert!(best_free_tier(sbc, 186.0, 0.0).is_none());
        let ldac = codec_spec("LDAC");
        let t = best_free_tier(ldac, 196.0, 0.0).expect("ldac max fits own budget");
        assert_eq!(t.mode, "max");
        assert_eq!(t.bitrate_kbps, 990.0);
        // A manual offset eats into the budget.
        assert!(best_free_tier(sbc, 196.0, 20.0).is_none());
    }

    #[test]
    fn kalman_gates_measurement_outliers() {
        let mut k = KalmanDriftEstimator::new();
        // Ramp the offset at 10ppm (0.01ms per 1000ms step).
        let mut last = k.update(0.0, 0);
        for i in 1..30 {
            last = k.update(i as f64 * 0.01, i * 1000);
        }
        let (off_before, _s) = last;
        // Wild single-sample spike (+50ms): gating should keep the offset
        // estimate within ~2ms of the ramp instead of chasing the spike.
        let (off_after, _s) = k.update(29.0 * 0.01 + 50.0, 30_000);
        assert!(
            (off_after - off_before).abs() < 2.0,
            "outlier moved offset by {}",
            (off_after - off_before).abs()
        );
    }

    #[test]
    fn drift_compensation_integrates_skew() {
        assert!((drift_compensation_ms(20.0, 5.0, 60_000.0) - 0.9).abs() < 1e-9);
        assert!((drift_compensation_ms(-10.0, 5.0, 60_000.0) + 0.9).abs() < 1e-9);
        assert_eq!(drift_compensation_ms(7.0, 7.0, 60_000.0), 0.0);
    }

    #[test]
    fn piconet_budget_matches_ts() {
        let mut sony = dev("7C:96:D2:4A:1B:88", 196.0, 0.0, true);
        sony.obj_set("rssi", Json::Num(-47.0));
        if let Some(a) = sony.get_mut("audio") {
            a.obj_set("codec", Json::str("LDAC"));
        }
        let mut pad = dev("C4:9D:ED:88:12:F4", 0.0, 0.0, true);
        pad.obj_set("category", Json::str("gamepad"));
        if let Some(a) = pad.get_mut("audio") {
            a.obj_set("supportsAudio", Json::Bool(false));
        }
        let (load, bitrate, warning) = piconet_budget(&[sony, pad]);
        assert_eq!(load, 54); // 48 * 1.0 (strong RSSI) + 6 (gamepad)
        assert_eq!(bitrate, 990 + 32);
        assert!(warning.is_none());

        let weak = vec![dev("a", 196.0, 0.0, true), dev("b", 196.0, 0.0, true)];
        let weak: Vec<Json> = weak
            .into_iter()
            .map(|mut d| {
                d.obj_set("rssi", Json::Num(-80.0));
                if let Some(a) = d.get_mut("audio") {
                    a.obj_set("codec", Json::str("LDAC"));
                }
                d
            })
            .collect();
        let (load, _, warning) = piconet_budget(&weak);
        assert_eq!(load, 100); // 48*1.3*2 = 124.8 -> clamp 100
        assert!(warning.unwrap().starts_with("High RF airtime"));
    }
}
