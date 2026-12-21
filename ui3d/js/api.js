// PolyBlue 3D — daemon client: REST + WebSocket with a single source of
// truth (`state`) that the 3D scene and the DOM panels both subscribe to.
// Served by the Rust daemon itself, so the API is same-origin; when opened
// from a static dev server it falls back to :4720 on the same hostname.

const sameOrigin = location.port === "" || location.port === "4720";
export const API_BASE = sameOrigin ? "" : `http://${location.hostname}:4720`;
const WS_BASE = sameOrigin
  ? `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}`
  : `ws://${location.hostname}:4720`;

/// Optional daemon API token (`POLYBLUE_API_TOKEN`), kept in localStorage.
export function getApiToken() {
  try { return localStorage.getItem("polyblue-token") || ""; } catch { return ""; }
}
export function setApiToken(token) {
  try {
    if (token) localStorage.setItem("polyblue-token", token);
    else localStorage.removeItem("polyblue-token");
  } catch { /* private mode: token simply won't persist */ }
}

export class PolyBlueClient {
  constructor() {
    this.state = null;
    this.listeners = new Set();
    this.logs = [];
    this.ws = null;
    this.wsRetryMs = 800;
    this.pollTimer = null;
    this.connected = false;
  }

  on(fn) {
    this.listeners.add(fn);
    return () => this.listeners.delete(fn);
  }

  emit(kind, payload) {
    for (const fn of this.listeners) {
      try { fn(kind, payload, this.state); } catch (e) { console.error(e); }
    }
  }

  // ---------- transport ----------
  async request(method, path, body) {
    const headers = { "X-Requested-With": "PolyBlue" };
    if (body) headers["Content-Type"] = "application/json";
    const tok = getApiToken();
    if (tok) headers["X-PolyBlue-Token"] = tok;
    const res = await fetch(`${API_BASE}${path}`, {
      method,
      headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { /* non-json */ }
    if (!res.ok) {
      throw new Error((data && data.error) || `HTTP ${res.status}`);
    }
    return data;
  }

  connect() {
    this.connectWs();
    this.startPollFallback();
  }

  connectWs() {
    try {
      const tok = getApiToken();
      const ws = new WebSocket(tok ? `${WS_BASE}/ws?token=${encodeURIComponent(tok)}` : `${WS_BASE}/ws`);
      this.ws = ws;
      ws.onopen = () => {
        this.connected = true;
        this.wsRetryMs = 800;
        this.emit("connection", true);
      };
      ws.onmessage = (ev) => {
        let msg;
        try { msg = JSON.parse(ev.data); } catch { return; }
        this.applyEvent(msg);
      };
      ws.onclose = ws.onerror = () => {
        if (this.ws === ws) this.ws = null;
        const wasConnected = this.connected;
        this.connected = false;
        if (wasConnected) this.emit("connection", false);
        setTimeout(() => this.connectWs(), this.wsRetryMs);
        this.wsRetryMs = Math.min(this.wsRetryMs * 1.6, 6000);
      };
    } catch {
      setTimeout(() => this.connectWs(), 2000);
    }
  }

  startPollFallback() {
    // Safety net: if WS is down for >4s, poll the snapshot REST endpoint.
    let lastWsAt = Date.now();
    this.on((kind) => { if (kind === "connection" && this.connected) lastWsAt = Date.now(); });
    this.pollTimer = setInterval(async () => {
      if (this.connected || Date.now() - lastWsAt < 4000) return;
      try {
        const snap = await this.request("GET", "/api/state");
        this.state = snap;
        this.emit("snapshot", snap);
        lastWsAt = Date.now();
      } catch { /* daemon unreachable; retry next tick */ }
    }, 2500);
  }

  applyEvent(msg) {
    const { type, payload } = msg;
    if (!this.state && type !== "snapshot") return;
    switch (type) {
      case "snapshot":
        this.state = payload;
        this.emit("snapshot", payload);
        break;
      case "device:updated": {
        const devices = this.state.devices;
        const i = devices.findIndex((d) => d.id === payload.id);
        if (i >= 0) devices[i] = payload; else devices.push(payload);
        this.emit("device", payload);
        break;
      }
      case "device:removed":
        this.state.devices = this.state.devices.filter((d) => d.id !== payload.id);
        this.emit("device-removed", payload);
        break;
      case "sync:updated":
        this.state.sync = payload;
        this.emit("sync", payload);
        break;
      case "adapter:updated":
        this.state.adapter = payload;
        this.emit("adapter", payload);
        break;
      case "groups:updated":
        this.state.groups = payload;
        this.emit("groups", payload);
        break;
      case "log": {
        this.logs.push(payload);
        if (this.logs.length > 80) this.logs.splice(0, this.logs.length - 80);
        this.emit("log", payload);
        break;
      }
      default:
        break;
    }
  }

  // ---------- actions (mirror daemon REST contract) ----------
  setPower(powered) { return this.request("POST", "/api/adapter/power", { powered }); }
  startScan(durationMs = 8000) { return this.request("POST", "/api/scan/start", { durationMs }); }
  stopScan() { return this.request("POST", "/api/scan/stop", {}); }
  connectMany(ids) { return this.request("POST", "/api/devices/connect-multi", { deviceIds: ids }); }
  disconnectMany(ids) { return this.request("POST", "/api/devices/disconnect-multi", { deviceIds: ids }); }
  pair(id) { return this.request("POST", `/api/devices/${encodeURIComponent(id)}/pair`, {}); }
  removeDevice(id) { return this.request("DELETE", `/api/devices/${encodeURIComponent(id)}`); }
  patchDevice(id, patch) { return this.request("PATCH", `/api/devices/${encodeURIComponent(id)}`, patch); }
  patchSync(patch) { return this.request("PATCH", "/api/sync", patch); }
  autoAlign() { return this.request("POST", "/api/sync/auto-align", {}); }
  syncAnalysis() { return this.request("GET", "/api/sync/analysis"); }
  optimizeSync() { return this.request("POST", "/api/sync/optimize", {}); }
  syncStability() { return this.request("GET", "/api/sync/stability"); }
  metrics() { return this.request("GET", "/api/metrics"); }
  securityPosture() { return this.request("GET", "/api/security"); }
  drift() { return this.request("GET", "/api/sync/drift"); }
  audit(limit = 25) { return this.request("GET", `/api/audit?limit=${limit}`); }
  capabilities() { return this.request("GET", "/api/capabilities"); }
  createGroup(input) { return this.request("POST", "/api/groups", input); }
  activateGroup(id, exclusive) {
    return this.request("POST", `/api/groups/${encodeURIComponent(id)}/activate`, { exclusive });
  }
  deleteGroup(id) { return this.request("DELETE", `/api/groups/${encodeURIComponent(id)}`); }
  patchSettings(patch) { return this.request("PATCH", "/api/settings", patch); }
  registerExternal(id, name) { return this.request("POST", "/api/devices/external", { id, name }); }
  setInterference(level) { return this.request("POST", "/api/lab/interference", { level }); }
  calibrateDevice(id) { return this.request("POST", `/api/devices/${encodeURIComponent(id)}/calibrate`, {}); }
  createDevice(input) { return this.request("POST", "/api/devices", input); }
  exportConfig() { return this.request("GET", "/api/config/export"); }
  importConfig(config) { return this.request("POST", "/api/config/import", config); }
  resetConfig() { return this.request("POST", "/api/config/reset", {}); }
}
