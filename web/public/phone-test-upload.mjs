// Sends a guided phone test's files to the live server, one request at a
// time (docs/phone-test.md). Uploads outlive the video call and retry after
// the phone was locked. Memory is bounded: video past the limit is refused,
// and the caller stops recording and says so.

export const MAX_QUEUED_BYTES = 64 * 1024 * 1024;
const TIMEOUT_MS = 50_000;
const RETRY_MS = [500, 1000, 2000, 4000, 8000];

export function createUploader({
  token,
  fetch = globalThis.fetch.bind(globalThis),
  onLost = () => {},
  maxQueuedBytes = MAX_QUEUED_BYTES,
  wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
}) {
  const queue = [];
  const offsets = new Map();
  const lost = new Set();
  let queuedBytes = 0;
  let running;
  let failure;

  async function post(path, body) {
    for (let attempt = 0; ; attempt += 1) {
      let problem;
      try {
        const response = await fetch('/phone-test/' + path, {
          method: 'POST',
          headers: { 'X-Phone-Test': token, 'Content-Type': 'application/octet-stream' },
          body,
          signal: AbortSignal.timeout(TIMEOUT_MS),
        });
        const data = await response.json();
        if (response.ok) return data;
        problem = Object.assign(Error(data.error || 'Upload refused.'), {
          size: data.size,
          refused: response.status < 500,
        });
      } catch (error) {
        problem = Error('Could not reach the desktop: ' + error.message);
      }
      if (problem.refused || attempt >= RETRY_MS.length) throw problem;
      await wait(RETRY_MS[attempt]);
    }
  }

  async function send(item) {
    if (item.offset === undefined) {
      await post('file?name=' + item.name, item.blob);
      return;
    }
    try {
      await post(`file?name=${item.name}&offset=${item.offset}`, item.blob);
    } catch (error) {
      // A retry of a chunk whose first answer was lost is already stored.
      if (error.size !== item.offset + item.blob.size) throw error;
    }
  }

  async function run() {
    while (queue.length) {
      const item = queue[0]; // Stays queued until stored, so retry() can resend it.
      try {
        await send(item);
      } catch (error) {
        if (!error.refused || item.offset === undefined) {
          failure = error;
          break;
        }
        // The server will not take more of this video. The rest of the test
        // is still worth saving.
        lost.add(item.name);
        onLost(item.name, error.message);
        for (const other of queue.filter((entry) => entry.name === item.name)) remove(other);
        continue;
      }
      remove(item);
    }
    running = undefined;
  }
  function remove(item) {
    queue.splice(queue.indexOf(item), 1);
    queuedBytes -= item.blob.size;
  }
  function resume() {
    if (!failure && queue.length) running ??= run();
  }
  function push(item) {
    queue.push(item);
    queuedBytes += item.blob.size;
    resume();
  }

  return {
    /** Appends a recorded chunk. False when it could not be queued. */
    append(name, blob) {
      if (lost.has(name) || queuedBytes + blob.size > maxQueuedBytes) return false;
      const offset = offsets.get(name) ?? 0;
      offsets.set(name, offset + blob.size);
      push({ name, offset, blob });
      return true;
    },
    /** Replaces a whole file; an unsent older copy is dropped. */
    replace(name, blob) {
      const older = queue.find(
        (item, i) => item.name === name && item.offset === undefined && !(running && i === 0),
      );
      if (older) remove(older);
      push({ name, blob });
    },
    /** Resolves when everything is stored; throws the first failure. */
    async settle() {
      while (running) await running;
      if (failure) throw failure;
    },
    /** Clears a failure so that a person can try again. */
    retry() {
      failure = undefined;
      resume();
    },
    finish: () => post('finish'),
    state: () => ({ queuedBytes, failure: failure?.message }),
  };
}
