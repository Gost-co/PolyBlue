//! `polyblue` CLI — a std-only HTTP client mirroring `packages/cli` output
//! and behavior, including exit codes (unknown command / failed connect → 1).

use crate::domain::format_num;
use crate::json::Json;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

const HELP_TEXT: &str = r#"PolyBlue CLI — Simultaneous Multi-Device Bluetooth & Zero-Drift Sync Engine

Usage:
  polyblue status                        Show adapter, sync lock, and device table
  polyblue scan [seconds]                Scan for nearby Bluetooth Classic, BLE & LE Audio devices
  polyblue connect <mac1> [mac2 ...]     Connect multiple Bluetooth devices in parallel
  polyblue disconnect <mac1> [mac2 ...]  Disconnect one or more devices
  polyblue sync align                    Auto-align all active audio outputs to 0.0 ms delta
  polyblue sync offset <mac> <ms>        Set fine latency offset (-250 to +250 ms)
  polyblue sync analysis                 Show bottleneck device & leave-one-out target
  polyblue sync optimize                 Calibrate + adopt suggested safety + re-align
  polyblue sync stability                Rolling phase/jitter/loss/confidence analytics
  polyblue metrics                       Show daemon request counters & uptime
  polyblue security                      Show daemon security posture & recommendations
  polyblue drift                         Per-device clock drift & 10-min prediction
  polyblue audit [limit]                 Recent security audit events
  polyblue info                          Daemon version, feature flags & limits
  polyblue group list                    List saved multi-device scenes
  polyblue group run <group-id>          Launch all devices in a group simultaneously
  polyblue doctor                        Display OS stack diagnostics & LAN remote URLs

Environment:
  POLYBLUE_URL   Daemon endpoint (default: http://127.0.0.1:4720)
  POLYBLUE_TOKEN API token when the daemon runs with POLYBLUE_API_TOKEN
"#;

struct Client {
    authority: String,
    prefix: String,
    token: String,
}

impl Client {
    fn new() -> Result<Client, String> {
        let raw = std::env::var("POLYBLUE_URL").unwrap_or_else(|_| "http://127.0.0.1:4720".to_string());
        let raw = raw.trim_end_matches('/');
        if raw.starts_with("https://") {
            return Err("https:// POLYBLUE_URL requires TLS, which the dependency-free CLI cannot provide".to_string());
        }
        let rest = raw.strip_prefix("http://").unwrap_or(raw);
        let (authority, prefix) = match rest.find('/') {
            Some(i) => (rest[..i].to_string(), rest[i..].to_string()),
            None => (rest.to_string(), String::new()),
        };
        if authority.is_empty() {
            return Err("fetch failed".to_string());
        }
        let token = std::env::var("POLYBLUE_TOKEN").unwrap_or_default().trim().to_string();
        Ok(Client {
            authority,
            prefix,
            token,
        })
    }

    fn request(&self, method: &str, path: &str, body: Option<&Json>) -> Result<Json, String> {
        let body_text = body.map(|b| b.to_string_compact()).unwrap_or_default();
        let mut stream = TcpStream::connect(self.authority.as_str())
            .map_err(|_| "fetch failed".to_string())?;
        let _ = stream.set_read_timeout(Some(Duration::from_secs(60)));
        let _ = stream.set_nodelay(true);
        let req_path = format!("{}{}", self.prefix, path);
        let token_line = if self.token.is_empty() {
            String::new()
        } else {
            format!("X-PolyBlue-Token: {}\r\n", self.token)
        };
        let head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Requested-With: PolyBlue\r\n{}Connection: close\r\n\r\n",
            method,
            req_path,
            self.authority,
            body_text.len(),
            token_line
        );
        stream
            .write_all(format!("{}{}", head, body_text).as_bytes())
            .map_err(|_| "fetch failed".to_string())?;
        let mut raw = Vec::new();
        stream
            .read_to_end(&mut raw)
            .map_err(|_| "fetch failed".to_string())?;

        let text = String::from_utf8_lossy(&raw).into_owned();
        let Some(split) = text.find("\r\n\r\n") else {
            return Err("fetch failed".to_string());
        };
        let (head, rest) = text.split_at(split);
        let body = &rest[4..];
        let mut lines = head.lines();
        let status_line = lines.next().unwrap_or("");
        let status: i64 = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let chunked = head.to_lowercase().contains("transfer-encoding: chunked");
        let body_text = if chunked {
            decode_chunked(body)
        } else {
            body.to_string()
        };
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {}: {}", status, body_text));
        }
        Json::parse(&body_text).map_err(|e| e)
    }
}

