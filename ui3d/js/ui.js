// PolyBlue 3D — DOM panels: top bar, sync card, scenes, device list,
// inspector, engine log and toasts. All controls call the same REST
// contract as the React UI; slider PATCHes are debounced and remote
// telemetry never clobbers a control the user is currently touching.
import { PolyBlueClient, getApiToken, setApiToken } from "./api.js";

const $ = (id) => document.getElementById(id);
const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const fmt1 = (n) => (typeof n === "number" && isFinite(n) ? String(Math.round(n * 10) / 10) : "—");
const fmtInt = (n) => (typeof n === "number" && isFinite(n) ? String(Math.round(n)) : "—");
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

const EQ_PRESETS = {
  flat: "Flat", bass_boost: "Bass Boost", vocal: "Vocal", studio: "Studio", night: "Night", custom: "Custom",
};
const ROUTINGS = ["stereo", "left", "right", "mono", "subwoofer"];
const ACCENTS = { cyan: "#22d3ee", emerald: "#34d399", violet: "#a78bfa", amber: "#fbbf24", rose: "#fb7185" };

function sliderFill(el) {
  const min = parseFloat(el.min), max = parseFloat(el.max), v = parseFloat(el.value);
  const pct = max > min ? ((v - min) / (max - min)) * 100 : 0;
  el.style.setProperty("--fill", `${pct}%`);
}

function debounce(fn, ms) {
  let t = null;
  return (...args) => {
    clearTimeout(t);
    t = setTimeout(() => fn(...args), ms);
  };
}

export class UIPanels {
  constructor(client, scene) {
    this.client = client;
    this.scene = scene;
    this.selectedId = null;
    this.checked = new Set();
    this.inspRefs = null;
    this.inspDeviceId = null;
    this.deleteArm = null;
    this.sparkHistory = [];
    this.confHistory = [];
    this.driftById = {};
    this.lastDriftFetch = 0;
    this.lastSparkTime = null;
    this.searchQuery = "";
    this.cfgResetArm = false;

    this.bindTopbar();
    this.bindSyncCard();
    this.bindScenes();
    this.bindDevices();
    this.bindLabSettings();
    this.bindAddDevice();
    this.bindChrome();
    this.bindPalette();

    client.on((kind, payload) => {
      if (kind === "log") this.renderLog(payload);
      if (client.state) this.render(client.state);
    });
  }

  // ---------- selection ----------
  select(id, { fly = true } = {}) {
    this.selectedId = id;
    this.scene?.select(id, { fly });
    this.renderInspector(true);
    const state = this.client.state;
    if (state) this.renderDeviceList(state);
  }

  // ---------- toasts ----------
  toast(message, type = "") {
    const box = $("toasts");
    const el = document.createElement("div");
    el.className = `toast ${type}`;
    el.textContent = message;
    box.appendChild(el);
    setTimeout(() => {
      el.classList.add("out");
      setTimeout(() => el.remove(), 350);
    }, 3400);
  }

  async act(promise, okMsg) {
    try {
      const r = await promise;
      if (okMsg) this.toast(typeof okMsg === "function" ? okMsg(r) : okMsg, "ok");
      return r;
    } catch (e) {
      this.toast(e.message || String(e), "error");
      return null;
    }
  }

  // ---------- topbar ----------
  bindTopbar() {
    $("btnPower").addEventListener("click", async () => {
      const a = this.client.state?.adapter;
      if (!a) return;
      const next = !a.powered;
      await this.act(this.client.setPower(next), next ? "Adapter powered on" : "Adapter powered off");
    });
    $("btnScan").addEventListener("click", async () => {
      await this.act(this.client.startScan(8000), "Scanning nearby devices for 8s…");
    });
  }

  // ---------- sync card ----------
  bindSyncCard() {
    const patch = debounce((p) => this.client.patchSync(p).catch((e) => this.toast(e.message, "error")), 180);
    const bindToggle = (id, key) => $(id).addEventListener("change", (e) => patch({ [key]: e.target.checked }));
    bindToggle("setSyncEnabled", "enabled");
    bindToggle("setAutoAlign", "autoAlign");
    bindToggle("setDriftCorrection", "driftCorrection");
    bindToggle("setLinkedVol", "linkedVolume");

    const safety = $("setSafety"), masterVol = $("setMasterVol");
    safety.addEventListener("input", () => {
      $("outSafety").textContent = `${safety.value} ms`;
      sliderFill(safety);
      patch({ safetyBufferMs: parseFloat(safety.value) });
    });
    masterVol.addEventListener("input", () => {
      $("outMasterVol").textContent = `${masterVol.value}%`;
      sliderFill(masterVol);
      patch({ masterVolume: parseFloat(masterVol.value) });
    });
    $("btnAlign").addEventListener("click", async () => {
      const s = await this.act(this.client.autoAlign(), (r) => `Aligned — target ${fmt1(r.masterTargetLatencyMs)} ms, Δ ${fmt1(r.maxPhaseErrorMs)} ms`);
      if (s) this.toast("All outputs phase-locked to 0.0 ms", "ok");
    });
    $("btnOptimize").addEventListener("click", async () => {
      await this.act(this.client.optimizeSync(), (r) => {
        const actions = r.actions || [];
        const after = r.analysisAfter || {};
        if (!actions.length) {
          return `Already optimal — target ${fmt1(after.masterTargetLatencyMs)} ms, Δ ${fmt1(after.maxPhaseErrorMs)} ms`;
        }
        return `Optimized (${actions.join(" · ")}) — target ${fmt1(after.masterTargetLatencyMs)} ms, Δ ${fmt1(after.maxPhaseErrorMs)} ms`;
      });
    });
  }

  // ---------- scenes ----------
  bindScenes() {
    $("btnCreateScene").addEventListener("click", async () => {
      const name = $("sceneName").value.trim();
      const state = this.client.state;
      const members = [...this.checked]
        .map((id) => state?.devices.find((d) => d.id === id))
        .filter(Boolean)
        .map((d) => ({
          deviceId: d.id,
          volume: d.audio?.supportsAudio ? d.audio.volume ?? 80 : 80,
          routing: d.audio?.routing ?? "stereo",
          manualOffsetMs: d.audio?.manualOffsetMs ?? 0,
          ...(d.audio?.supportsAudio ? { codec: d.audio.codec } : {}),
        }));
      if (!name) return this.toast("Name the scene first", "error");
      if (members.length === 0) return this.toast("Check at least one device to include in the scene", "error");
      const accent = Object.keys(ACCENTS)[(state?.groups?.length || 0) % 5];
      const r = await this.act(this.client.createGroup({
        name, accent, description: `${members.length} device${members.length === 1 ? "" : "s"} · saved from PolyBlue 3D`, members,
      }), "Scene saved");
      if (r) $("sceneName").value = "";
    });
    $("sceneList").addEventListener("click", async (e) => {
      const btn = e.target.closest("button[data-act]");
      if (!btn) return;
      const { act, id } = btn.dataset;
      if (act === "activate") {
        const exclusive = $("sceneExclusive").checked;
        await this.act(this.client.activateGroup(id, exclusive), "Scene launching — paging all members…");
      } else if (act === "delete") {
        if (this.deleteArm !== id) {
          this.deleteArm = id;
          btn.textContent = "Sure?";
          btn.classList.add("armed");
          setTimeout(() => { this.deleteArm = null; this.renderScenes(this.client.state); }, 2600);
          return;
        }
        this.deleteArm = null;
        await this.act(this.client.deleteGroup(id), "Scene deleted");
      }
    });
  }

