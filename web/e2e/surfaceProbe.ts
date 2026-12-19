import type { Page } from '@playwright/test';
import type { CoreEvent } from '../src/generated/protocol.ts';

export async function watchSurface(page: Page) {
  await page.addInitScript(() => {
    // Match GPU draws to real camera chunks. Each cell contributes one
    // quad, with three extra quads for each hollow observed-empty cell.
    const counts = new Set<number>();
    const dbg: unknown[] = [];
    (window as unknown as { __dbg: unknown }).__dbg = { dbg, counts };
    const ids = new WeakMap<object, number>();
    let all: number[] = [];
    window.Worker = class extends Worker {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        this.addEventListener('message', (e: MessageEvent<CoreEvent>) => {
          if (e.data.type !== 'scene') return;
          dbg.push(['scene', performance.now(), e.data.update.chunks.length]);
          for (const { cells } of e.data.update.chunks) {
            const empty = cells.filter((c) => c.known && c.occupancy_bp === 0).length;
            counts.add((cells.length + 3 * empty) * 6);
          }
        });
      }
    };
    // Keep duplicate sizes: separate chunks can have equally many empty cells.
    const frame: number[] = [];
    const prof: Record<string, number> = {};
    (window as any).__prof = prof;
    for (const proto of [WebGL2RenderingContext.prototype, HTMLCanvasElement.prototype]) {
      for (const k of Object.getOwnPropertyNames(proto)) {
        if (k === 'drawElements' || k === 'canvas') continue;
        const d = Object.getOwnPropertyDescriptor(proto, k);
        if (!d || typeof d.value !== 'function') continue;
        const f = d.value;
        (proto as any)[k] = function (...a: unknown[]) { const t = performance.now(); try { return f.apply(this, a); } finally { prof[k] = (prof[k] ?? 0) + performance.now() - t; } };
      }
    }
    new PerformanceObserver((l) => { for (const e of l.getEntries()) dbg.push(['long', e.startTime, e.duration]); }).observe({ type: 'longtask' });
    const gl = WebGL2RenderingContext.prototype;
    // Rebind the original method to each rendering context below.
    // eslint-disable-next-line @typescript-eslint/unbound-method
    const draw = gl.drawElements;
    gl.drawElements = function (mode, count, type, offset) {
      draw.call(this, mode, count, type, offset);
      const canvas = this.canvas;
      if (!ids.has(canvas)) ids.set(canvas, ids.size ?? Math.random());
      if (all.length === 0) queueMicrotask(() => { dbg.push(['f', performance.now(), (canvas as HTMLCanvasElement).isConnected, (canvas as HTMLCanvasElement).width, all]); all = []; if (dbg.length > 400) dbg.splice(0, 100); });
      all.push(count);
      if (!counts.has(count) || !(canvas instanceof HTMLCanvasElement)) return;
      // Cesium submits the frame synchronously. Publish only complete draw lists.
      if (frame.length === 0) {
        queueMicrotask(() => {
          canvas.dataset['surface'] = frame.sort((a, b) => a - b).join(',');
          frame.length = 0;
        });
      }
      frame.push(count);
    };
  });
}
