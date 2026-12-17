// One ONNX session per selected processor. The owner terminates this worker on
// cancellation, including during model download and long synchronous WASM calls.
import { createInferenceEngine } from './live-depth.mjs';

let processor;
globalThis.onmessage = async ({ data }) => {
  try {
    if (data.type === 'init') {
      processor = await createInferenceEngine({ longSide: data.longSide });
      globalThis.postMessage({ provider: processor.provider, name: processor.name });
    } else {
      const result = await processor.process(data.frame);
      globalThis.postMessage(result, [result.preview.data.buffer, result.grid.values.buffer]);
    }
  } catch (error) {
    globalThis.postMessage({ error: String(error?.message ?? error) });
  }
};