fn decode_chunked(body: &str) -> String {
    let mut out = String::new();
    let mut rest = body;
    loop {
        let Some(nl) = rest.find("\r\n") else { break };
        let size_str = rest[..nl].trim();
        let Ok(size) = usize::from_str_radix(size_str, 16) else { break };
        if size == 0 {
            break;
        }
        let start = nl + 2;
        let end = (start + size).min(rest.len());
        out.push_str(&rest[start..end]);
        let after = &rest[end..];
        rest = after.strip_prefix("\r\n").unwrap_or(after);
    }
    out
}

fn pad(s: &str, width: usize) -> String {
    let len = s.chars().count();
    if len >= width {
        let mut truncated: String = s.chars().take(width.saturating_sub(1)).collect();
        truncated.push(' ');
        truncated
    } else {
        let mut out = s.to_string();
        out.push_str(&" ".repeat(width - len));
        out
    }
}

/// JS template-literal interpolation of a JSON value.
fn jval(v: Option<&Json>) -> String {
    match v {
        None => "undefined".to_string(),
        Some(Json::Null) => "null".to_string(),
        Some(Json::Bool(b)) => b.to_string(),
        Some(Json::Num(n)) => format_num(*n),
        Some(Json::Str(s)) => s.clone(),
        Some(_) => "[object Object]".to_string(),
    }
}

fn jnum(v: Option<&Json>, fallback: &str) -> String {
    match v {
        Some(Json::Num(n)) => format_num(*n),
        _ => fallback.to_string(),
    }
}

