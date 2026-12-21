import {
  AlertTriangle,
  Bluetooth,
  BluetoothConnected,
  House,
  Info,
  Layers,
  Play,
  Radar,
  Settings,
  Sliders,
  Terminal
} from 'lucide-react';
import type { PolyBlueSnapshot } from '@polyblue/shared';
import type { ActivityLogEntry } from '../hooks/usePolyBlue';

export type NavTab = 'home' | 'devices' | 'sync' | 'radar' | 'groups' | 'diagnostics' | 'about';

interface SidebarProps {
  activeTab: NavTab;
  onSelectTab: (tab: NavTab) => void;
  snapshot: PolyBlueSnapshot;
  logs: ActivityLogEntry[];
  onActivateGroup: (id: string) => void;
}

export const NAV_ITEMS: Array<{ id: NavTab; label: string; desc: string; shortcut: string; icon: typeof BluetoothConnected }> = [
  { id: 'home', label: 'Home', desc: 'Connection overview', shortcut: 'H', icon: House },
  { id: 'devices', label: 'Devices', desc: 'Multi-connect hub', shortcut: '1', icon: BluetoothConnected },
  { id: 'sync', label: 'Sync Studio', desc: 'Zero-drift audio', shortcut: '2', icon: Sliders },
  { id: 'radar', label: 'RF Radar', desc: 'Spatial & signal', shortcut: '3', icon: Radar },
  { id: 'groups', label: 'Scenes', desc: 'One-click presets', shortcut: '4', icon: Layers },
  { id: 'diagnostics', label: 'Settings', desc: 'Drivers, LAN & prefs', shortcut: '5', icon: Settings },
  { id: 'about', label: 'About', desc: 'PolyBlue overview', shortcut: 'A', icon: Info }
];

const ACCENT_DOT: Record<string, string> = {
  cyan: 'bg-cyan-400',
  emerald: 'bg-emerald-400',
  violet: 'bg-violet-400',
  amber: 'bg-amber-400',
  rose: 'bg-rose-400'
};

