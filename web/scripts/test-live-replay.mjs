/* global document */
// Browser replay of the synthetic recording through live.html, no phone:
// LIVE_URL=https://127.0.0.1:4431 node web/scripts/test-live-replay.mjs
// Needs `just build` (Cesium and WASM assets) and a loopback live server.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { parseRecording } from '../public/live-record.mjs';
import { fileURLToPath } from 'node:url';
import { chromium } from '@playwright/test';

const fixture = fileURLToPath(
  new URL('../../fixtures/live-recording-v1/walk.jsonl', import.meta.url),
);
const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4431';
const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
try {
  const page = await browser.newPage({ ignoreHTTPSErrors: true });
  const failures = [];
  page.on('pageerror', (error) => failures.push(error.message));
  page.on('response', (r) => {
    if (r.status() >= 400) failures.push(r.url() + ' ' + r.status());
  });
  await page.goto(base + '/live.html');
  await page.waitForFunction(() => /^\d{6}$/.test(document.querySelector('#code').textContent));
  assert.equal(await page.locator('#record').getAttribute('aria-pressed'), 'false');
  assert.equal(await page.locator('#record-download').isDisabled(), true);
  assert.match(await page.locator('#record-status').textContent(), /Nothing is recorded/);

  // A malformed file is refused visibly and starts nothing.
  await page.locator('#replay-file').setInputFiles({
    name: 'bad.jsonl',
    mimeType: 'application/x-ndjson',
    buffer: Buffer.from('{"format":"other"}\n'),
  });
  await page.waitForFunction(() =>
    document.querySelector('#replay-status').textContent.includes('Refused'),
  );
  assert.match(await page.locator('#replay-status').textContent(), /line 1: unsupported_format/);
  assert.equal(await page.locator('#map-panel').isHidden(), true);

  // Indoor (local) frame, the viewer's default, at 8× speed.
  await page.selectOption('#replay-speed', '8');
  await page.locator('#replay-file').setInputFiles(fixture);
  await page.waitForFunction(
    () => document.querySelector('#replay-status').textContent.includes('finished'),
    null,
    { timeout: 20000 },
  );
  assert.match(await page.locator('#replay-status').textContent(), /19\/19 messages/);
  assert.match(await page.locator('h1').textContent(), /Session ended/);
  await page.waitForFunction(
    () => document.querySelector('#map-status').textContent.startsWith('Local frame'),
    null,
    { timeout: 20000 },
  );
  assert.equal(await page.locator('#map').isVisible(), true);
  assert.match(await page.locator('#map-status').textContent(), /GPS reference ±6 m/);
  await page.waitForFunction(
    () => Number(document.querySelector('[data-sensor="link"]')?.dataset.accepted) > 0,
  );

  // A new file replaces the replay; the remembered Outdoor (GPS) frame
  // applies from the start.
  await page.evaluate(() => globalThis.localStorage.setItem('verimap.live.mapMode', 'gps'));
  await page.locator('#replay-file').setInputFiles(fixture);
  await page.waitForFunction(
    () => document.querySelector('#map-status').textContent.includes('fixes'),
    null,
    { timeout: 20000 },
  );

  // Stop closes the replay and hides the map.
  await page.locator('#replay-stop').click();
  assert.match(await page.locator('#replay-status').textContent(), /Replay stopped/);
  assert.equal(await page.locator('#map-panel').isHidden(), true);
  // Arm before pairing, then exercise the viewer's actual download path.
  await page.route('**/live-peer.mjs', (route) =>
    route.fulfill({
      contentType: 'text/javascript',
      body: `import { createReplayChannel } from './live-record.mjs';
        export function connectLive({onChannel}) {
          globalThis.deliver = messages => {
            const channel = createReplayChannel();
            onChannel(channel);
            for (const data of messages) channel.send(data);
          };
          return () => {};
        }`,
    }),
  );
  await page.reload();
  await page.locator('#record').click();
  const hello = parseRecording(await readFile(fixture, 'utf8')).messages[0].data;
  const raw = [hello, '  {"a":1}  ', 'invalid\nline', '☀'];
  await page.evaluate((messages) => globalThis.deliver(messages), raw);
  await page.locator('#record').click();
  const downloaded = page.waitForEvent('download');
  await page.locator('#record-download').click();
  const download = await downloaded;
  assert.match(download.suggestedFilename(), /\.jsonl$/);
  const captured = parseRecording(await readFile(await download.path(), 'utf8'));
  assert.deepEqual(
    captured.messages.map((m) => m.data),
    raw,
  );
  await page.locator('#record').click();
  assert.match(await page.locator('#record-status').textContent(), /Recording: 1 message ·/);
  // A reconnect that resends already accepted samples must not move the map
  // again: Rust counts them as duplicates.
  await page.evaluate(async () => {
    globalThis.localStorage.setItem('verimap.live.mapMode', 'local');
    const { attachLiveMap } = await import('/live-map.mjs');
    const channel = new EventTarget();
    globalThis.reconnectMap = attachLiveMap(channel);
    globalThis.reconnectChannel = channel;
  });
  const parsed = parseRecording(await readFile(fixture, 'utf8'));
  await page.evaluate(
    (messages) => {
      for (const data of messages)
        globalThis.reconnectChannel.dispatchEvent(new MessageEvent('message', { data }));
    },
    parsed.messages.map((m) => m.data),
  );
  await page.waitForFunction(() =>
    document.querySelector('#map-status').textContent.startsWith('Local frame'),
  );
  const before = await page.evaluate(() => ({
    status: document.querySelector('#map-status').textContent,
    trail: globalThis.reconnectMap.trail(),
  }));
  await page.evaluate(
    (messages) => {
      for (const data of messages)
        globalThis.reconnectChannel.dispatchEvent(new MessageEvent('message', { data }));
    },
    parsed.messages.map((m) => m.data),
  );
  await page.waitForTimeout(500);
  const after = await page.evaluate(() => ({
    status: document.querySelector('#map-status').textContent,
    trail: globalThis.reconnectMap.trail(),
  }));
  assert.deepEqual(after, before);

  assert.deepEqual(failures, []);
  console.log('live replay browser test passed');
} finally {
  await browser.close();
}
