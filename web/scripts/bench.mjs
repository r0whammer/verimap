/* global window, Worker */
// Reference workload for CLAUDE.md §11. See docs/benchmarks/README.md.
//
// Environment:
//   BENCH_SECONDS   measured interval after setup (default 600, minimum 5)
//   BENCH_DEVICE    hardware description stored with the result
//   BENCH_OUT       output directory (default ../docs/benchmarks)
//   BENCH_PORT      loopback preview port (default 4190)
//   BENCH_CDP_URL   attach to an already running Chromium over CDP instead of
//                   launching headless Chromium, e.g. a phone browser reached
//                   through `adb forward` (docs/benchmarks/phone.md)
import { chromium } from '@playwright/test';
import { preview } from 'vite';
import { cpus, platform, release } from 'node:os';
import { mkdir, writeFile } from 'node:fs/promises';

const REFERENCE_SECONDS = 600;
const SAMPLE_MS = 30000;
const TARGETS = { fps: 30, latencyP95Ms: 200 };
const LOAD = { entities: 1000, entityUpdatesPerSecond: 50, chunkUpdatesPerSecond: 5 };
// Heuristic for "no steadily increasing retained memory": the page heap's
// maximum in the second half of the run may exceed the first half's by at
// most this factor. Only evaluated for a full-length run.
const HEAP_GROWTH_LIMIT = 1.1;

const seconds = Number(process.env.BENCH_SECONDS ?? REFERENCE_SECONDS);
if (!Number.isSafeInteger(seconds) || seconds < 5) throw new Error('Invalid BENCH_SECONDS');
const port = Number(process.env.BENCH_PORT ?? 4190);
if (!Number.isSafeInteger(port) || port < 1024 || port > 65535)
  throw new Error('Invalid BENCH_PORT');
const cdpUrl = process.env.BENCH_CDP_URL;
const outDir = process.env.BENCH_OUT ?? '../docs/benchmarks';
const chromiumArgs = ['--enable-precise-memory-info', '--enable-unsafe-swiftshader'];

/** Nearest-rank percentile of an ascending array. */
const percentile = (sorted, p) => sorted[Math.max(0, Math.ceil(p * sorted.length) - 1)] ?? null;

