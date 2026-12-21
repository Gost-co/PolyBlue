<div align="center">

<a href="#download--run-quick-start">
  <img src="docs/assets/hero-banner.svg" alt="PolyBlue — Simultaneous Multi-Device Bluetooth Connection Manager and Zero-Drift Audio Sync Engine for Windows, Linux, and macOS" width="100%" />
</a>

<br />

# PolyBlue

### Connect multiple Bluetooth devices at the same time — locked to `0.0 ms` phase difference.

*Open-source cross-platform Bluetooth multi-device manager, simultaneous dual/multi-headphone audio router, cross-brand Left/Right stereo speaker splitter, interactive RF proximity radar, Kalman clock-drift sync engine, and a real-time 3D piconet command center — for Windows 10/11, Linux (BlueZ + PipeWire/PulseAudio), macOS (CoreAudio), and Web Bluetooth.*

<br />

[![CI](https://github.com/Gost-co/PolyBlue/actions/workflows/ci.yml/badge.svg)](https://github.com/Gost-co/PolyBlue/actions/workflows/ci.yml)
[![Version](https://img.shields.io/badge/Version-1.4.0-22D3EE.svg?style=flat-square)](CHANGELOG.md)
[![License: MIT](https://img.shields.io/badge/License-MIT-06B6D4.svg?style=flat-square)](LICENSE)
[![Node.js](https://img.shields.io/badge/Node.js-%3E%3D20-10B981.svg?style=flat-square&logo=node.js&logoColor=white)](package.json)
[![Rust](https://img.shields.io/badge/Rust-1.74%2B-DEA584.svg?style=flat-square&logo=rust&logoColor=white)](rust/Cargo.toml)
[![Platforms](https://img.shields.io/badge/OS-Windows%20%7C%20Linux%20%7C%20macOS%20%7C%20Web-1E293B.svg?style=flat-square)](#drivers--virtual-radio-lab)
[![Phase Lock](https://img.shields.io/badge/Audio%20Sync-Δ%200.0%20ms%20Phase%20Lock-10B981.svg?style=flat-square)](#1-zero-drift-sync-engine)

<p>
  <a href="#screenshots">Screenshots</a> ·
  <a href="#about-polyblue">About</a> ·
  <a href="#features-in-detail">Features</a> ·
  <a href="#the-interfaces">Interfaces</a> ·
  <a href="#download--run-quick-start">Download &amp; Run</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#cli-and-api-reference">CLI &amp; API</a> ·
  <a href="#security--privacy">Security</a> ·
  <a href="#troubleshooting">Troubleshooting</a> ·
  <a href="#faq">FAQ</a>
</p>

</div>

---

<div align="center">
  <img src="docs/assets/feature-pillars.svg" alt="PolyBlue Core Pillars: Up to 7+ Simultaneous Devices, 0.0ms Kalman Clock Lock, Cross-Brand Left/Right Stereo Split with 3-Band EQ, and Spatial RF Radar + GATT + LAN Remote" width="100%" />
</div>

<br />

## Screenshots

The **PolyBlue 3D Command Center** — a live orbiting piconet scene with the Zero-Drift Sync panel, bottleneck insight, confidence score, device list, scenes, and engine log. Version 1.4 adds refined glass depth, restrained aurora lighting, and a keyboard-ready command palette: press **Ctrl/Cmd+K** (or use the top-bar Commands button).

<div align="center">
  <img src="docs/assets/ui3d-screenshot.png" alt="PolyBlue 3D UI: glowing master-clock core with orbiting Bluetooth device nodes, latency beams, Zero-Drift Sync panel (208 ms target, 0 ms phase error, LOCKED), device list with codecs and RSSI, scenes, and engine log" width="100%" />
  <br />
  <sub>PolyBlue 3D — master-clock core (center) with orbiting device nodes and latency beams coloured by live phase error. Shown: virtual driver, 3/7 links active, sync LOCKED at a 208 ms master target, confidence 92.8 (A).</sub>
</div>

The **PolyBlue Studio** (React) interface — Devices Hub with simultaneous links, phase-delta and throughput KPIs, and per-device cards:

<div align="center">
  <img src="docs/assets/studio-screenshot.png" alt="PolyBlue Studio Devices Hub: sidebar navigation, Your devices in sync hero, KPI cards (3 simultaneous links, 0.0 ms phase delta LOCKED, 1322 kbps radio throughput), and device cards for AirPods Pro 2 (LC3), Sony WH-1000XM5 (LDAC) and more with volume sliders and connect controls" width="100%" />
  <br />
  <sub>PolyBlue Studio · Devices Hub — 3 active links, Δ 0.0 ms phase lock, LDAC/ LC3/AAC devices with independent volume, codec, battery and RSSI telemetry.</sub>
</div>

---

## About PolyBlue

Modern laptops and desktops ship with Bluetooth 5.2–5.4 radios capable of maintaining multiple simultaneous wireless links — yet desktop operating systems still treat Bluetooth audio as a **single-device bottleneck**:

- **Windows, Linux, and macOS** normally route audio to only one Bluetooth headphone or speaker at a time.
- Even when you manually combine two Bluetooth outputs, mixing different hardware brands or codecs (for example, `LC3` at ~22 ms alongside `AAC` at ~148 ms or `LDAC` at ~196 ms) creates an immediate **50–180 ms echo** that ruins movies, music, and gaming.
- Over longer listening sessions, tiny quartz crystal frequency differences (±10–40 ppm) cause originally aligned headphones to slowly drift out of phase.
- Proprietary vendor apps (*PartyBoost*, *SimpleSync*, *Audio Sharing*) intentionally lock you into buying identical hardware from one manufacturer.

**PolyBlue** was built to fix this permanently with an open, hardware-agnostic, local-first architecture. It gives you one unified control plane to **connect 2 to 7+ Bluetooth devices simultaneously**, **eliminate audio time difference across mixed brands**, **split any two speakers into Left/Right stereo**, and **monitor every radio link in real time** — all running locally with zero accounts, zero cloud dependencies, and zero telemetry.

### Real-World Scenarios

| | |
| :--- | :--- |
| 🎬 **Cinema Night with 2+ Headphones** | Pair Sony WH-1000XM5 (`LDAC`) and AirPods Pro 2 (`LC3`) to the same laptop. PolyBlue automatically compensates the 174 ms codec gap to `0.0 ms`, keeps crystal drift locked for the entire movie, and gives each viewer independent volume and EQ. |
| 🔊 **Cross-Brand Stereo Speaker Stage** | Turn a JBL Charge 5 and a Soundcore Motion X600 into a synchronized **Left (L) / Right (R)** wireless stereo pair. Control both with a single linked master volume slider — or save it as a one-click Scene. |
| ⌨️ **All-Wireless Workstation & Gaming** | Run low-latency `aptX LL` / `LC3` headphones alongside a BLE mechanical keyboard, wireless mouse, and heart-rate / biometric GATT sensor on one host adapter while watching live piconet airtime utilization. |
| 📱 **Headless Hi-Fi & Phone Remote** | Run PolyBlue on a Linux mini-PC, Raspberry Pi, or living-room desktop and open `http://<lan-ip>:4720` from any phone or tablet on Wi-Fi to switch scenes, tweak EQ, and align speakers from the couch. |

### Why PolyBlue?

| Capability | **PolyBlue (Open Source)** | Default OS Bluetooth | Hardware BT Splitters | Vendor Apps (PartyBoost / SimpleSync) |
| :--- | :---: | :---: | :---: | :---: |
| Connect multiple Bluetooth headphones & speakers at once | **Yes (Up to 7+ links)** | Single audio sink | Usually 2 max | Locked to 1 brand |
| Mix completely different brands (Sony + AirPods + JBL + Bose) | **Yes** | No | Partial (often echoes) | No |
| Eliminates codec latency / echo (`Δ 0.0 ms` phase lock) | **Automatic + ±1 ms trim** | No | No | Vendor-only |
| Multi-hour quartz crystal clock-drift lock | **2-State Kalman Filter** | No | No | Proprietary |
| Self-tuning + predictive sync intelligence (confidence, governor, optimizer, drift prediction) | **Built-in (v1.2–1.3)** | No | No | No |
| Split any 2 speakers into Left / Right Stereo | **Yes (L / R / Stereo / Mono / Sub)** | No | No | Same model only |
| Per-device 3-band EQ, Solo/Mute & linked master volume | **Yes** | No | No | Limited |
| Codec quality tiers + measured latency calibration | **Yes** | No | No | No |
| Windows, Linux & macOS native drivers | **All 3 + Web BLE + LAN** | OS-locked | Extra dongle needed | Mobile-only |
| 60fps Oscilloscope, RF Radar, 3D Piconet & BLE GATT Explorer | **Built-in** | No | No | No |
| CLI, REST API, WebSocket & Electron Tray App | **Built-in** | No | No | No |
| Security hardening (token auth, CSP, rate limiting) | **Built-in** | N/A | N/A | N/A |
| Privacy & License | **100% Local · MIT Free** | Built-in | $40–$120 hardware | Account / lock-in |

---

## Features in Detail

### 1. Zero-Drift Sync Engine

When streaming audio simultaneously to an LE Audio earbud (`LC3`, ~22 ms) and a high-resolution headset (`LDAC`, ~196 ms), the faster device plays **174 ms earlier**, creating a severe double-sound echo.

<div align="center">
  <img src="docs/assets/sync-timeline.svg" alt="PolyBlue Zero-Drift Audio Sync Diagram comparing unsynced 174ms Bluetooth echo against 0.0ms master clock phase lock across LC3, aptX Adaptive, AAC, and LDAC" width="100%" />
</div>

For every connected audio output *i* with intrinsic codec latency *Lᵢ* and optional user fine-trim *Δtrim,ᵢ*:

```
Tmaster = maxᵢ(Lᵢ + Δtrim,i) + Bsafety
Di      = max(0, Tmaster − (Lᵢ + Δtrim,i))
```

- **Zero-Delta Alignment** — Every active sink receives its exact delay buffer *Dᵢ* so all acoustic arrival times converge onto the master target (`phaseDeltaMs = 0.0 ms`, lock threshold ≤ 1.0 ms). The master clock always follows the slowest intrinsic output plus a configurable **safety buffer** (default 12 ms, clamped 0–80 ms).
- **2-State Kalman Drift Filter** — Consumer Bluetooth oscillators drift ±10–40 ppm (up to ~140 ms/hour). A Kalman estimator (with innovation-based outlier gating) continuously separates short-term RF jitter from real clock skew and folds accumulated drift into applied delays, so outputs stay locked between plan recomputes. Auto-align resets the integral.
- **Immediate Sibling Sync Broadcasts** — Whenever you change a codec, routing mode, or fine-trim offset on one device, the daemon recalculates and broadcasts updated delay buffers to every sibling audio device over WebSocket in milliseconds — no re-pairing, no reconnections.
- **Piconet Airtime Guard** — Computes cumulative Bluetooth EDR / BLE 2M PHY bandwidth across active links (codec bitrate + airtime weight) and warns before radio congestion causes audio dropouts.
- **Staggered HCI Paging + Telemetry Watchdog** — Parallel connects are spaced (`staggerPagingMs`, 40–600 ms) to avoid host-controller collisions; a watchdog loop (1000–30000 ms) refreshes RSSI/battery/jitter telemetry — with a 1.2 s Linux inspect cache so fast ticks don't respawn `bluetoothctl` per device.

### 2. Sync Intelligence (v1.2) — Confidence, Governor, Optimizer, Analysis

- **Sync Confidence Score** — Every snapshot carries `sync.syncConfidence` (0–100) and `syncHealth` grade (A ≥ 85, B ≥ 70, C ≥ 50, D), penalizing residual phase error, jitter, packet loss, and lab interference. Capped at 40 when sync is disabled; 100 when no audio is playing.
- **Auto Safety-Buffer Governor** (opt-in, `autoSafetyBuffer`) — Watches group stress (phase + jitter + loss). Under sustained stress it raises the safety buffer in small steps (≤ 5 ms) up to 80 ms; during calm stretches it decays back toward a lean 4 ms floor. Every transition is audit-logged.
- **One-Click Sync Optimizer** — `POST /api/sync/optimize` (3D UI “Optimize Sync”, CLI `polyblue sync optimize`) calibrates every connected-but-uncalibrated output, adopts the suggested safety buffer while the group is drifting, and re-aligns to the master clock — reporting each action taken with before/after analysis. Idempotent when already optimal.
- **Sync Analysis** — `GET /api/sync/analysis` names the **bottleneck device** driving the master target, computes the **leave-one-out target** without it, per-device latency shares, a safety-buffer suggestion, and an A–D **link grade** per device from RSSI/jitter/packet loss.
- **Stability Analytics** — `GET /api/sync/stability` (CLI `polyblue sync stability`) exposes rolling per-tick history (180 samples): phase error, jitter, packet loss and confidence with mean/p95/max statistics and trend direction — so slow drift and RF problems are visible before they become audible.
- **Predictive Drift Intelligence (1.3)** — `GET /api/sync/drift` (CLI `polyblue drift`, 3D UI drift readout + inspector rows) reports per-output Kalman skew (ppm), skew vs the group reference clock, drift already compensated, and a **10-minute drift prediction**; sync analysis adds `worstPredictedDriftMs` and `predictedTargetLatencyMs` (target + worst-case drift headroom). The governor is predictive too: rising stress trends start raising the safety buffer *before* the stress threshold trips.
- **Calibration Freshness (1.3)** — every measured latency carries a timestamp (persisted); analysis flags calibrations older than 30 minutes as **stale** (`calibrationAgeSec` / `calibrationStale`), and the one-click optimizer refreshes stale calibrations automatically (fresh ones are left alone, keeping it idempotent).

### 3. Codec Database & Quality Tiers

PolyBlue ships a built-in acoustic latency and RF airtime database covering **9 Bluetooth audio codecs**:

| Codec | Family | Base Latency | Typical Jitter | Bitrate | Sample Rate | RF Airtime Weight | Recommended Scenario |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: | :--- |
| **LC3** | LE Audio (BT 5.2+) | `22 ms` | `1.4 ms` | `192 kbps` | `48 kHz` | `10%` | Ultra-low latency multi-stream & modern earbuds |
| **aptX LL** | Qualcomm | `38 ms` | `2.0 ms` | `352 kbps` | `48 kHz` | `18%` | Tight video lip-sync & competitive gaming |
| **mSBC** | Bluetooth SIG (HFP) | `52 ms` | `2.5 ms` | `64 kbps` | `16 kHz` | `8%` | Bidirectional wideband voice & comms headsets |
| **aptX Adaptive** | Qualcomm | `68 ms` | `2.8 ms` | `420 kbps` | `96 kHz` | `22%` | Dynamic RF resilience in busy Wi-Fi environments |
| **aptX Classic** | Qualcomm | `128 ms` | `3.5 ms` | `352 kbps` | `48 kHz` | `19%` | Broad cross-device low-jitter A2DP streaming |
| **AAC** | Apple / AAC | `148 ms` | `3.8 ms` | `256 kbps` | `44.1 kHz` | `15%` | Balanced multi-headphone music & movie sync |
| **aptX HD** | Qualcomm | `162 ms` | `4.1 ms` | `576 kbps` | `48 kHz` | `31%` | 24-bit high-definition stereo listening |
| **SBC** | Bluetooth SIG | `186 ms` | `5.2 ms` | `328 kbps` | `44.1 kHz` | `18%` | Universal compatibility across all BT speakers |
| **LDAC** | Sony | `196 ms` | `4.6 ms` | `990 kbps` | `96 kHz` | `48%` | Hi-res listening (high airtime in 3+ device groups) |

**Per-device quality tiers** (`qualityMode`: `auto` / `standard` / `high` / `max`, persisted per device):

| Codec | Standard | High | Max |
| :--- | :--- | :--- | :--- |
| LC3 | 192 kbps | 256 kbps (+2 ms) | 320 kbps (+4 ms) |
| AAC | 256 kbps | 320 kbps (+4 ms) | — |
| SBC | 328 kbps “Bitpool 51” | 405 kbps “63” (+4 ms) | 482 kbps “75” (+8 ms) |
| LDAC | 330 kbps “SQ” (−8 ms) | 660 kbps “HQ” (−3 ms) | 990 kbps “MQ” |
| aptX Adaptive | 252 kbps (−8 ms) | 420 kbps | 576 kbps (+6 ms) |

In `auto` mode the engine upgrades fidelity **only when it fits the group's existing latency budget** — so quality rises at zero sync cost (e.g. SBC 328 → 482 kbps alongside an LDAC bottleneck). Tiers are latency/airtime-accounted in every sync plan and applied to the Linux PipeWire driver best-effort via `pw-cli`.

**Per-device audio controls:** volume (0–100%), mute/solo, 3-band parametric EQ (Bass 100 Hz / Mid 1 kHz / Treble 8 kHz, −12…+12 dB, presets: Flat, Bass Boost, Vocal, Studio, Late Night, Custom), channel routing (**Stereo / Left / Right / Mono / Subwoofer**), and fine-trim offset (−250…+250 ms, nudged in ±1/±5 ms steps).

### 4. RF Lab, Interference Simulation & Latency Calibration

- **RF Interference Lab** — `POST /api/lab/interference { "level": 0.0–1.0 }` drives the virtual driver's simulated RF congestion: RSSI drag, jitter growth, and packet loss scale with the level. Shown in the 3D UI's RF Lab card (quiet → mild → busy → hostile).
- **Closed-Loop RF Protection** — Sustained average packet loss above ~2.5% makes the engine automatically cap automatic codec quality tiers one notch at a time (max → high → standard); a clean link raises them back. Every transition is logged.
- **Measured Latency Calibration** — `POST /api/devices/:id/calibrate` measures a device's true pipeline latency through the driver and stores it (`audio.measuredLatencyMs`, persisted, clamped 5–500 ms), overriding the nominal codec-spec latency in sync planning until the codec changes. **Auto-calibrate on connect** (`autoCalibrateOnConnect`) does this once for every freshly connected, uncalibrated output.
- **Manual Device Creation** — `POST /api/devices { "name": "…", "category": "speaker" }` creates a new virtual audio device (SBC/AAC, generated MAC, battery + telemetry history) that immediately participates in connect/sync/calibration — handy for rehearsing setups with no hardware attached.

### 5. Scenes, Routing & Proximity Automation

- **Scenes (groups)** — Save any device set with per-device routing, accent color, volumes, codecs, EQ, and offsets. Ships with starter scenes: **Cinema Night Duo**, **Split Stereo Speakers** (automatic L/R assignment), and **Focus Workstation**. Launch **exclusively** (disconnects everything else) or **additively**, from the UI sidebar, CLI (`polyblue group run <id>`), or tray menu.
- **Master Bus & Linked Volume** — One master slider scales all outputs proportionally, preserving relative offsets; per-device mute/solo stay independent.
- **Channel Splitter Matrix** — Assign any audio device to Stereo, Left, Right, Mono, or Sub independently — build a cross-brand stereo pair from any two speakers.
- **Proximity Auto-Watchdog** — Per-device RSSI thresholds auto-connect when a device comes in range and auto-disconnect when it leaves, with cooldown protection so manual disconnects are never overridden.
- **BLE GATT Explorer** — Inspect Bluetooth SIG service UUIDs, characteristic properties, and decoded telemetry (battery, heart rate, firmware revision, HID reports) in the Device Inspector.

### 6. Drivers & Virtual Radio Lab

| Operating System | Minimum Version | Bluetooth Control Backend | Multi-Output Audio Sync Mechanism |
| :--- | :--- | :--- | :--- |
| **Linux** *(Ubuntu, Debian, Arch, Fedora, Pop!_OS)* | BlueZ 5.60+ | `bluetoothctl` / D-Bus | PipeWire / PulseAudio (`polyblue_multi_output` combine sink + per-port microsecond `set-port-latency-offset`) |
| **Windows** | Windows 10 / 11 | WinRT `Windows.Devices.Bluetooth` + PnP | WASAPI Multi-Endpoint Audio Bridge (`scripts/windows-wasapi-bridge.ps1`) |
| **macOS** *(Apple Silicon & Intel)* | macOS 13 Ventura+ | `system_profiler` / `blueutil` / CoreBluetooth | CoreAudio Drift-Locked **PolyBlue Multi-Output** Aggregate Device (`scripts/macos-coreaudio-sync.swift`) |
| **ChromeOS / BSD / Cloud / CI** | Any modern OS | Virtual BT 5.4 Radio Lab + Direct Web Bluetooth | Web Audio API Multi-Stream Delay Engine |

> [!TIP]
> **Zero-Hardware Instant Lab:** On a machine without a Bluetooth radio (or with `driverMode: virtual`), PolyBlue runs a fully simulated **Virtual RF Piconet** — simulated devices with realistic codecs, RSSI, battery, jitter and packet loss. Every feature above (sync, scenes, calibration, RF lab, radar) works against it, so you can evaluate and rehearse setups anywhere. The driver is hot-swappable at runtime from Settings.

**Implementation note:** the TypeScript daemon (`packages/daemon`) implements all platform drivers; the single-binary Rust daemon (`rust/`) implements Linux-native (BlueZ + PipeWire) and the virtual driver, with Windows/macOS native backends provided by the TypeScript implementation. `driverMode: auto` picks the right backend for your OS.

### 7. Observability & Persistence

- **`GET /api/metrics`** — Process-lifetime request counters (total / API / static, response bytes, 4xx/5xx, live WebSocket subscribers), route-handler latency (avg/max ms), auth-failure and rate-limited counters, driver/uptime health. Also `polyblue metrics`.
- **Prometheus scrape endpoint (1.4)** — `GET /metrics` exposes standard Prometheus text format for daemon request/error/auth/rate-limit counters, uptime, route latency, websocket subscribers, and retained audit count; protected by the same Host, limiter, and token gates as API traffic.
- **Security Audit Trail (1.3/1.4)** — `GET /api/audit?limit=` (CLI `polyblue audit [limit]`) exposes a bounded 256-event ring buffer of security rejections — failed token auth, auth lockouts, Host/CSRF blocks, LAN-gate rejects — and persists JSON-lines history to `<data-dir>/audit.log` with bounded cross-platform rotation. `/api/security` includes the retained count (`auditEvents`).
- **Capabilities Discovery (1.3)** — `GET /api/capabilities` (CLI `polyblue info`) returns daemon version, active driver, feature flags (token auth on/off included), enforced limits, and the endpoint inventory, so UIs and scripts can adapt without probing.
- **Request IDs (1.3)** — every response carries an `X-Request-Id: pb-<n>` header (monotonic per-process sequence) for support and debugging correlation.
- **`GET /api/security`** — Live security posture with recommendations (see [Security](#security--privacy)).
- **Engine Log / Audit Trail** — Every significant action (connects, governor moves, tier caps, auth failures) lands in the in-app Engine Log stream; auth failures in the Rust daemon are audit-logged with throttling.
- **Atomic Persistence** — All scenes, calibrations, EQ curves, trims, aliases, favorites, proximity rules, and settings persist to `~/.config/polyblue/state.json` (override with `POLYBLUE_DATA_DIR`) via temp-file + rename writes with 160 ms coalescing — a power loss can never truncate your configuration. Export/import the whole profile as JSON (`GET /api/config/export`, `POST /api/config/import`).

---

## The Interfaces

PolyBlue ships **four control surfaces** over one daemon contract (`:4720` REST + WebSocket): two web UIs, a desktop app, and a CLI.

### PolyBlue 3D Command Center (`ui3d/`)

A dependency-free front-end — hand-written HTML/CSS/vanilla-JS modules plus a vendored Three.js scene, **no build step**:

- **Live 3D piconet scene** — a glowing master-clock core anchors orbiting device nodes (radar angle + estimated distance from RSSI); connected audio streams draw latency beams with travelling packets coloured by live phase error. Orbit / Top / Core / Reset camera presets; drag to orbit, scroll to zoom, click a node to inspect it.
- **Command Palette (`Ctrl`/`Cmd`+`K`)** — fuzzy-filtered keyboard actions for the whole console: align, optimize, scan, connect favorites, disconnect-all-audio, launch scenes (normal + exclusive), every sync/settings toggle with live ON/OFF state, camera views, security posture, and drift refresh. ↑↓ to navigate, Enter to run, Esc to close.
- **Zero-Drift Sync panel** — master target, max phase error, last-calibrated time, sync/auto-align/Kalman toggles, safety-buffer and master-volume sliders, linked volume, **Auto-Align All Outputs**, **Optimize Sync**, a phase-error **sparkline** plus a **sync-confidence sparkline**, a live **clock-drift readout** (per-device skew vs reference + worst 10-minute prediction), the bottleneck explanation with live confidence score, and the `autoSafetyBuffer` governor toggle.
- **Drift & Calibration Inspector Rows (1.3)** — per-device skew vs reference (ppm), 10-minute predicted drift, compensated drift, and calibration age/staleness, straight from `/api/sync/drift`.
- **Devices panel** — search filtering, multi-select with Connect/Disconnect batches, favorites, add-device form, per-device Connect buttons with codec/RSSI/battery state.
- **Device inspector** — volume, codec, EQ preset, channel routing, fine offset, **Transfer Quality** tier selector, and **Measure true latency** calibration.
- **RF Lab card** — interference slider (0–100%) driving the virtual radio's congestion model.
- **Scenes panel** — create/launch/delete scenes, exclusive-mode toggle, starter scenes included.
- **Engine Settings card** — driver-mode hot-swap, LAN remote toggle, auto-reconnect, stagger/watchdog cadences, `autoCalibrateOnConnect`, API **token field** (persisted in localStorage, sent on REST + WebSocket), **Security posture** readout button, and config export/import/reset.
- **Engine Log drawer** — the full audit stream, live.

Serve it with the Rust daemon: `POLYBLUE_UI_DIR=$PWD/ui3d ./rust/target/release/polyblue` → http://localhost:4720

### PolyBlue Studio UI (`packages/ui/`)

The full React 19 + Vite + Tailwind 4 workspace UI with light/dark themes, a glass sidebar, and five workspaces. Deep-dive: **[docs/SECTIONS.md](docs/SECTIONS.md)**.

1. **Devices Hub** — parallel multi-connect manager: multi-select + floating action dock, staggered HCI pipeline with per-device progress (`Queued → Paging → Auth → Codec → Sync`), rock-steady card ordering, KPI strip (simultaneous links, phase delta, radio throughput), and filters (`All / Connected / Audio / HID & BLE / Favorites`) with name/MAC/vendor/codec search.
2. **Zero-Drift Sync Studio** — 60fps interpolated phase-alignment oscilloscope (each output a wave lane against the Master Clock Reticle), a Web Audio **Calibration Lab** (Sync Click / Synth Groove / custom MP3-WAV-OGG audition, 60–200 BPM, Sync Lock A/B bypass), per-device latency pipeline breakdown with ±1/±5 ms nudges, channel splitter matrix, master bus + linked proportional gain, and per-device 3-band EQ.
3. **Spatial RF Proximity Radar** — smooth 60fps sweep radar with RSSI-derived distance rings (1.5 m / 4 m / 8 m / 14 m), emerald audio / violet HID-BLE beams, click-to-inspect nodes, and per-device RSSI/jitter sparklines.
4. **Scenes** — starter presets plus a custom builder (routing, accent color, volumes, codecs, EQ, offsets) with exclusive/additive launch.
5. **Device Inspector Drawer** — custom display names, live codec switcher (siblings re-plan instantly), quality tiers, proximity auto-watchdog rules, and the BLE GATT service/characteristic explorer.
6. **Settings** — native stack & tooling probe (`bluetoothctl`, `pactl`, `pw-cli`, `powershell`, `blueutil`, `system_profiler`), live driver-backend switcher, HCI stagger tuning, LAN Companion Remote URLs, and portable JSON profile export/import.

**Command Palette** — `Ctrl`/`⌘ + K` opens quick actions (arrow keys + Enter, `Esc` closes). **Keyboard shortcuts:** `1–5` switch workspaces, `Esc` closes palette/inspector.

**Web Bluetooth** — in Chromium browsers, pair *real* BLE devices straight from the UI in addition to host-OS devices.

### Desktop App (`packages/desktop/`, Electron)

- Single-instance lock, **system tray** with quick actions (Open / Auto-Align / Quit), sandboxed renderer (`contextIsolation`, no `nodeIntegration`) with a minimal preload bridge.
- **Daemon supervision** — the shell launches and auto-restarts the bundled daemon, so the desktop app is a one-click entry point with no terminal.
- Runs the built Studio UI; packaged installers bundle daemon + UI as extra resources.

### CLI (`polyblue`)

Scriptable terminal control over the same API — shipped in both Rust (`rust/`) and TypeScript (`packages/cli/`):

```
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
polyblue group run <group-id>          Launch all devices in a scene simultaneously
polyblue doctor                        Display OS stack diagnostics & LAN remote URLs
```

Examples:

```bash
polyblue scan 10
polyblue connect 7C:96:D2:4A:1B:88 40:98:AD:9E:33:12 58:FC:C6:81:F0:2A
polyblue sync align
polyblue sync offset 7C:96:D2:4A:1B:88 -4
polyblue group run grp-party-stereo --exclusive
polyblue drift
polyblue audit 50
polyblue info
polyblue doctor
```

The CLI talks to `POLYBLUE_URL` (default `http://127.0.0.1:4720`) and sends `POLYBLUE_TOKEN` when the daemon requires a token. Exit codes are script-friendly (non-zero on HTTP errors and partial multi-connect failures).

### LAN Companion Remote

Enable **LAN Companion Remote** in Settings and open `http://<your-lan-ip>:4720` from any phone, tablet, or second computer on the same Wi-Fi — exact URLs are listed automatically in **System → LAN Companion Remote** and in `polyblue doctor` output. Prefer localhost-only? Bind with `POLYBLUE_HOST=127.0.0.1`.

---

## Download & Run (Quick Start)

> There are no prebuilt release binaries yet — PolyBlue is built from source (takes ~1–2 minutes). Pick the **single-binary Rust daemon** for the fastest path, or the full **TypeScript stack** for development / Windows / macOS native drivers.

### Prerequisites

- **Node.js 20+** and **npm 10+** — required for the TypeScript stack, Studio UI build, and Electron app.
- **Rust 1.74+** (via [rustup](https://rustup.rs)) — only for building the single-binary Rust daemon; it has **zero external crates**, so the build is fully offline once the toolchain is installed.
- **Platform tools (native drivers):** Linux — BlueZ + PipeWire/PulseAudio (see [Platform Setup](#platform-specific-native-setup)); Windows/macOS — built-in OS stacks (TypeScript daemon).

### 1. Download the project

- **Git (recommended):**
  ```bash
  git clone https://github.com/Gost-co/PolyBlue.git
  cd PolyBlue
  ```
- **ZIP archive:** visit [github.com/Gost-co/PolyBlue](https://github.com/Gost-co/PolyBlue), select **Code → Download ZIP**, extract, and open a terminal in the extracted folder (`PolyBlue-main`).

### 2. Run it — choose one

#### Option A · Single-binary Rust daemon (recommended, fastest)

Dependency-free Rust binary with identical REST/WebSocket behaviour, plus the 1.2 sync intelligence, metrics, and security hardening:

```bash
# Build the daemon + CLI (std-only, no crates to download)
cargo build --release --manifest-path rust/Cargo.toml

# Serve the PolyBlue 3D Command Center (no UI build step needed)
POLYBLUE_UI_DIR=$PWD/ui3d ./rust/target/release/polyblue
# → open http://localhost:4720

# …or serve the React Studio UI (build it first: npm install && npm run build)
./rust/target/release/polyblue
# → open http://localhost:4720

# CLI against the running daemon
./rust/target/release/polyblue status
./rust/target/release/polyblue sync optimize
./rust/target/release/polyblue security
```

Running with no arguments starts the daemon (flags: `--host`, `--port`). On a machine without Bluetooth hardware it boots into the Virtual Radio Lab with simulated devices.

#### Option B · TypeScript stack (full platform drivers + Studio UI)

```bash
npm install        # install all workspaces
npm run build      # builds shared, daemon, CLI, and the Studio UI
npm start          # daemon on :4720 → open http://localhost:4720
```

Developer mode (live-reload UI on :5173, API proxied to the daemon):

```bash
npm run dev        # daemon + Vite UI together → open http://localhost:5173
```

Stop with **Ctrl+C**. The TypeScript daemon remains the reference implementation (native Windows/macOS drivers included).

#### Option C · Desktop app (Electron)

```bash
npm run build
npm install -w @polyblue/desktop electron --no-save
npm run desktop    # launches the tray app + supervised daemon
```

Standalone installers (`packages/desktop/package.json`):

- **Windows:** `npm --workspace=@polyblue/desktop run package:win` (NSIS & Portable `.exe`)
- **Linux:** `npm --workspace=@polyblue/desktop run package:linux` (`.AppImage` & `.deb`)
- **macOS:** `npm --workspace=@polyblue/desktop run package:mac` (`.dmg`)

### Platform-Specific Native Setup

<details>
<summary><strong>Linux (Ubuntu, Debian, Fedora, Arch — BlueZ + PipeWire / PulseAudio)</strong></summary>

1. Install BlueZ and PipeWire/PulseAudio utilities:
   ```bash
   # Ubuntu / Debian
   sudo apt update && sudo apt install -y bluez pipewire-pulse pulseaudio-utils

   # Arch Linux
   sudo pacman -S bluez bluez-utils pipewire-pulse

   # Fedora
   sudo dnf install -y bluez pipewire-pulseaudio
   ```
2. Enable the Bluetooth daemon:
   ```bash
   sudo systemctl enable --now bluetooth
   ```
3. Build and start PolyBlue (Rust daemon or `npm start`):
   ```bash
   ./scripts/install.sh
   npm start
   ```
4. *(Optional)* Run the standalone PipeWire/PulseAudio combined Bluetooth sink helper directly:
   ```bash
   ./scripts/linux-pipewire-sync.sh
   ```

</details>

<details>
<summary><strong>Windows 10 &amp; Windows 11 (WinRT Bluetooth + WASAPI Bridge)</strong></summary>

1. Ensure Bluetooth 4.2+ / 5.x is enabled in Windows Settings.
2. Run the PowerShell installer, then start the TypeScript stack:
   ```powershell
   .\scripts\install.ps1
   npm start
   ```
3. Open `http://localhost:4720`. PolyBlue automatically detects your Windows Bluetooth adapter and coordinates audio endpoints via `scripts/windows-wasapi-bridge.ps1`.

</details>

<details>
<summary><strong>macOS (Apple Silicon &amp; Intel — CoreBluetooth + CoreAudio Aggregate Device)</strong></summary>

1. Install `blueutil` and Xcode Command Line Tools (for the Swift CoreAudio Aggregate Device helper):
   ```bash
   brew install blueutil
   xcode-select --install
   ```
2. Build and launch PolyPolyBlue:
   ```bash
   ./scripts/install.sh
   npm start
   ```
3. PolyBlue automatically provisions a drift-compensated **PolyBlue Multi-Output** CoreAudio Aggregate Device whenever 2+ Bluetooth audio outputs are connected.

</details>

<details>
<summary><strong>Refreshing the 3D UI's vendored Three.js</strong></summary>

The 3D UI ships Three.js 0.188 (MIT) under `ui3d/vendor/` — `three.module.js`, its sibling `three.core.js`, and `addons/controls/OrbitControls.js`. After `npm install` inside `ui3d/`, refresh the vendored files with:

```bash
cd ui3d && npm install && npm run vendor
```

</details>

---

## Configuration

### Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `POLYBLUE_HOST` | `0.0.0.0` | Network interface to bind (`127.0.0.1` for localhost-only mode) |
| `POLYBLUE_PORT` | `4720` | HTTP REST + WebSocket daemon port |
| `POLYBLUE_UI_DIR` | `packages/ui/dist` | Static UI directory served by the daemon (point at `ui3d` for the 3D UI) |
| `POLYBLUE_DATA_DIR` | `~/.config/polyblue` | Persistent directory for scenes, latency trims, EQ, and device prefs (`state.json`) |
| `POLYBLUE_API_TOKEN` | _(unset)_ | When set, `/api/*` (except `GET /api/health`) and `/ws` upgrades require this token (`X-PolyBlue-Token` header, `Authorization: Bearer`, or `?token=` for WebSocket) |
| `POLYBLUE_TOKEN` | _(unset)_ | API token sent by the `polyblue` CLI |
| `POLYBLUE_ALLOWED_HOSTS` | _(loopback/private only)_ | Extra comma-separated Host names accepted on API/WS traffic (DNS-rebinding defense) |
| `POLYBLUE_URL` | `http://127.0.0.1:4720` | Target daemon endpoint used by the `polyblue` CLI |
| `POLYBLUE_UI_URL` | `http://127.0.0.1:4720` | Custom Studio UI URL for the Electron desktop wrapper |

### Daemon Settings (persisted)

| Setting | Values | Description |
| :--- | :--- | :--- |
| `driverMode` | `auto` · `linux` · `windows` · `macos` · `virtual` | Active backend; `auto` detects your OS (falls back to virtual) |
| `lanRemoteEnabled` | bool | Accept connections from LAN devices (LAN Companion Remote) |
| `staggerPagingMs` | 40–600 | Spacing between parallel HCI connection attempts |
| `watchdogIntervalMs` | 1000–30000 | Telemetry refresh cadence |
| `autoReconnectOnStartup` | bool | Reconnect previously connected devices on boot |
| `autoCalibrateOnConnect` | bool (default off) | Calibrate true latency once per newly connected output |
| `autoSafetyBuffer` | bool (default off) | Self-governing safety-buffer governor under group stress |
| `sync.enabled` / `autoAlign` / `driftCorrection` | bool | Zero-Drift Sync Engine toggles |
| `sync.safetyBufferMs` | 0–80 | Master-target headroom beyond the slowest output |
| `sync.masterVolume` / `linkedVolume` | 0–100 / bool | Master bus gain, proportional or independent |

---

## CLI and API Reference

### REST Endpoints (`http://localhost:4720/api`)

| Method | Endpoint | Description |
| :--- | :--- | :--- |
| `GET` | `/api/health` | Liveness check, active driver, active link count, sync lock state, uptime (token-exempt) |
| `GET` | `/api/state` | Full `PolyBlueSnapshot` (adapter, devices, sync incl. confidence, groups, settings, diagnostics) |
| `POST` | `/api/adapter/power` | Toggle host Bluetooth radio (`{ "powered": true }`) |
| `POST` | `/api/scan/start` | Start Classic + BLE discovery (`{ "durationMs": 8000 }`) |
| `POST` | `/api/scan/stop` | Stop active Bluetooth discovery |
| `POST` | `/api/devices` | Create a manual virtual device (`{ "name": "…", "category": "speaker" }`, virtual driver) |
| `POST` | `/api/devices/connect-multi` | Connect multiple devices in parallel (`{ "deviceIds": [...] }`) |
| `POST` | `/api/devices/disconnect-multi` | Disconnect multiple devices (`{ "deviceIds": [...] }`) |
| `POST` | `/api/devices/external` | Register a live browser-paired Web Bluetooth device |
| `PATCH` | `/api/devices/:id` | Update volume, mute, solo, L/R routing, codec, quality tier, EQ, offset, alias, favorite, or proximity rule |
| `POST` | `/api/devices/:id/pair` | Pair and trust a Bluetooth device |
| `POST` | `/api/devices/:id/calibrate` | Measure and store true pipeline latency (`audio.measuredLatencyMs`) |
| `DELETE` | `/api/devices/:id` | Unpair / forget a device and remove saved preferences |
| `POST` | `/api/sync/auto-align` | Clear drift accumulators and phase-lock all outputs to `0.0 ms` |
| `GET` | `/api/sync/analysis` | Bottleneck device, leave-one-out target, latency shares, suggested safety, per-link grades |
| `GET` | `/api/sync/stability` | Rolling per-tick stability analytics: phase/jitter/loss/confidence distributions and trend |
| `GET` | `/api/sync/drift` | Per-device Kalman drift report: skew vs reference, compensated drift, 10-min prediction, calibration freshness (Rust daemon) |
| `POST` | `/api/sync/optimize` | Self-tune: calibrate uncalibrated outputs, adopt suggested safety buffer, re-align |
| `PATCH` | `/api/sync` | Toggle sync lock, Kalman drift correction, jitter buffer, linked master volume, safety buffer |
| `POST` | `/api/lab/interference` | Drive the virtual RF lab (`{ "level": 0.0–1.0 }`) |
| `POST` | `/api/groups` | Create a multi-device Scene |
| `POST` | `/api/groups/:id/activate` | Launch all devices in a Scene (`{ "exclusive": true }`) |
| `DELETE` | `/api/groups/:id` | Delete a saved Scene |
| `PATCH` | `/api/settings` | Update driver backend, LAN remote, stagger/watchdog cadences, auto-calibrate/governor |
| `GET` | `/api/config/export` | Export all scenes, calibrations, EQ curves, and device preferences as JSON |
| `POST` | `/api/config/import` | Import a saved PolyBlue JSON profile |
| `GET` | `/api/metrics` | JSON request counters, bytes, errors, WS subscribers, route latency, auth/rate-limit counters (Rust daemon) |
| `GET` | `/metrics` | Prometheus text exposition for requests, errors, auth/rate limits, uptime, latency, WS subscribers, audit count (Rust daemon) |
| `GET` | `/api/security` | Security posture: token auth, LAN remote, allowed hosts, counters, audit count, recommendations |
| `GET` | `/api/audit?limit=` | Security audit trail: bounded ring (256) of auth failures, lockouts, Host/CSRF/LAN rejects (Rust daemon) |
| `GET` | `/api/capabilities` | Version, driver, feature flags, enforced limits, endpoint inventory (Rust daemon) |

### WebSocket Stream (`ws://localhost:4720/ws`)

Pushes typed real-time events: `snapshot`, `device:updated`, `device:removed`, `sync:updated`, `adapter:updated`, `groups:updated`, and `log`. A 30 s ping/pong heartbeat reaps dead clients. With token auth enabled, present the token in the `Authorization`/`X-PolyBlue-Token` header at upgrade or as `?token=`.

---

## About the Architecture

<div align="center">
  <img src="docs/assets/architecture-flow.svg" alt="PolyBlue 3-Layer System Architecture showing Control Surfaces, Core Engine Daemon, and Cross-Platform OS Drivers" width="100%" />
</div>

```
┌──────────────────────── Control Surfaces ────────────────────────┐
│  PolyBlue 3D UI (ui3d, Three.js)      PolyBlue Studio (React)   │
│  Electron Desktop (tray)              CLI / LAN Phone Remote    │
└───────────────────────────────┬──────────────────────────────────┘
                                │  REST + WebSocket (:4720)
┌───────────────────────────────▼──────────────────────────────────┐
│  PolyBlue Engine Daemon                                          │
│  HTTP API + WS Event Bus · HCI Connection Queue · Zero-Drift     │
│  Sync Engine (Kalman + Governor + Optimizer) · JSON State Store  │
└───────────────────────────────┬──────────────────────────────────┘
                                │
┌───────────────────────────────▼──────────────────────────────────┐
│  Drivers: Linux (BlueZ+PipeWire) · Windows (WinRT+WASAPI) ·      │
│           macOS (CoreAudio) · Virtual RF Piconet + Web BLE       │
└──────────────────────────────────────────────────────────────────┘
```

<details>
<summary><strong>View Interactive Mermaid Topology Diagram</strong></summary>

```mermaid
flowchart TB
    subgraph Clients["Control Surfaces"]
        UI3D["PolyBlue 3D UI<br/>Three.js Command Center"]
        UI["PolyBlue Studio UI<br/>React 19 + Vite + Web Audio Lab"]
        ELEC["Desktop App<br/>Electron + System Tray"]
        CLI["CLI Client<br/>polyblue status / connect / sync"]
        LAN["Phone / Tablet Remote<br/>Wi-Fi LAN Browser"]
    end

    subgraph Daemon["PolyBlue Core Daemon (TypeScript + Rust)"]
        API["REST API + WebSocket Event Bus (:4720)"]
        QUEUE["Parallel Multi-Link Queue<br/>Staggered HCI Paging + Watchdog"]
        SYNC["Zero-Drift Sync Engine<br/>Delay Solver + Kalman Drift Filter"]
        STORE["Debounced Local Store<br/>~/.config/polyblue · JSON Export"]
    end

    subgraph Drivers["Cross-Platform Native Backends"]
        LIN["Linux Driver<br/>BlueZ + PipeWire / PulseAudio<br/>module-combine-sink + latency offset"]
        WIN["Windows Driver<br/>WinRT Bluetooth + PnP Radio<br/>WASAPI Multi-Endpoint Bridge"]
        MAC["macOS Driver<br/>CoreBluetooth / blueutil<br/>CoreAudio Aggregate Drift Lock"]
        VIRT["Virtual Radio Lab + Web BLE<br/>BT 5.4 RF Simulator &amp; Browser GATT"]
    end

    UI3D & UI & ELEC & CLI & LAN <--> API
    API <--> QUEUE & SYNC & STORE
    QUEUE & SYNC --> LIN & WIN & MAC & VIRT
```

</details>

### Two Daemons, One Contract

PolyBlue ships two byte-compatible daemon implementations behind the same REST/WebSocket API:

- **TypeScript daemon** (`packages/`) — the reference implementation: Express + WebSocket, all platform drivers, used by the Electron app.
- **Rust daemon** (`rust/`) — a **std-only, zero-dependency single binary** (no crates.io downloads) with the same wire behaviour, plus the 1.2 sync intelligence, metrics/security endpoints, strong-ETag static serving with cached gzip variants, and a bounded thread pool (measured ~165k → ~258k req/s on the fast health path in loopback A/B testing).

### Performance & 60fps Fluidity Engineering

- **Zero-Latency Optimistic Sliders** — dragging volume/EQ/trim updates local UI state (and recalculates sync plans locally) on the same frame, while coalescing outgoing PATCH payloads (~55 ms) and guarding against out-of-order WebSocket echo.
- **Uninterrupted 60fps Canvases** — the phase oscilloscope, RF radar, and 3D scene run persistent `requestAnimationFrame` loops decoupled from framework re-renders, with exponential smoothing (`lerp`) so motion never stutters or resets.
- **Non-Blocking Persistence** — debounced atomic writes (160 ms coalescing, guaranteed flush on shutdown) keep the event loop responsive under burst updates.
- **Resilient Real-Time Sync** — capped exponential-backoff WebSocket reconnection, restoring on tab focus or network recovery.
- **Light Static Serving (Rust)** — mtime-validated in-memory asset cache, strong SHA-256 ETags with 304 revalidation, and cached gzip variants for assets ≥ 4 KiB (the 675 KB Three.js bundle drops to ~135 KB on the wire, −80%).

### Repository Structure

```text
polyblue/
├── rust/                 # Single-binary Rust daemon + CLI (std-only, zero crates)
│   ├── src/              #   json · domain (codecs/tiers/Kalman) · store · drivers · engine · server · cli
│   └── Cargo.toml        #   release: opt-3, LTO, codegen-units 1, stripped
├── ui3d/                 # PolyBlue 3D Command Center — HTML/CSS/vanilla-JS + vendored Three.js (no build step)
│   ├── js/               #   api.js · scene3d.js · ui.js · main.js
│   └── vendor/           #   three.module.js · three.core.js · addons/controls/OrbitControls.js
├── packages/
│   ├── shared/           # @polyblue/shared — Types, Bluetooth SIG GATT registry, codec DB, Kalman & sync math
│   ├── daemon/           # @polyblue/daemon — Express + WebSocket engine, HCI queue, Linux/Win/macOS/Virtual drivers
│   ├── cli/              # @polyblue/cli    — Scriptable terminal client (`polyblue`)
│   ├── ui/               # @polyblue/ui     — React 19 + Vite + Tailwind studio UI, 60fps oscilloscope, radar, Web Audio & Web BLE
│   └── desktop/          # @polyblue/desktop — Electron cross-platform wrapper with tray quick-connect menu
├── scripts/
│   ├── linux-pipewire-sync.sh     # PipeWire / PulseAudio multi-Bluetooth combined sink helper
│   ├── windows-wasapi-bridge.ps1  # Windows WASAPI multi-endpoint audio bridge
│   ├── macos-coreaudio-sync.swift # macOS CoreAudio Multi-Output Aggregate Device helper
│   ├── install.sh                 # Linux / macOS quick installer
│   └── install.ps1                # Windows PowerShell quick installer
├── docs/
│   ├── SECTIONS.md       # In-depth guide to every Studio section, control, and workflow
│   └── assets/           # Hero/feature/architecture graphics + UI screenshots
└── .github/workflows/    # Multi-OS CI matrix (Ubuntu, Windows, macOS)
```

---

## Security & Privacy

- **100% Local Execution** — PolyBlue runs entirely on your own machine (`localhost` or your private LAN). No analytics, no telemetry beacons, no account sign-ins, and no external API calls. The only outbound traffic is your browser asking *you* for the page.
- **Strict Input & Hardware Safety** — All native Bluetooth shell arguments validate hardware MAC addresses (`isValidMacAddress`), escape audio card identifiers, and sanitize numeric API/CLI inputs against `NaN` or out-of-range values before touching OS drivers. Request bodies are capped (413 over 1 MB), headers capped at 64, and malformed JSON can never crash the daemon.
- **Optional API Token Auth + Rotation** — Set `POLYBLUE_API_TOKEN` and every `/api/*` route (except the `GET /api/health` probe) plus WebSocket upgrades require the token (`X-PolyBlue-Token` header, `Authorization: Bearer`, or `?token=` for WebSocket). During credential migration, set `POLYBLUE_API_TOKEN_PREVIOUS` to accept the old token temporarily; previous-token use is audit-logged and `/api/security` reports rotation state. Remove the previous token when clients have moved. Rejected attempts are counted (`authFailures` in `/api/metrics`) and audit-logged; the CLI reads `POLYBLUE_TOKEN`.
- **CSRF & DNS-Rebinding Guards** — Cross-origin “simple request” mutations from untrusted Origins are rejected server-side (a forged form post can't produce the required custom header / JSON content-type / valid token). API/WS traffic only accepts loopback/private/`POLYBLUE_ALLOWED_HOSTS` Host names, defeating rebinding attacks from malicious websites.
- **Per-IP Rate Limiting (non-loopback)** — API/WS clients from non-loopback addresses are limited to 600 requests/minute (→ 429); 10 authentication failures within a minute trigger a 120 s lockout (→ 403). Loopback clients are exempt. Counters surface in `/api/metrics` (`rateLimitedRequests`) and `/api/security` (`blockedIps`).
- **Content-Security-Policy** — HTML responses carry a strict CSP whose `script-src` allowlist is generated per page from SHA-256 hashes of that page's own inline scripts — no `'unsafe-inline'` scripts for either UI. Plus `X-Frame-Options: DENY`, a restrictive `Permissions-Policy`, `nosniff`, and `no-referrer`.
- **Static Path Safety** — Static serving canonicalizes paths so symlinks can never escape the UI root; strong SHA-256 ETags with `If-None-Match` → 304 keep caching honest.
- **Security Posture Endpoint** — `GET /api/security` (or `polyblue security`, or the 3D UI's Security posture button) reports token-auth/LAN-remote state, allowed hosts, counters, and actionable recommendations.
- **Hardened Electron Wrapper** — Context isolation is enabled (`contextIsolation: true`, `nodeIntegration: false`) with a minimal read-only preload bridge (`window.polyblueDesktop`).
- **Responsible Disclosure** — See [SECURITY.md](SECURITY.md) for vulnerability reporting guidelines.

> [!TIP]
> **Exposing PolyBlue on your LAN?** Set `POLYBLUE_API_TOKEN` to a long random value, paste it into each client's token field (3D UI settings / `POLYBLUE_TOKEN` for CLI), and run `polyblue security` to confirm your posture. The rate limiter and Host allowlist protect you even before someone guesses right.

---

## Verification & Testing

```bash
npm run typecheck   # Strict TypeScript checks across all packages (builds @polyblue/shared first)
npm test            # TypeScript unit tests (sync math, Kalman drift, NaN guards, RF budget) + daemon API & WS tests
npm run build       # Production compilation for shared, daemon, CLI, and Vite UI bundles

cargo test --release --manifest-path rust/Cargo.toml   # Rust unit tests (46: JSON, codecs/tiers/Kalman, store, drivers, engine incl. drift/governor, server security/audit)
```

CI runs the multi-OS matrix (Ubuntu / Windows / macOS) on every push — see the badge at the top.

---

## Troubleshooting

<details>
<summary><strong>“Address already in use” / port 4720 is taken</strong></summary>

Another PolyBlue daemon (or an orphaned process) is already bound to the port. Either use the running instance (`polyblue status`), stop the other process, or start on a different port: `POLYBLUE_PORT=4721 ./polyblue daemon` (CLI: `POLYBLUE_URL=http://127.0.0.1:4721 polyblue status`).

</details>

<details>
<summary><strong>Linux: Devices connect, but only one plays audio</strong></summary>

Verify PipeWire-Pulse or PulseAudio is running (`pactl info`) and check that `polyblue_multi_output` is selected as the default sink (`pactl get-default-sink`). You can also re-initialize the combined sink manually via `./scripts/linux-pipewire-sync.sh`.

</details>

<details>
<summary><strong>Audio crackles when running 3+ LDAC headphones at once</strong></summary>

`LDAC` at 990 kbps consumes roughly 48% of a Bluetooth Classic EDR piconet's airtime per stream. Open the Device Inspector for one or more headsets and drop their **Transfer Quality** tier (or switch codec to `AAC`, `aptX Adaptive`, or `LC3`) until **Piconet Load** drops below 80%.

</details>

<details>
<summary><strong>No Bluetooth devices appear</strong></summary>

On machines without a radio (VMs, CI, containers), PolyBlue boots into the **Virtual Radio Lab** with simulated devices — that's expected. With real hardware: confirm the adapter is powered (Settings → power toggle, or `polyblue doctor`), ensure `bluetoothd` is running on Linux, and that devices are discoverable (pairing mode).

</details>

<details>
<summary><strong>Web Bluetooth (“Web BLE”) button does not appear</strong></summary>

The Web Bluetooth API is supported in Chromium-based browsers (Chrome, Edge, Brave, Opera) over `localhost` or HTTPS. Standard host-OS Bluetooth drivers still work in every browser (Firefox, Safari, Chrome, Edge) via the local PolyBlue daemon.

</details>

<details>
<summary><strong>Everything returns 401 Unauthorized</strong></summary>

The daemon has `POLYBLUE_API_TOKEN` set and your client didn't send it. Send `Authorization: Bearer <token>` (or `X-PolyBlue-Token`), set `POLYBLUE_TOKEN` for the CLI, or paste it into the 3D UI's token field. `GET /api/health` stays open for liveness probes. After 10 failed attempts from a non-loopback IP you'll be locked out for 120 s (403) — wait it out.

</details>

<details>
<summary><strong>3D UI stuck on the “Establishing Piconet Uplink…” splash</strong></summary>

Hard-refresh the page (Ctrl/Cmd+Shift+R). If it persists, a vendored Three.js file is missing — re-vendor with `cd ui3d && npm run vendor` (this copies `three.module.js`, `three.core.js`, and `OrbitControls.js`) or check the browser console for the failed module URL.

</details>

<details>
<summary><strong>I want to reset everything</strong></summary>

Stop the daemon and delete the state file (`~/.config/polyblue/state.json`, or `$POLYBLUE_DATA_DIR/state.json`), then restart — PolyBlue recreates defaults and re-seeds the virtual lab. Config export/import (Settings) lets you back up and restore profiles instead.

</details>

---

## FAQ

<details>
<summary><strong>Can I connect two or more Bluetooth headphones to Windows 11, Linux, or macOS at the same time?</strong></summary>

Yes. PolyBlue coordinates parallel multi-device connections via native OS Bluetooth stacks (WinRT on Windows, BlueZ on Linux, CoreBluetooth on macOS) and routes synchronized audio simultaneously across all connected Bluetooth outputs.

</details>

<details>
<summary><strong>Why is there an echo or delay when playing audio on two Bluetooth speakers at once?</strong></summary>

Different Bluetooth headphones and speakers use different codecs and internal DSP buffers (for example, `LC3` averages ~22 ms while `SBC` averages ~186 ms and `LDAC` ~196 ms). Without compensation, the faster device plays noticeably earlier. PolyBlue automatically delays faster streams to match the slowest active link plus a configurable safety jitter buffer, locking every output to `0.0 ms` phase delta.

</details>

<details>
<summary><strong>Can I pair two Bluetooth speakers from different brands as a Left / Right stereo pair?</strong></summary>

Yes. Connect both speakers simultaneously, assign one to **Left (L)** and the other to **Right (R)** in the Sync Studio (or 3D inspector), and click **Auto-Align All**. Save the layout as a one-click **Scene** to re-launch anytime.

</details>

<details>
<summary><strong>How many Bluetooth devices can connect simultaneously on one adapter?</strong></summary>

Bluetooth Classic (BR/EDR) piconets support up to **7 active simultaneous links** per host controller, while Bluetooth Low Energy (BLE) and LE Audio (BT 5.2–5.4) allow additional concurrent links. PolyBlue's Piconet Load monitor tracks total bitrate and RF airtime automatically so you can balance quality and link count.

</details>

<details>
<summary><strong>How does PolyBlue prevent long-term audio drift during 2-hour movies?</strong></summary>

Even identically calibrated Bluetooth headphones gradually drift apart because each device's internal quartz clock oscillates at a slightly different rate (±10–40 ppm). PolyBlue's built-in 2-state **Kalman Clock-Drift Estimator** continuously tracks and cancels crystal skew so audio stays locked from start to finish.

</details>

<details>
<summary><strong>Which UI should I use — 3D, Studio, Desktop, or CLI?</strong></summary>

All four drive the same daemon. Use the **3D Command Center** for a visual, spatial view of your piconet; the **Studio UI** for deep per-device control (oscilloscope, GATT explorer, calibration lab); the **Desktop app** for a tray-resident, one-click experience; and the **CLI** for scripting and automation. You can even mix them — changes broadcast live to every connected surface.

</details>

---

## Roadmap

- [ ] Native Bluetooth LE Audio Auracast Broadcast Isochronous Stream (BIS) transmitter support
- [ ] Microphone-assisted acoustic room impulse auto-calibration (`getUserMedia` peak-to-peak delay detection)
- [ ] System-wide per-application audio routing (route browser to Speaker A, game to Headset B)
- [ ] Prebuilt release binaries + Homebrew formula, AUR package, Winget manifest, and Flatpak distribution

---

## Contributing & Community

- Contributions of platform driver improvements, codec latency profiles, UI enhancements, and bug reports are welcome — read [CONTRIBUTING.md](CONTRIBUTING.md) to get started.
- Please follow our [Code of Conduct](CODE_OF_CONDUCT.md).
- See [CHANGELOG.md](CHANGELOG.md) for release notes and version history, and [docs/SECTIONS.md](docs/SECTIONS.md) for the in-depth Studio guide.

---

## License

Released under the [MIT License](LICENSE). Copyright © 2026 Gost-co and contributors.

<div align="center">
  <br />
  <strong>PolyBlue</strong> — <em>Zero-Drift Simultaneous Multi-Device Bluetooth for Everyone.</em>
  <br />
  <sub>If PolyBlue helps you run multi-device Bluetooth audio without delay, consider starring the repository to help others find it.</sub>
</div>
