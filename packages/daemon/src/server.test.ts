import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import http from 'node:http';
import { WebSocket } from 'ws';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createPolyBlueServer, type RunningPolyBlueServer } from './server.js';

function webSocketStatus(url: string): Promise<number> {
  return new Promise((resolve, reject) => {
    const socket = new WebSocket(url);
    socket.once('unexpected-response', (_request, response) => {
      response.resume();
      resolve(response.statusCode ?? 0);
    });
    socket.once('open', () => {
      socket.close();
      resolve(101);
    });
    socket.once('error', reject);
  });
}

describe('PolyBlue HTTP server hardening', () => {
  let server: RunningPolyBlueServer;
  let tempDir: string;
  let baseUrl: string;

  beforeEach(async () => {
    tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'polyblue-server-test-'));
    server = await createPolyBlueServer({
      host: '127.0.0.1',
      port: 0,
      dataDir: tempDir,
      forcedDriver: 'virtual',
      serveUi: false
    });
    baseUrl = `http://127.0.0.1:${server.port}`;
  });

  afterEach(async () => {
    await server.close();
    fs.rmSync(tempDir, { recursive: true, force: true });
  });

  it('maps unknown devices to 404 instead of a blanket 400', async () => {
    const res = await fetch(`${baseUrl}/api/devices/${encodeURIComponent('00:00:00:00:00:00')}`, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ volume: 10 })
    });
    expect(res.status).toBe(404);
    const body = (await res.json()) as { error: string };
    expect(body.error).toMatch(/not found/i);
  });

  it('does not double-decode route params containing a literal percent sign', async () => {
    // The client sends the id "AA%BB" percent-encoded once. Express decodes
    // it to "AA%BB"; decoding again (the old behaviour) threw URIError.
    const res = await fetch(`${baseUrl}/api/devices/${encodeURIComponent('AA%BB')}`, {
      method: 'PATCH',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ volume: 10 })
    });
    expect(res.status).toBe(404);
  });

  it('only reflects same-host and loopback development origins', async () => {
    const evil = await fetch(`${baseUrl}/api/health`, {
      headers: { Origin: 'https://evil.example.com' }
    });
    expect(evil.headers.get('access-control-allow-origin')).toBeNull();

    const otherLanHost = await fetch(`${baseUrl}/api/health`, {
      headers: { Origin: 'http://192.168.1.90:5173' }
    });
    expect(otherLanHost.headers.get('access-control-allow-origin')).toBeNull();

    const local = await fetch(`${baseUrl}/api/health`, {
      headers: { Origin: 'http://127.0.0.1:5173' }
    });
    expect(local.headers.get('access-control-allow-origin')).toBe('http://127.0.0.1:5173');
  });

  it('rejects attacker-controlled Host headers to prevent DNS rebinding', async () => {
    const status = await new Promise<number>((resolve, reject) => {
      const request = http.get({
        hostname: '127.0.0.1',
        port: server.port,
        path: '/api/state',
        headers: { Host: 'attacker.example' }
      }, (response) => {
        response.resume();
        resolve(response.statusCode ?? 0);
      });
      request.on('error', reject);
    });
    expect(status).toBe(403);
  });

  it('blocks cross-origin browser mutations even when they use simple form content types', async () => {
    const res = await fetch(`${baseUrl}/api/config/reset`, {
      method: 'POST',
      headers: {
        Origin: 'https://evil.example.com',
        'Content-Type': 'application/x-www-form-urlencoded',
        'Sec-Fetch-Site': 'cross-site'
      },
      body: 'reset=1'
    });
    expect(res.status).toBe(403);
    expect(await res.json()).toMatchObject({ error: expect.stringMatching(/cross-origin/i) });
  });

  it('rejects cross-origin WebSocket upgrades instead of exposing snapshots to browser pages', async () => {
    const status = await new Promise<number>((resolve, reject) => {
      const socket = new WebSocket(`ws://127.0.0.1:${server.port}/ws`, {
        origin: 'https://evil.example.com'
      });
      socket.once('unexpected-response', (_request, response) => resolve(response.statusCode ?? 0));
      socket.once('open', () => {
        socket.close();
        resolve(101);
      });
      socket.once('error', reject);
    });
    expect(status).toBe(403);
  });

  it('requires a configured token for protected API routes while leaving health open', async () => {
    const oldToken = process.env.POLYBLUE_API_TOKEN;
    const oldPrevious = process.env.POLYBLUE_API_TOKEN_PREVIOUS;
    process.env.POLYBLUE_API_TOKEN = 'correct-horse-battery-staple';
    process.env.POLYBLUE_API_TOKEN_PREVIOUS = 'previous-token';
    const tokenServer = await createPolyBlueServer({
      host: '127.0.0.1', port: 0, dataDir: tempDir, forcedDriver: 'virtual', serveUi: false
    });
    try {
      const tokenUrl = `http://127.0.0.1:${tokenServer.port}`;
      expect((await fetch(`${tokenUrl}/api/health`)).status).toBe(200);
      expect((await fetch(`${tokenUrl}/api/state`)).status).toBe(401);
      const authorized = await fetch(`${tokenUrl}/api/state`, {
        headers: { 'X-PolyBlue-Token': 'correct-horse-battery-staple' }
      });
      expect(authorized.status).toBe(200);
      const previousToken = await fetch(`${tokenUrl}/api/state`, {
        headers: { Authorization: 'Bearer previous-token' }
      });
      expect(previousToken.status).toBe(200);
      const posture = await fetch(`${tokenUrl}/api/security`, {
        headers: { Authorization: 'Bearer correct-horse-battery-staple' }
      });
      expect(await posture.json()).toMatchObject({ tokenAuthEnabled: true, tokenRotationActive: true });

      const wsUrl = `ws://127.0.0.1:${tokenServer.port}/ws`;
      expect(await webSocketStatus(wsUrl)).toBe(401);
      expect(await webSocketStatus(`${wsUrl}?token=${encodeURIComponent('correct-horse-battery-staple')}`)).toBe(101);
    } finally {
      await tokenServer.close();
      if (oldToken === undefined) delete process.env.POLYBLUE_API_TOKEN;
      else process.env.POLYBLUE_API_TOKEN = oldToken;
      if (oldPrevious === undefined) delete process.env.POLYBLUE_API_TOKEN_PREVIOUS;
      else process.env.POLYBLUE_API_TOKEN_PREVIOUS = oldPrevious;
    }
  });

  it('sets hardening headers and disables API caching', async () => {
    const res = await fetch(`${baseUrl}/api/health`);
    expect(res.headers.get('x-content-type-options')).toBe('nosniff');
    expect(res.headers.get('referrer-policy')).toBe('no-referrer');
    expect(res.headers.get('cache-control')).toContain('no-store');
  });
});
