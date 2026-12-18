/* global document, DeviceOrientationEvent */
// Run against a dedicated HTTPS loopback live server with the built WASM.
import assert from 'node:assert/strict';
import { chromium, devices } from '@playwright/test';

const origin = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({
  args: [
    '--use-fake-device-for-media-stream',
    '--use-fake-ui-for-media-stream',
    '--enable-unsafe-swiftshader',
  ],
});
try {
  const desktop = await browser.newPage({ ignoreHTTPSErrors: true });
  const phone = await browser.newPage({
    ...devices['Pixel 7'],
    ignoreHTTPSErrors: true,
    permissions: ['accelerometer', 'gyroscope', 'magnetometer'],
  });
  const errors = [];
  for (const page of [desktop, phone]) page.on('pageerror', (e) => errors.push(e.message));
  // Observe actual WASM drains and inject synthetic inference results on
  // the same worker port as the frame tap. No model download required.
  await desktop.addInitScript(() => {
    globalThis.Worker = class extends globalThis.Worker {
      constructor(url, options) {
        super(url, options);
        if (!String(url).endsWith('live-map-worker.mjs')) return;
        globalThis.mapWorker = this;
        this.addEventListener('message', ({ data }) => {
          if (data.status) globalThis.mapStatus = data.status;
          if (data.orientation) globalThis.orientation = data.orientation;
          if (data.type === 'depth') globalThis.depthResult = data;
        });
      }
    };
  });
  await desktop.goto(new URL('/live.html', origin).href);
  await desktop.waitForFunction(() => /^\d{6}$/.test(document.querySelector('#code').textContent));
  const code = await desktop.locator('#code').textContent();
  await phone.goto(new URL('/camera.html#code=' + code, origin).href);
  await phone.click('#stream');
  const status = (text) =>
    desktop.waitForFunction((s) => document.querySelector('#status').textContent === s, text);
  await status('Live');
  const feed = () =>
    phone.evaluate(() => {
      globalThis.feed = setInterval(() => {
        globalThis.dispatchEvent(
          new DeviceOrientationEvent('deviceorientationabsolute', {
            absolute: true,
            alpha: 0,
            beta: 60,
            gamma: 0,
          }),
        );
      }, 60);
    });
  await feed();
  await desktop.waitForFunction(() => globalThis.orientation);
  const capture = await desktop.evaluate(() => globalThis.orientation.t_us);
  // A flat floor 1.4 m below a portrait camera pitched 30 degrees down.
  const submitDepth = async (id, time) => {
    await desktop.evaluate(
      ([frame, t_us]) => {
        globalThis.mapWorker.postMessage({
          type: 'depth',
          frame: JSON.stringify({
            v: 1,
            frame,
            t_us,
            t_uncertainty_us: '0',
            width: 32,
            height: 24,
            fx: 24,
            fy: 24,
            cx: 16,
            cy: 12,
            fov_assumed: true,
            camera_height_m: 1.4,
            inverse_depth: Array.from(
              { length: 768 },
              (_, i) => (0.5 + Math.sqrt(0.75) * ((Math.floor(i / 32) + 0.5 - 12) / 24)) / 1.4,
            ),
          }),
        });
      },
      [id, time],
    );
    await desktop.waitForFunction((id) => globalThis.depthResult?.frame === id, id);
    return desktop.evaluate(() => globalThis.depthResult);
  };
  const first = await submitDepth('1', capture);
  assert.ok(first.cells > 0, JSON.stringify(first.reject));
  const visibility = (hidden) =>
    phone.evaluate((hidden) => {
      Object.defineProperty(document, 'hidden', { configurable: true, value: hidden });
      document.dispatchEvent(new Event('visibilitychange'));
      return document.querySelector('video').srcObject.getVideoTracks()[0].enabled;
    }, hidden);
  assert.equal(await visibility(true), false);
  await status('Phone paused');
  await desktop.waitForFunction(() => globalThis.mapStatus.counts.visibility === '1');
  const paused = await desktop.evaluate(() => globalThis.mapStatus);
  await desktop.evaluate(() => document.querySelector('video').dispatchEvent(new Event('playing')));
  await status('Phone paused');
  await phone.evaluate(() => {
    clearInterval(globalThis.feed);
    globalThis.oldEvent = new DeviceOrientationEvent('deviceorientationabsolute', {
      absolute: true,
      alpha: 180,
      beta: 60,
      gamma: 0,
    });
    globalThis.dispatchEvent(globalThis.oldEvent);
  });
  assert.equal(await visibility(false), true);
  // t_us is phone performance time. The resume handler ran synchronously
  // above, so anything stamped later was measured after resume. Earlier
  // orientations may still be in flight to the desktop.
  const resumedUs = await phone.evaluate(() => Math.ceil(performance.now() * 1000));
  await status('Live');
  await desktop.waitForFunction(() => globalThis.mapStatus.counts.visibility === '2');
  assert.match(await desktop.locator('#phone-gap').innerText(), /Phone gap: [1-9]\d* ms/);
  await phone.evaluate(() => globalThis.dispatchEvent(globalThis.oldEvent));
  const delayed = await submitDepth('2', capture);
  assert.equal(delayed.reject?.code, 'visibility_conflict');
  assert.equal(delayed.events, 0);
  assert.equal(delayed.status.state_hash, paused.state_hash);
  assert.equal(delayed.status.counts.poses, paused.counts.poses);
  assert.equal(delayed.status.counts.orientation, paused.counts.orientation);
  await feed();
  await desktop.waitForFunction(
    (after) => BigInt(globalThis.orientation.t_us) > BigInt(after),
    resumedUs,
  );
  const fresh = await desktop.evaluate(() => globalThis.orientation.t_us);
  const next = await submitDepth('3', fresh);
  assert.equal(next.reject, null, JSON.stringify({ capture, fresh, next }));
  assert.equal(next.status.counts.depth_accepted, '2');
  assert.equal(next.status.counts.rejected, '0');
  await phone.click('#stop');
  await desktop.waitForFunction(() => document.querySelector('#sensors').hidden);
  assert.deepEqual(errors, []);
  console.log('Phone paused → Live, measured gap, stale depth refused, fresh depth accepted.');
} finally {
  await browser.close();
}
