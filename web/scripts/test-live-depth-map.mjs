/* global document */
// Depth → map, end to end in Chromium without a phone or the depth model:
// a fake sensor channel feeds the real map worker and WASM core, and a
// ray-cast synthetic room stands in for the depth model's pooled grid.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';
import { depthFrame } from '../public/live-map.mjs';
import { poolGrid } from '../public/live-depth.mjs';

const W = 32;
const H = 24;
const F = 24;
const T0 = 5_000_000;
const PITCH = (30 * Math.PI) / 180;

// Pooling: a 2× block average of a ramp is the ramp's block means.
const ramp = Float32Array.from({ length: 16 * 16 }, (_, i) => i % 16);
const pooled = poolGrid(ramp, 16, 16, 8);
assert.deepEqual([pooled.width, pooled.height], [8, 8]);
assert.equal(pooled.values[0], 0.5);
assert.equal(pooled.values[7], 14.5);
const nan = poolGrid(new Float32Array(64).fill(NaN), 8, 8);
assert.ok(
  nan.values.every((v) => v === 0),
  'cells with no finite input are far',
);

// Portrait rear camera facing north, pitched down: T_enu_from_device is a
// rotation about east by (90° − pitch).
const half = (Math.PI / 2 - PITCH) / 2;
const deviceQuat = [Math.sin(half), 0, 0, Math.cos(half)];
// Camera axes in ENU: rotation about east by −(90° + pitch).
const beta = -(Math.PI / 2 + PITCH);
const grid = new Float32Array(W * H);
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
  grid[i] = 2 / depth + 0.1;
}
const result = { grid: { width: W, height: H, values: grid } };
const frame = (time) => ({ width: W, height: H, camera: { fx: F, fy: F }, time });

