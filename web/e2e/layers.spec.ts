import { expect, test } from '@playwright/test';
import { openReady, watch } from './support.ts';

test('debug truth is opt-in and leaves the scene unchanged', async ({ page }) => {
  const audit = await watch(page);
  await openReady(page);
  const toggle = page.getByRole('checkbox', { name: 'Debug truth' });
  await expect(toggle).not.toBeChecked();
  const compute = page.getByRole('button', { name: 'Compute state hash' });
  const hash = page.getByTestId('state-hash');
  await compute.click();
  const before = await hash.innerText();
  await toggle.check();
  await expect(page.locator('.map')).toHaveAttribute('data-debug', 'active');
  await compute.click();
  await expect(hash).toHaveText(before);
  await toggle.uncheck();
  await expect(page.locator('.map')).not.toHaveAttribute('data-debug', 'active');
  await compute.click();
  await expect(hash).toHaveText(before);
  expect(audit.errors).toEqual([]);
});

test('layers and filters survive mode changes and show live adapter health', async ({
  page,
}, info) => {
  test.setTimeout(90000);
  const audit = await watch(page);
  await openReady(page);
  const box = (name: string) => page.getByRole('checkbox', { name });
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  const pose = page.getByTestId('pose-health');
  await expect(pose).toHaveText('healthy');
  for (let i = 0; i < 5; i++) await button('Step').click();
  await expect(pose).toHaveText('degraded');
  await button('Step').click();
  await expect(pose).toHaveText('healthy');
  await button('Play').click();
  const tracks = page.getByRole('list', { name: 'Tracks' });
  await expect(tracks).toBeVisible({ timeout: 15000 });
  await button('Pause').click();
  const trackClass = page.getByLabel('Track class');
  await trackClass.selectOption('building');
  await expect(tracks).toHaveCount(0);
  await trackClass.selectOption('all');
  await expect(tracks).toBeVisible();
  const confidence = page.getByRole('slider', { name: /Minimum confidence/ });
  await confidence.press('End');
  await expect(tracks).toHaveCount(0);
  await trackClass.selectOption('vehicle');
  const names = [
    'Reference ground',
    'Reconstructed surface',
    'Entity tracks',
    'Operator annotations',
    'Debug truth',
  ];
  for (const name of names) {
    if (info.project.name === 'mobile-chromium') await box(name).tap();
    else await box(name).click();
  }
  for (const mode of ['2D', '3D']) {
    await button(mode).click();
    await expect(page.getByTestId('view-mode')).toHaveText(mode, { timeout: 15000 });
    for (const name of names)
      await expect(box(name)).toBeChecked({ checked: name === 'Debug truth' });
    await expect(trackClass).toHaveValue('vehicle');
    await expect(confidence).toHaveValue('100');
    await expect(page.locator('.map')).toHaveAttribute('data-debug', 'active');
  }
  await confidence.press('Home');
  await trackClass.selectOption('all');
  await expect(tracks).toHaveCount(0);
  await box('Entity tracks').check();
  await expect(tracks).toBeVisible();
  expect(audit.errors).toEqual([]);
});
