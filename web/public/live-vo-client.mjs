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
//
// The map must hear that tracking ended: a final `lost` report (from stop(),
// or made here when the worker crashes after a delivered pose, or when the
// estimator's own loss was refused just before it stopped) that the map
// refuses is retried every `retryMs`, up to `retries` times, before stop()
// resolves; the status line says so if it never got through.
import { VO_SOURCE, orientationAt } from './live-vo.mjs';

export const VO_MAX_FPS = 5;
export const VO_HOLD_MS = 300;
export const VO_RETRY_MS = 200;
export const VO_RETRIES = 25;
const KEEP_ORIENTATIONS = 64;

/**
 * @param {{ inject: (text: string) => boolean,
 *   createWorker?: () => Worker, now?: () => number,
 *   setTimer?: (fn: () => void, ms: number) => unknown, clearTimer?: (handle: unknown) => void,
 *   maxFps?: number, holdMs?: number, retryMs?: number, retries?: number, firstSeq?: number,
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
    retryMs = VO_RETRY_MS,
    retries = VO_RETRIES,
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
  let stopped;
  // A delivered pose since the last delivered loss: the map believes the
  // producer is still tracking, at or after `lastTUs`.
  let segmentOpen = false;
  let lastTUs = 0;
  // The final loss report the map refused, waiting for a retry.
  let owed;
  let owedTimer;
  let owedTries = 0;
  let lossUndelivered = false;
  worker.onmessage = ({ data }) => answer(data);
  worker.onerror = () => {
    last = { state: 'error', reason: 'estimator worker failed' };
    worker?.terminate();
    worker = undefined;
    busy = false;
    clearTimer(pendingTimer);
    pending = undefined;
    // The map would keep placing depth at the last pose: tell it tracking
    // ended, as the estimator's stop() would have.
    if (segmentOpen) deliver(closingLoss(), true);
    settle();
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
    alive: !!worker && !stopping,
    lossUndelivered,
    lossPending: !!owed,
    poses: last.poses ?? 0,
    travelledM: last.travelledM ?? 0,
  });
  const update = () => onUpdate?.(summary());

  // A loss just after the last delivered message, made here when the
  // estimator cannot (crashed) or did not (its own loss was refused) close
  // the segment the map still believes open.
  function closingLoss() {
    return JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: VO_SOURCE,
      seq: String(nextSeq),
      t_us: String(lastTUs + 1),
      tracking: 'lost',
      reset: false,
      position_m: null,
      quat_xyzw: null,
      sigma_m: null,
    });
  }

  function sent(parsed) {
    counts.sent += 1;
    segmentOpen = parsed.tracking !== 'lost';
    lastTUs = Math.max(lastTUs, Number(parsed.t_us));
  }

  // `final`: the last report this producer makes (stop or crash), retried
  // instead of handed back to the estimator.
  function deliver(message, final = false) {
    if (!message) return;
    const parsed = JSON.parse(message);
    nextSeq = Math.max(nextSeq, Number(parsed.seq) + 1);
    if (inject(message)) sent(parsed);
    else {
      counts.undelivered += 1;
      if (final) {
        owed = message;
        owedTries = 0;
        owedTimer = setTimer(retryOwed, retryMs);
      } else worker?.postMessage({ type: 'undelivered' });
    }
  }

  function retryOwed() {
    if (!owed) return;
    if (inject(owed)) {
      sent(JSON.parse(owed));
      owed = undefined;
    } else if (++owedTries >= retries) {
      owed = undefined;
      lossUndelivered = true;
    } else {
      owedTimer = setTimer(retryOwed, retryMs);
      return;
    }
    settle();
    update();
  }

  // Resolves stop() once the worker is gone and no final report is owed.
  function settle() {
    if (worker || owed || !stopping) return;
    const done = stopping;
    stopping = () => {};
    done();
  }

  function answer(data) {
    if (data?.type === 'stopped') {
      worker?.terminate();
      worker = undefined;
      // The estimator reports nothing when it believes tracking is already
      // lost, but that loss may have been refused just before the stop (its
      // 'undelivered' notice then arrives too late). What the map heard
      // decides: a segment still open from delivered messages gets a loss.
      deliver(data.message ?? (segmentOpen ? closingLoss() : null), true);
      settle();
      update();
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
      // The frame tap already paces frames near maxFps: allow its jitter,
      // but at most 10 % over the cap.
      if (at - lastAccepted < 1000 / (maxFps * 1.1)) {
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
    /** False once stopping, stopped, disposed or crashed: frames are ignored. */
    alive: () => !!worker && !stopping,
    /**
     * Final loss report, then the worker ends. Resolves when done, including
     * the retries of a refused report (at once if the worker already ended).
     */
    stop() {
      if (stopped) return stopped;
      clearTimer(pendingTimer);
      pending = undefined;
      stopped = new Promise((resolve) => {
        stopping = resolve;
      });
      if (worker) worker.postMessage({ type: 'stop' });
      else settle();
      return stopped;
    },
    /** Ends at once, without a report (the map itself is closing). */
    dispose() {
      clearTimer(pendingTimer);
      clearTimer(owedTimer);
      pending = undefined;
      owed = undefined;
      worker?.terminate();
      worker = undefined;
      stopping?.();
      stopping = () => {};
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
    s.lossPending ? 'retrying the loss report' : '',
    s.lossUndelivered ? 'loss not delivered: the map may hold the last pose' : '',
  ]
    .filter(Boolean)
    .join(' · ');
}
