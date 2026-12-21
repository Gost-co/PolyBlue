import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createPolyBlueServer, type RunningPolyBlueServer } from './server.js';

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

  it('only reflects CORS origins for loopback / private-LAN hosts', async () => {
    const evil = await fetch(`${baseUrl}/api/health`, {
      headers: { Origin: 'https://evil.example.com' }
    });
    expect(evil.headers.get('access-control-allow-origin')).toBeNull();

    const local = await fetch(`${baseUrl}/api/health`, {
      headers: { Origin: 'http://127.0.0.1:5173' }
    });
    expect(local.headers.get('access-control-allow-origin')).toBe('http://127.0.0.1:5173');
  });

  it('sets hardening headers and disables API caching', async () => {
    const res = await fetch(`${baseUrl}/api/health`);
    expect(res.headers.get('x-content-type-options')).toBe('nosniff');
    expect(res.headers.get('referrer-policy')).toBe('no-referrer');
    expect(res.headers.get('cache-control')).toContain('no-store');
  });
});
