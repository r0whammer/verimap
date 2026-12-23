/// <reference lib="dom" />
// Offline shell (CLAUDE.md §8): cold start without a network after one
// online visit, an interrupted update that must not activate, and the
// operator-controlled update prompt. Each test serves the production build
// from its own loopback server (a secure context), so it can change sw.js to
// stand in for a newer build, cut a download short, and stop the server.
import { expect, test, type BrowserContext, type Page } from '@playwright/test';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { shownTick } from './support.ts';

test.setTimeout(180_000);
test.skip(
  ({ browserName, isMobile }) => browserName !== 'chromium' || isMobile,
  'Desktop Chromium offline checks',
);
test.use({ serviceWorkers: 'allow' });

const DIST = fileURLToPath(new URL('../dist/', import.meta.url));
const TYPES: Record<string, string> = {
  '.html': 'text/html; charset=utf-8',
  '.js': 'text/javascript',
  '.mjs': 'text/javascript',
  '.css': 'text/css',
  '.json': 'application/json',
  '.wasm': 'application/wasm',
  '.png': 'image/png',
  '.jpg': 'image/jpeg',
  '.svg': 'image/svg+xml',
  '.webmanifest': 'application/manifest+json',
};

interface Override {
  readonly body: string;
  /** Serve this change to a single update check, including browser-initiated checks. */
  readonly once?: boolean;
  /** Send the full Content-Length but drop the connection after this many bytes. */
  readonly cut?: { after: number; when: Promise<void> };
}

/** Serves web/dist on an ephemeral loopback port, with per-path overrides. */
class BuildServer {
  readonly requests: string[] = [];
  readonly overrides = new Map<string, Override>();
  readonly #server = createServer((req, res) => {
    void this.#serve(req, res);
  });

  static async start(): Promise<BuildServer> {
    const server = new BuildServer();
    await new Promise<void>((resolve) => server.#server.listen(0, '127.0.0.1', resolve));
    return server;
  }

  get url(): string {
    return `http://127.0.0.1:${(this.#server.address() as AddressInfo).port}/`;
  }

  async stop(): Promise<void> {
    this.#server.closeAllConnections();
    await new Promise((resolve) => this.#server.close(resolve));
  }

  async #serve(req: IncomingMessage, res: ServerResponse) {
    const pathname = new URL(req.url ?? '/', 'http://x').pathname;
    this.requests.push(pathname);
    const path = pathname === '/' ? 'index.html' : decodeURIComponent(pathname.slice(1));
    if (path.split('/').includes('..')) {
      res.writeHead(400).end();
      return;
    }
    const type = TYPES[extname(path)] ?? 'application/octet-stream';
    const override = this.overrides.get(path);
    if (override?.once) this.overrides.delete(path);
    const body = override
      ? Buffer.from(override.body)
      : await readFile(join(DIST, path)).catch(() => null);
    if (!body) {
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, {
      'content-type': type,
      'content-length': body.length,
      'cache-control': 'no-cache',
    });
    const cut = override?.cut;
    if (!cut) {
      res.end(body);
      return;
    }
    res.write(body.subarray(0, cut.after), () => {
      void cut.when.then(() => res.destroy());
    });
  }
}

interface Manifest {
  bundle: string;
  files: { path: string; sha256: string; bytes: number }[];
}

/** Finds the JSON manifest string literal that the build embedded in sw.js. */
function manifestLiteral(sw: string): { start: number; end: number; manifest: Manifest } {
  const start = sw.indexOf('"{\\"version\\":1');
  if (start < 0) throw new Error('no manifest in sw.js');
  let end = start + 1;
  while (sw[end] !== '"') end += sw[end] === '\\' ? 2 : 1;
  const json = JSON.parse(sw.slice(start, end + 1)) as string;
  return { start, end: end + 1, manifest: JSON.parse(json) as Manifest };
}

const sha256 = (text: string) => createHash('sha256').update(text).digest('hex');

/** sw.js of a newer build: the same files plus `extra`, under a new bundle id. */
async function nextBuild(extra: Record<string, string>): Promise<{ sw: string; bundle: string }> {
  const sw = await readFile(join(DIST, 'sw.js'), 'utf8');
  const { start, end, manifest } = manifestLiteral(sw);
  manifest.bundle = sha256(`${manifest.bundle} next`).slice(0, 32);
  for (const [path, body] of Object.entries(extra)) {
    manifest.files.push({ path, sha256: sha256(body), bytes: Buffer.byteLength(body) });
  }
  const literal = JSON.stringify(JSON.stringify(manifest));
  return { sw: sw.slice(0, start) + literal + sw.slice(end), bundle: manifest.bundle };
}

