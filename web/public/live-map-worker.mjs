// A new worker for each channel keeps the live site separate from the demo journal.
import init, { LiveIngest } from './verimap_core.js';

await init();
const ingest = new LiveIngest();
globalThis.onmessage = ({ data }) => {
  globalThis.postMessage(JSON.parse(ingest.push(data)));
};
globalThis.postMessage({ type: 'ready' });
