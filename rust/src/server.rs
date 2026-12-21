//! HTTP + WebSocket daemon server (std-only), mirroring `server.ts`:
//! same routes, CORS allowlist, hardening headers, LAN-remote gate, error
//! mapping (404 for "not found", else 400), static UI serving with SPA
//! fallback, and a 30s ping/pong WS heartbeat.

use crate::domain::now_ms;
use crate::engine::Engine;
use crate::json::Json;
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const BODY_LIMIT: usize = 1_048_576;

/// Process-lifetime HTTP counters surfaced at `GET /api/metrics`.
static METRICS_REQUESTS: AtomicU64 = AtomicU64::new(0);
static METRICS_API: AtomicU64 = AtomicU64::new(0);
static METRICS_STATIC: AtomicU64 = AtomicU64::new(0);
static METRICS_BYTES: AtomicU64 = AtomicU64::new(0);
static METRICS_4XX: AtomicU64 = AtomicU64::new(0);
static METRICS_5XX: AtomicU64 = AtomicU64::new(0);
/// Route-handler latency (nanoseconds): cumulative, peak, and sample count
/// for the avg/max route times exposed at `GET /api/metrics`.
static METRICS_ROUTE_NS: AtomicU64 = AtomicU64::new(0);
static METRICS_ROUTE_MAX_NS: AtomicU64 = AtomicU64::new(0);
static METRICS_ROUTE_COUNT: AtomicU64 = AtomicU64::new(0);

fn record_route_latency(started: Instant) {
    let ns = started.elapsed().as_nanos() as u64;
    METRICS_ROUTE_NS.fetch_add(ns, Ordering::Relaxed);
    METRICS_ROUTE_COUNT.fetch_add(1, Ordering::Relaxed);
    METRICS_ROUTE_MAX_NS.fetch_max(ns, Ordering::Relaxed);
}

/// Optional API token (`POLYBLUE_API_TOKEN` env var, set once in `serve`).
/// Empty means token auth is disabled (the historical open-LAN behavior).
static API_TOKEN: OnceLock<String> = OnceLock::new();
/// Extra allowed Host names (`POLYBLUE_ALLOWED_HOSTS`, comma-separated).
static ALLOWED_HOSTS: OnceLock<Vec<String>> = OnceLock::new();
static METRICS_AUTH_FAILURES: AtomicU64 = AtomicU64::new(0);
static REQUEST_SEQ: AtomicU64 = AtomicU64::new(0);

/// Monotonic per-process request sequence (1.3) surfaced as
/// `X-Request-Id: pb-<n>` on every response for traceable debugging.
fn next_request_id() -> u64 {
    REQUEST_SEQ.fetch_add(1, Ordering::Relaxed) + 1
}
static METRICS_RATE_LIMITED: AtomicU64 = AtomicU64::new(0);

/// Per-IP abuse limiter for non-loopback API/WS traffic: a 60s request
/// window plus a failed-auth lockout. Loopback callers (local UI, CLI,
/// tests, benchmarks) are exempt at the call site.
struct IpEntry {
    window_start: i64,
    count: u32,
    fail_window_start: i64,
    fail_count: u32,
    blocked_until: i64,
}

impl Default for IpEntry {
    fn default() -> Self {
        IpEntry {
            window_start: 0,
            count: 0,
            fail_window_start: 0,
            fail_count: 0,
            blocked_until: 0,
        }
    }
}

struct IpRateLimiter {
    entries: HashMap<IpAddr, IpEntry>,
}

impl IpRateLimiter {
    fn new() -> Self {
        IpRateLimiter {
            entries: HashMap::new(),
        }
    }

    fn prune(&mut self, now: i64) {
        if self.entries.len() > 4096 {
            self.entries.retain(|_, e| {
                e.blocked_until > now || e.window_start > now - 120_000 || e.fail_window_start > now - 120_000
            });
        }
    }

    /// Records one request; `Err(403)` while auth-locked, `Err(429)` when
    /// the per-minute budget (600) is exhausted.
    fn check(&mut self, ip: IpAddr, now: i64) -> Result<(), u16> {
        self.prune(now);
        let e = self.entries.entry(ip).or_default();
        if e.blocked_until > now {
            return Err(403);
        }
        if now - e.window_start >= 60_000 {
            e.window_start = now;
            e.count = 0;
        }
        e.count += 1;
        if e.count > 600 {
            return Err(429);
        }
        Ok(())
    }

    fn record_auth_failure(&mut self, ip: IpAddr, now: i64) {
        let e = self.entries.entry(ip).or_default();
        if now - e.fail_window_start >= 60_000 {
            e.fail_window_start = now;
            e.fail_count = 0;
        }
        e.fail_count += 1;
        if e.fail_count >= 10 {
            e.blocked_until = now + 120_000;
        }
    }

    fn blocked_count(&self, now: i64) -> usize {
        self.entries.values().filter(|e| e.blocked_until > now).count()
    }
}

fn rate_limiter() -> &'static Mutex<IpRateLimiter> {
    static LIMITER: OnceLock<Mutex<IpRateLimiter>> = OnceLock::new();
    LIMITER.get_or_init(|| Mutex::new(IpRateLimiter::new()))
}
static LAST_AUTH_AUDIT_MS: AtomicI64 = AtomicI64::new(0);

// ---------------------------------------------------------------------------
// Security audit trail (1.3): bounded in-memory ring of security-relevant
// daemon events (auth failures, lockouts, Host/CSRF blocks, LAN-gate
// rejects), exposed read-only at GET /api/audit.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct AuditEvent {
    ts_ms: i64,
    kind: String,
    ip: String,
    detail: String,
}

const AUDIT_CAPACITY: usize = 256;

fn audit_ring() -> &'static Mutex<VecDeque<AuditEvent>> {
    static RING: OnceLock<Mutex<VecDeque<AuditEvent>>> = OnceLock::new();
    RING.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn record_audit(kind: &str, ip: IpAddr, detail: &str) {
    let ev = AuditEvent {
        ts_ms: now_ms(),
        kind: kind.to_string(),
        ip: ip.to_string(),
        detail: detail.to_string(),
    };
    persist_audit_event(&ev);
    let mut ring = audit_ring().lock().unwrap();
    if ring.len() >= AUDIT_CAPACITY {
        ring.pop_front();
    }
    ring.push_back(ev);
}

/// `<data-dir>/audit.log`, set once in `serve` from the engine's state
/// path. When unset (unit tests), persistence is skipped.
static AUDIT_PATH: OnceLock<PathBuf> = OnceLock::new();

fn audit_file_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Appends one audit event as a JSON line to `audit.log` (rotated to
/// `audit.log.1` past ~1 MiB). Best-effort: persistence failures never
/// affect request handling.
fn persist_audit_event(ev: &AuditEvent) {
    let Some(path) = AUDIT_PATH.get() else {
        return;
    };
    let _guard = audit_file_lock().lock().unwrap();
    if let Ok(md) = std::fs::metadata(path) {
        if md.len() > 1_048_576 {
            let rotated = path.with_extension("log.1");
            // Rename is atomic on Unix, but Windows refuses to replace an
            // existing destination. Fall back to overwrite-copy + truncate
            // so repeated rotations remain bounded on every platform.
            if std::fs::rename(path, &rotated).is_err()
                && std::fs::copy(path, &rotated).is_ok()
            {
                let _ = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(path);
            }
        }
    }
    let mut o = Json::new_obj();
    o.obj_set("tsMs", Json::Num(ev.ts_ms as f64));
    o.obj_set("type", Json::str(&ev.kind));
    o.obj_set("ip", Json::str(&ev.ip));
    o.obj_set("detail", Json::str(&ev.detail));
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{}", o.to_string_compact());
    }
}

fn audit_count() -> usize {
    audit_ring().lock().unwrap().len()
}

/// Snapshot of the newest `limit` audit events (oldest first).
fn audit_snapshot(limit: usize) -> Json {
    let ring = audit_ring().lock().unwrap();
    let total = ring.len();
    let skip = total.saturating_sub(limit.max(1));
    let events: Vec<Json> = ring
        .iter()
        .skip(skip)
        .map(|e| {
            let mut o = Json::new_obj();
            o.obj_set("tsMs", Json::Num(e.ts_ms as f64));
            o.obj_set("type", Json::str(&e.kind));
            o.obj_set("ip", Json::str(&e.ip));
            o.obj_set("detail", Json::str(&e.detail));
            o
        })
        .collect();
    let mut out = Json::new_obj();
    out.obj_set("ok", Json::Bool(true));
    out.obj_set("count", Json::Num(events.len() as f64));
    out.obj_set("totalRecorded", Json::Num(total as f64));
    out.obj_set("capacity", Json::Num(AUDIT_CAPACITY as f64));
    out.obj_set("events", Json::Arr(events));
    out
}

/// Reads one percent-decoded parameter from the raw query string.
fn query_param(query: &str, name: &str) -> Option<String> {
    query.split('&').find_map(|pair| {
        let mut it = pair.splitn(2, '=');
        if it.next() == Some(name) {
            it.next().map(percent_decode)
        } else {
            None
        }
    })
}

/// Machine-readable daemon capabilities (1.3): version, active driver,
/// feature flags, enforced limits, and the endpoint inventory — so UIs
/// and scripts can adapt without probing.
fn build_capabilities(driver: &str) -> Json {
    let mut o = Json::new_obj();
    o.obj_set("ok", Json::Bool(true));
    o.obj_set("version", Json::str(env!("CARGO_PKG_VERSION")));
    o.obj_set("driver", Json::str(driver));

    let mut f = Json::new_obj();
    for (k, v) in [
        ("syncAnalysis", true),
        ("syncOptimize", true),
        ("syncStability", true),
        ("syncDriftReport", true),
        ("driftPrediction", true),
        ("calibrationFreshness", true),
        ("autoSafetyGovernor", true),
        ("autoCalibrateOnConnect", true),
        ("rfLab", true),
        ("manualDevices", true),
        ("latencyCalibration", true),
        ("metrics", true),
        ("routeLatency", true),
        ("securityPosture", true),
        ("securityAudit", true),
        ("capabilities", true),
        ("tokenAuth", token_required()),
        ("tokenRotation", token_rotation_active()),
        ("rateLimiting", true),
        ("hostAllowlist", true),
        ("csrfGuard", true),
        ("contentSecurityPolicy", true),
        ("strongEtags", true),
        ("gzipStatic", true),
        ("requestIds", true),
        ("websocket", true),
    ] {
        f.obj_set(k, Json::Bool(v));
    }
    o.obj_set("features", f);

    let mut limits = Json::new_obj();
    limits.obj_set("maxBodyBytes", Json::Num(BODY_LIMIT as f64));
    limits.obj_set("maxHeaders", Json::Num(64.0));
    limits.obj_set("rateLimitPerMinute", Json::Num(600.0));
    limits.obj_set("authLockoutThreshold", Json::Num(10.0));
    limits.obj_set("authLockoutSeconds", Json::Num(120.0));
    limits.obj_set("auditCapacity", Json::Num(AUDIT_CAPACITY as f64));
    limits.obj_set("stabilitySamples", Json::Num(180.0));
    limits.obj_set("calibrationStaleAfterSec", Json::Num(1800.0));
    o.obj_set("limits", limits);

    let endpoints = [
        "GET /api/health",
        "GET /api/state",
        "GET /api/metrics",
        "GET /api/security",
        "GET /api/audit",
        "GET /api/capabilities",
        "GET /api/sync/analysis",
        "GET /api/sync/stability",
        "GET /api/sync/drift",
        "POST /api/sync/optimize",
        "POST /api/sync/auto-align",
        "PATCH /api/sync",
        "POST /api/lab/interference",
        "POST /api/devices",
        "POST /api/devices/:id/calibrate",
        "POST /api/devices/connect-multi",
        "POST /api/devices/disconnect-multi",
        "PATCH /api/devices/:id",
        "WS /ws",
    ];
    o.obj_set(
        "endpoints",
        Json::Arr(endpoints.iter().copied().map(Json::str).collect()),
    );
    o
}

