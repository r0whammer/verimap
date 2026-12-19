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
  await page.evaluate(() => { const p = (window as any).__prof; for (const k in p) delete p[k]; });
  await canvas.dispatchEvent('webglcontextlost');
  await page.getByRole('button', { name: 'Restart map' }).click();
  await expect(page.getByRole('alert', { name: 'Renderer problems' })).toHaveCount(0);
  await page.evaluate(() => { (window as any).__dbg.dbg.push(['restart-done', performance.now()]); });
  const t0 = Date.now();
  try { await drawn(); console.log('OK', Date.now() - t0, JSON.stringify(await page.evaluate(() => Object.entries((window as any).__prof).filter(([, v]) => (v as number) > 50).map(([k, v]) => [k, Math.round(v as number)])))); } catch (e) {
    console.log('PROF', JSON.stringify(await page.evaluate(() => Object.entries((window as any).__prof).filter(([, v]) => (v as number) > 50).map(([k, v]) => [k, Math.round(v as number)]))));
    console.log('DBG', JSON.stringify(await page.evaluate(() => { const d = (window as any).__dbg; return { counts: [...d.counts], dbg: d.dbg.filter((x: any) => x[0] !== 'f' || x[1] > 0).slice(-25), canvases: document.querySelectorAll('canvas').length }; })));
    throw e;
  }
  expect(seen.errors).toEqual([]);
});
