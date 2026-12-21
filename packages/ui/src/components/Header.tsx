import {
  Bluetooth,
  Command,
  Lock,
  Moon,
  Power,
  Radar,
  RefreshCw,
  Sun,
  Unlock,
  Wifi
} from 'lucide-react';
import type { PolyBlueSnapshot } from '@polyblue/shared';
import { NAV_ITEMS, type NavTab } from './Sidebar';

interface HeaderProps {
  snapshot: PolyBlueSnapshot;
  wsConnected: boolean;
  darkMode: boolean;
  activeTab: NavTab;
  onToggleTheme: () => void;
  onTogglePower: () => void;
  onToggleScan: () => void;
  onAutoAlign: () => void;
  onWebBluetooth: () => void;
  webBtSupported: boolean;
  webBtPairing: boolean;
  onOpenCommandPalette: () => void;
}

export function Header({
  snapshot,
  wsConnected,
  darkMode,
  activeTab,
  onToggleTheme,
  onTogglePower,
  onToggleScan,
  onAutoAlign,
  onWebBluetooth,
  webBtSupported,
  webBtPairing,
  onOpenCommandPalette
}: HeaderProps) {
  const { adapter, sync } = snapshot;
  const activeItem = NAV_ITEMS.find((item) => item.id === activeTab);

  return (
    <header className="sticky top-0 z-30 shrink-0 border-b border-slate-200 dark:border-[#1d2431] bg-white/85 dark:bg-[#0b0e14]/85 backdrop-blur-xl">
      <div className="flex items-center justify-between gap-3 px-4 lg:px-6 h-14">
        {/* Brand on small screens / breadcrumb on desktop */}
        <div className="flex items-center gap-3 min-w-0">
          <div className="relative flex lg:hidden items-center justify-center w-8 h-8 rounded-[10px] bg-gradient-to-br from-sky-400/25 to-emerald-400/15 border border-cyan-400/30 shrink-0">
            <Bluetooth className="w-4 h-4 text-cyan-500 dark:text-cyan-400" />
            <span
              className={`absolute -top-0.5 -right-0.5 w-2 h-2 rounded-full ring-2 ring-white dark:ring-[#0b0e14] ${
                adapter.powered && wsConnected ? 'bg-emerald-400' : 'bg-amber-400'
              }`}
            />
          </div>
          <div className="min-w-0">
            <div className="flex items-center gap-2 min-w-0">
              <span className="lg:hidden text-sm font-semibold tracking-tight text-slate-900 dark:text-white">
                PolyBlue
              </span>
              <span className="hidden lg:inline text-[13px] font-medium text-slate-500 dark:text-slate-400">
                PolyBlue Studio
              </span>
              <span className="hidden lg:inline text-slate-300 dark:text-slate-600">/</span>
              <h1 className="text-[13px] lg:text-sm font-semibold tracking-tight text-slate-900 dark:text-white truncate">
                {activeItem?.label ?? 'Devices'}
              </h1>
              <span className="hidden md:inline-flex items-center px-1.5 py-0.5 rounded text-[10px] font-mono font-medium uppercase tracking-wider bg-cyan-500/10 text-cyan-700 dark:text-cyan-300 border border-cyan-500/25 shrink-0">
                {adapter.driver === 'virtual' ? 'Virtual' : `${adapter.driver} Native`}
              </span>
            </div>
            <p className="text-[11px] text-slate-500 dark:text-slate-400 hidden md:block truncate max-w-[360px]">
              {adapter.audioBackend}
            </p>
          </div>
        </div>

        {/* Center live sync telemetry */}
        <div className="hidden xl:flex items-center gap-2">
          <button
            onClick={onAutoAlign}
            title="Re-lock phase across all active Bluetooth audio links"
            className={`group flex items-center gap-2.5 px-3.5 py-1.5 rounded-full border text-xs font-mono cursor-pointer ${
              sync.syncLocked
                ? 'bg-emerald-500/10 border-emerald-500/30 text-emerald-700 dark:text-emerald-300 hover:bg-emerald-500/15'
                : 'bg-amber-500/10 border-amber-500/35 text-amber-700 dark:text-amber-300 hover:bg-amber-500/20'
            }`}
          >
            {sync.syncLocked ? (
              <Lock className="w-3.5 h-3.5 text-emerald-500 dark:text-emerald-400" />
            ) : (
              <Unlock className="w-3.5 h-3.5 text-amber-500 dark:text-amber-400" />
            )}
            <span className="font-semibold">{sync.syncLocked ? 'SYNC LOCKED' : 'SYNC BYPASSED'}</span>
            <span className="opacity-40">·</span>
            <span>TARGET {sync.masterTargetLatencyMs.toFixed(0)}ms</span>
            <span className="opacity-40">·</span>
            <span
              className={
                sync.maxPhaseErrorMs <= 1
                  ? 'text-emerald-600 dark:text-emerald-400 font-semibold'
                  : 'text-amber-600 dark:text-amber-300 font-semibold'
              }
            >
              Δ {sync.maxPhaseErrorMs.toFixed(1)}ms
            </span>
          </button>

          <div className="flex items-center gap-2 px-3 py-1.5 rounded-full border border-slate-200 dark:border-white/[0.08] bg-slate-100/70 dark:bg-white/[0.03] text-xs font-mono text-slate-600 dark:text-slate-300">
            <span
              className={`w-1.5 h-1.5 rounded-full ${wsConnected ? 'bg-emerald-400 pb-live-dot' : 'bg-amber-400'}`}
            />
            <span>
              {adapter.activeLinks}/{adapter.maxSimultaneousLinks} LINKS
            </span>
          </div>
        </div>

        {/* Right controls */}
        <div className="flex items-center gap-2 shrink-0">
          <span
            className={`xl:hidden inline-flex items-center gap-1 px-2 py-1 rounded-full text-[11px] font-mono font-semibold border ${
              sync.syncLocked
                ? 'bg-emerald-500/10 border-emerald-500/30 text-emerald-600 dark:text-emerald-400'
                : 'bg-amber-500/10 border-amber-500/30 text-amber-600 dark:text-amber-300'
            }`}
          >
            Δ {sync.maxPhaseErrorMs.toFixed(1)}ms
          </span>

          <button
            onClick={onOpenCommandPalette}
            className="hidden md:inline-flex items-center gap-2 px-2.5 py-1.5 rounded-lg border border-slate-200 dark:border-white/[0.08] bg-slate-100/80 dark:bg-white/[0.03] text-xs text-slate-500 dark:text-slate-400 hover:text-slate-900 dark:hover:text-white cursor-pointer"
          >
            <Command className="w-3.5 h-3.5" />
            <span>Quick Actions</span>
            <kbd className="px-1.5 py-0.5 text-[10px] font-mono rounded bg-white dark:bg-black/40 border border-slate-200 dark:border-white/[0.08]">
              ⌘K
            </kbd>
          </button>

          {webBtSupported && (
            <button
              onClick={onWebBluetooth}
              disabled={webBtPairing}
              title="Pair a real physical BLE device directly from this browser via Web Bluetooth"
              className="hidden sm:inline-flex items-center gap-1.5 px-3 py-1.5 rounded-lg border border-blue-500/30 bg-blue-500/10 text-blue-700 dark:text-blue-300 hover:bg-blue-500/20 text-xs font-medium cursor-pointer disabled:opacity-50"
            >
              <Wifi className={`w-3.5 h-3.5 ${webBtPairing ? 'animate-pulse' : ''}`} />
              <span>{webBtPairing ? 'Pairing…' : 'Web BLE'}</span>
            </button>
          )}

          <button
            onClick={onToggleScan}
            disabled={!adapter.powered}
            className={`inline-flex items-center gap-1.5 px-3.5 py-1.5 rounded-lg text-xs font-semibold cursor-pointer disabled:opacity-40 ${
              adapter.discovering
                ? 'bg-cyan-500 text-slate-950 shadow-lg shadow-cyan-500/25'
                : 'bg-cyan-500/15 text-cyan-700 dark:text-cyan-300 border border-cyan-500/35 hover:bg-cyan-500/25'
            }`}
          >
            {adapter.discovering ? <RefreshCw className="w-3.5 h-3.5 animate-spin" /> : <Radar className="w-3.5 h-3.5" />}
            <span>{adapter.discovering ? 'Scanning…' : 'Scan'}</span>
          </button>

          <button
            onClick={onTogglePower}
            title={adapter.powered ? 'Power off Bluetooth radio' : 'Power on Bluetooth radio'}
            aria-label={adapter.powered ? 'Power off Bluetooth radio' : 'Power on Bluetooth radio'}
            className={`p-2 rounded-lg border cursor-pointer ${
              adapter.powered
                ? 'border-emerald-500/30 bg-emerald-500/10 text-emerald-600 dark:text-emerald-400 hover:bg-emerald-500/20'
                : 'border-rose-500/30 bg-rose-500/10 text-rose-500 hover:bg-rose-500/20'
            }`}
          >
            <Power className="w-4 h-4" />
          </button>

          <button
            onClick={onToggleTheme}
            type="button"
            role="switch"
            aria-checked={darkMode}
            title={`Switch to ${darkMode ? 'day' : 'night'} theme`}
            aria-label={`Switch to ${darkMode ? 'day' : 'night'} theme`}
            className="pb-theme-toggle"
          >
            <span className={`pb-theme-icon ${!darkMode ? 'is-active' : ''}`} aria-hidden="true">
              <Sun className="w-3.5 h-3.5" />
            </span>
            <span className={`pb-theme-track ${darkMode ? 'is-night' : ''}`} aria-hidden="true">
              <span className="pb-theme-thumb" />
            </span>
            <span className={`pb-theme-icon ${darkMode ? 'is-active' : ''}`} aria-hidden="true">
              <Moon className="w-3.5 h-3.5" />
            </span>
            <span className="pb-theme-label">{darkMode ? 'Night' : 'Day'}</span>
          </button>
        </div>
      </div>
    </header>
  );
}
