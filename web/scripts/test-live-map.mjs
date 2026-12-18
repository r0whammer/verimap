/* global document */
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { chromium } from '@playwright/test';
import { bearing, ingestSummary, trackingSummary, TRANSIT_LIMIT } from '../public/live-map.mjs';

const orientation = { absolute: true, camera_xyzw: [-Math.SQRT1_2, 0, 0, Math.SQRT1_2] };
assert.equal(bearing(orientation), 0);
assert.equal(bearing({ ...orientation, absolute: false }), null);
assert.equal(bearing({ ...orientation, absolute: false }, true), 0);
assert.equal(bearing(null, true), null);
assert.equal(bearing({ ...orientation, camera_xyzw: [0, 0, 0, 1] }), null);
const vio = { source: 'desktop-vio:x', tracking: 'tracking', poses: '1', segment: 1 };
assert.equal(trackingSummary(undefined), 'Position assumed at start (no visual tracking yet)');
assert.equal(
  trackingSummary(vio, { position: { x_mm: 3000, y_mm: -4000, z_mm: 0 } }),
  'Visual tracking (desktop-vio:x) · 1 pose · 5.0 m from start',
);
assert.equal(
  trackingSummary({ ...vio, tracking: 'limited', poses: '7', segment: 2 }),
  'Tracking limited (desktop-vio:x) · 7 poses · 0.0 m from start · segment 2',
);
assert.equal(
  trackingSummary({ ...vio, tracking: 'lost' }),
  'Tracking lost (desktop-vio:x) · position held, not moving',
);
const quiet = {
  capacity: 1024,
  queued: 0,
  peak: 3,
  shed_motion: '0',
  coalesced_orientation: '0',
  shed_invalid: '0',
  refused: '0',
  oversized: '0',
  backlog_us: '0',
  depth_superseded: '0',
  depth_pending: false,
};
assert.equal(ingestSummary(undefined), 'no drops · no map update yet');
assert.equal(ingestSummary(quiet, { ageMs: 200 }), 'Queue 0/1024 (peak 3) · no drops · map fresh');
assert.equal(
  ingestSummary(
    {
      ...quiet,
      queued: 1024,
      peak: 1024,
      shed_motion: '18446744073709551615',
      coalesced_orientation: '2',
      shed_invalid: '1',
      refused: '4',
      oversized: '5',
      backlog_us: '2500000',
      depth_superseded: '6',
      depth_pending: true,
    },
    { transit: 7, dropped: 3, depthStalled: 2, ageMs: 4400 },
  ),
  'Queue 1024/1024 (peak 1024) · 18446744073709551615 motion shed, 2 orientations coalesced, ' +
    '1 invalid shed, 4 refused (queue full), 5 oversized, 6 depth frames superseded, ' +
    '3 dropped (map worker stalled), 2 depth frames superseded (map worker stalled) · ' +
    'behind 2.5 s (phone clock) · depth frame waiting · 7 in transit · last map update 4 s ago',
);
const fixture = readFileSync(
  new URL('../../fixtures/live-sensors-v1/valid.jsonl', import.meta.url),
  'utf8',
)
  .trim()
  .split(/\r?\n/);
const walk = readFileSync(
  new URL('../../fixtures/live-relative-pose-v1/walk.jsonl', import.meta.url),
  'utf8',
)
  .trim()
  .split(/\r?\n/);
