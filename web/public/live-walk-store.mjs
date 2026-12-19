/* global indexedDB, IDBKeyRange */
// The saved live walk: one slot per browser origin, in IndexedDB database
// `verimap-live` v1, store `walk`, separate from the demo journal (`verimap`).
// Key 0 is the head; keys 1..batches hold the batches. Like the demo journal
// (docs/live-ingest.md#saved-walk) a batch keeps the deterministic inputs
// (the map worker's drain steps) and the events Rust committed while
// processing them, and every write checks the head it expects, in the same
// transaction, so a second tab cannot interleave batches.
export const DB_NAME = 'verimap-live';
export const STORE = 'walk';
export const FORMAT = 'verimap-live-walk';
export const VERSION = 1;
// Same limit as the map-input recording, so a saved walk always fits one.
export const BUDGET = 32 * 1024 * 1024;

const encoder = new TextEncoder();

/** Bytes counted against the budget for one batch. */
export function batchBytes(batch) {
  return encoder.encode(JSON.stringify(batch.steps)).length + encoder.encode(batch.events).length;
}

/** Whether `head` is a well-formed head of this format. */
export function validHead(head) {
  const count = (n) => Number.isSafeInteger(n) && n >= 0;
  return (
    head?.format === FORMAT &&
    head.version === VERSION &&
    typeof head.walk === 'string' &&
    /^[0-9a-f]{32}$/.test(head.walk) &&
    ['gps', 'local'].includes(head.mode) &&
    typeof head.core === 'string' &&
    count(head.batches) &&
    count(head.drains) &&
    count(head.events) &&
    count(head.depthFrames) &&
    count(head.bytes) &&
    head.bytes <= BUDGET &&
    // Each batch has at least one drain step and each step serializes to
    // more than one byte, so the budget also bounds the counts.
    head.batches <= head.drains &&
    head.drains <= head.bytes &&
    count(head.savedAt) &&
    (head.hash === null || typeof head.hash === 'string')
  );
}

/** A readable reason for a failed IndexedDB operation. */
export function storageReason(error) {
  const name = error?.name ?? '';
  if (name === 'QuotaExceededError') return 'Browser storage is full (quota exceeded).';
  if (name === 'InvalidStateError' || name === 'UnknownError')
    return 'Browser storage is unavailable (' + name + ').';
  return error?.message || 'Browser storage failed.';
}

export function openWalk() {
  return new Promise((resolve, reject) => {
    let open;
    try {
      open = indexedDB.open(DB_NAME, VERSION);
    } catch (error) {
      reject(error);
      return;
    }
    open.onupgradeneeded = () => open.result.createObjectStore(STORE);
    open.onblocked = () => reject(Error('Close other live viewer tabs and reload.'));
    open.onerror = () => reject(open.error ?? Error('Could not open browser storage.'));
    open.onsuccess = () => {
      const db = open.result;
      db.onversionchange = () => db.close();
      resolve(db);
    };
  });
}

/** BroadcastChannel on which every committed change of the slot is announced. */
export const CHANNEL = 'verimap-live-walk';

// Tells the other pages and workers of this origin that the slot changed:
// `{ walk }` names the walk now saved, or is null after a discard. Pages
// re-read the slot rather than trust the message.
function announce(walk) {
  try {
    const channel = new BroadcastChannel(CHANNEL);
    channel.postMessage({ walk });
    channel.close();
  } catch {
    // No BroadcastChannel: pages still re-read the slot when shown again.
  }
}

/** A refused write or discard: the slot no longer holds the expected head. */
export function conflict() {
  const error = Error('The saved walk changed in another tab. Reload to continue.');
  error.conflict = true;
  return error;
}

// Bytes of an ArrayBuffer or of a view of one.
const bytesOf = (value) =>
  ArrayBuffer.isView(value)
    ? new Uint8Array(value.buffer, value.byteOffset, value.byteLength)
    : new Uint8Array(value);

/**
 * Structural equality of two stored (structured-clone) values, used for a
 * damaged head, which has no fields this format can rely on. Every kind of
 * value is compared by its contents: Map and Set entries in order (a clone
 * keeps insertion order), dates and boxed primitives by value, buffers and
 * typed arrays byte for byte. A value whose contents cannot be read here
 * (Blob, File, ImageData, …) never equals another, so a discard checked
 * against it is refused rather than allowed on a guess.
 */
