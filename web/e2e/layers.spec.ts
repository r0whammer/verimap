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
