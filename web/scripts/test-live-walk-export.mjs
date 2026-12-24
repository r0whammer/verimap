/* global document */
// Live walk → file → Rust core, end to end in Chromium without a phone or the
// depth model (issue #103): a fake sensor channel and a ray-cast synthetic
// room feed the real live map worker; the walk downloaded from live.html is
// then opened by the WASM core, which must find the same chunk count and
// scene hash.
// Needs `just wasm && just build` and scripts/live-server.mjs (LIVE_URL).
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from '@playwright/test';
import { PROTOCOL_VERSION } from '../src/generated/protocol.ts';

const W = 32;
const H = 24;
const F = 24;
const T0 = 5_000_000;
const PITCH = (30 * Math.PI) / 180;

// Portrait rear camera facing north, pitched down (as in test-live-depth-map).
const half = (Math.PI / 2 - PITCH) / 2;
const deviceQuat = [Math.sin(half), 0, 0, Math.cos(half)];
const beta = -(Math.PI / 2 + PITCH);
const grid = [];
for (let i = 0; i < W * H; i++) {
  const [y0, z0] = [(Math.floor(i / W) + 0.5 - 12) / F, 1];
  const y = y0 * Math.cos(beta) - z0 * Math.sin(beta);
  const z = y0 * Math.sin(beta) + z0 * Math.cos(beta);
  let depth = Infinity;
  if (z < 0) depth = 1.4 / -z;
  if (y > 0) {
    const wall = 4.5 / y;
    if (wall < depth && wall * z >= -1.4 && wall * z <= 1.1) depth = wall;
  }
  grid.push(2 / depth + 0.1);
}

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
try {
  const context = await browser.newContext({ ignoreHTTPSErrors: true, acceptDownloads: true });
  const page = await context.newPage();
  const failures = [];
  page.on('pageerror', (error) => failures.push(error.message));
  await page.goto(base + '/live.html');
  const messages = [
    JSON.stringify({
      v: 1,
      kind: 'hello',
      source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
      clock: 'phone-perf',
      wall_unix_ms: '1765800000000',
      t_us: String(T0),
      ua: 'test',
    }),
    JSON.stringify({
      v: 1,
      kind: 'orientation',
      seq: '0',
      t_us: String(T0 + 100_000),
      absolute: false,
      quat_xyzw: deviceQuat,
    }),
  ];
  await page.evaluate(async (messages) => {
    const { attachLiveMap } = await import('/live-map.mjs');
    const channel = new EventTarget();
    globalThis.map = attachLiveMap(channel);
    for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
  }, messages);
  await page.waitForFunction(() =>
    /Local frame|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  const sent = await page.evaluate(
    ({ grid, W, H, F, t }) =>
      globalThis.map.depth(
        { grid: { width: W, height: H, values: Float32Array.from(grid) } },
        { width: W, height: H, camera: { fx: F, fy: F }, time: { phoneReceiveUs: t } },
      ),
    { grid, W, H, F, t: T0 + 150_000 + 80_000 },
  );
  assert.equal(sent, true);
  await page.waitForFunction(() =>
    /Depth: \d+ cells mapped/.test(document.querySelector('#map-status').textContent),
  );
  // The warning is visible before anything is downloaded.
  const warning = page.locator('#walk-warning');
  await warning.waitFor();
  const privacy = await warning.textContent();
  assert.match(privacy, /real location.*room layout/s);

  const saved = page.waitForEvent('download');
  await page.locator('#walk-save').click();
  const download = await saved;
  const path = await download.path();
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.startsWith('Walk saved'),
  );
  const summary = await page.locator('#walk-status').textContent();
  console.log(summary);
  const [, chunks, hash] = summary.match(/Walk saved: (\d+) chunks? · scene hash ([0-9a-f]{16})/);
  assert.ok(Number(chunks) > 0, summary);
  const file = await readFile(path, 'utf8');
  assert.match(file, /^VeriMap-walk\/1 site=live-phone /);
  assert.doesNotMatch(file, /inverse_depth|data:image/, 'no depth images or video');
  assert.equal(await warning.textContent(), privacy);

  // Switching to GPS without a fix gives a real export refusal.
  await page.locator('#map-mode').selectOption('gps');
  await page.locator('#walk-save').click();
  await page
    .locator('#walk-status')
    .filter({ hasText: /Walk not exported: .*anchor/ })
    .waitFor();
  assert.ok(await warning.isVisible());
  assert.equal(await warning.textContent(), privacy);

  // The core reads it back with the same chunks and scene hash. A changed byte
  // fails the integrity check and leaves the opened walk as it was.
  const tampered = file.replace('"trail_dropped":"0"', '"trail_dropped":"1"');
  assert.notEqual(tampered, file);
  assert.equal(Buffer.byteLength(tampered), Buffer.byteLength(file));
  const { opened, before, refused, after } = await page.evaluate(
    async ({ protocol, file, tampered }) => {
      const { default: init, Core, coreBuild } = await import('/verimap_core.js');
      await init();
      const core = new Core();
      const send = (request) => JSON.parse(core.handle(JSON.stringify(request)));
      send({ type: 'hello', protocol, ui_build: coreBuild() });
      const opened = JSON.parse(core.open_capture(file));
      const before = send({ type: 'state_hash' });
      const refused = JSON.parse(core.open_capture(tampered));
      const after = send({ type: 'state_hash' });
      core.free();
      return { opened, before, refused, after };
    },
    { protocol: PROTOCOL_VERSION, file, tampered },
  );
  assert.equal(opened.type, 'scene', JSON.stringify(opened));
  const { capture } = opened.update.timeline;
  assert.deepEqual(capture.walk.sources, ['phone-live-depth']);
  assert.equal(capture.walk.origin, 'local_nominal');
  assert.equal(capture.trail.length, 1);
  assert.equal(String(opened.update.chunks.length), chunks);
  assert.equal(before.hash, hash);
  assert.match(JSON.stringify(refused), /integrity check failed/);
  assert.deepEqual(after, before);
  assert.deepEqual(failures, []);
  console.log(`Live walk export: ${chunks} chunks, scene hash ${hash} matched in the core.`);
} finally {
  await browser.close();
}
