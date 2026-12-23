// Desktop side of the guided phone test: sends the positions estimated here
// to the live server, so the summary can compare them with the measured walk
// (docs/phone-test.md).
const MAX_WAITING = 5000;
const BATCH = 200;

export function createPoseUpload({ fetch = globalThis.fetch.bind(globalThis) } = {}) {
  let key;
  let waiting = [];
  let busy = false;
  let timer;

  async function flush() {
    if (busy || !key || !waiting.length) return;
    busy = true;
    const own = key;
    const lines = waiting.slice(0, BATCH);
    try {
      const response = await fetch('/phone-test/poses', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ key: own, lines }),
        signal: AbortSignal.timeout(8000),
      });
      // 409: the phone has not started its test yet. Keep them for later.
      if (own === key && response.ok) waiting = waiting.slice(lines.length);
      else if (own === key && response.status !== 409) stop();
    } catch {
      // The next tick retries.
    } finally {
      busy = false;
    }
  }
  function stop() {
    clearInterval(timer);
    timer = key = undefined;
    waiting = [];
  }
  return {
    start(value) {
      stop();
      key = value;
      timer = setInterval(() => void flush(), 500);
    },
    add(text) {
      if (!key) return;
      waiting.push(text);
      if (waiting.length > MAX_WAITING) waiting.shift();
    },
    stop,
  };
}
