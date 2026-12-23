// Connected mode (CLAUDE.md §4, docs/gateway.md): a desktop and an emulated
// phone follow one gateway's scene through a gateway restart. The phone is
// Pixel 7 emulation in a second browser context of the same engine
// (Chromium or WebKit), not a device.
// The second test reaches the gateway through scripts/live-server.mjs over
// TLS, as a LAN phone would (docs/demo-lan.md). In desktop-chromium both
// share the gateway port, so they run one after the other.
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { request as httpsRequest } from 'node:https';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { devices, expect, test, type Page } from '@playwright/test';
import { openReady, watch } from './support.ts';

test.describe.configure({ mode: 'serial' });

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const annotation = (page: Page, name: RegExp) =>
  page.getByRole('list', { name: 'Annotations' }).getByRole('button', { name });

/** A project's own preview server and gateway port (playwright.config.ts);
 * without one, the default server and VERIMAP_E2E_GATEWAY_PORT. */
interface GatewayPorts {
  preview: number;
  gateway: number;
}
const portsOf = (metadata: { gateway?: GatewayPorts }) => metadata.gateway;

// Open the app from the preview server that forwards /v1 to this project's
// gateway, so page and gateway share an origin.
test.use({
  baseURL: async ({ baseURL }, provide, info) => {
    const ports = portsOf(info.project.metadata);
    await provide(ports ? `http://127.0.0.1:${String(ports.preview)}` : baseURL);
  },
});

interface Gateway {
  token: string;
  stop: () => Promise<void>;
}

const BIN =
  process.env['VERIMAP_GATEWAY_BIN'] ??
  fileURLToPath(new URL('../../target/debug/verimap-gateway', import.meta.url));

/** Starts the gateway on the port the preview server forwards /v1 to, and
 * reads the session token it prints once. */
function startGateway(
  db: string,
  origin: string,
  port = process.env['VERIMAP_E2E_GATEWAY_PORT'] ?? '',
): Promise<Gateway> {
  const child: ChildProcess = spawn(
    BIN,
    ['--db', db, '--bind', `127.0.0.1:${port}`, '--allow-origin', origin],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );
  const exited = new Promise<void>((resolve) => {
    child.once('exit', () => {
      resolve();
    });
  });
  const stop = async () => {
    child.kill('SIGINT');
    const timer = setTimeout(() => child.kill('SIGKILL'), 5_000);
    await exited;
    clearTimeout(timer);
  };
  return new Promise((resolve, reject) => {
    let out = '';
    let err = '';
    child.stderr?.on('data', (chunk: Buffer) => (err += chunk.toString()));
    child.stdout?.on('data', (chunk: Buffer) => {
      out += chunk.toString();
      const token = /session token \(shown once\): ([0-9a-f]{64})/.exec(out)?.[1];
      if (token) resolve({ token, stop });
    });
    child.once('exit', (code) => {
      reject(new Error(`gateway exited (${String(code)}): ${err}`));
    });
    child.once('error', reject);
  });
}

/** Errors a browser logs by itself while the gateway is down. */
const expectedWhileDown = /WebSocket connection to .* failed|Failed to load resource/;