const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({
  args: [
    '--use-fake-device-for-media-stream',
    '--use-fake-ui-for-media-stream',
    '--enable-unsafe-swiftshader',
  ],
});
try {
  const desktop = await browser.newPage({ ignoreHTTPSErrors: true });
  const phone = await browser.newPage({ ignoreHTTPSErrors: true });
  const failures = [];
  desktop.on('pageerror', (error) => failures.push(error.message));
  desktop.on('console', (m) => {
    if (m.type() === 'error') console.error(m.text());
  });
  desktop.on('response', (r) => {
    if (r.status() >= 400) failures.push(r.url() + ' ' + r.status());
  });
  await desktop.addInitScript(() => {
    const prototype = globalThis.HTMLCanvasElement.prototype;
    const getContext = prototype.getContext;
    prototype.getContext = function (kind, options) {
      return getContext.call(this, kind, { ...options, preserveDrawingBuffer: true });
    };
  });
  await desktop.goto(base + '/live.html');
  // The first report can be a loss. Post depth in the same task so the
  // periodic flush cannot hide a transport ordering bug.
  await desktop.evaluate(
    async ([hello, lost]) => {
      const { attachLiveMap } = await import('/live-map.mjs');
      const channel = new EventTarget();
      const posts = [];
      const prototype = globalThis.Worker.prototype;
      const post = prototype.postMessage;
      prototype.postMessage = function (message, ...args) {
        posts.push(message.type);
        return post.call(this, message, ...args);
      };
      try {
        const map = attachLiveMap(channel, { replay: true });
        globalThis.initialMap = { map, posts };
        channel.dispatchEvent(new MessageEvent('message', { data: hello }));
        map.relativePose(lost);
        map.depth(
          { grid: { width: 8, height: 8, values: new Float32Array(64).fill(1) } },
          { width: 8, height: 8, time: { phoneCaptureUs: Number(JSON.parse(lost).t_us) } },
        );
      } finally {
        prototype.postMessage = post;
      }
    },
    [fixture[0], walk[11]],
  );
  await desktop.waitForFunction(() => {
    const line = document.querySelector('#map-ingest').textContent;
    return line.includes('Queue 0/') && !line.includes('in transit');
  });
  const initial = await desktop.evaluate(() => {
    const { map, posts } = globalThis.initialMap;
    const status = document.querySelector('#map-status').textContent;
    map();
    return { posts, status };
  });
  assert.deepEqual(initial, {
    posts: ['init', 'messages', 'depth'],
    status: 'Tracking lost (desktop-vio:synthetic) · waiting for first position',
  });
  assert.equal(await desktop.locator('#map canvas').count(), 0);
  await phone.goto(base + '/camera.html');
  await desktop.waitForFunction(() => /^\d{6}$/.test(document.querySelector('#code').textContent));
  const code = await desktop.locator('#code').textContent();
  await phone.evaluate(
    async ({ code, initial }) => {
      const { connectLive } = await import('/live-peer.mjs');
      const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
      globalThis.end = await connectLive({
        role: 'phone',
        code,
        stream,
        onChannel(channel) {
          globalThis.sensor = channel;
          channel.onopen = () => initial.forEach((m) => channel.send(m));
        },
      });
    },
    { code, initial: fixture.slice(0, 4) },
  );
  const status = desktop.locator('#map-status');
  // Indoor is the default: no GPS needed, the map starts at the phone.
  assert.equal(await desktop.locator('#map-mode').inputValue(), 'local');
  await desktop.waitForFunction(() =>
    /Local frame|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await status.textContent(), /Local frame/);
  assert.match(await status.textContent(), /No GPS reference/);
  assert.match(await desktop.locator('#map-title').textContent(), /Indoor/);
  await desktop.locator('#map canvas').first().waitFor({ state: 'visible' });
  // A good fix only records a reference.
  await phone.evaluate((message) => globalThis.sensor.send(message), fixture[4]);
  await desktop.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('GPS reference ±6 m'),
  );
  // Visual odometry: the synthetic relative pose walk, injected on the
  // desktop as an estimator on the frame tap would, moves the indoor trail.
  // Tracking loss is its own state and holds the position.
  const inject = (lines) =>
    desktop.evaluate(async (lines) => {
      const { injectRelativePose } = await import('/live-viewer.mjs');
      return lines.map((line) => injectRelativePose(line));
    }, lines);
  assert.deepEqual(await inject(walk.slice(0, 13)), Array(13).fill(true));
  await desktop.waitForFunction(() =>
    /Tracking lost|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(
    await status.textContent(),
    /Tracking lost \(desktop-vio:synthetic\) · position held, not moving/,
  );
  // A phone-side producer may send the same messages over the data channel.
  await phone.evaluate((lines) => lines.forEach((m) => globalThis.sensor.send(m)), walk.slice(13));
  await desktop.waitForFunction(() =>
    /segment 2|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(
    await status.textContent(),
    /Visual tracking \(desktop-vio:synthetic\) · 19 poses · 2\.4 m from start · segment 2/,
  );
  // The map follows the moved phone: its point is drawn at the centre.
  await desktop.waitForFunction(
    () => {
      const gl = document.querySelector('#map canvas').getContext('webgl2');
      const pixel = new Uint8Array(4);
      gl.readPixels(
        gl.drawingBufferWidth >> 1,
        gl.drawingBufferHeight >> 1,
        1,
        1,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        pixel,
      );
      return pixel[1] > 150 && pixel[1] > pixel[0] + 25;
    },
    null,
    { timeout: 5000 },
  );
  // Switching to GPS restarts the ingest with the remembered hello.
  await desktop.selectOption('#map-mode', 'gps');
  await desktop.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('Waiting for GPS'),
  );
  assert.equal(await desktop.evaluate(() => localStorage.getItem('verimap.live.mapMode')), 'gps');
  assert.equal(await desktop.locator('#map').isVisible(), false);
  await phone.evaluate((message) => globalThis.sensor.send(message), fixture[4]);
  await desktop.waitForFunction(() =>
    /1 fix|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await status.textContent(), /1 fix/);
  await phone.evaluate(
    (message) => globalThis.sensor.send(message),
    JSON.stringify({ ...JSON.parse(fixture[4]), lat_deg: 38.7501, seq: '4', t_us: '8200000' }),
  );
  await desktop.waitForFunction(() =>
    /2 fixes|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  console.log(await status.textContent());
  assert.match(await status.textContent(), /2 fixes/);
  await desktop.locator('#map canvas').first().waitFor({ state: 'visible' });
  await phone.evaluate(
    (m) => globalThis.sensor.send(m),
    JSON.stringify({
      ...JSON.parse(fixture[1]),
      seq: '5',
      t_us: '8300000',
      quat_xyzw: [Math.SQRT1_2, 0, 0, Math.SQRT1_2],
    }),
  );
  await desktop.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('Camera 0°'),
  );
  // The phone point is centered even after a change in position. Check the
  // actual WebGL output rather than just the text and canvas geometry.
  await desktop.waitForFunction(
    () => {
      const gl = document.querySelector('#map canvas').getContext('webgl2');
      const pixel = new Uint8Array(4);
      gl.readPixels(
        gl.drawingBufferWidth >> 1,
        gl.drawingBufferHeight >> 1,
        1,
        1,
        gl.RGBA,
        gl.UNSIGNED_BYTE,
        pixel,
      );
      return pixel[1] > 150 && pixel[1] > pixel[0] + 25;
    },
    null,
    { timeout: 5000 },
  );
  await desktop.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('No camera bearing'),
  );
  // Overload: hold the next map worker's WASM download so it stalls, flood
  // the channel, then release it. The viewer bounds what is in transit and
  // counts the rest; the Rust inbox sheds motion, never fixes, and every
  // fix that reached it becomes a pose.
  await desktop.selectOption('#map-mode', 'local');
  await desktop.waitForFunction(() =>
    document.querySelector('#map-status').textContent.includes('Waiting for sensors'),
  );
  let release;
  const gate = new Promise((resolve) => (release = resolve));
  await desktop.context().route('**/verimap_core_bg.wasm', async (route) => {
    await gate;
    await route.continue();
  });
  await desktop.selectOption('#map-mode', 'gps');
  const flood = 5000;
  await phone.evaluate((count) => {
    for (let i = 0; i < count; i++) {
      const seq = String(1000 + i);
      const t_us = String(9_000_000 + i * 1000);
      const message =
        i % 100 === 0
          ? {
              v: 1,
              kind: 'gps',
              seq,
              t_us,
              fix_unix_ms: '1765800010000',
              lat_deg: 38.75 + i * 1e-7,
              lon_deg: -98.35,
              alt_ellipsoid_m: 0,
              h_acc_m: 4,
              v_acc_m: null,
              heading_deg: null,
              speed_mps: null,
            }
          : {
              v: 1,
              kind: 'motion',
              seq,
              t_us,
              accel_mps2: null,
              accel_incl_gravity_mps2: null,
              gyro_rps: null,
              interval_ms: 1,
            };
      globalThis.sensor.send(JSON.stringify(message));
    }
  }, flood);
  // The remembered hello is the first message in transit.
  const dropped = flood - (TRANSIT_LIMIT - 1);
  const ingest = desktop.locator('#map-ingest');
  await desktop.waitForFunction(
    (text) => document.querySelector('#map-ingest').textContent.includes(text),
    dropped + ' dropped (map worker stalled)',
  );
  assert.match(await ingest.textContent(), new RegExp(TRANSIT_LIMIT + ' in transit'));
  await desktop.waitForTimeout(300);
  release();
  // Fixes at i = 0, 100, ..., 4000 were in transit; all 41 must be drawn.
  await desktop.waitForFunction(() =>
    /41 fixes|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await status.textContent(), /41 fixes/);
  await desktop.waitForFunction(() =>
    /Queue 0\/1024/.test(document.querySelector('#map-ingest').textContent),
  );
  const summary = await ingest.textContent();
  console.log(summary);
  const shed = Number(/(\d+) motion shed/.exec(summary)?.[1]);
  assert.ok(shed > 0 && shed <= TRANSIT_LIMIT - 1024, summary);
  assert.match(summary, /peak 1024/);
  assert.doesNotMatch(summary, /refused|in transit/);
  await desktop.context().unroute('**/verimap_core_bg.wasm');
  await desktop.click('#stop');
  assert.equal(await desktop.locator('#map canvas').count(), 0);
  assert.deepEqual(failures, []);
  assert.equal(await desktop.locator('#map-mode').isDisabled(), true);
  console.log(
    'Live map: indoor default, optional GPS reference, VIO pose trail with tracking loss and reset, GPS mode switch, quality gate, pose trail, bearing expiry, bounded overload with visible drops and cleanup passed.',
  );
} finally {
  await browser.close();
}
