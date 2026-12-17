// A new worker for each channel (and mode) keeps the live site separate from the demo journal.
import init, { LiveIngest } from './verimap_core.js';

// The handler is installed before WASM loads, so no message is dispatched
// without one; messages are processed in order once it has loaded.
const ready = init();
let ingest;
let queue = Promise.resolve();
globalThis.onmessage = ({ data }) => {
  queue = queue
    .then(async () => {
      await ready;
      if (!ingest) {
        // The first message chooses the frame: { type: 'init', mode: 'local' | 'gps' }.
        const mode = data?.mode === 'gps' ? 'gps' : 'local';
        ingest = mode === 'gps' ? new LiveIngest() : LiveIngest.local();
        globalThis.postMessage({ type: 'ready', mode });
        return;
      }
      if (data?.type === 'depth') {
        globalThis.postMessage(JSON.parse(ingest.pushDepth(data.frame)));
        return;
      }
      globalThis.postMessage(JSON.parse(ingest.push(data)));
    })
    .catch(() => globalThis.postMessage({ type: 'error', code: 'map core unavailable' }));
};
