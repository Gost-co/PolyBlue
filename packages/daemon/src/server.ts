import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import cors from 'cors';
import express, { type NextFunction, type Request, type Response } from 'express';
import { WebSocketServer, WebSocket } from 'ws';
import type { DriverMode, ServerEvent } from '@polyblue/shared';
import { PolyBlueEngine } from './engine/connection-manager.js';

import { moduleDir } from './dirname.js';

const __dirname = moduleDir(import.meta.url);

export interface ServerOptions {
  host?: string;
  port?: number;
  dataDir?: string;
  forcedDriver?: DriverMode;
  serveUi?: boolean;
}

export interface RunningPolyBlueServer {
  engine: PolyBlueEngine;
  httpServer: http.Server;
  wss: WebSocketServer;
  port: number;
  close: () => Promise<void>;
}

function asyncRoute(fn: (req: Request, res: Response, next: NextFunction) => Promise<void>) {
  return (req: Request, res: Response, next: NextFunction) => {
    fn(req, res, next).catch(next);
  };
}

function paramStr(value: string | string[] | undefined): string {
  // Express has already URL-decoded route params. Decoding again corrupts
  // ids containing literal '%' sequences and throws URIError on malformed
  // input, so take the param as-is.
  const raw = Array.isArray(value) ? value[0] : value;
  return raw ?? '';
}

function isPrivateOrLoopbackHost(hostname: string): boolean {
  const host = hostname.toLowerCase();
  if (host === 'localhost' || host === '::1' || host === '[::1]') return true;
  const ipv4 = host.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (ipv4) {
    const a = Number(ipv4[1]);
    const b = Number(ipv4[2]);
    if (a === 127 || a === 10) return true;
    if (a === 192 && b === 168) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    return false;
  }
  // LAN mDNS / router hostnames on the local network.
  return host.endsWith('.local') || host.endsWith('.lan') || host.endsWith('.home');
}

function parseDeviceIdArray(raw: unknown): string[] {
  if (!Array.isArray(raw)) return [];
  return raw.filter((item): item is string => typeof item === 'string' && item.trim().length > 0);
}

function isLoopbackAddress(addr: string | undefined): boolean {
  if (!addr) return true;
  return addr === '127.0.0.1' || addr === '::1' || addr === '::ffff:127.0.0.1';
}

