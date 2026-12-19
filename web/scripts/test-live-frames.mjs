/* global document */
// Frame tap check against a local live server (ADR 0004):
//   LIVE_URL=https://127.0.0.1:4417 node scripts/test-live-frames.mjs
// Streams Chromium's fake camera over WebRTC between two pages, then checks
// that the desktop tap delivers timestamped frames, respects its rate cap and
// counts drops behind a slow processor. If scripts/fetch-live-depth.sh has
// been run, it also exercises the depth worker and benchmark.
import assert from 'node:assert/strict';
import { intrinsics, measuredFov } from '../public/live-intrinsics.mjs';
import { chromium } from '@playwright/test';

const longFov = measuredFov(2, 1);
assert.equal(longFov, 90);
assert.equal(measuredFov(0, 1), undefined);
assert.equal(measuredFov(1, NaN), undefined);
assert.equal(intrinsics(0, 400, longFov), undefined);
assert.equal(intrinsics(400, 300, 180), undefined);
const landscape = intrinsics(400, 300, longFov);
const portrait = intrinsics(300, 400, longFov);
assert.equal(landscape.horizontal, portrait.vertical);
assert.equal(landscape.vertical, portrait.horizontal);
assert.ok(Math.abs(landscape.fx - 200) < 1e-6);
assert.equal(landscape.fx, landscape.fy);
assert.equal(intrinsics(200, 150, longFov).fx, landscape.fx / 2);

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'],
});
const results = {};
try {
  const [desktop, phone] = await Promise.all(
    ['desktop', 'phone'].map(async (role) => {
      const page = await browser.newPage({ ignoreHTTPSErrors: true });
      page.on('pageerror', (error) => console.error(role, error));
      page.on('console', (message) => {
        if (message.type() === 'error') console.error(role, message.text());
      });
      const response = await page.goto(new URL('/camera.html', base).href);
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
    globalThis.disconnect = connectLive({
      role: 'desktop',
      onCode: (code) => (globalThis.code = code),
      onStream: (stream) => (video.srcObject = stream),
      onStatus: () => {},
      onEnd: () => (globalThis.ended = true),
    });
  });
  await desktop.waitForFunction(() => globalThis.code);
  const code = await desktop.evaluate(() => globalThis.code);
  await phone.evaluate(async (code) => {
    const { connectLive } = await import('/live-peer.mjs');
    const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    globalThis.source = stream;
    globalThis.disconnect = connectLive({
      role: 'phone',
      code,
      stream,
      onStatus: () => {},
      onEnd: () => {},
    });
  }, code);
  await desktop.waitForFunction(() => globalThis.sink.videoWidth > 0, null, { timeout: 30000 });

  await desktop.evaluate(async () => {
    const { clockForStream } = await import('/live-clock.mjs');
    globalThis.clock = clockForStream(globalThis.sink.srcObject);
  });
  await desktop.waitForFunction(() => globalThis.clock?.estimate(), null, { timeout: 15000 });
  const phoneNow = await phone.evaluate(() => performance.now());
  const mapped = await desktop.evaluate(
    () => performance.now() + globalThis.clock.estimate().offsetMs,
  );
  assert.ok(
    Math.abs(mapped - phoneNow) < 500,
    'mapped clocks agree within loopback scheduling tolerance',
  );

  // 1. Fast processor at a 4 fps cap: timestamps present, intervals ≥ 250 ms.
  results.capped = await desktop.evaluate(async () => {
    const { createFrameTap } = await import('/live-frames.mjs');
    const frames = [];
    const tap = createFrameTap(globalThis.sink, {
      maxFps: 4,
      maxWidth: 160,
      maxHeight: 120,
      processor: { name: 'record', process: (frame) => void frames.push(frame) },
    });
    const start = performance.now();
    tap.start();
    await new Promise((resolve) => setTimeout(resolve, 3000));
    tap.stop();
    const elapsed = performance.now() - start;
    const s = tap.stats();
    const gaps = frames.slice(1).map((f, i) => f.time.sampledAt - frames[i].time.sampledAt);
    return {
      rvfc: tap.rvfc,
      elapsed,
      stats: {
        seen: s.seen,
        processed: s.processed,
        dropped: s.dropped,
        rateSkipped: s.rateSkipped,
      },
      aligned: frames.filter(
        (f) => Number.isSafeInteger(f.time.phoneCaptureUs) && f.time.clockUncertaintyUs > 0,
      ).length,
      mappedReceives: frames.filter((f) => Number.isSafeInteger(f.time.phoneReceiveUs)).length,
      eligible: frames.filter(
        ({ time: t }) =>
          t.captureTime > 0 &&
          t.captureTime <= t.receiveTime &&
          t.captureTime <= t.sampledAt &&
          t.sampledAt - t.captureTime < 2000,
      ).length,
      minGap: Math.min(...gaps),
      sizes: [...new Set(frames.map((f) => `${f.width}x${f.height}`))],
      pixelsOk: frames.every((f) => f.image.data.length === f.width * f.height * 4),
      first: frames[0] && { ...frames[0].time, source: frames[0].source },
      allHave: Object.fromEntries(
        [
          'sampledAt',
          'mediaTime',
          'presentationTime',
          'receiveTime',
          'rtpTimestamp',
          'captureTime',
        ].map((key) => [key, frames.every((f) => Number.isFinite(f.time[key]))]),
      ),
    };
  });
  const c = results.capped;
  assert.ok(c.rvfc, 'requestVideoFrameCallback available');
  assert.ok(c.mappedReceives > 0, 'received frames use the estimated offset');
  if (c.eligible) assert.ok(c.aligned > 0, 'eligible frames have a mapped phone timestamp');
  assert.ok(c.stats.processed >= 8, `expected ≥8 frames in 3 s, got ${c.stats.processed}`);
  assert.ok(c.stats.processed <= Math.floor(c.elapsed / 248) + 1, 'rate cap exceeded');
  assert.ok(c.minGap >= 248, `min gap ${c.minGap} ms`);
  assert.ok(c.stats.rateSkipped > 0, 'fake camera is faster than the cap');
  assert.equal(c.stats.dropped, 0);
  assert.ok(c.pixelsOk);
  assert.ok(c.sizes.every((s) => Number(s.split('x')[0]) <= 160 && Number(s.split('x')[1]) <= 120));
  for (const key of ['sampledAt', 'mediaTime', 'presentationTime', 'receiveTime', 'rtpTimestamp']) {
    assert.ok(c.allHave[key], `every frame has ${key}`);
  }

  // 2. Slow processor (400 ms) at a 20 fps cap: busy frames are dropped and counted.
  results.slow = await desktop.evaluate(async () => {
    const { createFrameTap } = await import('/live-frames.mjs');
    let concurrent = 0;
    let maxConcurrent = 0;
    // A sampler (the visual odometry hook) that asks only for the first 2 s.
    let wanted = true;
    let taken = 0;
    let ownPixels = true;
    let lastImage;
    setTimeout(() => (wanted = false), 2000);
    const tap = createFrameTap(globalThis.sink, {
      maxFps: 20,
      sampler: {
        wants: () => wanted,
        take(frame) {
          taken++;
          if (
            frame.image === lastImage ||
            !(frame.image.data.length === frame.width * frame.height * 4)
          )
            ownPixels = false;
          lastImage = frame.image;
        },
      },
      processor: {
        name: 'slow',
        async process() {
          maxConcurrent = Math.max(maxConcurrent, ++concurrent);
          await new Promise((resolve) => setTimeout(resolve, 400));
          concurrent--;
        },
      },
    });
    tap.start();
    await new Promise((resolve) => setTimeout(resolve, 3000));
    tap.stop();
    await new Promise((resolve) => setTimeout(resolve, 500));
    const s = tap.stats();
    return {
      processed: s.processed,
      dropped: s.dropped,
      sampled: s.sampled,
      meanLatencyMs: s.meanLatencyMs,
      maxConcurrent,
      taken,
      sampledOut: s.sampledOut,
      ownPixels,
    };
  });
  const slow = results.slow;
  assert.equal(slow.maxConcurrent, 1, 'never more than one frame in flight');
  assert.ok(slow.processed >= 5 && slow.processed <= 9, `processed ${slow.processed}`);
  assert.ok(slow.dropped > 0, 'busy frames counted as dropped');
  assert.equal(slow.sampled, slow.processed + slow.dropped);
  assert.ok(slow.meanLatencyMs >= 395);
  // The sampler gets frames the busy processor drops, until it stops asking.
  assert.equal(slow.taken, slow.sampledOut);
  assert.ok(slow.taken > slow.processed && slow.taken < slow.sampled, `sampler took ${slow.taken}`);
  assert.ok(slow.ownPixels, 'each sampled frame has its own pixels');

  // 3. Test the depth UI over the live sink, including aborting a load.
  await desktop.evaluate(async () => {
    const { attachLiveFrames } = await import('/live-frames.mjs');
    const root = document.createElement('div');
    document.body.append(root);
    const mounted = attachLiveFrames(globalThis.sink, root);
    globalThis.frameTap = mounted.tap;
    mounted.tap.start();
    mounted.toggle.click();
  });
  const processor = desktop.getByRole('combobox', { name: 'Frame processor' });
  await processor.selectOption({ index: 1 });
  await processor.selectOption({ index: 0 });
  await desktop.getByText('Camera field of view', { exact: true }).click();
  await desktop.getByLabel('Span (m)').fill('2');
  await desktop.getByLabel('Distance (m)').fill('1');
  await desktop.getByRole('button', { name: 'Estimate angle' }).click();
  await desktop.getByText(/Estimated .*focal/).waitFor();
  assert.equal(Number(await desktop.getByLabel('Long edge (degrees)').inputValue()), 90);
  await desktop.getByText('Camera field of view', { exact: true }).click();
  await desktop.waitForFunction(() => globalThis.frameTap.stats().processed > 0);
  assert.equal(await desktop.evaluate(() => globalThis.frameTap.stats().errors), 0);
  await desktop.evaluate(() => globalThis.frameTap.stop());

  // 4. Optional: experimental depth on three tapped frames.
  results.depth = await desktop.evaluate(async () => {
    const head = await fetch('/live-depth/depth-anything-v2-small.onnx', { method: 'HEAD' });
    if (!head.ok) return { skipped: 'run scripts/fetch-live-depth.sh to enable' };
    const { createFrameTap } = await import('/live-frames.mjs');
    const { createDepthProcessor } = await import('/live-depth.mjs');
    const loadStart = performance.now();
    const depth = await createDepthProcessor();
    const loadMs = performance.now() - loadStart;
    const outputs = [];
    const tap = createFrameTap(globalThis.sink, {
      maxFps: 2,
      processor: depth,
      onResult: (result) => outputs.push(result),
    });
    tap.start();
    const deadline = performance.now() + 60000;
    while (outputs.length < 3 && performance.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 100));
    }
    tap.stop();
    const s = tap.stats();
    depth.dispose();
    return {
      provider: depth.provider,
      loadMs,
      frames: outputs.length,
      size: outputs[0] && [outputs[0].width, outputs[0].height],
      range: outputs[0]?.relativeInverseDepth,
      inferenceMs: outputs.map((o) => Math.round(o.timings.inferenceMs)),
      meanLatencyMs: s.meanLatencyMs,
      dropped: s.dropped,
      errors: s.errors,
      lastError: s.lastError,
    };
  });
  if (!results.depth.skipped) {
    assert.ok(results.depth.frames >= 1, JSON.stringify(results.depth));
    assert.ok(results.depth.range.max > results.depth.range.min);
    assert.equal(results.depth.errors, 0);
    await desktop.evaluate(() => globalThis.frameTap.start());
    await processor.selectOption({ index: 1 });
    await desktop.getByRole('button', { name: 'Benchmark depth' }).click({ timeout: 60000 });
    const report = desktop.getByText(/5 frames .*median inference/);
    await report.waitFor({ timeout: 90000 });
    results.benchmark = await report.innerText();
    await processor.selectOption({ index: 0 });
    await desktop.evaluate(() => globalThis.frameTap.stop());
  }

  await phone.evaluate(async () => {
    await (
      await globalThis.disconnect
    )();
    globalThis.source.getTracks().forEach((track) => track.stop());
  });
  await desktop.evaluate(async () => (await globalThis.disconnect)());

  assert.equal(await desktop.evaluate(() => globalThis.clock.estimate()), undefined);

  // 5. The viewer page mounts the toggle and overlay (no stream needed).
  const viewer = await browser.newPage({ ignoreHTTPSErrors: true });
  viewer.on('pageerror', (error) => console.error('viewer', error));
  await viewer.goto(new URL('/live.html', base).href);
  const toggle = viewer.getByRole('button', { name: 'Frame stats' });
  await toggle.click();
  const panel = viewer.getByRole('region', { name: 'Frame processing statistics' });
  await panel.waitFor();
  assert.match(await panel.innerText(), /processor Motion \(frame difference\)/);
  assert.equal(await toggle.getAttribute('aria-expanded'), 'true');
  results.overlay = 'ok';
  // An unavailable depth worker must never leave the viewer claiming that
  // mapping is on. Retry without reloading or pairing a second time.
  await viewer.route('**/live-depth-worker.mjs', (route) =>
    route.fulfill({
      contentType: 'text/javascript',
      body: "onmessage = () => postMessage({error:'missing model'});",
    }),
  );
  await viewer.evaluate(() => {
    document.querySelector('#map-panel').hidden = false;
  });
  const depthButton = viewer.locator('#map-depth');
  await depthButton.click();
  await viewer.getByText(/Depth stopped.*missing model/).waitFor();
  assert.equal(await depthButton.textContent(), 'Retry depth mapping');
  await viewer.unroute('**/live-depth-worker.mjs');
  await viewer.route('**/live-depth-worker.mjs', (route) =>
    route.fulfill({
      contentType: 'text/javascript',
      body: "onmessage = () => postMessage({name:'test',provider:'wasm'});",
    }),
  );
  await depthButton.click();
  await viewer.getByRole('button', { name: 'Stop depth mapping' }).waitFor();
  assert.equal(await viewer.locator('#depth-notice').textContent(), '');
  await depthButton.click();
  assert.equal(await depthButton.textContent(), 'Map with depth');
  assert.equal(
    await viewer.getByLabel('Frame processor').inputValue(),
    'Motion (frame difference)',
  );
  results.depthRecovery = 'ok';
  console.log(JSON.stringify(results, null, 2));
} finally {
  await browser.close();
}
