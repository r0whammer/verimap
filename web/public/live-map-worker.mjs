// A new worker for each channel (and mode) keeps the live site separate from the demo journal.
import init, { LiveIngest } from './verimap_core.js';

// The handler is installed before WASM loads, so no message is dispatched
// without one; messages are processed in order once it has loaded.
//
// Messages: { type: 'init', mode: 'local' | 'gps' } first, then
// { type: 'messages', messages: [...] }. Every message is offered to the Rust
// session's bounded inbox as soon as it arrives (docs/live-ingest.md#bounded-inbox),
// and at most one batch is drained per task, so a slow drain backs messages
// up in Rust, where they are shed by meaning and counted, not in this worker.
// Each answer carries `acked`: messages taken off the transport so far.
const ready = init();
let ingest;
let acked = 0;
let scheduled = false;
let queue = Promise.resolve();

function fail() {
  globalThis.postMessage({ type: 'error', code: 'map core unavailable' });
}

function drain() {
  scheduled = false;
  try {
    const answer = JSON.parse(ingest.drain());
    answer.acked = acked;
    globalThis.postMessage(answer);
    if (ingest.queued() > 0) schedule();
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
        globalThis.postMessage({ type: 'ready', mode });
        return;
      }
      const messages = Array.isArray(data?.messages) ? data.messages : [];
      ingest.offer(messages);
      acked += messages.length;
      schedule();
    })
    .catch(fail);
};