/// Prometheus text exposition (1.4) for `GET /metrics` scrapers. Counter
/// values come straight from the process metrics atomics.
fn prometheus_exposition(uptime_secs: f64, ws_subscribers: usize) -> String {
    let count = METRICS_ROUTE_COUNT.load(Ordering::Relaxed);
    let total_ns = METRICS_ROUTE_NS.load(Ordering::Relaxed);
    let max_ns = METRICS_ROUTE_MAX_NS.load(Ordering::Relaxed);
    let avg_secs = if count > 0 {
        (total_ns / count.max(1)) as f64 / 1e9
    } else {
        0.0
    };
    let mut s = String::with_capacity(1024);
    s.push_str("# HELP polyblue_requests_total Total HTTP requests handled by path class\n");
    s.push_str("# TYPE polyblue_requests_total counter\n");
    s.push_str(&format!("polyblue_requests_total {}\n", METRICS_REQUESTS.load(Ordering::Relaxed)));
    s.push_str(&format!("polyblue_api_requests_total {}\n", METRICS_API.load(Ordering::Relaxed)));
    s.push_str(&format!("polyblue_static_requests_total {}\n", METRICS_STATIC.load(Ordering::Relaxed)));
    s.push_str("# HELP polyblue_response_bytes_total Total response bytes written\n");
    s.push_str("# TYPE polyblue_response_bytes_total counter\n");
    s.push_str(&format!("polyblue_response_bytes_total {}\n", METRICS_BYTES.load(Ordering::Relaxed)));
    s.push_str("# HELP polyblue_errors_total HTTP error responses by class\n");
    s.push_str("# TYPE polyblue_errors_total counter\n");
    s.push_str(&format!("polyblue_errors_total{{code=\"4xx\"}} {}\n", METRICS_4XX.load(Ordering::Relaxed)));
    s.push_str(&format!("polyblue_errors_total{{code=\"5xx\"}} {}\n", METRICS_5XX.load(Ordering::Relaxed)));
    s.push_str("# HELP polyblue_auth_failures_total Rejected unauthenticated requests\n");
    s.push_str("# TYPE polyblue_auth_failures_total counter\n");
    s.push_str(&format!("polyblue_auth_failures_total {}\n", METRICS_AUTH_FAILURES.load(Ordering::Relaxed)));
    s.push_str("# HELP polyblue_rate_limited_total Requests rejected by the per-IP limiter\n");
    s.push_str("# TYPE polyblue_rate_limited_total counter\n");
    s.push_str(&format!("polyblue_rate_limited_total {}\n", METRICS_RATE_LIMITED.load(Ordering::Relaxed)));
    s.push_str("# HELP polyblue_uptime_seconds Daemon uptime in seconds\n");
    s.push_str("# TYPE polyblue_uptime_seconds gauge\n");
    s.push_str(&format!("polyblue_uptime_seconds {uptime_secs:.0}\n"));
    s.push_str("# HELP polyblue_route_latency_seconds Routed-request handler latency\n");
    s.push_str("# TYPE polyblue_route_latency_seconds gauge\n");
    s.push_str(&format!("polyblue_route_latency_seconds{{quantile=\"avg\"}} {avg_secs:.6}\n"));
    s.push_str(&format!("polyblue_route_latency_seconds{{quantile=\"max\"}} {:.6}\n", max_ns as f64 / 1e9));
    s.push_str("# HELP polyblue_websocket_subscribers Live WebSocket subscribers\n");
    s.push_str("# TYPE polyblue_websocket_subscribers gauge\n");
    s.push_str(&format!("polyblue_websocket_subscribers {ws_subscribers}\n"));
    s.push_str("# HELP polyblue_audit_events Retained security audit events\n");
    s.push_str("# TYPE polyblue_audit_events gauge\n");
    s.push_str(&format!("polyblue_audit_events {}\n", audit_count()));
    s
}

fn expected_token() -> &'static str {
    API_TOKEN.get().map(|s| s.as_str()).unwrap_or("")
}

fn token_required() -> bool {
    !expected_token().is_empty()
}

/// Previous token accepted during rotation (`POLYBLUE_API_TOKEN_PREVIOUS`,
/// set once in `serve`): while set, both tokens authenticate so clients
/// can be rotated without downtime; unset it once every client moved.
static PREVIOUS_API_TOKEN: OnceLock<String> = OnceLock::new();
static LAST_PREV_TOKEN_AUDIT_MS: AtomicI64 = AtomicI64::new(0);

fn previous_token() -> &'static str {
    PREVIOUS_API_TOKEN.get().map(|s| s.as_str()).unwrap_or("")
}

fn token_rotation_active() -> bool {
    !previous_token().is_empty()
}

/// 0 = rejected, 1 = current token (or auth disabled), 2 = previous
/// token during rotation. Callers audit-log kind 2 (throttled).
fn token_match_kind(provided: Option<&str>) -> u8 {
    token_match_kind_in(provided, expected_token(), previous_token())
}

/// Pure rotation check (unit-testable without process statics).
fn token_match_kind_in(provided: Option<&str>, primary: &str, previous: &str) -> u8 {
    if primary.is_empty() {
        return 1;
    }
    if token_ok(provided, primary) {
        1
    } else if !previous.is_empty() && token_ok(provided, previous) {
        2
    } else {
        0
    }
}

fn note_previous_token_use(ip: IpAddr) {
    let now = now_ms();
    let mut last = LAST_PREV_TOKEN_AUDIT_MS.load(Ordering::Relaxed);
    loop {
        if now - last < 60_000 {
            return;
        }
        match LAST_PREV_TOKEN_AUDIT_MS.compare_exchange_weak(
            last,
            now,
            Ordering::Relaxed,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(cur) => last = cur,
        }
    }
    record_audit("auth_token_previous", ip, "previous token accepted during rotation");
}

/// Constant-time-ish token comparison (no early exit on mismatch).
fn token_ok(provided: Option<&str>, expected: &str) -> bool {
    if expected.is_empty() {
        return true;
    }
    let Some(p) = provided else {
        return false;
    };
    let (a, b) = (p.as_bytes(), expected.as_bytes());
    let mut diff = (a.len() ^ b.len()) as u32;
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0)) as u32;
    }
    diff == 0
}

