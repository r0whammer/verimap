import { expect, test } from '@playwright/test';
import { PROTOCOL_VERSION } from '../src/generated/protocol.ts';
import { watch } from './support.ts';

test('core handshake reports the synthetic site', async ({ page }) => {
  const seen = await watch(page);
  await page.goto('/');
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  const v = `${PROTOCOL_VERSION.major}.${PROTOCOL_VERSION.minor}`;
  await expect(page.getByTestId('protocol')).toHaveText(`UI ${v} · core ${v}`);
  await expect(page.getByTestId('site-name')).toHaveText('Synthetic Site Alpha');
  await expect(page.getByRole('region', { name: 'Site' })).toContainText(
    '200 m east × 200 m north',
  );
  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

test('switches between 3D and 2D and back', async ({ page }) => {
  const seen = await watch(page);
  await page.goto('/');
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  const view = page.getByTestId('view-mode');
  const button = (name: string) => page.getByRole('button', { name, exact: true });
  await expect(view).toHaveText('3D');
  await expect(button('3D')).toHaveAttribute('aria-pressed', 'true');

  await button('2D').click();
  await expect(view).toHaveText('2D');
  await expect(button('2D')).toHaveAttribute('aria-pressed', 'true');
  await expect(button('North up')).toBeDisabled();

  // Keyboard equivalent.
  await page.keyboard.press('3');
  await expect(view).toHaveText('3D');
  await expect(button('North up')).toBeEnabled();
  await button('North up').click();
  await button('Home').click();

  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

interface Button {
  getBoundingClientRect(): { width: number; height: number };
}

test('controls meet the 44 px touch target', async ({ page }) => {
  await page.goto('/');
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  for (const button of await page.getByRole('button').all()) {
    if (!(await button.isVisible())) continue;
    // Read CSS dimensions directly. Firefox rounds the corner coordinates
    // Playwright uses for boundingBox(), losing precision on subtraction.
    const { width, height } = await button.evaluate((element: Button) => {
      const rect = element.getBoundingClientRect();
      return { width: rect.width, height: rect.height };
    });
    const label = await button.innerText();
    expect(width, label).toBeGreaterThanOrEqual(44);
    expect(height, label).toBeGreaterThanOrEqual(44);
  }
});

test('narrow screens show details as a collapsible bottom sheet', async ({ page }, info) => {
  test.skip(info.project.name !== 'mobile-chromium', 'layout for narrow screens');
  await page.goto('/');
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  const panel = page.getByRole('complementary', { name: 'Scene details' });
  const viewport = page.viewportSize();
  const box = await panel.boundingBox();
  expect(viewport).not.toBeNull();
  // The sheet sits at the bottom and leaves most of the screen to the map.
  expect((box?.y ?? 0) + (box?.height ?? 0)).toBeCloseTo(viewport?.height ?? 0, 0);
  expect(box?.height ?? Infinity).toBeLessThanOrEqual((viewport?.height ?? 0) * 0.46);

  const toggle = page.getByRole('button', { name: 'Hide details' });
  await toggle.tap();
  await expect(page.getByRole('button', { name: 'Show details' })).toHaveAttribute(
    'aria-expanded',
    'false',
  );
  await expect(page.getByTestId('site-name')).toBeHidden();
});

test('live depth preview respects device and sparse budgets', async ({ page }) => {
  const seen = await watch(page);
  await page.goto('/');
  await expect(page.getByTestId('core-status')).toHaveText('Ready');
  const preview = page.getByRole('combobox', { name: 'Depth preview' });
  await expect(preview).toHaveValue('0');
  await preview.selectOption({ index: 2 });
  const cap = await page.evaluate(() =>
    matchMedia('(pointer: coarse), (max-width: 760px)').matches ? 160 : 484,
  );
  await page.getByRole('button', { name: 'Play', exact: true }).click();
  const count = page.getByTestId('depth-count');
  await expect(count).toHaveText(`${cap} of 484 points shown · limit ${cap}`);
  await page.getByRole('button', { name: 'Pause', exact: true }).click();
  await preview.selectOption('64');
  await expect(count).toHaveText('64 of 484 points shown · limit 64');
  await preview.selectOption('0');
  await expect(count).toHaveCount(0);
  expect(seen.errors).toEqual([]);
});
