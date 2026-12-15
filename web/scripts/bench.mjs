/* global window, Worker */
import { chromium } from '@playwright/test';
import { preview } from 'vite';
import { cpus, platform, release } from 'node:os';
import { mkdir, writeFile } from 'node:fs/promises';

const seconds = Number(process.env.BENCH_SECONDS ?? 600);
if (!Number.isSafeInteger(seconds) || seconds < 5) throw new Error('Invalid BENCH_SECONDS');
const server = await preview({
  build: { outDir: 'node_modules/.bench' },
  preview: { port: 4190, strictPort: true },
});
let browser;
try {
  browser = await chromium.launch({
    args: ['--enable-precise-memory-info', '--enable-unsafe-swiftshader'],
  });
  const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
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
  await page.goto('http://127.0.0.1:4190');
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
    const ext = gl.getExtension('WEBGL_debug_renderer_info');
    return ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : null;
  });
  const cdp = await page.context().newCDPSession(page);
  const start = await page.evaluate(() => {
    window.bench.active = true;
    return performance.now();
  });
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  let sampleAt = 0;
  for (let t = 0; t < seconds * 1000;) {
    await page.mouse.move(box.x + box.width / 2 + 25 * Math.sin(t / 500), box.y + box.height / 2);
    if (t >= sampleAt) {
      await cdp.send('HeapProfiler.collectGarbage');
      await page.evaluate(() => {
        const b = window.bench;
        b.samples.push({
          time: performance.now(),
          heap: performance.memory?.usedJSHeapSize ?? null,
          tick: b.ticks,
          wasmBytes: b.wasmBytes,
          stats: b.stats,
        });
      });
      sampleAt += 30000;
    }
    await page.waitForTimeout(30);
    t = (await page.evaluate(() => performance.now())) - start;
  }
  await page.mouse.up();
  await cdp.send('HeapProfiler.collectGarbage');
  const b = await page.evaluate(() => {
    const b = window.bench;
    b.active = false;
    b.end = performance.now();
    b.samples.push({
      time: b.end,
      heap: performance.memory?.usedJSHeapSize ?? null,
      tick: b.ticks,
      wasmBytes: b.wasmBytes,
      stats: b.stats,
    });
    return b;
  });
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
  const duration = (b.end - start) / 1000;
  const profileSeconds = (after.time - before.time) / 1000;
  const result = {
    date: new Date().toISOString(),
    build: process.env.VERIMAP_BUILD_ID,
    device: process.env.BENCH_DEVICE ?? 'local desktop',
    cpu: cpus()[0].model,
    os: [platform(), release()],
    browser: 'Chromium ' + browser.version(),
    gpu,
    viewport: page.viewportSize(),
    scene:
      'demo seed 1, 1x, horizontal drag, 1000 renderer entities, live scene plus one synthetic chunk',
    duration,
    fps: b.frames / duration,
    entityUpdatesPerSecond: (b.steps * 10) / duration,
    chunkUpdatesPerSecond: b.steps / duration,
    latencyP95Ms: b.latencies.sort((a, b) => a - b)[Math.ceil(0.95 * b.latencies.length) - 1],
    visibleBatches: b.latencies.length,
    acceptedBatches: b.batches,
    profile10x: {
      seconds: profileSeconds,
      ticksPerSecond: (after.ticks - before.ticks) / profileSeconds,
      detailsPerSecond: (after.details - before.details) / profileSeconds,
    },
    samples: b.samples,
  };
  await mkdir('../docs/benchmarks', { recursive: true });
  const path = '../docs/benchmarks/' + Date.now() + '.json';
  await writeFile(path, JSON.stringify(result, null, 2) + '\n');
  console.log(path, { ...result, samples: result.samples.length });
} finally {
  await browser?.close();
  await server.close();
}
