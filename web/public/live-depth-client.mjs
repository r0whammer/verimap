/* global Worker */
// No queue here. The tap counts and drops frames while the worker is busy.
export async function createDepthProcessor({ longSide = 266, signal } = {}) {
  signal?.throwIfAborted();
  const worker = new Worker(new URL('./live-depth-worker.mjs', import.meta.url), {
    type: 'module',
  });
  let pending;
  let closed = false;
  function dispose(error = new Error('Depth processor closed')) {
    if (closed) return;
    closed = true;
    signal?.removeEventListener('abort', cancel);
    worker.terminate();
    pending?.reject(error);
    pending = undefined;
  }
  const cancel = () => dispose(signal.reason);
  signal?.addEventListener('abort', cancel, { once: true });
  worker.onerror = (event) => dispose(new Error(event.message || 'Depth worker failed'));
  worker.onmessageerror = () => dispose(new Error('Invalid depth worker result'));
  worker.onmessage = ({ data }) => {
    const task = pending;
    pending = undefined;
    if (data.error) task?.reject(new Error(data.error));
    else task?.resolve(data);
  };
  function request(message) {
    if (closed) return Promise.reject(new Error('Depth worker stopped. Select depth again.'));
    if (pending) return Promise.reject(new Error('Depth worker is busy'));
    return new Promise((resolve, reject) => {
      pending = { resolve, reject };
      try {
        worker.postMessage(message);
      } catch (error) {
        dispose(error);
      }
    });
  }
  try {
    const { name, provider } = await request({ type: 'init', longSide });
    return {
      name,
      provider,
      process({ image, width, height }) {
        // Clone the bounded image so frame listeners can still read its pixels.
        return request({ type: 'frame', frame: { image, width, height } });
      },
      dispose,
    };
  } catch (error) {
    dispose();
    throw error;
  }
}
