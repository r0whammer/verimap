import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { UI_BUILD } from '../build-info.ts';
import {
  PROTOCOL_VERSION,
  type CoreEvent,
  type SceneUpdateDto,
  type SessionDto,
  type UiRequest,
} from '../generated/protocol.ts';
import { CoreBridge, HANDSHAKE_TIMEOUT_MS, type CoreStatus, type WorkerPort } from './bridge.ts';

class FakeWorker implements WorkerPort {
  readonly sent: UiRequest[] = [];
  terminated = false;
  onmessage: ((event: MessageEvent) => void) | null = null;
  onerror: ((event: ErrorEvent) => void) | null = null;

  postMessage(message: UiRequest): void {
    this.sent.push(message);
  }

  terminate(): void {
    this.terminated = true;
  }

  reply(data: unknown): void {
    this.onmessage?.({ data } as MessageEvent);
  }
}

const site = {
  site_id: 'demo-site-alpha',
  name: 'Synthetic Site Alpha',
  anchor: { longitude_deg: -98.35, latitude_deg: 38.75, ellipsoidal_height_m: 0 },
  bounds: {
    x: { min_mm: -100_000, max_mm: 100_000 },
    y: { min_mm: -100_000, max_mm: 100_000 },
    z: { min_mm: -20_000, max_mm: 80_000 },
  },
};

const session: SessionDto = {
  seed: '1',
  simulator_version: 1,
  scene_version: 2,
  event_schema_version: 1,
  tick_ms: 100,
  stale_after_ticks: 30,
  expire_after_ticks: 150,
};

const emptyScene: SceneUpdateDto = {
  replace: true,
  timeline: {
    mode: 'live',
    tick: '0',
    sequence: '0',
    live_tick: '0',
    live_sequence: '0',
    journal_events: '0',
    journal_limit: '200000',
    archive_objects: '0',
    archive_object_limit: '4096',
  },
  stats: {
    queue_input_limit: 16,
    queue_input_peak: 0,
    queue_normalized_limit: 4,
    queue_normalized_peak: 0,
    queue_backpressure: 0,
    queue_dropped: 0,
    freshness_ticks: null,
    received: '0',
    unresolved: '0',
    accepted: '0',
    rejected: '0',
    duplicates: '0',
    late: '0',
    pose_health: 'healthy',
    camera_faults: '0',
    pose_faults: '0',
    detector_health: 'healthy',
    poses: '0',
  },
  entities: [],
  removed_entities: [],
  annotations: [],
  removed_annotations: [],
  chunks: [],
  removed_chunks: [],
  problem: null,
};

const ready: CoreEvent = {
  type: 'ready',
  protocol: PROTOCOL_VERSION,
  core_build: 'c1',
  site,
  session,
  scene: emptyScene,
};

function start(): { worker: FakeWorker; bridge: CoreBridge; seen: CoreStatus[] } {
  const worker = new FakeWorker();
  const bridge = new CoreBridge(worker);
  const seen: CoreStatus[] = [];
  bridge.subscribe((s) => seen.push(s));
  return { worker, bridge, seen };
}

