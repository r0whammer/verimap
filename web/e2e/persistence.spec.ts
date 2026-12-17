/// <reference lib="dom" />
import { expect, test, type Page } from '@playwright/test';
import { PROTOCOL_VERSION, type CoreEvent } from '../src/generated/protocol.ts';
import { openReady, pressMap, shownTick } from './support.ts';

test.setTimeout(90_000);

async function reload(page: Page, status = 'Ready') {
  await page.reload();
  await expect(page.getByTestId('core-status')).toHaveText(status, { timeout: 20_000 });
}

async function step(page: Page, tick: number) {
  await page.getByRole('button', { name: 'Step', exact: true }).click();
  await expect.poll(() => shownTick(page)).toBe(tick);
}

test('reload restores annotations and the live clock, then continues the journal', async ({
  page,
}, info) => {
  await openReady(page);
  await expect(page.getByTestId('journal')).toContainText('saved in this browser');
  await step(page, 1);
  await page.getByRole('button', { name: 'Add marker' }).click();
  await pressMap(page, info, 30, 20);
  await page.getByLabel('Marker label').fill('Saved gate');
  await page.getByRole('button', { name: 'Confirm' }).click();
  const marker = page.getByRole('button', { name: /Saved gate/ });
  await expect(marker).toBeVisible();
  await reload(page);
  await expect(marker).toBeVisible();
  expect(await shownTick(page)).toBe(1);
  await step(page, 2);
});

test('a replacement worker recovers without navigating and a stale writer cannot overwrite it', async ({
  page,
}) => {
  await openReady(page);
  await step(page, 1);
  const url = page
    .workers()
    .find((w) => w.url().includes('core.worker'))
    ?.url();
  if (!url) throw new Error('missing core worker');
  const answers = await page.evaluate(
    async ({ url, protocol }) => {
      const worker = new Worker(url, { type: 'module' });
      const events: CoreEvent[] = [];
      return new Promise<CoreEvent[]>((resolve, reject) => {
        worker.onerror = (e) => {
          reject(new Error(e.message));
        };
        worker.onmessage = (e: MessageEvent<CoreEvent>) => {
          events.push(e.data);
          if (events.filter((event) => event.type !== 'recovering').length === 2) {
            worker.terminate();
            resolve(events);
          }
        };
        worker.postMessage({ type: 'hello', protocol, ui_build: 'restart' });
        worker.postMessage({ type: 'advance', ticks: 50 });
      });
    },
    { url, protocol: PROTOCOL_VERSION },
  );
  // Recovery reports progress before the handshake answer.
  const sequence = answers[1]?.type === 'ready' ? answers[1].scene.timeline.live_sequence : '';
  expect(Number(sequence)).toBeGreaterThan(0);
  expect(answers).toMatchObject([
    { type: 'recovering', done: '0', total: sequence },
    { type: 'ready', scene: { timeline: { tick: '1' } } },
    { type: 'scene', update: { timeline: { tick: '51' } } },
  ]);
  await page.getByRole('button', { name: 'Step', exact: true }).click();
  await expect(page.getByTestId('core-status')).toHaveText('Failed');
  await expect(page.getByRole('alert')).toContainText('another tab');
  await expect(page.getByRole('button', { name: 'Step', exact: true })).toBeDisabled();
  expect(await shownTick(page)).toBe(1);
  await reload(page);
  expect(await shownTick(page)).toBe(51);
  await step(page, 52);
});

test('quota failure after staging the batch aborts it and stops subsequent writes', async ({
  page,
}) => {
  await openReady(page);
  await step(page, 1);
  const worker = page.workers().find((w) => w.url().includes('core.worker'));
  if (!worker) throw new Error('missing core worker');
  await worker.evaluate(() => {
    IDBObjectStore.prototype.put = () => {
      throw new DOMException('storage full', 'QuotaExceededError');
    };
  });
  await page.getByRole('button', { name: 'Step', exact: true }).click();
  await expect(page.getByTestId('core-status')).toHaveText('Failed');
  await expect(page.getByRole('alert')).toContainText('QuotaExceededError');
  await expect(page.getByRole('button', { name: 'Step', exact: true })).toBeDisabled();
  await expect(page.getByRole('button', { name: 'Add marker' })).toBeDisabled();
  await page.getByRole('button', { name: 'Dismiss' }).click();
  await expect(page.getByTestId('core-status')).toHaveText('Failed');
  await page.keyboard.press('.');
  await expect(page.getByRole('button', { name: 'Step', exact: true })).toBeDisabled();
  expect(await shownTick(page)).toBe(1);
  await reload(page);
  expect(await shownTick(page)).toBe(1);
  await step(page, 2); // add at the same key proves the failed batch was rolled back.
});

test('unsupported recovery metadata fails closed', async ({ page }) => {
  await openReady(page);
  await step(page, 1);
  await page.evaluate(
    () =>
      new Promise<void>((resolve, reject) => {
        const open = indexedDB.open('verimap');
        open.onsuccess = () => {
          const tx = open.result.transaction('journal', 'readwrite');
          tx.objectStore('journal').put({ format: 'future', sequence: 1, bytes: 1 }, 0);
          tx.oncomplete = () => {
            open.result.close();
            resolve();
          };
          tx.onabort = () => {
            reject(tx.error ?? new Error('metadata write failed'));
          };
        };
      }),
  );
  await reload(page, 'Failed');
  await expect(page.getByRole('alert')).toContainText('Unsupported session schema');
  // There is no migration yet (docs/offline.md): the saved journal is kept
  // as it was, not overwritten by a fresh session.
  const head = await page.evaluate(
    () =>
      new Promise<unknown>((resolve, reject) => {
        const open = indexedDB.open('verimap');
        open.onsuccess = () => {
          const read = open.result.transaction('journal').objectStore('journal').get(0);
          read.onsuccess = () => {
            open.result.close();
            resolve(read.result);
          };
          read.onerror = () => {
            reject(read.error ?? new Error('metadata read failed'));
          };
        };
      }),
  );
  expect(head).toEqual({ format: 'future', sequence: 1, bytes: 1 });
});
