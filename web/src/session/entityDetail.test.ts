import { describe, expect, it } from 'vitest';
import type { EntityDetailDto } from '../generated/protocol.ts';
import { detailFor, detailViewKey, requestDetail, type DetailView } from './entityDetail.ts';

function detail(id: string, unresolvedAt: string[]): EntityDetailDto {
  return {
    entity: {
      id,
      class: 'vehicle',
      position: { x_mm: 0, y_mm: 0, z_mm: 0 },
      sigma_mm: 1500,
      confidence_bp: 9000,
      freshness: 'active',
      last_observed_tick: '20',
      revision: '30',
      source: { source_id: 'sim-detector-1', sequence: '9' },
    },
    history: [],
    unresolved: unresolvedAt.map((tick) => ({
      acquired_tick: tick,
      received_tick: tick,
      confidence_bp: 8000,
      local_track: 1,
      source_id: 'sim-detector-1',
      source_session: 1,
    })),
  };
}

function view(tick: string, mode: DetailView['mode'] = 'review', sequence = '50'): DetailView {
  return { id: 'trk:1', mode, tick, sequence };
}

/** A promise settled by the test, standing in for a slow worker. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

describe('entity detail', () => {
  it('keys answers by entity, mode, tick and sequence', () => {
    const keys = new Set(
      [view('27'), view('26'), view('27', 'live'), view('27', 'review', '51')].map(detailViewKey),
    );
    expect(keys.size).toBe(4);
    expect(detailViewKey(view('27'))).toBe(detailViewKey(view('27')));
  });

  it('hides the tick-27 answer after seeking to 26 while inspect is pending', async () => {
    const at27 = await requestDetail(() => Promise.resolve(detail('trk:1', ['27'])), view('27'));
    expect(detailFor(at27, view('27'))?.unresolved).toHaveLength(1);

    const slow = deferred<EntityDetailDto | null>();
    const pending = requestDetail(() => slow.promise, view('26'));
    // Still showing nothing for tick 26, not the tick-27 report.
    expect(detailFor(at27, view('26'))).toBeNull();
    expect(detailFor(at27, view('27', 'live'))).toBeNull();
    slow.resolve(detail('trk:1', []));
    const at26 = await pending;
    expect(detailFor(at26, view('26'))?.unresolved).toEqual([]);
    // A late answer for the old view does not apply to the new one.
    expect(detailFor(at27, view('26'))).toBeNull();
  });

  it('shows nothing when the inspect for the new view fails', async () => {
    const failing = deferred<EntityDetailDto | null>();
    const rejected = requestDetail(() => failing.promise, view('26'));
    failing.reject(new Error('worker gone'));
    const answer = await rejected;
    expect(answer).toEqual({ key: detailViewKey(view('26')), detail: null });
    expect(detailFor(answer, view('26'))).toBeNull();

    const refused = await requestDetail(() => Promise.resolve(null), view('26'));
    expect(detailFor(refused, view('26'))).toBeNull();
  });

  it('shows nothing without a view, an answer, or for another entity', async () => {
    const answer = await requestDetail(() => Promise.resolve(detail('trk:2', [])), view('27'));
    expect(detailFor(answer, null)).toBeNull();
    expect(detailFor(null, view('27'))).toBeNull();
    expect(detailFor(answer, view('27'))).toBeNull();
  });
});
