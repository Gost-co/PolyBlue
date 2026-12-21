# Changelog

All notable changes to PolyBlue are documented in this file.

## [Unreleased]

## [1.4.0] - 2026-12-21

### Added
- Added zero-downtime **API token rotation** with `POLYBLUE_API_TOKEN_PREVIOUS`: both current and previous tokens are accepted during migration, previous-token usage is throttled into the audit trail, and `/api/security` plus `/api/capabilities` surface rotation state and guidance.
- Added a **persistent JSON-lines security audit log** (`<data-dir>/audit.log`, rotated at approximately 1 MiB) alongside the bounded in-memory audit ring. Persistence is best-effort and does not block request handling on I/O failures.
- Added Prometheus text exposition at **`GET /metrics`** with request/error/auth/rate-limit counters, uptime, route latency, websocket subscriber count, and retained audit-event gauge. It uses the same Host, rate-limit, and API-token gates as the API.

### Changed
- Precomputed static-page CSP hashes when assets enter the cache instead of recalculating them for each request, and raised cached gzip compression to level 9 for smaller static transfers.
- Refined the 3D command center with layered aurora ambience, glass depth, keyboard affordance for the command palette, tactile interaction states, and reduced-motion/accessibility polish.
- Refined the Studio visual system with deeper ambient light, telemetry typography, accent-elevated KPI cards, and tactile range controls.
- Polished the Electron Studio window with a larger canvas, Windows acrylic backdrop, smoother first-show transition, application identity, and unthrottled background telemetry rendering.

### Security
- Preserved the existing CSRF behavior in open-auth mode: an absent API token cannot be treated as CSRF proof; only a configured, valid current or rotation token satisfies that guard.

## [1.3.0] - 2026-12-21

### Added
- Added **predictive drift intelligence** to the Rust daemon: a per-device drift report (`GET /api/sync/drift`, CLI `polyblue drift`, 3D UI drift readout + inspector rows) exposing Kalman skew (ppm), skew vs the group reference clock, drift already compensated, and a 10-minute drift prediction per output; sync analysis gained `referenceSkewPpm`, `worstPredictedDriftMs`, and `predictedTargetLatencyMs` (master target + 10-minute worst-case drift headroom).
- Added **calibration freshness tracking**: every measured latency now carries a `measuredAtMs` timestamp (persisted), sync analysis reports `calibrated` / `calibrationAgeSec` / `calibrationStale` per device (stale after 30 minutes; legacy pre-1.3 calibrations count as stale until refreshed once), and the sync optimizer now recalibrates stale devices in addition to never-calibrated ones — still idempotent for fresh calibrations.
- Made the **auto safety-buffer governor predictive**: a rising stress trend over recent stability samples counts as a stressed tick before the 3.0 threshold trips (stress > 2.0 and trending up), so the buffer starts growing ahead of audible drift. Existing threshold/decay behaviour is unchanged.
- Added a **security audit trail** to the Rust daemon: every rejected authentication, Host/CSRF block, rate-limit/lockout rejection, and LAN-gate reject is recorded in a bounded 256-event ring buffer exposed read-only at `GET /api/audit?limit=` (CLI `polyblue audit`), with the retained count surfaced as `auditEvents` in `/api/security`.
- Added **capabilities discovery** (`GET /api/capabilities`, CLI `polyblue info`): daemon version, active driver, feature flags (including whether token auth is on), enforced limits, and the endpoint inventory — so UIs and scripts can adapt without probing.
- Added **`X-Request-Id: pb-<n>`** response headers (monotonic per-process sequence) to every Rust-daemon response for traceable debugging.
- Added a **Ctrl/Cmd+K command palette** to the PolyBlue 3D UI: fuzzy-filtered actions for align/optimize/scan, favorites connect, disconnect-all-audio, scene launches, all sync/settings toggles (with live ON/OFF state), camera views, security posture, and drift refresh — keyboard navigable (↑↓/Enter/Esc) and clickable. The 3D UI also gained a **sync-confidence sparkline**, a live **clock-drift readout** under the sparklines, per-device drift/prediction/calibration-age inspector rows, and a **PWA manifest** with theme color.

