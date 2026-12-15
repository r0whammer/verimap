import { test, expect } from '@playwright/test';
import { openReady, pressMap, watch } from './support.ts';

test('confirm, revise, recover and remove an operator patch', async ({ page }, info) => {
  const seen = await watch(page);
  await openReady(page);
  const click = async (name: string) => page.getByRole('button', { name, exact: true }).click();
  await click('Correct surface');
  await click('Cancel');
  await expect(page.getByRole('list', { name: 'Annotations' })).toHaveCount(0);
  await click('Correct surface');
  await pressMap(page, info, 20, 0);
  const height = page.getByLabel('Height above anchor (m)');
  await height.fill('1.5');
  await click('Confirm');
  await expect(page.getByText('Operator correction', { exact: true })).toBeVisible();
  await click('Edit correction');
  await height.fill('2.25');
  await click('Confirm');
  await expect(page.getByTestId('selection-title')).toContainText('2250 mm');
  await click('Step');
  await page.reload();
  await expect(page.getByTestId('core-status')).toHaveText('Ready');
  await page.getByRole('button', { name: /Correction · 2250 mm/ }).click();
  await click('Delete');
  await expect(page.getByRole('list', { name: 'Annotations' })).toHaveCount(0);
  expect(seen.errors).toEqual([]);
});
