/// <reference lib="dom" />
import { readFileSync } from 'node:fs';
import { expect, test, type Page } from '@playwright/test';
import { openReady, pressMap, shownTick, watch } from './support.ts';
import { watchSurface } from './surfaceProbe.ts';

interface Checkpoint {
  tick: number;
  last_sequence: number;
  state_hash: string;
}

// Native (Rust) state hashes of the same seeded session.
const fixture = JSON.parse(
  readFileSync(new URL('../../fixtures/replay/demo-seed-1.json', import.meta.url), 'utf8'),
) as { seed: number; checkpoints: Checkpoint[] };

const button = (page: Page, name: string) => page.getByRole('button', { name, exact: true });

// Plays until `tick`, then pauses and leaves the speed at 10×. Under
// software rendering, polling latency at 10× has overshot by about 90 ticks;
// tests that need to stop near `tick` pass `precise` to play at 1×.
// The returned tick is read only after playback has settled.
async function playUntil(page: Page, tick: number, precise = false): Promise<number> {
  const speed = page.getByLabel('Playback speed');
  await speed.selectOption(precise ? '1' : '10');
  await button(page, 'Play').click();
  await expect.poll(() => shownTick(page), { timeout: 60_000 }).toBeGreaterThanOrEqual(tick);
  await button(page, 'Pause').click();
  const settled = await settledTick(page);
  expect(settled).toBeGreaterThanOrEqual(tick);
  await speed.selectOption('10');
  return settled;
}

// Pause clears the interval at once. Step enables as soon as `playing` is
// false, which is before a speed-10 advance already in the worker returns.
// Sample the tick only after Step is enabled and the same value has been
// read across two one-second gaps. A late reply changes the tick and the
// wait starts over.
async function settledTick(page: Page): Promise<number> {
  const step = button(page, 'Step');
  await expect(step).toBeEnabled({ timeout: 15_000 });
  let seen = await shownTick(page);
  let matches = 0;
  await expect
    .poll(
      async () => {
        const now = await shownTick(page);
        if ((await step.isEnabled()) && now === seen) matches += 1;
        else {
          seen = now;
          matches = 0;
        }
        return matches >= 3 ? seen : -1;
      },
      { timeout: 20_000, intervals: [1_000] },
    )
    .toBeGreaterThan(-1);
  return seen;
}

// All four demo paths meet at (0, -40 m) on tick 120, where map picks are
// ambiguous. Tests that pick a track stop well before then.
async function expectSeparated(page: Page) {
  expect(await shownTick(page), 'demo paths converge at tick 120').toBeLessThan(90);
}

