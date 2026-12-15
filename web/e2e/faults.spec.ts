import { expect, test } from '@playwright/test';
import { openReady, shownTick, watch } from './support.ts';

test('sensor controls survive recovery as recorded effects and drain held reports', async ({
  page,
}) => {
  test.setTimeout(120_000);
  const { external, errors } = await watch(page);
  await openReady(page);
  const panel = page.getByText('Inject sensor faults', { exact: true });
  const camera = page.getByLabel('Camera fix fault');
  const pose = page.getByLabel('Platform pose fault');
  const counts = page.getByTestId('fault-counts');
  const step = page.getByRole('button', { name: 'Step', exact: true });
  await panel.click();
  await camera.selectOption('burst');
  await expect(pose).toHaveValue('off');
  await pose.selectOption('burst');
  for (let tick = 1; tick <= 19; tick++) {
    await step.click();
    await expect.poll(() => shownTick(page)).toBe(tick);
  }
  await expect(counts).toHaveText(/Affected since start: [1-9]\d* camera fixes, [1-9]\d* poses/);
  const before = await counts.innerText();
  await expect(page.getByTestId('ingest-stats')).toContainText('0 accepted');
  await page.reload();
  await expect(page.getByTestId('core-status')).toHaveText('Ready', { timeout: 20_000 });
  await panel.click();
  await expect(camera).toHaveValue('off');
  await expect(pose).toHaveValue('off');
  await expect(counts).toHaveText(before);
  await expect(page.getByRole('button', { name: 'Export live session' })).toBeDisabled();
  await step.click();
  await expect.poll(() => shownTick(page)).toBe(20);
  await expect(counts).toHaveText(before);
  const queues = page.getByTestId('queue-stats');
  await expect(queues).toHaveAttribute('data-input-peak', '16');
  await expect(queues).toHaveAttribute('data-normalized-peak', '4');
  await expect(queues).toHaveAttribute('data-dropped', /^[1-9]\d*$/);
  await expect(queues).toHaveAttribute('data-backpressure', /^[1-9]\d*$/);
  await expect(page.getByTestId('ingest-stats')).toHaveText(
    /\b[1-9]\d* accepted.*\b[1-9]\d* poses/,
  );
  expect(external).toEqual([]);
  expect(errors).toEqual([]);
});
