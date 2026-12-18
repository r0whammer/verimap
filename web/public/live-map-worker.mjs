// A new worker for each channel (and mode) keeps the live site separate from the demo journal.
import init, { LiveIngest, coreBuild } from './verimap_core.js';
import {
  BUDGET,
  FORMAT,
  VERSION,
  batchBytes,
  openWalk,
  readBatches,
  readHead,
  storageReason,
  writeWalk,
} from './live-walk-store.mjs';

// The handler is installed before WASM loads, so no message is dispatched
// without one; messages are processed in order once it has loaded.
//
// Messages: { type: 'init', mode: 'local' | 'gps', save } first, then
// { type: 'messages', messages: [...] } and { type: 'depth', frame }. Every
// message is offered to the Rust session's bounded inbox as soon as it
// arrives (docs/live-ingest.md#bounded-inbox), and each depth frame to its
// keep-only-latest depth slot. At most one batch, or else one depth frame, is
// drained per task, so a slow drain backs input up in Rust, where it is shed
// by meaning and counted, not in this worker. Each answer carries `acked` and
// `depthAcked`: messages and depth frames taken off the transport so far.
//
// { type: 'init', restore: true } instead re-executes the saved walk
// (docs/live-ingest.md#saved-walk) and accepts no input.
const ready = init();
let ingest;
let acked = 0;
let depthAcked = 0;
let scheduled = false;
let queue = Promise.resolve();
// Offers since the last drain, kept while recording map inputs or saving:
// one drain step is these offers and the scene hash after the drain.
let offers;
// The viewer only retains complete drains from an explicitly armed session.
let tracing = false;
let saver;
// A restored walk is read-only: input after init is ignored.
let readOnly = false;

function fail() {
  saver?.stop('off');
  globalThis.postMessage({ type: 'error', code: 'map core unavailable' });
}

function randomWalk() {
  const bytes = new Uint8Array(16);
  globalThis.crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, '0')).join('');
}

// Saves drain steps for one walk. `hold` keeps them in memory, unsaved, until
// the viewer says whether they may replace an earlier saved walk. Only one
// write is in flight; steps that drain meanwhile go in the next batch. The
// viewer is told what is durable only after a transaction completes.
function createSaver(mode, { state, before }) {
  const walk = randomWalk();
  const startedAt = Date.now();
  let db;
  let head = null; // Durable head of this walk once its first batch is written.
  let expected = before ?? null; // Head the first write replaces.
  let steps = [];
  let stepBytes = 0;
  let eventsFrom = 0;
  let drains = 0;
  let depthFrames = 0;
  let writing = false;
  let reason;
  const report = (extra = {}) =>
    globalThis.postMessage({ type: 'save', state, head, reason, held: steps.length, ...extra });
  function stop(next, why) {
    state = next;
    reason = why;
    steps = [];
    stepBytes = 0;
    if (next === 'off') db?.close();
    report();
  }
  async function flush() {
    if (state !== 'save' || writing || !steps.length) return;
    writing = true;
    const batch = { steps, events: ingest.journalSince(eventsFrom) };
    const bytes = (head?.bytes ?? 0) + batchBytes(batch);
    const after = {
      format: FORMAT,
      version: VERSION,
      walk,
      mode,
      core: coreBuild(),
      batches: (head?.batches ?? 0) + 1,
      drains: drains,
      events: ingest.journalLen(),
      depthFrames,
      bytes,
      hash: batch.steps.at(-1).hash,
      startedAt,
      savedAt: Date.now(),
    };
    steps = [];
    stepBytes = 0;
    eventsFrom = after.events;
    try {
      if (bytes > BUDGET) {
        stop('full', 'The 32 MiB saved-walk limit is reached.');
        return;
      }
      db ??= await openWalk();
      await writeWalk(db, {
        before: head ?? expected,
        after,
        batches: [batch],
        replace: !head,
      });
      head = after;
      // Saving may have been stopped while this batch was written.
      report(state === 'save' ? { state: steps.length ? 'saving' : 'saved' } : {});
    } catch (error) {
      stop('failed', storageReason(error));
    } finally {
      writing = false;
    }
    void flush();
  }
  return {
    add(step) {
      if (state !== 'save' && state !== 'hold') return;
      drains += 1;
      depthFrames += step.offers.filter((o) => typeof o === 'string').length;
      steps.push(step);
      stepBytes += JSON.stringify(step).length;
      if (stepBytes > BUDGET) stop('full', 'The 32 MiB saved-walk limit is reached.');
      else if (state === 'save') void flush();
      else report();
    },
    // From hold: save (replacing `before`). From hold or save: stop saving;
    // what was already written stays saved.
    set(next, before, why) {
      if (next === 'save' && state === 'hold') {
        expected = before ?? null;
        state = 'save';
        report({ state: 'saving' });
        void flush();
      } else if (next === 'off' && (state === 'hold' || state === 'save')) {
        stop('off', String(why ?? 'Saving stopped.').slice(0, 200));
      }
    },
    stop,
    report: () => report(),
    active: () => state === 'save' || state === 'hold',
  };
}

