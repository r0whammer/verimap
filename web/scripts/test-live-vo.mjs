/* global document, ImageData, MutationObserver */
// Experimental visual odometry → live map, end to end in Chromium without a
// phone (docs/live-vo.md): a fake sensor channel feeds the real map worker
// and WASM core, the estimator runs in its real worker, and ray-cast frames
// of a synthetic room walking 5 cm north per frame stand in for the video.
//   LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-vo.mjs
// Off (the default), frames are not even requested and the position stays
// assumed at the start; on, the trail moves north; off again, tracking is
// reported lost and the trail holds still.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { chromium } from '@playwright/test';
import { depthFrame } from '../public/live-map.mjs';
import { createEstimator, matrixQuat } from '../public/live-vo.mjs';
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

// A gap between frames, through the real WASM core (the map worker's
// LiveIngest): the estimator tracks frames at 0.2–0.4 s, then sees frames
// at 1.7 and 1.8 s. Its loss is stamped just after 0.4 s, so a depth frame
// captured inside the gap (1.0 s) is refused as tracking_lost instead of
// being placed at the last pose; one captured while tracking is placed.
// Depth committed before a late loss report arrives is not retracted.
{
  const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
  initSync({
    module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
  });
  const session = LiveIngest.local();
  const offer = (messages) => {
    session.offer(messages);
    return JSON.parse(session.drain());
  };
  const offerDepth = (tUs, counter) => {
    session.offerDepth(
      depthFrame(
        { grid: depthGrid() },
        { width: 32, height: 24, camera: { fx: 24, fy: 24 }, time: { phoneCaptureUs: tUs } },
        { counter, cameraHeightM: 1.4 },
      ).json,
    );
    return JSON.parse(session.drain());
  };
  try {
    offer([
      JSON.stringify({
        v: 1,
        kind: 'hello',
        source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        clock: 'phone-perf',
        wall_unix_ms: '1765800000000',
        t_us: String(T0),
        ua: 'test',
      }),
      ...Array.from({ length: 19 }, (_, i) => orientation(i, T0 + 100_000 * (i + 1))),
    ]);
    const estimator = createEstimator();
    const messages = [
      [0, 0.2],
      [1, 0.3],
      [2, 0.4],
      [3, 1.7],
      [4, 1.8],
    ]
      .map(([i, t]) =>
        estimator.step({
          image: renderFrame({ width: W, height: H, camera, R, C: [0, STEP_M * i, 1.4] }),
          width: W,
          height: H,
          camera,
          tUs: T0 + Math.round(t * 1e6),
          quat: matrixQuat(R),
          heightM: 1.4,
        }),
      )
      .map((r) => r.message)
      .filter(Boolean);
    assert.deepEqual(
      messages.map((m) => [JSON.parse(m).tracking, JSON.parse(m).t_us]),
      [
        ['tracking', String(T0 + 300_000)],
        ['tracking', String(T0 + 400_000)],
        ['lost', String(T0 + 400_001)],
        ['tracking', String(T0 + 1_800_000)],
      ],
    );
    for (const m of messages) {
      const answer = offer([m]);
      assert.equal(answer.rejects?.length ?? 0, 0, JSON.stringify(answer));
    }
    const status = JSON.parse(session.status());
    assert.deepEqual(
      [status.relative.poses, status.relative.lost, status.relative.resets],
      ['3', '1', '1'],
      JSON.stringify(status.relative),
    );
    const inGap = offerDepth(T0 + 1_000_000, 1);
    assert.equal(inGap.reject?.code, 'tracking_lost', JSON.stringify(inGap.reject));
    assert.equal(inGap.cells, 0);
    const tracked = offerDepth(T0 + 350_000, 2);
    assert.equal(tracked.reject, null, JSON.stringify(tracked.reject));
    assert.ok(tracked.cells > 0);
    console.log('Live VO: depth inside a frame gap is refused as tracking_lost: passed.');
  } finally {
    session.free();
  }
}
// Pause 5.5 s, resume 6.5 s: a backdated loss is visibility_conflict. A loss
// stamped after resume closes tracking, so delayed depth at 6.7 s is refused.
{
  const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
  initSync({
    module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
  });
  const session = LiveIngest.local();
  const offer = (messages) => {
    session.offer(messages);
    return JSON.parse(session.drain());
  };
  const offerDepth = (tUs, counter) => {
    session.offerDepth(
      depthFrame(
        { grid: depthGrid() },
        { width: 32, height: 24, camera: { fx: 24, fy: 24 }, time: { phoneCaptureUs: tUs } },
        { counter, cameraHeightM: 1.4 },
      ).json,
    );
    return JSON.parse(session.drain());
  };
  const pose = (seq, tUs, reset) =>
    JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: String(seq),
      t_us: String(tUs),
      tracking: 'tracking',
      reset,
      position_m: [0, 0.05, 0],
      quat_xyzw: matrixQuat(R),
      sigma_m: 0.05,
    });
  const lost = (seq, tUs) =>
    JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: String(seq),
      t_us: String(tUs),
      tracking: 'lost',
      reset: false,
      position_m: null,
      quat_xyzw: null,
      sigma_m: null,
    });
  try {
    offer([
      JSON.stringify({
        v: 1,
        kind: 'hello',
        source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        clock: 'phone-perf',
        wall_unix_ms: '1765800000000',
        t_us: String(T0),
        ua: 'test',
      }),
      ...Array.from({ length: 19 }, (_, i) => orientation(i, T0 + 100_000 * (i + 1))),
    ]);
    assert.equal(offer([pose(0, T0 + 400_000, true)]).rejects?.length ?? 0, 0);
    assert.equal(
      offer([
        JSON.stringify({
          v: 1,
          kind: 'visibility',
          seq: '19',
          t_us: String(T0 + 500_000),
          state: 'paused',
        }),
      ]).rejects?.length ?? 0,
      0,
    );
    assert.equal(
      offer([
        JSON.stringify({
          v: 1,
          kind: 'visibility',
          seq: '20',
          t_us: String(T0 + 1_500_000),
          state: 'resumed',
        }),
      ]).rejects?.length ?? 0,
      0,
    );
    const backdated = offer([lost(1, T0 + 400_001)]);
    assert.equal(backdated.rejects?.[0]?.code, 'visibility_conflict', JSON.stringify(backdated));
    const closed = offer([lost(1, T0 + 1_500_001)]);
    assert.equal(closed.rejects?.length ?? 0, 0, JSON.stringify(closed));
    const delayed = offerDepth(T0 + 1_700_000, 1);
    assert.equal(delayed.reject?.code, 'tracking_lost', JSON.stringify(delayed.reject));
    assert.equal(delayed.cells, 0);
    console.log('Live VO: a loss after phone resume refuses delayed depth: passed.');
  } finally {
    session.free();
  }
}
// The live page must queue resume before the closing loss. A loss stamped
// after the resume time is still refused if it is offered while paused.
{
  const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
  initSync({
    module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
  });
  const session = LiveIngest.local();
  const offer = (messages) => {
    session.offer(messages);
    return JSON.parse(session.drain());
  };
  const offerDepth = (tUs, counter) => {
    session.offerDepth(
      depthFrame(
        { grid: depthGrid() },
        { width: 32, height: 24, camera: { fx: 24, fy: 24 }, time: { phoneCaptureUs: tUs } },
        { counter, cameraHeightM: 1.4 },
      ).json,
    );
    return JSON.parse(session.drain());
  };
  const pose = (seq, tUs, reset) =>
    JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: String(seq),
      t_us: String(tUs),
      tracking: 'tracking',
      reset,
      position_m: [0, 0.05, 0],
      quat_xyzw: matrixQuat(R),
      sigma_m: 0.05,
    });
  const lost = (seq, tUs) =>
    JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: String(seq),
      t_us: String(tUs),
      tracking: 'lost',
      reset: false,
      position_m: null,
      quat_xyzw: null,
      sigma_m: null,
    });
  try {
    offer([
      JSON.stringify({
        v: 1,
        kind: 'hello',
        source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        clock: 'phone-perf',
        wall_unix_ms: '1765800000000',
        t_us: String(T0),
        ua: 'test',
      }),
      ...Array.from({ length: 19 }, (_, i) => orientation(i, T0 + 100_000 * (i + 1))),
    ]);
    assert.equal(offer([pose(0, T0 + 400_000, true)]).rejects?.length ?? 0, 0);
    assert.equal(
      offer([
        JSON.stringify({
          v: 1,
          kind: 'visibility',
          seq: '19',
          t_us: String(T0 + 500_000),
          state: 'paused',
        }),
      ]).rejects?.length ?? 0,
      0,
    );
    const whilePaused = offer([lost(1, T0 + 1_500_001)]);
    assert.equal(
      whilePaused.rejects?.[0]?.code,
      'visibility_conflict',
      JSON.stringify(whilePaused),
    );
    assert.equal(
      offer([
        JSON.stringify({
          v: 1,
          kind: 'visibility',
          seq: '20',
          t_us: String(T0 + 1_500_000),
          state: 'resumed',
        }),
      ]).rejects?.length ?? 0,
      0,
    );
    const closed = offer([lost(1, T0 + 1_500_001)]);
    assert.equal(closed.rejects?.length ?? 0, 0, JSON.stringify(closed));
    const delayed = offerDepth(T0 + 1_700_000, 1);
    assert.equal(delayed.reject?.code, 'tracking_lost', JSON.stringify(delayed.reject));
    assert.equal(delayed.cells, 0);
    console.log('Live VO: a loss offered while still paused is refused: passed.');
  } finally {
    session.free();
  }
}
// A full inbox refuses a kept relative-pose loss instead of queuing it.
{
  const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
  initSync({
    module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
  });
  const session = LiveIngest.local();
  try {
    session.offer([
      JSON.stringify({
        v: 1,
        kind: 'hello',
        source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
        clock: 'phone-perf',
        wall_unix_ms: '1765800000000',
        t_us: String(T0),
        ua: 'test',
      }),
    ]);
    JSON.parse(session.drain());
    session.offer([
      JSON.stringify({
        v: 1,
        kind: 'relative_pose',
        source: 'desktop-vio:frame-tap',
        seq: '0',
        t_us: String(T0 + 400_000),
        tracking: 'tracking',
        reset: true,
        position_m: [0, 0.05, 0],
        quat_xyzw: matrixQuat(R),
        sigma_m: 0.05,
      }),
    ]);
    JSON.parse(session.drain());
    const fillers = Array.from({ length: 1024 }, (_, i) =>
      JSON.stringify({
        v: 1,
        kind: 'relative_pose',
        source: 'desktop-vio:frame-tap',
        seq: String(i + 1),
        t_us: String(T0 + 500_000 + i),
        tracking: 'tracking',
        reset: false,
        position_m: [0, 0.05, 0],
        quat_xyzw: matrixQuat(R),
        sigma_m: 0.05,
      }),
    );
    assert.equal(session.offer(fillers), 1024);
    const queued = session.offer([
      JSON.stringify({
        v: 1,
        kind: 'relative_pose',
        source: 'desktop-vio:frame-tap',
        seq: '2000',
        t_us: String(T0 + 2_000_000),
        tracking: 'lost',
        reset: false,
        position_m: null,
        quat_xyzw: null,
        sigma_m: null,
      }),
    ]);
    assert.equal(queued, 0, 'a full inbox refuses the loss');
    console.log('Live VO: a full inbox refuses a tracking loss: passed.');
  } finally {
    session.free();
  }
}
// The depth model's pooled grid for the camera at PITCH_DEG: floor 1.4 m
// below, a wall 4.5 m north (as in test-live-depth-map.mjs).
function depthGrid() {
  const beta = -((90 + PITCH_DEG) * Math.PI) / 180;
  const values = new Float32Array(32 * 24);
  for (let i = 0; i < values.length; i++) {
    const y0 = (Math.floor(i / 32) + 0.5 - 12) / 24;
    const y = y0 * Math.cos(beta) - Math.sin(beta);
    const z = y0 * Math.sin(beta) + Math.cos(beta);
    let depth = Infinity;
    if (z < 0) depth = 1.4 / -z;
    if (y > 0) {
      const wall = 4.5 / y;
      if (wall < depth && wall * z >= -1.4 && wall * z <= 1.1) depth = wall;
    }
    values[i] = 2 / depth + 0.1;
  }
  return { width: 32, height: 24, values };
}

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
  // with its phone capture time; spaced at least 200 ms apart (5 frames/s).
  async function offer(i) {
    page.evaluate(
      (data) => globalThis.channel.dispatchEvent(new MessageEvent('message', { data })),
      orientation(seq++, frameUs(i) + 20_000),
    );
    await page.waitForTimeout(200);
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
  // An out-of-site pose is refused by Rust. The estimator is told, so it
  // does not keep integrating as if that pose had been placed.
  await page.evaluate(
    (text) => globalThis.map.relativePose(text),
    JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: '999',
      t_us: String(frameUs(FRAMES - 1) + 50_000),
      tracking: 'tracking',
      reset: false,
      position_m: [1500, 0, 0],
      quat_xyzw: [0, 0, 0, 1],
      sigma_m: 0.05,
    }),
  );
  await page.waitForFunction(
    () => /map refused the pose/.test(document.querySelector('#map-vo-status').textContent),
    null,
    { timeout: 10_000 },
  );
  const trail = await page.evaluate(() => globalThis.map.trail());
  const north = trail.at(-1).y_mm - trail[0].y_mm;
  const east = trail.at(-1).x_mm - trail[0].x_mm;
  assert.ok(
    Math.abs(north - expected * 1000) <= 50 && Math.abs(east) <= 50,
    `trail moved ${east}, ${north} mm`,
  );

  // Pause then resume: the map and the VO line both report the loss.
  await page.evaluate(
    (messages) => {
      for (const data of messages)
        globalThis.channel.dispatchEvent(new MessageEvent('message', { data }));
    },
    [
      JSON.stringify({
        v: 1,
        kind: 'visibility',
        seq: String(seq++),
        t_us: String(frameUs(FRAMES - 1) + 100_000),
        state: 'paused',
      }),
      JSON.stringify({
        v: 1,
        kind: 'visibility',
        seq: String(seq++),
        t_us: String(frameUs(FRAMES - 1) + 200_000),
        state: 'resumed',
      }),
    ],
  );
  await page.waitForFunction(
    () => document.querySelector('#map-status').textContent.includes('Tracking lost'),
    null,
    { timeout: 10_000 },
  );
  assert.match(await voLine(), /^VO \(experimental\): lost/);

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
  console.log('Live VO: off by default, trail moves when on, holds when off: passed.');

  // A new map whose transport refuses everything once told to: the final
  // loss report is retried while stopping (the line says so), and when it
  // never gets through the line says so instead of claiming the trail holds.
  await page.evaluate(
    async (messages) => {
      const { attachLiveMap } = await import('/live-map.mjs');
      const { createVoController } = await import('/live-vo-client.mjs');
      globalThis.map();
      const channel = new EventTarget();
      globalThis.channel = channel;
      globalThis.lines = [];
      new MutationObserver((records) =>
        records.forEach((r) => r.addedNodes.forEach((n) => globalThis.lines.push(n.textContent))),
      ).observe(document.querySelector('#map-vo-status'), { childList: true });
      globalThis.map = attachLiveMap(channel, {
        createVo: (options) =>
          createVoController({
            ...options,
            retries: 3,
            retryMs: 100,
            inject: (text) => !globalThis.refuseVo && options.inject(text),
          }),
      });
      for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
    },
    [hello, orientation(seq++, T0 + 100_000)],
  );
  await page.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('Local frame'),
  );
  await page.locator('#map-vo').check();
  for (let i = 3; i < 7; i++) {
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
    () => document.querySelector('#map-status').textContent.includes('Visual tracking'),
    null,
    { timeout: 10_000 },
  );
  await page.evaluate(() => (globalThis.refuseVo = true));
  await page.locator('#map-vo').uncheck();
  await page.waitForFunction(
    () => document.querySelector('#map-vo-status').textContent.startsWith('Visual odometry off;'),
    null,
    { timeout: 10_000 },
  );
  assert.equal(
    await voLine(),
    'Visual odometry off; loss not delivered: the map may hold the last pose.',
  );
  const lines = await page.evaluate(() => globalThis.lines);
  assert.ok(
    lines.some((line) => line.includes('retrying the loss report')),
    lines.join('\n'),
  );
  assert.doesNotMatch(await status(), /Tracking lost/);
  console.log('Live VO: an undelivered final loss is retried and reported: passed.');

  // A mode switch must not replay a desktop VO pose onto the replacement
  // map. Stall the old worker so the switch is still waiting, inject one
  // pose, then let the old worker finish.
  {
    const switched = await browser.newPage({ ignoreHTTPSErrors: true });
    await switched.addInitScript(() => {
      const Native = globalThis.Worker;
      globalThis.Worker = class extends Native {
        constructor(...args) {
          super(...args);
          if (!String(args[0]).endsWith('live-map-worker.mjs')) return;
          globalThis.mapWorker = this;
          this.addEventListener('message', (event) => {
            if (event.data?.status) globalThis.lastMapStatus = event.data.status;
          });
          const post = this.postMessage.bind(this);
          this.postMessage = (...msg) => {
            if (globalThis.stallMap) {
              (globalThis.stalledPosts ??= []).push(msg);
              return;
            }
            return post(...msg);
          };
          globalThis.releaseMap = () => {
            globalThis.stallMap = false;
            for (const msg of globalThis.stalledPosts ?? []) post(...msg);
            globalThis.stalledPosts = [];
          };
        }
      };
    });
    await switched.goto(base + '/live.html');
    await switched.evaluate(
      async (messages) => {
        const { attachLiveMap } = await import('/live-map.mjs');
        const channel = new EventTarget();
        globalThis.channel = channel;
        globalThis.map = attachLiveMap(channel);
        for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
      },
      [hello, orientation(0, T0 + 100_000)],
    );
    await switched.waitForFunction(() =>
      document.querySelector('#map-status').textContent.includes('Local frame'),
    );
    await switched.locator('#map-mode').waitFor({ state: 'visible' });
    await switched.waitForFunction(() => !document.querySelector('#map-mode').disabled);
    const pose = JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: '0',
      t_us: String(T0 + 200_000),
      tracking: 'tracking',
      reset: true,
      position_m: [0, 0.05, 0],
      quat_xyzw: [0, 0, 0, 1],
      sigma_m: 0.05,
    });
    assert.equal(await switched.evaluate((text) => globalThis.map.relativePose(text), pose), true);
    await switched.waitForFunction(() =>
      document.querySelector('#map-status').textContent.includes('Visual tracking'),
    );
    await switched.evaluate(() => {
      globalThis.stallMap = true;
      const select = document.querySelector('#map-mode');
      select.value = 'gps';
      select.dispatchEvent(new Event('change'));
    });
    await switched.waitForFunction(() => document.querySelector('#map-mode').disabled);
    assert.equal(await switched.evaluate(() => globalThis.map.wantsFrames()), false);
    const late = JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: 'desktop-vio:frame-tap',
      seq: '1',
      t_us: String(T0 + 300_000),
      tracking: 'tracking',
      reset: false,
      position_m: [0, 0.1, 0],
      quat_xyzw: [0, 0, 0, 1],
      sigma_m: 0.05,
    });
    await switched.evaluate((text) => globalThis.map.relativePose(text), late);
    await switched.evaluate(() => globalThis.releaseMap());
    await switched.waitForFunction(() => !document.querySelector('#map-mode').disabled, null, {
      timeout: 10_000,
    });
    await switched.waitForFunction(
      () => /GPS|Waiting for GPS/.test(document.querySelector('#map-status').textContent),
      null,
      { timeout: 10_000 },
    );
    const gpsStatus = await switched.locator('#map-status').textContent();
    assert.doesNotMatch(gpsStatus, /Visual tracking/);
    assert.equal(await switched.evaluate(() => globalThis.map.trail().length), 0);
    // The old worker's last status still names that session. Ask the
    // replacement worker for a fresh status.
    await switched.evaluate(
      (data) => {
        globalThis.lastMapStatus = undefined;
        globalThis.channel.dispatchEvent(new MessageEvent('message', { data }));
      },
      orientation(1, T0 + 400_000),
    );
    await switched.waitForFunction(() => globalThis.lastMapStatus, null, { timeout: 10_000 });
    const relative = await switched.evaluate(() => globalThis.lastMapStatus?.relative ?? null);
    assert.equal(relative, null, JSON.stringify(relative));
    await switched.close();
    console.log('Live VO: a mode switch does not replay old VO poses: passed.');
  }

  // A read-only saved walk has no live video: VO stays off and disabled.
  const restored = await page.evaluate(async () => {
    const { attachLiveMap } = await import('/live-map.mjs');
    globalThis.map();
    const box = document.querySelector('#map-vo');
    globalThis.map = attachLiveMap(new EventTarget(), { restore: true });
    const disabled = box.disabled;
    box.checked = true;
    box.dispatchEvent(new Event('change'));
    const result = {
      disabled,
      wantsFrames: globalThis.map.wantsFrames(),
      line: document.querySelector('#map-vo-status').textContent,
    };
    box.checked = false;
    globalThis.map();
    return result;
  });
  assert.deepEqual(restored, {
    disabled: true,
    wantsFrames: false,
    line: 'Visual odometry needs live video.',
  });
  assert.deepEqual(failures, []);
  console.log('Live VO: disabled for a restored saved walk: passed.');
} finally {
  await browser.close();
}