  // ---------- devices ----------
  bindDevices() {
    const list = $("deviceList");
    list.addEventListener("click", (e) => {
      const row = e.target.closest(".device-row");
      if (!row) return;
      const id = row.dataset.id;
      const btn = e.target.closest("button[data-act]");
      if (e.target.classList.contains("check")) {
        e.target.checked ? this.checked.add(id) : this.checked.delete(id);
        return;
      }
      if (btn) {
        e.stopPropagation();
        const dev = this.client.state?.devices.find((d) => d.id === id);
        if (!dev) return;
        if (btn.dataset.act === "toggle") {
          dev.connected
            ? this.client.disconnectMany([id]).then(() => this.toast(`Disconnected ${dev.name}`)).catch((err) => this.toast(err.message, "error"))
            : this.connectWithReport([id]);
        } else if (btn.dataset.act === "fav") {
          this.client.patchDevice(id, { favorite: !dev.favorite }).catch((err) => this.toast(err.message, "error"));
        }
        return;
      }
      this.select(id);
    });

    $("btnBulkConnect").addEventListener("click", () => {
      const ids = this.bulkIds();
      if (ids.length) this.connectWithReport(ids);
    });
    $("btnBulkDisconnect").addEventListener("click", async () => {
      const ids = this.bulkIds();
      if (!ids.length) return;
      await this.act(this.client.disconnectMany(ids), `Disconnected ${ids.length} device${ids.length === 1 ? "" : "s"}`);
    });
    $("btnBulkStar").addEventListener("click", async () => {
      const ids = this.bulkIds();
      if (!ids.length) return;
      for (const id of ids) {
        const dev = this.client.state.devices.find((d) => d.id === id);
        if (dev) await this.client.patchDevice(id, { favorite: !dev.favorite }).catch(() => {});
      }
      this.toast("Favorites updated");
    });

    $("inspClose").addEventListener("click", () => this.select(null));

    $("deviceSearch").addEventListener("input", (e) => {
      this.searchQuery = e.target.value.trim().toLowerCase();
      if (this.client.state) this.renderDeviceList(this.client.state);
    });
  }

  // ---------- lab + engine settings ----------
  bindLabSettings() {
    const patchSettings = debounce(
      (p) => this.client.patchSettings(p).catch((e) => this.toast(e.message, "error")),
      200
    );
    const interf = $("setInterference");
    const sendInterf = debounce(
      (level) => this.client.setInterference(level).catch((e) => this.toast(e.message, "error")),
      150
    );
    interf.addEventListener("pointerdown", () => { interf.dataset.dragging = "1"; });
    interf.addEventListener("pointerup", () => { delete interf.dataset.dragging; });
    interf.addEventListener("input", () => {
      sliderFill(interf);
      $("outInterf").textContent = `${interf.value}%`;
      sendInterf(parseFloat(interf.value) / 100);
    });

    $("setDriverMode").addEventListener("change", (e) =>
      this.act(this.client.patchSettings({ driverMode: e.target.value }),
        (r) => `Driver mode → ${r.driverMode} (hot-swapped)`));
    $("setLanRemote").addEventListener("change", (e) => patchSettings({ lanRemoteEnabled: e.target.checked }));
    $("setAutoReconnect").addEventListener("change", (e) => patchSettings({ autoReconnectOnStartup: e.target.checked }));
    $("setAutoCalibrate").addEventListener("change", (e) => patchSettings({ autoCalibrateOnConnect: e.target.checked }));
    $("setAutoSafety").addEventListener("change", (e) => patchSettings({ autoSafetyBuffer: e.target.checked }));

    const tokenInput = $("setApiToken");
    if (tokenInput) tokenInput.value = getApiToken();
    $("btnSecurity")?.addEventListener("click", () => this.showSecurityPosture());
    $("btnSaveToken")?.addEventListener("click", () => {
      setApiToken(tokenInput?.value.trim() || "");
      this.toast("API token saved — reloading…", "ok");
      setTimeout(() => location.reload(), 400);
    });

    const bindRange = (el, outId, fmt, key) => {
      el.addEventListener("pointerdown", () => { el.dataset.dragging = "1"; });
      el.addEventListener("pointerup", () => { delete el.dataset.dragging; });
      el.addEventListener("input", () => {
        sliderFill(el);
        $(outId).textContent = fmt(parseFloat(el.value));
        patchSettings({ [key]: parseFloat(el.value) });
      });
    };
    bindRange($("setStagger"), "outStagger", (v) => `${fmtInt(v)} ms`, "staggerPagingMs");
    bindRange($("setWatchdog"), "outWatchdog", (v) => `${fmt1(v / 1000)} s`, "watchdogIntervalMs");

    $("btnExportCfg").addEventListener("click", async () => {
      const cfg = await this.act(this.client.exportConfig());
      if (!cfg) return;
      const blob = new Blob([JSON.stringify(cfg, null, 2)], { type: "application/json" });
      const url = URL.createObjectURL(blob);
      const a = document.createElement("a");
      a.href = url;
      a.download = "polyblue-config.json";
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 1000);
      this.toast("Configuration exported", "ok");
    });

    $("cfgImportFile").addEventListener("change", async (e) => {
      const file = e.target.files?.[0];
      e.target.value = "";
      if (!file) return;
      let cfg;
      try { cfg = JSON.parse(await file.text()); }
      catch { return this.toast("That file is not valid JSON", "error"); }
      await this.act(this.client.importConfig(cfg), "Configuration imported");
    });