/// Extracts the client token from `X-PolyBlue-Token`, `Authorization:
/// Bearer …`, or the WS-friendly `?token=` query parameter.
fn request_token(req: &Request) -> Option<String> {
    if let Some(v) = req.header("x-polyblue-token") {
        let t = v.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(v) = req.header("authorization") {
        if let Some(t) = v.trim().strip_prefix("Bearer ") {
            let t = t.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    if !req.query.is_empty() {
        for pair in req.query.split('&') {
            if let Some(v) = pair.strip_prefix("token=") {
                let decoded = percent_decode(v);
                if !decoded.is_empty() {
                    return Some(decoded);
                }
            }
        }
    }
    None
}

fn host_hostname(host_header: &str) -> String {
    let h = host_header.trim();
    if let Some(rest) = h.strip_prefix('[') {
        return rest.split(']').next().unwrap_or("").to_string();
    }
    h.split(':').next().unwrap_or("").to_string()
}

fn host_allowed_in(host_header: &str, extra_allowlist: &[String]) -> bool {
    if host_header.trim().is_empty() {
        return true; // HTTP/1.0-style request without Host: nothing to check.
    }
    let hostname = host_hostname(host_header).to_lowercase();
    if extra_allowlist
        .iter()
        .any(|h| h.eq_ignore_ascii_case(&hostname))
    {
        return true;
    }
    is_private_or_loopback_host(&hostname)
}

fn host_allowed(host_header: &str) -> bool {
    let empty: &[String] = &[];
    let extra = ALLOWED_HOSTS.get().map(|v| v.as_slice()).unwrap_or(empty);
    host_allowed_in(host_header, extra)
}

/// CSRF guard for mutating API calls: a browser request whose Origin is
/// present but untrusted is blocked unless it carries proof a "simple"
/// cross-origin request cannot forge — a custom header, a JSON
/// content-type (both force a CORS preflight), or a valid API token.
/// Same-origin and non-browser clients (no Origin) are unaffected.
fn csrf_blocked(req: &Request, allowed_origin: Option<&str>, token_valid: bool) -> bool {
    if allowed_origin.is_some() || !req.path.starts_with("/api") {
        return false;
    }
    if req.header("origin").is_none() {
        return false;
    }
    if !matches!(req.method.as_str(), "POST" | "PATCH" | "PUT" | "DELETE") {
        return false;
    }
    if token_valid {
        return false;
    }
    if req.header("x-requested-with").is_some() {
        return false;
    }
    if req
        .header("content-type")
        .map(|v| v.contains("application/json"))
        .unwrap_or(false)
    {
        return false;
    }
    true
}

/// Audit-logs rejected token attempts to the engine log (throttled to one
/// entry per minute so scanners can't flood subscribers).
fn audit_auth_failure(engine: &Engine, remote: &SocketAddr) {
    record_audit("auth_failed", remote.ip(), "rejected or missing API token");
    let now = now_ms();
    rate_limiter()
        .lock()
        .unwrap()
        .record_auth_failure(remote.ip(), now);
    let mut last = LAST_AUTH_AUDIT_MS.load(Ordering::Relaxed);
    loop {
        if now - last < 60_000 {
            return;
        }
        match LAST_AUTH_AUDIT_MS.compare_exchange_weak(last, now, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(cur) => last = cur,
        }
    }
    engine.audit(
        "warn",
        &format!(
            "Rejected unauthenticated API request from {}.",
            remote.ip()
        ),
    );
}

fn record_metrics(status: u16, bytes: u64, req: &Request) {
    METRICS_REQUESTS.fetch_add(1, Ordering::Relaxed);
    METRICS_BYTES.fetch_add(bytes, Ordering::Relaxed);
    if (400..500).contains(&status) {
        METRICS_4XX.fetch_add(1, Ordering::Relaxed);
    } else if status >= 500 {
        METRICS_5XX.fetch_add(1, Ordering::Relaxed);
    }
    if req.path.starts_with("/api") {
        METRICS_API.fetch_add(1, Ordering::Relaxed);
    } else if req.path != "/ws" {
        METRICS_STATIC.fetch_add(1, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Binds the listener, prints the TS-parity startup lines, then serves forever.
pub fn serve(engine: Arc<Engine>, host: &str, port: i64) -> Result<(), String> {
    let _ = API_TOKEN.set(
        std::env::var("POLYBLUE_API_TOKEN")
            .unwrap_or_default()
            .trim()
            .to_string(),
    );
    let _ = ALLOWED_HOSTS.set(
        std::env::var("POLYBLUE_ALLOWED_HOSTS")
            .unwrap_or_default()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    );
    let _ = PREVIOUS_API_TOKEN.set(
        std::env::var("POLYBLUE_API_TOKEN_PREVIOUS")
            .unwrap_or_default()
            .trim()
            .to_string(),
    );
    if let Some(dir) = engine.state_path().parent() {
        let _ = AUDIT_PATH.set(dir.join("audit.log"));
    }
    if token_rotation_active() {
        println!("[polyblue] token rotation active: previous token (POLYBLUE_API_TOKEN_PREVIOUS) also accepted");
    }
    if token_required() {
        println!("[polyblue] API token auth enabled (POLYBLUE_API_TOKEN)");
    }
    let listener = TcpListener::bind((host, port as u16))
        .map_err(|e| format!("listen EADDRINUSE or permission error: {}", e))?;
    let bound_port = listener.local_addr().map(|a| a.port() as i64).unwrap_or(port);

    if let Ok(snap) = engine.get_snapshot() {
        let driver = snap
            .get("adapter")
            .and_then(|a| a.get("driver"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let backend = snap
            .get("adapter")
            .and_then(|a| a.get("audioBackend"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let active_links = snap
            .get("adapter")
            .and_then(|a| a.get("activeLinks"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);
        let locked = snap
            .get("sync")
            .and_then(|s| s.get("syncLocked"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        println!("[polyblue] daemon listening on http://{}:{}", host, bound_port);
        println!("[polyblue] driver={} backend=\"{}\"", driver, backend);
        println!(
            "[polyblue] active_links={} sync_locked={}",
            crate::domain::format_num(active_links),
            locked
        );
    }

    let ui_dir = resolve_ui_dir();
    let cache = new_static_cache();
    let pool = ThreadPool::new(Arc::clone(&engine), ui_dir, Arc::clone(&cache));
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                pool.execute(stream);
            }
            Err(_) => continue,
        }
    }
    Ok(())
}

/// In-memory cache of static UI assets, validated by mtime+size so the
/// 675 KB Three.js bundle is read from disk once, not per request.
struct CachedFile {
    mtime_secs: u64,
    len: u64,
    bytes: Arc<[u8]>,
    /// Lazily generated gzip variant (only for compressible types >= 4 KiB).
    gz: Option<Arc<[u8]>>,
    /// Strong ETag: quoted SHA-256 hex of `bytes`.
    etag: String,
    /// Precomputed Content-Security-Policy for HTML entries (1.4 perf:
    /// hashed once at cache insert instead of per request); empty for
    /// non-HTML assets.
    csp: String,
}

type StaticCache = Arc<Mutex<HashMap<PathBuf, Arc<CachedFile>>>>;

fn new_static_cache() -> StaticCache {
    Arc::new(Mutex::new(HashMap::new()))
}

/// Bounded worker pool for short-lived HTTP connections (replaces
/// thread-per-connection). WebSocket upgrades are handed off to dedicated
/// threads inside `handle_connection`, so long-lived sockets never squat
/// pool workers. The bounded queue provides backpressure at the accept loop.
struct ThreadPool {
    tx: mpsc::SyncSender<TcpStream>,
}

impl ThreadPool {
    fn new(engine: Arc<Engine>, ui_dir: Option<PathBuf>, cache: StaticCache) -> ThreadPool {
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(4, 32);
        let (tx, rx) = mpsc::sync_channel::<TcpStream>(workers * 4);
        let rx = Arc::new(Mutex::new(rx));
        for i in 0..workers {
            let rx = Arc::clone(&rx);
            let engine = Arc::clone(&engine);
            let ui_dir = ui_dir.clone();
            let cache = Arc::clone(&cache);
            std::thread::Builder::new()
                .name(format!("polyblue-http-{}", i))
                .spawn(move || loop {
                    let stream = {
                        let guard = match rx.lock() {
                            Ok(g) => g,
                            Err(p) => p.into_inner(),
                        };
                        guard.recv()
                    };
                    match stream {
                        Ok(s) => handle_connection(s, Arc::clone(&engine), ui_dir.clone(), Arc::clone(&cache)),
                        Err(_) => break,
                    }
                })
                .ok();
        }
        ThreadPool { tx }
    }

    fn execute(&self, stream: TcpStream) {
        let _ = self.tx.send(stream);
    }
}

fn resolve_ui_dir() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(dir) = std::env::var("POLYBLUE_UI_DIR") {
        if !dir.is_empty() {
            candidates.push(PathBuf::from(dir));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("ui").join("dist"));
            candidates.push(dir.join("ui"));
            candidates.push(dir.join("..").join("ui").join("dist"));
            candidates.push(dir.join("..").join("..").join("packages").join("ui").join("dist"));
            candidates.push(
                dir.join("..")
                    .join("..")
                    .join("..")
                    .join("packages")
                    .join("ui")
                    .join("dist"),
            );
            candidates.push(dir.join("..").join("..").join("ui").join("dist"));
        }
    }
    candidates.push(PathBuf::from("packages/ui/dist"));
    candidates.push(PathBuf::from("ui/dist"));
    candidates
        .into_iter()
        .find(|c| c.join("index.html").is_file())
}

// ---------------------------------------------------------------------------
// HTTP plumbing
// ---------------------------------------------------------------------------

struct Request {
    method: String,
    path: String,
    query: String,
    http10: bool,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    body_too_large: bool,
    remote: SocketAddr,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.as_str())
    }

    fn keep_alive(&self) -> bool {
        let conn = self.header("connection").unwrap_or("").to_lowercase();
        if self.http10 {
            conn.contains("keep-alive")
        } else {
            !conn.contains("close")
        }
    }
}

enum Body {
    Empty,
    Bytes(Vec<u8>),
    /// Zero-copy reference to a cached static file's bytes.
    Shared(Arc<[u8]>),
}

impl Body {
    fn len(&self) -> usize {
        match self {
            Body::Empty => 0,
            Body::Bytes(b) => b.len(),
            Body::Shared(b) => b.len(),
        }
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn as_slice(&self) -> &[u8] {
        match self {
            Body::Empty => &[],
            Body::Bytes(b) => b,
            Body::Shared(b) => b,
        }
    }
}

struct Response {
    status: u16,
    body: Body,
    content_type: Option<&'static str>,
    extra_headers: Vec<(String, String)>,
    force_close: bool,
}

impl Response {
    fn json(status: u16, value: &Json) -> Response {
        Response::json_text(status, value.to_string_compact())
    }

    fn json_text(status: u16, text: String) -> Response {
        Response {
            status,
            body: Body::Bytes(text.into_bytes()),
            content_type: Some("application/json; charset=utf-8"),
            extra_headers: Vec::new(),
            force_close: false,
        }
    }

    fn empty(status: u16) -> Response {
        Response {
            status,
            body: Body::Empty,
            content_type: None,
            extra_headers: Vec::new(),
            force_close: false,
        }
    }

    fn error(status: u16, message: &str) -> Response {
        let mut o = Json::new_obj();
        o.obj_set("error", Json::str(message));
        Response::json(status, &o)
    }
}

fn status_error(message: &str) -> u16 {
    if message.to_lowercase().contains("not found") {
        404
    } else {
        400
    }
}

fn read_line_limited(reader: &mut impl BufRead) -> Option<String> {
    let mut buf: Vec<u8> = Vec::with_capacity(256);
    match reader.read_until(b'\n', &mut buf) {
        Ok(0) => None,
        Ok(_) => {
            if buf.len() > 65536 {
                return None;
            }
            if buf.last() == Some(&b'\n') {
                buf.pop();
            }
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            Some(String::from_utf8_lossy(&buf).into_owned())
        }
        Err(_) => None,
    }
}

fn read_exact_bytes(reader: &mut impl BufRead, n: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; n];
    let mut filled = 0;
    while filled < n {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => return None,
            Ok(k) => filled += k,
            Err(_) => return None,
        }
    }
    Some(buf)
}

fn read_chunked_body(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    loop {
        let size_line = read_line_limited(reader)?;
        let size_str = size_line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16).ok()?;
        if size == 0 {
            // Trailers until empty line.
            loop {
                let trailer = read_line_limited(reader)?;
                if trailer.is_empty() {
                    break;
                }
            }
            break;
        }
        if body.len() + size > BODY_LIMIT {
            return None;
        }
        let chunk = read_exact_bytes(reader, size)?;
        body.extend_from_slice(&chunk);
        // trailing CRLF
        let crlf = read_exact_bytes(reader, 2)?;
        if crlf != b"\r\n" {
            return None;
        }
    }
    Some(body)
}

fn read_request(reader: &mut impl BufRead, remote: SocketAddr) -> Option<Request> {
    // Skip leading empty lines (tolerated by RFC 9112).
    let mut request_line = String::new();
    for _ in 0..4 {
        let line = read_line_limited(reader)?;
        if !line.is_empty() {
            request_line = line;
            break;
        }
    }
    if request_line.is_empty() {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let version = parts.next().unwrap_or("HTTP/1.0");
    let http10 = version == "HTTP/1.0";

    let mut headers: Vec<(String, String)> = Vec::new();
    loop {
        let line = read_line_limited(reader)?;
        if line.is_empty() {
            break;
        }
        if let Some(colon) = line.find(':') {
            let name = line[..colon].trim().to_lowercase();
            let value = line[colon + 1..].trim().to_string();
            headers.push((name, value));
        }
        if headers.len() > 64 {
            return None;
        }
    }

    let (path_part, query_part) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target.as_str(), ""),
    };
    let path = if path_part.is_empty() {
        "/".to_string()
    } else {
        path_part.to_string()
    };
    let query = query_part.to_string();

    let mut body = Vec::new();
    let mut body_too_large = false;
    let transfer_encoding = headers
        .iter()
        .find(|(k, _)| k == "transfer-encoding")
        .map(|(_, v)| v.to_lowercase())
        .unwrap_or_default();
    if transfer_encoding.contains("chunked") {
        match read_chunked_body(reader) {
            Some(b) => body = b,
            None => body_too_large = true,
        }
    } else if let Some(len_str) = headers
        .iter()
        .find(|(k, _)| k == "content-length")
        .map(|(_, v)| v.clone())
    {
        if let Ok(len) = len_str.parse::<usize>() {
            if len > BODY_LIMIT {
                body_too_large = true;
            } else if len > 0 {
                body = read_exact_bytes(reader, len)?;
            }
        }
    }

    Some(Request {
        method,
        path,
        query,
        http10,
        headers,
        body,
        body_too_large,
        remote,
    })
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() + 1 && i + 2 <= bytes.len().saturating_sub(1) {
            let hex = &input[i + 1..i + 3];
            if let Ok(v) = u8::from_str_radix(hex, 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn is_loopback_remote(addr: &SocketAddr) -> bool {
    match addr.ip() {
        IpAddr::V4(v4) => v4.octets() == [127, 0, 0, 1],
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || v6.to_ipv4_mapped()
                    .map(|v4| v4.octets() == [127, 0, 0, 1])
                    .unwrap_or(false)
        }
    }
}

fn is_private_or_loopback_host(hostname: &str) -> bool {
    let host = hostname.to_lowercase();
    if host == "localhost" || host == "::1" || host == "[::1]" {
        return true;
    }
    let parts: Vec<&str> = host.split('.').collect();
    if parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit()))
    {
        let a: u32 = parts[0].parse().unwrap_or(0);
        let b: u32 = parts[1].parse().unwrap_or(0);
        return a == 127 || a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b));
    }
    host.ends_with(".local") || host.ends_with(".lan") || host.ends_with(".home")
}

fn origin_hostname(origin: &str) -> Option<String> {
    let rest = origin.split("://").nth(1)?;
    let authority = rest.split(|c| c == '/' || c == '?' || c == '#').next()?;
    let host_port = authority.rsplit('@').next()?;
    if let Some(stripped) = host_port.strip_prefix('[') {
        let end = stripped.find(']')?;
        Some(stripped[..end].to_string())
    } else {
        Some(host_port.split(':').next()?.to_string())
    }
}

fn cors_origin_allowed(origin: &str, host_header: &str) -> bool {
    let Some(hostname) = origin_hostname(origin) else {
        return false;
    };
    let req_host = host_header.split(':').next().unwrap_or("");
    hostname == req_host || is_private_or_loopback_host(&hostname)
}

fn handle_connection(
    stream: TcpStream,
    engine: Arc<Engine>,
    ui_dir: Option<PathBuf>,
    cache: StaticCache,
) {
    // Pooled workers use a short idle timeout so keep-alive sockets cannot
    // squat on the pool; the WebSocket hand-off resets it to blocking.
    let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
    let _ = stream.set_nodelay(true);
    let remote = stream.peer_addr().unwrap_or_else(|_| {
        "127.0.0.1:0".parse().expect("static loopback addr")
    });
    let read_half = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let mut reader = BufReader::with_capacity(16 * 1024, read_half);
    let mut writer = BufWriter::with_capacity(16 * 1024, stream);

    loop {
        let req = match read_request(&mut reader, remote) {
            Some(r) => r,
            None => break,
        };

        if req.body_too_large {
            let _ = write_response(&mut writer, &req, Response::error(413, "request entity too large"), None, true);
            break;
        }

        // CORS preflight is answered before the LAN gate (express cors order).
        let origin_hdr = req.header("origin").map(|s| s.to_string());
        let host_hdr = req.header("host").unwrap_or("").to_string();
        let allowed_origin = origin_hdr.clone().filter(|o| cors_origin_allowed(o, &host_hdr));

        if req.method == "OPTIONS"
            && origin_hdr.is_some()
            && req.header("access-control-request-method").is_some()
        {
            let mut resp = Response::empty(204);
            if allowed_origin.is_some() {
                resp.extra_headers.push((
                    "Access-Control-Allow-Methods".to_string(),
                    "GET,HEAD,PUT,PATCH,POST,DELETE".to_string(),
                ));
                let req_headers = req
                    .header("access-control-request-headers")
                    .unwrap_or("Origin, X-Requested-With, Content-Type, Accept")
                    .to_string();
                resp.extra_headers
                    .push(("Access-Control-Allow-Headers".to_string(), req_headers));
            }
            let keep = req.keep_alive();
            if write_response(&mut writer, &req, resp, allowed_origin.as_deref(), !keep).is_err() {
                break;
            }
            if !keep {
                break;
            }
            continue;
        }

        // Host allowlist (DNS-rebinding defense): API/WS traffic must
        // arrive on a loopback/private/.local host (or an explicitly
        // configured POLYBLUE_ALLOWED_HOSTS entry).
        if (req.path.starts_with("/api") || req.path == "/ws" || req.path == "/metrics") && !host_allowed(&host_hdr) {
            METRICS_AUTH_FAILURES.fetch_add(1, Ordering::Relaxed);
            record_audit("host_blocked", req.remote.ip(), &format!("Host: {host_hdr}"));
            let resp = Response::error(403, "Host not allowed");
            let _ = write_response(&mut writer, &req, resp, None, true);
            break;
        }

        // CSRF guard for mutating API calls (see csrf_blocked).
        {
            let token_kind = token_match_kind(request_token(&req).as_deref());
            if token_kind == 2 {
                note_previous_token_use(req.remote.ip());
            }
            // Preserve 1.3 semantics: only a *presented* valid token
            // (current or previous) satisfies the CSRF guard; open mode
            // (no token configured) must not bypass it.
            let token_valid = token_required() && token_kind != 0;
            if csrf_blocked(&req, allowed_origin.as_deref(), token_valid) {
                METRICS_AUTH_FAILURES.fetch_add(1, Ordering::Relaxed);
                record_audit(
                    "csrf_blocked",
                    req.remote.ip(),
                    &format!("{} {}", req.method, req.path),
                );
                let resp = Response::error(403, "Cross-origin request blocked");
                let _ = write_response(&mut writer, &req, resp, None, true);
                break;
            }
        }

        // Per-IP rate limiting + auth lockout for non-loopback API/WS
        // traffic (loopback stays exempt for local tooling/benchmarks).
        if (req.path.starts_with("/api") || req.path == "/ws" || req.path == "/metrics") && !is_loopback_remote(&req.remote) {
            let verdict = rate_limiter().lock().unwrap().check(req.remote.ip(), now_ms());
            if let Err(status) = verdict {
                METRICS_RATE_LIMITED.fetch_add(1, Ordering::Relaxed);
                let msg = if status == 403 {
                    "Too many failed authentication attempts"
                } else {
                    "Rate limit exceeded"
                };
                record_audit(
                    if status == 403 { "auth_lockout" } else { "rate_limited" },
                    req.remote.ip(),
                    msg,
                );
                let resp = Response::error(status, msg);
                let _ = write_response(&mut writer, &req, resp, None, true);
                break;
            }
        }

        // WebSocket upgrade (path /ws) — handled before the LAN gate because
        // the TS gate for sockets runs inside the ws connection handler.
        // Long-lived sockets get a dedicated thread so they never hold a
        // pool worker; the socket timeout is reset to blocking first.
        if is_ws_upgrade(&req) {
            let ws_kind = token_match_kind(request_token(&req).as_deref());
            if ws_kind == 2 {
                note_previous_token_use(req.remote.ip());
            }
            if token_required() && ws_kind == 0 {
                METRICS_AUTH_FAILURES.fetch_add(1, Ordering::Relaxed);
                audit_auth_failure(&engine, &req.remote);
                let resp = Response::error(401, "API token required or invalid");
                let _ = write_response(&mut writer, &req, resp, None, true);
                return;
            }
            if writer.flush().is_err() {
                return;
            }
            let tcp_writer = match writer.into_inner() {
                Ok(s) => s,
                Err(_) => return,
            };
            let _ = reader.get_ref().set_read_timeout(None);
            std::thread::Builder::new()
                .name("polyblue-ws".to_string())
                .spawn(move || handle_ws(reader, tcp_writer, &engine, &req))
                .ok();
            return;
        }

        // LAN Companion Remote gate.
        let lan_enabled = engine
            .get_settings()
            .get("lanRemoteEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !lan_enabled && !is_loopback_remote(&req.remote) {
            record_audit(
                "lan_blocked",
                req.remote.ip(),
                &format!("{} {}", req.method, req.path),
            );
            let resp = Response::error(403, "LAN Companion Remote is disabled in PolyBlue Settings.");
            let _ = write_response(&mut writer, &req, resp, allowed_origin.as_deref(), true);
            break;
        }

        // Optional API-token auth (POLYBLUE_API_TOKEN). Health stays open
        // for liveness probes; everything else under /api needs the token.
        let rest_kind = token_match_kind(request_token(&req).as_deref());
        if rest_kind == 2 {
            note_previous_token_use(req.remote.ip());
        }
        if token_required()
            && (req.path.starts_with("/api") || req.path == "/metrics")
            && !(req.method == "GET" && req.path == "/api/health")
            && rest_kind == 0
        {
            METRICS_AUTH_FAILURES.fetch_add(1, Ordering::Relaxed);
            audit_auth_failure(&engine, &req.remote);
            let resp = Response::error(401, "API token required or invalid");
            let _ = write_response(&mut writer, &req, resp, allowed_origin.as_deref(), true);
            break;
        }

        let route_started = Instant::now();
        let resp = route(&req, &engine, &ui_dir, &cache);
        record_route_latency(route_started);
        let keep = req.keep_alive() && !resp.force_close;
        let content_length_override = if req.method == "HEAD" { Some(resp.body.len()) } else { None };
        let mut resp = resp;
        if req.method == "HEAD" {
            resp.body = Body::Empty;
        }
        if write_response_with_len(&mut writer, &req, resp, allowed_origin.as_deref(), !keep, content_length_override).is_err() {
            break;
        }
        if !keep {
            break;
        }
    }
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

fn write_response(
    writer: &mut impl Write,
    req: &Request,
    resp: Response,
    allowed_origin: Option<&str>,
    close: bool,
) -> std::io::Result<()> {
    write_response_with_len(writer, req, resp, allowed_origin, close, None)
}

fn write_response_with_len(
    writer: &mut impl Write,
    req: &Request,
    resp: Response,
    allowed_origin: Option<&str>,
    close: bool,
    content_length_override: Option<usize>,
) -> std::io::Result<()> {
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status, status_text(resp.status));
    if let Some(ct) = resp.content_type {
        head.push_str(&format!("Content-Type: {}\r\n", ct));
    }
    let len = content_length_override.unwrap_or(resp.body.len());
    head.push_str(&format!("Content-Length: {}\r\n", len));
    head.push_str("X-Content-Type-Options: nosniff\r\n");
    head.push_str("Referrer-Policy: no-referrer\r\n");
    head.push_str("X-Frame-Options: DENY\r\n");
    head.push_str("Permissions-Policy: camera=(), microphone=(), geolocation=(), payment=(), usb=(), bluetooth=(self)\r\n");
    head.push_str(&format!("X-Request-Id: pb-{}\r\n", next_request_id()));
    if req.path.starts_with("/api") {
        head.push_str("Cache-Control: no-store\r\n");
    }
    for (k, v) in &resp.extra_headers {
        head.push_str(&format!("{}: {}\r\n", k, v));
    }
    if let Some(origin) = allowed_origin {
        head.push_str(&format!("Access-Control-Allow-Origin: {}\r\n", origin));
        head.push_str("Vary: Origin\r\n");
    }
    if close {
        head.push_str("Connection: close\r\n");
    }
    head.push_str("\r\n");
    writer.write_all(head.as_bytes())?;
    let body_len = resp.body.len() as u64;
    if !resp.body.is_empty() {
        writer.write_all(resp.body.as_slice())?;
    }
    writer.flush()?;
    record_metrics(resp.status, head.len() as u64 + body_len, req);
    Ok(())
}

// ---------------------------------------------------------------------------
// Routing
// ---------------------------------------------------------------------------

fn json_body(req: &Request) -> Result<Json, Response> {
    let ct = req.header("content-type").unwrap_or("");
    if ct.contains("application/json") && !req.body.is_empty() {
        let text = String::from_utf8_lossy(&req.body);
        match Json::parse(&text) {
            Ok(v) => Ok(v),
            Err(e) => Err(Response::error(400, &format!("Unexpected token in JSON: {}", e))),
        }
    } else {
        Ok(Json::new_obj())
    }
}

fn engine_result<T>(result: Result<T, String>, map: impl FnOnce(T) -> Response) -> Response {
    match result {
        Ok(v) => map(v),
        Err(message) => {
            let status = status_error(&message);
            Response::error(status, &message)
        }
    }
}

fn parse_id_array(body: &Json) -> Vec<String> {
    match body.get("deviceIds") {
        Some(Json::Arr(items)) => items
            .iter()
            .filter_map(|x| x.as_str())
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.to_string())
            .collect(),
        _ => Vec::new(),
    }
}

