/* global document, DeviceMotionEvent, DeviceOrientationEvent */
// Sensor data channel end to end, against a local live server:
// LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-sensors.mjs
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const origin = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'],
});
const field = (page, name, key = 'count') =>
  page.evaluate(
    ([name, key]) => Number(document.querySelector(`[data-sensor="${name}"]`).dataset[key] ?? 0),
    [name, key],
  );
async function open(context, path, role) {
  const page = await context.newPage();
  page.on('pageerror', (error) => console.error(role, error));
  page.on('console', (message) => {
    if (message.type() === 'error') console.error(role, message.text());
  });
  const response = await page.goto(new URL(path, origin).href);
  assert.equal(response.status(), 200);
  return page;
}
async function pairingCode(desktop) {
  await desktop.waitForFunction(() => /^\d{6}$/.test(document.querySelector('#code').textContent));
  return desktop.locator('#code').textContent();
}

try {
  const desktop = await open(
    await browser.newContext({ ignoreHTTPSErrors: true }),
    '/live.html',
    'desktop',
  );
  const phoneContext = await browser.newContext({
    ignoreHTTPSErrors: true,
    geolocation: { latitude: 51.5007, longitude: -0.1246, accuracy: 7 },
    permissions: ['geolocation', 'accelerometer', 'gyroscope', 'magnetometer'],
  });

  // 1. The real phone page: video plus DOM sensor events and emulated GPS.
  let phone = await open(phoneContext, '/camera.html', 'phone');
  await phone.fill('#code', await pairingCode(desktop));
  await phone.click('#stream');
  await desktop.waitForFunction(() => document.querySelector('#status').textContent === 'Live');
  await desktop.waitForFunction(
    () => Number(document.querySelector('[data-sensor="gps"]').dataset.count) >= 1,
  );
  // Keep dispatching until the desktop has received both kinds; the phone
  // starts listening only after its permission checks resolve.
  await phone.evaluate(() => {
    globalThis.feed = setInterval(() => {
      globalThis.dispatchEvent(
        new DeviceOrientationEvent('deviceorientationabsolute', {
          alpha: 90,
          beta: 0,
          gamma: 0,
          absolute: true,
        }),
      );
      globalThis.dispatchEvent(
        new DeviceMotionEvent('devicemotion', {
          acceleration: { x: 0, y: 0, z: 0 },
          accelerationIncludingGravity: { x: 0, y: 0, z: 9.81 },
          rotationRate: { alpha: 0, beta: 0, gamma: 0 },
          interval: 16,
        }),
      );
    }, 50);
  });
  await desktop.waitForFunction(() =>
    ['orientation', 'motion'].every(
      (kind) => Number(document.querySelector(`[data-sensor="${kind}"]`).dataset.count) >= 50,
    ),
  );
  const panel = await desktop.evaluate(() =>
    Object.fromEntries(
      [...document.querySelectorAll('[data-sensor]')].map((el) => [
        el.dataset.sensor,
        el.textContent,
      ]),
    ),
  );
  assert.match(panel.gps, /51\.500700, -0\.124600 · ±7\.0 m/);
  assert.match(panel.orientation, /absolute · heading 270°/);
  assert.match(panel.motion, /\|a\| 9\.81 m\/s²/);
  assert.match(panel.health, /^healthy$/);
  assert.match(panel.link, /open · \d+ accepted · 0 rejected · 0 lost/);
  // Synthetic events every 50 ms for over 2 s: the rate is near 20 Hz, under the caps.
  const rate = Number(/([\d.]+) Hz/.exec(panel.motion)[1]);
  assert.ok(rate >= 15 && rate <= 25, panel.motion);
  const phoneStatus = await phone.locator('#sensor-status').textContent();
  assert.match(phoneStatus, /GPS: fix ±7 m/);
  assert.match(phoneStatus, /Motion: sending/);
  assert.match(phoneStatus, /Orientation: sending \(compass-referenced\)/);
  console.log('Phone page sensors received', panel);

  // Stale state follows the desktop receipt clock after the feed stops.
  await phone.evaluate(() => clearInterval(globalThis.feed));
  await desktop.waitForFunction(
    () => document.querySelector('[data-sensor="motion"]').dataset.stale === 'true',
    null,
    { timeout: 5000 },
  );
  assert.match(await desktop.locator('[data-sensor="motion"]').textContent(), /STALE/);
  await phone.click('#stop');
  await desktop.waitForFunction(() => document.querySelector('#sensors').hidden);
  await phone.close();

  // 2. Raw channel: back-pressure drops, GPS still sent, malformed rejected.
  await desktop.click('#retry');
  const code = await pairingCode(desktop);
  phone = await open(phoneContext, '/camera.html', 'phone');
  await phone.evaluate(async (code) => {
    const { connectLive } = await import('/live-peer.mjs');
    const sensors = await import('/live-sensors.mjs');
    const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    await new Promise((resolve, reject) => {
      globalThis.disconnect = connectLive({
        role: 'phone',
        code,
        stream,
        onEnd: reject,
        onChannel(channel) {
          globalThis.channel = channel;
          // A negative limit makes every motion sample look over budget.
          globalThis.sender = sensors.createSensorSender(channel, { motionBufferLimit: -1 });
          channel.addEventListener('open', resolve);
        },
      });
    });
  }, code);
  const phoneStats = await phone.evaluate(() => {
    const { sender, channel } = globalThis;
    const motion = {
      accel_mps2: null,
      accel_incl_gravity_mps2: [0, 0, 9.81],
      gyro_rps: null,
      interval_ms: 16,
    };
    const gps = {
      fix_unix_ms: String(Date.now()),
      lat_deg: -33.8568,
      lon_deg: 151.2153,
      alt_ellipsoid_m: 40.5,
      h_acc_m: 3,
      v_acc_m: 4,
      heading_deg: 359.5,
      speed_mps: 1.2,
    };
    const now = performance.now();
    for (let i = 0; i < 20; i++) sender.submit('motion', motion, now + i * 20);
    for (let i = 0; i < 3; i++) sender.submit('gps', gps, now + i * 1000);
    const orientation = (seq) =>
      JSON.stringify({
        v: 1,
        kind: 'orientation',
        seq,
        t_us: '1',
        absolute: false,
        quat_xyzw: [0, 0, 0, 1],
      });
    const malformed = [
      'not json',
      'x'.repeat(3000),
      JSON.stringify({ v: 2, kind: 'gps' }),
      JSON.stringify({ v: 1, kind: 'lidar', seq: '3', t_us: '1' }),
      orientation('3').replace('[0,0,0,1]', '[0,0,0,5]'),
      orientation('3').replace('"seq":"3"', '"seq":3'),
      orientation('3').replace('}', ',"label":"<b>x</b>"}'),
      orientation('3').replace('"absolute":false,', ''),
      orientation('2'), // duplicate of the last GPS seq
    ];
    malformed.forEach((text) => channel.send(text));
    channel.send(new Uint8Array([1, 2, 3]));
    channel.send(orientation('4')); // valid, skips seq 3
    return { ...sender.stats, malformed: malformed.length + 1 };
  });
  assert.equal(phoneStats.dropped.motion, 20);
  assert.equal(phoneStats.sent.motion, 0);
  assert.equal(phoneStats.sent.gps, 3);
  await desktop.waitForFunction(
    () => Number(document.querySelector('[data-sensor="orientation"]').dataset.count) === 1,
  );
  assert.equal(await field(desktop, 'link', 'rejected'), phoneStats.malformed);
  assert.equal(await field(desktop, 'link', 'accepted'), 5); // hello, 3 GPS, 1 orientation
  assert.equal(await field(desktop, 'link', 'gaps'), 1);
  assert.equal(await field(desktop, 'gps'), 3);
  assert.equal(await field(desktop, 'motion'), 0);
  const gpsText = await desktop.locator('[data-sensor="gps"]').textContent();
  assert.match(gpsText, /-33\.856800, 151\.215300 · ±3\.0 m · alt 40\.5 m \(ellipsoid\)/);
  assert.equal(await desktop.locator('#sensors b').count(), 0);
  await phone.evaluate(async () => (await globalThis.disconnect)());
  await desktop.waitForFunction(() => document.querySelector('#sensors').hidden);
  console.log('Raw channel checks passed', {
    dropped: phoneStats.dropped,
    rejected: phoneStats.malformed,
  });
} finally {
  await browser.close();
}
