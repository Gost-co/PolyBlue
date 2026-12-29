const { app, BrowserWindow, Menu, Tray, dialog, nativeImage, shell } = require('electron');
const { spawn } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const DAEMON_PORT = process.env.POLYBLUE_PORT || '4720';
const DAEMON_TOKEN = process.env.POLYBLUE_API_TOKEN || process.env.POLYBLUE_TOKEN || '';
const EXTERNAL_UI_URL = process.env.POLYBLUE_UI_URL || null;
const APP_URL = EXTERNAL_UI_URL || `http://127.0.0.1:${DAEMON_PORT}`;
const APP_ORIGIN = (() => {
  try {
    return new URL(APP_URL).origin;
  } catch {
    return APP_URL;
  }
})();

function daemonRequest(pathname, init = {}) {
  const headers = { ...(init.headers || {}) };
  if (DAEMON_TOKEN) headers['X-PolyBlue-Token'] = DAEMON_TOKEN;
  return fetch(`http://127.0.0.1:${DAEMON_PORT}${pathname}`, { ...init, headers });
}

let mainWindow = null;
let tray = null;
let daemonProc = null;
let daemonOwned = false;
let daemonRestarts = 0;
let isQuitting = false;
let loadRetries = 0;

// ---------------------------------------------------------------------------
// Daemon lifecycle
// ---------------------------------------------------------------------------

/**
 * Locate the daemon entry point across layouts:
 *  1. explicit POLYBLUE_DAEMON_ENTRY override
 *  2. packaged app: extraResources/daemon/index.js (esbuild bundle)
 *  3. repo dev: bundled daemon (dist-daemon) or the tsc build (../daemon/dist)
 */
function resolveDaemonEntry() {
  const candidates = [
    process.env.POLYBLUE_DAEMON_ENTRY,
    process.resourcesPath ? path.join(process.resourcesPath, 'daemon', 'index.js') : null,
    path.join(__dirname, 'dist-daemon', 'index.js'),
    path.resolve(__dirname, '../daemon/dist/index.js')
  ].filter(Boolean);
  return candidates.find((candidate) => fs.existsSync(candidate)) || null;
}

function resolveUiDir() {
  if (process.env.POLYBLUE_UI_DIR) return process.env.POLYBLUE_UI_DIR;
  const candidates = [
    process.resourcesPath ? path.join(process.resourcesPath, 'ui', 'dist') : null,
    path.resolve(__dirname, '../ui/dist')
  ].filter(Boolean);
  return candidates.find((candidate) => fs.existsSync(path.join(candidate, 'index.html'))) || null;
}

async function daemonHealthy() {
  try {
    const res = await daemonRequest('/api/health', {
      signal: AbortSignal.timeout(900)
    });
    return res.ok;
  } catch {
    return false;
  }
}

async function waitForDaemon(retries = 40, delayMs = 300) {
  for (let i = 0; i < retries; i++) {
    if (await daemonHealthy()) return true;
    await new Promise((resolve) => setTimeout(resolve, delayMs));
  }
  return false;
}

function startEmbeddedDaemon() {
  const entry = resolveDaemonEntry();
  if (!entry) {
    console.error('[polyblue-desktop] No daemon build found. Run `npm run build` or `npm run bundle:daemon` first.');
    return false;
  }
  const uiDir = resolveUiDir();
  daemonOwned = true;
  // process.execPath is the Electron binary; ELECTRON_RUN_AS_NODE makes it
  // behave as plain Node so the daemon entry runs headlessly. (Omitting this
  // was why the desktop shell spawned a second Electron app instead.)
  daemonProc = spawn(process.execPath, [entry], {
    env: {
      ...process.env,
      ELECTRON_RUN_AS_NODE: '1',
      POLYBLUE_HOST: '127.0.0.1',
      POLYBLUE_PORT: DAEMON_PORT,
      ...(uiDir ? { POLYBLUE_UI_DIR: uiDir } : {})
    },
    stdio: ['ignore', 'pipe', 'pipe']
  });
  daemonProc.stdout?.on('data', (chunk) => process.stdout.write(`[daemon] ${chunk}`));
  daemonProc.stderr?.on('data', (chunk) => process.stderr.write(`[daemon] ${chunk}`));
  daemonProc.on('error', (err) => console.error('[polyblue-desktop] failed to spawn daemon:', err.message));
  daemonProc.on('exit', (code, signal) => {
    console.error(`[polyblue-desktop] daemon exited (code=${code} signal=${signal})`);
    daemonProc = null;
    if (isQuitting || !daemonOwned) return;
    // Supervise: restart a crashed daemon a few times so the UI recovers.
    if (daemonRestarts < 3) {
      daemonRestarts += 1;
      console.error(`[polyblue-desktop] restarting daemon (attempt ${daemonRestarts}/3)…`);
      setTimeout(() => {
        if (isQuitting) return;
        if (startEmbeddedDaemon()) {
          void waitForDaemon().then((ok) => {
            if (ok) loadAppUrl();
          });
        }
      }, 1500);
    }
  });
  return true;
}