const server = await preview({
  build: { outDir: 'node_modules/.bench' },
  preview: { host: '127.0.0.1', port, strictPort: true },
});
let browser;
let page;
try {
  let context;
  if (cdpUrl) {
    browser = await chromium.connectOverCDP(cdpUrl);
    context = browser.contexts()[0] ?? (await browser.newContext());
  } else {
    browser = await chromium.launch({ args: chromiumArgs });
    context = await browser.newContext({ viewport: { width: 1280, height: 800 } });
  }
  page = await context.newPage();
  const errors = [];
  page.on('pageerror', (e) => errors.push(e.message));
  await page.addInitScript(() => {
    const b = (window.bench = {
      frames: 0,
      details: 0,
      ticks: 0,
      latencies: [],
      samples: [],
      batches: 0,
      retained: 0,
      errors: [],
    });
    let accepted, pending, lastTick, chunk, start;
    const entities = new Map();
    window.Worker = class extends Worker {
      constructor(...args) {
        super(...args);
        this.addEventListener('message', ({ data }) => {
          if (data.type === 'error') b.errors.push(data.message);
          if (data.type === 'entity_detail') b.details++;
          if (data.type !== 'scene') return;
          const { timeline, stats } = data.update;
          b.ticks = Number(timeline.tick);
          b.stats = stats;
          b.wasmBytes = data.wasmBytes;
          if (b.active && timeline.tick !== lastTick) {
            accepted = { tick: timeline.tick, time: data.acceptedAt };
            lastTick = timeline.tick;
            b.batches++;
          }
        });
      }
    };
    window.addEventListener('bench-sync', ({ detail: d }) => {
      chunk ??= d.chunks.values().next().value;
      if (!b.active || !chunk) return;
      if (chunk.id !== 'benchmark') chunk = { ...chunk, id: 'benchmark', ix: 1, iy: 1 };
      const now = performance.now();
      start ??= now;
      const target = Math.floor((now - start) / 200);
      if (!entities.size) {
        for (let i = 0; i < 1000; i++) {
          const id = 'bench:' + i;
          entities.set(id, {
            id,
            class: 'vehicle',
            freshness: 'active',
            confidence_bp: 9000,
            sigma_mm: 500,
            position: {
              x_mm: ((i % 40) - 20) * 2000,
              y_mm: (Math.floor(i / 40) - 12) * 2000,
              z_mm: 0,
            },
          });
        }
        b.steps = 0;
      }
      while (b.steps < target) {
        for (let j = 0; j < 10; j++) {
          const id = 'bench:' + ((b.steps * 10 + j) % 500);
          const e = entities.get(id);
          entities.set(id, { ...e, position: { ...e.position, z_mm: e.position.z_mm ? 0 : 500 } });
        }
        const cells = chunk.cells.slice();
        cells[0] = { known: true, occupancy_bp: 9000, height_mm: b.steps % 2 ? 500 : 1000 };
        chunk = { ...chunk, cells, revision: String(++b.steps) };
      }
      d.entities = new Map(d.entities);
      for (const [id, e] of entities) {
        if (d.entities.size >= 1000) break;
        d.entities.set(id, e);
      }
      b.retained = d.entities.size;
      d.chunks = new Map(d.chunks);
      d.chunks.set('benchmark', chunk);
      if (accepted?.tick === d.timeline.tick) {
        pending = accepted;
        accepted = null;
      }
    });
    window.addEventListener('bench-render', () => {
      if (!b.active) return;
      b.frames++;
      if (pending) {
        b.latencies.push(performance.timeOrigin + performance.now() - pending.time);
        pending = null;
      }
    });
  });
  await page.goto(`http://127.0.0.1:${port}`);
  const click = (name) => page.getByRole('button', { name, exact: true }).click();
  const speed = page.getByLabel('Playback speed');
  await speed.selectOption('10');
  await click('Play');
  await page.getByRole('list', { name: 'Tracks' }).getByRole('button').first().click();
  const mark = () =>
    page.evaluate(() => ({
      time: performance.now(),
      ticks: window.bench.ticks,
      details: window.bench.details,
    }));
  const before = await mark();
  await page.waitForTimeout(5000);
  const after = await mark();
  await speed.selectOption('1');
  const canvas = page.locator('.map canvas').first();
  const box = await canvas.boundingBox();
  const gpu = await canvas.evaluate((c) => {
    const gl = c.getContext('webgl2');
    const ext = gl?.getExtension('WEBGL_debug_renderer_info');
    return ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : null;
  });
  const screen = await page.evaluate(() => ({
    width: window.innerWidth,
    height: window.innerHeight,
    devicePixelRatio: window.devicePixelRatio,
    userAgent: navigator.userAgent,
  }));
  const cdp = await context.newCDPSession(page);
  // Touch input on an attached (phone) browser; mouse on headless desktop.
  const input = cdpUrl ? 'touch' : 'mouse';
  const cx = box.x + box.width / 2;
  const cy = box.y + box.height / 2;
  const touch = (type, x) =>
    cdp.send('Input.dispatchTouchEvent', {
      type,
      touchPoints: type === 'touchEnd' ? [] : [{ x, y: cy }],
    });
  const press = () => (input === 'touch' ? touch('touchStart', cx) : page.mouse.down());
  const drag = (x) => (input === 'touch' ? touch('touchMove', x) : page.mouse.move(x, cy));
  const lift = () => (input === 'touch' ? touch('touchEnd') : page.mouse.up());
  // Page JS heap after a requested collection, from CDP so that the value is
  // precise on browsers that bucket performance.memory.
  const sample = async () => {
    await cdp.send('HeapProfiler.collectGarbage');
    const { usedSize } = await cdp.send('Runtime.getHeapUsage');
    await page.evaluate((heap) => {
      const b = window.bench;
      b.samples.push({
        time: performance.now(),
        heap,
        tick: b.ticks,
        retained: b.retained,
        wasmBytes: b.wasmBytes,
        stats: b.stats,
      });
    }, usedSize);
  };
  const start = await page.evaluate(() => {
    window.bench.active = true;
    return performance.now();
  });
  if (input === 'mouse') await page.mouse.move(cx, cy);
  await press();
  let sampleAt = 0;
  for (let t = 0; t < seconds * 1000;) {
    await drag(cx + 25 * Math.sin(t / 500));
    if (t >= sampleAt) {
      await sample();
      sampleAt += SAMPLE_MS;
    }
    await page.waitForTimeout(30);
    t = (await page.evaluate(() => performance.now())) - start;
  }
  await lift();
  const end = await page.evaluate(() => {
    window.bench.active = false;
    return performance.now();
  });
  await sample();
  const b = await page.evaluate(() => window.bench);
  errors.push(...b.errors);
  if (
    errors.length ||
    !b.wasmBytes ||
    !b.steps ||
    !b.latencies.length ||
    !b.latencies.every(Number.isFinite) ||
    b.ticks <= after.ticks
  )
    throw new Error(
      JSON.stringify({
        errors,
        wasmBytes: b.wasmBytes,
        stats: b.stats,
        steps: b.steps,
        ticks: b.ticks,
      }),
    );
  const duration = (end - start) / 1000;
  const profileSeconds = (after.time - before.time) / 1000;
  const latencies = b.latencies.sort((x, y) => x - y);
  const fps = b.frames / duration;
  const latencyP95Ms = percentile(latencies, 0.95);
  const entityUpdatesPerSecond = (b.steps * 10) / duration;
  const chunkUpdatesPerSecond = b.steps / duration;
  const full = seconds >= REFERENCE_SECONDS;
  const heaps = b.samples.map((s) => s.heap);
  const half = Math.ceil(heaps.length / 2);
  const heapGrowth = Math.max(...heaps.slice(half)) / Math.max(...heaps.slice(0, half));
  const last = b.samples.at(-1).stats;
  const result = {
    date: new Date().toISOString(),
    mode: full ? 'reference' : 'short',
    build: process.env.VERIMAP_BUILD_ID,
    device: process.env.BENCH_DEVICE ?? 'local desktop',
    host: { cpu: cpus()[0].model, os: [platform(), release()] },
    browser: {
      name: 'Chromium ' + browser.version(),
      attached: Boolean(cdpUrl),
      headless: !cdpUrl,
      args: cdpUrl ? null : chromiumArgs,
      userAgent: screen.userAgent,
      gpu,
    },
    viewport: { width: screen.width, height: screen.height },
    devicePixelRatio: screen.devicePixelRatio,
    scene:
      'demo seed 1, 1x, 1000 renderer entities, live scene plus one synthetic chunk, horizontal drag',
    settings: {
      seconds,
      input,
      dragAmplitudePx: 25,
      dragPeriodMs: Math.round(1000 * Math.PI),
      syntheticPeriodMs: 200,
      entityUpdatesPerPeriod: 10,
      chunkUpdatesPerPeriod: 1,
      sampleIntervalMs: SAMPLE_MS,
      heapSource: 'CDP Runtime.getHeapUsage usedSize after HeapProfiler.collectGarbage',
    },
    duration,
    retainedEntities: b.retained,
    fps,
    entityUpdatesPerSecond,
    chunkUpdatesPerSecond,
    latencyP95Ms,
    latencyP50Ms: percentile(latencies, 0.5),
    latencyMaxMs: latencies.at(-1),
    visibleBatches: latencies.length,
    acceptedBatches: b.batches,
    queues: {
      inputPeak: last.queue_input_peak,
      inputLimit: last.queue_input_limit,
      normalizedPeak: last.queue_normalized_peak,
      normalizedLimit: last.queue_normalized_limit,
      dropped: last.queue_dropped,
      backpressure: last.queue_backpressure,
    },
    memory: {
      heapFirst: heaps[0],
      heapLast: heaps.at(-1),
      heapMin: Math.min(...heaps),
      heapMax: Math.max(...heaps),
      heapSecondHalfMaxOverFirstHalfMax: heapGrowth,
      wasmFirst: b.samples[0].wasmBytes,
      wasmLast: b.samples.at(-1).wasmBytes,
    },
    // Each verdict compares with CLAUDE.md §11. null: not established here.
    targets: {
      referenceLoad: {
        target: LOAD,
        met:
          b.retained >= LOAD.entities &&
          entityUpdatesPerSecond >= LOAD.entityUpdatesPerSecond * 0.95 &&
          chunkUpdatesPerSecond >= LOAD.chunkUpdatesPerSecond * 0.95,
      },
      fps: { target: TARGETS.fps, met: fps >= TARGETS.fps },
      latencyP95Ms: { target: TARGETS.latencyP95Ms, met: latencyP95Ms < TARGETS.latencyP95Ms },
      boundedQueues: { met: last.queue_dropped === 0 },
      heapNotGrowing: {
        target: HEAP_GROWTH_LIMIT,
        met: full ? heapGrowth <= HEAP_GROWTH_LIMIT : null,
      },
    },
    profile10x: {
      seconds: profileSeconds,
      ticksPerSecond: (after.ticks - before.ticks) / profileSeconds,
      detailsPerSecond: (after.details - before.details) / profileSeconds,
    },
    samples: b.samples,
  };
  await mkdir(outDir, { recursive: true });
  const slug = result.device.toLowerCase().replace(/[^a-z0-9]+/g, '-');
  const path = `${outDir}/${result.date.slice(0, 10)}-${slug}-${result.mode}.json`;
  await writeFile(path, JSON.stringify(result, null, 2) + '\n');
  const { samples, ...summary } = result;
  console.log(path, JSON.stringify({ ...summary, samples: samples.length }, null, 2));
} finally {
  // Close only the tab on an attached browser; it belongs to the user.
  if (cdpUrl) await page?.close();
  await browser?.close();
  await server.close();
}