fn truthy(v: Option<&Json>) -> bool {
    match v {
        None | Some(Json::Null) => false,
        Some(Json::Bool(b)) => *b,
        Some(Json::Num(n)) => *n != 0.0 && n.is_finite(),
        Some(Json::Str(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

fn route(req: &Request, engine: &Arc<Engine>, ui_dir: &Option<PathBuf>, cache: &StaticCache) -> Response {
    // Split raw path into segments, then decode each (Express param semantics).
    let raw_segments: Vec<&str> = req.path.split('/').collect();
    let segments: Vec<String> = raw_segments
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| percent_decode(s))
        .collect();
    let method = req.method.as_str();

    // --- Health & Snapshot ---
    if segments == ["api", "health"] && method == "GET" {
        return match engine.health_fast() {
            Ok((driver, active_links, sync_locked, uptime_sec)) => {
                let mut o = Json::new_obj();
                o.obj_set("ok", Json::Bool(true));
                o.obj_set("driver", Json::str(driver));
                o.obj_set("activeLinks", Json::Num(active_links as f64));
                o.obj_set("syncLocked", Json::Bool(sync_locked));
                o.obj_set("uptimeSec", Json::Num(uptime_sec as f64));
                Response::json(200, &o)
            }
            Err(message) => {
                let status = status_error(&message);
                Response::error(status, &message)
            }
        };
    }
    if segments == ["api", "metrics"] && method == "GET" {
        let (driver, active_links, sync_locked, uptime_sec) = engine
            .health_fast()
            .unwrap_or_else(|_| (String::new(), 0, false, 0));
        let mut o = Json::new_obj();
        o.obj_set("ok", Json::Bool(true));
        o.obj_set("driver", Json::str(driver));
        o.obj_set("activeLinks", Json::Num(active_links as f64));
        o.obj_set("syncLocked", Json::Bool(sync_locked));
        o.obj_set("uptimeSec", Json::Num(uptime_sec as f64));
        o.obj_set(
            "requestsTotal",
            Json::Num(METRICS_REQUESTS.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "apiRequests",
            Json::Num(METRICS_API.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "staticRequests",
            Json::Num(METRICS_STATIC.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "responseBytes",
            Json::Num(METRICS_BYTES.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "clientErrors4xx",
            Json::Num(METRICS_4XX.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "serverErrors5xx",
            Json::Num(METRICS_5XX.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "wsSubscribers",
            Json::Num(engine.subscriber_count() as f64),
        );
        o.obj_set("tokenAuthEnabled", Json::Bool(token_required()));
        o.obj_set(
            "authFailures",
            Json::Num(METRICS_AUTH_FAILURES.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "rateLimitedRequests",
            Json::Num(METRICS_RATE_LIMITED.load(Ordering::Relaxed) as f64),
        );
        let route_count = METRICS_ROUTE_COUNT.load(Ordering::Relaxed);
        let route_avg_ms = if route_count > 0 {
            METRICS_ROUTE_NS.load(Ordering::Relaxed) as f64 / route_count as f64 / 1_000_000.0
        } else {
            0.0
        };
        o.obj_set(
            "routeAvgMs",
            Json::Num((route_avg_ms * 1000.0).round() / 1000.0),
        );
        o.obj_set(
            "routeMaxMs",
            Json::Num(
                (METRICS_ROUTE_MAX_NS.load(Ordering::Relaxed) as f64 / 1_000_000.0 * 1000.0).round()
                    / 1000.0,
            ),
        );
        return Response::json(200, &o);
    }
    if segments == ["api", "security"] && method == "GET" {
        let (driver, active_links, sync_locked, uptime_sec) = engine
            .health_fast()
            .unwrap_or_else(|_| (String::new(), 0, false, 0));
        let settings = engine.get_settings();
        let lan_remote = settings
            .get("lanRemoteEnabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let mut recommendations: Vec<String> = Vec::new();
        if token_required() {
            recommendations.push("Token auth is enabled: keep POLYBLUE_API_TOKEN private and rotate it if a client is lost.".to_string());
        } else if lan_remote {
            recommendations.push("LAN Companion Remote is reachable by any device on your network without a token. Set POLYBLUE_API_TOKEN, or disable LAN remote in Settings if you only use this machine.".to_string());
        } else {
            recommendations.push("Token auth is off but LAN remote is disabled, so only this machine can reach the daemon. Enable POLYBLUE_API_TOKEN before exposing LAN remote.".to_string());
        }
        if lan_remote {
            recommendations.push("API/WS traffic only accepts loopback/private (or POLYBLUE_ALLOWED_HOSTS) Host names; public hostnames are rejected.".to_string());
        }
        if token_rotation_active() {
            recommendations.push("Token rotation is in progress: the previous token is still accepted. Unset POLYBLUE_API_TOKEN_PREVIOUS once every client has rotated.".to_string());
        }
        let mut o = Json::new_obj();
        o.obj_set("ok", Json::Bool(true));
        o.obj_set("driver", Json::str(driver));
        o.obj_set("activeLinks", Json::Num(active_links as f64));
        o.obj_set("syncLocked", Json::Bool(sync_locked));
        o.obj_set("uptimeSec", Json::Num(uptime_sec as f64));
        o.obj_set("tokenAuthEnabled", Json::Bool(token_required()));
        o.obj_set("lanRemoteEnabled", Json::Bool(lan_remote));
        o.obj_set(
            "allowedHosts",
            Json::Arr(
                ALLOWED_HOSTS
                    .get()
                    .map(|v| v.iter().map(|h| Json::str(h)).collect())
                    .unwrap_or_default(),
            ),
        );
        o.obj_set(
            "authFailures",
            Json::Num(METRICS_AUTH_FAILURES.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "rateLimitedRequests",
            Json::Num(METRICS_RATE_LIMITED.load(Ordering::Relaxed) as f64),
        );
        o.obj_set(
            "blockedIps",
            Json::Num(
                rate_limiter()
                    .lock()
                    .unwrap()
                    .blocked_count(now_ms()) as f64,
            ),
        );
        o.obj_set("auditEvents", Json::Num(audit_count() as f64));
        o.obj_set("tokenRotationActive", Json::Bool(token_rotation_active()));
        o.obj_set(
            "recommendations",
            Json::Arr(recommendations.iter().map(|r| Json::str(r)).collect()),
        );
        return Response::json(200, &o);
    }
    if segments == ["api", "audit"] && method == "GET" {
        let limit = query_param(&req.query, "limit")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(100)
            .clamp(1, AUDIT_CAPACITY);
        return Response::json(200, &audit_snapshot(limit));
    }
    if segments == ["api", "capabilities"] && method == "GET" {
        let driver = engine
            .health_fast()
            .map(|h| h.0)
            .unwrap_or_default();
        return Response::json(200, &build_capabilities(&driver));
    }
    if req.path == "/metrics" && method == "GET" {
        let uptime = engine
            .health_fast()
            .map(|h| h.3 as f64)
            .unwrap_or(0.0);
        let text = prometheus_exposition(uptime, engine.subscriber_count());
        return Response {
            status: 200,
            body: Body::Bytes(text.into_bytes()),
            content_type: Some("text/plain; version=0.0.4; charset=utf-8"),
            extra_headers: Vec::new(),
            force_close: false,
        };
    }
    if segments == ["api", "state"] && (method == "GET" || method == "HEAD") {
        return match engine.snapshot_string() {
            Ok(text) => Response::json_text(200, text),
            Err(message) => {
                let status = status_error(&message);
                Response::error(status, &message)
            }
        };
    }

    // --- Adapter controls ---
    if segments == ["api", "adapter", "power"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let powered = truthy(body.get("powered"));
                engine_result(engine.set_adapter_power(powered), |a| Response::json(200, &a))
            }
            Err(r) => r,
        };
    }
    if segments == ["api", "scan", "start"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let duration = match body.get("durationMs") {
                    Some(Json::Num(n)) if n.is_finite() => *n,
                    _ => 8000.0,
                };
                engine_result(engine.start_scan(duration), |a| Response::json(200, &a))
            }
            Err(r) => r,
        };
    }
    if segments == ["api", "scan", "stop"] && method == "POST" {
        return engine_result(engine.stop_scan(), |a| Response::json(200, &a));
    }

    // --- Simultaneous multi-device controls ---
    if segments == ["api", "devices", "connect-multi"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let ids = parse_id_array(&body);
                engine_result(engine.connect_many(ids), |r| Response::json(200, &r.to_json()))
            }
            Err(r) => r,
        };
    }
    if segments == ["api", "devices", "disconnect-multi"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let ids = parse_id_array(&body);
                engine_result(engine.disconnect_many(ids), |_| {
                    let mut o = Json::new_obj();
                    o.obj_set("ok", Json::Bool(true));
                    Response::json(200, &o)
                })
            }
            Err(r) => r,
        };
    }
    if segments == ["api", "devices", "external"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let id_ok = body.get("id").and_then(|v| v.as_str()).map(|s| !s.trim().is_empty()).unwrap_or(false);
                let name_ok = body.get("name").and_then(|v| v.as_str()).map(|s| !s.trim().is_empty()).unwrap_or(false);
                if !id_ok || !name_ok {
                    return Response::error(400, "id and name are required");
                }
                engine_result(engine.register_external_device(&body), |d| Response::json(201, &d))
            }
            Err(r) => r,
        };
    }

    if segments == ["api", "devices"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let name_ok = body.get("name").and_then(|v| v.as_str()).map(|s| !s.trim().is_empty()).unwrap_or(false);
                if !name_ok {
                    return Response::error(400, "name is required");
                }
                engine_result(engine.create_device(&body), |d| Response::json(201, &d))
            }
            Err(r) => r,
        };
    }

    // --- Per-device controls ---
    if segments.len() == 4 && segments[0] == "api" && segments[1] == "devices" {
        let id = segments[2].clone();
        match (method, segments[3].as_str()) {
            ("POST", "connect") => {
                return engine_result(engine.connect_many(vec![id]), |result| {
                    if let Some((_, error)) = result.failed.first() {
                        Response::error(400, error)
                    } else {
                        Response::json(200, &result.to_json())
                    }
                });
            }
            ("POST", "disconnect") => {
                return engine_result(engine.disconnect_many(vec![id]), |_| {
                    let mut o = Json::new_obj();
                    o.obj_set("ok", Json::Bool(true));
                    Response::json(200, &o)
                });
            }
            ("POST", "pair") => {
                return engine_result(engine.pair_device(&id), |d| Response::json(200, &d));
            }
            ("POST", "calibrate") => {
                return engine_result(engine.calibrate_device(&id), |d| Response::json(200, &d));
            }
            _ => {}
        }
    }
    if segments.len() == 3 && segments[0] == "api" && segments[1] == "devices" {
        let id = segments[2].clone();
        match method {
            "DELETE" => {
                return engine_result(engine.remove_device(&id), |_| {
                    let mut o = Json::new_obj();
                    o.obj_set("ok", Json::Bool(true));
                    Response::json(200, &o)
                });
            }
            "PATCH" => {
                return match json_body(req) {
                    Ok(body) => engine_result(engine.update_device_audio(&id, &body), |d| Response::json(200, &d)),
                    Err(r) => r,
                };
            }
            _ => {}
        }
    }

    // --- Zero-drift sync controls ---
    if segments == ["api", "sync"] && method == "PATCH" {
        return match json_body(req) {
            Ok(body) => engine_result(engine.update_sync_config(&body), |s| Response::json(200, &s)),
            Err(r) => r,
        };
    }
    if segments == ["api", "sync", "auto-align"] && method == "POST" {
        return engine_result(engine.auto_align_all(), |s| Response::json(200, &s));
    }
    if segments == ["api", "sync", "analysis"] && method == "GET" {
        return Response::json(200, &engine.sync_analysis());
    }
    if segments == ["api", "sync", "drift"] && method == "GET" {
        return Response::json(200, &engine.drift_report());
    }
    if segments == ["api", "sync", "stability"] && method == "GET" {
        return Response::json(200, &engine.sync_stability());
    }
    if segments == ["api", "sync", "optimize"] && method == "POST" {
        return engine_result(engine.optimize_sync(), |o| Response::json(200, &o));
    }

    // --- Lab: simulated RF interference (virtual driver) ---
    if segments == ["api", "lab", "interference"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let level = match body.get("level") {
                    Some(Json::Num(n)) if n.is_finite() => *n,
                    _ => 0.0,
                };
                engine_result(engine.set_lab_interference(level), |o| Response::json(200, &o))
            }
            Err(r) => r,
        };
    }

    // --- Device groups (scenes) ---
    if segments == ["api", "groups"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let name = body.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let members_ok = matches!(body.get("members"), Some(Json::Arr(a)) if !a.is_empty());
                if name.trim().is_empty() || !members_ok {
                    return Response::error(400, "name and non-empty members array are required");
                }
                let accent_raw = body.get("accent").and_then(|v| v.as_str()).unwrap_or("");
                let accent = if ["cyan", "emerald", "violet", "amber", "rose"].contains(&accent_raw) {
                    accent_raw.to_string()
                } else {
                    "cyan".to_string()
                };
                let description = body
                    .get("description")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let mut input = Json::new_obj();
                input.obj_set("name", Json::str(name.trim()));
                input.obj_set("description", Json::str(description));
                input.obj_set("accent", Json::str(accent));
                input.obj_set("members", body.get("members").cloned().unwrap_or(Json::Arr(vec![])));
                engine_result(engine.create_group(&input), |g| Response::json(201, &g))
            }
            Err(r) => r,
        };
    }
    if segments.len() == 4 && segments[0] == "api" && segments[1] == "groups" && segments[3] == "activate" && method == "POST" {
        return match json_body(req) {
            Ok(body) => {
                let exclusive = truthy(body.get("exclusive"));
                engine_result(engine.activate_group(&segments[2], exclusive), |g| Response::json(200, &g))
            }
            Err(r) => r,
        };
    }
    if segments.len() == 3 && segments[0] == "api" && segments[1] == "groups" && method == "DELETE" {
        return engine_result(engine.delete_group(&segments[2]), |_| {
            let mut o = Json::new_obj();
            o.obj_set("ok", Json::Bool(true));
            Response::json(200, &o)
        });
    }

    // --- Settings & config ---
    if segments == ["api", "settings"] && method == "PATCH" {
        return match json_body(req) {
            Ok(body) => engine_result(engine.update_settings(&body), |s| Response::json(200, &s)),
            Err(r) => r,
        };
    }
    if segments == ["api", "config", "export"] && method == "GET" {
        return Response::json(200, &engine.export_config());
    }
    if segments == ["api", "config", "import"] && method == "POST" {
        return match json_body(req) {
            Ok(body) => engine_result(engine.import_config(&body), |s| Response::json(200, &s)),
            Err(r) => r,
        };
    }
    if segments == ["api", "config", "reset"] && method == "POST" {
        return engine_result(engine.reset_to_defaults(), |s| Response::json(200, &s));
    }

    // --- Static UI + SPA fallback ---
    if (method == "GET" || method == "HEAD") && !req.path.starts_with("/api") && req.path != "/ws" {
        if let Some(dir) = ui_dir {
            if let Some(resp) = serve_static(dir, &req.path, req, cache) {
                return resp;
            }
            if let Some(resp) = serve_file(&dir.join("index.html"), req, cache) {
                return resp;
            }
        }
    }

    Response::error(404, &format!("Cannot {} {}", method, req.path))
}

