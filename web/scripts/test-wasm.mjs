import { readFile } from 'node:fs/promises';
import { chromium, expect } from '@playwright/test';
import fixture from '../../fixtures/replay/demo-seed-1.json' with { type: 'json' };
import { PROTOCOL_VERSION } from '../src/generated/protocol.ts';

const browser = await chromium.launch();
try {
  const page = await browser.newPage();
  // Serve only the wasm-bindgen output, without starting the app or a server.
  const origin = 'http://127.0.0.1';
  await page.route(origin + '/', (route) => route.fulfill({ contentType: 'text/html', body: '' }));
  for (const file of ['verimap_core.js', 'verimap_core_bg.wasm']) {
    await page.route(origin + '/' + file, (route) => route.fulfill({ path: 'src/wasm/' + file }));
  }
  await page.goto(origin);
  const result = await page.evaluate(
    async ({ protocol, checkpoints, phone }) => {
      const { default: init, Core, coreBuild } = await import('/verimap_core.js');
      await init();
      const core = new Core();
      function send(request, expected) {
        const event = JSON.parse(core.handle(JSON.stringify(request)));
        if (event.type !== expected) throw new Error(JSON.stringify({ request, event }));
        return event;
      }
      const { session } = send({ type: 'hello', protocol, ui_build: coreBuild() }, 'ready');
      const state = () => send({ type: 'state_hash' }, 'state_hash');
      let tick = 0;
      const live = checkpoints.map((checkpoint) => {
        while (tick < checkpoint.tick) {
          const ticks = Math.min(100, checkpoint.tick - tick);
          send({ type: 'advance', ticks }, 'scene');
          tick += ticks;
        }
        return state();
      });
      const replay = checkpoints.map(({ tick }) => {
        send({ type: 'review', tick: String(tick) }, 'scene');
        return state();
      });
      const capture = JSON.parse(core.open_capture(phone)).update.timeline.capture;
      const hash = state().hash;
      send({ type: 'close_capture' }, 'scene');
      const restored = state();
      core.free();
      return { session, live, replay, capture, hash, restored };
    },
    {
      protocol: PROTOCOL_VERSION,
      checkpoints: fixture.checkpoints,
      phone: await readFile('../fixtures/replay/phone-v1.json', 'utf8'),
    },
  );
  expect(result.capture).toMatchObject({ known_cells: '3', camera: { x_mm: 1500 } });
  expect(result.hash).toBe('ce8301a71f179380');
  expect(result.restored).toEqual(result.replay.at(-1));
  expect(result.session).toMatchObject({
    seed: String(fixture.seed),
    simulator_version: fixture.simulator_version,
    scene_version: fixture.scene_version,
  });
  expect(fixture.checkpoints.length).toBeGreaterThan(0);
  const expected = fixture.checkpoints.map(({ tick, last_sequence, state_hash }) => ({
    type: 'state_hash',
    tick: String(tick),
    sequence: String(last_sequence),
    hash: state_hash,
  }));
  expect(result.live, 'live checkpoints').toEqual(expected);
  expect(result.replay, 'replayed checkpoints').toEqual(expected);
  console.log(`Chromium WASM matched all ${expected.length} live and replayed checkpoints.`);

  // Live phone-sensor ingest: the same fixtures and expected outcomes as
  // the native test (fixtures/live-sensors-v1/README.md).
  const liveDir = '../fixtures/live-sensors-v1/';
  const lines = async (name) =>
    (await readFile(liveDir + name, 'utf8')).split('\n').filter((line) => line !== '');
  const streams = { valid: await lines('valid.jsonl'), invalid: await lines('invalid.jsonl') };
  const liveExpected = JSON.parse(await readFile(liveDir + 'expected.json', 'utf8'));
  const liveResult = await page.evaluate(async (inputs) => {
    const { LiveIngest } = await import('/verimap_core.js');
    const out = {};
    for (const [name, messages] of Object.entries(inputs)) {
      const ingest = new LiveIngest();
      out[name] = JSON.parse(ingest.push(messages));
      ingest.free();
      // The bounded inbox path processes the same messages identically and
      // reports where each offered message went.
      const queued = new LiveIngest();
      const offered = queued.offer(messages);
      const { inbox, ...drained } = JSON.parse(queued.drain());
      queued.free();
      out[name + 'Inbox'] = { offered, inbox, drained };
    }
    return out;
  }, streams);
  // The inbox refuses messages over 2048 bytes before queueing them (one
  // in the invalid stream), so they are counted there, not rejected.
  for (const name of Object.keys(streams)) {
    const { offered, inbox, drained } = liveResult[name + 'Inbox'];
    delete liveResult[name + 'Inbox'];
    const oversized = streams[name].filter((m) => new TextEncoder().encode(m).length > 2048);
    expect(inbox.oversized, name + ' oversized').toBe(String(oversized.length));
    expect(offered, name + ' queued').toBe(streams[name].length - oversized.length);
    expect(inbox.drained, name + ' drained').toBe(String(offered));
    expect(inbox.queued, name + ' left').toBe(0);
    if (!oversized.length) expect(drained, name + ' via the inbox').toEqual(liveExpected[name]);
    else expect(drained.processed, name + ' processed').toBe(offered);
  }
  expect(liveResult, 'live sensor fixtures').toEqual(liveExpected);
  console.log(
    'Chromium WASM matched the live sensor fixture outcomes, directly and via the inbox.',
  );
} finally {
  await browser.close();
}