const EXTRA = {
  'assets/update-a.js': '// first new file\n'.repeat(1_000),
  'assets/update-b.js': '// second new file\n'.repeat(50_000),
};

function errors(page: Page): string[] {
  const seen: string[] = [];
  page.on('console', (msg) => {
    if (msg.type() === 'error') seen.push(msg.text());
  });
  page.on('pageerror', (e) => seen.push(e.message));
  return seen;
}

/** Every request the context makes must go to `origin` (or be local data). */
function externalRequests(context: BrowserContext, origin: string): string[] {
  const seen: string[] = [];
  context.on('request', (request) => {
    const url = new URL(request.url());
    if (url.protocol !== 'data:' && url.protocol !== 'blob:' && url.origin !== origin) {
      seen.push(url.href);
    }
  });
  return seen;
}

async function ready(page: Page) {
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 30_000 });
  await expect(page.getByTestId('site-name')).toHaveText('Synthetic Site Alpha');
}

/** First visit: the service worker installs and caches the bundle; the
 * reload is then controlled by it. */
async function cacheAndControl(page: Page, server: BuildServer) {
  await page.goto(server.url);
  await ready(page);
  const status = page.getByTestId('offline-status');
  await expect(status).toContainText('cached for offline use from the next load', {
    timeout: 60_000,
  });
  await page.reload();
  await ready(page);
  await expect(status).toContainText('Available offline: build');
}

async function step(page: Page, tick: number) {
  await page.getByRole('button', { name: 'Step', exact: true }).click();
  await expect.poll(() => shownTick(page)).toBe(tick);
}

function bundleCaches(page: Page): Promise<string[]> {
  return page.evaluate(async () =>
    (await caches.keys()).filter((name) => name.startsWith('verimap-bundle-')),
  );
}

/** The bundle id reported by the service worker that controls the page. */
function controllingBundle(page: Page): Promise<string | null> {
  return page.evaluate(
    () =>
      new Promise<string | null>((resolve) => {
        const worker = navigator.serviceWorker.controller;
        if (!worker) {
          resolve(null);
          return;
        }
        const channel = new MessageChannel();
        channel.port1.onmessage = (event: MessageEvent<{ info: { bundle: string } }>) => {
          resolve(event.data.info.bundle);
        };
        worker.postMessage({ type: 'verimap-bundle' }, [channel.port2]);
      }),
  );
}

interface WorkerVersion {
  versionId: string;
  status: string;
  runningStatus: string;
}

/** Browser-side record of the service-worker lifecycle and of CacheStorage
 * for one origin, through the DevTools protocol (Chromium only). It only
 * observes: no page or worker code changes. If the interrupted update
 * leaves its cache behind again (#93), this shows whether the worker was
 * stopped before it became redundant, whether the cache list changed after
 * the failed install, and whether the browser's list matches the page's. */
async function lifecycleLog(context: BrowserContext, page: Page, origin: string) {
  const cdp = await context.newCDPSession(page);
  const start = Date.now();
  const lines: string[] = [];
  const note = (line: string) => lines.push(`${String(Date.now() - start).padStart(6)} ms ${line}`);
  const seen = new Map<string, string>();
  cdp.on('ServiceWorker.workerVersionUpdated', ({ versions }: { versions: WorkerVersion[] }) => {
    for (const v of versions) {
      const state = `${v.status}/${v.runningStatus}`;
      if (seen.get(v.versionId) === state) continue;
      seen.set(v.versionId, state);
      note(`worker ${v.versionId} ${state}`);
    }
  });
  cdp.on('ServiceWorker.workerErrorReported', ({ errorMessage }: { errorMessage: unknown }) => {
    note(`worker error ${JSON.stringify(errorMessage)}`);
  });
  cdp.on('Storage.cacheStorageListUpdated', () => {
    note('cache list changed');
  });
  cdp.on('Storage.cacheStorageContentUpdated', ({ cacheName }: { cacheName: string }) => {
    note(`cache content changed ${cacheName}`);
  });
  await cdp.send('ServiceWorker.enable');
  await cdp.send('Storage.trackCacheStorageForOrigin', { origin });
  return {
    note,
    /** Bundle caches as the browser (not the page) lists them. */
    async browserCaches(): Promise<string[]> {
      const { caches } = await cdp.send('CacheStorage.requestCacheNames', {
        securityOrigin: origin,
      });
      return caches.map((c) => c.cacheName).filter((name) => name.startsWith('verimap-bundle-'));
    },
    text: () => lines.join('\n'),
  };
}

