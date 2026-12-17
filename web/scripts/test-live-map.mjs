/* global document */
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { chromium } from '@playwright/test';
import { bearing } from '../public/live-map.mjs';

const orientation = { absolute: true, camera_xyzw: [-Math.SQRT1_2, 0, 0, Math.SQRT1_2] };
assert.equal(bearing(orientation), 0);
assert.equal(bearing({ ...orientation, absolute: false }), null);
assert.equal(bearing({ ...orientation, absolute: false }, true), 0);
assert.equal(bearing(null, true), null);
assert.equal(bearing({ ...orientation, camera_xyzw: [0, 0, 0, 1] }), null);
const fixture = readFileSync(
  new URL('../../fixtures/live-sensors-v1/valid.jsonl', import.meta.url),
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
  await desktop.click('#stop');
  assert.equal(await desktop.locator('#map canvas').count(), 0);
  assert.deepEqual(failures, []);
  assert.equal(await desktop.locator('#map-mode').isDisabled(), true);
  console.log(
    'Live map: indoor default, optional GPS reference, GPS mode switch, quality gate, pose trail, bearing expiry and cleanup passed.',
  );
} finally {
  await browser.close();
}