test('a desktop and an emulated phone share one gateway scene through a disconnect', async ({
  page: desktop,
  browser,
  baseURL: projectURL,
}, info) => {
  test.skip(
    info.project.name === 'mobile-chromium',
    'desktop-chromium already opens an emulated Pixel 7 in Chromium',
  );
  // The core worker opens the gateway stream, and Playwright 1.61.1's
  // Firefox driver drops a worker's WebSocket handshake request (it has no
  // page frame), then asserts on it in FFPage._onWebSocketOpened when the
  // socket opens: the browser connection closes with "Error: Assertion
  // error". Remove this when the pinned Playwright handles it.
  test.skip(
    info.project.name === 'desktop-firefox',
    'Playwright 1.61.1 Firefox driver: "Error: Assertion error" in FFPage._onWebSocketOpened for a WebSocket opened by a worker',
  );
  test.setTimeout(150_000);
  const baseURL = String(projectURL);
  const own = portsOf(info.project.metadata);
  const port = own ? String(own.gateway) : undefined;
  const dir = mkdtempSync(join(tmpdir(), 'verimap-e2e-gateway-'));
  const db = join(dir, 'scene.sqlite3');
  let gateway = await startGateway(db, baseURL, port);
  const phoneContext = await browser.newContext({
    ...devices['Pixel 7'],
    baseURL,
    serviceWorkers: 'block',
  });
  const phone = await phoneContext.newPage();
  try {
    const seen = [await watch(desktop), await watch(phone)];
    await openReady(desktop);
    await openReady(phone);

    // The desktop connects with the token; the phone without one, read-only.
    await desktop.getByLabel('Session token (optional)').fill(gateway.token);
    await button(desktop, 'Connect to gateway').click();
    await button(phone, 'Connect to gateway').tap();
    for (const page of [desktop, phone]) {
      await expect(page.getByTestId('gateway-status')).toHaveText('Current');
      await expect(page.getByTestId('gateway-status')).toHaveAttribute('data-current', 'true');
      await expect(page.getByTestId('timeline-mode')).toHaveText('Gateway: Current');
      await expect(button(page, 'Play')).toBeDisabled();
    }
    await expect(phone.getByTestId('gateway-editing')).toContainText('read-only');
    await expect(button(phone, 'Add marker')).toBeDisabled();

    // An edit stays visibly pending until the gateway acknowledges it.
    let release: () => void = () => undefined;
    const held = new Promise<void>((resolve) => (release = resolve));
    await desktop.route('**/v1/commands', async (route) => {
      await held;
      await route.continue();
    });
    const addMarker = async (label: string) => {
      await button(desktop, 'Add marker').click();
      const box = await desktop.locator('.map canvas').boundingBox();
      if (!box) throw new Error('no map canvas');
      await desktop.mouse.click(box.x + box.width / 2 + 30, box.y + box.height / 2 + 20);
      await desktop.getByLabel('Marker label').fill(label);
      await button(desktop, 'Confirm').click();
    };
    await addMarker('Gate');
    const pending = desktop.getByTestId('pending-edits');
    await expect(pending).toContainText('Add marker “Gate”: Sending to the gateway');
    await expect(annotation(desktop, /Gate/)).toHaveCount(0);
    await expect(annotation(phone, /Gate/)).toHaveCount(0);
    release();
    await expect(pending).toHaveCount(0);
    await expect(annotation(desktop, /Gate/)).toBeVisible();
    await expect(annotation(phone, /Gate/)).toBeVisible();
    await desktop.unroute('**/v1/commands');

    // A command with no answer when the gateway dies stays unconfirmed and
    // is never applied as a local write. The route holds the request, so
    // the gateway never sees it; the desktop cannot tell.
    let releaseLost: () => void = () => undefined;
    const heldLost = new Promise<void>((resolve) => (releaseLost = resolve));
    await desktop.route('**/v1/commands', async (route) => {
      await heldLost;
      await route.abort();
    });
    await addMarker('Lost');
    await expect(pending).toContainText('Add marker “Lost”: Sending to the gateway');
    await expect(annotation(desktop, /Lost/)).toHaveCount(0);
    await gateway.stop();
    releaseLost();
    await expect(pending).toContainText('Add marker “Lost”: Unconfirmed');
    await expect(annotation(desktop, /Lost/)).toHaveCount(0);
    await expect(annotation(phone, /Lost/)).toHaveCount(0);
    await pending.getByRole('button', { name: 'Dismiss' }).click();
    await expect(pending).toHaveCount(0);
    await desktop.unroute('**/v1/commands');

    // Disconnect: no viewer shows a current link, and none becomes a writer.
    for (const page of [desktop, phone]) {
      await expect(page.getByTestId('gateway-status')).toHaveText('Disconnected');
      await expect(page.getByTestId('gateway-status')).toHaveAttribute('data-current', 'false');
      await expect(page.getByTestId('timeline-mode')).toHaveText('Gateway: Disconnected');
      await expect(page.getByTestId('timeline-mode')).toHaveAttribute('data-current', 'false');
    }
    await expect(button(desktop, 'Add marker')).toBeDisabled();
    await expect(desktop.getByTestId('gateway-editing')).toContainText('unreachable');
    // The cached scene stays inspectable on the phone.
    await annotation(phone, /Gate/).tap();
    await expect(phone.getByTestId('selection-title')).toHaveText('Marker “Gate”');

    // Restarted on the same journal: both reconnect from their last event.
    gateway = await startGateway(db, baseURL, port);
    for (const page of [desktop, phone]) {
      await expect(page.getByTestId('gateway-status')).toHaveText('Current', { timeout: 60_000 });
      await expect(annotation(page, /Gate/)).toBeVisible();
      await expect(annotation(page, /Lost/)).toHaveCount(0);
    }
    await expect(desktop.getByTestId('gateway-counts')).toHaveText(/, [1-9]\d* disconnects$/);

    // The restart rotated the token: the old one is refused, visibly.
    await addMarker('Late');
    await expect(pending).toContainText('Add marker “Late”: Refused');
    await expect(pending).toContainText('(unauthorized)');
    await pending.getByRole('button', { name: 'Dismiss' }).click();
    await expect(pending).toHaveCount(0);
    await expect(annotation(phone, /Late/)).toHaveCount(0);

    // Reconnecting with the new token makes the desktop a writer again.
    await button(desktop, 'Start independent local session').click();
    await expect(desktop.getByTestId('timeline-mode')).toHaveText('Live');
    await desktop.getByLabel('Session token (optional)').fill(gateway.token);
    await button(desktop, 'Connect to gateway').click();
    await expect(desktop.getByTestId('gateway-status')).toHaveText('Current');
    await addMarker('After');
    await expect(annotation(phone, /After/)).toBeVisible();

    // Leaving is explicit and shows the phone's own, independent session.
    await button(phone, 'Start independent local session').tap();
    await expect(phone.getByTestId('timeline-mode')).toHaveText('Live');
    await expect(annotation(phone, /Gate|After/)).toHaveCount(0);
    await expect(button(phone, 'Connect to gateway')).toBeVisible();

    for (const { external, errors } of seen) {
      expect(external).toEqual([]);
      expect(errors.filter((e) => !expectedWhileDown.test(e))).toEqual([]);
    }
  } finally {
    await phoneContext.close();
    await gateway.stop();
    rmSync(dir, { recursive: true, force: true });
  }
});

