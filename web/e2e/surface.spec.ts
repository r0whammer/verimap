import { test, expect } from '@playwright/test';
import { watchSurface } from './surfaceProbe.ts';
import { openReady, watch } from './support.ts';

// Every wait below follows heavy work in Chromium's SwiftShader GPU process:
// a morph, or a restart that creates a new WebGL context and compiles every
// shader again. The page blocks on the first synchronous GPU call (getContext,
// shader link status, even toDataURL on a 1×1 canvas) until that process has
// drained the old map's frames. Unloaded, a restart draws within about 1.5 s.
// Under parallel CPU load it took 5-24 s, and every run did draw eventually,
// so the default 5 s expect timeout measured machine load, not a missing frame.
const RENDER_MS = 30_000;

test('a moving session draws a chunk across morphs and restart', async ({ page }) => {
  const seen = await watch(page);
  await watchSurface(page);
  await openReady(page);
  test.setTimeout(150_000);
  for (let i = 0; i < 10; i++)
    await page.getByRole('button', { name: 'Step', exact: true }).click();
  const canvas = page.locator('.map canvas');
  const drawn = async () => {
    await expect(canvas).toHaveAttribute('data-surface', /[0-9]+/, { timeout: RENDER_MS });
  };
  await drawn();
  await expect(page.getByRole('region', { name: 'Legend' })).toContainText('observed empty');
  for (const mode of ['2D', '3D']) {
    await canvas.evaluate((el) => {
      el.removeAttribute('data-surface');
    });
    await page.getByRole('button', { name: mode, exact: true }).click();
    await expect(page.getByTestId('view-mode')).toHaveText(mode, { timeout: RENDER_MS });
    await drawn();
  }
  await canvas.dispatchEvent('webglcontextlost');
  await page.getByRole('button', { name: 'Restart map' }).click();
  await expect(page.getByRole('alert', { name: 'Renderer problems' })).toHaveCount(0);
  await drawn();
  expect(seen.errors).toEqual([]);
});
