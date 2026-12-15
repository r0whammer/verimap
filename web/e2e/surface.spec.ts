import { test, expect } from '@playwright/test';
import { watchSurface } from './surfaceProbe.ts';
import { openReady, watch } from './support.ts';

test('a moving session draws a chunk across morphs and restart', async ({ page }) => {
  const seen = await watch(page);
  await watchSurface(page);
  await openReady(page);
  test.setTimeout(90000);
  for (let i = 0; i < 10; i++)
    await page.getByRole('button', { name: 'Step', exact: true }).click();
  const canvas = page.locator('.map canvas');
  const drawn = async () => {
    await expect(canvas).toHaveAttribute('data-surface', /[0-9]+/);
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