/** A throwaway self-signed certificate for 127.0.0.1, as `just
 * demo-lan-cert` makes one; null when OpenSSL is not on PATH. */
function makeCert(dir: string): Buffer | null {
  const made = spawnSync(
    'openssl',
    [
      'req',
      '-x509',
      '-newkey',
      'rsa:2048',
      '-nodes',
      '-days',
      '1',
      '-subj',
      '/CN=VeriMap e2e 127.0.0.1',
      '-addext',
      'subjectAltName=IP:127.0.0.1',
      '-keyout',
      join(dir, 'lan-key.pem'),
      '-out',
      join(dir, 'lan.pem'),
    ],
    { stdio: 'ignore' },
  );
  return made.error || made.status !== 0 ? null : readFileSync(join(dir, 'lan.pem'));
}

/** Starts scripts/live-server.mjs over TLS with the gateway proxy on. */
function startLiveServer(port: string, certs: string, gatewayPort: string): Promise<() => void> {
  const script = fileURLToPath(new URL('../../scripts/live-server.mjs', import.meta.url));
  const child = spawn(
    process.execPath,
    [script, '127.0.0.1', port, certs, '--gateway', `http://127.0.0.1:${gatewayPort}`],
    { stdio: ['ignore', 'pipe', 'pipe'] },
  );
  const stop = () => {
    child.kill('SIGKILL');
  };
  return new Promise((resolve, reject) => {
    let out = '';
    let err = '';
    child.stderr.on('data', (chunk: Buffer) => (err += chunk.toString()));
    child.stdout.on('data', (chunk: Buffer) => {
      out += chunk.toString();
      if (out.includes('Gateway proxy:')) resolve(stop);
    });
    child.once('exit', (code) => {
      reject(new Error(`live server exited (${String(code)}): ${err}`));
    });
    child.once('error', reject);
  });
}

/** Sends a raw WebSocket upgrade for `path` and returns the status code. */
function upgradeStatus(base: string, ca: Buffer, path: string, origin: string): Promise<number> {
  return new Promise((resolve, reject) => {
    const req = httpsRequest(new URL(path, base), {
      ca,
      headers: {
        origin,
        connection: 'Upgrade',
        upgrade: 'websocket',
        'sec-websocket-version': '13',
        'sec-websocket-key': 'dGhlIHNhbXBsZSBub25jZQ==',
      },
    });
    req.on('upgrade', (res, socket) => {
      socket.destroy();
      resolve(res.statusCode ?? 0);
    });
    req.on('response', (res) => {
      res.resume();
      resolve(res.statusCode ?? 0);
    });
    req.on('error', reject);
    req.end();
  });
}

