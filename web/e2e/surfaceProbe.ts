import type { Page } from '@playwright/test';
import type { CoreEvent } from '../src/generated/protocol.ts';

export async function watchSurface(page: Page) {
  await page.addInitScript(() => {
    // Match GPU draws to real camera chunks. Each cell contributes one
    // quad, with three extra quads for each hollow observed-empty cell.
    const counts = new Set<number>();
    window.Worker = class extends Worker {
      constructor(url: string | URL, options?: WorkerOptions) {
        super(url, options);
        this.addEventListener('message', (e: MessageEvent<CoreEvent>) => {
          if (e.data.type !== 'scene') return;
          for (const { cells } of e.data.update.chunks) {
            const empty = cells.filter((c) => c.known && c.occupancy_bp === 0).length;
            counts.add((cells.length + 3 * empty) * 6);
          }
        });
      }
    };
    // Keep duplicate sizes: separate chunks can have equally many empty cells.
    const frame: number[] = [];
    const gl = WebGL2RenderingContext.prototype;
    // Rebind the original method to each rendering context below.
    // eslint-disable-next-line @typescript-eslint/unbound-method
    const draw = gl.drawElements;
    gl.drawElements = function (mode, count, type, offset) {
      draw.call(this, mode, count, type, offset);
      const canvas = this.canvas;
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
