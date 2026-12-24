// Replays a saved phone test (docs/replay-walks.md) through the live viewer's
// visual odometry controller, estimator and Rust map session, on a simulated
// clock. The same inputs always take the same steps, whatever the computer's
// speed. Runs in a page (replay-walk-page.mjs) and in Node (the tests).
import { createVoController } from '../public/live-vo-client.mjs';
import { VO_SOURCE, createEstimatorHandler } from '../public/live-vo.mjs';
import { depthFrame, frameCamera, DEFAULT_CAMERA_HEIGHT_M } from '../public/live-map.mjs';

// Stand-ins for delays that vary in a live session.
const FRAME_DELAY_MS = 100; // capture to frame tap
const ESTIMATOR_MS = 30;
const BATCH_MS = 100; // the live map's own batching
const MIN_ALIGNED = 10;

const quantile = (sorted, q) => sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];

/**
 * Matches a video's frame times (from its own start) with the phone-clock
 * times of preview frames. The camera's uneven frame spacing decides it.
 * Returns `{ offsetMs, medianMs, p95Ms, otherMs }`, or undefined with too few
 * frames. `otherMs` is the `p95Ms` of the best different match: when the two
 * are close, the match may be off by a frame.
 */
export function alignVideo(videoMs, previewMs) {
  if (videoMs.length < MIN_ALIGNED || previewMs.length < MIN_ALIGNED) return undefined;
  const preview = [...previewMs].sort((a, b) => a - b);
  const nearest = (t) => {
    let lo = 0;
    let hi = preview.length - 1;
    while (hi - lo > 1) {
      const mid = (lo + hi) >> 1;
      if (preview[mid] <= t) lo = mid;
      else hi = mid;
    }
    return Math.abs(preview[lo] - t) < Math.abs(preview[hi] - t) ? preview[lo] : preview[hi];
  };
  const measure = (offsetMs) => {
    const errors = videoMs.map((t) => t + offsetMs - nearest(t + offsetMs)).sort((a, b) => a - b);
    const sizes = errors.map(Math.abs).sort((a, b) => a - b);
    return {
      offsetMs,
      middle: quantile(errors, 0.5),
      medianMs: quantile(sizes, 0.5),
      p95Ms: quantile(sizes, 0.95),
    };
  };
  // The first recorded frame is one of the first previewed ones. That frame's
  // own error must not shift all of them, so each match is centred.
  const candidates = preview.slice(0, 60).map((start) => {
    const rough = measure(start - videoMs[0]);
    return measure(rough.offsetMs - rough.middle);
  });
  const cost = (found) => found.medianMs + found.p95Ms;
  const { offsetMs, medianMs, p95Ms } = candidates.reduce((a, b) => (cost(b) < cost(a) ? b : a));
  const otherMs = Math.min(
    ...candidates.filter((c) => Math.abs(c.offsetMs - offsetMs) > 10).map((c) => c.p95Ms),
  );
  return { offsetMs, medianMs, p95Ms, otherMs };
}

/** The frame tap's rate limit: says whether to use a frame at this time. */
export function rateLimit(maxFps = 5) {
  let last = -Infinity;
  return (ms) => {
    if (ms - last < 1000 / maxFps - 2) return false;
    last = ms;
    return true;
  };
}

/**
 * `messages`: sensor message texts in order. `frames`: async iterable of
 * `{ tUs, image (RGBA), width, height }`, tap-sized, in phone time order.
 * `createSession` makes a local-frame `LiveIngest`. `depth`, optional, is a
 * depth processor; `depthMs` is the time each depth frame is taken to need.
 */