### Fixed
- Vendored the missing `three.core.js` sibling required by Three.js 0.188's `three.module.js` (and added it to the `ui3d` `vendor` refresh script): the PolyBlue 3D UI previously hung forever on its “Establishing Piconet Uplink…” splash because the SPA fallback served HTML for the missing module. The 3D UI now boots fully.
- Fixed a React hooks-order crash in the Studio UI (`App.tsx`): `updateDevice` was called after the loading-screen early return, so the app crashed with “Rendered more hooks than during the previous render” as soon as the first snapshot arrived. The callback now sits above the early return.
- Rewrote `README.md` as the complete project guide: real UI screenshots, download/build/run instructions for every surface (Rust daemon, TypeScript stack, Electron, CLI), and a feature-by-feature reference.

## [1.2.0] - 2026-12-21

### Added
- Added premium Rust-daemon hardening: a strict **Content-Security-Policy** on HTML documents whose `script-src` allowlist is generated per page from SHA-256 hashes of its inline scripts (works for both the 3D UI importmap and the React build's boot/JSON-LD scripts, no `'unsafe-inline'` scripts); per-IP **rate limiting** for non-loopback API/WebSocket clients (600 requests/minute → 429, and 10 authentication failures within a minute → 120 s lockout → 403) with a `rateLimitedRequests` counter in `/api/metrics`; and a **`GET /api/security`** posture endpoint (also `polyblue security` and a “Security posture” button in the 3D UI) reporting token-auth/LAN-remote state, allowed hosts, auth-failure and rate-limit counters, blocked IPs, uptime, and actionable recommendations.
- Added opt-in API token authentication for the Rust daemon and CLI: with `POLYBLUE_API_TOKEN` set, `/api/*` (except the health probe) and WebSocket upgrades require the token (`X-PolyBlue-Token` / `Authorization: Bearer` / `?token=`), rejected attempts are counted in `/api/metrics` (`authFailures`, `tokenAuthEnabled`) and audit-logged (throttled), and the 3D UI gained a token field (localStorage, sent on REST + WS) while the CLI reads `POLYBLUE_TOKEN`.
- Added self-governing sync intelligence: a live **sync confidence score** (`sync.syncConfidence`/`syncHealth`, A–D) in every snapshot penalizing residual phase error, jitter, packet loss and lab interference; rolling **stability analytics** (`GET /api/sync/stability`, CLI `polyblue sync stability`) with per-tick samples (180-deep) and mean/p95/max stats plus phase-error trend; and an opt-in **auto safety-buffer governor** (`autoSafetyBuffer` setting, 3D UI toggle) that raises the safety buffer under sustained group stress and decays it back toward lean values during calm stretches.
- Added a one-click sync optimizer (`POST /api/sync/optimize`, 3D UI “Optimize Sync”, CLI `polyblue sync optimize`): calibrates every connected-but-uncalibrated audio device, adopts the suggested safety buffer while the group drifts, and re-aligns to the master clock — reporting each action and before/after analysis (idempotent when already optimal). Sync analysis now also scores every link (A–D grade from RSSI/jitter/packet loss), and the CLI gained `polyblue sync analysis` and `polyblue metrics`.
- Added daemon observability: `GET /api/metrics` exposes process-lifetime request counters (total/API/static, response bytes, 4xx/5xx, live WebSocket subscribers) alongside driver/uptime health.
- Added sync-group analysis (`GET /api/sync/analysis`): identifies the bottleneck device driving the master target, computes the leave-one-out target without it, per-device latency shares, and a safety-buffer suggestion while drifting. The 3D sync card shows the same bottleneck insight inline. Also added an `autoCalibrateOnConnect` engine setting: when enabled, freshly connected audio devices are latency-calibrated automatically (once, only if uncalibrated); both ship with toggles in the 3D Engine Settings card.
- Added an RF interference lab and per-device latency calibration to the Rust engine: `POST /api/lab/interference {level}` drives the virtual driver's simulated RF congestion (RSSI drag, jitter and packet-loss growth), and a closed-loop RF protection policy watches average packet loss — sustained loss above ~2.5% caps automatic codec quality tiers one notch at a time (max→high→standard), and a clean link raises them back, logging every transition. `POST /api/devices/:id/calibrate` measures a device's true pipeline latency via the driver and stores it as `audio.measuredLatencyMs` (persisted in device prefs, 5–500 ms), overriding the nominal codec spec latency in sync planning until the codec changes. The current level is exposed as `diagnostics.labInterference` in `/api/state`.
- Added manual device creation (`POST /api/devices {name, category}`) on the virtual driver: creates a new audio-capable device (SBC/AAC, generated MAC, battery + telemetry history) that immediately participates in connect/sync/calibration. The PolyBlue 3D UI gained an RF Lab card (interference slider with quiet/mild/busy/hostile state), an Engine Settings card (driver mode hot-swap, LAN remote, auto-reconnect, stagger/watchdog cadences, config export/import/reset), device-name search filtering, a phase-error sparkline under Auto-Align, an add-device form, and a “Measure true latency” calibration control in the inspector.
- Added **PolyBlue 3D** (`ui3d/`): a hand-written HTML/CSS/vanilla-JS + Three.js command-center UI with no build step. A glowing master-clock core anchors orbiting device nodes (radar angle + estimated distance), connected audio streams draw latency beams with travelling packets coloured by live phase error, and every control (connect/disconnect, volume/offset/codec/EQ/routing, proximity automation, sync settings, scenes, scan/power) drives the same daemon REST/WebSocket contract. Serve it with `POLYBLUE_UI_DIR=ui3d`; Three.js 0.188 is vendored under `ui3d/vendor/`.
- Added a complete single-binary Rust port of the daemon and CLI under `rust/` (std-only, zero external crates): byte-compatible REST + WebSocket API on `:4720`, virtual/native (BlueZ+PipeWire, WinRT/WASAPI, CoreAudio) drivers, the same zero-drift sync engine and persistence, and the `polyblue` CLI commands. The React UI build is served as static assets by the Rust binary (`POLYBLUE_UI_DIR` overridable). The TypeScript implementation remains in `packages/` as the reference implementation.
- Added `docs/SECTIONS.md`, an in-depth guide to every Studio section, its controls, state flow, persistence model, and recommended workflows.
- Linked the new Studio section guide from the README "About Every Studio Section" overview.
- Redesigned the desktop app shell: dark-first premium Studio chrome (glass sidebar with brand, quick scenes, RF load meter and engine stream; slim toolbar with live sync pill), gradient Devices hero/KPIs, skeleton tab loading, keyboard shortcuts `1–5`, and proper empty states across Devices, Scenes, and Sync workspaces.
- Rewrote the Electron desktop shell: single-instance lock, real tray icon with menu (Open / Auto-Align / Quit), daemon supervision with automatic restart, navigation guards, sandboxed renderer, and a packaged layout that bundles the daemon (single-file esbuild build) plus the built UI as extra resources so packaged Windows/macOS/Linux builds actually launch.
- Added generated app/tray icons under `packages/desktop/assets/` and wired them into electron-builder.
- Added daemon HTTP hardening tests and an atomic-write persistence test (22 tests total, up from 17).

### Changed
- Upgraded static validators to strong **SHA-256 ETags** (with a `-gz` variant suffix for gzip responses) and proper weak-comparison `If-None-Match` → 304 handling, in addition to the existing `If-Modified-Since` support.
- Hardened the Rust daemon's browser-facing surface: server-side CSRF rejection for forgeable cross-origin mutations (custom-header/JSON/token proof required), a Host allowlist for API/WebSocket traffic (loopback/private/`POLYBLUE_ALLOWED_HOSTS`) against DNS rebinding, canonicalized static-path serving so symlinks can't escape the UI root, a tighter 64-header request cap, and `X-Frame-Options: DENY` + restrictive `Permissions-Policy` response headers. Default (token-less) behavior and all wire formats are otherwise unchanged.
- Extended `/api/metrics` with route-handler latency (avg/max ms over all routed requests) so slowdowns are visible without external tooling.
- Made static asset serving much lighter: compressible assets ≥4 KiB (JS/CSS/HTML/JSON/SVG) negotiate a cached gzip variant (`Content-Encoding: gzip`, generated once per file with the system gzip), cutting the vendored Three.js bundle from 675 KB to ~135 KB (−80%) on the wire for gzip-capable clients; identity serving and `Last-Modified` revalidation are unchanged.
- Sped up snapshot serialization further: JSON string escaping now slice-copies unescaped runs instead of pushing char-by-char (~+40% sequential `/api/state` throughput, wire format identical).
- Made `/api/health` much cheaper in the Rust daemon: it no longer builds a full adapter-info object (including the piconet-budget computation) per request — drivers now expose a direct `active_links()` count and the health path reads the driver mode string. Same-method pipelined A/B on loopback: ~165k → ~258k req/s (+56%), response payload unchanged.
- Made the Linux native driver cheaper under the telemetry watchdog: `bluetoothctl info` output is now cached per device with a 1.2 s TTL, so fast watchdog ticks no longer respawn a process per device per tick (stale data is at most ~1.2 s old, well inside the watchdog cadence).
- Made sync more accurate and audio transfer higher quality in the Rust engine (33 unit tests): per-codec quality tiers (SBC bitpool 51/63/75, LDAC SQ/HQ/MQ 330/660/990, LC3 192/256/320, AAC bitpool, aptX Adaptive legs) with an `auto` policy that upgrades fidelity only when it fits the group's existing latency budget — so quality rises at zero sync cost (e.g. SBC 328→482 kbps alongside an LDAC bottleneck). Explicit `qualityMode` PATCH (auto/standard/high/max) is persisted per device; the Linux driver applies tiers best-effort via PipeWire bluez5 properties, the virtual driver models tier bitrate/jitter exactly, and piconet load accounting is tier-aware. Phase accuracy over time: the Kalman estimator now gates measurement outliers (innovation-based R inflation), and each tick integrates per-device skew error against the group reference clock, folding the accumulated drift into applied delays (drift correction), so outputs stay locked between plan recomputes instead of only at plan time; auto-align resets the integral. Efficiency: snapshot broadcasts are now serialized once via the clone-free string path (no JSON tree clone per emit), and saved-prefs application clones only the `devicePrefs` subtree (was the whole persisted state per tick). Also fixed the PolyBlue 3D inspector sending nested `{audio:{…}}` PATCH bodies — the daemon contract is flat keys, so volume/codec/EQ/offset controls were silently ignored; the 3D inspector now patches flat and grew a Transfer Quality selector.
- Made the Rust daemon significantly faster: buffered `read_until` header parsing (was byte-at-a-time), a bounded HTTP thread pool with backpressure (WebSocket upgrades hand off to dedicated threads), 16 KB buffered reader/writer, an mtime-validated in-memory static-asset cache (zero-copy responses), clone-free snapshot serialization (`Engine::snapshot_string` streams devices under the lock; `health_fast()` avoids building a snapshot for `/api/health`), and subtree-only settings lookups (was a full persisted-state deep clone per request). Measured pipelined throughput on loopback: `/api/health` 7.7k → ~190k req/s, `/api/state` 4.9k → ~10.5k req/s; sequential-client latency roughly halved across endpoints. Wire format is byte-identical (verified structurally against the previous build).
- Replaced the fragile monochrome CSS override layer (attribute selectors forcing every accent/status colour to grey) with a semantic design-token system (`--pb-*` variables, proper light/dark themes, accent-filled sliders, themed focus rings and scrollbars). Status colours (locked/drift/error) are now distinguishable again.
- Code-split the UI: Sync Studio, RF Radar, Scenes, and Settings load lazily per tab, and React/icons ship as separate vendor chunks instead of one 375 kB bundle.
- Canvas oscilloscope and radar now cache their size with `ResizeObserver` instead of calling `getBoundingClientRect()` every animation frame.
- Device hub derives all counts in a single memoized pass and selects connect/disconnect batches via a lookup map instead of repeated `find()` scans.
- Daemon applies linked master-volume and scene member updates in parallel instead of sequentially awaiting each native driver call; Linux telemetry inspects devices concurrently instead of one `bluetoothctl` process at a time.

### Fixed
- Fixed the Electron tray being invisible (`nativeImage.createEmpty()`), the embedded daemon being spawned through the Electron binary without `ELECTRON_RUN_AS_NODE` (which launched a second app instead of the daemon), and the packaged daemon path that could never resolve.
- Fixed the theme flash-of-wrong-colour: `index.html` hard-coded `class="dark"` while the app defaulted to light. An inline boot script now applies the saved theme (dark by default) before first paint.
- Fixed Settings toggle rows double-toggling: a `<label>` wrapping a `<button role="switch">` forwarded two clicks per press on the row text.
- Fixed URL route params being decoded twice, corrupting ids containing `%` and throwing `URIError`.
- Fixed state persistence truncating `state.json` on crash: writes are now atomic (temp file + rename), so a power loss can no longer wipe all saved prefs/scenes.
- Fixed scene/group IDs colliding when created within the same millisecond (random suffix added).
- Fixed the Command Palette hiding devices beyond the first 10 actions until searched for.
- Fixed the Inspector alias field being reset by telemetry ticks while typing, and a leaked timer on unmount.
- Fixed Web Audio calibration one-shot oscillators/filters never being disconnected.
- Hardened the daemon HTTP server: CORS restricted to same-host/loopback/private-LAN origins (was wide open), `nosniff`/`Referrer-Policy` headers, `Cache-Control: no-store` on the API, correct 404 mapping for unknown devices, WebSocket ping/pong heartbeat with dead-client reaping, and client termination on shutdown.
- Fixed the CLI exiting `0` on unknown commands and on partial multi-connect failures; both now exit non-zero so scripts/CI can detect them.

### Fixed
- Fixed a fresh-clone failure where `npm run typecheck` and `npm test` could not resolve `@polyblue/shared` because the shared package was never built first; both scripts now build `@polyblue/shared` before checking/testing.
- Fixed Auto-Align wiping every device's manual fine-trim offset; it now clears only the Kalman drift estimators and relocks phase around the existing acoustic calibration.
- Hardened profile import and scene creation: malformed scenes, null members, unknown codecs, invalid routing values, and out-of-range numbers are now sanitized instead of reaching the UI and crashing render loops.
- Typed the Settings, Sync Studio, Device Grid, and Inspector patch callbacks against the real `DaemonSettings`, `SyncConfig`, and `DevicePatch` contracts instead of `Record<string, unknown>`.
- Fixed export/import error reporting in Settings so a rejected profile shows the daemon error instead of always claiming invalid JSON.
- Aligned the Settings slider ranges with the daemon's accepted clamps (`staggerPagingMs` `40–600 ms`, `watchdogIntervalMs` `1–30 s`) so imported values no longer leave the slider thumb out of sync with its label.
- Fixed the invalid `scale-115` Tailwind utility on scene accent swatches (`scale-110`).
- Clamped the Command Palette highlight when a live snapshot shrinks the filtered action list.
- Corrected the README CI badge and clone URL to point at `Gost-co/PolyBlue` instead of the old `DevForge` repository.

## [1.1.0] - 2026-11-24

### Changed
- Rebranded project to **PolyBlue** (`@polyblue/*`, `polyblue` CLI, `POLYBLUE_*` environment variables, `polyblue_multi_output` Linux sink, and `PolyBlue Multi-Output` macOS aggregate device).
- Upgraded `README.md` with custom architecture, timeline, and studio vector graphics plus codec latency documentation.

### Fixed
- Fixed linked master volume persistence across telemetry refreshes and recovery when scaling up from `0%`.
- Fixed race condition where periodic telemetry polling overwrote in-flight parallel multi-connect handshake progress.
- Fixed custom device alias reset when saving an empty display name.
- Implemented bidirectional proximity watchdog (auto-connect in range + auto-disconnect out of range with manual-disconnect cooldown).
- Fixed Virtual Radio discovery timer cleanup on `stopScan`, radio power-off, and shutdown, and fixed lookup for non-MAC Web Bluetooth device IDs.
- Fixed first-beat audio initialization in Web Audio Sync Calibration Lab and added smooth BPM updates and file decode error handling.
- Hardened Linux PipeWire/PulseAudio port latency regex escaping, stale combine-sink cleanup, and single-pass `pactl list cards` lookup.
- Added strict finite-number input validation across REST API endpoints, sync math, and CLI offset commands.

## [1.0.0] - 2026-11-24

### Added
- Simultaneous multi-device Bluetooth connection engine with staggered HCI paging queue and parallel state machine.
- Zero-drift audio sync engine with automatic codec latency profiling, Kalman clock-drift estimation, and per-device millisecond delay compensation.
- Cross-platform native driver architecture for Linux (BlueZ + PipeWire/PulseAudio), Windows (WinRT + WASAPI), macOS (CoreBluetooth + CoreAudio Multi-Output), and Virtual Radio simulation lab.
- Interactive Sync Studio with live multi-channel phase oscilloscope, per-device L/R/Stereo/Mono/Sub channel routing, 3-band parametric EQ, and Web Audio acoustic calibration lab.
- Spatial RF proximity radar with live RSSI distance estimation, piconet topology graph, and signal/jitter telemetry sparklines.
- Device Groups (Scenes) for one-click parallel multi-device launch with saved volume, routing, EQ, and delay offsets.
- BLE GATT service inspector with live browser Web Bluetooth (`navigator.bluetooth`) direct pairing support.
- Command-line interface (`polyblue`) and Electron cross-platform desktop wrapper with tray quick-connect menu.