async function checkForUpdate(page: Page) {
  await page.evaluate(async () => {
    const registration = await navigator.serviceWorker.getRegistration();
    await registration?.update().catch(() => undefined);
  });
}

test('cold start with the network disabled after one online visit', async ({ page, context }) => {
  const server = await BuildServer.start();
  const url = server.url;
  const origin = new URL(url).origin;
  const external = externalRequests(context, origin);
  await page.goto(server.url);
  await ready(page);
  await expect(page.getByTestId('offline-status')).toContainText(
    'cached for offline use from the next load',
    { timeout: 60_000 },
  );
  const [bundle] = await bundleCaches(page);
  expect(bundle).toMatch(/^verimap-bundle-[0-9a-f]{32}$/);

  // No server and no network: only the cache can answer.
  await server.stop();
  await context.setOffline(true);
  await page.close();
  const cold = await context.newPage();
  const seen = errors(cold);
  await cold.goto(url);
  await ready(cold);
  await expect(cold.getByTestId('offline-status')).toContainText('Available offline: build');
  await expect(cold.locator('.map canvas')).toBeVisible();
  // The 3D/2D switch loads further Cesium code paths from the cache.
  await cold.getByRole('button', { name: '2D', exact: true }).click();
  await expect(cold.getByTestId('view-mode')).toHaveText('2D', { timeout: 30_000 });
  await step(cold, 1);
  expect(await controllingBundle(cold)).toBe(bundle?.slice('verimap-bundle-'.length));
  expect(seen).toEqual([]);
  expect(external).toEqual([]);
});

test('an interrupted update does not activate and the cached bundle keeps working', async ({
  page,
  context,
}, testInfo) => {
  const server = await BuildServer.start();
  await cacheAndControl(page, server);
  const [before] = await bundleCaches(page);
  await step(page, 1);
  const log = await lifecycleLog(context, page, new URL(server.url).origin);
  try {
    await interruptedUpdate(page, context, server, before, log);
  } finally {
    log.note(`requests ${server.requests.filter((p) => /sw\.js|update-/.test(p)).join(' ')}`);
    await testInfo.attach('service-worker-lifecycle', {
      body: log.text(),
      contentType: 'text/plain',
    });
  }
});

async function interruptedUpdate(
  page: Page,
  context: BrowserContext,
  server: BuildServer,
  before: string | undefined,
  log: Awaited<ReturnType<typeof lifecycleLog>>,
) {
  const next = await nextBuild(EXTRA);
  // A navigation can trigger a background update check in addition to
  // update(). Don't let a second attempt reopen the failed cache (#93).
  server.overrides.set('sw.js', { body: next.sw, once: true });
  server.overrides.set('assets/update-a.js', { body: EXTRA['assets/update-a.js'] });
  let cut!: () => void;
  const waitBeforeCut = new Promise<void>((resolve) => {
    cut = resolve;
  });
  server.overrides.set('assets/update-b.js', {
    body: EXTRA['assets/update-b.js'],
    cut: { after: 100_000, when: waitBeforeCut },
  });
  log.note(`update check; new bundle ${next.bundle}`);
  const checking = checkForUpdate(page);
  try {
    // Observe a real partial bundle before failing the other response.
    // CacheStorage.match, unlike open(), cannot recreate a deleted cache.
    // expect.poll awaits the check; page.waitForFunction would not await an
    // async predicate and would pass on its first call (#93).
    await expect
      .poll(
        () =>
          page.evaluate(
            async (cacheName) =>
              Boolean(await caches.match('assets/update-a.js', { cacheName })) &&
              (await navigator.serviceWorker.getRegistration())?.installing?.state === 'installing',
            `verimap-bundle-${next.bundle}`,
          ),
        { timeout: 60_000 },
      )
      .toBe(true);
    log.note('partial cache seen');
    expect(await controllingBundle(page)).toBe(before?.slice('verimap-bundle-'.length));
  } finally {
    log.note('cutting update-b.js');
    cut();
  }
  await checking;
  await expect(page.getByTestId('offline-status')).toContainText(
    'An update failed to download completely; this version stays in use.',
    { timeout: 60_000 },
  );
  log.note('page shows the failed update');
  expect(server.requests).toContain('/assets/update-b.js');
  await expect(page.getByTestId('update-ready')).toHaveCount(0);
  // Check cleanup across the worker/page boundary, including any delay
  // before the page sees the deletion (#93).
  await expect
    .poll(
      async () => {
        const [seen, browser] = await Promise.all([bundleCaches(page), log.browserCaches()]);
        log.note(`caches: page [${seen.join(', ')}] browser [${browser.join(', ')}]`);
        return seen;
      },
      { timeout: 10_000 },
    )
    .toEqual([before]);
  expect(
    await page.evaluate(async () => (await navigator.serviceWorker.getRegistration())?.waiting),
  ).toBeNull();

  // The old bundle still starts with no network and the session is intact.
  await server.stop();
  await context.setOffline(true);
  await page.reload();
  await ready(page);
  expect(await shownTick(page)).toBe(1);
  expect(await controllingBundle(page)).toBe(before?.slice('verimap-bundle-'.length));
  await expect(page.getByTestId('update-ready')).toHaveCount(0);
}

