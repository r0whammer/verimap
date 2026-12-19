// A new worker for each channel (and mode) keeps the live site separate from the demo journal.
import init, { LiveIngest } from './verimap_core.js';

// The handler is installed before WASM loads, so no message is dispatched
// without one; messages are processed in order once it has loaded.
//
// Messages: { type: 'init', mode: 'local' | 'gps' } first, then
// { type: 'messages', messages: [...] } and { type: 'depth', frame }. Every
// message is offered to the Rust session's bounded inbox as soon as it
// arrives (docs/live-ingest.md#bounded-inbox), and each depth frame to its
// keep-only-latest depth slot. At most one batch, or else one depth frame, is
// drained per task, so a slow drain backs input up in Rust, where it is shed
// by meaning and counted, not in this worker. Each answer carries `acked` and
// `depthAcked`: messages and depth frames taken off the transport so far.
// { type: 'export-walk' } answers { type: 'walk', archive, hash, chunks } or
// { type: 'walk', error }: the Rust session writes the file from its
// committed journal (docs/live-ingest.md#walk-export).
const ready = init();
let ingest;
let acked = 0;
let depthAcked = 0;
let scheduled = false;
let queue = Promise.resolve();
// Preserve offer/drain ordering, including shedding and depth replacement.
// The viewer only retains complete drains from an explicitly armed session.
let trace;

function fail() {
  globalThis.postMessage({ type: 'error', code: 'map core unavailable' });
}

function drain() {
  scheduled = false;
  try {
    const answer = JSON.parse(ingest.drain());
    if (trace) {
      answer.trace = { offers: trace, hash: JSON.parse(ingest.status()).state_hash };
      trace = [];
    }
    answer.acked = acked;
    answer.depthAcked = depthAcked;
    globalThis.postMessage(answer);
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

globalThis.onmessage = ({ data }) => {
  queue = queue
    .then(async () => {
      await ready;
      if (!ingest) {
        const mode = data?.mode === 'gps' ? 'gps' : 'local';
        ingest = mode === 'gps' ? new LiveIngest() : LiveIngest.local();
        if (data?.trace === true) trace = [];
        globalThis.postMessage({ type: 'ready', mode });
        return;
      }
      if (data?.type === 'stop-trace') {
        trace = undefined;
        return;
      }
      if (data?.type === 'export-walk') {
        try {
          const archive = ingest.exportWalk();
          const hash = JSON.parse(ingest.status()).state_hash;
          globalThis.postMessage({ type: 'walk', archive, hash, chunks: ingest.chunkCount() });
        } catch (error) {
          globalThis.postMessage({ type: 'walk', error: String(error) });
        }
        return;
      }
      if (data?.type === 'depth') {
        trace?.push(String(data.frame));
        ingest.offerDepth(String(data.frame));
        depthAcked += 1;
      } else {
        const messages = Array.isArray(data?.messages) ? data.messages : [];
        trace?.push(messages);
        const queued = ingest.offer(messages);
        if (data.type === 'visibility' && !queued) {
          globalThis.postMessage({
            type: 'error',
            code: 'visibility change refused by full inbox',
          });
          return;
        }
        acked += messages.length;
      }
      schedule();
    })
    .catch(fail);
};