test('the simulated detector reveals a track that can be selected from the list or the map', async ({
  page,
}, info) => {
  const seen = await watch(page);
  await openReady(page);
  await expect(page.getByRole('list', { name: 'Tracks' })).toHaveCount(0);

  await playUntil(page, 40, true);
  await expectSeparated(page);
  const tracks = page.getByRole('list', { name: 'Tracks' });
  const track = tracks.getByRole('button', { name: /Vehicle trk:2/ });
  await expect(track).toBeVisible();

  await track.click();
  await expect(page.getByTestId('selection-title')).toHaveText('Vehicle trk:2');
  await expect(track).toHaveAttribute('aria-pressed', 'true');
  await expect(page.getByRole('table', { name: /Observation history/ })).toBeVisible();
  await expect(
    page.getByRole('table', { name: /Observation history/ }).getByRole('row'),
  ).not.toHaveCount(1);

  await expect(page.getByRole('cell', { name: 'Unresolved' }).first()).toBeVisible();

  // Picking on the map selects the same track.
  await button(page, 'Center on map').click();
  await page.keyboard.press('Escape');
  await expect(page.getByTestId('selection-title')).toHaveCount(0);
  await pressMap(page, info);
  await expect(page.getByTestId('selection-title')).toHaveText('Vehicle trk:2');

  // The selection survives a 2D/3D switch.
  await button(page, '2D').click();
  await expect(page.getByTestId('view-mode')).toHaveText('2D');
  await expect(page.getByTestId('selection-title')).toHaveText('Vehicle trk:2');

  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

test('markers are placed, renamed, moved, and deleted with explicit confirmation', async ({
  page,
}, info) => {
  const seen = await watch(page);
  await openReady(page);

  await button(page, 'Add marker').click();
  const placement = page.getByRole('region', { name: 'Add marker' });
  await expect(placement).toContainText('tap or click the map');
  await expect(button(page, 'Confirm')).toBeDisabled();
  await pressMap(page, info, 30, 20);
  await expect(placement).toContainText('on the ground plane (height 0 m)');
  await placement.getByLabel('Marker label').fill('Gate A');
  await button(page, 'Confirm').click();
  await expect(placement).toHaveCount(0);

  const markers = page.getByRole('list', { name: 'Annotations' });
  await expect(markers.getByRole('button', { name: /Gate A/ })).toBeVisible();
  const title = page.getByTestId('selection-title');
  await expect(title).toHaveText('Marker “Gate A”');

  await page.getByLabel('Label', { exact: true }).fill('Gate B');
  await button(page, 'Save label').click();
  await expect(title).toHaveText('Marker “Gate B”');
  await expect(markers.getByRole('button', { name: /Gate B/ })).toBeVisible();

  await button(page, 'Undo').click();
  await expect(markers.getByRole('button', { name: /Gate A/ })).toBeVisible();
  await expect(button(page, 'Undo')).toBeDisabled();
  await page.getByLabel('Label', { exact: true }).fill('Gate B');
  await button(page, 'Save label').click();
  await expect(markers.getByRole('button', { name: /Gate B/ })).toBeVisible();

  const position = page.getByRole('region', { name: 'Selected' }).getByText(/ E, .* N$/);
  const before = await position.innerText();
  await button(page, 'Move').click();
  await expect(page.getByRole('region', { name: 'Move “Gate B”' })).toBeVisible();
  // Cancel leaves the marker where it was.
  await button(page, 'Cancel').click();
  await expect(position).toHaveText(before);
  await button(page, 'Move').click();
  await pressMap(page, info, -40, -30);
  await button(page, 'Confirm').click();
  await expect(position).not.toHaveText(before);

  await button(page, 'Delete').click();
  await expect(markers).toHaveCount(0);
  await expect(page.getByText('No markers.', { exact: false })).toBeVisible();
  await button(page, 'Undo delete as copy').click();
  await expect(markers.getByRole('button', { name: /Gate B/ })).toBeVisible();
  await expect(position).not.toHaveText(before);

  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

interface Sized {
  getBoundingClientRect(): { height: number };
}

for (const kind of ['line', 'polygon']) {
  test(kind + ' drafts, vertex edits, cancellation and deletion', async ({ page }, info) => {
    test.slow(); // Two draft cycles with software rendering; WebKit nears 30 s.
    const seen = await watch(page);
    await openReady(page);
    const draw = button(page, 'Draw ' + kind);
    const confirm = button(page, 'Confirm');
    const cancel = button(page, 'Cancel');
    const title = page.getByTestId('selection-title');
    const vertex = page.getByLabel('Vertex', { exact: true });
    await draw.click();
    await pressMap(page, info, -40, -25);
    await expect(confirm).toBeDisabled();
    await cancel.click();
    await expect(title).toHaveCount(0);
    await draw.click();
    await expect(page.locator('.placement')).toContainText('Ground plane (height 0 m)');
    await page.getByText('Enter ground-plane coordinates').click();
    const controls = page.locator('.placement').locator('button, select, input, summary');
    for (const control of await controls.all()) {
      // Read CSS pixels directly, as in the smoke test's touch-target check.
      const height = await control.evaluate((el: Sized) => el.getBoundingClientRect().height);
      const name = (await control.getAttribute('aria-label')) ?? (await control.innerText());
      expect(height, name).toBeGreaterThanOrEqual(44);
    }
    await page.getByText('Enter ground-plane coordinates').click();
    await pressMap(page, info, -40, -25);
    await pressMap(page, info, 40, -25);
    if (kind === 'polygon') {
      await expect(confirm).toBeDisabled();
      // Keyboard entry: the bar can cover the centre of a phone's map.
      await page.getByText('Enter ground-plane coordinates').click();
      await page.getByLabel('East in metres').fill('0');
      await page.getByLabel('North in metres').fill('40');
      await button(page, 'Set vertex').click();
    }
    await page.getByLabel('Path label').fill('West');
    await confirm.click();
    await expect(title).toContainText('West');
    const first = page.getByRole('region', { name: 'Selected' }).getByText(/ E, .* N$/);
    const before = await first.innerText();
    await button(page, 'Edit vertices').click();
    await vertex.selectOption('1');
    await button(page, 'Remove vertex').click();
    await expect(confirm).toBeDisabled();
    await cancel.click();
    await expect(first).toHaveText(before);
    await button(page, 'Edit vertices').click();
    if (kind === 'line') {
      await page.getByText('Enter ground-plane coordinates').click();
      await page.getByLabel('East in metres').fill('-8');
      await page.getByLabel('North in metres').fill('2');
      await button(page, 'Set vertex').click();
    } else await pressMap(page, info, -55, -30);
    await confirm.click();
    await expect(first).not.toHaveText(before);
    await button(page, 'Delete').click();
    await expect(title).toContainText('was removed');
    await expect(page.getByRole('button', { name: /West/ })).toHaveCount(0);
    expect(seen.errors).toEqual([]);
  });
}

test('Restart map restores tracks, markers and surface chunks after WebGL context loss', async ({
  page,
}, info) => {
  test.slow(); // Two Cesium startups with software rendering.
  const seen = await watch(page);
  await watchSurface(page);
  await openReady(page);
  await playUntil(page, 40, true);
  await expectSeparated(page);
  const track = page.getByRole('button', { name: /Vehicle trk:2/ });
  await expect(track).toBeVisible();
  await button(page, 'Add marker').click();
  await pressMap(page, info, 30, 20);
  await page.getByLabel('Marker label').fill('Gate A');
  await button(page, 'Confirm').click();
  const title = page.getByTestId('selection-title');
  await expect(title).toHaveText('Marker “Gate A”');
  const hash = page.getByTestId('state-hash');
  await button(page, 'Compute state hash').click();
  await expect(hash).toHaveText(/^[0-9a-f]{16}$/);
  const before = await hash.innerText();

  const canvas = page.locator('.map canvas');
  await expect(canvas).toHaveAttribute('data-surface', /[0-9]+/);
  const chunks = await canvas.evaluate((element) => {
    if (!(element instanceof HTMLCanvasElement)) throw new Error('map is not a canvas');
    const draws = element.dataset['surface'];
    if (!draws) throw new Error('No surface chunks drawn before context loss');
    delete element.dataset['surface'];
    const loss = element.getContext('webgl2')?.getExtension('WEBGL_lose_context');
    if (!loss) throw new Error('WEBGL_lose_context unavailable');
    loss.loseContext();
    return draws;
  });
  const problems = page.getByRole('alert', { name: 'Renderer problems' });
  await expect(problems).toContainText('WebGL context was lost');
  await button(page, 'Restart map').click();
  await expect(problems).toHaveCount(0);
  await expect
    .poll(() =>
      canvas.evaluate((el) => {
        if (!(el instanceof HTMLCanvasElement)) throw new Error('map is not a canvas');
        return el.getContext('webgl2')?.isContextLost();
      }),
    )
    .toBe(false);

  await expect(canvas).toHaveAttribute('data-surface', chunks);

  // Lists alone would still work even if the new renderer started empty.
  for (const [item, expected] of [
    [track, 'Vehicle trk:2'],
    [page.getByRole('button', { name: /Gate A/ }), 'Marker “Gate A”'],
  ] as const) {
    await item.click();
    await button(page, 'Center on map').click();
    await page.keyboard.press('Escape');
    await expect(title).toHaveCount(0);
    await pressMap(page, info);
    await expect(title).toHaveText(expected);
  }
  await button(page, 'Compute state hash').click();
  await expect(hash).toHaveText(before);
  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

test('review replays the journal read-only and matches the native state hash', async ({ page }) => {
  const seen = await watch(page);
  const checkpoint = fixture.checkpoints.find((c) => c.tick === 300);
  expect(checkpoint).toBeDefined();
  await openReady(page);
  await playUntil(page, 320);

  const hash = page.getByTestId('state-hash');
  await button(page, 'Compute state hash').click();
  await expect(hash).toHaveText(/^[0-9a-f]{16}$/);
  const liveHash = await hash.innerText();
  const liveTick = await shownTick(page);

  await page.getByLabel('Scene time').fill('300');
  await expect(page.getByTestId('timeline-mode')).toHaveText('Reviewing history');
  await expect.poll(() => shownTick(page)).toBe(300);
  await button(page, 'Compute state hash').click();
  await expect(hash).toHaveText(checkpoint?.state_hash ?? '');
  await expect(
    page.getByText(`at tick 300, event ${String(checkpoint?.last_sequence)}`),
  ).toBeVisible();
  await expect(button(page, 'Add marker')).toBeDisabled();

  // Playing through history stops at the end of the journal.
  await button(page, 'Play').click();
  await expect.poll(() => shownTick(page)).toBe(liveTick);
  await expect(button(page, 'Play')).toBeDisabled();

  await button(page, 'Return to live').click();
  await expect(button(page, 'Return to live')).toHaveCount(0);
  await expect(page.getByTestId('timeline-mode')).toHaveText('Live');
  await button(page, 'Compute state hash').click();
  await expect(page.getByText(`at tick ${String(liveTick)}`)).toBeVisible();
  await expect(hash).toHaveText(liveHash);

  expect(seen.external).toEqual([]);
  expect(seen.errors).toEqual([]);
});

test('session file restores both replay sources and rejects an interrupted transfer', async ({
  page,
}) => {
  test.setTimeout(90_000);
  const seen = await watch(page);
  await openReady(page);
  // Settled tick, captured after the in-flight speed-10 advance has landed.
  const tick = await playUntil(page, 40);
  expect(await shownTick(page), 'tick moved after settle').toBe(tick);
  const hash = page.getByTestId('state-hash');
  await button(page, 'Compute state hash').click();
  const original = await hash.innerText();
  await expect(page.getByTestId('export-capacity')).toContainText(
    'of 4096 tracks and markers, including deleted',
  );
  const download = page.waitForEvent('download');
  await button(page, 'Export live session').click();
  const bytes = readFileSync(await (await download).path());
  await page.reload();
  await expect(page.getByTestId('core-status')).toHaveText('Ready');
  const load = async (buffer: Buffer) =>
    page
      .getByLabel('Import session')
      .setInputFiles({ name: 'demo.verimap', mimeType: 'application/octet-stream', buffer });
  for (const mode of ['events', 'observations']) {
    // After reload the clock is 0, which is already ≠ the exported tick — wait
    // for this Step so import cannot race an in-flight advance.
    const before = await shownTick(page);
    await button(page, 'Step').click();
    await expect.poll(() => shownTick(page)).not.toBe(before);
    await page.getByLabel('Replay source').selectOption(mode);
    await load(bytes);
    // setInputFiles returns before onChange finishes the worker import.
    await expect.poll(() => shownTick(page), { timeout: 30_000 }).toBe(tick);
    await expect(hash).toHaveCount(0);
    await button(page, 'Compute state hash').click();
    await expect(hash).toHaveText(original);
  }
  await load(bytes.subarray(0, bytes.length - 1));
  await expect(page.getByText(/integrity check failed/)).toBeVisible({ timeout: 30_000 });
  await expect.poll(() => shownTick(page), { timeout: 30_000 }).toBe(tick);
  await button(page, 'Compute state hash').click();
  await expect(hash).toHaveText(original);
  expect(seen.errors).toEqual([]);
  expect(seen.external).toEqual([]);
});