fn mime_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
        .as_str()
    {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "txt" => "text/plain; charset=utf-8",
        "xml" => "application/xml; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn serve_static(ui_dir: &Path, raw_path: &str, req: &Request, cache: &StaticCache) -> Option<Response> {
    let decoded = percent_decode(raw_path);
    let mut parts: Vec<String> = Vec::new();
    for part in decoded.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if parts.pop().is_none() {
                return Some(Response {
                    status: 403,
                    body: Body::Bytes(b"Forbidden".to_vec()),
                    content_type: Some("text/plain; charset=utf-8"),
                    extra_headers: Vec::new(),
                    force_close: false,
                });
            }
            continue;
        }
        parts.push(part.to_string());
    }
    let target = parts.iter().fold(ui_dir.to_path_buf(), |acc, p| acc.join(p));
    // Symlink-escape guard: the canonicalized target must stay inside the
    // canonicalized UI root (percent-decoded ".." is already rejected above).
    let within_root = |candidate: &Path| -> bool {
        match (ui_dir.canonicalize(), candidate.canonicalize()) {
            (Ok(base), Ok(canon)) => canon.starts_with(&base),
            _ => false,
        }
    };
    let forbidden = || {
        Some(Response {
            status: 403,
            body: Body::Bytes(b"Forbidden".to_vec()),
            content_type: Some("text/plain; charset=utf-8"),
            extra_headers: Vec::new(),
            force_close: false,
        })
    };
    if target.is_file() {
        if !within_root(&target) {
            return forbidden();
        }
        return serve_file(&target, req, cache);
    }
    if target.is_dir() {
        let index = target.join("index.html");
        if index.is_file() {
            if !within_root(&index) {
                return forbidden();
            }
            return serve_file(&index, req, cache);
        }
    }
    None
}

