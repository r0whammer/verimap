/* global document, ImageData */
// Experimental visual odometry → live map, end to end in Chromium without a
// phone (docs/live-vo.md): a fake sensor channel feeds the real map worker
// and WASM core, the estimator runs in its real worker, and ray-cast frames
// of a synthetic room walking 5 cm north per frame stand in for the video.
//   LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-vo.mjs
// Off (the default), frames are not even requested and the position stays
// assumed at the start; on, the trail moves north; off again, tracking is
// reported lost and the trail holds still.
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';
import { cameraRotation, pinhole, renderFrame } from './live-vo-synth.mjs';

const W = 320;
const H = 240;
const T0 = 5_000_000;
const PITCH_DEG = 45;
const STEP_M = 0.05;
const FRAMES = 14;
const camera = pinhole(W, H);
const R = cameraRotation(0, PITCH_DEG);
const frames = Array.from({ length: FRAMES }, (_, i) =>
  Buffer.from(renderFrame({ width: W, height: H, camera, R, C: [0, STEP_M * i, 1.4] })).toString(
    'base64',
  ),
);
// Portrait rear camera facing north, pitched down: T_enu_from_device is a
// rotation about east by (90° − pitch) (as in test-live-depth-map.mjs).
const half = ((90 - PITCH_DEG) * Math.PI) / 360;
const deviceQuat = [Math.sin(half), 0, 0, Math.cos(half)];
const frameUs = (i) => T0 + 200_000 + i * 100_000;
const orientation = (seq, tUs) =>
  JSON.stringify({
    v: 1,
    kind: 'orientation',
    seq: String(seq),
    t_us: String(tUs),
    absolute: false,
    quat_xyzw: deviceQuat,
  });

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
try {
  const page = await browser.newPage({ ignoreHTTPSErrors: true });
  const failures = [];
  page.on('pageerror', (error) => failures.push(error.message));
  page.on('console', (m) => {
    if (m.type() === 'error') console.error(m.text());
  });
  await page.goto(base + '/live.html');
  const hello = JSON.stringify({
    v: 1,
    kind: 'hello',
    source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
    clock: 'phone-perf',
    wall_unix_ms: '1765800000000',
    t_us: String(T0),
    ua: 'test',
  });
  await page.evaluate(
    async (messages) => {
      const { attachLiveMap } = await import('/live-map.mjs');
      const channel = new EventTarget();
      globalThis.channel = channel;
      globalThis.map = attachLiveMap(channel);
      for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
    },
    [hello, orientation(0, T0 + 100_000)],
  );
  const status = () => page.locator('#map-status').textContent();
  const voLine = () => page.locator('#map-vo-status').textContent();
  await page.waitForFunction(() =>
    /Local frame|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await status(), /Local frame/);
  assert.equal(await page.locator('#map-vo').isChecked(), false, 'off by default');
  assert.match(
    await page.locator('label:has(#map-vo)').textContent(),
    /Visual odometry\s+\(experimental\)/,
  );

  let seq = 1;
  // One orientation just after the frame's capture time, then the frame,
  // with its phone capture time; spaced above the 5 frames/s cap.
  async function offer(i) {
    page.evaluate(
      (data) => globalThis.channel.dispatchEvent(new MessageEvent('message', { data })),
      orientation(seq++, frameUs(i) + 20_000),
    );
    await page.waitForTimeout(150);
    return page.evaluate(
      ({ pixels, W, H, camera, tUs }) => {
        const bytes = Uint8ClampedArray.from(atob(pixels), (c) => c.charCodeAt(0));
        return globalThis.map.videoFrame({
          image: new ImageData(bytes, W, H),
          width: W,
          height: H,
          camera,
          time: { phoneCaptureUs: tUs },
        });
      },
      { pixels: frames[i], W, H, camera, tUs: frameUs(i) },
    );
  }

  // Off: the map does not want frames and ignores any it is given.
  assert.equal(await page.evaluate(() => globalThis.map.wantsFrames()), false);
  for (let i = 0; i < 3; i++) assert.equal(await offer(i), false, 'off: frame refused');
  await page.waitForTimeout(300);
  assert.match(await status(), /Position assumed at start/);
  assert.equal(await voLine(), '');

  // On: frames reach the estimator worker; the trail moves north.
  await page.locator('#map-vo').check();
  assert.equal(await page.evaluate(() => globalThis.map.wantsFrames()), true);
  for (let i = 3; i < FRAMES; i++) {
    assert.equal(await offer(i), true);
    await page.waitForFunction(
      (n) => {
        const m = /(\d+) frames/.exec(document.querySelector('#map-vo-status').textContent);
        return m && Number(m[1]) >= n;
      },
      i - 2,
      { timeout: 10_000 },
    );
  }
  await page.waitForFunction(
    () =>
      /Visual tracking.* (\d+\.\d) m from start/.test(
        document.querySelector('#map-status').textContent,
      ),
    null,
    { timeout: 10_000 },
  );
  // The first pose of the segment is placed at the start; later poses move
  // by the estimated displacement, 5 cm per frame.
  const expected = STEP_M * (FRAMES - 1 - 4);
  await page.waitForFunction(
    (expected) => {
      const m = / (\d+\.\d) m from start/.exec(document.querySelector('#map-status').textContent);
      return m && Math.abs(Number(m[1]) - expected) <= 0.1;
    },
    expected,
    { timeout: 10_000 },
  );
  const tracked = await status();
  console.log(tracked);
  console.log(await voLine());
  assert.match(tracked, /Visual tracking \(desktop-vio:frame-tap\)/);
  assert.match(await voLine(), /^VO \(experimental\): tracking/);
  const trail = await page.evaluate(() => globalThis.map.trail());
  const north = trail.at(-1).y_mm - trail[0].y_mm;
  const east = trail.at(-1).x_mm - trail[0].x_mm;
  assert.ok(
    Math.abs(north - expected * 1000) <= 50 && Math.abs(east) <= 50,
    `trail moved ${east}, ${north} mm`,
  );

  // Off again: one loss report, the trail holds still and frames are refused.
  await page.locator('#map-vo').uncheck();
  await page.waitForFunction(
    () => document.querySelector('#map-status').textContent.includes('Tracking lost'),
    null,
    { timeout: 10_000 },
  );
  assert.match(await voLine(), /Visual odometry off/);
  assert.equal(await page.evaluate(() => globalThis.map.wantsFrames()), false);
  const held = await status();
  assert.equal(await offer(FRAMES - 1), false);
  await page.waitForTimeout(400);
  assert.equal(await status(), held);
  assert.deepEqual(failures, []);
  console.log('Live VO: off by default, trail moves when on, holds when off: passed.');
} finally {
  await browser.close();
}