// The packaging rules, without a browser.
assert.equal(depthFrame({}, frame({}), { counter: 1, cameraHeightM: 1.4 }).skip, 'no depth grid');
assert.equal(
  depthFrame(result, frame({}), { counter: 1, cameraHeightM: 1.4 }).skip,
  'waiting for the phone clock',
);
const capture = JSON.parse(
  depthFrame(result, frame({ phoneCaptureUs: 7_000_000, clockUncertaintyUs: 3000 }), {
    counter: 3,
    cameraHeightM: 1.5,
  }).json,
);
assert.deepEqual(
  [capture.frame, capture.t_us, capture.t_uncertainty_us, capture.fx, capture.cx],
  ['3', '7000000', '3000', F, 16],
);
assert.equal(capture.fov_assumed, false);
assert.equal(capture.camera_height_m, 1.5);
const assumed = JSON.parse(
  depthFrame(
    result,
    { width: 64, height: 48, time: { phoneReceiveUs: 7_000_000 } },
    {
      counter: 4,
      cameraHeightM: 1.4,
    },
  ).json,
);
assert.equal(assumed.t_us, '6920000', 'receive time minus the assumed latency');
assert.equal(assumed.t_uncertainty_us, '150000');
assert.equal(assumed.fov_assumed, true);
assert.ok(Math.abs(assumed.fx - 32 / (2 * Math.tan((69 * Math.PI) / 360))) < 1e-9);

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
try {
  const page = await browser.newPage({ ignoreHTTPSErrors: true });
  const failures = [];
  page.on('pageerror', (error) => failures.push(error.message));
  page.on('console', (m) => {
    if (m.type() === 'error') console.error(m.text());
  });
  await page.addInitScript(() => {
    const prototype = globalThis.HTMLCanvasElement.prototype;
    const getContext = prototype.getContext;
    prototype.getContext = function (kind, options) {
      return getContext.call(this, kind, { ...options, preserveDrawingBuffer: true });
    };
  });
  await page.goto(base + '/live.html');
  await page.getByText('Record map inputs for verification').click();
  await page.locator('#trace-arm').check();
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
  const status = () => page.locator('#map-status').textContent();
  await page.waitForFunction(() =>
    /Local frame|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await status(), /Local frame/);
  // No phone clock yet: the frame is not sent.
  const values = Array.from(grid);
  assert.equal(
    await page.evaluate(
      ({ values, W, H, F }) =>
        globalThis.map.depth(
          { grid: { width: W, height: H, values: Float32Array.from(values) } },
          { width: W, height: H, camera: { fx: F, fy: F }, time: {} },
        ),
      { values, W, H, F },
    ),
    false,
  );
  await page.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('waiting for the phone clock'),
  );
  // Receive time maps to 150 ms after the orientation, within the pairing window.
  assert.equal(
    await page.evaluate(
      ({ values, W, H, F, t }) =>
        globalThis.map.depth(
          { grid: { width: W, height: H, values: Float32Array.from(values) } },
          { width: W, height: H, camera: { fx: F, fy: F }, time: { phoneReceiveUs: t } },
        ),
      { values, W, H, F, t: T0 + 150_000 + 80_000 },
    ),
    true,
  );
  await page.waitForFunction(() =>
    /cells mapped|Depth: (?!waiting)/.test(document.querySelector('#map-status').textContent),
  );
  const text = await status();
  console.log(text);
  assert.match(text, /Depth: \d+ cells mapped/);
  assert.doesNotMatch(text, /FOV assumed/);
  // The wall renders as orange cells and the floor as teal ones.
  await page.waitForFunction(
    () => {
      const canvas = document.querySelector('#map canvas');
      const gl = canvas?.getContext('webgl2');
      if (!gl) return false;
      const { drawingBufferWidth: w, drawingBufferHeight: h } = gl;
      const pixels = new Uint8Array(w * h * 4);
      gl.readPixels(0, 0, w, h, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
      let orange = 0;
      let teal = 0;
      for (let i = 0; i < pixels.length; i += 4) {
        const [r, g, b] = [pixels[i], pixels[i + 1], pixels[i + 2]];
        if (r > 150 && g > 70 && g < 200 && b < 110 && r > g + 30) orange++;
        if (g > 70 && b > 60 && r < 90 && g > r + 25) teal++;
      }
      return orange > 20 && teal > 20;
    },
    null,
    { timeout: 10_000 },
  );
  // A featureless frame has no floor fit and is refused with guidance.
  await page.evaluate(
    ({ W, H, F, t }) =>
      globalThis.map.depth(
        { grid: { width: W, height: H, values: new Float32Array(W * H).fill(1) } },
        { width: W, height: H, camera: { fx: F, fy: F }, time: { phoneReceiveUs: t } },
      ),
    { W, H, F, t: T0 + 150_000 + 80_000 },
  );
  await page.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('could not fit the floor'),
  );
  // A burst of six frames in one task: two go to the worker, and the viewer
  // keeps only the newest of the other four, counting the three it replaced.
  // The core's slot keeps the latest frame and counts what it replaces, and
  // the newest frame is fitted.
  await page.evaluate(
    ({ values, W, H, F, t }) => {
      for (let i = 0; i < 6; i++)
        globalThis.map.depth(
          { grid: { width: W, height: H, values: Float32Array.from(values) } },
          { width: W, height: H, camera: { fx: F, fy: F }, time: { phoneReceiveUs: t } },
        );
    },
    { values, W, H, F, t: T0 + 150_000 + 80_000 },
  );
  await page.waitForFunction(() => {
    const line = document.querySelector('#map-ingest').textContent;
    const status = document.querySelector('#map-status').textContent;
    return (
      line.includes('3 depth frames superseded (map worker stalled)') &&
      !line.includes('depth frame waiting') &&
      /Depth: \d+ cells mapped/.test(status)
    );
  });
  console.log(await page.locator('#map-ingest').textContent());
  await page.locator('#trace-stop').click();
  const saved = page.waitForEvent('download');
  await page.locator('#trace-save').click();
  const download = await saved;
  const path = await download.path();
  const verify = () =>
    spawnSync(
      process.execPath,
      [fileURLToPath(new URL('./replay-map-inputs.mjs', import.meta.url)), path],
      { encoding: 'utf8' },
    );
  const replay = verify();
  assert.equal(replay.status, 0, replay.stderr);
  const report = JSON.parse(replay.stdout);
  assert.ok(report.matched && report.knownCells > 0 && report.rejected > 0);
  assert.ok(report.depthOffered > report.accepted);
  const rows = (await readFile(path, 'utf8')).trimEnd().split('\n');
  await writeFile(path, rows.slice(0, -1).join('\n'));
  assert.equal(verify().status, 1, 'reject truncated recordings');
  const last = JSON.parse(rows.at(-1));
  rows[rows.length - 1] = JSON.stringify({ ...last, hash: 'incorrect' });
  await writeFile(path, rows.join('\n'));
  const mismatch = verify();
  assert.equal(mismatch.status, 2);
  assert.equal(JSON.parse(mismatch.stderr).error, 'scene_hash_mismatch');
  await page.locator('#trace-clear').click();
  assert.ok(await page.locator('#trace-save').isDisabled());
  console.log('Map replay verified and mismatched checkpoint rejected.', report);
  assert.deepEqual(failures, []);
  console.log('Live depth map: grid pooling, frame packaging, floor fit, chunk rendering passed.');
} finally {
  await browser.close();
}