export async function createPolyBlueServer(options?: ServerOptions): Promise<RunningPolyBlueServer> {
  const host = options?.host ?? process.env.POLYBLUE_HOST ?? '0.0.0.0';
  const port = options?.port ?? Number.parseInt(process.env.POLYBLUE_PORT ?? '4720', 10);
  const engine = new PolyBlueEngine({
    dataDir: options?.dataDir,
    port,
    forcedDriver: options?.forcedDriver
  });

  await engine.initialize();

  const app = express();
  // Restrict CORS to same-host / loopback / private-LAN origins. The previous
  // wide-open cors() let any website the user visited call the local daemon.
  // Native clients (curl, CLI, desktop shell) send no Origin and pass through.
  app.use(
    cors((req, callback) => {
      const origin = req.headers.origin;
      if (!origin) {
        callback(null, { origin: true });
        return;
      }
      let allowed = false;
      try {
        const url = new URL(origin);
        const reqHost = (req.headers.host ?? '').split(':')[0];
        allowed = url.hostname === reqHost || isPrivateOrLoopbackHost(url.hostname);
      } catch {
        allowed = false;
      }
      callback(null, { origin: allowed });
    })
  );
  app.use(express.json({ limit: '1mb' }));

  // Basic hardening + never cache API responses.
  app.use((req, res, next) => {
    res.setHeader('X-Content-Type-Options', 'nosniff');
    res.setHeader('Referrer-Policy', 'no-referrer');
    if (req.path.startsWith('/api')) {
      res.setHeader('Cache-Control', 'no-store');
    }
    next();
  });

  // Enforce LAN Companion Remote access setting (always permits localhost & local reverse proxies)
  app.use((req, res, next) => {
    if (!engine.getSettings().lanRemoteEnabled && !isLoopbackAddress(req.socket.remoteAddress)) {
      res.status(403).json({ error: 'LAN Companion Remote is disabled in PolyBlue Settings.' });
      return;
    }
    next();
  });

  // ---- Health & Snapshot ----
  app.get(
    '/api/health',
    asyncRoute(async (_req, res) => {
      const snap = await engine.getSnapshot();
      res.json({
        ok: true,
        driver: snap.adapter.driver,
        activeLinks: snap.adapter.activeLinks,
        syncLocked: snap.sync.syncLocked,
        uptimeSec: snap.diagnostics.uptimeSec
      });
    })
  );

  app.get(
    '/api/state',
    asyncRoute(async (_req, res) => {
      res.json(await engine.getSnapshot());
    })
  );

  // ---- Adapter Controls ----
  app.post(
    '/api/adapter/power',
    asyncRoute(async (req, res) => {
      const powered = Boolean(req.body?.powered);
      const adapter = await engine.setAdapterPower(powered);
      res.json(adapter);
    })
  );

  app.post(
    '/api/scan/start',
    asyncRoute(async (req, res) => {
      const durationMs =
        typeof req.body?.durationMs === 'number' && Number.isFinite(req.body.durationMs)
          ? req.body.durationMs
          : 8000;
      const adapter = await engine.startScan(durationMs);
      res.json(adapter);
    })
  );

  app.post(
    '/api/scan/stop',
    asyncRoute(async (_req, res) => {
      const adapter = await engine.stopScan();
      res.json(adapter);
    })
  );

  // ---- Simultaneous Multi-Device Connection Controls ----
  app.post(
    '/api/devices/connect-multi',
    asyncRoute(async (req, res) => {
      const ids = parseDeviceIdArray(req.body?.deviceIds);
      const result = await engine.connectMany(ids);
      res.json(result);
    })
  );

  app.post(
    '/api/devices/disconnect-multi',
    asyncRoute(async (req, res) => {
      const ids = parseDeviceIdArray(req.body?.deviceIds);
      await engine.disconnectMany(ids);
      res.json({ ok: true });
    })
  );

  app.post(
    '/api/devices/external',
    asyncRoute(async (req, res) => {
      const { id, name } = req.body ?? {};
      if (typeof id !== 'string' || typeof name !== 'string' || !id.trim() || !name.trim()) {
        res.status(400).json({ error: 'id and name are required' });
        return;
      }
      const device = await engine.registerExternalDevice(req.body);
      res.status(201).json(device);
    })
  );

  app.post(
    '/api/devices/:id/connect',
    asyncRoute(async (req, res) => {
      const id = paramStr(req.params.id);
      const result = await engine.connectMany([id]);
      if (result.failed.length > 0) {
        res.status(400).json({ error: result.failed[0].error });
        return;
      }
      res.json(result);
    })
  );

  app.post(
    '/api/devices/:id/disconnect',
    asyncRoute(async (req, res) => {
      const id = paramStr(req.params.id);
      await engine.disconnectMany([id]);
      res.json({ ok: true });
    })
  );

  app.post(
    '/api/devices/:id/pair',
    asyncRoute(async (req, res) => {
      const id = paramStr(req.params.id);
      const dev = await engine.pairDevice(id);
      res.json(dev);
    })
  );

  app.delete(
    '/api/devices/:id',
    asyncRoute(async (req, res) => {
      const id = paramStr(req.params.id);
      await engine.removeDevice(id);
      res.json({ ok: true });
    })
  );

  app.patch(
    '/api/devices/:id',
    asyncRoute(async (req, res) => {
      const id = paramStr(req.params.id);
      const updated = await engine.updateDeviceAudio(id, req.body ?? {});
      res.json(updated);
    })
  );

  // ---- Zero-Drift Audio Sync Controls ----
  app.patch(
    '/api/sync',
    asyncRoute(async (req, res) => {
      const sync = await engine.updateSyncConfig(req.body ?? {});
      res.json(sync);
    })
  );

  app.post(
    '/api/sync/auto-align',
    asyncRoute(async (_req, res) => {
      const sync = await engine.autoAlignAll();
      res.json(sync);
    })
  );

  // ---- Device Groups ("Scenes") ----
  app.post(
    '/api/groups',
    asyncRoute(async (req, res) => {
      const { name, description, accent, members } = req.body ?? {};
      if (typeof name !== 'string' || !name.trim() || !Array.isArray(members) || members.length === 0) {
        res.status(400).json({ error: 'name and non-empty members array are required' });
        return;
      }
      const created = engine.createGroup({
        name: name.trim(),
        description: typeof description === 'string' ? description.trim() : '',
        accent: ['cyan', 'emerald', 'violet', 'amber', 'rose'].includes(accent) ? accent : 'cyan',
        members
      });
      res.status(201).json(created);
    })
  );

  app.post(
    '/api/groups/:id/activate',
    asyncRoute(async (req, res) => {
      const exclusive = Boolean(req.body?.exclusive);
      const group = await engine.activateGroup(paramStr(req.params.id), exclusive);
      res.json(group);
    })
  );

  app.delete(
    '/api/groups/:id',
    asyncRoute(async (req, res) => {
      engine.deleteGroup(paramStr(req.params.id));
      res.json({ ok: true });
    })
  );

  // ---- Settings & Config Export/Import ----
  app.patch(
    '/api/settings',
    asyncRoute(async (req, res) => {
      const settings = await engine.updateSettings(req.body ?? {});
      res.json(settings);
    })
  );

  app.get('/api/config/export', (_req, res) => {
    res.json(engine.exportConfig());
  });

  app.post(
    '/api/config/import',
    asyncRoute(async (req, res) => {
      const snap = await engine.importConfig(req.body ?? {});
      res.json(snap);
    })
  );

  app.post(
    '/api/config/reset',
    asyncRoute(async (_req, res) => {
      const snap = await engine.resetToDefaults();
      res.json(snap);
    })
  );

  // ---- Production UI Static Serving ----
  if (options?.serveUi !== false) {
    // Resolve the built UI across layouts: repo dev (packages/ui/dist),
    // the Electron shell (POLYBLUE_UI_DIR / resources/ui/dist), and a
    // bundled single-file daemon.
    const candidates = [
      process.env.POLYBLUE_UI_DIR,
      path.resolve(__dirname, '../../ui/dist'),
      path.resolve(__dirname, '../ui/dist'),
      path.resolve(__dirname, '../../../ui/dist'),
      path.resolve((process as NodeJS.Process & { resourcesPath?: string }).resourcesPath ?? '', 'ui/dist')
    ].filter((candidate): candidate is string => Boolean(candidate));
    const uiDist = candidates.find((candidate) => fs.existsSync(path.join(candidate, 'index.html')));
    if (uiDist) {
      app.use(express.static(uiDist));
      app.get('*', (req, res, next) => {
        if (req.path.startsWith('/api') || req.path.startsWith('/ws')) {
          next();
          return;
        }
        res.sendFile(path.join(uiDist, 'index.html'));
      });
    }
  }

  // Error handler — preserve useful status codes instead of 400-for-everything.
  app.use((err: Error & { status?: number }, _req: Request, res: Response, _next: NextFunction) => {
    if (res.headersSent) return;
    const message = err.message || 'Internal daemon error';
    const status =
      typeof err.status === 'number' && err.status >= 400 && err.status < 600
        ? err.status
        : /not found/i.test(message)
          ? 404
          : 400;
    res.status(status).json({ error: message });
  });

  const httpServer = http.createServer(app);
  const wss = new WebSocketServer({ server: httpServer, path: '/ws' });

  // Heartbeat: ping clients every 30s and terminate sockets that stop
  // ponging, so dead tabs/phones don't linger in wss.clients forever.
  const aliveSockets = new WeakSet<WebSocket>();
  const heartbeat = setInterval(() => {
    for (const client of wss.clients) {
      if (!aliveSockets.has(client)) {
        client.terminate();
        continue;
      }
      aliveSockets.delete(client);
      client.ping();
    }
  }, 30_000);
  heartbeat.unref?.();

  wss.on('connection', async (socket: WebSocket, req) => {
    aliveSockets.add(socket);
    socket.on('pong', () => aliveSockets.add(socket));
    if (!engine.getSettings().lanRemoteEnabled && !isLoopbackAddress(req.socket.remoteAddress)) {
      socket.close(1008, 'LAN Companion Remote disabled');
      return;
    }
    try {
      const snapshot = await engine.getSnapshot();
      const event: ServerEvent = { type: 'snapshot', payload: snapshot };
      if (socket.readyState === WebSocket.OPEN) {
        socket.send(JSON.stringify(event));
      }
    } catch {
      // Ignore closed socket
    }
  });

  const onEngineEvent = (event: ServerEvent) => {
    const serialized = JSON.stringify(event);
    for (const client of wss.clients) {
      if (client.readyState === WebSocket.OPEN) {
        client.send(serialized);
      }
    }
  };
  engine.on('event', onEngineEvent);

  const boundPort = await new Promise<number>((resolve, reject) => {
    httpServer.once('error', reject);
    httpServer.listen(port, host, () => {
      const addr = httpServer.address();
      resolve(typeof addr === 'object' && addr ? addr.port : port);
    });
  });

  return {
    engine,
    httpServer,
    wss,
    port: boundPort,
    close: async () => {
      clearInterval(heartbeat);
      engine.off('event', onEngineEvent);
      await engine.shutdown();
      for (const client of wss.clients) {
        client.terminate();
      }
      await new Promise<void>((resolve) => wss.close(() => resolve()));
      await new Promise<void>((resolve) => httpServer.close(() => resolve()));
    }
  };
}
