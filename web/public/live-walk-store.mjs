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

function same(head, expected) {
  return (
    (head?.walk ?? null) === (expected?.walk ?? null) &&
    (head?.batches ?? 0) === (expected?.batches ?? 0) &&
    (head?.bytes ?? 0) === (expected?.bytes ?? 0)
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
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(refused ?? tx.error ?? Error('Saving the walk was aborted.'));
    read.onsuccess = () => {
      try {
        if (!same(read.result, before))
          throw Error('The saved walk changed in another tab. Reload to continue.');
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
 * Removes the saved walk if the slot still holds `expected`; with
 * `expected` undefined (a damaged slot), unconditionally.
 */
export function clearWalk(db, expected) {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    const store = tx.objectStore(STORE);
    const read = store.get(0);
    let refused;
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(refused ?? tx.error ?? Error('Discarding the walk was aborted.'));
    read.onsuccess = () => {
      if (expected !== undefined && !same(read.result, expected)) {
        refused = Error('The saved walk changed in another tab. Reload to continue.');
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

/** The stored head, or null when the slot is empty. Throws if malformed. */
export async function readHead(db) {
  const head = await request(db, (store) => store.get(0));
  if (head === undefined) return null;
  if (!validHead(head)) throw Error('The saved walk has an unsupported or damaged format.');
  return head;
}

/** Batches `from`..`from + limit - 1` (keys start at 1). */
export function readBatches(db, from, limit) {
  return request(db, (store) => store.getAll(IDBKeyRange.bound(from, from + limit - 1), limit));
}