describe('CoreBridge', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it('constructs a real worker when none is injected', () => {
    expect(() => new CoreBridge()).toThrow();
  });

  it('opens with hello carrying the generated protocol version', () => {
    const { worker, bridge } = start();
    expect(worker.sent).toEqual([
      { type: 'hello', protocol: PROTOCOL_VERSION, ui_build: UI_BUILD },
    ]);
    expect(bridge.status).toEqual({ state: 'starting' });
  });

  it('becomes ready on a ready event', () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    expect(bridge.status).toEqual({
      state: 'ready',
      protocol: PROTOCOL_VERSION,
      coreBuild: 'c1',
      site,
      session,
      initialScene: emptyScene,
    });
    // A ready core is not timed out later.
    vi.advanceTimersByTime(HANDSHAKE_TIMEOUT_MS * 2);
    expect(bridge.status.state).toBe('ready');
    expect(worker.terminated).toBe(false);
  });

  it('answers requests in order', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const a = bridge.request({ type: 'advance', ticks: 1 });
    const b = bridge.request({ type: 'state_hash' });
    expect(worker.sent.slice(1)).toEqual([{ type: 'advance', ticks: 1 }, { type: 'state_hash' }]);
    worker.reply({ type: 'scene', update: { ...emptyScene, replace: false } });
    worker.reply({ type: 'state_hash', tick: '1', sequence: '1', hash: '0123456789abcdef' });
    expect((await a).type).toBe('scene');
    expect((await b).type).toBe('state_hash');
  });

  it('answers immediately with an error before the core is ready', async () => {
    const { worker, bridge } = start();
    const answer = await bridge.request({ type: 'state_hash' });
    expect(answer).toMatchObject({ type: 'error', code: 'internal' });
    expect(worker.sent).toHaveLength(1);
  });

  it('fails pending requests when the core stops', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'advance', ticks: 1 });
    worker.onerror?.({ message: 'trap' } as ErrorEvent);
    expect(await pending).toMatchObject({ type: 'error', code: 'internal' });
    expect(bridge.status.state).toBe('failed');
  });

  it('hands gateway pushes to push listeners, never to a pending request', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pushes: unknown[] = [];
    const unsubscribe = bridge.onPush((p) => pushes.push(p));
    const edit = bridge.request({
      type: 'delete_annotation',
      id: 'operator:1',
      base_revision: '2',
    });
    const push: CoreEvent = {
      type: 'gateway',
      status: {
        state: 'current',
        link: 'open',
        retry_in_ms: null,
        sequence: '2',
        head: '2',
        behind: '0',
        gap: false,
        resyncing: false,
        age_ms: '5',
        fault: null,
        error: null,
        counters: {
          applied: '0',
          duplicates: '0',
          conflicts: '0',
          gaps: '0',
          resnapshots: '1',
          disconnects: '0',
        },
        current: true,
        writer: true,
        can_edit: true,
      },
      pending: [],
      update: null,
    };
    worker.reply(push);
    const pending: CoreEvent = {
      type: 'pending',
      pending: { id: '1', summary: 'Delete operator:1', state: { state: 'sending' } },
    };
    worker.reply(pending);
    expect(await edit).toEqual(pending);
    expect(pushes).toEqual([push]);
    unsubscribe();
    worker.reply(push);
    expect(pushes).toHaveLength(1);
    expect(bridge.status.state).toBe('ready');
    bridge.onPush((p) => pushes.push(p));
    bridge.dispose();
    worker.reply(push);
    expect(pushes).toHaveLength(1);
  });

  it('fails on an answer nobody asked for', () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    worker.reply({ type: 'state_hash', tick: '1', sequence: '1', hash: '0123456789abcdef' });
    expect(bridge.status.state).toBe('failed');
  });

  it('stops using an incompatible core', () => {
    const { worker, bridge } = start();
    const core = { major: PROTOCOL_VERSION.major + 1, minor: 0 };
    worker.reply({ type: 'incompatible', core_protocol: core, ui_protocol: PROTOCOL_VERSION });
    expect(bridge.status).toEqual({
      state: 'incompatible',
      coreProtocol: core,
      uiProtocol: PROTOCOL_VERSION,
    });
    expect(worker.terminated).toBe(true);
  });

  it('fails on a core error, an unrecognized event, a worker error, or a timeout', () => {
    const cases: [string, (w: FakeWorker) => void][] = [
      [
        'internal: boom',
        (w) => {
          w.reply({ type: 'error', code: 'internal', message: 'boom' });
        },
      ],
      [
        'unrecognized',
        (w) => {
          w.reply({ type: 'surprise' });
        },
      ],
      [
        'unrecognized',
        (w) => {
          w.reply('ready');
        },
      ],
      ['worker error', (w) => w.onerror?.({ message: 'load failed' } as ErrorEvent)],
      ['did not answer', () => vi.advanceTimersByTime(HANDSHAKE_TIMEOUT_MS)],
    ];
    for (const [expected, act] of cases) {
      const { worker, bridge, seen } = start();
      act(worker);
      expect(bridge.status.state, expected).toBe('failed');
      expect(bridge.status.state === 'failed' && bridge.status.reason).toContain(expected);
      expect(worker.terminated).toBe(true);
      expect(seen).toHaveLength(1);
    }
  });

  it('keeps waiting while a long recovery reports progress beyond the deadline', async () => {
    const { worker, bridge, seen } = start();
    const step = HANDSHAKE_TIMEOUT_MS - 1;
    const total = 200_000;
    let done = 0;
    while (done < total) {
      vi.advanceTimersByTime(step);
      worker.reply({ type: 'recovering', done: String(done), total: String(total) });
      expect(bridge.status).toEqual({
        state: 'recovering',
        done: String(done),
        total: String(total),
      });
      done += 50_000;
    }
    // Far beyond one deadline in total, yet still alive.
    expect(4 * step).toBeGreaterThan(3 * HANDSHAKE_TIMEOUT_MS);
    expect(await bridge.request({ type: 'go_live' })).toMatchObject({
      code: 'internal',
      message: 'core is recovering',
    });
    expect(worker.sent).toHaveLength(1);
    vi.advanceTimersByTime(step);
    worker.reply(ready);
    expect(bridge.status.state).toBe('ready');
    expect(seen.map((s) => s.state)).toEqual([
      'recovering',
      'recovering',
      'recovering',
      'recovering',
      'ready',
    ]);
    vi.advanceTimersByTime(10 * HANDSHAKE_TIMEOUT_MS);
    expect(bridge.status.state).toBe('ready');
    expect(worker.terminated).toBe(false);
  });

  it('fails a recovery that stops making progress', async () => {
    const { worker, bridge } = start();
    worker.reply({ type: 'recovering', done: '0', total: '10' });
    vi.advanceTimersByTime(HANDSHAKE_TIMEOUT_MS - 1);
    worker.reply({ type: 'recovering', done: '5', total: '10' });
    vi.advanceTimersByTime(HANDSHAKE_TIMEOUT_MS - 1);
    expect(bridge.status.state).toBe('recovering');
    vi.advanceTimersByTime(1);
    expect(bridge.status).toEqual({
      state: 'failed',
      reason: `saved session recovery stalled for ${HANDSHAKE_TIMEOUT_MS / 1000} s`,
    });
    expect(worker.terminated).toBe(true);
    // A late ready from a stalled worker does not revive the session.
    worker.reply(ready);
    expect(bridge.status.state).toBe('failed');
    expect(await bridge.request({ type: 'go_live' })).toMatchObject({ code: 'internal' });
  });

  it('fails on recovery progress after the handshake', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'go_live' });
    worker.reply({ type: 'recovering', done: '1', total: '1' });
    expect(bridge.status).toEqual({
      state: 'failed',
      reason: 'core sent an unexpected recovering event',
    });
    expect(await pending).toMatchObject({ type: 'error', code: 'internal' });
    expect(worker.terminated).toBe(true);
  });

  it('stops the writer on an internal error after ready and ignores a later event', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'advance', ticks: 1 });
    const message = 'Session stopped. No new changes acknowledged. QuotaExceededError';
    worker.reply({ type: 'error', code: 'internal', message });
    expect(bridge.status).toEqual({ state: 'failed', reason: message });
    expect(worker.terminated).toBe(true);
    expect(await pending).toMatchObject({
      type: 'error',
      code: 'internal',
      message,
    });
    worker.reply({ type: 'scene', update: { ...emptyScene, replace: false } });
    worker.onerror?.({ message: 'terminated' } as ErrorEvent);
    expect(bridge.status).toEqual({ state: 'failed', reason: message });
    expect(await bridge.request({ type: 'advance', ticks: 1 })).toMatchObject({
      code: 'internal',
      message: 'core is failed',
    });
    expect(worker.sent.filter((m) => m.type === 'advance')).toHaveLength(1);
  });

  it('keeps a refused command dismissible while the core stays ready', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'advance', ticks: 1 });
    worker.reply({ type: 'error', code: 'rejected', message: 'outside the site' });
    expect(await pending).toEqual({
      type: 'error',
      code: 'rejected',
      message: 'outside the site',
    });
    expect(bridge.status.state).toBe('ready');
    expect(worker.terminated).toBe(false);
  });

  it('fails when the core repeats the handshake after ready', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'go_live' });
    worker.reply({
      type: 'incompatible',
      core_protocol: PROTOCOL_VERSION,
      ui_protocol: PROTOCOL_VERSION,
    });
    expect(bridge.status).toEqual({
      state: 'failed',
      reason: 'core sent an unexpected incompatible event',
    });
    expect(worker.terminated).toBe(true);
    expect(await pending).toMatchObject({ type: 'error', code: 'internal' });
  });

  it('dispose terminates the worker and silences listeners', () => {
    const { worker, bridge, seen } = start();
    bridge.dispose();
    expect(worker.terminated).toBe(true);
    vi.advanceTimersByTime(HANDSHAKE_TIMEOUT_MS);
    expect(seen).toEqual([]);
  });

  it('dispose fails a request that is still pending', async () => {
    const { worker, bridge } = start();
    worker.reply(ready);
    const pending = bridge.request({ type: 'advance', ticks: 1 });
    bridge.dispose();
    expect(await pending).toMatchObject({
      type: 'error',
      code: 'internal',
      message: 'core stopped',
    });
  });

  it('unsubscribes, rejects a hello answered with the wrong event, and a late ready', () => {
    const { worker, bridge } = start();
    const seen: CoreStatus[] = [];
    const stop = bridge.subscribe((status) => {
      seen.push(status);
    });
    stop();
    worker.reply({ type: 'scene', update: emptyScene });
    expect(bridge.status.state).toBe('failed');
    expect(seen).toEqual([]);
    if (bridge.status.state === 'failed') {
      expect(bridge.status.reason).toContain('scene');
    }

    const again = start();
    again.worker.reply(ready);
    again.worker.reply(ready);
    expect(again.bridge.status.state).toBe('failed');
    again.worker.onerror?.({ message: '' } as ErrorEvent);
  });
});