function stopEmbeddedDaemon() {
  if (!daemonProc) return;
  const proc = daemonProc;
  daemonProc = null;
  proc.kill('SIGTERM');
  setTimeout(() => {
    try {
      proc.kill('SIGKILL');
    } catch {
      // already gone
    }
  }, 2500).unref?.();
}

// ---------------------------------------------------------------------------
// Window
// ---------------------------------------------------------------------------

function loadAppUrl() {
  if (!mainWindow || mainWindow.isDestroyed()) return;
  loadRetries = 0;
  void mainWindow.loadURL(APP_URL);
}

function createWindow() {
  const iconPath = path.join(__dirname, 'assets', 'icon.png');
  mainWindow = new BrowserWindow({
    width: 1440,
    height: 960,
    minWidth: 1024,
    minHeight: 680,
    show: false,
    backgroundColor: '#080a0f',
    // Windows 11 acrylic backdrop behind the app surface (ignored elsewhere).
    backgroundMaterial: process.platform === 'win32' ? 'acrylic' : undefined,
    title: 'PolyBlue Studio',
    icon: fs.existsSync(iconPath) ? iconPath : undefined,
    autoHideMenuBar: true,
    webPreferences: {
      preload: path.join(__dirname, 'preload.js'),
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      // Keep telemetry animations smooth even when the window is unfocused.
      backgroundThrottling: false
    }
  });

  // Gentle fade-in on first show — flagship apps never pop in abruptly.
  mainWindow.once('ready-to-show', () => {
    if (!mainWindow || mainWindow.isDestroyed()) return;
    mainWindow.setOpacity(0);
    mainWindow.show();
    let opacity = 0;
    const fade = setInterval(() => {
      if (!mainWindow || mainWindow.isDestroyed()) {
        clearInterval(fade);
        return;
      }
      opacity = Math.min(1, opacity + 0.12);
      mainWindow.setOpacity(opacity);
      if (opacity >= 1) clearInterval(fade);
    }, 16);
  });

  // Keep navigation inside the app; send everything else to the system browser.
  mainWindow.webContents.on('will-navigate', (event, url) => {
    try {
      if (new URL(url).origin !== APP_ORIGIN) {
        event.preventDefault();
        void shell.openExternal(url);
      }
    } catch {
      event.preventDefault();
    }
  });
  mainWindow.webContents.setWindowOpenHandler(({ url }) => {
    void shell.openExternal(url);
    return { action: 'deny' };
  });

  // If the daemon is momentarily unavailable, retry the load a few times
  // instead of stranding the user on Electron's error page.
  mainWindow.webContents.on('did-fail-load', (_event, errorCode, _desc, _val, isMainFrame) => {
    if (!isMainFrame || errorCode === -3) return; // ignore aborted loads
    if (loadRetries < 6) {
      loadRetries += 1;
      setTimeout(loadAppUrl, 1200);
    }
  });

  mainWindow.on('close', (event) => {
    if (!isQuitting && tray) {
      event.preventDefault();
      mainWindow?.hide();
    }
  });
  mainWindow.on('closed', () => {
    mainWindow = null;
  });

  void mainWindow.loadURL(APP_URL);
}

function showWindow() {
  if (!mainWindow || mainWindow.isDestroyed()) {
    createWindow();
    return;
  }
  if (mainWindow.isMinimized()) mainWindow.restore();
  mainWindow.show();
  mainWindow.focus();
}