fn url_encode_component(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*'
            | b'\'' | b'(' | b')' => out.push(b as char),
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

/// JS `Number.parseInt` leading-integer semantics.
fn parse_leading_int(s: &str) -> Option<i64> {
    let t = s.trim_start();
    let bytes = t.as_bytes();
    let mut end = 0;
    if end < bytes.len() && (bytes[end] == b'-' || bytes[end] == b'+') {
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

/// JS `Number.parseFloat` leading-float semantics.
fn parse_leading_float(s: &str) -> Option<f64> {
    let t = s.trim_start();
    let bytes = t.as_bytes();
    let mut end = 0;
    if end < bytes.len() && (bytes[end] == b'-' || bytes[end] == b'+') {
        end += 1;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    while end < bytes.len() {
        let c = bytes[end];
        if c.is_ascii_digit() {
            seen_digit = true;
            end += 1;
        } else if c == b'.' && !seen_dot {
            seen_dot = true;
            end += 1;
        } else if (c == b'e' || c == b'E') && seen_digit {
            end += 1;
            if end < bytes.len() && (bytes[end] == b'-' || bytes[end] == b'+') {
                end += 1;
            }
        } else {
            break;
        }
    }
    if !seen_digit {
        return None;
    }
    t[..end].parse::<f64>().ok()
}

fn cmd_status(client: &Client) -> Result<(), String> {
    let snap = client.request("GET", "/api/state", None)?;
    let adapter = snap.get("adapter").cloned().unwrap_or_else(Json::new_obj);
    let sync = snap.get("sync").cloned().unwrap_or_else(Json::new_obj);

    println!(
        "\nAdapter : {} ({})",
        jval(adapter.get("name")),
        jval(adapter.get("address"))
    );
    println!(
        "Driver  : {} — {}",
        jval(adapter.get("driver")).to_uppercase(),
        jval(adapter.get("audioBackend"))
    );
    println!(
        "Links   : {}/{} active  |  Piconet Load: {}% ({} kbps)",
        jnum(adapter.get("activeLinks"), "0"),
        jnum(adapter.get("maxSimultaneousLinks"), "0"),
        jnum(adapter.get("piconetLoadPct"), "0"),
        jnum(adapter.get("totalBitrateKbps"), "0")
    );
    let locked = sync.get("syncLocked").and_then(|v| v.as_bool()).unwrap_or(false);
    println!(
        "Sync    : {}  |  Master Target: {} ms  |  Max Delta: {} ms\n",
        if locked { "LOCKED" } else { "DRIFT" },
        jnum(sync.get("masterTargetLatencyMs"), "0"),
        jnum(sync.get("maxPhaseErrorMs"), "0")
    );

    let header = format!(
        "{}{}{}{}{}{}{}",
        pad("STATUS", 12),
        pad("ADDRESS", 19),
        pad("NAME", 26),
        pad("CODEC", 14),
        pad("DELAY", 10),
        pad("RSSI", 9),
        "BATTERY"
    );
    println!("{}", header);
    println!("{}", "-".repeat(98));

    if let Some(devices) = snap.get("devices").and_then(|v| v.as_arr()) {
        for d in devices {
            let connected = d.get("connected").and_then(|v| v.as_bool()).unwrap_or(false);
            let paired = d.get("paired").and_then(|v| v.as_bool()).unwrap_or(false);
            let status = if connected {
                "CONNECTED"
            } else if paired {
                "PAIRED"
            } else {
                "NEARBY"
            };
            let supports_audio = d
                .get("audio")
                .and_then(|a| a.get("supportsAudio"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let codec = if supports_audio {
                d.get("audio")
                    .and_then(|a| a.get("codec"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string()
            } else {
                d.get("transport")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_uppercase()
            };
            let delay = if connected && supports_audio {
                format!("+{}ms", jnum(
                    d.get("audio").and_then(|a| a.get("appliedDelayMs")),
                    "0"
                ))
            } else {
                "-".to_string()
            };
            let battery = match d.get("batteryLevel") {
                Some(Json::Num(n)) => format!("{}%", format_num(*n)),
                _ => "-".to_string(),
            };
            println!(
                "{}{}{}{}{}{}{}",
                pad(status, 12),
                pad(&jval(d.get("address")), 19),
                pad(&jval(d.get("name")), 26),
                pad(&codec, 14),
                pad(&delay, 10),
                pad(&format!("{}dBm", jnum(d.get("rssi"), "0")), 9),
                battery
            );
        }
    }
    println!();
    Ok(())
}

fn inspect_string_array(items: &[String]) -> String {
    if items.is_empty() {
        return "[]".to_string();
    }
    let inner: Vec<String> = items
        .iter()
        .map(|s| format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'")))
        .collect();
    format!("[ {} ]", inner.join(", "))
}

fn inspect_tools(tools: &Json) -> String {
    match tools.as_obj() {
        Some(entries) if !entries.is_empty() => {
            let inner: Vec<String> = entries
                .iter()
                .map(|(k, v)| format!("{}: {}", k, jval(Some(v))))
                .collect();
            format!("{{ {} }}", inner.join(", "))
        }
        _ => "{}".to_string(),
    }
}

fn dispatch(cmd: &str, args: &[String], client: &Client) -> Result<i32, String> {
    match cmd {
        "drift" => {
            let s = client.request("GET", "/api/sync/drift", None)?;
            println!(
                "Reference skew {} ppm · worst predicted drift {} ms over {} min",
                jnum(s.get("referenceSkewPpm"), "0"),
                jnum(s.get("worstPredictedDriftMs"), "0"),
                jnum(s.get("horizonMin"), "10")
            );
            if let Some(devs) = s.get("devices").and_then(|v| v.as_arr()) {
                if devs.is_empty() {
                    println!("(no connected audio devices)");
                }
                for d in devs {
                    let stale = if d
                        .get("calibrationStale")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        " [calibration stale]"
                    } else {
                        ""
                    };
                    println!(
                        "• {} ({}) — skew vs ref {} ppm · predicted {} ms/10m · compensated {} ms{}",
                        jval(d.get("name")),
                        jval(d.get("codec")),
                        jnum(d.get("skewVsRefPpm"), "0"),
                        jnum(d.get("predictedDrift10mMs"), "0"),
                        jnum(d.get("compensatedMs"), "0"),
                        stale
                    );
                }
            }
            Ok(0)
        }
        "audit" => {
            let limit = args
                .get(1)
                .and_then(|a| a.parse::<usize>().ok())
                .unwrap_or(25)
                .clamp(1, 256);
            let s = client.request("GET", &format!("/api/audit?limit={limit}"), None)?;
            println!(
                "Security audit — {} shown of {} recorded (capacity {})",
                jnum(s.get("count"), "0"),
                jnum(s.get("totalRecorded"), "0"),
                jnum(s.get("capacity"), "256")
            );
            if let Some(events) = s.get("events").and_then(|v| v.as_arr()) {
                if events.is_empty() {
                    println!("(no security events recorded)");
                }
                for e in events {
                    println!(
                        "• [{}] {} {} — {}",
                        jnum(e.get("tsMs"), "0"),
                        jval(e.get("type")),
                        jval(e.get("ip")),
                        jval(e.get("detail"))
                    );
                }
            }
            Ok(0)
        }
        "info" => {
            let s = client.request("GET", "/api/capabilities", None)?;
            println!(
                "PolyBlue {} · driver {}",
                jval(s.get("version")),
                jval(s.get("driver"))
            );
            let names = [
                "syncAnalysis",
                "syncOptimize",
                "syncStability",
                "syncDriftReport",
                "driftPrediction",
                "calibrationFreshness",
                "autoSafetyGovernor",
                "autoCalibrateOnConnect",
                "rfLab",
                "manualDevices",
                "latencyCalibration",
                "metrics",
                "routeLatency",
                "securityPosture",
                "securityAudit",
                "capabilities",
                "tokenAuth",
                "rateLimiting",
                "hostAllowlist",
                "csrfGuard",
                "contentSecurityPolicy",
                "strongEtags",
                "gzipStatic",
                "requestIds",
                "websocket",
            ];
            for n in names {
                let on = s
                    .get("features")
                    .and_then(|f| f.get(n))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                println!("• {:<24} {}", n, if on { "ON" } else { "OFF" });
            }
            if let Some(l) = s.get("limits") {
                println!(
                    "Limits: body {} B · headers {} · rate {}/min · lockout {} fails/{}s · audit {} events · calibrations stale after {}s",
                    jnum(l.get("maxBodyBytes"), "?"),
                    jnum(l.get("maxHeaders"), "?"),
                    jnum(l.get("rateLimitPerMinute"), "?"),
                    jnum(l.get("authLockoutThreshold"), "?"),
                    jnum(l.get("authLockoutSeconds"), "?"),
                    jnum(l.get("auditCapacity"), "?"),
                    jnum(l.get("calibrationStaleAfterSec"), "?")
                );
            }
            Ok(0)
        }
        "security" => {
            let s = client.request("GET", "/api/security", None)?;
            let on_off = |v: Option<&Json>| {
                if v.and_then(|x| x.as_bool()).unwrap_or(false) {
                    "ON"
                } else {
                    "OFF"
                }
            };
            println!(
                "Token auth {} · LAN remote {} · auth failures {} · rate-limited {} · blocked IPs {} · uptime {}s",
                on_off(s.get("tokenAuthEnabled")),
                on_off(s.get("lanRemoteEnabled")),
                jnum(s.get("authFailures"), "0"),
                jnum(s.get("rateLimitedRequests"), "0"),
                jnum(s.get("blockedIps"), "0"),
                jnum(s.get("uptimeSec"), "0")
            );
            if let Some(recs) = s.get("recommendations").and_then(|v| v.as_arr()) {
                for r in recs {
                    println!("• {}", jval(Some(r)));
                }
            }
            Ok(0)
        }
        "metrics" => {
            let m = client.request("GET", "/api/metrics", None)?;
            println!(
                "Driver {} · active links {} · sync {} · uptime {}s",
                jval(m.get("driver")),
                jnum(m.get("activeLinks"), "0"),
                if m.get("syncLocked").and_then(|v| v.as_bool()).unwrap_or(false) {
                    "LOCKED"
                } else {
                    "—"
                },
                jnum(m.get("uptimeSec"), "0")
            );
            println!(
                "Requests {} (api {}, static {}) · bytes {} · 4xx {} · 5xx {} · WS subscribers {} · route avg {}ms max {}ms",
                jnum(m.get("requestsTotal"), "0"),
                jnum(m.get("apiRequests"), "0"),
                jnum(m.get("staticRequests"), "0"),
                jnum(m.get("responseBytes"), "0"),
                jnum(m.get("clientErrors4xx"), "0"),
                jnum(m.get("serverErrors5xx"), "0"),
                jnum(m.get("wsSubscribers"), "0"),
                jnum(m.get("routeAvgMs"), "0"),
                jnum(m.get("routeMaxMs"), "0")
            );
            Ok(0)
        }
        "status" => {
            cmd_status(client)?;
            Ok(0)
        }
        "scan" => {
            let parsed = match args.first() {
                Some(v) => parse_leading_int(v),
                None => Some(8),
            };
            let Some(seconds) = parsed.filter(|n| (1..=30).contains(n)) else {
                return Err("Scan duration must be a number between 1 and 30 seconds.".to_string());
            };
            let mut body = Json::new_obj();
            body.obj_set("durationMs", Json::Num(seconds as f64 * 1000.0));
            client.request("POST", "/api/scan/start", Some(&body))?;
            println!("Scanning for {}s...", seconds);
            std::thread::sleep(Duration::from_millis((seconds.min(4) as u64) * 1000));
            cmd_status(client)?;
            Ok(0)
        }
        "connect" => {
            if args.is_empty() {
                return Err("Specify at least one device MAC address.".to_string());
            }
            let mut body = Json::new_obj();
            body.obj_set(
                "deviceIds",
                Json::Arr(args.iter().map(|a| Json::str(a.as_str())).collect()),
            );
            let result = client.request("POST", "/api/devices/connect-multi", Some(&body))?;
            let connected: Vec<String> = result
                .get("connected")
                .and_then(|v| v.as_arr())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default();
            let failed: Vec<(String, String)> = result
                .get("failed")
                .and_then(|v| v.as_arr())
                .map(|a| {
                    a.iter()
                        .map(|f| {
                            (
                                f.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                                f.get("error").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            println!(
                "Connected ({}): {}",
                connected.len(),
                if connected.is_empty() { "none".to_string() } else { connected.join(", ") }
            );
            if !failed.is_empty() {
                let inner: Vec<String> = failed
                    .iter()
                    .map(|(id, error)| {
                        format!(
                            "{{ id: '{}', error: '{}' }}",
                            id.replace('\\', "\\\\").replace('\'', "\\'"),
                            error.replace('\\', "\\\\").replace('\'', "\\'")
                        )
                    })
                    .collect();
                eprintln!("Failed: [ {} ]", inner.join(", "));
            }
            cmd_status(client)?;
            // A partially or fully failed connect is a CLI failure (exit 1),
            // even though the status table still prints for diagnosis.
            Ok(if failed.is_empty() { 0 } else { 1 })
        }
        "disconnect" => {
            if args.is_empty() {
                return Err("Specify at least one device MAC address.".to_string());
            }
            let mut body = Json::new_obj();
            body.obj_set(
                "deviceIds",
                Json::Arr(args.iter().map(|a| Json::str(a.as_str())).collect()),
            );
            client.request("POST", "/api/devices/disconnect-multi", Some(&body))?;
            println!("Disconnected: {}", args.join(", "));
            Ok(0)
        }
        "sync" => {
            match args.first().map(|s| s.as_str()) {
                Some("align") => {
                    let sync = client.request("POST", "/api/sync/auto-align", None)?;
                    println!(
                        "Sync locked at {} ms target (max phase error: {} ms).",
                        jnum(sync.get("masterTargetLatencyMs"), "0"),
                        jnum(sync.get("maxPhaseErrorMs"), "0")
                    );
                    Ok(0)
                }
                Some("offset") if args.len() >= 3 => {
                    let ms = parse_leading_float(&args[2]);
                    let Some(ms) = ms.filter(|n| n.is_finite() && *n >= -250.0 && *n <= 250.0) else {
                        return Err("Offset must be a finite number between -250 and +250 ms.".to_string());
                    };
                    let mut body = Json::new_obj();
                    body.obj_set("manualOffsetMs", Json::Num(ms));
                    let path = format!("/api/devices/{}", url_encode_component(&args[1]));
                    client.request("PATCH", &path, Some(&body))?;
                    println!(
                        "Updated {} manual latency offset to {} ms.",
                        args[1],
                        format_num(ms)
                    );
                    Ok(0)
                }
                Some("analysis") => {
                    let a = client.request("GET", "/api/sync/analysis", None)?;
                    println!(
                        "Master target: {} ms (safety {} ms, suggested {} ms, Δ {} ms)",
                        jnum(a.get("masterTargetLatencyMs"), "0"),
                        jnum(a.get("safetyBufferMs"), "0"),
                        jnum(a.get("suggestedSafetyMs"), "0"),
                        jnum(a.get("maxPhaseErrorMs"), "0")
                    );
                    match a.get("bottleneck") {
                        Some(b) if !matches!(b, Json::Null) => {
                            println!(
                                "Bottleneck: {} ({}) at {} ms — link {} ({})",
                                jval(b.get("name")),
                                jval(b.get("codec")),
                                jnum(b.get("baseLatencyMs"), "0"),
                                jval(b.get("linkGrade")),
                                jnum(b.get("linkScore"), "0")
                            );
                        }
                        _ => println!("Bottleneck: none (no audio outputs connected)"),
                    }
                    println!(
                        "Target without bottleneck: {} ms",
                        jnum(a.get("targetWithoutBottleneckMs"), "0")
                    );
                    if let Some(devs) = a.get("devices").and_then(|v| v.as_arr()) {
                        for d in devs {
                            println!(
                                "  {}  {}  {}  {} ms  {}%  link {} ({})  {} dBm  jitter {} ms  loss {}%",
                                pad(&jval(d.get("id")), 18),
                                pad(&jval(d.get("name")), 24),
                                pad(&jval(d.get("codec")), 8),
                                pad(&jnum(d.get("baseLatencyMs"), "0"), 7),
                                pad(&jnum(d.get("sharePct"), "0"), 6),
                                jval(d.get("linkGrade")),
                                jnum(d.get("linkScore"), "0"),
                                jnum(d.get("rssiDbm"), "0"),
                                jnum(d.get("jitterMs"), "0"),
                                jnum(d.get("packetLossPct"), "0")
                            );
                        }
                    }
                    Ok(0)
                }
                Some("optimize") => {
                    let r = client.request("POST", "/api/sync/optimize", None)?;
                    match r.get("actions").and_then(|v| v.as_arr()) {
                        Some(actions) if !actions.is_empty() => {
                            for a in actions {
                                println!("• {}", jval(Some(a)));
                            }
                        }
                        _ => println!("Already optimal — nothing to change."),
                    }
                    if let Some(after) = r.get("analysisAfter") {
                        println!(
                            "Master target: {} ms (safety {} ms, Δ {} ms)",
                            jnum(after.get("masterTargetLatencyMs"), "0"),
                            jnum(after.get("safetyBufferMs"), "0"),
                            jnum(after.get("maxPhaseErrorMs"), "0")
                        );
                    }
                    Ok(0)
                }
                Some("stability") => {
                    let s = client.request("GET", "/api/sync/stability", None)?;
                    let stat_line = |label: &str, v: Option<&Json>| {
                        let g = |k: &str| jnum(v.and_then(|x| x.get(k)), "0");
                        println!(
                            "{:<8} mean {}  p95 {}  max {}  last {}",
                            label,
                            g("mean"),
                            g("p95"),
                            g("max"),
                            g("last")
                        );
                    };
                    println!(
                        "Samples {} over {}s · target {} ms · safety {} ms · phase trend {} ms/min",
                        jnum(s.get("samples"), "0"),
                        jnum(s.get("windowSeconds"), "0"),
                        jnum(s.get("targetMs"), "0"),
                        jnum(s.get("safetyBufferMs"), "0"),
                        jnum(s.get("phaseTrendMsPerMin"), "0")
                    );
                    stat_line("phase", s.get("phaseErrorMs"));
                    stat_line("jitter", s.get("jitterMs"));
                    stat_line("loss", s.get("packetLossPct"));
                    stat_line("confdnc", s.get("confidence"));
                    Ok(0)
                }
                _ => Err(
                    "Usage: polyblue sync align | polyblue sync offset <mac> <ms> | polyblue sync analysis | polyblue sync optimize | polyblue sync stability"
                        .to_string(),
                ),
            }
        }
        "group" => match args.first().map(|s| s.as_str()) {
            Some("list") => {
                let snap = client.request("GET", "/api/state", None)?;
                if let Some(groups) = snap.get("groups").and_then(|v| v.as_arr()) {
                    for g in groups {
                        let member_count = g
                            .get("members")
                            .and_then(|v| v.as_arr())
                            .map(|a| a.len())
                            .unwrap_or(0);
                        println!(
                            "{} {} ({} devices) — {}",
                            pad(&jval(g.get("id")), 20),
                            pad(&jval(g.get("name")), 26),
                            member_count,
                            jval(g.get("description"))
                        );
                    }
                }
                Ok(0)
            }
            Some("run") if args.len() >= 2 => {
                let mut body = Json::new_obj();
                body.obj_set("exclusive", Json::Bool(args.iter().any(|a| a == "--exclusive")));
                let path = format!(
                    "/api/groups/{}/activate",
                    url_encode_component(&args[1])
                );
                client.request("POST", &path, Some(&body))?;
                println!("Activated group {}.", args[1]);
                cmd_status(client)?;
                Ok(0)
            }
            _ => Err("Usage: polyblue group list | polyblue group run <group-id> [--exclusive]".to_string()),
        },
        "doctor" => {
            let snap = client.request("GET", "/api/state", None)?;
            let diagnostics = snap.get("diagnostics").cloned().unwrap_or_else(Json::new_obj);
            println!(
                "Platform : {} {}",
                jval(diagnostics.get("platform")),
                jval(diagnostics.get("osRelease"))
            );
            println!("Node     : {}", jval(diagnostics.get("nodeVersion")));
            println!(
                "Tools    : {}",
                inspect_tools(diagnostics.get("detectedTools").unwrap_or(&Json::Null))
            );
            let port = jnum(diagnostics.get("port"), "4720");
            let urls: Vec<String> = diagnostics
                .get("lanAddresses")
                .and_then(|v| v.as_arr())
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str())
                        .map(|ip| format!("http://{}:{}", ip, port))
                        .collect()
                })
                .unwrap_or_default();
            println!("LAN URLs : {}", inspect_string_array(&urls));
            println!("Notes    :");
            if let Some(notes) = diagnostics.get("driverNotes").and_then(|v| v.as_arr()) {
                for note in notes {
                    println!("  - {}", jval(Some(note)));
                }
            }
            Ok(0)
        }
        other => Err(format!(
            "Unknown command \"{}\". Run \"polyblue --help\" for usage.",
            other
        )),
    }
}

/// Runs the CLI. `args` excludes the binary name. Returns the exit code.
pub fn run(args: &[String]) -> i32 {
    let cmd = args.first().map(|s| s.as_str());
    match cmd {
        None | Some("-h") | Some("--help") | Some("help") => {
            println!("{}", HELP_TEXT);
            0
        }
        Some(cmd) => {
            let client = match Client::new() {
                Ok(c) => c,
                Err(message) => {
                    eprintln!("[polyblue-cli] {}", message);
                    return 1;
                }
            };
            match dispatch(cmd, &args[1..], &client) {
                Ok(code) => code,
                Err(message) => {
                    eprintln!("[polyblue-cli] {}", message);
                    1
                }
            }
        }
    }
}