test('an unchanged Cesium chunk is reused by the next offline bundle', async ({ page }) => {
  const server = await BuildServer.start();
  await cacheAndControl(page, server);
  const assets = await page.evaluate(async () => {
    const names = await caches.keys();
    const cache = await caches.open(names.find((name) => name.startsWith('verimap-bundle-')) ?? '');
    return (await cache.keys()).map((request) => new URL(request.url).pathname);
  });
  const cesium = assets.filter((path) => /\/assets\/cesium-[^/]+\.js$/.test(path));
  expect(cesium.length).toBeGreaterThan(0);
  server.requests.length = 0;
  const next = await nextBuild({});
  server.overrides.set('sw.js', { body: next.sw });
  await checkForUpdate(page);
  await expect(page.getByTestId('update-ready')).toContainText('Update ready', { timeout: 60_000 });
  expect(server.requests.filter((path) => cesium.includes(path))).toEqual([]);
  expect(
    await page.evaluate(async () =>
      (await caches.keys()).filter((name) => name.startsWith('verimap-bundle-')),
    ),
  ).toEqual(expect.arrayContaining([`verimap-bundle-${next.bundle}`]));
});

test('a complete new bundle offers a reload that the operator controls', async ({
  page,
  context,
}) => {
  const server = await BuildServer.start();
  await cacheAndControl(page, server);
  const [before] = await bundleCaches(page);
  await step(page, 1);

  const next = await nextBuild(EXTRA);
  server.overrides.set('sw.js', { body: next.sw });
  for (const [path, body] of Object.entries(EXTRA)) server.overrides.set(path, { body });
  await checkForUpdate(page);
  const banner = page.getByTestId('update-ready');
  await expect(banner).toContainText('Update ready', { timeout: 60_000 });
  // Waiting, not active: this page still runs on the old bundle.
  expect(await controllingBundle(page)).toBe(before?.slice('verimap-bundle-'.length));
  expect(await shownTick(page)).toBe(1);

  // Another app tab would be switched underneath; the update waits for it.
  const other = await context.newPage();
  await other.goto(server.url);
  await ready(other);
  await banner.getByRole('button', { name: 'Reload' }).click();
  await expect(banner).toContainText('Close other VeriMap tabs, then reload to update.');
  await other.close();

  const reloaded = page.waitForEvent('framenavigated');
  await banner.getByRole('button', { name: 'Reload' }).click();
  await reloaded;
  await ready(page);
  expect(await shownTick(page)).toBe(1);
  expect(await controllingBundle(page)).toBe(next.bundle);
  await expect(page.getByTestId('update-ready')).toHaveCount(0);
  expect(await bundleCaches(page)).toEqual([`verimap-bundle-${next.bundle}`]);

  // The new bundle, including its new files, works without a network.
  await server.stop();
  await context.setOffline(true);
  await page.reload();
  await ready(page);
  expect(await page.evaluate(async () => (await fetch('assets/update-b.js')).text())).toBe(
    EXTRA['assets/update-b.js'],
  );
});