// ---------------------------------------------------------------------------
// Tray & menu
// ---------------------------------------------------------------------------

function trayIcon() {
  const candidates = [
    path.join(__dirname, 'assets', 'tray@2x.png'),
    path.join(__dirname, 'assets', 'tray.png'),
    path.join(__dirname, 'assets', 'icon.png')
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) {
      const image = nativeImage.createFromPath(candidate);
      if (!image.isEmpty()) return image;
    }
  }
  return nativeImage.createEmpty();
}

function createTray() {
  try {
    const icon = trayIcon();
    tray = new Tray(icon);
  } catch (err) {
    console.error('[polyblue-desktop] tray unavailable:', err.message);
    tray = null;
    return;
  }
  tray.setToolTip('PolyBlue — Multi-Device Bluetooth Studio');
  // A text title keeps the tray visible on macOS even with template images.
  if (process.platform === 'darwin') tray.setTitle('PolyBlue');

  const menu = Menu.buildFromTemplate([
    { label: 'Open PolyBlue Studio', click: showWindow },
    {
      label: 'Auto-Align Audio Sync',
      click: () => {
        void daemonRequest('/api/sync/auto-align', { method: 'POST' }).catch(() => {});
      }
    },
    { type: 'separator' },
    {
      label: 'Quit PolyBlue',
      click: () => {
        isQuitting = true;
        app.quit();
      }
    }
  ]);
  tray.setContextMenu(menu);
  tray.on('double-click', showWindow);
  tray.on('click', showWindow);
}

function createAppMenu() {
  const template = [];
  if (process.platform === 'darwin') {
    template.push({
      label: app.name,
      submenu: [
        { role: 'about' },
        { type: 'separator' },
        { role: 'services' },
        { type: 'separator' },
        { role: 'hide' },
        { role: 'hideOthers' },
        { role: 'unhide' },
        { type: 'separator' },
        { role: 'quit' }
      ]
    });
  }
  template.push(
    {
      label: 'File',
      submenu: [{ label: 'Reload Studio', accelerator: 'CmdOrCtrl+R', click: loadAppUrl }]
    },
    {
      label: 'Edit',
      submenu: [{ role: 'undo' }, { role: 'redo' }, { type: 'separator' }, { role: 'cut' }, { role: 'copy' }, { role: 'paste' }]
    },
    { label: 'Window', submenu: [{ role: 'minimize' }, { role: 'zoom' }] }
  );
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

// ---------------------------------------------------------------------------
// App lifecycle
// ---------------------------------------------------------------------------

const gotLock = app.requestSingleInstanceLock();
if (!gotLock) {
  app.quit();
} else {
  app.on('second-instance', showWindow);

  app.whenReady().then(async () => {
    if (process.platform === 'win32') {
      app.setAppUserModelId('com.gost.polyblue');
    }
    createAppMenu();

    // Reuse an already-running daemon (e.g. `npm run dev`) instead of
    // fighting it for the port; otherwise spawn and supervise our own.
    const alreadyRunning = await daemonHealthy();
    if (!alreadyRunning && !EXTERNAL_UI_URL) {
      startEmbeddedDaemon();
    }

    const healthy = EXTERNAL_UI_URL ? true : await waitForDaemon();
    if (!healthy) {
      const { response } = await dialog.showMessageBox({
        type: 'error',
        title: 'PolyBlue Engine Failed to Start',
        message: 'The PolyBlue daemon did not become ready in time.',
        detail: `It should be listening on http://127.0.0.1:${DAEMON_PORT}. Check the terminal for daemon errors, then try again.`,
        buttons: ['Retry', 'Quit'],
        defaultId: 0,
        cancelId: 1
      });
      if (response === 1) {
        isQuitting = true;
        app.quit();
        return;
      }
      startEmbeddedDaemon();
      await waitForDaemon(20);
    } else if (daemonOwned) {
      daemonRestarts = 0;
    }

    createWindow();
    createTray();
  });

  app.on('activate', showWindow);

  app.on('window-all-closed', () => {
    // With a tray, the app lives in the menu bar; without one (or on
    // macOS conventions) follow platform norms.
    if (!tray && process.platform !== 'darwin') {
      app.quit();
    }
  });

  app.on('before-quit', () => {
    isQuitting = true;
    stopEmbeddedDaemon();
  });
}
