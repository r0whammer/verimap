/* global window, document, requestAnimationFrame, MutationObserver */
// Initial bundle size and load time of the production build (issue #23).
// See docs/benchmarks/README.md ("Bundle size and load time").
//
// Reads a production build (run `just build` first) and reports the bytes
// and gzip size of its files in three groups: the shell (index.html, its
// stylesheet, the entry script and every script it imports statically),
// files index.html preloads without importing (the map chunk), and files
// fetched later (the core worker and WASM, lazily loaded CSS). It checks
// that the offline manifest lists every asset, then serves the build with
// `vite preview` on loopback and loads it in headless Chromium:
//   cold        fresh browser context (empty HTTP cache, no service worker)
//   throttled   the same over emulated 9 Mbit/s down, 150 ms round trip
//   cached      new pages in one context after the offline bundle is
//               cached, so the service worker answers from Cache Storage
// After the cached loads it also installs a same-file update with a new
// bundle id and records whether the Cesium chunk was requested again.
// LOAD_CDP_URL attaches to a running Chromium instead, such as a phone
// browser through `adb forward` (docs/benchmarks/phone.md). Each cold run
// then clears the app origin's site data (cache, service worker, IndexedDB
// journal) and the browser's HTTP cache in that profile.
//
// Environment:
//   LOAD_DIST     build directory (default dist)
//   LOAD_RUNS     loads per mode (default 5, at least 1)
//   LOAD_LABEL    short name stored with the result, e.g. before or after
//   LOAD_OUT      output directory (default ../target/bench)
//   LOAD_PORT     loopback preview port (default 4191)
//   LOAD_CDP_URL  Chromium DevTools endpoint to attach to
//   BENCH_DEVICE  hardware description stored with the result
import { chromium } from '@playwright/test';
import { preview } from 'vite';
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import { gzipSync } from 'node:zlib';
import { cpus, platform, release, loadavg } from 'node:os';
import { mkdir, readFile, readdir, writeFile } from 'node:fs/promises';
import { extname, join } from 'node:path';

const runs = Number(process.env.LOAD_RUNS ?? 5);
if (!Number.isSafeInteger(runs) || runs < 1 || runs > 50) throw new Error('Invalid LOAD_RUNS');
const port = Number(process.env.LOAD_PORT ?? 4191);
if (!Number.isSafeInteger(port) || port < 1024 || port > 65535)
  throw new Error('Invalid LOAD_PORT');
const label = process.env.LOAD_LABEL ?? 'run';
if (!/^[\w-]{1,32}$/.test(label)) throw new Error('Invalid LOAD_LABEL');
const outDir = process.env.LOAD_OUT ?? '../target/bench';
const dist = process.env.LOAD_DIST ?? 'dist';
const cdpUrl = process.env.LOAD_CDP_URL;
const VIEWPORT = { width: 1280, height: 800 };
// The Playwright projects' Chromium flags (playwright.config.ts).
const chromiumArgs = [
  '--use-angle=swiftshader',
  '--enable-unsafe-swiftshader',
  '--ignore-gpu-blocklist',
];
const THROTTLE = {
  offline: false,
  latency: 150,
  downloadThroughput: (9e6 / 8) | 0,
  uploadThroughput: (3e6 / 8) | 0,
};
const LOAD_TIMEOUT_MS = 120_000;
// Playwright can leave sizes() unresolved for a request still in flight in
// the service worker; such a request is not counted.
const SIZES_TIMEOUT_MS = 5_000;
const within = (promise, ms) =>
  Promise.race([promise, new Promise((resolve) => setTimeout(() => resolve(null), ms))]);

const median = (values) => {
  const sorted = values.filter((v) => typeof v === 'number').sort((a, b) => a - b);
  if (!sorted.length) return null;
  const mid = sorted.length >> 1;
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};

async function listFiles(dir, prefix = '') {
  const entries = await readdir(join(dir, prefix), { withFileTypes: true });
  const nested = await Promise.all(
    entries.map((e) => {
      const path = prefix ? `${prefix}/${e.name}` : e.name;
      return e.isDirectory() ? listFiles(dir, path) : [path];
    }),
  );
  return nested.flat();
}