export function Sidebar({ activeTab, onSelectTab, snapshot, logs, onActivateGroup }: SidebarProps) {
  const { adapter, groups } = snapshot;
  const rfLoad = Math.max(0, Math.min(100, adapter.piconetLoadPct));

  return (
    <aside className="order-2 lg:order-1 w-full lg:w-[276px] shrink-0 border-b lg:border-b-0 lg:border-r border-slate-200 dark:border-[#1d2431] bg-white/80 dark:bg-[#0b0e14]/90 backdrop-blur-xl flex flex-col min-h-0">
      <div className="p-3 lg:p-4 lg:pb-2 space-y-5 min-h-0 lg:overflow-y-auto">
        {/* Brand (desktop chrome; the compact header shows the mark on small screens) */}
        <div className="hidden lg:flex items-center gap-3 px-1 pt-1">
          <div className="relative flex items-center justify-center w-10 h-10 rounded-[12px] bg-gradient-to-br from-sky-400/25 via-cyan-400/15 to-emerald-400/15 border border-cyan-400/30 shadow-[0_0_24px_rgb(56_189_248/0.18)]">
            <Bluetooth className="w-5 h-5 text-cyan-400" />
          </div>
          <div className="min-w-0">
            <div className="flex items-baseline gap-2">
              <span className="text-[16px] font-semibold tracking-tight text-slate-900 dark:text-white leading-none">
                PolyBlue
              </span>
              <span className="text-[10px] font-mono font-medium uppercase tracking-[0.14em] text-cyan-600 dark:text-cyan-300">
                Studio
              </span>
            </div>
            <div className="mt-1 flex items-center gap-1.5 text-[11px] text-slate-500 dark:text-slate-400 truncate">
              <span
                className={`w-1.5 h-1.5 rounded-full shrink-0 ${adapter.powered ? 'bg-emerald-400 pb-live-dot' : 'bg-rose-400'}`}
              />
              <span className="truncate">{adapter.name}</span>
            </div>
          </div>
        </div>

        {/* Primary Navigation */}
        <nav className="grid grid-cols-7 lg:grid-cols-1 gap-1" aria-label="Primary">
          {NAV_ITEMS.map((item) => {
            const Icon = item.icon;
            const active = activeTab === item.id;
            return (
              <button
                key={item.id}
                onClick={() => onSelectTab(item.id)}
                aria-current={active ? 'page' : undefined}
                className={`relative flex flex-col lg:flex-row items-center gap-1.5 lg:gap-3 px-2 lg:px-3 py-2 lg:py-2.5 rounded-xl text-left cursor-pointer ${
                  active
                    ? 'bg-cyan-500/10 text-slate-900 dark:text-white'
                    : 'text-slate-600 dark:text-slate-400 hover:bg-slate-100 dark:hover:bg-white/[0.04] hover:text-slate-900 dark:hover:text-slate-100'
                }`}
              >
                {active && (
                  <span className="absolute left-0 top-1/2 -translate-y-1/2 w-[3px] h-5 rounded-full bg-gradient-to-b from-cyan-400 to-emerald-400 hidden lg:block" />
                )}
                <span
                  className={`flex items-center justify-center w-7 h-7 lg:w-8 lg:h-8 rounded-lg shrink-0 transition-colors ${
                    active
                      ? 'bg-cyan-500/15 text-cyan-600 dark:text-cyan-300'
                      : 'bg-slate-100 dark:bg-white/[0.04] text-slate-500 dark:text-slate-400'
                  }`}
                >
                  <Icon className="w-4 h-4" />
                </span>
                <span className="min-w-0 text-center lg:text-left">
                  <span className="block text-[11px] lg:text-[13px] font-medium leading-tight">{item.label}</span>
                  <span className="hidden lg:block text-[11px] text-slate-400 dark:text-slate-500 truncate mt-0.5">
                    {item.desc}
                  </span>
                </span>
                {item.id === 'devices' && (
                  <span className="hidden lg:inline-flex ml-auto px-1.5 py-0.5 rounded-md text-[11px] font-mono bg-slate-200/70 dark:bg-white/[0.06] text-slate-600 dark:text-slate-300 border border-slate-200 dark:border-white/[0.06]">
                    {adapter.activeLinks}/{adapter.maxSimultaneousLinks}
                  </span>
                )}
                {item.id === 'sync' && (
                  <span
                    className={`hidden lg:block ml-auto w-2 h-2 rounded-full ${
                      snapshot.sync.syncLocked ? 'bg-emerald-400 pb-live-dot' : 'bg-amber-400'
                    }`}
                    title={snapshot.sync.syncLocked ? 'Sync locked' : 'Sync drift'}
                  />
                )}
                <kbd className="hidden lg:inline-flex ml-auto items-center px-1.5 py-0.5 text-[10px] font-mono rounded-md border border-slate-200 dark:border-white/[0.08] bg-white dark:bg-white/[0.04] text-slate-400">
                  {item.shortcut}
                </kbd>
              </button>
            );
          })}
        </nav>

        {/* Quick Scenes Launcher */}
        <div className="hidden lg:block space-y-2">
          <div className="flex items-center justify-between px-1">
            <span className="text-[10px] font-semibold uppercase tracking-[0.16em] text-slate-400 dark:text-slate-500">
              Quick Scenes
            </span>
            <button
              onClick={() => onSelectTab('groups')}
              className="text-[11px] font-medium text-cyan-600 dark:text-cyan-300 hover:underline cursor-pointer"
            >
              Manage
            </button>
          </div>
          <div className="space-y-1.5">
            {groups.slice(0, 4).map((group) => (
              <button
                key={group.id}
                onClick={() => onActivateGroup(group.id)}
                className="w-full group flex items-center justify-between gap-2 px-3 py-2 rounded-xl border border-slate-200/80 dark:border-white/[0.06] bg-slate-50/70 dark:bg-white/[0.025] hover:border-cyan-400/40 hover:bg-cyan-500/[0.06] transition-colors text-left cursor-pointer"
              >
                <span className="flex items-center gap-2.5 min-w-0">
                  <span className={`w-2 h-2 rounded-full shrink-0 ${ACCENT_DOT[group.accent] ?? 'bg-cyan-400'}`} />
                  <span className="min-w-0">
                    <span className="block text-xs font-medium text-slate-800 dark:text-slate-200 truncate">
                      {group.name}
                    </span>
                    <span className="block text-[10px] font-mono text-slate-500 dark:text-slate-400 mt-0.5">
                      {group.members.length} devices
                    </span>
                  </span>
                </span>
                <Play className="w-3.5 h-3.5 text-slate-400 group-hover:text-cyan-400 shrink-0 transition-colors" />
              </button>
            ))}
            {groups.length === 0 && (
              <p className="px-3 py-2 text-[11px] text-slate-500 dark:text-slate-400">No scenes yet — save one from Devices.</p>
            )}
          </div>
        </div>

        {/* Piconet RF Bandwidth Meter */}
        <div className="hidden lg:block p-3.5 rounded-2xl border border-slate-200 dark:border-white/[0.06] bg-slate-50/80 dark:bg-white/[0.025] space-y-2.5">
          <div className="flex items-center justify-between text-xs">
            <span className="font-medium text-slate-700 dark:text-slate-300">Piconet RF Load</span>
            <span className="font-mono text-[11px] text-slate-500 dark:text-slate-400">
              {rfLoad}% · {adapter.totalBitrateKbps} kbps
            </span>
          </div>
          <div className="h-1.5 rounded-full bg-slate-200 dark:bg-white/[0.07] overflow-hidden">
            <div
              style={{ width: `${rfLoad}%` }}
              className={`h-full rounded-full transition-[width] duration-500 ${
                rfLoad >= 85
                  ? 'bg-rose-500'
                  : rfLoad >= 65
                    ? 'bg-amber-400'
                    : 'bg-gradient-to-r from-cyan-400 to-emerald-400'
              }`}
            />
          </div>
          <div className="flex items-center justify-between text-[11px] font-mono text-slate-500 dark:text-slate-400">
            <span>BT {adapter.bluetoothVersion}</span>
            <span>{adapter.leAudioSupported ? 'LE Audio Ready' : 'Classic A2DP'}</span>
          </div>
          {adapter.airtimeWarning && (
            <div className="flex items-start gap-1.5 p-2 rounded-lg bg-amber-500/10 border border-amber-500/25 text-[11px] text-amber-700 dark:text-amber-300 leading-snug">
              <AlertTriangle className="w-3.5 h-3.5 shrink-0 mt-0.5" />
              <span>{adapter.airtimeWarning}</span>
            </div>
          )}
        </div>
      </div>

      {/* Live Event Stream */}
      <div className="hidden lg:block p-4 pt-2 mt-auto">
        <div className="p-3 rounded-2xl border border-slate-200 dark:border-white/[0.06] bg-slate-100/70 dark:bg-black/25 space-y-2">
          <div className="flex items-center gap-1.5 text-[10px] font-semibold uppercase tracking-[0.16em] text-slate-500 dark:text-slate-400">
            <Terminal className="w-3.5 h-3.5 text-cyan-500" />
            <span>Engine Stream</span>
          </div>
          <div className="space-y-1.5 max-h-32 overflow-y-auto pr-1" aria-live="off">
            {logs.length === 0 ? (
              <p className="text-[11px] font-mono text-slate-500 dark:text-slate-400">Ready for multi-link commands.</p>
            ) : (
              logs.slice(0, 8).map((entry) => (
                <div key={entry.id} className="text-[10.5px] font-mono leading-snug flex gap-1.5">
                  <span
                    className={`shrink-0 ${
                      entry.level === 'sync'
                        ? 'text-emerald-500'
                        : entry.level === 'error'
                          ? 'text-rose-400'
                          : entry.level === 'warn'
                            ? 'text-amber-400'
                            : 'text-cyan-500'
                    }`}
                  >
                    ●
                  </span>
                  <span className="text-slate-600 dark:text-slate-400 break-words">{entry.message}</span>
                </div>
              ))
            )}
          </div>
        </div>
      </div>
    </aside>
  );
}