    $("btnResetCfg").addEventListener("click", async () => {
      const btn = $("btnResetCfg");
      if (!this.cfgResetArm) {
        this.cfgResetArm = true;
        btn.textContent = "Sure?";
        btn.classList.add("armed");
        setTimeout(() => { this.cfgResetArm = false; btn.textContent = "Reset"; btn.classList.remove("armed"); }, 3000);
        return;
      }
      this.cfgResetArm = false;
      btn.textContent = "Reset";
      btn.classList.remove("armed");
      await this.act(this.client.resetConfig(), "Factory defaults restored");
    });
  }

  // ---------- manual device creation ----------
  bindAddDevice() {
    const form = $("addDeviceForm");
    $("btnAddDevice").addEventListener("click", () => {
      form.hidden = !form.hidden;
      if (!form.hidden) $("newDeviceName").focus();
    });
    $("newDeviceCancel").addEventListener("click", () => { form.hidden = true; });
    const save = async () => {
      const name = $("newDeviceName").value.trim();
      if (!name) return this.toast("Name the device first", "error");
      let category = $("newDeviceType").value;
      if (category === "buds") category = "earbuds";
      const dev = await this.act(this.client.createDevice({ name, category }),
        (r) => `Created ${r.name} (${r.address})`);
      if (dev) {
        form.hidden = true;
        $("newDeviceName").value = "";
        this.select(dev.id, { fly: false });
      }
    };
    $("newDeviceSave").addEventListener("click", save);
    $("newDeviceName").addEventListener("keydown", (e) => { if (e.key === "Enter") save(); });
  }

  bulkIds() {
    if (this.checked.size) return [...this.checked];
    if (this.selectedId) return [this.selectedId];
    this.toast("Check devices first (or click one to select it)", "error");
    return [];
  }

  async connectWithReport(ids) {
    const r = await this.act(this.client.connectMany(ids));
    if (!r) return;
    if (r.connected?.length) this.toast(`Connected: ${r.connected.join(", ")}`, "ok");
    if (r.failed?.length) this.toast(`Failed: ${r.failed.map((f) => `${f.id} — ${f.error}`).join(" · ")}`, "error");
  }

  // ---------- chrome ----------
  bindChrome() {
    document.querySelectorAll("#camBar button[data-view]").forEach((b) => {
      b.addEventListener("click", () => {
        document.querySelectorAll("#camBar button[data-view]").forEach((x) => x.classList.remove("active"));
        b.classList.add("active");
        this.scene?.flyView(b.dataset.view);
      });
    });
    $("logToggle").addEventListener("click", () => {
      const list = $("logList");
      list.classList.toggle("collapsed");
      $("logCaret").textContent = list.classList.contains("collapsed") ? "▸" : "▾";
    });
    $("logList").classList.add("collapsed");
    $("logCaret").textContent = "▸";

    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && !e.target.matches("input, select, textarea")) this.select(null);
    });
    if (window.innerWidth <= 900) {
      document.body.classList.add("panel-closed-l", "panel-closed-r");
      $("mobLeft").addEventListener("click", () => {
        document.body.classList.toggle("panel-closed-l");
        document.body.classList.toggle("panel-closed-r", false);
      });
      $("mobRight").addEventListener("click", () => {
        document.body.classList.toggle("panel-closed-r");
        document.body.classList.toggle("panel-closed-l", false);
      });
    }
  }

  renderLog(log) {
    const list = $("logList");
    const line = document.createElement("div");
    line.className = "log-line";
    line.dataset.level = log.level || "info";
    const time = new Date(log.timestamp || Date.now()).toLocaleTimeString([], { hour12: false });
    line.innerHTML = `<span class="lt">${time}</span>${esc(log.message)}`;
    list.appendChild(line);
    while (list.children.length > 60) list.firstChild.remove();
    list.scrollTop = list.scrollHeight;
    if (list.classList.contains("collapsed") && (log.level === "error" || log.level === "warn")) {
      $("logToggle").click();
    }
  }

  // ---------- master render ----------
  render(state) {
    this.renderHeader(state);
    this.renderSync(state);
    this.renderSpark(state);
    this.renderScenes(state);
    this.renderDeviceList(state);
    this.renderSettings(state);
    this.renderLab(state);
    this.renderInspector(false);
  }

  renderHeader(state) {
    const a = state.adapter || {};
    $("adapterSub").textContent = `${a.name || "PolyBlue"} · ${a.address || ""}`;
    $("adapterSub").title = a.audioBackend || "";
    $("driverBadge").textContent = (a.driver || "—").toUpperCase();
    $("linksStat").textContent = `${a.activeLinks ?? 0}/${a.maxSimultaneousLinks ?? 0}`;
    const load = a.piconetLoadPct ?? 0;
    $("loadStat").textContent = `${fmtInt(load)}%`;
    const fill = $("loadFill");
    fill.style.width = `${clamp(load, 0, 100)}%`;
    fill.className = load >= 85 ? "hot" : load >= 70 ? "warn" : "";

    const s = state.sync || {};
    $("syncTargetStat").textContent = `${fmt1(s.masterTargetLatencyMs)} ms`;
    const pill = $("syncPill");
    if (!s.enabled) { pill.dataset.state = "off"; $("syncPillText").textContent = "SYNC OFF"; }
    else if (s.syncLocked) { pill.dataset.state = "locked"; $("syncPillText").textContent = "LOCKED"; }
    else { pill.dataset.state = "drift"; $("syncPillText").textContent = `DRIFT Δ${fmt1(s.maxPhaseErrorMs)}ms`; }

    const power = $("btnPower");
    power.textContent = a.powered ? "⏻ On" : "⏻ Off";
    power.classList.toggle("armed", !a.powered);
    const scan = $("btnScan");
    scan.disabled = !!a.discovering;
    scan.textContent = a.discovering ? "◎ Scanning…" : "◎ Scan";
  }

  touchSlider(el, value, outEl, fmt) {
    if (document.activeElement === el || el.dataset.dragging) return;
    el.value = value;
    sliderFill(el);
    if (outEl) outEl.textContent = fmt(value);
  }

  renderSync(state) {
    const s = state.sync || {};
    $("syncTarget").textContent = `${fmt1(s.masterTargetLatencyMs)} ms`;
    $("syncErr").textContent = `${fmt1(s.maxPhaseErrorMs)} ms`;
    $("syncCal").textContent = s.calibratedAt ? new Date(s.calibratedAt).toLocaleTimeString([], { hour12: false }) : "never";
    const chip = $("syncErrChip");
    chip.textContent = `Δ ${fmt1(s.maxPhaseErrorMs)} ms`;
    chip.className = `chip ${s.syncLocked ? "locked" : "drift"}`;

    const analysisEl = $("syncAnalysis");
    if (analysisEl) {
      const act = (state.devices || []).filter((d) => d.connected && d.audio?.supportsAudio);
      const baseOf = (d) => Math.max(5, (d.audio.intrinsicLatencyMs || 0) + (d.audio.manualOffsetMs || 0));
      if (act.length) {
        const sorted = [...act].sort((a, b) => baseOf(b) - baseOf(a));
        const b = sorted[0];
        const rest = sorted[1] ? baseOf(sorted[1]) : 0;
        const safety = s.safetyBufferMs ?? 12;
        const conf = typeof s.syncConfidence === "number" && isFinite(s.syncConfidence)
          ? ` Sync confidence ${fmt1(s.syncConfidence)} (${s.syncHealth || "?" }).`
          : "";
        analysisEl.textContent = `Bottleneck: ${b.displayName || b.name} (${b.audio.codec}) at ${fmt1(baseOf(b))} ms sets the ${fmt1(s.masterTargetLatencyMs)} ms target — without it the group would lock at ~${fmt1(rest + (s.enabled ? safety : 0))} ms.${conf}`;
      } else {
        analysisEl.textContent = "Connect an audio output to see which device drives the master target.";
      }
    }

    const setToggle = (id, v) => { const el = $(id); if (document.activeElement !== el) el.checked = !!v; };
    setToggle("setSyncEnabled", s.enabled);
    setToggle("setAutoAlign", s.autoAlign);
    setToggle("setDriftCorrection", s.driftCorrection);
    setToggle("setLinkedVol", s.linkedVolume);

    this.touchSlider($("setSafety"), s.safetyBufferMs ?? 12, $("outSafety"), (v) => `${fmtInt(v)} ms`);
    this.touchSlider($("setMasterVol"), s.masterVolume ?? 82, $("outMasterVol"), (v) => `${fmtInt(v)}%`);
  }

  renderSettings(state) {
    const s = state.settings || {};
    const mode = $("setDriverMode");
    if (document.activeElement !== mode && s.driverMode) mode.value = s.driverMode;
    const setCheck = (id, v) => { const el = $(id); if (document.activeElement !== el) el.checked = !!v; };
    setCheck("setLanRemote", s.lanRemoteEnabled);
    setCheck("setAutoReconnect", s.autoReconnectOnStartup);
    setCheck("setAutoCalibrate", s.autoCalibrateOnConnect);
    setCheck("setAutoSafety", s.autoSafetyBuffer);
    this.touchSlider($("setStagger"), s.staggerPagingMs ?? 140, $("outStagger"), (v) => `${fmtInt(v)} ms`);
    this.touchSlider($("setWatchdog"), s.watchdogIntervalMs ?? 2200, $("outWatchdog"), (v) => `${fmt1(v / 1000)} s`);
  }

  renderLab(state) {
    const raw = state.diagnostics?.labInterference;
    const level = clamp(typeof raw === "number" && isFinite(raw) ? raw : 0, 0, 1);
    this.touchSlider($("setInterference"), Math.round(level * 100), $("outInterf"), (v) => `${fmtInt(v)}%`);
    const chip = $("labChip");
    chip.textContent = level === 0 ? "quiet" : level < 0.35 ? "mild" : level < 0.7 ? "busy" : "hostile";
    chip.className = `chip ${level >= 0.7 ? "drift" : level === 0 ? "locked" : ""}`.trim();
  }

  renderSpark(state) {
    if (state.serverTime != null) {
      if (state.serverTime === this.lastSparkTime) return;
      this.lastSparkTime = state.serverTime;
    }
    const v = state.sync?.maxPhaseErrorMs;
    if (typeof v !== "number" || !isFinite(v)) return;
    this.sparkHistory.push(v);
    if (this.sparkHistory.length > 90) this.sparkHistory.shift();
    const cv = $("syncSpark");
    if (!cv) return;
    const ctx = cv.getContext("2d");
    const W = cv.width, H = cv.height;
    ctx.clearRect(0, 0, W, H);
    const data = this.sparkHistory;
    if (data.length < 2) return;
    const max = Math.max(2, ...data) * 1.15;
    const yOf = (p) => H - (p / max) * (H - 8) - 4;
    ctx.strokeStyle = "rgba(56,189,248,0.35)";
    ctx.setLineDash([3, 3]);
    ctx.beginPath();
    ctx.moveTo(0, yOf(1));
    ctx.lineTo(W, yOf(1));
    ctx.stroke();
    ctx.setLineDash([]);
    ctx.strokeStyle = data[data.length - 1] <= 1 ? "#34d399" : "#fbbf24";
    ctx.lineWidth = 1.6;
    ctx.beginPath();
    data.forEach((p, i) => {
      const x = W - (data.length - 1 - i) * (W / 89);
      i === 0 ? ctx.moveTo(x, yOf(p)) : ctx.lineTo(x, yOf(p));
    });
    ctx.stroke();

    // Confidence trend (1.3) — fixed 0–100 scale, dashed grade-B line.
    const conf = state.sync?.syncConfidence;
    if (typeof conf === "number" && isFinite(conf)) {
      this.confHistory.push(conf);
      if (this.confHistory.length > 90) this.confHistory.shift();
      const cc = $("confSpark");
      if (cc) {
        const cctx = cc.getContext("2d");
        const CW = cc.width, CH = cc.height;
        cctx.clearRect(0, 0, CW, CH);
        const cy = (p) => CH - (p / 100) * (CH - 8) - 4;
        cctx.strokeStyle = "rgba(251,191,36,0.35)";
        cctx.setLineDash([3, 3]);
        cctx.beginPath();
        cctx.moveTo(0, cy(70));
        cctx.lineTo(CW, cy(70));
        cctx.stroke();
        cctx.setLineDash([]);
        const last = this.confHistory[this.confHistory.length - 1];
        cctx.strokeStyle = last >= 85 ? "#34d399" : last >= 70 ? "#38bdf8" : last >= 50 ? "#fbbf24" : "#fb7185";
        cctx.lineWidth = 1.6;
        cctx.beginPath();
        this.confHistory.forEach((p, i) => {
          const x = CW - (this.confHistory.length - 1 - i) * (CW / 89);
          i === 0 ? cctx.moveTo(x, cy(p)) : cctx.lineTo(x, cy(p));
        });
        cctx.stroke();
      }
    }

    this.refreshDrift();
  }

  // Drives the drift readout under the sparklines + inspector drift rows.
  // Throttled to one fetch per 5 s (snapshots arrive far more often).
  async refreshDrift(force = false) {
    const now = Date.now();
    if (!force && now - this.lastDriftFetch < 5000) return;
    this.lastDriftFetch = now;
    let report;
    try {
      report = await this.client.drift();
    } catch {
      return;
    }
    if (!report) return;
    this.driftById = {};
    for (const d of report.devices || []) this.driftById[d.id] = d;
    const el = $("driftReadout");
    if (el) {
      const list = (report.devices || []).slice(0, 3)
        .map((d) => `${d.name || d.id} ${fmt1(d.skewVsRefPpm)} ppm`)
        .join(" · ");
      el.textContent = list
        ? `Clock drift: ${list} — worst 10-min prediction ${fmt1(report.worstPredictedDriftMs)} ms`
        : "";
    }
  }

  renderScenes(state) {
    const groups = state.groups || [];
    $("sceneCount").textContent = groups.length;
    const box = $("sceneList");
    if (!groups.length) {
      box.innerHTML = `<div class="empty-note">No scenes yet.<br/>Check a few devices above, name the scene, and hit ＋ Create.</div>`;
      return;
    }
    box.innerHTML = groups.map((g) => {
      const names = (g.members || [])
        .map((m) => esc(state.devices.find((d) => d.id === m.deviceId)?.name || m.deviceId))
        .join(" + ");
      const armed = this.deleteArm === g.id;
      return `<div class="scene-item">
        <div class="scene-top">
          <span class="swatch" style="background:${ACCENTS[g.accent] || ACCENTS.cyan}"></span>
          <strong title="${esc(g.description || "")}">${esc(g.name)}</strong>
          <span class="chip">${g.members?.length || 0} dev</span>
        </div>
        <p>${names}</p>
        <div class="scene-actions">
          <button class="btn btn-primary btn-sm" data-act="activate" data-id="${esc(g.id)}">▶ Launch</button>
          <button class="btn btn-ghost btn-sm ${armed ? "armed" : ""}" data-act="delete" data-id="${esc(g.id)}">${armed ? "Sure?" : "Delete"}</button>
        </div>
      </div>`;
    }).join("");
  }

  renderDeviceList(state) {
    const all = state.devices || [];
    const q = this.searchQuery;
    const devices = q
      ? all.filter((d) => [d.displayName, d.name, d.alias, d.id, d.address, d.vendor, d.category, d.audio?.codec]
          .some((f) => typeof f === "string" && f.toLowerCase().includes(q)))
      : all;
    $("deviceCount").textContent = q ? `${devices.length} of ${all.length}` : `${all.length} found`;
    for (const id of [...this.checked]) {
      if (!devices.some((d) => d.id === id)) this.checked.delete(id);
    }
    if (this.selectedId && !devices.some((d) => d.id === this.selectedId)) {
      this.selectedId = null;
      this.scene?.select(null, { fly: false });
      this.renderInspector(true);
    }
    const box = $("deviceList");
    if (!devices.length) {
      box.innerHTML = q
        ? `<div class="empty-note">No devices match “${esc(q)}”.</div>`
        : `<div class="empty-note">No devices in range.<br/>Hit ◎ Scan to discover nearby Bluetooth devices.</div>`;
      return;
    }
    const prevScroll = box.scrollTop;
    box.innerHTML = devices.map((d) => {
      const status = d.connected ? "connected"
        : (d.phase && d.phase !== "idle" && d.phase !== "disconnected") ? "connecting"
        : d.paired ? "paired" : "nearby";
      const codec = d.audio?.supportsAudio ? d.audio.codec : (d.transport || "").toUpperCase();
      const batt = typeof d.batteryLevel === "number" ? ` · ${fmtInt(d.batteryLevel)}%` : "";
      const sub = `${codec || "—"} · ${fmtInt(d.rssi)} dBm · ${fmt1(d.estimatedDistanceM)} m${batt}${d.audio?.supportsAudio && d.connected ? ` · +${fmt1(d.audio.appliedDelayMs)}ms` : ""}`;
      const sel = d.id === this.selectedId;
      return `<div class="device-row ${sel ? "selected" : ""}" data-id="${esc(d.id)}" role="option" aria-selected="${sel}">
        <input type="checkbox" class="check" data-id="${esc(d.id)}" ${this.checked.has(d.id) ? "checked" : ""} title="Include in bulk / scene" />
        <span class="sdot ${status}"></span>
        <span class="fav ${d.favorite ? "on" : ""}">★</span>
        <div class="meta">
          <div class="name">${esc(d.displayName || d.name || d.id)}</div>
          <div class="sub"><span class="codec">${esc(codec)}</span> · ${fmtInt(d.rssi)} dBm · ${fmt1(d.estimatedDistanceM)} m${batt}</div>
        </div>
        <button class="rowbtn ${d.connected ? "on" : ""}" data-act="toggle" data-id="${esc(d.id)}">${d.connected ? "On air" : "Connect"}</button>
      </div>`;
    }).join("");
    box.scrollTop = prevScroll;
  }

  // ---------- security posture ----------
  async showSecurityPosture() {
    const r = await this.act(this.client.securityPosture());
    const el = $("securityPosture");
    if (r && el) {
      const parts = [
        `Token auth ${r.tokenAuthEnabled ? "ON" : "OFF"}`,
        `LAN remote ${r.lanRemoteEnabled ? "ON" : "OFF"}`,
        `Auth failures ${fmtInt(r.authFailures)}`,
        `Rate-limited ${fmtInt(r.rateLimitedRequests)}`,
        `Blocked IPs ${fmtInt(r.blockedIps)}`,
        `Audit events ${fmtInt(r.auditEvents)}`,
        ...(r.recommendations || []),
      ];
      el.textContent = parts.join(" · ");
    }
  }

  // ---------- command palette (Ctrl/Cmd+K) ----------
  paletteActions() {
    const s = this.client.state || {};
    const sync = s.sync || {};
    const settings = s.settings || {};
    const adapter = s.adapter || {};
    const devices = s.devices || [];
    const isAudio = (d) => d.audio?.supportsAudio;
    const favs = devices.filter((d) => d.favorite && !d.connected && isAudio(d)).map((d) => d.id);
    const connectedAudio = devices.filter((d) => d.connected && isAudio(d)).map((d) => d.id);
    const tgl = (label, on, run) => ({ label: `${label} — ${on ? "ON" : "OFF"}`, run });
    const acts = [
      { label: "Auto-Align All Outputs", hint: "phase-lock to 0.0 ms", run: () => this.act(this.client.autoAlign(), (r) => `Aligned — target ${fmt1(r.masterTargetLatencyMs)} ms, Δ ${fmt1(r.maxPhaseErrorMs)} ms`) },
      { label: "Optimize Sync", hint: "calibrate + safety + align", run: () => this.act(this.client.optimizeSync(), (r) => `Optimized (${(r.actions || []).join(" · ") || "already optimal"})`) },
      adapter.discovering
        ? { label: "Stop Scan", run: () => this.act(this.client.stopScan()) }
        : { label: "Start Scan (8s)", run: () => this.act(this.client.startScan(8000)) },
      { label: `Connect Favorites (${favs.length})`, run: () => (favs.length ? this.act(this.client.connectMany(favs)) : this.toast("No disconnected favorite audio devices", "error")) },
      { label: `Disconnect All Audio (${connectedAudio.length})`, run: () => (connectedAudio.length ? this.act(this.client.disconnectMany(connectedAudio)) : this.toast("No audio devices connected", "error")) },
    ];
    for (const g of s.groups || []) {
      acts.push({ label: `Launch Scene: ${g.name || g.id}`, hint: `${(g.deviceIds || []).length} devices`, run: () => this.act(this.client.activateGroup(g.id, false)) });
      acts.push({ label: `Launch Scene (Exclusive): ${g.name || g.id}`, run: () => this.act(this.client.activateGroup(g.id, true)) });
    }
    acts.push(
      tgl("Sync Engine", sync.enabled, () => this.act(this.client.patchSync({ enabled: !sync.enabled }))),
      tgl("Auto-Align on Connect", sync.autoAlign, () => this.act(this.client.patchSync({ autoAlign: !sync.autoAlign }))),
      tgl("Kalman Drift Correction", sync.driftCorrection, () => this.act(this.client.patchSync({ driftCorrection: !sync.driftCorrection }))),
      tgl("Linked Volume", sync.linkedVolume, () => this.act(this.client.patchSync({ linkedVolume: !sync.linkedVolume }))),
      tgl("Auto-Calibrate on Connect", settings.autoCalibrateOnConnect, () => this.act(this.client.patchSettings({ autoCalibrateOnConnect: !settings.autoCalibrateOnConnect }))),
      tgl("Auto Safety Governor", settings.autoSafetyBuffer, () => this.act(this.client.patchSettings({ autoSafetyBuffer: !settings.autoSafetyBuffer }))),
      tgl("LAN Companion Remote", settings.lanRemoteEnabled, () => this.act(this.client.patchSettings({ lanRemoteEnabled: !settings.lanRemoteEnabled }))),
      { label: "Camera: Orbit View", run: () => this.scene?.flyView("orbit") },
      { label: "Camera: Top View", run: () => this.scene?.flyView("top") },
      { label: "Camera: Core View", run: () => this.scene?.flyView("core") },
      { label: "Camera: Reset View", run: () => this.scene?.flyView("reset") },
      { label: "Show Security Posture", hint: "token, LAN, audit, recommendations", run: () => this.showSecurityPosture() },
      { label: "Refresh Drift Report", hint: "per-device skew + 10-min prediction", run: () => this.refreshDrift(true) },
    );
    return acts;
  }

  bindPalette() {
    this.paletteOpen = false;
    this.paletteItems = [];
    this.paletteIndex = 0;
    const root = $("palette");
    const input = $("paletteInput");
    const list = $("paletteList");
    if (!root || !input || !list) return;
    this.paletteEls = { root, input, list };
    $("btnPalette")?.addEventListener("click", () => this.openPalette());

    document.addEventListener("keydown", (e) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        if (this.paletteOpen) this.closePalette();
        else this.openPalette();
        return;
      }
      if (!this.paletteOpen) return;
      if (e.key === "Escape") {
        e.preventDefault();
        this.closePalette();
      } else if (e.key === "ArrowDown") {
        e.preventDefault();
        this.movePalette(1);
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        this.movePalette(-1);
      } else if (e.key === "Enter") {
        e.preventDefault();
        this.runPalette(this.paletteIndex);
      }
    });
    input.addEventListener("input", () => {
      this.paletteIndex = 0;
      this.renderPaletteList();
    });
    list.addEventListener("click", (e) => {
      const el = e.target.closest("[data-pal-index]");
      if (el) this.runPalette(parseInt(el.dataset.palIndex, 10));
    });
    root.addEventListener("click", (e) => {
      if (e.target === root) this.closePalette();
    });
  }

  openPalette() {
    if (!this.paletteEls) return;
    this.paletteOpen = true;
    this.paletteIndex = 0;
    const { root, input } = this.paletteEls;
    root.hidden = false;
    input.value = "";
    this.renderPaletteList();
    input.focus();
  }

  closePalette() {
    this.paletteOpen = false;
    if (this.paletteEls) this.paletteEls.root.hidden = true;
  }

  filteredPalette() {
    const q = (this.paletteEls?.input.value || "").trim().toLowerCase();
    const all = this.paletteActions();
    if (!q) return all;
    return all.filter((a) => a.label.toLowerCase().includes(q) || (a.hint || "").toLowerCase().includes(q));
  }

  renderPaletteList() {
    const { list } = this.paletteEls;
    this.paletteItems = this.filteredPalette();
    if (this.paletteIndex >= this.paletteItems.length) {
      this.paletteIndex = Math.max(0, this.paletteItems.length - 1);
    }
    list.innerHTML = this.paletteItems.length
      ? this.paletteItems.map((a, i) => `<div class="pal-item ${i === this.paletteIndex ? "active" : ""}" data-pal-index="${i}"><span>${esc(a.label)}</span>${a.hint ? `<small>${esc(a.hint)}</small>` : ""}</div>`).join("")
      : `<div class="pal-item pal-empty">No matching commands</div>`;
  }

  movePalette(delta) {
    const n = this.paletteItems.length;
    if (!n) return;
    this.paletteIndex = (this.paletteIndex + delta + n) % n;
    this.renderPaletteList();
  }

  runPalette(index) {
    const item = this.paletteItems[index];
    this.closePalette();
    if (item) item.run();
  }

  // ---------- inspector ----------
  renderInspector(force) {
    const card = $("inspectorCard");
    const state = this.client.state;
    const dev = state?.devices.find((d) => d.id === this.selectedId);
    if (!dev) {
      card.hidden = true;
      this.inspRefs = null;
      this.inspDeviceId = null;
      return;
    }
    card.hidden = false;
    $("inspTitle").textContent = dev.displayName || dev.name || dev.id;

    if (force || this.inspDeviceId !== dev.id || !this.inspRefs) {
      this.buildInspector(dev);
    }
    this.syncInspector(dev);
  }

  buildInspector(dev) {
    this.inspDeviceId = dev.id;
    const refs = {};
    const body = $("inspectorBody");
    const audio = dev.audio || {};
    const isAudio = !!audio.supportsAudio;
    const prox = dev.proximity || { enabled: false, autoConnectRssi: -62, autoDisconnectRssi: -88, autoReconnect: true };
    const eq = audio.eq || { preset: "flat", bassDb: 0, midDb: 0, trebleDb: 0 };

    const codecOptions = isAudio
      ? [...new Set([...(dev.audio.supportedCodecs || []), audio.codec].filter(Boolean))]
      : [];

    body.innerHTML = `
      <div class="kv-grid" data-kv></div>
      <div class="field">
        <label>Alias</label>
        <input type="text" data-f="alias" placeholder="Custom name (blank = use device name)" maxlength="40" value="${esc(dev.alias || "")}" />
      </div>
      ${isAudio ? `
      <div class="field">
        <label>Volume <output data-o="volume"></output></label>
        <input type="range" data-f="volume" min="0" max="100" step="1" />
        <label class="row small"><span>Mute</span><input type="checkbox" class="switch" data-f="muted" /></label>
      </div>
      <div class="field">
        <label>Manual offset <output data-o="manualOffsetMs"></output></label>
        <input type="range" data-f="manualOffsetMs" min="-250" max="250" step="0.1" />
      </div>
      <div class="field">
        <label>Codec</label>
        <select data-f="codec">${codecOptions.map((c) => `<option value="${esc(c)}">${esc(c)}</option>`).join("")}</select>
      </div>
      <div class="field">
        <label>Transfer quality</label>
        <select data-f="qualityMode">
          <option value="auto">Auto — best fidelity that fits the sync budget</option>
          <option value="standard">Standard</option>
          <option value="high">High</option>
          <option value="max">Maximum</option>
        </select>
      </div>
      <div class="field">
        <label>Channel routing</label>
        <select data-f="routing">${ROUTINGS.map((r) => `<option value="${r}">${r}</option>`).join("")}</select>
      </div>
      <div class="field">
        <label>EQ preset</label>
        <select data-f="eqPreset">${Object.keys(EQ_PRESETS).map((p) => `<option value="${p}">${EQ_PRESETS[p]}</option>`).join("")}</select>
        <div class="eq-grid">
          <label>Bass<output data-o="bassDb"></output><input type="range" data-f="bassDb" min="-12" max="12" step="0.5" /></label>
          <label>Mid<output data-o="midDb"></output><input type="range" data-f="midDb" min="-12" max="12" step="0.5" /></label>
          <label>Treble<output data-o="trebleDb"></output><input type="range" data-f="trebleDb" min="-12" max="12" step="0.5" /></label>
        </div>
      </div>
      <div class="field">
        <label>Latency calibration</label>
        <button class="btn btn-ghost btn-sm" data-a="calibrate">⌖ Measure true latency</button>
        <p class="hint" data-calhint></p>
      </div>` : ""}
      <div class="field">
        <label class="row"><span>Proximity automation</span><input type="checkbox" class="switch" data-f="proxEnabled" /></label>
        <label>Auto-connect at <output data-o="autoConnectRssi"></output></label>
        <input type="range" data-f="autoConnectRssi" min="-90" max="-30" step="1" />
        <label>Auto-disconnect at <output data-o="autoDisconnectRssi"></output></label>
        <input type="range" data-f="autoDisconnectRssi" min="-100" max="-55" step="1" />
        <label class="row small"><span>Auto-reconnect when in range</span><input type="checkbox" class="switch" data-f="proxReconnect" /></label>
      </div>
      <div class="insp-actions">
        <button class="btn btn-primary" data-a="connect">Connect</button>
        <button class="btn btn-ghost" data-a="pair">Pair</button>
        <button class="btn btn-ghost" data-a="fav">★ Favorite</button>
        <button class="btn btn-ghost btn-danger" data-a="forget">Forget</button>
      </div>
      <div class="progress-wrap" data-progwrap hidden><div data-prog></div></div>
      <p class="hint" data-phasehint></p>`;

    const q = (f) => body.querySelector(`[data-f="${f}"]`);
    const qo = (o) => body.querySelector(`[data-o="${o}"]`);
    refs.kv = body.querySelector("[data-kv]");
    refs.progWrap = body.querySelector("[data-progwrap]");
    refs.prog = body.querySelector("[data-prog]");
    refs.phaseHint = body.querySelector("[data-phasehint]");
    refs.btnConnect = body.querySelector('[data-a="connect"]');
    refs.btnPair = body.querySelector('[data-a="pair"]');
    refs.btnFav = body.querySelector('[data-a="fav"]');
    refs.btnForget = body.querySelector('[data-a="forget"]');
    refs.btnCalibrate = body.querySelector('[data-a="calibrate"]');
    refs.calHint = body.querySelector("[data-calhint]");
    for (const f of ["alias", "volume", "muted", "manualOffsetMs", "codec", "qualityMode", "routing", "eqPreset",
      "bassDb", "midDb", "trebleDb", "proxEnabled", "autoConnectRssi", "autoDisconnectRssi", "proxReconnect"]) {
      refs[f] = q(f);
    }
    for (const o of ["volume", "manualOffsetMs", "bassDb", "midDb", "trebleDb", "autoConnectRssi", "autoDisconnectRssi"]) {
      refs["o_" + o] = qo(o);
    }
    this.inspRefs = refs;

    const id = dev.id;
    const patchDev = (p) => this.client.patchDevice(id, p).catch((e) => this.toast(e.message, "error"));
    const patchDebounced = debounce(patchDev, 220);
    // The daemon's device PATCH contract is FLAT keys (volume, codec, eq…)
    // — see connection-manager updateDeviceAudio. Nesting under `audio`
    // would be silently ignored.
    const audioPatch = (p) => patchDebounced(p);

    if (refs.alias) {
      refs.alias.addEventListener("input", debounce((e) => patchDev({ alias: e.target.value.trim() }), 450));
    }
    const slider = (el, out, fmt, toPatch) => {
      if (!el) return;
      el.addEventListener("pointerdown", () => { el.dataset.dragging = "1"; });
      el.addEventListener("pointerup", () => { delete el.dataset.dragging; });
      el.addEventListener("input", () => {
        sliderFill(el);
        if (out) out.textContent = fmt(parseFloat(el.value));
        toPatch(parseFloat(el.value));
      });
    };
    slider(refs.volume, refs.o_volume, (v) => `${fmtInt(v)}%`, (v) => audioPatch({ volume: v }));
    slider(refs.manualOffsetMs, refs.o_manualOffsetMs, (v) => `${fmt1(v)} ms`, (v) => audioPatch({ manualOffsetMs: v }));
    const eqPatch = () => patchDebounced({ eq: {
      preset: "custom",
      bassDb: parseFloat(refs.bassDb.value), midDb: parseFloat(refs.midDb.value), trebleDb: parseFloat(refs.trebleDb.value),
    } });
    slider(refs.bassDb, refs.o_bassDb, (v) => `${fmt1(v)} dB`, eqPatch);
    slider(refs.midDb, refs.o_midDb, (v) => `${fmt1(v)} dB`, eqPatch);
    slider(refs.trebleDb, refs.o_trebleDb, (v) => `${fmt1(v)} dB`, eqPatch);

    const proxPatch = () => patchDev({ proximity: {
      enabled: refs.proxEnabled.checked,
      autoConnectRssi: parseFloat(refs.autoConnectRssi.value),
      autoDisconnectRssi: parseFloat(refs.autoDisconnectRssi.value),
      autoReconnect: refs.proxReconnect.checked,
    } });
    slider(refs.autoConnectRssi, refs.o_autoConnectRssi, (v) => `${fmtInt(v)} dBm`, proxPatch);
    slider(refs.autoDisconnectRssi, refs.o_autoDisconnectRssi, (v) => `${fmtInt(v)} dBm`, proxPatch);
    if (refs.proxEnabled) refs.proxEnabled.addEventListener("change", proxPatch);
    if (refs.proxReconnect) refs.proxReconnect.addEventListener("change", proxPatch);

    if (refs.muted) refs.muted.addEventListener("change", (e) => audioPatch({ muted: e.target.checked }));
    if (refs.codec) refs.codec.addEventListener("change", (e) => this.act(
      this.client.patchDevice(id, { codec: e.target.value }),
      (r) => `Codec → ${r.audio?.codec} (intrinsic ${fmt1(r.audio?.intrinsicLatencyMs)} ms)`
    ));
    if (refs.routing) refs.routing.addEventListener("change", (e) => audioPatch({ routing: e.target.value }));
    if (refs.qualityMode) refs.qualityMode.addEventListener("change", (e) => this.act(
      this.client.patchDevice(id, { qualityMode: e.target.value }),
      (r) => `Quality → ${r.audio?.qualityTier || e.target.value} · ${fmtInt(r.bitrateKbps)} kbps (intrinsic ${fmt1(r.audio?.intrinsicLatencyMs)} ms)`
    ));
    if (refs.eqPreset) refs.eqPreset.addEventListener("change", (e) => patchDev({ eq: { preset: e.target.value } }));

    refs.btnConnect.addEventListener("click", async () => {
      const d = this.client.state.devices.find((x) => x.id === id);
      if (d?.connected) await this.act(this.client.disconnectMany([id]), "Disconnected");
      else this.connectWithReport([id]);
    });
    refs.btnPair.addEventListener("click", () => this.act(
      this.client.pair(id), () => `${dev.name} paired`
    ));
    if (refs.btnCalibrate) {
      refs.btnCalibrate.addEventListener("click", () => this.act(
        this.client.calibrateDevice(id),
        (r) => `Calibrated — measured ${fmt1(r.audio?.measuredLatencyMs)} ms (stored; overrides spec value)`
      ));
    }
    refs.btnFav.addEventListener("click", () => {
      const d = this.client.state.devices.find((x) => x.id === id);
      if (d) patchDev({ favorite: !d.favorite });
    });
    refs.btnForget.addEventListener("click", async () => {
      if (this.deleteArm !== "forget:" + id) {
        this.deleteArm = "forget:" + id;
        refs.btnForget.textContent = "Sure?";
        setTimeout(() => { this.deleteArm = null; refs.btnForget.textContent = "Forget"; }, 2600);
        return;
      }
      this.deleteArm = null;
      const r = await this.act(this.client.removeDevice(id), "Device forgotten");
      if (r) this.select(null, { fly: false });
    });

    // seed select values
    if (refs.codec) refs.codec.value = audio.codec || refs.codec.value;
    if (refs.qualityMode) refs.qualityMode.value = audio.qualityMode || "auto";
    if (refs.routing) refs.routing.value = audio.routing || "stereo";
    if (refs.eqPreset) refs.eqPreset.value = eq.preset || "flat";
  }

  syncInspector(dev) {
    const r = this.inspRefs;
    if (!r) return;
    const audio = dev.audio || {};
    const isAudio = !!audio.supportsAudio;
    const status = dev.connected ? "Connected"
      : (dev.phase && dev.phase !== "idle") ? (dev.phase || "—")
      : dev.paired ? "Paired" : "Nearby";
    const kv = [
      ["Status", status], ["Phase", dev.phase || "—"],
      ["Address", dev.address || dev.id],
      ["Vendor", dev.vendor || "—"],
      ["Category", `${dev.category || "—"} · ${dev.transport || ""}`],
      ["Version", dev.bluetoothVersion || "—"],
      ["RSSI", `${fmtInt(dev.rssi)} dBm`],
      ["Distance", `${fmt1(dev.estimatedDistanceM)} m`],
      ["Battery", typeof dev.batteryLevel === "number" ? `${fmtInt(dev.batteryLevel)}%` : "—"],
      ...(isAudio ? [
        ["Codec", audio.codec || "—"],
        ["Quality tier", audio.qualityTier || audio.qualityMode || "auto"],
        ["Bitrate", typeof dev.bitrateKbps === "number" && dev.connected ? `${fmtInt(dev.bitrateKbps)} kbps` : "—"],
        ["Applied delay", dev.connected ? `+${fmt1(audio.appliedDelayMs)} ms` : "—"],
        ["Phase Δ", dev.connected ? `${fmt1(audio.phaseDeltaMs)} ms` : "—"],
        ["Clock drift", dev.connected ? `${fmt1(audio.clockDriftPpm)} ppm` : "—"],
        ...(this.driftById[dev.id] ? [
          ["Drift vs ref", `${fmt1(this.driftById[dev.id].skewVsRefPpm)} ppm`],
          ["Predicted (10m)", `${fmt1(this.driftById[dev.id].predictedDrift10mMs)} ms`],
          ["Compensated", `${fmt1(this.driftById[dev.id].compensatedMs)} ms`],
        ] : []),
        ...(audio.measuredLatencyMs != null && this.driftById[dev.id]?.calibrationAgeSec != null ? [
          ["Calibration age", `${fmtInt(this.driftById[dev.id].calibrationAgeSec)}s${this.driftById[dev.id].calibrationStale ? " (stale)" : ""}`],
        ] : []),
        ["Intrinsic", `${fmt1(audio.intrinsicLatencyMs)} ms`],
        ...(audio.measuredLatencyMs != null ? [["Measured", `${fmt1(audio.measuredLatencyMs)} ms`]] : []),
      ] : []),
    ];
    r.kv.innerHTML = kv.map(([k, v]) => `<div class="kv"><small>${esc(k)}</small><strong>${esc(v)}</strong></div>`).join("");

    const connecting = !dev.connected && dev.phase && dev.phase !== "idle" && dev.phase !== "disconnected";
    r.progWrap.hidden = !connecting;
    if (connecting) r.prog.style.width = `${clamp(dev.phaseProgress || 0, 0, 100)}%`;
    r.phaseHint.textContent = connecting
      ? `${dev.phase}… ${fmtInt(dev.phaseProgress)}%`
      : dev.lastError ? `Last error: ${dev.lastError}` : "";

    r.btnConnect.textContent = dev.connected ? "Disconnect" : connecting ? "Connecting…" : "Connect";
    r.btnConnect.disabled = connecting;
    r.btnPair.style.display = dev.paired ? "none" : "";
    r.btnFav.textContent = dev.favorite ? "★ Favorited" : "☆ Favorite";

    if (r.alias && document.activeElement !== r.alias) r.alias.value = dev.alias || "";
    if (isAudio) {
      this.touchSlider(r.volume, audio.volume ?? 80, r.o_volume, (v) => `${fmtInt(v)}%`);
      if (r.muted && document.activeElement !== r.muted) r.muted.checked = !!audio.muted;
      this.touchSlider(r.manualOffsetMs, audio.manualOffsetMs ?? 0, r.o_manualOffsetMs, (v) => `${fmt1(v)} ms`);
      if (r.codec && document.activeElement !== r.codec) r.codec.value = audio.codec || r.codec.value;
      if (r.qualityMode && document.activeElement !== r.qualityMode) r.qualityMode.value = audio.qualityMode || "auto";
      if (r.routing && document.activeElement !== r.routing) r.routing.value = audio.routing || "stereo";
      const eq = audio.eq || {};
      if (r.eqPreset && document.activeElement !== r.eqPreset) r.eqPreset.value = eq.preset || "flat";
      this.touchSlider(r.bassDb, eq.bassDb ?? 0, r.o_bassDb, (v) => `${fmt1(v)} dB`);
      this.touchSlider(r.midDb, eq.midDb ?? 0, r.o_midDb, (v) => `${fmt1(v)} dB`);
      this.touchSlider(r.trebleDb, eq.trebleDb ?? 0, r.o_trebleDb, (v) => `${fmt1(v)} dB`);
      if (r.calHint) {
        r.calHint.textContent = audio.measuredLatencyMs != null
          ? `Calibrated latency ${fmt1(audio.measuredLatencyMs)} ms overrides the nominal ${audio.codec || ""} spec value. Recalibrate after a codec switch.`
          : "Uses the nominal spec latency for this codec. Measuring runs a driver loopback and stores the true pipeline latency.";
      }
    }
    const prox = dev.proximity;
    if (prox) {
      if (r.proxEnabled && document.activeElement !== r.proxEnabled) r.proxEnabled.checked = !!prox.enabled;
      if (r.proxReconnect && document.activeElement !== r.proxReconnect) r.proxReconnect.checked = prox.autoReconnect !== false;
      this.touchSlider(r.autoConnectRssi, prox.autoConnectRssi ?? -62, r.o_autoConnectRssi, (v) => `${fmtInt(v)} dBm`);
      this.touchSlider(r.autoDisconnectRssi, prox.autoDisconnectRssi ?? -88, r.o_autoDisconnectRssi, (v) => `${fmtInt(v)} dBm`);
    }
  }
}

export { PolyBlueClient };
