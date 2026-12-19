/* global document */
// Review regressions for the pause-status PR: a mode switch must wait for
// the previous walk's IndexedDB write, and an escaped visibility kind must
// still stop the map when the Rust inbox is full.
import assert from 'node:assert/strict';
import { chromium } from '@playwright/test';

const origin = process.env.LIVE_URL ?? 'https://127.0.0.1:4417';
const T0 = 5_000_000;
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
    quat_xyzw: [0, 0, 0, 1],
  });
const pose = (seq, t) =>
  JSON.stringify({
    v: 1,
    kind: 'relative_pose',
    source: 'desktop-vio:frame-tap',
    seq: String(seq),
    t_us: String(t),
    tracking: 'tracking',
    reset: seq === 0,
    position_m: [0, 0.05, 0],
    quat_xyzw: [0, 0, 0, 1],
    sigma_m: 0.05,
  });
const escapedPause =
  '{"v":1,"kind":"visib\\u0069lity","seq":"40","t_us":"5600000","state":"paused"}';

const browser = await chromium.launch({ args: ['--enable-unsafe-swiftshader'] });
try {
  // 1. A same-turn pause and mode switch must wait for the previous walk
  // write. Playwright selectOption is slow enough to hide that race.
  for (let run = 0; run < 8; run++) {
    const context = await browser.newContext({ ignoreHTTPSErrors: true });
    const page = await context.newPage();
    const errors = [];
    page.on('pageerror', (error) => errors.push(error.message));
    await page.goto(origin + '/live.html');
    await page.evaluate(
      async ({ hello, orientation }) => {
        const { attachLiveMap } = await import('/live-map.mjs');
        const { attachWalkPanel } = await import('/live-walk.mjs');
        const walk = attachWalkPanel({ onView() {} });
        await walk.ready;
        const channel = new EventTarget();
        globalThis.channel = channel;
        globalThis.liveMap = attachLiveMap(channel, {
          save: () => walk.options(),
          onSave: (report, map) => walk.update(report, map),
        });
        channel.dispatchEvent(new MessageEvent('message', { data: hello }));
        channel.dispatchEvent(new MessageEvent('message', { data: orientation }));
      },
      { hello, orientation: orientation(0, T0 + 100_000) },
    );
    await page.waitForFunction(() =>
      /Local frame/.test(document.querySelector('#map-status').textContent),
    );
    await page.locator('#map-mode').waitFor({ state: 'visible' });
    await page.waitForFunction(() => !document.querySelector('#map-mode').disabled);
    await page.waitForFunction(
      () => document.querySelector('#map-save')?.dataset.state === 'saved',
    );
    await page.evaluate(
      (pause) => {
        globalThis.channel.dispatchEvent(new MessageEvent('message', { data: pause }));
        const select = document.querySelector('#map-mode');
        select.value = 'gps';
        select.dispatchEvent(new Event('change'));
      },
      JSON.stringify({
        v: 1,
        kind: 'visibility',
        seq: '1',
        t_us: String(T0 + 200_000),
        state: 'paused',
      }),
    );
    await page.waitForFunction(() => !document.querySelector('#map-mode').disabled);
    await page.evaluate(
      ({ hello, resume }) => {
        globalThis.channel.dispatchEvent(new MessageEvent('message', { data: hello }));
        globalThis.channel.dispatchEvent(new MessageEvent('message', { data: resume }));
      },
      {
        hello: JSON.stringify({
          v: 1,
          kind: 'hello',
          source: 'b1b2c3d4e5f60718293a4b5c6d7e8f90',
          clock: 'phone-perf',
          wall_unix_ms: '1765800000000',
          t_us: String(T0 + 300_000),
          ua: 'test',
        }),
        resume: JSON.stringify({
          v: 1,
          kind: 'visibility',
          seq: '2',
          t_us: String(T0 + 400_000),
          state: 'resumed',
        }),
      },
    );
    await page.waitForFunction(
      () =>
        ['saved', 'saving', 'failed', 'full'].includes(
          document.querySelector('#map-save').dataset.state,
        ),
      null,
      { timeout: 10000 },
    );
    const save = await page.locator('#map-save').textContent();
    assert.doesNotMatch(save, /changed in another tab/, `run ${run}: ${save}`);
    assert.notEqual(
      await page.locator('#map-save').getAttribute('data-state'),
      'failed',
      `run ${run}: ${save}`,
    );
    assert.deepEqual(errors, []);
    await context.close();
  }
  console.log('Live pause: mode switch waits for the previous walk write: passed.');

  // 2. Fill the Rust inbox with retained poses, then offer an escaped
  // visibility message. The map must stop instead of staying Live.
  {
    const context = await browser.newContext({ ignoreHTTPSErrors: true });
    const page = await context.newPage();
    await page.addInitScript(() => {
      const Native = globalThis.Worker;
      globalThis.Worker = class extends Native {
        constructor(...args) {
          super(...args);
          if (String(args[0]).endsWith('live-map-worker.mjs')) globalThis.mapWorker = this;
        }
      };
    });
    let release;
    const gate = new Promise((resolve) => (release = resolve));
    await page.context().route('**/verimap_core_bg.wasm', async (route) => {
      await gate;
      await route.continue();
    });
    await page.goto(origin + '/live.html');
    await page.evaluate(
      async ({ hello }) => {
        const { attachLiveMap } = await import('/live-map.mjs');
        const channel = new EventTarget();
        globalThis.liveMap = attachLiveMap(channel);
        channel.dispatchEvent(new MessageEvent('message', { data: hello }));
      },
      { hello },
    );
    await page.waitForFunction(() => !!globalThis.mapWorker);
    await page.evaluate(
      ({ hello, poses, pause }) => {
        const worker = globalThis.mapWorker;
        worker.postMessage({ type: 'messages', messages: [hello] });
        for (let i = 0; i < poses.length; i += 256) {
          worker.postMessage({ type: 'messages', messages: poses.slice(i, i + 256) });
        }
        worker.postMessage({ type: 'messages', messages: [pause] });
      },
      {
        hello,
        poses: Array.from({ length: 1024 }, (_, i) => pose(i, T0 + 300_000 + i)),
        pause: escapedPause,
      },
    );
    release();
    await page.waitForFunction(
      () => /stopped|refused by full inbox/.test(document.querySelector('#map-status').textContent),
      null,
      { timeout: 10000 },
    );
    assert.match(await page.locator('#map-status').textContent(), /refused by full inbox/);
    await page.context().unroute('**/verimap_core_bg.wasm');
    await context.close();
    console.log('Live pause: escaped visibility on a full inbox stops the map: passed.');
  }
} finally {
  await browser.close();
}