/// SHA-256 (FIPS 180-4) — used for strong static-file ETags and CSP
/// inline-script hashes. Std-only, so implemented directly.
fn sha256_digest(data: &[u8]) -> [u8; 32] {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bitlen = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([chunk[i * 4], chunk[i * 4 + 1], chunk[i * 4 + 2], chunk[i * 4 + 3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = [0u8; 32];
    for (i, v) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&v.to_be_bytes());
    }
    out
}

fn sha256_hex(data: &[u8]) -> String {
    sha256_digest(data)
        .iter()
        .map(|b| format!("{:02x}", b))
        .collect()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Weak-comparison `If-None-Match` evaluation against a strong ETag.
fn inm_matches(req: &Request, etag: &str) -> bool {
    let Some(value) = req.header("if-none-match") else {
        return false;
    };
    value.split(',').any(|part| {
        let p = part.trim();
        p == "*" || p.strip_prefix("W/").unwrap_or(p) == etag
    })
}

/// Builds a Content-Security-Policy for an HTML document, hashing every
/// inline `<script>` block (src-less) with SHA-256 so inline bootstrap /
/// importmap scripts keep working without `'unsafe-inline'`.
fn content_security_policy(html: &[u8]) -> String {
    let lower: Vec<u8> = html.iter().map(|b| b.to_ascii_lowercase()).collect();
    let mut hashes: Vec<String> = Vec::new();
    let mut pos = 0usize;
    while let Some(rel) = find_subslice(&lower[pos..], b"<script") {
        let start = pos + rel;
        let Some(gt_rel) = find_subslice(&lower[start..], b">") else {
            break;
        };
        let tag_end = start + gt_rel;
        let tag_text = String::from_utf8_lossy(&lower[start..=tag_end]).into_owned();
        let has_src = tag_text
            .split_whitespace()
            .skip(1)
            .any(|tok| tok.starts_with("src="));
        pos = tag_end + 1;
        if has_src {
            continue;
        }
        let Some(close_rel) = find_subslice(&lower[pos..], b"</script") else {
            break;
        };
        let content = &html[pos..pos + close_rel];
        let hash = format!("'sha256-{}'", base64_encode(&sha256_digest(content)));
        if !hashes.contains(&hash) {
            hashes.push(hash);
        }
        pos += close_rel;
    }
    let hashes_part = if hashes.is_empty() {
        String::new()
    } else {
        format!(" {}", hashes.join(" "))
    };
    format!(
        "default-src 'self'; script-src 'self'{}; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self' data:; media-src 'self' blob:; worker-src 'self' blob:; connect-src 'self' ws: wss:; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'",
        hashes_part
    )
}

fn is_compressible_mime(mime: &str) -> bool {
    mime.starts_with("text/")
        || matches!(mime, "application/json" | "application/xml" | "image/svg+xml")
}

fn accepts_gzip(req: &Request) -> bool {
    let Some(value) = req.header("accept-encoding") else {
        return false;
    };
    value.split(',').any(|part| {
        let mut params = part.split(';');
        let enc = params.next().unwrap_or("").trim();
        if !enc.eq_ignore_ascii_case("gzip") {
            return false;
        }
        // Reject explicit q=0 (client refused gzip).
        !params.any(|p| {
            let p = p.trim();
            p.strip_prefix("q=")
                .and_then(|q| q.trim().parse::<f64>().ok())
                .map(|q| q <= 0.0)
                .unwrap_or(false)
        })
    })
}

/// Compresses with the system `gzip` (best-effort: `None` when unavailable
/// or when the output would not shrink). Runs at most once per cached file.
fn gzip_bytes(raw: &[u8]) -> Option<Arc<[u8]>> {
    let mut child = Command::new("gzip")
        .args(["-c", "-9"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let data = raw.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&data);
        let _ = stdin.flush();
    });
    let mut out = Vec::new();
    child.stdout.take()?.read_to_end(&mut out).ok()?;
    let _ = writer.join();
    if !child.wait().ok()?.success() {
        return None;
    }
    Some(Arc::from(out))
}

fn gzip_and_cache(path: &Path, entry: &Arc<CachedFile>, cache: &StaticCache) -> Option<Arc<[u8]>> {
    let gz = gzip_bytes(&entry.bytes)?;
    if gz.len() >= entry.bytes.len() {
        return None;
    }
    {
        let mut map = cache.lock().unwrap();
        let still_fresh = map
            .get(path)
            .map(|cur| cur.mtime_secs == entry.mtime_secs && cur.len == entry.len)
            .unwrap_or(false);
        if still_fresh {
            map.insert(
                path.to_path_buf(),
                Arc::new(CachedFile {
                    mtime_secs: entry.mtime_secs,
                    len: entry.len,
                    bytes: Arc::clone(&entry.bytes),
                    gz: Some(Arc::clone(&gz)),
                    etag: entry.etag.clone(),
                    csp: entry.csp.clone(),
                }),
            );
        }
    }
    Some(gz)
}

fn serve_file(path: &Path, req: &Request, cache: &StaticCache) -> Option<Response> {
    let metadata = std::fs::metadata(path).ok()?;
    let mtime_secs = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())?;

    let file_len = metadata.len();
    let mime = mime_type(path);
    let compressible = file_len >= 4096 && is_compressible_mime(mime);
    let mut extra = vec![("Cache-Control".to_string(), "public, max-age=0".to_string())];
    extra.push(("Last-Modified".to_string(), format_http_date(mtime_secs)));
    if compressible {
        extra.push(("Vary".to_string(), "Accept-Encoding".to_string()));
    }

    if let Some(ims) = req.header("if-modified-since") {
        if let Some(ims_secs) = parse_http_date(ims) {
            if ims_secs >= mtime_secs {
                return Some(Response {
                    status: 304,
                    body: Body::Empty,
                    content_type: None,
                    extra_headers: extra,
                    force_close: false,
                });
            }
        }
    }

    // Serve from the in-memory cache when mtime+size still match the file;
    // this avoids a disk read + allocation on every asset request.
    let entry: Arc<CachedFile> = {
        let hit = {
            let map = cache.lock().unwrap();
            map.get(path)
                .filter(|c| c.mtime_secs == mtime_secs && c.len == file_len)
                .map(Arc::clone)
        };
        match hit {
            Some(e) => e,
            None => {
                let raw = std::fs::read(path).ok()?;
                let arc: Arc<[u8]> = Arc::from(raw);
                let etag = format!("\"{}\"", sha256_hex(&arc));
                let csp = if mime.starts_with("text/html") {
                    content_security_policy(&arc)
                } else {
                    String::new()
                };
                let fresh = Arc::new(CachedFile {
                    mtime_secs,
                    len: file_len,
                    bytes: Arc::clone(&arc),
                    gz: None,
                    etag,
                    csp,
                });
                if file_len <= 8 * 1024 * 1024 {
                    let mut map = cache.lock().unwrap();
                    if map.len() > 512 {
                        map.clear();
                    }
                    map.insert(path.to_path_buf(), Arc::clone(&fresh));
                }
                fresh
            }
        }
    };

    // Content-Security-Policy for HTML documents (inline scripts hashed).
    if mime.starts_with("text/html") {
        extra.push((
            "Content-Security-Policy".to_string(),
            entry.csp.clone(),
        ));
    }

    // Gzip variant for compressible assets when the client accepts it
    // (generated once via the system gzip, then cached alongside).
    if compressible && accepts_gzip(req) {
        if let Some(gz) = entry
            .gz
            .clone()
            .or_else(|| gzip_and_cache(path, &entry, cache))
        {
            let gz_etag = format!("\"{}-gz\"", entry.etag.trim_matches('"'));
            extra.push(("ETag".to_string(), gz_etag.clone()));
            if inm_matches(req, &gz_etag) {
                return Some(Response {
                    status: 304,
                    body: Body::Empty,
                    content_type: None,
                    extra_headers: extra,
                    force_close: false,
                });
            }
            extra.push(("Content-Encoding".to_string(), "gzip".to_string()));
            return Some(Response {
                status: 200,
                body: Body::Shared(gz),
                content_type: Some(mime),
                extra_headers: extra,
                force_close: false,
            });
        }
    }

    extra.push(("ETag".to_string(), entry.etag.clone()));
    if inm_matches(req, &entry.etag) {
        return Some(Response {
            status: 304,
            body: Body::Empty,
            content_type: None,
            extra_headers: extra,
            force_close: false,
        });
    }
    Some(Response {
        status: 200,
        body: Body::Shared(Arc::clone(&entry.bytes)),
        content_type: Some(mime),
        extra_headers: extra,
        force_close: false,
    })
}

