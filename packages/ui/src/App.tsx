import { Suspense, lazy, useCallback, useEffect, useMemo, useState } from 'react';
import { AlertCircle, Bluetooth, CheckCircle2, Info, X } from 'lucide-react';
import type { BluetoothDevice } from '@polyblue/shared';
import { CommandPalette } from './components/CommandPalette';
import { DeviceGrid } from './components/DeviceGrid';
import { Header } from './components/Header';
import { AboutPanel, HomeDashboard } from './components/HomeDashboard';
import { InspectorDrawer } from './components/InspectorDrawer';
import { Sidebar, NAV_ITEMS, type NavTab } from './components/Sidebar';
import { usePolyBlue } from './hooks/usePolyBlue';
import { useWebBluetooth } from './hooks/useWebBluetooth';
import type { DevicePatch } from './hooks/usePolyBlue';

// Heavy workspaces load on demand so the Home/Devices views stay lean and
// neither pays for canvas, EQ, or diagnostics code until those tabs are opened.
const SyncStudio = lazy(() =>
  import('./components/SyncStudio').then((m) => ({ default: m.SyncStudio }))
);
const RadarView = lazy(() => import('./components/RadarView').then((m) => ({ default: m.RadarView })));
const GroupsPanel = lazy(() =>
  import('./components/GroupsPanel').then((m) => ({ default: m.GroupsPanel }))
);
const DiagnosticsPanel = lazy(() =>
  import('./components/DiagnosticsPanel').then((m) => ({ default: m.DiagnosticsPanel }))
);

function readInitialTheme(): boolean {
  // The inline boot script in index.html has already applied the correct class.
  if (typeof document !== 'undefined') {
    return document.documentElement.classList.contains('dark');
  }
  try {
    return window.localStorage.getItem('polyblue:theme-v2') === 'dark';
  } catch {
    return false;
  }
}

function TabFallback() {
  return (
    <div className="space-y-4" aria-busy="true" aria-label="Loading workspace">
      <div className="pb-skeleton h-9 w-64 rounded-xl" />
      <div className="pb-skeleton h-56 rounded-2xl" />
      <div className="grid grid-cols-1 md:grid-cols-2 xl:grid-cols-3 gap-3.5">
        <div className="pb-skeleton h-36 rounded-2xl" />
        <div className="pb-skeleton h-36 rounded-2xl" />
        <div className="pb-skeleton h-36 rounded-2xl" />
      </div>
    </div>
  );
}

