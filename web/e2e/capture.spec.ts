import { fileURLToPath } from 'node:url';
import { expect, test } from '@playwright/test';
import { openReady, shownTick } from './support.ts';

test.setTimeout(90_000);

test('phone-v1 replay is local, read-only and leaves the saved demo intact', async ({ page }) => {
  await openReady(page);
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await button('Step').click();
  await expect.poll(() => shownTick(page)).toBe(1);
  const input = page.getByLabel('Open phone capture');
  const bad = (buffer: Buffer) =>
    input.setInputFiles({ name: 'bad.json', mimeType: 'application/json', buffer });
  await bad(Buffer.from('{'));
  await expect(page.locator('.notice')).toContainText('(rejected)');
  await bad(Buffer.alloc(4 * 1024 * 1024 + 1));
  await expect(page.locator('.notice')).toContainText('(request too large)');
  const fixture = fileURLToPath(new URL('../../fixtures/replay/phone-v1.json', import.meta.url));
  await input.setInputFiles(fixture);
  const banner = page.getByTestId('capture-banner');
  await expect(banner).toContainText('no surveyed or GPS alignment');
  await expect(banner).toContainText('3 observed cells');
  await expect(page.getByTestId('journal')).toContainText('in memory only');
  await button('Compute state hash').click();
  await expect(page.getByTestId('state-hash')).toHaveText('ce8301a71f179380');
  await page.getByRole('slider', { name: 'Scene time' }).press('Home');
  await expect(banner).toContainText('0 observed cells');
  await button('Step').click();
  await expect(banner).toContainText('1 observed cell');
  await button('Play').click();
  await expect.poll(() => shownTick(page)).toBe(4);
  await expect(banner).toContainText('3 observed cells');
  await button('Back to demo session').click();
  await expect(banner).toHaveCount(0);
  expect(await shownTick(page)).toBe(1);
  await input.setInputFiles(fixture);
  await expect(banner).toBeVisible();
  await page.reload();
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  await expect(banner).toHaveCount(0);
  expect(await shownTick(page)).toBe(1);
});