test('an emulated phone joins a gateway through the live server over TLS', async ({
  browser,
}, info) => {
  test.skip(info.project.name !== 'desktop-chromium', 'one run opens the phone viewer');
  test.setTimeout(150_000);
  const livePort = process.env['VERIMAP_E2E_LIVE_PORT'] ?? '';
  const gatewayPort = process.env['VERIMAP_E2E_GATEWAY_PORT'] ?? '';
  const site = `https://127.0.0.1:${livePort}`;
  const dir = mkdtempSync(join(tmpdir(), 'verimap-e2e-lan-'));
  const ca = makeCert(dir);
  test.skip(ca === null, 'needs OpenSSL on PATH for a throwaway certificate (docs/demo-lan.md)');
  if (ca === null) return;
  const db = join(dir, 'scene.sqlite3');
  let gateway = await startGateway(db, site);
  const stopLive = await startLiveServer(livePort, dir, gatewayPort);
  // Chromium's Pixel 7 emulation; the certificate is accepted as a phone
  // user would accept it once (docs/demo-lan.md), not trusted as a CA.
  const phoneContext = await browser.newContext({
    ...devices['Pixel 7'],
    baseURL: site,
    ignoreHTTPSErrors: true,
    serviceWorkers: 'block',
  });
  const phone = await phoneContext.newPage();
  try {
    // The proxy forwards only the gateway's routes, same-origin, bounded.
    const api = phoneContext.request;
    expect((await api.get('/v1/health')).status()).toBe(200);
    expect((await api.get('/v1/commands')).status()).toBe(405);
    expect((await api.get('/v1/nothing')).status()).toBe(404);
    expect((await api.get('/v1/events?after=x')).status()).toBe(400);
    const command = { type: 'add_marker', label: 'X', position: { x_mm: 0, y_mm: 0, z_mm: 0 } };
    const post = (origin: string, data: unknown) =>
      api.post('/v1/commands', {
        headers: { origin, 'content-type': 'application/json' },
        data: typeof data === 'string' ? data : JSON.stringify(data),
      });
    expect((await post('https://evil.test', command)).status()).toBe(403);
    expect((await post(site, 'x'.repeat(65_537))).status()).toBe(413);
    // Same origin but no token: the gateway's own bearer check answers.
    expect((await post(site, command)).status()).toBe(401);
    expect(await upgradeStatus(site, ca, '/v1/stream', 'https://evil.test')).toBe(403);
    expect(await upgradeStatus(site, ca, '/v1/events', site)).toBe(405);
    expect(await upgradeStatus(site, ca, '/v1/stream', site)).toBe(101);

    const seen = await watch(phone);
    await openReady(phone);
    expect(await phone.evaluate(() => window.isSecureContext)).toBe(true);
    await phone.getByLabel('Session token (optional)').fill(gateway.token);
    await button(phone, 'Connect to gateway').tap();
    const status = phone.getByTestId('gateway-status');
    await expect(status).toHaveText('Current');
    await expect(phone.getByTestId('timeline-mode')).toHaveText('Gateway: Current');
    // The proxied stream outlives the live server's 10 s request timeout.
    await phone.waitForTimeout(12_000);
    await expect(status).toHaveText('Current');
    await expect(phone.getByTestId('gateway-counts')).toHaveText(/, 0 disconnects$/);

    // The phone edits by touch; the marker arrives back through the stream.
    await button(phone, 'Add marker').tap();
    const box = await phone.locator('.map canvas').boundingBox();
    if (!box) throw new Error('no map canvas');
    await phone.touchscreen.tap(box.x + box.width / 2 + 30, box.y + box.height / 2 + 20);
    await phone.getByLabel('Marker label').fill('Phone gate');
    await button(phone, 'Confirm').tap();
    await expect(phone.getByTestId('pending-edits')).toHaveCount(0);
    await expect(annotation(phone, /Phone gate/)).toBeVisible();
    const snapshot = await (await api.get('/v1/snapshot')).text();
    expect(snapshot).toContain('Phone gate');

    // The gateway stops behind the proxy: disconnected, not current, read-only.
    await gateway.stop();
    await expect(status).toHaveText('Disconnected');
    await expect(status).toHaveAttribute('data-current', 'false');
    await expect(button(phone, 'Add marker')).toBeDisabled();
    expect((await api.get('/v1/health')).status()).toBe(502);

    // Restarted on the same journal: the phone reconnects through the proxy.
    gateway = await startGateway(db, site);
    await expect(status).toHaveText('Current', { timeout: 60_000 });
    await expect(annotation(phone, /Phone gate/)).toBeVisible();
    await expect(phone.getByTestId('gateway-counts')).toHaveText(/, [1-9]\d* disconnects$/);

    expect(seen.external).toEqual([]);
    expect(seen.errors.filter((e) => !expectedWhileDown.test(e))).toEqual([]);
  } finally {
    await phoneContext.close();
    stopLive();
    await gateway.stop();
    rmSync(dir, { recursive: true, force: true });
  }
});
