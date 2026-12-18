/* global document */
// Saved live walk, end to end in Chromium without a phone or the depth
// model (docs/live-ingest.md#saved-walk): a fake sensor channel and a
// ray-cast synthetic room (as in test-live-depth-map.mjs) build a map in the
// real worker and WASM core. After a reload the saved walk is re-executed
// read-only and must reach the scene hash the live map had, which the
// map-input recording also reports. A new map is held unsaved until the
// earlier walk is discarded. With a one-byte storage quota the first write
// fails visibly; when another tab discards the walk mid-walk the next write
// is refused and the save line keeps the last durable state.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from '@playwright/test';

const W = 32;
const H = 24;
const F = 24;
const T0 = 5_000_000;
const PITCH = (30 * Math.PI) / 180;
const half = (Math.PI / 2 - PITCH) / 2;
const deviceQuat = [Math.sin(half), 0, 0, Math.cos(half)];
const beta = -(Math.PI / 2 + PITCH);
const grid = [];
for (let i = 0; i < W * H; i++) {
  const [y0, z0] = [(Math.floor(i / W) + 0.5 - 12) / F, 1];
  const y = y0 * Math.cos(beta) - z0 * Math.sin(beta);
  const z = y0 * Math.sin(beta) + z0 * Math.cos(beta);
  let depth = Infinity;
  if (z < 0) depth = 1.4 / -z;
  if (y > 0) {
    const wall = 4.5 / y;
    if (wall < depth && wall * z >= -1.4 && wall * z <= 1.1) depth = wall;
  }
  grid.push(2 / depth + 0.1);
}
const hello = JSON.stringify({
  v: 1,
  kind: 'hello',
  source: 'a1b2c3d4e5f60718293a4b5c6d7e8f90',
  clock: 'phone-perf',
  wall_unix_ms: '1765800000000',
  t_us: String(T0),
  ua: 'test',
});
const orientation = (seq, t) =>
  JSON.stringify({
    v: 1,
    kind: 'orientation',
    seq: String(seq),
    t_us: String(t),
    absolute: false,
    quat_xyzw: deviceQuat,
  });

const base = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
const failures = [];

async function open(context, before) {
  const page = await context.newPage();
  page.on('pageerror', (error) => failures.push(error.message));
  page.on('console', (m) => {
    if (m.type() === 'error') console.error(m.text());
  });
  // Count what the map worker has taken and answered, to wait for drains.
  await page.addInitScript(() => {
    const Native = globalThis.Worker;
    Object.assign(globalThis, { acked: 0, depthAnswers: 0, sent: 0, depthSent: 0 });
    globalThis.Worker = class extends Native {
      constructor(...args) {
        super(...args);
        this.addEventListener('message', ({ data }) => {
          if (data?.type === 'depth') globalThis.depthAnswers += 1;
          if (data?.acked !== undefined) globalThis.acked = data.acked;
        });
      }
    };
  });
  await before?.(page);
  await page.goto(base + '/live.html');
  return page;
}

// Attaches a live map to a fake channel through its own saved-walk panel
// (which takes over the panel's buttons) and sends the hello and one
// orientation. Resolves once the map is drawn.
async function startMap(page, seq0 = 0) {
  await page.evaluate(
    async ({ messages }) => {
      const { attachLiveMap } = await import('/live-map.mjs');
      const { attachWalkPanel } = await import('/live-walk.mjs');
      // One panel per page load, like live-viewer.mjs.
      globalThis.walk ??= attachWalkPanel({ onView() {} });
      const walk = globalThis.walk;
      await walk.ready;
      globalThis.liveMap?.();
      const channel = new EventTarget();
      globalThis.channel = channel;
      Object.assign(globalThis, { acked: 0, depthAnswers: 0, sent: messages.length, depthSent: 0 });
      globalThis.liveMap = attachLiveMap(channel, { save: walk.options, onSave: walk.update });
      for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
    },
    { messages: [hello, orientation(seq0, T0 + 100_000)] },
  );
  await page.waitForFunction(() =>
    /Local frame|unavailable|stopped/.test(document.querySelector('#map-status').textContent),
  );
  assert.match(await page.locator('#map-status').textContent(), /Local frame/);
}

