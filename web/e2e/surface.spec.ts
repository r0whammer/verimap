import { test, expect } from '@playwright/test';
import type { CoreEvent } from '../src/generated/protocol.ts';
import { openReady, watch } from './support.ts';

test('a moving session draws a chunk across morphs and restart', async ({ page }) => {
  const seen = await watch(page);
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
    const gl = WebGL2RenderingContext.prototype;
    // Rebind the original method to each rendering context below.
    // eslint-disable-next-line @typescript-eslint/unbound-method
    const draw = gl.drawElements;
    gl.drawElements = function (mode, count, type, offset) {
      if (counts.has(count) && this.canvas instanceof HTMLCanvasElement)
        this.canvas.dataset['surface'] = 'drawn';
      draw.call(this, mode, count, type, offset);
    };
  });
  await openReady(page);
  test.setTimeout(90000);
  for (let i = 0; i < 10; i++)
    await page.getByRole('button', { name: 'Step', exact: true }).click();
  const canvas = page.locator('.map canvas');
  const drawn = async () => {
    await expect(canvas).toHaveAttribute('data-surface', 'drawn');
  };
  await drawn();
  await expect(page.getByRole('region', { name: 'Legend' })).toContainText('observed empty');
  for (const mode of ['2D', '3D']) {
    await canvas.evaluate((el) => {
      el.removeAttribute('data-surface');
    });
    await page.getByRole('button', { name: mode, exact: true }).click();
    await expect(page.getByTestId('view-mode')).toHaveText(mode);
    await drawn();
  }
  await canvas.dispatchEvent('webglcontextlost');
  await page.getByRole('button', { name: 'Restart map' }).click();
  await expect(page.getByRole('alert', { name: 'Renderer problems' })).toHaveCount(0);
  await drawn();
  expect(seen.errors).toEqual([]);
});