const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn format_http_date(epoch_secs: u64) -> String {
    let days = (epoch_secs / 86400) as i64;
    let secs = epoch_secs % 86400;
    let (hour, minute, second) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    // Civil-from-days algorithm (Howard Hinnant).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let weekday = ((days % 7 + 7 + 4) % 7) as usize; // 1970-01-01 was Thursday
    format!(
        "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[weekday],
        d,
        MONTHS[(m - 1) as usize],
        year,
        hour,
        minute,
        second
    )
}

fn parse_http_date(text: &str) -> Option<u64> {
    // Parses the IMF-fixdate format we emit: "Wed, 21 Oct 2015 07:28:00 GMT"
    let comma = text.find(", ")?;
    let rest = &text[comma + 2..];
    let mut parts = rest.split_whitespace();
    let day: i64 = parts.next()?.parse().ok()?;
    let month_name = parts.next()?;
    let month = MONTHS.iter().position(|m| *m == month_name)? as i64 + 1;
    let year: i64 = parts.next()?.parse().ok()?;
    let time = parts.next()?;
    let mut tparts = time.split(':');
    let hour: i64 = tparts.next()?.parse().ok()?;
    let minute: i64 = tparts.next()?.parse().ok()?;
    let second: i64 = tparts.next()?.parse().ok()?;

    // Days-from-civil (Howard Hinnant).
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let mp = if month > 2 { month - 3 } else { month + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + day as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe as i64 - 719_468;
    let secs = days * 86400 + hour * 3600 + minute * 60 + second;
    if secs < 0 {
        None
    } else {
        Some(secs as u64)
    }
}

// ---------------------------------------------------------------------------
// WebSocket (RFC 6455, std-only)
// ---------------------------------------------------------------------------

fn is_ws_upgrade(req: &Request) -> bool {
    if req.method != "GET" || req.path != "/ws" {
        return false;
    }
    let upgrade = req.header("upgrade").unwrap_or("").to_lowercase();
    let connection = req.header("connection").unwrap_or("").to_lowercase();
    upgrade.contains("websocket")
        && connection.contains("upgrade")
        && req.header("sec-websocket-key").is_some()
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };
            let tmp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = tmp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

fn ws_accept_key(key: &str) -> String {
    let combined = format!("{}258EAFA5-E914-47DA-95CA-C5AB0DC85B11", key);
    base64_encode(&sha1(combined.as_bytes()))
}

fn ws_send_frame(writer: &Arc<Mutex<TcpStream>>, opcode: u8, payload: &[u8]) -> bool {
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | opcode);
    let len = payload.len();
    if len < 126 {
        header.push(len as u8);
    } else if len <= 0xFFFF {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    let mut stream = writer.lock().unwrap();
    stream.write_all(&header).is_ok() && stream.write_all(payload).is_ok() && stream.flush().is_ok()
}

fn read_ws_frame(reader: &mut BufReader<TcpStream>) -> Option<(bool, u8, Vec<u8>)> {
    let mut head = [0u8; 2];
    reader.read_exact(&mut head).ok()?;
    let fin = head[0] & 0x80 != 0;
    let opcode = head[0] & 0x0F;
    let masked = head[1] & 0x80 != 0;
    let mut len = (head[1] & 0x7F) as u64;
    if len == 126 {
        let mut b = [0u8; 2];
        reader.read_exact(&mut b).ok()?;
        len = u16::from_be_bytes(b) as u64;
    } else if len == 127 {
        let mut b = [0u8; 8];
        reader.read_exact(&mut b).ok()?;
        len = u64::from_be_bytes(b);
    }
    if len > 16 * 1024 * 1024 {
        return None;
    }
    let mut mask = [0u8; 4];
    if masked {
        reader.read_exact(&mut mask).ok()?;
    }
    let mut payload = vec![0u8; len as usize];
    if len > 0 {
        reader.read_exact(&mut payload).ok()?;
    }
    if masked {
        for (i, byte) in payload.iter_mut().enumerate() {
            *byte ^= mask[i % 4];
        }
    }
    Some((fin, opcode, payload))
}

fn handle_ws(mut reader: BufReader<TcpStream>, writer: TcpStream, engine: &Arc<Engine>, req: &Request) {
    let key = req.header("sec-websocket-key").unwrap_or("").to_string();
    let accept = ws_accept_key(&key);
    let handshake = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
        accept
    );
    let writer = Arc::new(Mutex::new(writer));
    {
        let mut w = writer.lock().unwrap();
        if w.write_all(handshake.as_bytes()).is_err() {
            return;
        }
        let _ = w.flush();
    }

    let closed = Arc::new(AtomicBool::new(false));

    // LAN gate for sockets (checked after upgrade, like the TS handler).
    let lan_enabled = engine
        .get_settings()
        .get("lanRemoteEnabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !lan_enabled && !is_loopback_remote(&req.remote) {
        let mut payload = Vec::with_capacity(2 + "LAN Companion Remote disabled".len());
        payload.extend_from_slice(&1008u16.to_be_bytes());
        payload.extend_from_slice(b"LAN Companion Remote disabled");
        ws_send_frame(&writer, 8, &payload);
        return;
    }

    let rx = engine.subscribe();

    // Initial snapshot frame (received events queue behind it).
    if let Ok(snap_text) = engine.snapshot_string() {
        let frame = format!("{{\"type\":\"snapshot\",\"payload\":{}}}", snap_text);
        if !ws_send_frame(&writer, 1, frame.as_bytes()) {
            return;
        }
    }

    // Heartbeat: ping every 30s; terminate sockets that stop ponging.
    let alive = Arc::new(AtomicBool::new(true));
    {
        let writer_hb = Arc::clone(&writer);
        let alive_hb = Arc::clone(&alive);
        let closed_hb = Arc::clone(&closed);
        std::thread::Builder::new()
            .name("polyblue-ws-heartbeat".to_string())
            .spawn(move || loop {
                std::thread::sleep(Duration::from_secs(30));
                if closed_hb.load(Ordering::Relaxed) {
                    break;
                }
                if !alive_hb.swap(false, Ordering::Relaxed) {
                    let _ = writer_hb.lock().unwrap().shutdown(Shutdown::Both);
                    break;
                }
                if !ws_send_frame(&writer_hb, 9, &[]) {
                    break;
                }
            })
            .ok();
    }

    // Engine-event forwarder.
    {
        let writer_fwd = Arc::clone(&writer);
        let closed_fwd = Arc::clone(&closed);
        std::thread::Builder::new()
            .name("polyblue-ws-forwarder".to_string())
            .spawn(move || loop {
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(message) => {
                        if closed_fwd.load(Ordering::Relaxed) {
                            break;
                        }
                        if !ws_send_frame(&writer_fwd, 1, message.as_bytes()) {
                            closed_fwd.store(true, Ordering::Relaxed);
                            let _ = writer_fwd.lock().unwrap().shutdown(Shutdown::Both);
                            break;
                        }
                    }
                    Err(mpsc_timeout) => {
                        if closed_fwd.load(Ordering::Relaxed) {
                            break;
                        }
                        if matches!(mpsc_timeout, std::sync::mpsc::RecvTimeoutError::Disconnected) {
                            break;
                        }
                    }
                }
            })
            .ok();
    }

    // Read loop: pong replies, close handshake; data frames are ignored
    // (the TS server registers no message handler either).
    loop {
        let Some((_fin, opcode, payload)) = read_ws_frame(&mut reader) else {
            break;
        };
        match opcode {
            8 => {
                ws_send_frame(&writer, 8, &payload);
                break;
            }
            9 => {
                if !ws_send_frame(&writer, 10, &payload) {
                    break;
                }
            }
            10 => {
                alive.store(true, Ordering::Relaxed);
            }
            _ => {}
        }
    }

    closed.store(true, Ordering::Relaxed);
    let _ = writer.lock().unwrap().shutdown(Shutdown::Both);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_known_vectors() {
        assert_eq!(base64_encode(&sha1(b"abc")), "qZk+NkcGgWq6PiVxeFDCbJzQ2J0=");
        assert_eq!(
            base64_encode(&sha1(b"The quick brown fox jumps over the lazy dog")),
            "L9ThxnotKPzthJ7hu3bnORuT6xI="
        );
    }

    #[test]
    fn ws_accept_matches_rfc_example() {
        // RFC 6455 §1.3 example.
        assert_eq!(ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn cors_policy_matches_ts() {
        assert!(cors_origin_allowed("http://localhost:5173", "localhost:4720"));
        assert!(cors_origin_allowed("http://192.168.1.20:5173", "192.168.1.2:4720"));
        assert!(cors_origin_allowed("http://10.0.0.5:3000", "example.com"));
        assert!(cors_origin_allowed("http://printer.lan", "nas"));
        assert!(!cors_origin_allowed("https://evil.example.com", "localhost:4720"));
        assert!(!cors_origin_allowed("https://8.8.8.8", "localhost:4720"));
        assert!(cors_origin_allowed("http://myhost:9999", "myhost:4720"));
        assert!(!cors_origin_allowed("null", "localhost:4720"));
    }

    fn test_req(method: &str, path: &str, headers: &[(&str, &str)]) -> Request {
        Request {
            method: method.to_string(),
            path: path.to_string(),
            query: String::new(),
            http10: false,
            headers: headers
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: Vec::new(),
            body_too_large: false,
            remote: "127.0.0.1:9".parse().expect("loopback"),
        }
    }

    #[test]
    fn token_matching() {
        assert!(token_ok(None, "")); // auth disabled
        assert!(token_ok(Some("s3cret"), "s3cret"));
        assert!(!token_ok(Some("s3cret"), "s3cret!"));
        assert!(!token_ok(Some("s3cre"), "s3cret"));
        assert!(!token_ok(Some(""), "s3cret"));
        assert!(!token_ok(None, "s3cret"));
    }

    #[test]
    fn csrf_guard_blocks_only_forgeable_requests() {
        // Cross-origin form-style POST (no custom header, no JSON) -> blocked.
        let form = test_req(
            "POST",
            "/api/sync/auto-align",
            &[("origin", "https://evil.example"), ("content-type", "text/plain")],
        );
        assert!(csrf_blocked(&form, None, false));
        // JSON content-type forces a CORS preflight cross-origin -> allowed.
        let json_req = test_req(
            "POST",
            "/api/sync/auto-align",
            &[("origin", "https://evil.example"), ("content-type", "application/json")],
        );
        assert!(!csrf_blocked(&json_req, None, false));
        // Custom header (also preflight-forcing) -> allowed.
        let custom = test_req(
            "DELETE",
            "/api/devices/AA:BB",
            &[("origin", "https://evil.example"), ("x-requested-with", "PolyBlue")],
        );
        assert!(!csrf_blocked(&custom, None, false));
        // Allowed origin -> allowed.
        assert!(!csrf_blocked(&form, Some("https://evil.example"), false));
        // No Origin (CLI/curl) -> allowed.
        let cli = test_req("POST", "/api/sync/auto-align", &[]);
        assert!(!csrf_blocked(&cli, None, false));
        // GETs are never blocked; valid token bypasses.
        let get = test_req("GET", "/api/state", &[("origin", "https://evil.example")]);
        assert!(!csrf_blocked(&get, None, false));
        assert!(!csrf_blocked(&form, None, true));
    }

    #[test]
    fn host_allowlist_blocks_rebinding() {
        let none: &[String] = &[];
        assert!(host_allowed_in("127.0.0.1:4720", none));
        assert!(host_allowed_in("localhost:4720", none));
        assert!(host_allowed_in("192.168.1.5:4720", none));
        assert!(host_allowed_in("[::1]:4720", none));
        assert!(host_allowed_in("", none)); // no Host header: nothing to check
        assert!(!host_allowed_in("evil.example:4720", none));
        assert!(!host_allowed_in("8.8.8.8:4720", none));
        let extra = vec!["polyblue.lan".to_string(), "myhost".to_string()];
        assert!(host_allowed_in("myhost:4720", &extra));
        assert!(host_allowed_in("POLYBLUE.LAN:4720", &extra));
    }

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn etag_if_none_match() {
        let etag = "\"abc123\"";
        let hit = test_req("GET", "/js/ui.js", &[("if-none-match", "\"abc123\"")]);
        assert!(inm_matches(&hit, etag));
        let weak = test_req("GET", "/js/ui.js", &[("if-none-match", "W/\"abc123\"")]);
        assert!(inm_matches(&weak, etag));
        let star = test_req("GET", "/js/ui.js", &[("if-none-match", "*")]);
        assert!(inm_matches(&star, etag));
        let miss = test_req("GET", "/js/ui.js", &[("if-none-match", "\"other\"")]);
        assert!(!inm_matches(&miss, etag));
        let none = test_req("GET", "/js/ui.js", &[]);
        assert!(!inm_matches(&none, etag));
    }

    #[test]
    fn csp_hashes_inline_scripts() {
        let html = b"<html><head><script></script><script src=\"/x.js\"></script><script>abc</script></head></html>";
        let csp = content_security_policy(html);
        // Empty-script SHA-256 (base64) is a well-known constant.
        assert!(csp.contains("'sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU='"), "csp: {csp}");
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("script-src 'self'"));
        // Exactly two inline blocks hashed (src'd script skipped).
        assert_eq!(csp.matches("'sha256-").count(), 2, "csp: {csp}");
    }

    #[test]
    fn rate_limiter_windows_and_lockout() {
        let mut lim = IpRateLimiter::new();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let t0 = 1_700_000_000_000i64;
        for _ in 0..600 {
            assert!(lim.check(ip, t0).is_ok());
        }
        assert_eq!(lim.check(ip, t0), Err(429));
        // Window rolls over after 60s.
        assert!(lim.check(ip, t0 + 60_000).is_ok());
        // 10 auth failures lock the IP out for 120s.
        for _ in 0..10 {
            lim.record_auth_failure(ip, t0 + 61_000);
        }
        assert_eq!(lim.check(ip, t0 + 61_000), Err(403));
        assert_eq!(lim.blocked_count(t0 + 61_000), 1);
        assert!(lim.check(ip, t0 + 61_000 + 120_001).is_ok());
        // A different IP is unaffected.
        let other: IpAddr = "203.0.113.8".parse().unwrap();
        assert!(lim.check(other, t0 + 61_000).is_ok());
    }

    #[test]
    fn http_date_round_trip() {
        let cases = [0u64, 1_000_000_000, 1_700_000_000, 1_767_225_600];
        for secs in cases {
            let text = format_http_date(secs);
            assert_eq!(parse_http_date(&text), Some(secs), "round trip {}", text);
        }
        assert_eq!(format_http_date(0), "Thu, 01 Jan 1970 00:00:00 GMT");
        assert_eq!(format_http_date(1_000_000_000), "Sun, 09 Sep 2001 01:46:40 GMT");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("58%3AFC%3AC6"), "58:FC:C6");
        assert_eq!(percent_decode("a+b"), "a+b");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%41%42"), "AB");
    }

    #[test]
    fn security_audit_ring_capabilities_and_request_ids() {
        let ip: IpAddr = "198.51.100.9".parse().unwrap();
        record_audit("auth_failed", ip, "unit-marker-1");
        record_audit("host_blocked", ip, "unit-marker-2");
        record_audit("csrf_blocked", ip, "unit-marker-3");
        let snap = audit_snapshot(10);
        assert_eq!(snap.get("ok").and_then(|v| v.as_bool()), Some(true));
        let events = snap.get("events").and_then(|v| v.as_arr()).expect("events");
        assert!(events.len() >= 3);
        let details: Vec<String> = events
            .iter()
            .filter_map(|e| e.get("detail").and_then(|v| v.as_str()))
            .map(|s| s.to_string())
            .collect();
        for m in ["unit-marker-1", "unit-marker-2", "unit-marker-3"] {
            assert!(details.iter().any(|d| d == m), "missing {m}");
        }
        // Oldest-first ordering within the snapshot window.
        let pos = |m: &str| details.iter().position(|d| d == m).unwrap();
        assert!(pos("unit-marker-1") < pos("unit-marker-3"));

        // Ring is bounded: flooding keeps exactly AUDIT_CAPACITY entries.
        for i in 0..(AUDIT_CAPACITY + 10) {
            record_audit("rate_limited", ip, &format!("flood-{i}"));
        }
        assert_eq!(audit_count(), AUDIT_CAPACITY);

        // Query param parsing.
        assert_eq!(query_param("limit=25", "limit").as_deref(), Some("25"));
        assert_eq!(query_param("a=1&limit=7&b=2", "limit").as_deref(), Some("7"));
        assert_eq!(query_param("a=1", "limit"), None);

        // Capabilities payload.
        let caps = build_capabilities("virtual");
        assert!(!caps
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .is_empty());
        let feats = caps.get("features").expect("features");
        assert_eq!(
            feats.get("syncDriftReport").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            caps.get("limits")
                .and_then(|l| l.get("maxBodyBytes"))
                .and_then(|v| v.as_f64()),
            Some(BODY_LIMIT as f64)
        );
        let eps: Vec<String> = caps
            .get("endpoints")
            .and_then(|v| v.as_arr())
            .unwrap()
            .iter()
            .filter_map(|e| e.as_str().map(|s| s.to_string()))
            .collect();
        assert!(eps.iter().any(|e| e == "GET /api/audit"));
        assert!(eps.iter().any(|e| e == "GET /api/sync/drift"));

        // Request IDs are monotonically increasing.
        let a = next_request_id();
        let b = next_request_id();
        assert!(b > a);
    }

    #[test]
    fn token_rotation_match_kinds() {
        // Auth disabled (no primary): everything passes as current.
        assert_eq!(token_match_kind_in(None, "", ""), 1);
        assert_eq!(token_match_kind_in(Some("anything"), "", "old"), 1);
        // Primary matches -> 1; previous matches -> 2; otherwise -> 0.
        assert_eq!(token_match_kind_in(Some("new"), "new", "old"), 1);
        assert_eq!(token_match_kind_in(Some("old"), "new", "old"), 2);
        assert_eq!(token_match_kind_in(Some("nope"), "new", "old"), 0);
        assert_eq!(token_match_kind_in(None, "new", "old"), 0);
        // No previous configured: only the primary authenticates.
        assert_eq!(token_match_kind_in(Some("old"), "new", ""), 0);
        // Bearer-style values reach us already stripped by request_token;
        // token_ok does exact comparison (no prefix acceptance).
        assert_eq!(token_match_kind_in(Some("newx"), "new", "old"), 0);
    }

    #[test]
    fn prometheus_exposition_shape() {
        let text = prometheus_exposition(12.0, 3);
        assert!(text.starts_with("# HELP polyblue_requests_total"));
        assert!(text.contains("polyblue_api_requests_total"));
        assert!(text.contains("polyblue_uptime_seconds 12"));
        assert!(text.contains("polyblue_websocket_subscribers 3"));
        assert!(text.contains("polyblue_route_latency_seconds{quantile=\"avg\"}"));
        assert!(text.contains("polyblue_audit_events"));
        assert!(text.contains("polyblue_auth_failures_total"));
    }
}
