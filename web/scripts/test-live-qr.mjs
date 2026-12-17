/* global document, location */
// QR pairing through the real pages, against a loopback live server:
//   LIVE_URL=https://127.0.0.1:4421 node scripts/test-live-qr.mjs
// The rendered QR code on live.html is decoded with the independent decoder
// in qr-decode.mjs, and the phone page is opened at the decoded URL.
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';
import { decodeQr } from './qr-decode.mjs';

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4421';
const browser = await chromium.launch({
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'],
});

const failures = [];
async function open(role) {
  const page = await browser.newPage({ ignoreHTTPSErrors: true });
  page.on('pageerror', (error) => failures.push(`${role}: ${error.message}`));
  page.on('console', (message) => {
    if (message.type() === 'error') console.error(role, message.text());
  });
  return page;
}

// Rebuild the module matrix from the SVG path and decode it.
async function scan(desktop) {
  await desktop.waitForFunction(() => !document.querySelector('#qr').classList.contains('pending'));
  const { d, viewBox, width } = await desktop.evaluate(() => {
    const svg = document.querySelector('#qr');
    return {
      d: svg.querySelector('path').getAttribute('d'),
      viewBox: svg.getAttribute('viewBox'),
      width: svg.getBoundingClientRect().width,
    };
  });
  const side = Number(viewBox.split(' ')[2]);
  const size = side - 8;
  const matrix = Array.from({ length: size }, () => new Array(size).fill(false));
  for (const [, x, y, w] of d.matchAll(/M(\d+) (\d+)h(\d+)v1h-\d+z/g)) {
    for (let k = 0; k < Number(w); k++) matrix[Number(y) - 4][Number(x) - 4 + k] = true;
  }
  return { ...decodeQr(matrix), width };
}

try {
  const desktop = await open('desktop');
  await desktop.goto(base + '/live.html');

  // QR code first; typed code and link remain visible.
  const first = await scan(desktop);
  assert.ok(first.width >= 240, `QR code is ${first.width} px wide`);
  assert.equal(await desktop.locator('#manual').isVisible(), true);
  assert.equal(
    await desktop.locator('#qr').getAttribute('aria-label'),
    'QR code with the phone link and pairing code',
  );
  const code1 = await desktop.locator('#code').textContent();
  assert.match(code1, /^\d{6}$/);
  assert.equal(first.text, `${base}/camera.html#code=${code1}`);
  assert.equal(await desktop.locator('#url').getAttribute('href'), first.text);
  const box = await desktop.locator('#url').boundingBox();
  assert.ok(box.height >= 44, 'link touch target');

  // Optional real-time check against the unmodified five-minute server timeout.
  if (process.env.TEST_QR_EXPIRY === '1') {
    await desktop.waitForFunction(
      (old) => document.querySelector('#code').textContent !== old,
      code1,
      { timeout: 320000 },
    );
    const renewed = await scan(desktop);
    const digits = await desktop.locator('#code').textContent();
    assert.match(digits, /^\d{6}$/);
    assert.equal(renewed.text, `${base}/camera.html#code=${digits}`);
    assert.equal(await desktop.locator('#url').getAttribute('href'), renewed.text);
  }

  // An invalid fragment is rejected, cleared from the address, and not used.
  const stray = await open('stray');
  await stray.goto(base + '/camera.html#code=12ab56');
  assert.equal(await stray.evaluate(() => location.href), base + '/camera.html');
  assert.equal(await stray.locator('#code').inputValue(), '');
  assert.match(await stray.locator('output').first().textContent(), /no valid code/);

  // Too many wrong codes cancel the room; wait for explicit retry.
  await stray.evaluate(async () => {
    for (let i = 0; i < 8; i++) {
      await fetch('/signal', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ action: 'join', code: '000000' }),
      });
    }
  });
  await stray.close();
  await desktop.getByRole('button', { name: 'Pair again' }).click();
  const second = await scan(desktop);
  const code2 = await desktop.locator('#code').textContent();
  assert.equal(second.text, `${base}/camera.html#code=${code2}`);

  // Phone opens the scanned link: code pre-filled, fragment gone, camera
  // untouched until the tap.
  const phone = await open('phone');
  await phone.addInitScript(() => {
    globalThis.cameraRequests = 0;
    const devices = navigator.mediaDevices;
    const getUserMedia = devices.getUserMedia.bind(devices);
    devices.getUserMedia = (constraints) => {
      globalThis.cameraRequests++;
      return getUserMedia(constraints);
    };
  });
  await phone.goto(second.text);
  assert.equal(await phone.evaluate(() => location.hash), '');
  assert.equal(await phone.locator('#code').inputValue(), code2);
  assert.match(await phone.locator('output').first().textContent(), /Tap Start streaming/);
  await phone.waitForTimeout(500);
  assert.equal(await phone.evaluate(() => globalThis.cameraRequests), 0);
  const start = phone.getByRole('button', { name: 'Start streaming' });
  assert.ok((await start.boundingBox()).height >= 44, 'start touch target');
  await start.click();
  await desktop.waitForFunction(
    () =>
      document.querySelector('#status').classList.contains('live') &&
      document.querySelector('video').videoWidth > 0,
    null,
    {
      timeout: 30000,
    },
  );
  const video = await desktop.evaluate(() => {
    const element = document.querySelector('video');
    return { width: element.videoWidth, height: element.videoHeight };
  });
  assert.ok(video.width > 0 && video.height > 0, 'desktop decodes phone video');
  assert.equal(await phone.evaluate(() => globalThis.cameraRequests), 1);

  // Reloading the phone page does not reuse the spent code.
  await phone.reload();
  assert.equal(await phone.locator('#code').inputValue(), '');
  await desktop.waitForFunction(
    () => document.querySelector('h1').textContent === 'Session ended',
    null,
    {
      timeout: 30000,
    },
  );

  // Pair again shows a fresh QR code.
  assert.equal(await desktop.locator('#qr').getAttribute('class'), 'pending');
  await desktop.getByRole('button', { name: 'Pair again' }).click();
  const third = await scan(desktop);
  const code3 = await desktop.locator('#code').textContent();
  assert.equal(third.text, `${base}/camera.html#code=${code3}`);
  await desktop.getByRole('button', { name: 'Stop pairing' }).click();

  assert.deepEqual(failures, []);
  console.log('QR pairing passed', {
    qrVersion: first.version,
    video,
  });
} finally {
  await browser.close();
}