// One depth frame 150 ms after the hello's orientation, then one more
// orientation; waits until both are drained.
async function step(page, seq) {
  await page.evaluate(
    ({ values, W, H, F, t, message }) => {
      if (
        globalThis.liveMap.depth(
          { grid: { width: W, height: H, values: Float32Array.from(values) } },
          { width: W, height: H, camera: { fx: F, fy: F }, time: { phoneReceiveUs: t } },
        )
      )
        globalThis.depthSent += 1;
      globalThis.sent += 1;
      globalThis.channel.dispatchEvent(new MessageEvent('message', { data: message }));
    },
    {
      values: grid,
      W,
      H,
      F,
      t: T0 + 150_000 + 80_000,
      message: orientation(seq, T0 + 100_000 + seq),
    },
  );
  await page.waitForFunction(
    () =>
      globalThis.acked === globalThis.sent &&
      globalThis.depthAnswers === globalThis.depthSent &&
      /Depth: \d+ cells mapped/.test(document.querySelector('#map-status').textContent),
  );
}

const saveState = (page) => page.locator('#map-save').getAttribute('data-state');
const savedHash = (page) => page.locator('#map-save').getAttribute('data-hash');
async function settled(page) {
  await page.waitForFunction(() =>
    ['saved', 'failed', 'full', 'off'].includes(document.querySelector('#map-save').dataset.state),
  );
  return saveState(page);
}