export function App() {
  const pb = usePolyBlue();
  const webBt = useWebBluetooth(pb.registerExternalDevice);

  const [activeTab, setActiveTab] = useState<NavTab>('home');
  const [darkMode, setDarkMode] = useState<boolean>(readInitialTheme);
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [inspectedDeviceId, setInspectedDeviceId] = useState<string | null>(null);
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [groupDraftIds, setGroupDraftIds] = useState<string[]>([]);
  const [tokenDraft, setTokenDraft] = useState(pb.apiToken);

  useEffect(() => {
    document.documentElement.classList.toggle('dark', darkMode);
    document.documentElement.style.colorScheme = darkMode ? 'dark' : 'light';
    document.querySelector('meta[name="theme-color"]')?.setAttribute('content', darkMode ? '#0a0e13' : '#f4f6f8');
    try {
      window.localStorage.setItem('polyblue:theme-v2', darkMode ? 'dark' : 'light');
    } catch {
      // Ignore storage restriction
    }
  }, [darkMode]);

  // Keep range-slider fill (--pb-fill) in sync so tracks read as premium
  // progress-style sliders instead of flat grey bars. Runs after every
  // render (slider count is small) so server-driven value changes — not
  // just local input events — are reflected immediately.
  useEffect(() => {
    document.querySelectorAll<HTMLInputElement>('input[type="range"].pb-slider').forEach((el) => {
      const min = Number(el.min) || 0;
      const max = Number(el.max) || 100;
      const pct = max > min ? ((Number(el.value) - min) / (max - min)) * 100 : 0;
      el.style.setProperty('--pb-fill', `${Math.max(0, Math.min(100, pct))}%`);
    });
  }, [activeTab, pb.snapshot]);

  // Prune stale selections when devices disappear (forgotten / out of range).
  const deviceIdsKey = useMemo(
    () => (pb.snapshot ? pb.snapshot.devices.map((d) => d.id).join('|') : ''),
    [pb.snapshot]
  );
  useEffect(() => {
    if (!deviceIdsKey || selectedIds.length === 0) return;
    const valid = new Set(deviceIdsKey.split('|'));
    setSelectedIds((prev) => {
      const next = prev.filter((id) => valid.has(id));
      return next.length === prev.length ? prev : next;
    });
    // deviceIdsKey already encodes the device list identity.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [deviceIdsKey]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
        e.preventDefault();
        setPaletteOpen((open) => !open);
        return;
      }
      // Workspace shortcuts are shown beside each navigation label.
      const target = e.target as HTMLElement | null;
      const typing =
        target &&
        (target.tagName === 'INPUT' ||
          target.tagName === 'TEXTAREA' ||
          target.tagName === 'SELECT' ||
          target.isContentEditable);
      if (typing || e.metaKey || e.ctrlKey || e.altKey) return;
      const item = NAV_ITEMS.find((entry) => entry.shortcut.toLowerCase() === e.key.toLowerCase());
      if (item) setActiveTab(item.id);
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, []);

  const toggleSelect = useCallback((id: string) => {
    setSelectedIds((prev) => (prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id]));
  }, []);

  const inspectDevice = useCallback((dev: BluetoothDevice) => setInspectedDeviceId(dev.id), []);
  const toggleTheme = useCallback(() => setDarkMode((d) => !d), []);
  const saveSelectionAsGroup = useCallback((ids: string[]) => {
    setGroupDraftIds(ids);
    setSelectedIds([]);
    setActiveTab('groups');
  }, []);

  // NOTE: must stay above the loading early-return below — hooks cannot be
  // called conditionally or after a return (Rules of Hooks).
  const updateDevice = useCallback(
    (id: string, patch: DevicePatch) => pb.updateDevice(id, patch),
    [pb.updateDevice]
  );

  const showTokenLogin = Boolean(pb.errorBanner && /token|unauthorized|401/i.test(pb.errorBanner));

  if (!pb.snapshot) {
    return (
      <div className="pb-shell-bg min-h-dvh text-slate-900 dark:text-slate-100 flex items-center justify-center p-6">
        <div className="text-center space-y-3 max-w-sm pb-fade-up">
          <div className="w-14 h-14 rounded-[18px] bg-cyan-500/10 border border-cyan-400/25 flex items-center justify-center mx-auto shadow-[0_0_36px_rgb(56_189_248/0.2)]">
            <Bluetooth className="w-7 h-7 text-cyan-400 animate-pulse" />
          </div>
          <h1 className="text-base font-semibold text-slate-900 dark:text-white">Connecting to PolyBlue Engine…</h1>
          <p className="text-xs text-slate-500 dark:text-slate-400">
            Initializing Bluetooth controller telemetry and the zero-drift audio clock sync.
          </p>
          <div className="flex justify-center gap-1.5 pt-1">
            {[0, 1, 2].map((i) => (
              <span
                key={i}
                className="w-1.5 h-1.5 rounded-full bg-cyan-400 animate-bounce"
                style={{ animationDelay: `${i * 140}ms` }}
              />
            ))}
          </div>
          {pb.errorBanner && (
            <div className="p-3 rounded-xl bg-rose-500/15 border border-rose-500/35 text-xs text-rose-300">
              {pb.errorBanner}
            </div>
          )}
          {showTokenLogin && (
            <form
              className="text-left space-y-2 p-3 rounded-xl border border-slate-200 dark:border-slate-700 bg-white/80 dark:bg-slate-900/60"
              onSubmit={(event) => {
                event.preventDefault();
                pb.updateApiToken(tokenDraft);
              }}
            >
              <label htmlFor="initial-api-token" className="block text-xs font-semibold text-slate-700 dark:text-slate-200">
                Daemon API token
              </label>
              <div className="flex gap-2">
                <input
                  id="initial-api-token"
                  type="password"
                  autoComplete="off"
                  spellCheck={false}
                  value={tokenDraft}
                  onChange={(event) => setTokenDraft(event.target.value)}
                  placeholder="Enter daemon token"
                  className="min-w-0 flex-1 rounded-lg border border-slate-300 dark:border-slate-600 bg-white dark:bg-slate-950 px-3 py-2 text-xs text-slate-900 dark:text-white outline-none focus:border-cyan-500"
                />
                <button
                  type="submit"
                  className="rounded-lg bg-cyan-500 px-3 py-2 text-xs font-semibold text-slate-950 hover:bg-cyan-400 cursor-pointer"
                >
                  Connect
                </button>
              </div>
              <p className="text-[10px] text-slate-500 dark:text-slate-400">Stored only in this browser tab session.</p>
            </form>
          )}
        </div>
      </div>
    );
  }

  const snapshot = pb.snapshot;
  const inspectedDevice = inspectedDeviceId
    ? (snapshot.devices.find((d) => d.id === inspectedDeviceId) ?? null)
    : null;

  return (
    <div className="pb-shell-bg h-dvh flex flex-col lg:flex-row overflow-hidden text-slate-900 dark:text-slate-100">
      <Sidebar
        activeTab={activeTab}
        onSelectTab={setActiveTab}
        snapshot={snapshot}
        logs={pb.logs}
        onActivateGroup={(id) => void pb.activateGroup(id, true)}
      />

      <div className="order-1 lg:order-2 flex-1 min-w-0 min-h-0 flex flex-col">
        <Header
          snapshot={snapshot}
          wsConnected={pb.wsConnected}
          darkMode={darkMode}
          activeTab={activeTab}
          onToggleTheme={toggleTheme}
          onTogglePower={() => void pb.setAdapterPower(!snapshot.adapter.powered)}
          onToggleScan={() => void (snapshot.adapter.discovering ? pb.stopScan() : pb.startScan(8000))}
          onAutoAlign={() => void pb.autoAlignAll()}
          onWebBluetooth={() => void webBt.requestRealBleDevice()}
          webBtSupported={webBt.supported}
          webBtPairing={webBt.pairing}
          onOpenCommandPalette={() => setPaletteOpen(true)}
        />

        <main className="flex-1 min-h-0 min-w-0 overflow-y-auto p-4 lg:p-6">
          <div className="mx-auto w-full max-w-[1440px]">
            {pb.errorBanner && (
              <div className="pb-fade-up mb-4 px-4 py-3 rounded-xl border border-rose-500/35 bg-rose-500/10 text-rose-700 dark:text-rose-300 text-xs flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <AlertCircle className="w-4 h-4 shrink-0" />
                  <span>{pb.errorBanner}</span>
                </div>
                <button
                  onClick={pb.clearError}
                  aria-label="Dismiss error"
                  className="p-1 hover:opacity-75 cursor-pointer shrink-0"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}

            {webBt.statusMessage && (
              <div className="pb-fade-up mb-4 px-4 py-3 rounded-xl border border-blue-500/35 bg-blue-500/10 text-blue-700 dark:text-blue-300 text-xs flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <CheckCircle2 className="w-4 h-4 shrink-0" />
                  <span>{webBt.statusMessage}</span>
                </div>
                <button
                  onClick={webBt.clearStatus}
                  aria-label="Dismiss status"
                  className="p-1 hover:opacity-75 cursor-pointer shrink-0"
                >
                  <X className="w-3.5 h-3.5" />
                </button>
              </div>
            )}

            <div key={activeTab} className="pb-fade-up">
              {activeTab === 'home' && (
                <HomeDashboard
                  snapshot={snapshot}
                  onScan={() => void pb.startScan(8000)}
                  onInspectDevice={inspectDevice}
                  onDisconnectMany={(ids) => void pb.disconnectMany(ids)}
                  onAutoAlign={() => void pb.autoAlignAll()}
                  onOpenDevices={() => setActiveTab('devices')}
                  onOpenSyncStudio={() => setActiveTab('sync')}
                />
              )}
              {activeTab === 'about' && <AboutPanel />}
              {activeTab === 'devices' && (
                <DeviceGrid
                  snapshot={snapshot}
                  selectedIds={selectedIds}
                  onToggleSelect={toggleSelect}
                  onSelectIds={setSelectedIds}
                  onConnectMany={(ids) => void pb.connectMany(ids)}
                  onDisconnectMany={(ids) => void pb.disconnectMany(ids)}
                  onUpdateDevice={updateDevice}
                  onInspectDevice={inspectDevice}
                  onAutoAlign={() => void pb.autoAlignAll()}
                  onSaveSelectionAsGroup={saveSelectionAsGroup}
                  onOpenSyncStudio={() => setActiveTab('sync')}
                  onScanDevices={() => void pb.startScan(8000)}
                />
              )}

              <Suspense fallback={<TabFallback />}>
                {activeTab === 'sync' && (
                  <SyncStudio
                    snapshot={snapshot}
                    onUpdateSync={pb.updateSync}
                    onAutoAlign={() => void pb.autoAlignAll()}
                    onUpdateDevice={updateDevice}
                    onConnectMany={(ids) => void pb.connectMany(ids)}
                  />
                )}

                {activeTab === 'radar' && (
                  <RadarView
                    snapshot={snapshot}
                    onInspectDevice={inspectDevice}
                    onConnectMany={(ids) => void pb.connectMany(ids)}
                    onDisconnectMany={(ids) => void pb.disconnectMany(ids)}
                  />
                )}

                {activeTab === 'groups' && (
                  <GroupsPanel
                    snapshot={snapshot}
                    initialDraftIds={groupDraftIds}
                    onClearDraft={() => setGroupDraftIds([])}
                    onActivateGroup={(id, exclusive) => void pb.activateGroup(id, exclusive)}
                    onCreateGroup={(payload) => void pb.createGroup(payload)}
                    onDeleteGroup={(id) => void pb.deleteGroup(id)}
                  />
                )}

                {activeTab === 'diagnostics' && (
                  <DiagnosticsPanel
                    snapshot={snapshot}
                    darkMode={darkMode}
                    onToggleTheme={toggleTheme}
                    onUpdateSettings={pb.updateSettings}
                    apiToken={pb.apiToken}
                    onUpdateApiToken={pb.updateApiToken}
                    onUpdateSync={pb.updateSync}
                    onExportConfig={pb.exportConfig}
                    onImportConfig={pb.importConfig}
                    onResetConfig={pb.resetConfig}
                  />
                )}
              </Suspense>
            </div>
          </div>
        </main>
      </div>

      {pb.toast && (
        <div
          key={pb.toast.id}
          role="status"
          className="pb-pop-in fixed bottom-5 right-5 z-50 flex items-center gap-2.5 px-4 py-2.5 rounded-xl border border-slate-200 dark:border-white/[0.08] bg-white/95 dark:bg-[#12161f]/95 text-xs font-medium text-slate-800 dark:text-slate-100 shadow-2xl backdrop-blur-xl max-w-[92vw]"
        >
          {pb.toast.tone === 'success' ? (
            <CheckCircle2 className="w-4 h-4 text-emerald-500 shrink-0" />
          ) : pb.toast.tone === 'error' ? (
            <AlertCircle className="w-4 h-4 text-rose-500 shrink-0" />
          ) : (
            <Info className="w-4 h-4 text-cyan-500 shrink-0" />
          )}
          <span>{pb.toast.message}</span>
          <button
            onClick={pb.clearToast}
            aria-label="Dismiss notification"
            className="p-0.5 text-slate-400 hover:text-slate-700 dark:hover:text-white cursor-pointer shrink-0"
          >
            <X className="w-3.5 h-3.5" />
          </button>
        </div>
      )}

      <InspectorDrawer
        device={inspectedDevice}
        onClose={() => setInspectedDeviceId(null)}
        onConnect={(id) => void pb.connectMany([id])}
        onDisconnect={(id) => void pb.disconnectMany([id])}
        onRemove={(id) => {
          setInspectedDeviceId(null);
          void pb.removeDevice(id);
        }}
        onUpdate={updateDevice}
      />

      <CommandPalette
        open={paletteOpen}
        onClose={() => setPaletteOpen(false)}
        snapshot={snapshot}
        onSelectTab={setActiveTab}
        onToggleTheme={toggleTheme}
        onScan={() => void pb.startScan(8000)}
        onAutoAlign={() => void pb.autoAlignAll()}
        onConnectMany={(ids) => void pb.connectMany(ids)}
        onDisconnectMany={(ids) => void pb.disconnectMany(ids)}
        onActivateGroup={(id) => void pb.activateGroup(id, true)}
      />
    </div>
  );
}

export default App;
