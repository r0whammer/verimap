/* global Worker */
// EXPERIMENTAL desktop visual odometry controller (#106, docs/live-vo.md).
//
// Feeds frame tap frames to the estimator worker (live-vo-worker.mjs) with
// the phone's camera orientation at each frame's phone capture time, and
// injects the worker's `relative_pose` messages into the live map's sensor
// stream, where the Rust live session validates and places them.
//
// CPU is bounded: frames above `maxFps` are skipped, at most one frame is in
// the worker, and at most one waits (for an orientation sample after its
// capture time, at most `holdMs`). A newer frame replaces the waiting one,
// counted as dropped. Nothing queues.
import { orientationAt } from './live-vo.mjs';

export const VO_MAX_FPS = 5;
export const VO_HOLD_MS = 300;
const KEEP_ORIENTATIONS = 64;

/**
 * @param {{ inject: (text: string) => boolean,
 *   createWorker?: () => Worker, now?: () => number,
 *   setTimer?: (fn: () => void, ms: number) => unknown, clearTimer?: (handle: unknown) => void,
 *   maxFps?: number, holdMs?: number, firstSeq?: number,
 *   onUpdate?: (summary: object) => void }} options
 */
export function createVoController(options) {
  const {
    inject,
    createWorker = () =>
      new Worker(new URL('./live-vo-worker.mjs', import.meta.url), { type: 'module' }),
    now = () => performance.now(),
    setTimer = (fn, ms) => setTimeout(fn, ms),
    clearTimer = (handle) => clearTimeout(handle),
    maxFps = VO_MAX_FPS,
    holdMs = VO_HOLD_MS,
    onUpdate,
  } = options;
  const samples = [];
  const counts = {
    offered: 0,
    rateSkipped: 0,
    noClock: 0,
    dropped: 0,
    processed: 0,
    sent: 0,
    undelivered: 0,
  };
  let nextSeq = options.firstSeq ?? 0;
  let worker = createWorker();
  let busy = false;
  let pending;
  let pendingTimer;
  let lastAccepted = -Infinity;
  let last = { state: 'idle', reason: 'waiting for frames' };
  let totalMs = 0;
  let lastMs;
  let stopping;
  worker.onmessage = ({ data }) => answer(data);
  worker.onerror = () => {
    last = { state: 'error', reason: 'estimator worker failed' };
    worker?.terminate();
    worker = undefined;
    update();
  };
  worker.postMessage({ type: 'start', firstSeq: nextSeq });

  const summary = () => ({
    ...counts,
    state: last.state,
    reason: last.reason,
    tracks: last.tracks,
    inliers: last.inliers,
    meanMs: counts.processed ? totalMs / counts.processed : undefined,
    lastMs,
    nextSeq,
    poses: last.poses ?? 0,
    travelledM: last.travelledM ?? 0,
  });
  const update = () => onUpdate?.(summary());

  function deliver(message) {
    if (!message) return;
    const seq = Number(JSON.parse(message).seq);
    nextSeq = Math.max(nextSeq, seq + 1);
    if (inject(message)) counts.sent += 1;
    else {
      counts.undelivered += 1;
      worker?.postMessage({ type: 'undelivered' });
    }
  }

  function answer(data) {
    if (data?.type === 'stopped') {
      deliver(data.message);
      worker?.terminate();
      worker = undefined;
      stopping?.();
      return;
    }
    if (data?.type !== 'step') return;
    busy = false;
    counts.processed += 1;
    totalMs += data.ms;
    lastMs = data.ms;
    last = {
      ...data.result,
      poses: data.stats.poses,
      travelledM: data.stats.travelledM,
    };
    nextSeq = Math.max(nextSeq, data.stats.nextSeq);
    deliver(data.result.message);
    trySend();
    update();
  }

  // Sends the waiting frame when the worker is free and the frame's
  // orientation is known (bracketed by samples) or can no longer improve.
  function trySend() {
    if (!pending || busy || !worker || stopping) return;
    const found = orientationAt(samples, pending.tUs);
    const newest = samples.at(-1)?.tUs ?? -Infinity;
    const mayImprove = newest < pending.tUs && now() - pending.at < holdMs;
    if ((!found || found.held) && mayImprove) {
      clearTimer(pendingTimer);
      pendingTimer = setTimer(trySend, Math.max(1, holdMs - (now() - pending.at)));
      return;
    }
    clearTimer(pendingTimer);
    const { image, width, height, camera, tUs, heightM } = pending;
    pending = undefined;
    busy = true;
    const frame = {
      image,
      width,
      height,
      camera,
      tUs,
      heightM,
      quat: found?.q ?? null,
      held: !!found?.held,
    };
    worker.postMessage({ type: 'frame', frame }, image?.buffer ? [image.buffer] : []);
  }

  return {
    summary,
    /** An accepted orientation answer from the map core (`LiveOrientationDto`). */
    orientation(dto) {
      const tUs = Number(dto?.t_us);
      const q = dto?.camera_xyzw;
      if (!Number.isSafeInteger(tUs) || !Array.isArray(q) || q.length !== 4) return;
      if (samples.some((s) => s.tUs === tUs)) return;
      let i = samples.length;
      while (i > 0 && samples[i - 1].tUs > tUs) i--;
      samples.splice(i, 0, { tUs, q });
      if (samples.length > KEEP_ORIENTATIONS) samples.splice(0, samples.length - KEEP_ORIENTATIONS);
      trySend();
    },
    /**
     * One frame: `{ image (RGBA bytes, transferred), width, height,
     * camera { fx, fy, cx, cy } at this size, tUs (phone capture time, or
     * undefined), heightM }`.
     */
    frame(frame) {
      if (!worker || stopping) return;
      counts.offered += 1;
      const at = now();
      if (at - lastAccepted < 1000 / maxFps - 2) {
        counts.rateSkipped += 1;
        return;
      }
      if (!Number.isSafeInteger(frame.tUs) || frame.tUs < 0) {
        counts.noClock += 1;
        last = { ...last, reason: 'waiting for the phone clock' };
        update();
        return;
      }
      lastAccepted = at;
      if (pending) counts.dropped += 1;
      pending = { ...frame, at };
      trySend();
    },
    /** Final loss report, then the worker ends. Resolves when done. */
    stop() {
      if (!worker) return Promise.resolve();
      clearTimer(pendingTimer);
      pending = undefined;
      return new Promise((resolve) => {
        stopping = resolve;
        worker.postMessage({ type: 'stop' });
      });
    },
    /** Ends at once, without a report (the map itself is closing). */
    dispose() {
      clearTimer(pendingTimer);
      pending = undefined;
      worker?.terminate();
      worker = undefined;
      stopping?.();
    },
  };
}

const ms = (v) => (v === undefined ? '—' : v.toFixed(0) + ' ms');

/** One status line for the viewer. */
export function voSummary(s) {
  const state =
    {
      idle: 'starting',
      tracking: 'tracking',
      limited: 'limited',
      lost: 'lost',
      error: 'error',
    }[s.state] ?? s.state;
  return [
    'VO (experimental): ' + state + (s.reason ? ' — ' + s.reason : ''),
    s.tracks !== undefined ? `${s.inliers ?? 0}/${s.tracks} floor tracks agree` : '',
    `${s.travelledM.toFixed(2)} m estimated`,
    `${s.processed} frames · ${ms(s.meanMs)} mean`,
    s.dropped ? `${s.dropped} dropped (busy)` : '',
    s.noClock ? `${s.noClock} without phone clock` : '',
    s.undelivered ? `${s.undelivered} not delivered` : '',
  ]
    .filter(Boolean)
    .join(' · ');
}
