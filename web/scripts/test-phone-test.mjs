/* global document, DeviceMotionEvent, DeviceOrientationEvent */
// The guided phone test end to end, against a local live server:
// LIVE_URL=https://127.0.0.1:4417 node scripts/test-phone-test.mjs
// Camera, sensors, rotation and visibility are synthetic; it leaves one test
// directory under .cache/phone-tests/ and removes it again.
import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync, rmSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';
import { parseRecording } from '../public/live-record.mjs';

const origin = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const root = fileURLToPath(new URL('../../.cache/phone-tests', import.meta.url));
const list = () => (existsSync(root) ? readdirSync(root) : []);
const before = new Set(list());
const browser = await chromium.launch({
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'],
});
try {
  const desktop = await (await browser.newContext({ ignoreHTTPSErrors: true })).newPage();
  await desktop.goto(origin + '/live.html?test=1');
  await desktop.waitForFunction(() => /&test=1$/.test(document.querySelector('#url').textContent));
  assert.ok(await desktop.locator('#map-vo').isChecked());
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    viewport: { width: 412, height: 839 },
    hasTouch: true,
    isMobile: true,
    geolocation: { latitude: 51.5007, longitude: -0.1246, accuracy: 7 },
    permissions: ['geolocation', 'accelerometer', 'gyroscope', 'magnetometer'],
  });
  const phone = await context.newPage();
  phone.on('pageerror', (error) => console.error('phone', error));
  await phone.goto(await desktop.locator('#url').textContent());
  await phone.locator('#guide').waitFor();
  assert.equal(await phone.locator('#local').isVisible(), false);
  await phone.evaluate(() => {
    globalThis.spin = 0;
    setInterval(() => {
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
          rotationRate: { alpha: globalThis.spin, beta: 0, gamma: 0 },
          interval: 16,
        }),
      );
    }, 50);
  });
  const cdp = await context.newCDPSession(phone);
  const rotate = (angle) =>
    cdp.send('Emulation.setDeviceMetricsOverride', {
      width: angle ? 839 : 412,
      height: angle ? 412 : 839,
      deviceScaleFactor: 1,
      mobile: true,
      screenOrientation: { type: angle ? 'landscapePrimary' : 'portraitPrimary', angle },
    });
  const at = (title) =>
    phone.waitForFunction(
      (title) => document.querySelector('#guide-title').textContent === title,
      title,
      { timeout: 30_000 },
    );
  const result = (text) =>
    phone.waitForFunction(
      (text) => document.querySelector('#guide-live').textContent.startsWith(text),
      text,
      { timeout: 20_000 },
    );

  await phone.click('#stream');
  await at('Check the desktop video');
  await phone.fill('#guide-note', 'a <note>');
  await phone.click('#guide-pass');
  // Sensors and GPS pass by themselves.
  await at('Rotate to landscape');
  await rotate(90);
  await at('Rotate back to portrait');
  await rotate(0);
  await at('Hold still');
  await phone.evaluate(() => (globalThis.spin = 90));
  await phone.click('#guide-main');
  await result('fail: Mean rotation');
  await phone.evaluate(() => (globalThis.spin = 0));
  await phone.click('#guide-redo');
  await phone.click('#guide-main');
  await result('pass: Mean rotation');
  await phone.click('#guide-main');

  await at('Walk a measured line');
  await phone.fill('#guide-distance', '0');
  await phone.click('#guide-main');
  await result('Enter a distance');
  await phone.fill('#guide-distance', '5');
  await phone.click('#guide-main');
  await phone.waitForTimeout(1000);
  await phone.click('#guide-main');
  await result('pass: Recorded');
  if (process.env.SHOT) await phone.screenshot({ path: process.env.SHOT });
  await phone.click('#guide-main');

  await at('Lock and unlock');
  const visibility = (hidden) =>
    phone.evaluate((hidden) => {
      Object.defineProperty(document, 'hidden', { configurable: true, value: hidden });
      document.dispatchEvent(new Event('visibilitychange'));
    }, hidden);
  await visibility(true);
  await phone.waitForTimeout(5500);
  await visibility(false);
  await at('Test saved');
  const summary = await phone.locator('#guide-summary').textContent();
  assert.match(summary, /9 passed, 0 failed, 0 skipped/);
  assert.equal(await phone.locator('#guide note').count(), 0);

  // Everything arrived, and the sensor file replays through the same parser.
  const [name, ...others] = list().filter((item) => !before.has(item));
  assert.equal(others.length, 0);
  const dir = join(root, name);
  const read = (file) => readFileSync(join(dir, file), 'utf8');
  const report = JSON.parse(read('report.json'));
  assert.equal(report.complete, true);
  assert.equal(report.videos.length, 2, 'one video before the lock and one after');
  for (const video of report.videos) {
    assert.equal(video.stopped, '');
    assert.ok(statSync(join(dir, video.name)).size > 1000, video.name);
  }
  const kinds = new Set(
    parseRecording(read('sensors.jsonl')).messages.map(({ data }) => JSON.parse(data).kind),
  );
  assert.deepEqual([...kinds].sort(), [
    'gps',
    'hello',
    'motion',
    'orientation',
    'screen',
    'visibility',
  ]);
  const frames = read('frames.jsonl').trim().split('\n').map(JSON.parse);
  assert.ok(frames.length > 100 && frames.some((frame) => frame.segment === 1));
  assert.equal(read('summary.md'), summary);
  console.log('Guided phone test passed end to end\n\n' + summary);

  // A call that ends early still saves what was recorded.
  await desktop.waitForFunction(() => !document.querySelector('#retry').hidden);
  await desktop.click('#retry');
  await desktop.waitForFunction(() => /&test=1$/.test(document.querySelector('#url').textContent));
  const second = await context.newPage();
  await second.goto(await desktop.locator('#url').textContent());
  await second.click('#stream');
  await second.waitForFunction(
    () => document.querySelector('#guide-title').textContent === 'Check the desktop video',
  );
  await desktop.click('#stop');
  await second.waitForFunction(() =>
    document.querySelector('#guide-live').textContent.startsWith('fail: The call ended'),
  );
  await second.click('#guide-main');
  await second.waitForFunction(
    () => document.querySelector('#guide-title').textContent === 'Test saved',
  );
  assert.match(await second.locator('#guide-summary').textContent(), /1 passed, 1 failed/);
  console.log('An interrupted test is saved');
} finally {
  await browser.close();
  for (const name of list())
    if (!before.has(name)) rmSync(join(root, name), { recursive: true, force: true });
}
