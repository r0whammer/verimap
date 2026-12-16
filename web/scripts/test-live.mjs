/* global document */
// Run against a local live server: LIVE_URL=https://127.0.0.1:4417 node scripts/test-live.mjs
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const url = new URL('/camera.html', process.env.LIVE_URL ?? 'https://192.168.5.209:4173');
const browser = await chromium.launch({
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'],
});
try {
  // Separate storage and permissions for the two ends of the connection.
  const [desktop, phone] = await Promise.all(
    ['desktop', 'phone'].map(async (role) => {
      const page = await browser.newPage({ ignoreHTTPSErrors: true });
      page.on('pageerror', (error) => console.error(role, error));
      page.on('console', (message) => {
        if (message.type() === 'error') console.error(role, message.text());
      });
      const response = await page.goto(url.href);
      assert.equal(response.status(), 200);
      return page;
    }),
  );
  await desktop.evaluate(async () => {
    const { connectLive } = await import('/live-peer.mjs');
    const video = document.createElement('video');
    video.muted = true;
    video.autoplay = true;
    document.body.append(video);
    globalThis.sink = video;
    globalThis.frameCount = 0;
    function nextFrame() {
      globalThis.frameCount++;
      video.requestVideoFrameCallback(nextFrame);
    }
    video.requestVideoFrameCallback(nextFrame);
    globalThis.disconnect = connectLive({
      role: 'desktop',
      onCode: (code) => {
        globalThis.code = code;
      },
      onStream: (stream) => {
        video.srcObject = stream;
      },
      onStatus: (message) => {
        globalThis.statusText = message;
      },
      onEnd: () => {
        globalThis.ended = true;
      },
    });
  });
  await desktop.waitForFunction(() => globalThis.code);
  const code = await desktop.evaluate(() => globalThis.code);
  assert.match(code, /^\d{6}$/);
  await phone.evaluate(async (code) => {
    const { connectLive } = await import('/live-peer.mjs');
    const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    globalThis.disconnect = connectLive({
      role: 'phone',
      code,
      stream,
      onStatus: (message) => {
        globalThis.statusText = message;
      },
      onEnd: () => {
        globalThis.ended = true;
      },
    });
    globalThis.source = stream;
  }, code);
  try {
    await desktop.waitForFunction(() => globalThis.frameCount >= 5);
    const result = await desktop.evaluate(() => ({
      width: globalThis.sink.videoWidth,
      height: globalThis.sink.videoHeight,
      audioTracks: globalThis.sink.srcObject.getAudioTracks().length,
    }));
    assert.ok(result.width > 0 && result.height > 0);
    assert.equal(result.audioTracks, 0);
    await phone.evaluate(async () => {
      await (
        await globalThis.disconnect
      )();
      globalThis.source.getTracks().forEach((track) => track.stop());
    });
    await desktop.waitForFunction(() => globalThis.ended);
    await desktop.evaluate(async () => (await globalThis.disconnect)());
    console.log('Live video decoded and sender disconnect received', result);
  } catch (error) {
    for (const page of [desktop, phone]) {
      console.error(await page.evaluate(() => globalThis.statusText));
    }
    throw error;
  }
} finally {
  await browser.close();
}
