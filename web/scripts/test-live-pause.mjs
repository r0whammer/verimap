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
  // A provider whose clock is far behind Date.now(). Each watch starts
  // with the same cached position.
  await phone.addInitScript(() => {
    Object.defineProperty(navigator, 'geolocation', {
      value: {
        watchPosition(callback) {
          globalThis.fix = (timestamp) =>
            callback({
              timestamp,
              coords: { latitude: 38.75, longitude: -98.35, altitude: 0, accuracy: 4 },
            });
          globalThis.fix(100);
          return 1;
        },
        clearWatch() {},
      },
    });
  });
  const errors = [];
  for (const page of [desktop, phone]) page.on('pageerror', (e) => errors.push(e.message));
  // Observe actual WASM drains and inject synthetic inference results on
  // the same worker port as the frame tap. No model download required.
  await desktop.addInitScript(() => {
    globalThis.Worker = class extends globalThis.Worker {
      postMessage(data, ...rest) {
        // Change only what the worker receives. The wire panel will see
        // a valid resume, but Rust must reject a timestamp before hello.
        if (data.type === 'visibility' && globalThis.badResume) {
          const message = JSON.parse(data.messages[0]);
          if (message.state === 'resumed')
            data.messages[0] = JSON.stringify({ ...message, t_us: '0' });
        }
        if (globalThis.cached && data.type === 'messages') {
          data.messages = data.messages.map((text) => {
            const message = JSON.parse(text);
            return message.kind === 'gps'
              ? JSON.stringify({ ...message, fix_unix_ms: '100' })
              : text;
          });
        }
        super.postMessage(data, ...rest);
      }
      constructor(url, options) {
        super(url, options);
        if (!String(url).endsWith('live-map-worker.mjs')) return;
        globalThis.mapWorker = this;
        globalThis.mapStatus = undefined;
        globalThis.rejects = [];
        this.addEventListener('message', ({ data }) => {
          if (data.status) globalThis.mapStatus = data.status;
          for (const reject of data.rejects ?? []) globalThis.rejects.push(reject.code);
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
  assert.equal(paused.phone.visibility.state, 'paused');
  assert.equal(paused.phone.fix_fence_ms, '100');
  assert.ok(await desktop.locator('#phone-gap').isHidden());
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
  const resumed = await desktop.evaluate(() => globalThis.mapStatus.phone.visibility);
  assert.equal(resumed.state, 'resumed');
  const gapUs = BigInt(resumed.t_us) - BigInt(paused.phone.visibility.t_us);
  assert.equal(BigInt(resumed.gap_us), gapUs);
  assert.equal(
    await desktop.locator('#phone-gap').innerText(),
    'Phone gap: ' + gapUs / 1000n + ' ms',
  );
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
  await phone.evaluate(() => clearInterval(globalThis.feed));
  await desktop.selectOption('#map-mode', 'gps');
  await desktop.waitForFunction(() => globalThis.mapStatus?.phase === 'awaiting_anchor');
  const switched = await desktop.evaluate(() => globalThis.mapStatus);
  assert.deepEqual(switched.phone.visibility, resumed);
  assert.equal(switched.phone.fix_fence_ms, '100');
  assert.equal(switched.counts.gps, '0');

  // Bypass the phone filter to exercise the new Rust session's fence.
  await desktop.evaluate(() => (globalThis.cached = true));
  await phone.evaluate(() => globalThis.fix(101));
  await desktop.waitForFunction(() => globalThis.rejects.includes('visibility_conflict'));
  assert.equal(await desktop.evaluate(() => globalThis.mapStatus.anchor), null);
  await desktop.evaluate(() => (globalThis.cached = false));
  await phone.evaluate(() => globalThis.fix(102));
  await desktop.waitForFunction(() => globalThis.mapStatus.counts.gps === '1');
  assert.equal(await desktop.evaluate(() => globalThis.mapStatus.phone.newest_fix_ms), '102');

  await visibility(true);
  await status('Phone paused');
  await desktop.evaluate(() => (globalThis.badResume = true));
  await visibility(false);
  await desktop.waitForFunction(() => globalThis.rejects.includes('before_hello'));
  assert.equal(await desktop.evaluate(() => globalThis.mapStatus.phone.visibility.state), 'paused');
  await status('Phone paused');
  assert.ok(await desktop.locator('#phone-gap').isHidden());
  await desktop.waitForFunction(
    () => document.querySelector('#map-save').dataset.state === 'saved',
  );

  // Simulate a terminal worker refusal without another status. Subsequent
  // video playback must not paint the connection as live again.
  await desktop.evaluate(() => {
    globalThis.mapWorker.dispatchEvent(
      new MessageEvent('message', {
        data: { type: 'error', code: 'visibility change refused by full inbox' },
      }),
    );
    document.querySelector('video').dispatchEvent(new Event('playing'));
  });
  await status('Map stopped');
  assert.match(await desktop.locator('#map-status').innerText(), /refused by full inbox/);
  await phone.click('#stop');
  await desktop.waitForFunction(() => document.querySelector('#sensors').hidden);
  // The saved GPS walk starts after the first gap. Omitting the initial
  // fence would replay the cached fix as a pose and change the scene.
  await desktop.click('#walk-view');
  await desktop.waitForFunction(() =>
    ['restored', 'restore-failed'].includes(document.querySelector('#map-save').dataset.state),
  );
  assert.equal(await desktop.locator('#map-save').getAttribute('data-state'), 'restored');
  const restored = await desktop.evaluate(() => globalThis.mapStatus);
  assert.equal(restored.counts.gps, '1');
  assert.equal(restored.phone.visibility.state, 'paused');
  assert.equal(restored.phone.fix_fence_ms, '102');
  assert.deepEqual(errors, []);
  console.log('Rust pause, gap, depth, GPS fence across mode change and refused resume passed.');
} finally {
  await browser.close();
}
