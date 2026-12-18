/* global document */
// Live walk → Map app, end to end in Chromium without a phone or the depth
// model (issue #103): a fake sensor channel and a ray-cast synthetic room
// feed the real live map worker; the walk downloaded from live.html is then
// opened in the Map app, which must show the same chunk count and scene hash.
// Needs `just wasm && just build` and scripts/live-server.mjs (LIVE_URL).
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { chromium } from '@playwright/test';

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

  // The Map app opens it read-only, with the same chunks and scene hash.
  const app = await context.newPage();
  app.on('pageerror', (error) => failures.push(error.message));
  await app.goto(base + '/');
  await app.getByTestId('core-status').filter({ hasText: 'Ready' }).waitFor({ timeout: 30_000 });
  const input = app.getByTestId('open-walk');
  await input.setInputFiles(path);
  await app.getByTestId('timeline-mode').filter({ hasText: 'Live walk' }).waitFor();
  const provenance = await app.getByTestId('walk-provenance').textContent();
  console.log(provenance);
  assert.match(provenance, /phone-live-depth/);
  assert.match(provenance, /Indoor/);
  assert.match(provenance, /1 phone position(?!s)/);
  const legend = await app.getByText(/Surface · \d+ chunks/).textContent();
  assert.equal(legend.match(/Surface · (\d+) chunks/)[1], chunks);
  await app.getByRole('button', { name: 'Compute state hash', exact: true }).click();
  await app.getByTestId('state-hash').filter({ hasText: hash }).waitFor();

  // A changed byte fails the integrity check and leaves the walk shown.
  const tampered = path + '.tampered';
  const changed = file.replace('"trail_dropped":"0"', '"trail_dropped":"1"');
  assert.notEqual(changed, file);
  assert.equal(Buffer.byteLength(changed), Buffer.byteLength(file));
  await writeFile(tampered, changed);
  await input.setInputFiles(tampered);
  await app.locator('.notice').filter({ hasText: 'integrity check failed' }).waitFor();
  assert.match(await app.getByTestId('timeline-mode').textContent(), /Live walk/);
  assert.equal(await app.getByTestId('walk-provenance').textContent(), provenance);
  assert.equal(await app.getByTestId('state-hash').textContent(), hash);
  await app.getByRole('button', { name: 'Compute state hash', exact: true }).click();
  await app.getByTestId('state-hash').filter({ hasText: hash }).waitFor();
  assert.deepEqual(failures, []);
  console.log(`Live walk export: ${chunks} chunks, scene hash ${hash} matched in the Map app.`);
} finally {
  await browser.close();
}