/** The relative imports a built ES module loads before it runs. */
const staticImports = (code) =>
  [...code.matchAll(/\bimport\s*(?:[\w$*{},\s]+?\s*from\s*)?["']\.\/([\w.@-]+\.js)["']/g)].map(
    (m) => `assets/${m[1]}`,
  );

/** Sizes of the built files, grouped by when the page needs them. */
async function bundleSizes() {
  const html = await readFile(join(dist, 'index.html'), 'utf8');
  const shell = new Set(['index.html']);
  const preloaded = new Set();
  const pending = [];
  for (const m of html.matchAll(/<(script|link)\b([^>]*)>/g)) {
    const href = m[2].match(/\b(?:src|href)="\/(assets\/[^"]+)"/)?.[1];
    if (!href) continue;
    if (m[1] === 'script' || /rel="stylesheet"/.test(m[2])) pending.push(href);
    else preloaded.add(href);
  }
  while (pending.length) {
    const path = pending.pop();
    if (shell.has(path)) continue;
    shell.add(path);
    if (path.endsWith('.js'))
      pending.push(...staticImports(await readFile(join(dist, path), 'utf8')));
  }
  const assets = (await listFiles(join(dist, 'assets'))).filter((f) => !f.endsWith('.map'));
  const files = [];
  for (const path of ['index.html', ...assets.map((a) => `assets/${a}`)]) {
    const bytes = await readFile(join(dist, path));
    const group = shell.has(path) ? 'shell' : preloaded.has(path) ? 'preloaded' : 'later';
    files.push({ path, group, bytes: bytes.length, gzip: gzipSync(bytes).length });
  }
  files.sort((a, b) => b.bytes - a.bytes);
  const total = (group) =>
    files
      .filter((f) => group === undefined || f.group === group)
      .reduce((t, f) => ({ bytes: t.bytes + f.bytes, gzip: t.gzip + f.gzip }), {
        bytes: 0,
        gzip: 0,
      });
  // The offline bundle the service worker downloads and digest-checks.
  const sw = await readFile(join(dist, 'sw.js'), 'utf8');
  const literal = sw.match(/"(\{\\"version\\":1.*?\})"/)?.[1];
  if (!literal) throw new Error('no offline manifest in sw.js');
  const manifest = JSON.parse(JSON.parse(`"${literal}"`));
  const listed = new Set(manifest.files.map((f) => f.path));
  const uncached = files.map((f) => f.path).filter((path) => !listed.has(path));
  if (uncached.length) throw new Error(`not in the offline manifest: ${uncached.join(', ')}`);
  return {
    shell: total('shell'),
    preloaded: total('preloaded'),
    later: total('later'),
    all: total(),
    files,
    precache: {
      bundle: manifest.bundle,
      uiBuild: manifest.uiBuild,
      files: manifest.files.length,
      bytes: manifest.files.reduce((t, f) => t + f.bytes, 0),
    },
  };
}

// Records performance.now() when each milestone first holds.
function instrument() {
  const t = (window.__load = {});
  const mark = (key) => {
    if (!(key in t)) t[key] = performance.now();
  };
  const check = () => {
    const status = document.querySelector('[data-testid="core-status"]');
    if (status) mark('shell');
    if (document.querySelector('.map canvas')) mark('canvas');
    const site = document.querySelector('[data-testid="site-name"]')?.textContent ?? '';
    if (status?.textContent === 'Ready' && site !== '') mark('core');
    if ('canvas' in t && 'core' in t && !t.waiting) {
      t.waiting = true;
      // The first frame after the map exists and the site is known.
      requestAnimationFrame(() => requestAnimationFrame(() => mark('map')));
    }
  };
  new MutationObserver(check).observe(document, {
    subtree: true,
    childList: true,
    characterData: true,
  });
}

/** Loads (or reloads) the app once and returns its milestones in ms. */
async function measure(page, navigate) {
  const sizes = [];
  const onFinished = (request) => {
    sizes.push(
      within(
        request.sizes().then(
          async (s) => ({
            sw: request.serviceWorker() !== null,
            fromSw: (await request.response())?.fromServiceWorker() ?? false,
            bytes: s.responseBodySize + s.responseHeadersSize,
          }),
          () => null,
        ),
        SIZES_TIMEOUT_MS,
      ),
    );
  };
  page.context().on('requestfinished', onFinished);
  await navigate();
  await page.waitForFunction(() => window.__load && 'map' in window.__load, null, {
    timeout: LOAD_TIMEOUT_MS,
  });
  page.context().off('requestfinished', onFinished);
  const result = await page.evaluate(() => {
    const t = window.__load;
    const fcp = performance.getEntriesByName('first-contentful-paint')[0]?.startTime ?? null;
    return { fcp, shell: t.shell, canvas: t.canvas, core: t.core, map: t.map };
  });
  const done = (await Promise.all(sizes)).filter(Boolean);
  const page_ = done.filter((r) => !r.sw && !r.fromSw);
  return {
    ...Object.fromEntries(Object.entries(result).map(([k, v]) => [k, v && Math.round(v)])),
    networkBytes: page_.reduce((t, r) => t + r.bytes, 0),
    networkRequests: page_.length,
    serviceWorkerHits: done.filter((r) => r.fromSw).length,
    precacheBytes: done.filter((r) => r.sw).reduce((t, r) => t + r.bytes, 0),
  };
}

const summarize = (samples) =>
  Object.fromEntries(
    ['fcp', 'shell', 'canvas', 'core', 'map', 'networkBytes'].map((k) => [
      k,
      median(samples.map((s) => s[k])),
    ]),
  );

const sizes = await bundleSizes();
const server = await preview({
  build: { outDir: dist },
  preview: { host: '127.0.0.1', port, strictPort: true },
});
const url = `http://127.0.0.1:${port}/`;
console.log('serving', url);
const browser = cdpUrl
  ? await chromium.connectOverCDP(cdpUrl)
  : await chromium.launch({ args: chromiumArgs });
// An attached browser's profile belongs to its user: use its default
// context and close only the tabs opened here.
const attached = cdpUrl ? (browser.contexts()[0] ?? (await browser.newContext())) : null;
if (attached) await attached.addInitScript(instrument);
const opened = new Set();
const modes = {};
const errors = [];

/** A new tab without cached files, service worker or site data for the app. */
async function coldPage(mode) {
  let context = attached;
  if (!context) {
    context = await browser.newContext({ viewport: VIEWPORT });
    await context.addInitScript(instrument);
  }
  const page = await context.newPage();
  opened.add(page);
  page.on('pageerror', (e) => errors.push(`${mode}: ${e.message}`));
  const cdp = await context.newCDPSession(page);
  if (attached) {
    const origin = new URL(url).origin;
    await cdp.send('Storage.clearDataForOrigin', { origin, storageTypes: 'all' });
    await cdp.send('Network.clearBrowserCache');
  }
  return { page, cdp };
}

/** Closes a tab, and its context unless the browser is attached. */
async function closePage(page) {
  opened.delete(page);
  if (attached) await page.close();
  else await page.context().close();
}

try {
  for (const mode of ['cold', 'throttled']) {
    const samples = [];
    for (let i = 0; i < runs; i++) {
      const { page, cdp } = await coldPage(mode);
      if (mode === 'throttled') {
        await cdp.send('Network.enable');
        await cdp.send('Network.emulateNetworkConditions', THROTTLE);
      }
      samples.push(await measure(page, () => page.goto(url)));
      await closePage(page);
      console.log(mode, i + 1, JSON.stringify(samples.at(-1)));
    }
    modes[mode] = { median: summarize(samples), samples };
  }

  const { page } = await coldPage('cached');
  const context = page.context();
  await page.goto(url);
  await page
    .getByTestId('offline-status')
    .filter({ hasText: 'cached for offline use from the next load' })
    .waitFor({ timeout: LOAD_TIMEOUT_MS });
  // Keep the context: the reopened tabs below share its cache.
  opened.delete(page);
  await page.close();
  const samples = [];
  let offline = null;
  for (let i = 0; i < runs; i++) {
    // Reopen the app in the same profile, as a returning user would.
    const again = await context.newPage();
    opened.add(again);
    again.on('pageerror', (e) => errors.push(`cached: ${e.message}`));
    samples.push(await measure(again, () => again.goto(url)));
    offline = await again.getByTestId('offline-status').textContent();
    opened.delete(again);
    await again.close();
    console.log('cached', i + 1, JSON.stringify(samples.at(-1)));
  }
  modes.cached = { median: summarize(samples), samples, offlineStatus: offline };

  // An app-identical update: same files, new bundle id. Unchanged chunks
  // such as Cesium should be copied from the previous cache.
  const sw = await readFile(join(dist, 'sw.js'), 'utf8');
  const start = sw.indexOf('"{\\"version\\":1');
  if (start < 0) throw new Error('no manifest in sw.js');
  let end = start + 1;
  while (sw[end] !== '"') end += sw[end] === '\\' ? 2 : 1;
  const manifest = JSON.parse(JSON.parse(sw.slice(start, end + 1)));
  manifest.bundle = createHash('sha256')
    .update(`${manifest.bundle} reuse`)
    .digest('hex')
    .slice(0, 32);
  const nextSw = sw.slice(0, start) + JSON.stringify(JSON.stringify(manifest)) + sw.slice(end + 1);
  // Service-worker update checks bypass page routes, so replace the preview
  // server with one that can serve the next sw.js on the same origin.
  await server.close();
  const downloaded = [];
  const types = {
    '.html': 'text/html; charset=utf-8',
    '.js': 'text/javascript',
    '.css': 'text/css',
    '.wasm': 'application/wasm',
    '.json': 'application/json',
    '.webmanifest': 'application/manifest+json',
  };
  const updateServer = createServer((req, res) => {
    const pathname = new URL(req.url ?? '/', 'http://x').pathname;
    downloaded.push(pathname);
    const path = pathname === '/' ? 'index.html' : decodeURIComponent(pathname.slice(1));
    const send = (body, type) => {
      res.writeHead(200, { 'content-type': type, 'cache-control': 'no-cache' });
      res.end(body);
    };
    if (path === 'sw.js') {
      send(nextSw, 'text/javascript');
      return;
    }
    readFile(join(dist, path))
      .then((body) => send(body, types[extname(path)] ?? 'application/octet-stream'))
      .catch(() => {
        res.writeHead(404).end();
      });
  });
  await new Promise((resolve) => updateServer.listen(port, '127.0.0.1', resolve));
  const updatePage = await context.newPage();
  opened.add(updatePage);
  await updatePage.goto(url);
  await updatePage.getByTestId('offline-status').waitFor({ timeout: LOAD_TIMEOUT_MS });
  downloaded.length = 0;
  await updatePage.evaluate(async () => {
    const registration = await navigator.serviceWorker.getRegistration();
    await registration?.update().catch(() => undefined);
  });
  await updatePage.getByTestId('update-ready').waitFor({ timeout: LOAD_TIMEOUT_MS });
  const cesium = sizes.files
    .map((f) => `/${f.path}`)
    .filter((path) => /\/cesium-[^/]+\.js$/.test(path));
  modes.updateReuse = {
    bundle: manifest.bundle,
    downloaded: [...new Set(downloaded)].sort(),
    cesiumRequested: cesium.filter((path) => downloaded.includes(path)),
    reusedCesium: cesium.length > 0 && cesium.every((path) => !downloaded.includes(path)),
  };
  console.log('updateReuse', JSON.stringify(modes.updateReuse));
  if (!modes.updateReuse.reusedCesium) errors.push('offline update re-downloaded the Cesium chunk');
  opened.delete(updatePage);
  await updatePage.close();
  await new Promise((resolve) => updateServer.close(resolve));
  if (!attached) await context.close();
} finally {
  for (const page of opened) await page.close().catch(() => undefined);
  await browser.close().catch(() => undefined);
  await server.close().catch(() => undefined);
}

const result = {
  label,
  date: new Date().toISOString(),
  build: sizes.precache.uiBuild,
  device: process.env.BENCH_DEVICE ?? 'local desktop',
  host: {
    platform: platform(),
    release: release(),
    cpu: cpus()[0]?.model ?? null,
    cores: cpus().length,
    loadavg: loadavg(),
  },
  browser: {
    name: `Chromium ${browser.version()}`,
    attached: Boolean(cdpUrl),
    headless: !cdpUrl,
    args: cdpUrl ? null : chromiumArgs,
  },
  viewport: cdpUrl ? null : VIEWPORT,
  runs,
  throttle: THROTTLE,
  server: 'vite preview (loopback)',
  milestones: {
    fcp: 'first-contentful-paint',
    shell: 'toolbar and status panel in the DOM',
    canvas: 'Cesium canvas in the DOM',
    core: 'core worker reports Ready and the site name',
    map: 'second animation frame after both canvas and core',
  },
  sizes,
  modes,
  errors,
};
await mkdir(outDir, { recursive: true });
const slug = result.device.toLowerCase().replace(/[^a-z0-9]+/g, '-');
const file = join(outDir, `${result.date.slice(0, 10)}-${slug}-load-${label}.json`);
await writeFile(file, JSON.stringify(result, null, 2) + '\n');
const kb = (n) => (n / 1000).toFixed(1) + ' kB';
for (const group of ['shell', 'preloaded', 'later', 'all'])
  console.log(group, kb(sizes[group].bytes), `(gzip ${kb(sizes[group].gzip)})`);
for (const [mode, sample] of Object.entries(modes))
  console.log(mode, JSON.stringify(sample.median ?? sample));
console.log(`wrote ${file}`);
if (errors.length) {
  console.error(errors.join('\n'));
  process.exitCode = 1;
}
