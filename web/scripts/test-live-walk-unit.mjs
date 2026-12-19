// Saved-walk comparisons (docs/live-ingest.md#saved-walk) that need no
// browser: structural equality of a damaged head, and how the panel
// reconciles what it believes with what the slot holds.
import assert from 'node:assert/strict';
import { equal, FORMAT, VERSION } from '../public/live-walk-store.mjs';
import { describeWalk, reconcile, slot } from '../public/live-walk.mjs';

// equal: every kind of stored value is compared by its contents.
const pairs = [
  [new Map([['a', 1]]), new Map([['a', 2]])],
  [new Map([['a', 1]]), new Map([['b', 1]])],
  [
    new Map([['a', 1]]),
    new Map([
      ['a', 1],
      ['b', 2],
    ]),
  ],
  [new Set([1, 2]), new Set([1, 3])],
  [new Set([{ x: 1 }]), new Set([{ x: 2 }])],
  [new Date(1), new Date(2)],
  [new Uint8Array([1, 2]), new Uint8Array([1, 3])],
  [new Uint8Array([1, 2]), new Uint8Array([1, 2, 0])],
  [new Uint8Array([1, 2, 3]).subarray(1), new Uint8Array([1, 2])],
  [new Float64Array([1]), new Uint8Array(8)],
  [Uint8Array.of(1).buffer, Uint8Array.of(2).buffer],
  [new DataView(Uint8Array.of(1).buffer), new DataView(Uint8Array.of(2).buffer)],
  [/a/g, /a/i],
  [/a/, /b/],
  [Object(1), Object(2)],
  [Object('a'), Object('b')],
  [Object(true), Object(false)],
  [Object(1n), Object(2n)],
  [Error('a'), Error('b')],
  [new TypeError('a'), new RangeError('a')],
  [Error('a', { cause: 1 }), Error('a', { cause: 2 })],
  [{ a: 1 }, { a: 1, b: 2 }],
  [{ a: 1 }, { b: 1 }],
  (() => {
    const sparse = [];
    sparse[0] = 1;
    sparse[2] = 3;
    return [sparse, [1, undefined, 3]];
  })(),
  [[1], { 0: 1 }],
  [{ a: new Map() }, { a: new Set() }],
  [new Blob(['a']), new Blob(['a'])],
  [1, '1'],
  [null, {}],
  [{}, null],
];
for (const [a, b] of pairs) {
  assert.equal(equal(a, b), false, `${String(a)} vs ${String(b)}`);
  assert.equal(equal(b, a), false, `${String(b)} vs ${String(a)}`);
}
const same = [
  [new Map([[{ k: 1 }, [1, 2]]]), new Map([[{ k: 1 }, [1, 2]]])],
  [new Set(['a', new Date(5)]), new Set(['a', new Date(5)])],
  [new Date(NaN), new Date(NaN)],
  [new Uint8Array([9, 1, 2]).subarray(1), new Uint8Array([1, 2])],
  [Float64Array.of(NaN), Float64Array.of(NaN)],
  [Uint8Array.of(7).buffer, Uint8Array.of(7).buffer],
  [/a/g, /a/g],
  [Object(0), Object(0)],
  [Error('a', { cause: { x: [1] } }), Error('a', { cause: { x: [1] } })],
  [
    { a: [1, { b: 'c' }], d: null },
    { d: null, a: [1, { b: 'c' }] },
  ],
  [NaN, NaN],
];
for (const [a, b] of same) assert.ok(equal(a, b), String(a));
assert.equal(equal(0, -0), false);
// Cyclic clones compare by contents and terminate.
const cycle = () => {
  const node = { name: 'n', map: new Map() };
  node.map.set('self', node);
  return node;
};
assert.ok(equal(cycle(), cycle()));
const other = cycle();
other.name = 'm';
assert.equal(equal(cycle(), other), false);

// slot: what the panel keeps for a stored head.
const head = (walk, batches = 1) => ({
  format: FORMAT,
  version: VERSION,
  walk: walk.repeat(32),
  mode: 'local',
  core: 'test',
  batches,
  drains: batches,
  events: 3,
  depthFrames: 1,
  bytes: 2048 * batches,
  hash: null,
  startedAt: 0,
  savedAt: 0,
});
assert.equal(slot(undefined), null);
assert.equal(slot(head('a')).walk, 'a'.repeat(32));
assert.deepEqual(slot({ ...head('a'), version: 999 }), {
  damaged: true,
  raw: { ...head('a'), version: 999 },
});

// reconcile: discards, replacements and newer batches of the same walk.
const A = head('a');
const A2 = head('a', 2);
const B = head('b');
const broken = slot({ version: 999, extra: new Map([['x', 1]]) });
const mine = A.walk;
assert.deepEqual(reconcile(A, null), { stored: null, changed: true, lost: false });
assert.deepEqual(reconcile(null, null), { stored: null, changed: false, lost: false });
assert.deepEqual(reconcile(null, B), { stored: B, changed: true, lost: false });
assert.deepEqual(reconcile(A, B), { stored: B, changed: true, lost: false });
assert.deepEqual(reconcile(A, A2), { stored: A2, changed: false, lost: false });
assert.deepEqual(reconcile(A2, A), { stored: A2, changed: false, lost: false });
assert.deepEqual(reconcile(A, broken), { stored: broken, changed: true, lost: false });
assert.deepEqual(reconcile(broken, null), { stored: null, changed: true, lost: false });
assert.deepEqual(reconcile(broken, slot({ version: 999, extra: new Map([['x', 1]]) })), {
  stored: broken,
  changed: false,
  lost: false,
});
// The same damaged shape with different Map contents is a different value.
assert.equal(reconcile(broken, slot({ version: 999, extra: new Map([['x', 2]]) })).changed, true);
// This page's map loses what it wrote when the slot no longer holds its walk.
assert.equal(reconcile(A, null, { mine, written: true }).lost, true);
assert.equal(reconcile(A, B, { mine, written: true }).lost, true);
assert.equal(reconcile(A, broken, { mine, written: true }).lost, true);
assert.equal(reconcile(A, A2, { mine, written: true }).lost, false);
// Before its first write there is nothing of its own to lose.
assert.equal(reconcile(B, null, { mine, written: false }).lost, false);
// Its own first write, read before its report: the same walk, not lost.
assert.deepEqual(reconcile(null, A, { mine, written: false }), {
  stored: A,
  changed: true,
  lost: false,
});

assert.match(describeWalk({ ...A, savedAt: 0 }, 30_000), /Indoor \(local\) · 3 events/);
console.log('Saved-walk unit tests passed.');
