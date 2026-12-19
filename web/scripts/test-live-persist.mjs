/* global document */
// Saved live walk, end to end in Chromium without a phone or the depth
// model (docs/live-ingest.md#saved-walk): a fake sensor channel and a
// ray-cast synthetic room (as in test-live-depth-map.mjs) build a map in the
// real worker and WASM core. After a reload the saved walk is re-executed
// read-only and must reach the scene hash the live map had, which the
// map-input recording also reports. A new map is held unsaved until the
// earlier walk is discarded. With a one-byte storage quota the first write
// fails visibly; when another tab discards the walk mid-walk the next write
// is refused and both panels withdraw the stale save claim. A discard on the
// saving page, or in another tab, is reflected in every panel without a
// reload, and a walk positioned by relative (VIO) poses restores too.
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { chromium } from '@playwright/test';

// Seq 0–20 of the synthetic VIO walk: 2 m east, lost, reset, 1.4 m north.
const relativeWalk = (
  await readFile(
    new URL('../../fixtures/live-relative-pose-v1/walk.jsonl', import.meta.url),
    'utf8',
  )
)
  .trimEnd()
  .split('\n');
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
async function startMap(page, seq0 = 0, early = false) {
  await page.evaluate(
    async ({ messages, early }) => {
      const { attachLiveMap } = await import('/live-map.mjs');
      const { attachWalkPanel } = await import('/live-walk.mjs');
      // One panel per page load, like live-viewer.mjs.
      globalThis.walk ??= attachWalkPanel({ onView() {} });
      const walk = globalThis.walk;
      if (!early) await walk.ready;
      globalThis.liveMap?.();
      const channel = new EventTarget();
      globalThis.channel = channel;
      Object.assign(globalThis, { acked: 0, depthAnswers: 0, sent: messages.length, depthSent: 0 });
      globalThis.liveMap = attachLiveMap(channel, {
        save() {
          const options = walk.options();
          globalThis.initialSave = options.state;
          return options;
        },
        async onSave(report, map) {
          // Force storage readiness between options() and the first hold report.
          if (early) await walk.ready;
          walk.update(report, map);
        },
      });
      for (const data of messages) channel.dispatchEvent(new MessageEvent('message', { data }));
    },
    { messages: [hello, orientation(seq0, T0 + 100_000)], early },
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

async function changeHead(page, fields) {
  return page.evaluate(async (fields) => {
    const { openWalk, STORE } = await import('/live-walk-store.mjs');
    const db = await openWalk();
    return new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, 'readwrite');
      const store = tx.objectStore(STORE);
      const read = store.get(0);
      read.onsuccess = () => store.put({ ...read.result, ...fields }, 0);
      tx.oncomplete = () => resolve(read.result);
      tx.onabort = () => reject(tx.error);
      db.close();
    });
  }, fields);
}

async function discard(page) {
  await page.locator('#walk-discard').click();
  await page.locator('#walk-discard').click();
  await page.waitForFunction(() =>
    /^(Discarded|Not discarded)/.test(document.querySelector('#saved-walk-status').textContent),
  );
  return page.locator('#saved-walk-status').textContent();
}

