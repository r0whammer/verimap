/* global document, MediaRecorder, ImageData */
// scripts/replay-walks.mjs end to end in headless Chromium: records a rendered
// walk with MediaRecorder, as the phone does, then replays it, stores a
// baseline and checks that a worse odometry setting is reported. Needs
// `just wasm`. The first argument overrides Playwright's Chromium.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { createReadStream, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { openBrowser } from '../../scripts/phone-lib.mjs';
import { headerLine } from '../public/live-record.mjs';
import { straightWalk, walkMessages } from './synthetic-walk.mjs';

const executable = process.argv[2] ?? (await import('@playwright/test')).chromium.executablePath();
const web = fileURLToPath(new URL('..', import.meta.url));
const command = fileURLToPath(new URL('../../scripts/replay-walks.mjs', import.meta.url));
const dir = mkdtempSync(join(tmpdir(), 'verimap-walk-'));
const server = createServer((req, res) => {
  if (!/^\/(public|scripts)\/[\w-]+\.mjs$/.test(req.url)) return res.end('<!doctype html>');
  res.writeHead(200, { 'Content-Type': 'text/javascript' });
  return createReadStream(join(web, req.url)).pipe(res);
});
await new Promise((done) => server.listen(0, '127.0.0.1', done));
const origin = 'http://127.0.0.1:' + server.address().port;
const walk = straightWalk();
let browser;
try {
  browser = await openBrowser(executable, origin);
  const { page } = browser;
  await page.send('Page.navigate', { url: origin + '/' });
  await page.until('the page', (origin) => document.location.origin === origin, [origin]);
  await page.evaluate((path) => {
    const work = async () => {
      const synth = await import('/scripts/live-vo-synth.mjs');
      const size = { width: 320, height: 240 };
      const pictures = path.map(
        (p) =>
          new ImageData(
            synth.renderFrame({
              ...size,
              camera: synth.pinhole(320, 240),
              R: synth.cameraRotation(p.heading, p.pitch, p.roll),
              C: p.C,
            }),
            320,
          ),
      );
      const canvas = Object.assign(document.createElement('canvas'), size);
      const context = canvas.getContext('2d');
      const stream = canvas.captureStream(0);
      const media = new MediaRecorder(stream, {
        mimeType: 'video/webm;codecs=vp8',
        videoBitsPerSecond: 5_000_000,
      });
      const parts = [];
      media.ondataavailable = ({ data }) => parts.push(data);
      const stopped = new Promise((resolve) => (media.onstop = resolve));
      const started = new Promise((resolve) => (media.onstart = resolve));
      media.start(1000);
      const drawn = [];
      const first = performance.now() + 50;
      for (const [i, picture] of pictures.entries()) {
        // Uneven frame spacing, as from a camera.
        const due = first + 100 * i + 25 * Math.sin(i * 1.7);
        await new Promise((resolve) => setTimeout(resolve, due - performance.now()));
        context.putImageData(picture, 0, 0);
        stream.getVideoTracks()[0].requestFrame();
        drawn.push(performance.now());
        if (i === 0) await started;
      }
      await new Promise((resolve) => setTimeout(resolve, 300));
      media.stop();
      await stopped;
      const bytes = new Uint8Array(await new Blob(parts).arrayBuffer());
      let text = '';
      for (const byte of bytes) text += String.fromCharCode(byte);
      return { drawn, video: btoa(text) };
    };
    work().then(
      (value) => (globalThis.made = value),
      (error) => (globalThis.made = { error: String(error) }),
    );
  }, walk.path);
  const made = await page.until('the synthetic clip', () => globalThis.made, [], 120_000);
  assert.equal(made.error, undefined);
  writeFileSync(join(dir, 'video-0.webm'), Buffer.from(made.video, 'base64'));

  // The walk as it was really drawn: sensors use those times too.
  const us = (ms) => Math.round(ms * 1000);
  const index = (tUs) => walk.path.findIndex((p) => p.tUs >= tUs);
  const step = (id, [from, to], extra) => ({
    id,
    title: id,
    status: 'pass',
    detail: '',
    note: '',
    started_us: String(us(made.drawn[index(from)])),
    ended_us: String(us(made.drawn[index(to)])),
    ...extra,
  });
  const messages = walkMessages(
    {
      path: walk.path.map((p, i) => ({ ...p, tUs: us(made.drawn[i]) + 1_000_000 })),
    },
    { shiftUs: -1_000_000 },
  );
  writeFileSync(
    join(dir, 'sensors.jsonl'),
    [
      headerLine({
        messages: messages.length,
        createdUnixMs: 0,
        userAgent: 'synthetic',
        skipped: 0,
        stoppedAtCap: false,
      }),
      ...messages.map((data, i) => JSON.stringify({ rx_ms: i, data })),
    ].join('\n') + '\n',
  );
  writeFileSync(
    join(dir, 'frames.jsonl'),
    made.drawn
      .map((ms) => JSON.stringify({ segment: 0, now_ms: ms + 20, capture_ms: ms }) + '\n')
      .join(''),
  );
  writeFileSync(
    join(dir, 'report.json'),
    JSON.stringify({
      format: 'verimap-phone-test',
      version: 1,
      user_agent: 'synthetic',
      complete: true,
      steps: [step('still', walk.still), step('walk', walk.walk, { distance_m: walk.distanceM })],
      videos: [{ name: 'video-0.webm', mime: 'video/webm', started_us: '0', stopped: '' }],
    }),
  );
} finally {
  await browser?.close();
  server.closeAllConnections();
  server.close();
}

try {
  const replay = (...args) => {
    const { status, stdout, stderr } = spawnSync(
      process.execPath,
      [command, executable, ...args, dir],
      { encoding: 'utf8', timeout: 180_000 },
    );
    return { status, text: stdout + stderr };
  };
  const saved = replay('--save');
  assert.equal(saved.status, 0, saved.text);
  const { result } = JSON.parse(readFileSync(join(dir, 'baseline.json'), 'utf8'));
  assert.ok(Math.abs(result.estimated_m - walk.distanceM) < 0.3, saved.text);
  assert.ok(result.still_drift_m < 0.05, saved.text);
  assert.match(saved.text, /phone time from capture times/);
  assert.doesNotMatch(saved.text, /off by a frame/);
  const again = replay();
  assert.equal(again.status, 0, again.text);
  assert.match(again.text, /Identical to the baseline/);
  const worse = replay('--vo', 'maxCorners=8');
  assert.equal(worse.status, 1, worse.text);
  assert.match(worse.text, /WORSE: the walked distance can no longer be estimated/);
  assert.equal(replay('--vo', 'nonsense=1').status, 2);
  assert.equal(replay('--save', '--vo', 'maxCorners=8').status, 2);
  console.log(saved.text.trim() + '\nReplaying saved walks: passed.');
} finally {
  rmSync(dir, { recursive: true, force: true });
}