try {
  // 1. Build a map that saves, with the map-input recording armed too.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  let page = await open(context);
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('Nothing saved yet'),
  );
  await page.getByText('Record map inputs for verification').click();
  await page.locator('#trace-arm').check();
  await startMap(page);
  for (let seq = 1; seq <= 4; seq++) await step(page, seq);
  assert.equal(await settled(page), 'saved');
  const hash = await savedHash(page);
  assert.match(hash, /^[0-9a-f]{16}$/);
  console.log(await page.locator('#map-save').textContent());
  assert.match(await page.locator('#map-save').textContent(), /Saved in this browser: \d+ events/);
  // The recording ends at the same scene state that was saved.
  await page.locator('#trace-stop').click();
  const download = page.waitForEvent('download');
  await page.locator('#trace-save').click();
  const rows = (await readFile(await (await download).path(), 'utf8')).trimEnd().split('\n');
  assert.equal(JSON.parse(rows.at(-1)).hash, hash, 'trace and saved walk agree');
  const liveStatus = await page.locator('#map-status').textContent();
  const cells = liveStatus.match(/Depth: (\d+) cells mapped/)[1];

  // 2. Reload: the walk is offered, not opened, and opens read-only.
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('A walk from earlier is saved'),
  );
  assert.ok(await page.locator('#map-panel').isHidden());
  await page.locator('#walk-view').click();
  await page.waitForFunction(() =>
    ['restored', 'restore-failed'].includes(document.querySelector('#map-save').dataset.state),
  );
  console.log(await page.locator('#map-save').textContent());
  assert.equal(await saveState(page), 'restored');
  assert.equal(await savedHash(page), hash, 'restored scene hash');
  assert.equal(await page.locator('#map-title').textContent(), 'Saved walk · read-only');
  assert.ok(await page.locator('#map-mode').isDisabled());
  assert.ok(await page.locator('#map-depth').isHidden());
  await page.waitForFunction(
    (cells) =>
      document.querySelector('#map-status').textContent.includes(`Depth: ${cells} cells mapped`),
    cells,
  );

  // The saved steps download as a map input recording that replays to the
  // same scene hashes.
  const inputs = page.waitForEvent('download');
  await page.locator('#walk-download').click();
  const replay = spawnSync(
    process.execPath,
    [
      fileURLToPath(new URL('./replay-map-inputs.mjs', import.meta.url)),
      await (await inputs).path(),
    ],
    { encoding: 'utf8' },
  );
  assert.equal(replay.status, 0, replay.stderr);
  assert.equal(JSON.parse(replay.stdout).matched, true);

  // 3. A new map is held, unsaved, until the earlier walk is discarded.
  await page.locator('#retry').click();
  await startMap(page);
  await step(page, 1);
  assert.equal(await saveState(page), 'hold');
  assert.match(await page.locator('#map-save').textContent(), /Not saved yet/);
  await page.locator('#walk-discard').click();
  assert.equal(await page.locator('#walk-discard').textContent(), 'Confirm discard');
  await page.locator('#walk-discard').click();
  assert.equal(await settled(page), 'saved');
  const replacement = await savedHash(page);
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('A walk from earlier is saved'),
  );
  await page.locator('#walk-view').click();
  await page.waitForFunction(
    () => document.querySelector('#map-save').dataset.state === 'restored',
  );
  assert.equal(await savedHash(page), replacement);
  assert.notEqual(replacement, null);
  await context.close();

  // 4. Forced storage failure: the origin's quota is set to one byte before
  // the page first opens IndexedDB (Chromium applies the override to
  // storage first used after it, and an incognito context keeps IndexedDB
  // in memory, where it has no effect, so this profile is on disk). The
  // map's first write fails visibly, nothing later is claimed as saved, and
  // after a reload nothing is offered.
  const profile = await mkdtemp(join(tmpdir(), 'verimap-persist-'));
  const broken = await chromium.launchPersistentContext(profile, {
    ignoreHTTPSErrors: true,
    args: ['--enable-unsafe-swiftshader'],
  });
  const origin = new URL(base).origin;
  page = await open(broken, async (fresh) => {
    const cdp = await broken.newCDPSession(fresh);
    await cdp.send('Storage.overrideQuotaForOrigin', { origin, quotaSize: 1 });
  });
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('Nothing saved yet'),
  );
  await startMap(page);
  await step(page, 1);
  assert.equal(await settled(page), 'failed');
  const notice = await page.locator('#map-save').textContent();
  console.log(notice);
  assert.match(notice, /^NOT SAVED: Browser storage is full \(quota exceeded\)\./);
  assert.match(notice, /Saved: nothing\. Later changes are lost on reload/);
  assert.equal(await savedHash(page), null);
  await step(page, 2);
  assert.equal(await saveState(page), 'failed', 'no later save is claimed');
  assert.match(await page.locator('#walk-status').textContent(), /Nothing saved yet/);
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('Nothing saved yet'),
  );
  assert.ok(await page.locator('#walk-view').isHidden());
  await broken.close();
  await rm(profile, { recursive: true, force: true });

  // 5. A failure mid-walk: another tab discards the walk while this one is
  // saving. The next write is refused inside its transaction, the save line
  // keeps naming the last durable state, and a reload offers nothing.
  const shared = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(shared);
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('Nothing saved yet'),
  );
  await startMap(page);
  await step(page, 1);
  assert.equal(await settled(page), 'saved');
  const durable = await savedHash(page);
  const other = await open(shared);
  await other.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('A walk from earlier is saved'),
  );
  await other.locator('#walk-discard').click();
  await other.locator('#walk-discard').click();
  await other.waitForFunction(
    () => document.querySelector('#walk-status').textContent === 'Discarded.',
  );
  await step(page, 2);
  assert.equal(await settled(page), 'failed');
  const changed = await page.locator('#map-save').textContent();
  console.log(changed);
  assert.match(changed, /^NOT SAVED: The saved walk changed in another tab\./);
  assert.match(changed, /Saved: \d+ events .*Later changes are lost on reload/);
  assert.equal(await savedHash(page), durable, 'the label keeps the last durable state');
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#walk-status').textContent.includes('Nothing saved yet'),
  );
  await shared.close();

  assert.deepEqual(failures, []);
  console.log(
    'Live saved walk: save, reload, read-only restore, hold, discard and quota failure passed.',
  );
} finally {
  await browser.close();
}