try {
  // 1. Build a map that saves, with the map-input recording armed too.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  let page = await open(context);
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  await page.getByText('Record map inputs for verification').click();
  await page.locator('#trace-arm').check();
  await startMap(page);
  assert.equal(await settled(page), 'saved');
  const first = await savedHash(page);
  // Hold the next write behind a real IndexedDB transaction until the new
  // cells are drawn. The old commit is still durable, the new map isn't.
  await page.evaluate(async () => {
    const { openWalk, STORE } = await import('/live-walk-store.mjs');
    const db = await openWalk();
    const tx = db.transaction(STORE, 'readwrite');
    const store = tx.objectStore(STORE);
    await new Promise((resolve) => {
      globalThis.blocked = true;
      function hold() {
        if (globalThis.blocked) store.count().onsuccess = hold;
        resolve();
      }
      store.count().onsuccess = hold;
    });
    db.close();
  });
  await step(page, 1);
  const pending = await page.locator('#map-save').textContent();
  assert.match(pending, /^Saving in this browser/);
  assert.equal(await savedHash(page), first);
  await page.evaluate(() => (globalThis.blocked = false));
  assert.equal(await settled(page), 'saved');
  for (let seq = 2; seq <= 4; seq++) await step(page, seq);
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
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('A walk from earlier is saved'),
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

  // A valid prefix, or even a correct final hash, cannot authenticate
  // a false batch count or a fabricated number of depth offers.
  for (const fields of [{ batches: 1 }, { depthFrames: 99_999_999 }]) {
    const head = await changeHead(page, fields);
    assert.ok(head.batches > 1);
    await page.reload();
    await page.locator('#walk-view').click();
    await page.waitForFunction(() =>
      ['restored', 'restore-failed'].includes(document.querySelector('#map-save').dataset.state),
    );
    assert.equal(await saveState(page), 'restore-failed', JSON.stringify(fields));
    assert.match(
      await page.locator('#map-status').textContent(),
      /Saved walk not restored: .*summary/,
    );
    await changeHead(page, head);
  }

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
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('A walk from earlier is saved'),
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
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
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
  assert.match(await page.locator('#saved-walk-status').textContent(), /Nothing saved yet/);
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  assert.ok(await page.locator('#walk-view').isHidden());
  await broken.close();
  await rm(profile, { recursive: true, force: true });

  // 5. A failure mid-walk: another tab discards the walk while this one is
  // saving. The failed writer has no remaining durable state.
  const shared = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(shared);
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  await startMap(page);
  await step(page, 1);
  assert.equal(await settled(page), 'saved');
  const other = await open(shared);
  await other.waitForFunction(() =>
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('A walk from earlier is saved'),
  );
  assert.equal(await discard(other), 'Discarded.');
  await step(page, 2);
  assert.equal(await settled(page), 'failed');
  const changed = await page.locator('#map-save').textContent();
  console.log(changed);
  assert.match(changed, /^NOT SAVED: The saved walk changed in another tab\./);
  assert.doesNotMatch(changed, /Saved: \d/);
  assert.equal(await savedHash(page), null);
  await page.waitForFunction(() =>
    /changed in another tab\. Nothing saved yet\./.test(
      document.querySelector('#saved-walk-status').textContent,
    ),
  );
  assert.ok(await page.locator('#walk-view').isHidden());
  await page.reload();
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  await shared.close();

  // 6. Two tabs see an unsupported head. Only the first discard is valid,
  // even though the stale tab has no supported walk to compare against.
  // The stale tab hears of no change (no BroadcastChannel), as when the
  // announcement is missed.
  const stale = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(stale, (fresh) =>
    fresh.addInitScript(() => {
      globalThis.BroadcastChannel = undefined;
    }),
  );
  await startMap(page);
  assert.equal(await settled(page), 'saved');
  await changeHead(page, { version: 999 });
  await page.reload();
  await page.locator('#walk-discard').waitFor();
  const writer = await open(stale);
  assert.equal(await discard(writer), 'Discarded.');
  await startMap(writer);
  assert.equal(await settled(writer), 'saved');
  // The refused discard re-reads the slot and offers the writer's walk.
  assert.match(
    await discard(page),
    /^Not discarded: the saved walk changed meanwhile\. A walk from earlier is saved/,
  );
  assert.ok(await page.locator('#walk-view').isVisible());
  await writer.reload();
  await writer.locator('#walk-view').waitFor({ timeout: 5000 });
  await stale.close();

  // 7. The worker's first hold report arrives after the slot read.
  const startup = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(startup);
  await startMap(page, 0, true);
  assert.equal(await page.evaluate(() => globalThis.initialSave), 'hold');
  await page.waitForFunction(
    () => document.querySelector('#map-save').dataset.state !== 'hold',
    null,
    { timeout: 5000 },
  );
  assert.equal(await settled(page), 'saved');
  await startup.close();

  // 8. The panel describes what IndexedDB holds. A discard on the page that
  // is saving stops its map claiming anything; an idle tab hears of it and
  // of a walk saved elsewhere without a reload, and re-reads the slot when
  // it is shown again.
  const sync = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(sync);
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  await startMap(page);
  await step(page, 1);
  assert.equal(await settled(page), 'saved');
  assert.match(await page.locator('#saved-walk-status').textContent(), /^Saved: /);
  const idle = await open(sync);
  await idle.waitForFunction(() =>
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('A walk from earlier is saved'),
  );
  assert.equal(await discard(page), 'Discarded.');
  await page.waitForFunction(() => document.querySelector('#map-save').dataset.state === 'failed');
  assert.match(
    await page.locator('#map-save').textContent(),
    /^NOT SAVED: The saved walk was discarded on this page\. Nothing from this map is saved/,
  );
  await step(page, 2);
  assert.equal(await saveState(page), 'failed', 'no later save is claimed');
  assert.equal(await savedHash(page), null);
  assert.equal(await page.locator('#saved-walk-status').textContent(), 'Discarded.');
  assert.ok(await page.locator('#walk-view').isHidden());
  assert.equal(
    await page.evaluate(async () => {
      const { openWalk, countRecords } = await import('/live-walk-store.mjs');
      const db = await openWalk();
      const count = await countRecords(db);
      db.close();
      return count;
    }),
    0,
  );
  await idle.waitForFunction(() =>
    /changed in another tab\. Nothing saved yet\./.test(
      document.querySelector('#saved-walk-status').textContent,
    ),
  );
  assert.ok(await idle.locator('#walk-view').isHidden());
  assert.ok(await idle.locator('#walk-discard').isHidden());
  // A walk the idle tab saves is offered on the first page at once.
  await startMap(idle);
  assert.equal(await settled(idle), 'saved');
  await page.waitForFunction(() =>
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('changed in another tab. A walk from earlier is saved'),
  );
  assert.ok(await page.locator('#walk-view').isVisible());
  // A change nobody announced is seen when the page is shown again.
  await idle.evaluate(() => globalThis.liveMap());
  await page.evaluate(async () => {
    const { openWalk, STORE } = await import('/live-walk-store.mjs');
    const db = await openWalk();
    await new Promise((resolve, reject) => {
      const tx = db.transaction(STORE, 'readwrite');
      tx.objectStore(STORE).clear();
      tx.oncomplete = resolve;
      tx.onabort = () => reject(tx.error);
    });
    db.close();
  });
  assert.match(await page.locator('#saved-walk-status').textContent(), /A walk from earlier/);
  await page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  await page.waitForFunction(() =>
    /changed in another tab\. Nothing saved yet\./.test(
      document.querySelector('#saved-walk-status').textContent,
    ),
  );
  assert.ok(await page.locator('#walk-view').isHidden());
  await sync.close();

  // 9. A walk positioned by relative poses (VIO, fixtures/live-relative-pose-v1)
  // restores to the same scene hash and trail.
  const vio = await browser.newContext({ ignoreHTTPSErrors: true });
  page = await open(vio);
  await page.waitForFunction(() =>
    document.querySelector('#saved-walk-status').textContent.includes('Nothing saved yet'),
  );
  await startMap(page);
  const injected = await page.evaluate(
    (lines) => lines.map((line) => globalThis.liveMap.relativePose(line)),
    relativeWalk,
  );
  assert.deepEqual(injected, Array(relativeWalk.length).fill(true));
  const trail =
    /Visual tracking \(desktop-vio:synthetic\) · 19 poses · 2\.4 m from start · segment 2/;
  await page.waitForFunction(
    (source) => new RegExp(source).test(document.querySelector('#map-status').textContent),
    trail.source,
  );
  assert.equal(await settled(page), 'saved');
  const vioHash = await savedHash(page);
  assert.match(vioHash, /^[0-9a-f]{16}$/);
  await page.reload();
  await page.waitForFunction(() =>
    document
      .querySelector('#saved-walk-status')
      .textContent.includes('A walk from earlier is saved'),
  );
  await page.locator('#walk-view').click();
  await page.waitForFunction(() =>
    ['restored', 'restore-failed'].includes(document.querySelector('#map-save').dataset.state),
  );
  console.log(await page.locator('#map-save').textContent());
  assert.equal(await saveState(page), 'restored');
  assert.equal(await savedHash(page), vioHash, 'restored VIO scene hash');
  await page.waitForFunction(
    (source) => new RegExp(source).test(document.querySelector('#map-status').textContent),
    trail.source,
  );
  console.log(await page.locator('#map-status').textContent());
  await vio.close();

  assert.deepEqual(failures, []);
  console.log(
    'Live saved walk: save, reload, read-only restore, hold, discard and quota failure passed.',
  );
} finally {
  await browser.close();
}
