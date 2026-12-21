import {
  Activity,
  ArrowRight,
  Battery,
  BatteryCharging,
  Bluetooth,
  Check,
  CircleHelp,
  Headphones,
  Info,
  Radio,
  ScanLine,
  ShieldCheck,
  Volume2,
  Waves
} from 'lucide-react';
import type { BluetoothDevice, PolyBlueSnapshot } from '@polyblue/shared';
import { DeviceIcon, SignalBars } from './DeviceIcon';

interface HomeDashboardProps {
  snapshot: PolyBlueSnapshot;
  onScan: () => void;
  onInspectDevice: (device: BluetoothDevice) => void;
  onDisconnectMany: (ids: string[]) => void;
  onAutoAlign: () => void;
  onOpenDevices: () => void;
  onOpenSyncStudio: () => void;
}

function DeviceCard({ device, onInspect }: { device: BluetoothDevice; onInspect: () => void }) {
  const battery = device.batteryLevel;
  const lowBattery = battery !== null && battery <= 20;

  return (
    <article className="pb-home-device">
      <button type="button" className="pb-home-device-main" onClick={onInspect} aria-label={`Inspect ${device.alias || device.name}`}>
        <span className={`pb-home-device-art pb-home-device-art-${device.category}`}>
          <DeviceIcon category={device.category} className="w-9 h-9" />
          <span className="pb-home-device-live" title="Connected" />
        </span>
        <span className="pb-home-device-name" title={device.alias || device.name}>{device.alias || device.name}</span>
        <span className="pb-home-device-vendor">{device.vendor}</span>
      </button>
      <div className="pb-home-device-meta">
        {battery !== null ? (
          <span className={`pb-home-battery ${lowBattery ? 'is-low' : ''}`} title={device.charging ? 'Charging' : 'Battery level'}>
            {device.charging ? <BatteryCharging className="w-4 h-4" /> : <Battery className="w-4 h-4" />}
            {battery}%
          </span>
        ) : (
          <span className="pb-home-device-transport"><Bluetooth className="w-3.5 h-3.5" /> {device.transport}</span>
        )}
        <span className="pb-home-signal"><SignalBars rssi={device.rssi} /><span>{device.rssi} dBm</span></span>
      </div>
      {device.audio.supportsAudio && (
        <div className="pb-home-codec-row">
          <span>{device.audio.codec.replaceAll('_', ' ')}</span>
          <span>{Math.round(device.audio.effectiveLatencyMs)} ms</span>
        </div>
      )}
      <div className="pb-home-device-footer">
        <span className="pb-home-connected-label"><Check className="w-3.5 h-3.5" /> Connected</span>
        <span className="pb-home-link-quality">Link {Math.round(device.linkQuality)}%</span>
      </div>
    </article>
  );
}