function step() {
  const current = offers;
  offers = tracing || saver?.active() ? [] : undefined;
  return current && { offers: current, hash: JSON.parse(ingest.status()).state_hash };
}

function drain() {
  scheduled = false;
  try {
    const answer = JSON.parse(ingest.drain());
    const done = step();
    if (done && tracing) answer.trace = done;
    answer.acked = acked;
    answer.depthAcked = depthAcked;
    globalThis.postMessage(answer);
    if (done) saver?.add(done);
    if (ingest.hasPending()) schedule();
  } catch {
    fail();
  }
}

function schedule() {
  if (scheduled) return;
  scheduled = true;
  setTimeout(drain, 0);
}

// Same bounds as web/scripts/replay-map-inputs.mjs.
function validOffer(offer) {
  return typeof offer === 'string'
    ? offer.length <= 131072
    : Array.isArray(offer) &&
        offer.length > 0 &&
        offer.length <= 256 &&
        offer.every((s) => typeof s === 'string' && s.length <= 2048);
}

// Re-executes every saved drain step in a fresh session and requires the
// same scene hash after each drain and the same committed events per batch.
// Answers are posted as they are produced, so the viewer draws the restored
// map through its usual path.
async function restore() {
  let db;
  try {
    db = await openWalk();
  } catch (error) {
    throw Error(storageReason(error), { cause: error });
  }
  try {
    const head = await readHead(db);
    if (!head) throw Error('No saved walk.');
    if (head.core !== coreBuild())
      throw Error(
        'It was saved by map core build ' +
          head.core +
          '; this page runs ' +
          coreBuild() +
          '. Download its inputs or discard it.',
      );
    ingest = head.mode === 'gps' ? new LiveIngest() : LiveIngest.local();
    globalThis.postMessage({ type: 'ready', mode: head.mode, restoring: head });
    let key = 1;
    let bytes = 0;
    let drains = 0;
    let events = 0;
    let hash = null;
    let reported = Date.now();
    while (key <= head.batches) {
      const page = await readBatches(db, key, 32);
      if (!page.length) throw Error('A saved batch is missing.');
      for (const batch of page) {
        if (
          !Array.isArray(batch?.steps) ||
          !batch.steps.length ||
          typeof batch.events !== 'string' ||
          (bytes += batchBytes(batch)) > head.bytes
        )
          throw Error('A saved batch is damaged.');
        for (const { offers: saved, hash: expected } of batch.steps) {
          if (!Array.isArray(saved) || saved.length > 4098 || !saved.every(validOffer))
            throw Error('A saved batch is damaged.');
          if (!saved.length && !ingest.hasPending()) throw Error('A saved batch is damaged.');
          for (const offer of saved) {
            if (typeof offer === 'string') ingest.offerDepth(offer);
            else ingest.offer(offer);
          }
          const answer = JSON.parse(ingest.drain());
          hash = JSON.parse(ingest.status()).state_hash;
          if (hash !== expected)
            throw Error('Re-executing it gave a different map (step ' + drains + ').');
          drains += 1;
          globalThis.postMessage(answer);
        }
        if (ingest.journalSince(events) !== batch.events)
          throw Error('Re-executing it committed different events.');
        events = ingest.journalLen();
        key += 1;
        if (Date.now() - reported > 250) {
          reported = Date.now();
          globalThis.postMessage({ type: 'restoring', done: key - 1, total: head.batches });
        }
      }
    }
    if (
      bytes !== head.bytes ||
      drains !== head.drains ||
      events !== head.events ||
      hash !== head.hash
    )
      throw Error('The saved walk does not match its summary.');
    globalThis.postMessage({ type: 'restored', head });
  } finally {
    db.close();
  }
}

globalThis.onmessage = ({ data }) => {
  queue = queue
    .then(async () => {
      await ready;
      if (data?.type === 'init' && data.restore === true) {
        if (ingest) return;
        readOnly = true;
        try {
          await restore();
        } catch (error) {
          globalThis.postMessage({ type: 'restore-failed', reason: error.message });
        }
        return;
      }
      if (readOnly) return;
      if (!ingest) {
        const mode = data?.mode === 'gps' ? 'gps' : 'local';
        ingest = mode === 'gps' ? new LiveIngest() : LiveIngest.local();
        tracing = data?.trace === true;
        const save = data?.save;
        if (save?.state === 'save' || save?.state === 'hold') {
          saver = createSaver(mode, save);
          saver.report();
        } else globalThis.postMessage({ type: 'save', state: 'off', reason: save?.reason });
        if (tracing || saver) offers = [];
        globalThis.postMessage({ type: 'ready', mode });
        return;
      }
      if (data?.type === 'stop-trace') {
        tracing = false;
        return;
      }
      if (data?.type === 'save') {
        saver?.set(data.state, data.before, data.reason);
        return;
      }
      if (data?.type === 'depth') {
        offers?.push(String(data.frame));
        ingest.offerDepth(String(data.frame));
        depthAcked += 1;
      } else {
        const messages = Array.isArray(data?.messages) ? data.messages : [];
        offers?.push(messages);
        ingest.offer(messages);
        acked += messages.length;
      }
      schedule();
    })
    .catch(fail);
};
