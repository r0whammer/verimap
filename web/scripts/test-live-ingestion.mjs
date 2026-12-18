/* global document */
// Against a dedicated loopback live-server. See docs/benchmarks/live-ingestion.md.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from '@playwright/test';
import { TRANSIT_LIMIT } from '../public/live-map.mjs';

const base = new URL(process.env.LIVE_URL ?? 'https://127.0.0.1:4417');
assert.ok(
  base.protocol === 'https:' && base.hostname === '127.0.0.1',
  'Use a dedicated loopback server',
);
const seconds = Number(process.env.INGEST_SECONDS ?? 10);
assert.ok(
  Number.isInteger(seconds) && seconds >= 5 && seconds <= 600,
  'INGEST_SECONDS must be 5 to 600',
);
const fixture = readFileSync(
  new URL('../../fixtures/live-sensors-v1/valid.jsonl', import.meta.url),
  'utf8',
)
  .trim()
  .split(/\r?\n/)
  .map((line) => JSON.parse(line));
const initial = 5000;
const browser = await chromium.launch({
  args: [
    '--use-fake-device-for-media-stream',
    '--use-fake-ui-for-media-stream',
    '--enable-unsafe-swiftshader',
  ],
});
let release;
const blocked = new Promise((resolve) => {
  release = resolve;
});
try {
  const desktop = await browser.newPage({ ignoreHTTPSErrors: true });
  const phone = await browser.newPage({ ignoreHTTPSErrors: true });
  const failures = [];
  for (const page of [desktop, phone]) page.on('pageerror', (err) => failures.push(err.message));
  const cdp = await desktop.context().newCDPSession(desktop);
  // Observe the actual worker's cumulative counters without copying its message history.
  await desktop.addInitScript(() => {
    globalThis.Worker = class extends globalThis.Worker {
      constructor(url, options) {
        super(url, options);
        if (!String(url).endsWith('live-map-worker.mjs')) return;
        this.addEventListener('message', ({ data }) => {
          if (data.stopped || data.type === 'error') globalThis.failed = data.stopped || data.code;
          if (!data.inbox) return;
          globalThis.inbox = data.inbox;
          globalThis.backlog = Math.max(globalThis.backlog ?? 0, Number(data.inbox.backlog_us));
          globalThis.rejects = (globalThis.rejects ?? 0) + (data.rejects?.length ?? 0);
        });
      }
    };
  });
  // Deliberately stall startup once to exercise both overload policies.
  await desktop.context().route('**/verimap_core_bg.wasm', async (route) => {
    await blocked;
    await route.continue();
  });
  await desktop.goto(new URL('/live.html', base).href);
  await phone.goto(new URL('/camera.html', base).href);
  await desktop.waitForFunction(() => /^\d{6}$/.test(document.querySelector('#code').textContent));
  const code = await desktop.locator('#code').textContent();
  await phone.evaluate(
    async ({ code, fixture, initial }) => {
      const { connectLive } = await import('/live-peer.mjs');
      const stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
      let seq = 0;
      globalThis.disconnect = await connectLive({
        role: 'phone',
        code,
        stream,
        onChannel(channel) {
          function send(sample) {
            channel.send(
              JSON.stringify({
                ...sample,
                seq: String(seq++),
                t_us: String(5_000_000 + Math.round(performance.now() * 1000)),
              }),
            );
          }
          channel.onopen = () => {
            channel.send(JSON.stringify(fixture[0]));
            for (let i = 0; i < initial; i++) send(fixture[5]);
          };
          globalThis.begin = () => {
            const started = performance.now();
            let ticks = 0;
            const timer = setInterval(() => {
              // A 100 ms packet of six motion and three orientation events, plus one fix/s.
              if (channel.bufferedAmount > 1_000_000) throw Error('WebRTC sender stalled');
              for (let i = 0; i < 6; i++) {
                send(fixture[5]);
                if (i % 2 === 0) send(fixture[1]);
              }
              ticks++;
              if (ticks % 10 === 0) send(fixture[4]);
              if (ticks % 150 === 0) for (let i = 0; i < 1500; i++) send(fixture[5]);
            }, 100);
            globalThis.stopLoad = () => {
              clearInterval(timer);
              return { sent: seq + 1, ticks, elapsedMs: Math.round(performance.now() - started) };
            };
          };
        },
      });
    },
    { code, fixture, initial },
  );
  const stallDrops = initial + 1 - TRANSIT_LIMIT;
  await desktop.waitForFunction(
    (text) => document.querySelector('#map-ingest').textContent.includes(text),
    stallDrops + ' dropped (map worker stalled)',
  );
  release();
  await desktop.waitForFunction(
    (limit) => Number(globalThis.inbox?.offered) === limit && !globalThis.inbox.queued,
    TRANSIT_LIMIT,
  );
  await desktop.locator('#map canvas').first().waitFor({ state: 'visible' });
  const worker = desktop.workers().find((w) => w.url().endsWith('/live-map-worker.mjs'));
  assert.ok(worker);
  const samples = [];
  const started = performance.now();
  async function sample() {
    await cdp.send('HeapProfiler.collectGarbage');
    const { usedSize } = await cdp.send('Runtime.getHeapUsage');
    const wasmBytes = await worker.evaluate(async () => {
      const { default: init } = await import(
        new URL('./verimap_core.js', globalThis.location.href).href
      );
      return (await init()).memory.buffer.byteLength;
    });
    const { inbox, backlog, failed, rejects, line } = await desktop.evaluate(() => ({
      inbox: globalThis.inbox,
      backlog: globalThis.backlog,
      failed: globalThis.failed,
      rejects: globalThis.rejects,
      line: document.querySelector('#map-ingest').textContent,
    }));
    assert.equal(failed, undefined);
    assert.equal(rejects, 0);
    const transportDrops = Number(/(\d+) dropped \(map worker stalled\)/.exec(line)?.[1] ?? 0);
    assert.equal(inbox.capacity, 1024);
    assert.equal(inbox.peak, inbox.capacity);
    assert.ok(inbox.queued <= inbox.capacity);
    assert.ok(Number(inbox.shed_motion) > 0);
    assert.equal(Number(inbox.refused) + Number(inbox.shed_invalid) + Number(inbox.oversized), 0);
    assert.equal(
      Number(inbox.offered),
      Number(inbox.drained) +
        inbox.queued +
        Number(inbox.shed_motion) +
        Number(inbox.coalesced_orientation),
    );
    samples.push({
      elapsedMs: Math.round(performance.now() - started),
      pageHeapBytes: usedSize,
      wasmBytes,
      transportDrops,
      maxBacklogUs: backlog,
      queued: inbox.queued,
      peak: inbox.peak,
      offered: Number(inbox.offered),
      drained: Number(inbox.drained),
      shedMotion: Number(inbox.shed_motion),
      coalesced: Number(inbox.coalesced_orientation),
    });
  }
  await sample();
  await phone.evaluate(() => globalThis.begin());
  const start = performance.now();
  const interval = seconds >= 60 ? 30000 : 2000;
  for (let at = interval; at < seconds * 1000; at += interval) {
    await delay(Math.max(0, start + at - performance.now()));
    await sample();
  }
  await delay(Math.max(0, start + seconds * 1000 - performance.now()));
  const load = await phone.evaluate(() => globalThis.stopLoad());
  assert.ok(load.ticks >= seconds * 9, 'Sender did not sustain 90% of the expected cadence');
  await desktop.waitForFunction((sent) => {
    const line = document.querySelector('#map-ingest').textContent;
    const dropped = Number(/(\d+) dropped \(map worker stalled\)/.exec(line)?.[1] ?? 0);
    return (
      !globalThis.inbox.queued &&
      Number(globalThis.inbox.offered) + dropped === sent &&
      Number(document.querySelector('[data-sensor="link"]').dataset.accepted) === sent
    );
  }, load.sent);
  await sample();
  assert.deepEqual(failures, []);
  const peak = (rows) => Math.max(...rows.map((s) => s.pageHeapBytes));
  const mid = Math.ceil(samples.length / 2);
  const heapRatio = peak(samples.slice(mid)) / peak(samples.slice(0, mid));
  const report = {
    browser: browser.version(),
    seconds,
    initial,
    transitLimit: TRANSIT_LIMIT,
    load,
    samples,
    secondHalfHeapPeakRatio: heapRatio,
    heapWithinTenPercent: seconds === 600 ? heapRatio <= 1.1 : null,
  };
  console.log(JSON.stringify(report, null, 2));
  await phone.evaluate(() => globalThis.disconnect());
} finally {
  release();
  await browser.close();
}