export function HomeDashboard({
  snapshot,
  onScan,
  onInspectDevice,
  onDisconnectMany,
  onAutoAlign,
  onOpenDevices,
  onOpenSyncStudio
}: HomeDashboardProps) {
  const { adapter, sync, devices } = snapshot;
  const connected = devices.filter((device) => device.connected);
  const audioDevices = connected.filter((device) => device.audio.supportsAudio);
  const connectedIds = connected.map((device) => device.id);
  const syncTone = audioDevices.length === 0 ? 'is-idle' : sync.syncLocked ? 'is-locked' : 'is-drift';

  return (
    <div className="pb-home-page pb-fade-up">
      <section className="pb-home-intro">
        <div className="pb-home-brand-lockup">
          <div className="pb-home-brand-mark"><Bluetooth className="w-9 h-9" strokeWidth={1.8} /></div>
          <div>
            <div className="pb-home-eyebrow"><span className={`pb-home-status-dot ${adapter.powered ? 'is-on' : ''}`} /> LOCAL BLUETOOTH CONTROL</div>
            <h2>PolyBlue</h2>
            <p>Connect your audio, keep every output together.</p>
          </div>
        </div>
        <div className="pb-home-intro-actions">
          <div className="pb-home-local-badge"><ShieldCheck className="w-4 h-4" /> Runs on this device</div>
          <button type="button" className="pb-home-scan" onClick={onScan} disabled={!adapter.powered || adapter.discovering}>
            <ScanLine className={`w-4 h-4 ${adapter.discovering ? 'animate-pulse' : ''}`} />
            {adapter.discovering ? 'Scanning…' : 'Scan devices'}
          </button>
        </div>
      </section>

      <section className="pb-home-connected" aria-labelledby="home-connected-title">
        <div className="pb-home-section-head">
          <div className="pb-home-section-title">
            <span className="pb-home-section-indicator" />
            <div>
              <h3 id="home-connected-title">Connected devices <span>({connected.length})</span></h3>
              <p>{connected.length ? `${audioDevices.length} audio output${audioDevices.length === 1 ? '' : 's'} active` : 'Your connected devices will appear here.'}</p>
            </div>
          </div>
          <div className="pb-home-section-actions">
            <button type="button" className="pb-home-text-action" onClick={onOpenDevices}>All devices <ArrowRight className="w-3.5 h-3.5" /></button>
            <button type="button" className="pb-home-outline-action" onClick={() => onDisconnectMany(connectedIds)} disabled={!connected.length}>
              <Bluetooth className="w-4 h-4" /> Disconnect all
            </button>
          </div>
        </div>

        {connected.length ? (
          <div className="pb-home-device-grid">
            {connected.slice(0, 6).map((device) => (
              <DeviceCard key={device.id} device={device} onInspect={() => onInspectDevice(device)} />
            ))}
            {connected.length > 6 && (
              <button type="button" className="pb-home-more-devices" onClick={onOpenDevices}>
                <span>+{connected.length - 6}</span><span>more connected</span><ArrowRight className="w-4 h-4" />
              </button>
            )}
          </div>
        ) : (
          <div className="pb-home-empty">
            <span className="pb-home-empty-icon"><Bluetooth className="w-6 h-6" /></span>
            <div><strong>No connected devices yet</strong><p>Scan nearby Bluetooth devices to get started.</p></div>
            <button type="button" className="pb-home-scan" onClick={onScan} disabled={!adapter.powered}><ScanLine className="w-4 h-4" /> Scan nearby</button>
          </div>
        )}
      </section>

      <section className="pb-home-sync" aria-labelledby="home-sync-title">
        <div className="pb-home-sync-art" aria-hidden="true"><Waves className="w-7 h-7" /></div>
        <div className="pb-home-sync-main">
          <div className="pb-home-sync-topline">
            <span className="pb-home-sync-kicker"><Volume2 className="w-3.5 h-3.5" /> AUDIO SYNCHRONIZATION</span>
            <span className={`pb-home-sync-state ${syncTone}`}><span />{audioDevices.length === 0 ? 'Awaiting outputs' : sync.syncLocked ? 'In sync' : 'Needs alignment'}</span>
          </div>
          <h3 id="home-sync-title">Your audio, together.</h3>
          <p>{audioDevices.length ? `${audioDevices.length} output${audioDevices.length === 1 ? '' : 's'} share one playback clock.` : 'Connect an audio device to start synchronized playback.'}</p>
          <div className="pb-home-sync-stats">
            <span><strong>{audioDevices.length ? sync.maxPhaseErrorMs.toFixed(1) : '—'}{audioDevices.length > 0 && <small> ms</small>}</strong><small>phase difference</small></span>
            <span><strong>{audioDevices.length ? sync.masterTargetLatencyMs.toFixed(0) : '—'}{audioDevices.length > 0 && <small> ms</small>}</strong><small>target latency</small></span>
            <span><strong>{sync.safetyBufferMs.toFixed(0)}<small> ms</small></strong><small>safety buffer</small></span>
          </div>
          <div className="pb-home-output-list">
            {audioDevices.slice(0, 4).map((device) => (
              <button type="button" key={device.id} onClick={() => onInspectDevice(device)} title={`Inspect ${device.alias || device.name}`}>
                <Headphones className="w-3.5 h-3.5" />
                <span>{device.alias || device.name}</span>
                <span className="pb-home-output-phase">Δ {device.audio.phaseDeltaMs.toFixed(1)} ms</span>
              </button>
            ))}
          </div>
        </div>
        <div className="pb-home-sync-actions">
          <button type="button" className="pb-home-align-button" onClick={onAutoAlign} disabled={!audioDevices.length}>
            <Activity className="w-4 h-4" /> Align outputs
          </button>
          <button type="button" className="pb-home-secondary-button" onClick={onOpenSyncStudio}>Open Sync Studio <ArrowRight className="w-3.5 h-3.5" /></button>
          <div className="pb-home-driver-label"><Radio className="w-3.5 h-3.5" /> {adapter.driver === 'virtual' ? 'Virtual driver' : `${adapter.driver} driver`}</div>
        </div>
      </section>

      <div className="pb-home-footnote"><Info className="w-3.5 h-3.5" /><span>PolyBlue manages local Bluetooth connections. Music playback stays in your chosen audio app.</span><button type="button" onClick={onOpenDevices} aria-label="Learn about device management"><CircleHelp className="w-3.5 h-3.5" /></button></div>
    </div>
  );
}

export function AboutPanel() {
  return (
    <section className="pb-about-page pb-fade-up">
      <div className="pb-about-mark"><Bluetooth className="w-8 h-8" /></div>
      <p className="pb-home-eyebrow">ABOUT POLYBLUE</p>
      <h2>Bluetooth audio,<br /><span>without the friction.</span></h2>
      <p className="pb-about-copy">PolyBlue helps you connect headphones, speakers and other Bluetooth devices at the same time, then keeps supported audio outputs aligned to a shared clock.</p>
      <div className="pb-about-facts">
        <div><ShieldCheck className="w-4 h-4" /><span>Local-first by design</span></div>
        <div><Waves className="w-4 h-4" /><span>Live sync monitoring</span></div>
        <div><Radio className="w-4 h-4" /><span>One control surface for your radio links</span></div>
      </div>
      <p className="pb-about-note">No account required. No cloud audio routing. Your device state stays with your local PolyBlue engine.</p>
    </section>
  );
}