export async function replayWalk({
  messages,
  frames,
  createSession,
  vo: voOptions = {},
  heightM = DEFAULT_CAMERA_HEIGHT_M,
  longFovDeg,
  depth,
  depthMs = 1000,
}) {
  const session = createSession();
  const tasks = [];
  let order = 0;
  let now = 0;
  const at = (ms, run) => {
    const task = { ms: Math.max(ms, now), order: (order += 1), run };
    let i = tasks.length;
    while (i > 0 && tasks[i - 1].ms > task.ms) i -= 1;
    tasks.splice(i, 0, task);
    return task;
  };
  const cancel = (task) => {
    const i = tasks.indexOf(task);
    if (i >= 0) tasks.splice(i, 1);
  };

  const poses = [];
  const chunks = new Map();
  const counts = { frames: 0, depthOffered: 0, posesRefused: 0, lost: 0 };
  let batch = [];
  let paused = false;

  function drain() {
    while (session.hasPending()) {
      const answer = JSON.parse(session.drain());
      if (answer.stopped) throw Error('The map stopped: ' + answer.stopped);
      if (answer.type === 'depth') {
        if (answer.reject) continue;
        for (const chunk of answer.chunks)
          chunks.set(chunk.ix + ',' + chunk.iy, chunk.cells.length);
        continue;
      }
      if (answer.pose_rejects?.some((reject) => reject.relative_source === VO_SOURCE)) {
        counts.posesRefused += 1;
        vo.coreRefused();
      }
      if (answer.orientation) vo.orientation(answer.orientation);
    }
  }
  function flush() {
    const texts = batch;
    batch = [];
    for (const text of texts) {
      const queued = session.offer([text]) > 0;
      const own = text.includes(VO_SOURCE) && JSON.parse(text);
      if (!own) continue;
      if (own.tracking === 'lost') {
        if (queued) vo.confirm();
        else vo.refused(text);
      } else if (!queued) vo.coreRefused();
    }
    drain();
  }

  const worker = {
    onmessage: undefined,
    terminate() {},
    postMessage: (message) => handle(structuredClone(message)),
  };
  const handle = createEstimatorHandler((answer) => {
    // Computing time varies between runs, so report the simulated one.
    if (answer.type === 'step') answer.ms = ESTIMATOR_MS;
    at(now + ESTIMATOR_MS, () => worker.onmessage({ data: answer }));
  }, voOptions);
  const vo = createVoController({
    createWorker: () => worker,
    now: () => now,
    setTimer: (run, ms) => at(now + ms, run),
    clearTimer: cancel,
    holdLosses: true,
    inject(text) {
      poses.push(text);
      if (JSON.parse(text).tracking === 'lost') counts.lost += 1;
      batch.push(text);
      at(now, flush);
      return true;
    },
  });

  // Sensor messages arrive in file order, at their own phone times.
  let latest = 0;
  let endMs = 0;
  for (const text of messages) {
    const { kind, t_us: tUs, state } = JSON.parse(text);
    latest = Math.max(latest, Number(tUs) / 1000);
    endMs = latest;
    at(latest, () => {
      batch.push(text);
      if (kind === 'motion') vo.motion(JSON.parse(text));
      if (kind !== 'visibility') return;
      flush();
      paused = state === 'paused';
      vo.visibility(JSON.parse(text));
    });
  }
  const tick = (ms) => {
    if (ms <= endMs + 1000)
      at(ms, () => {
        flush();
        tick(ms + BATCH_MS);
      });
  };
  tick(tasks[0]?.ms ?? 0);

  let depthBusy = false;
  let depthCounter = 0;
  async function takeFrame(frame) {
    counts.frames += 1;
    const time = { phoneCaptureUs: frame.tUs, clockUncertaintyUs: frame.uncertaintyUs ?? 0 };
    const { width, height, image } = frame;
    const focal =
      longFovDeg && Math.max(width, height) / (2 * Math.tan((longFovDeg * Math.PI) / 360));
    const calibrated = focal && { fx: focal, fy: focal, cx: width / 2, cy: height / 2 };
    const tap = { width, height, time, camera: calibrated || undefined };
    if (depth && !depthBusy && !paused) {
      depthBusy = true;
      const result = await depth.process({ image: frame.imageData, width, height });
      depthCounter += 1;
      const built = depthFrame(result, tap, { counter: depthCounter, cameraHeightM: heightM });
      at(now + depthMs, () => {
        depthBusy = false;
        if (paused || built.skip) return;
        flush();
        counts.depthOffered += 1;
        session.offerDepth(built.json);
        drain();
      });
    }
    vo.frame({ image, width, height, camera: frameCamera(tap).camera, tUs: frame.tUs, heightM });
  }

  const source = frames[Symbol.asyncIterator]();
  let next = await source.next();
  for (;;) {
    const due = next.done ? Infinity : next.value.tUs / 1000 + FRAME_DELAY_MS;
    if (tasks.length && tasks[0].ms <= due) {
      const task = tasks.shift();
      now = task.ms;
      task.run();
    } else if (!next.done) {
      now = Math.max(now, due);
      await takeFrame(next.value);
      next = await source.next();
    } else break;
  }
  flush();
  const summary = vo.summary();
  const status = JSON.parse(session.status());
  const result = {
    poses,
    frames: counts.frames,
    processed: summary.processed,
    waitingForClock: summary.noClock,
    travelledM: summary.travelledM,
    lost: counts.lost,
    posesRefused: counts.posesRefused,
    depthOffered: counts.depthOffered,
    depthAccepted: Number(status.counts?.depth_accepted ?? 0),
    cells: [...chunks.values()].reduce((sum, n) => sum + n, 0),
    stateHash: status.state_hash ?? null,
  };
  vo.dispose();
  session.free?.();
  return result;
}
