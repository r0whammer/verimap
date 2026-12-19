// Connected mode (CLAUDE.md §4, docs/gateway.md): a desktop and an emulated
// phone follow one gateway's scene through a gateway restart. The phone is
// Pixel 7 emulation (viewport, touch, user agent) in a second browser context
// of the same engine, not a device. Each engine gets its own preview server
// and gateway port (playwright.config.ts), so runs can be parallel.
import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { devices, expect, test, type Page } from '@playwright/test';
import { openReady, watch } from './support.ts';

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });
const annotation = (page: Page, name: RegExp) =>
  page.getByRole('list', { name: 'Annotations' }).getByRole('button', { name });

/** This project's ports from playwright.config.ts; none for mobile-chromium. */
interface GatewayPorts {
  preview: number;
  gateway: number;
}
const portsOf = (metadata: { gateway?: GatewayPorts }) => metadata.gateway;

// The app opens from the preview server that forwards /v1 to this project's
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
function startGateway(db: string, port: number, origin: string): Promise<Gateway> {
  const child: ChildProcess = spawn(
    BIN,
    ['--db', db, '--bind', `127.0.0.1:${String(port)}`, '--allow-origin', origin],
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

/** Errors a browser logs by itself while the gateway is down (Chromium,
 * WebKit, Firefox wording). */
const expectedWhileDown =
  /WebSocket connection to .* failed|Failed to load resource|Firefox can’t establish a connection to the server at ws:/;

test('a desktop and an emulated phone share one gateway scene through a disconnect', async ({
  page: desktop,
  browser,
  browserName,
}, info) => {
  // The desktop-chromium run already opens a Pixel 7 phone in Chromium
  // beside its desktop page; a mobile-chromium run would repeat it.
  const ports = portsOf(info.project.metadata);
  test.skip(!ports, 'desktop-chromium covers the emulated phone in Chromium');
  // Playwright 1.61.1's Firefox driver cannot observe a WebSocket opened by a
  // dedicated worker (the gateway stream, core.worker.ts): the first one
  // ends the test with "Error: Assertion error" thrown from
  // FFPage._onWebSocketOpened, which finds no recorded handshake request
  // for it. Firefox itself opens the stream; with that assert patched out
  // locally the whole test passed in Firefox (docs/status.md).
  test.skip(
    info.project.name === 'desktop-firefox',
    'Playwright 1.61.1 Firefox driver: Assertion error in FFPage._onWebSocketOpened for a worker WebSocket',
  );
  if (!ports) return;
  test.setTimeout(150_000);
  const baseURL = `http://127.0.0.1:${String(ports.preview)}`;
  const dir = mkdtempSync(join(tmpdir(), 'verimap-e2e-gateway-'));
  const db = join(dir, 'scene.sqlite3');
  let gateway = await startGateway(db, ports.gateway, baseURL);
  // Firefox has no isMobile emulation; it keeps the rest of the device.
  const { isMobile, ...pixel } = devices['Pixel 7'];
  const phoneContext = await browser.newContext({
    ...pixel,
    ...(browserName === 'firefox' ? {} : { isMobile }),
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

    // Disconnect: no viewer shows a current link, and none becomes a writer.
    await gateway.stop();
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
    gateway = await startGateway(db, ports.gateway, baseURL);
    for (const page of [desktop, phone]) {
      await expect(page.getByTestId('gateway-status')).toHaveText('Current', { timeout: 60_000 });
      await expect(annotation(page, /Gate/)).toBeVisible();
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