export function equal(a, b, seen = new Map()) {
  if (Object.is(a, b)) return true;
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false;
  const tag = Object.prototype.toString.call(a);
  if (tag !== Object.prototype.toString.call(b)) return false;
  // A clone may be cyclic: a pair already under comparison is decided by
  // the comparison in progress.
  if (seen.get(a) === b) return true;
  seen.set(a, b);
  const same = (x, y) => equal(x, y, seen);
  switch (tag) {
    case '[object Object]':
    case '[object Array]': {
      const keys = Object.keys(a);
      return (
        keys.length === Object.keys(b).length &&
        keys.every((key) => Object.hasOwn(b, key) && same(a[key], b[key]))
      );
    }
    case '[object Map]':
    case '[object Set]': {
      if (a.size !== b.size) return false;
      const right = [...b.entries()];
      return [...a.entries()].every(
        ([key, value], i) => same(key, right[i][0]) && same(value, right[i][1]),
      );
    }
    case '[object Date]':
    case '[object Number]':
    case '[object String]':
    case '[object Boolean]':
    case '[object BigInt]':
      return Object.is(a.valueOf(), b.valueOf());
    case '[object RegExp]':
      return a.source === b.source && a.flags === b.flags;
    case '[object Error]':
      return a.name === b.name && a.message === b.message && same(a.cause, b.cause);
    default: {
      if (!(a instanceof ArrayBuffer || ArrayBuffer.isView(a))) return false;
      const [x, y] = [bytesOf(a), bytesOf(b)];
      return x.length === y.length && x.every((byte, i) => byte === y[i]);
    }
  }
}

// Whether the stored head is the one a writer last saw: null for an empty
// slot, a valid head (same walk, batch count and bytes), or `{ damaged, raw }`
// for a head this page could not read, which must be exactly the same value.
function same(head, expected) {
  if (expected?.damaged) return head !== undefined && equal(head, expected.raw);
  if (!expected) return head === undefined;
  return (
    validHead(head) &&
    head.walk === expected.walk &&
    head.batches === expected.batches &&
    head.bytes === expected.bytes
  );
}

/**
 * Writes `batches` after `before` (the head this writer last saw, or null
 * for an empty slot) and makes `after` the head, in one transaction. With
 * `replace` the slot is cleared first, which starts a new walk. Rejects,
 * writing nothing, if the stored head is not `before`.
 */
export function writeWalk(db, { before, after, batches, replace }) {
  return new Promise((resolve, reject) => {
    let tx;
    try {
      tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    } catch (error) {
      reject(error);
      return;
    }
    const store = tx.objectStore(STORE);
    const read = store.get(0);
    let refused;
    tx.oncomplete = () => {
      announce(after.walk);
      resolve();
    };
    tx.onabort = () => reject(refused ?? tx.error ?? Error('Saving the walk was aborted.'));
    read.onsuccess = () => {
      try {
        if (!same(read.result, before)) throw conflict();
        if (replace) store.clear();
        let key = replace ? 0 : (before?.batches ?? 0);
        for (const batch of batches) store.add(batch, ++key);
        store.put(after, 0);
      } catch (error) {
        refused = error;
        tx.abort();
      }
    };
  });
}

/**
 * Removes the saved walk if the slot still holds `expected` (a head, or
 * `{ damaged, raw }` for a damaged one), checked in the same transaction.
 */
export function clearWalk(db, expected) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    const store = tx.objectStore(STORE);
    const read = store.get(0);
    let refused;
    tx.oncomplete = () => {
      announce(null);
      resolve();
    };
    tx.onabort = () => reject(refused ?? tx.error ?? Error('Discarding the walk was aborted.'));
    read.onsuccess = () => {
      if (!same(read.result, expected)) {
        refused = conflict();
        tx.abort();
      } else store.clear();
    };
  });
}

function request(db, run) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE);
    const read = run(tx.objectStore(STORE));
    tx.oncomplete = () => resolve(read.result);
    tx.onabort = () => reject(tx.error ?? Error('Reading the saved walk failed.'));
  });
}

/** The stored head value as it is; undefined when the slot is empty. */
export function readRawHead(db) {
  return request(db, (store) => store.get(0));
}

/** Number of records in the slot: the head and its batches. */
export function countRecords(db) {
  return request(db, (store) => store.count());
}

/** The stored head, or null when the slot is empty. Throws if malformed. */
export async function readHead(db) {
  const head = await readRawHead(db);
  if (head === undefined) return null;
  if (!validHead(head)) throw Error('The saved walk has an unsupported or damaged format.');
  return head;
}

/** Batches `from`..`from + limit - 1` (keys start at 1). */
export function readBatches(db, from, limit) {
  return request(db, (store) => store.getAll(IDBKeyRange.bound(from, from + limit - 1), limit));
}
