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
// The map must hear that tracking ended. A refused `lost` report is kept
// with its original timestamp and retried every `retryMs`, up to `retries`
// times, including across recovery and shutdown. Recovery poses wait until
// that loss is delivered. A phone pause interrupts tracking; after resume
// the loss is stamped after the visibility boundary so Rust accepts it.
// A pose from a frame that was already in the estimator is dropped rather
// than injected after that loss. The status line then shows `lost`.
// With `holdLosses`, a page-side inject is not delivery: the map confirms
// once the Rust inbox has queued the loss, or reports a refusal.
import { VO_SOURCE, createTurnTracker, orientationAt } from './live-vo.mjs';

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
 *   holdLosses?: boolean, onUpdate?: (summary: object) => void }} options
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
    holdLosses = false,
    onUpdate,
  } = options;
  const samples = [];
  const turns = createTurnTracker();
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
  // The loss report the map has not yet accepted, waiting for a retry.
  let owed;
  let owedTimer;
  let owedTries = 0;
  let lossUndelivered = false;
  // Page accepted the loss; waiting for the Rust inbox to queue it.
  let unconfirmed;
  let phonePaused = false;
  let visBoundUs = 0;
  // Pause happened while a frame was in the estimator. That result must not
  // be injected after resume, or it reuses the closing loss's sequence.
  let dropInFlight = false;
  // Resume asked to close the open segment once that in-flight result is gone.
  let closeWhenIdle = false;
  worker.onmessage = ({ data }) => answer(data);
  worker.onerror = () => {
    last = { state: 'error', reason: 'estimator worker failed' };
    worker?.terminate();
    worker = undefined;
    busy = false;
    // No in-flight answer will arrive. Resume must not wait on dropInFlight.
    dropInFlight = false;
    closeWhenIdle = false;
    clearTimer(pendingTimer);
    pending = undefined;
    // The map would keep placing depth at the last pose: tell it tracking
    // ended, as the estimator's stop() would have.
    if (segmentOpen && !owed && !unconfirmed) deliver(closingLoss(), true);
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
    lossPending: !!owed || !!unconfirmed,
    poses: last.poses ?? 0,
    travelledM: last.travelledM ?? 0,
  });
  const update = () => onUpdate?.(summary());

  const isLoss = (parsed) => parsed?.tracking === 'lost';

  // Losses must land after the last delivered sample and after the latest
  // phone visibility boundary, or Rust refuses them as visibility_conflict.
  function lossStamp(tUs) {
    return Math.max(Number(tUs) || 0, lastTUs + 1, visBoundUs + 1);
  }

  function restamp(message) {
    const parsed = JSON.parse(message);
    if (!isLoss(parsed)) return message;
    const tUs = lossStamp(parsed.t_us);
    if (String(tUs) === String(parsed.t_us)) return message;
    parsed.t_us = String(tUs);
    return JSON.stringify(parsed);
  }

  // A loss just after the last delivered message, made here when the
  // estimator cannot (crashed) or did not (its own loss was refused) close
  // the segment the map still believes open.
  function closingLoss() {
    return JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: VO_SOURCE,
      seq: String(nextSeq),
      t_us: String(lossStamp(lastTUs + 1)),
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

  function holdLoss(message) {
    owed = restamp(message);
    owedTries = 0;
    clearTimer(owedTimer);
    if (!phonePaused) owedTimer = setTimer(retryOwed, retryMs);
  }

  function offer(message) {
    if (inject(message)) {
      const parsed = JSON.parse(message);
      if (holdLosses && isLoss(parsed)) unconfirmed = message;
      else sent(parsed);
      return true;
    }
    return false;
  }

  // `final`: the last report this producer makes (stop or crash), retried
  // instead of handed back to the estimator.
  function deliver(message, final = false) {
    if (!message) return;
    const parsed = JSON.parse(message);
    nextSeq = Math.max(nextSeq, Number(parsed.seq) + 1);
    if (isLoss(parsed)) {
      message = restamp(message);
      if (owed || unconfirmed) return;
      if (phonePaused) {
        counts.undelivered += 1;
        holdLoss(message);
        return;
      }
      if (offer(message)) return;
      counts.undelivered += 1;
      holdLoss(message);
      return;
    }
    // Recovery waits until the map has the original loss.
    if (owed || unconfirmed) return;
    if (phonePaused) {
      counts.undelivered += 1;
      worker?.postMessage({ type: 'undelivered' });
      return;
    }
    if (inject(message)) sent(parsed);
    else {
      counts.undelivered += 1;
      if (final) holdLoss(message);
      else worker?.postMessage({ type: 'undelivered' });
    }
  }

  function markLost(reason) {
    if (last.state === 'error') return;
    last = { ...last, state: 'lost', reason };
  }

  // Close a segment the map still believes open. Called after resume, and
  // again if an in-flight pre-pause frame answers after that resume.
  function closeOpenSegment() {
    if (unconfirmed) {
      markLost('phone paused');
      return;
    }
    if (owed) {
      markLost('phone paused');
      retryOwed();
      return;
    }
    if (segmentOpen) {
      deliver(closingLoss(), true);
      markLost('phone paused');
    }
  }

  function retryOwed() {
    if (!owed || phonePaused) return;
    owed = restamp(owed);
    if (offer(owed)) {
      owed = undefined;
    } else if (++owedTries >= retries) {
      owed = undefined;
      lossUndelivered = true;
    } else {
      owedTimer = setTimer(retryOwed, retryMs);
      return;
    }
    settle();
    trySend();
    update();
  }

  // Resolves stop() once the worker is gone and no loss is still owed.
  function settle() {
    if (worker || owed || unconfirmed || !stopping) return;
    const done = stopping;
    stopping = () => {};
    done();
  }

  function answer(data) {
    if (data?.type === 'stopped') {
      worker?.terminate();
      worker = undefined;
      // Keep a refused original loss. Otherwise close a segment the map
      // still believes open.
      if (!owed && !unconfirmed)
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
    if (dropInFlight) {
      dropInFlight = false;
      const message = data.result?.message;
      // The dropped message never reached the map, so its sequence is still
      // free for the closing loss. A later accepted answer advances nextSeq.
      if (message) {
        const parsed = JSON.parse(message);
        if (!isLoss(parsed)) {
          counts.undelivered += 1;
          worker?.postMessage({ type: 'undelivered' });
        }
      }
      if (closeWhenIdle && !phonePaused) {
        closeWhenIdle = false;
        closeOpenSegment();
      }
      trySend();
      update();
      return;
    }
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

  // The last orientation before `tUs`, if the gyro shows no turn since.
  function stillAt(tUs) {
    const before = samples.findLast((s) => s.tUs <= tUs);
    return before && turns.unturned(before.mark, turns.at(tUs))
      ? { q: before.q, held: false }
      : null;
  }

  // Sends the waiting frame when the worker is free and the frame's
  // orientation is known (bracketed by samples) or can no longer improve.
  function trySend() {
    if (!pending || busy || !worker || stopping || phonePaused || owed || unconfirmed) return;
    const found = orientationAt(samples, pending.tUs) ?? stillAt(pending.tUs);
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
    worker.postMessage({ type: 'frame', frame, nextSeq }, image?.buffer ? [image.buffer] : []);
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
      samples.splice(i, 0, { tUs, q, mark: turns.at(tUs) });
      if (samples.length > KEEP_ORIENTATIONS) samples.splice(0, samples.length - KEEP_ORIENTATIONS);
      trySend();
    },
    /** A phone `motion` message: its gyro shows whether the phone is still. */
    motion(dto) {
      turns.add(dto);
      trySend();
    },
    /**
     * One frame: `{ image (RGBA bytes, transferred), width, height,
     * camera { fx, fy, cx, cy } at this size, tUs (phone capture time, or
     * undefined), heightM }`.
     */
    frame(frame) {
      if (!worker || stopping || phonePaused) return;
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
    /**
     * Phone pause/resume (`visibility` wire message). Tracking does not
     * continue across a pause; after resume an open segment is closed with
     * a loss stamped after the boundary.
     */
    visibility(dto) {
      const tUs = Number(dto?.t_us);
      if (!Number.isSafeInteger(tUs) || tUs < 0) return;
      visBoundUs = Math.max(visBoundUs, tUs);
      if (dto?.state === 'paused') {
        phonePaused = true;
        clearTimer(pendingTimer);
        pending = undefined;
        closeWhenIdle = false;
        dropInFlight = busy;
        worker?.postMessage({ type: 'interrupt' });
        return;
      }
      if (dto?.state !== 'resumed') return;
      phonePaused = false;
      worker?.postMessage({ type: 'interrupt' });
      // A dead worker cannot answer the in-flight frame. Close or retry now.
      if (worker && (busy || dropInFlight)) {
        closeWhenIdle = true;
        update();
        return;
      }
      dropInFlight = false;
      closeWhenIdle = false;
      closeOpenSegment();
      trySend();
      update();
    },
    /** The Rust inbox queued the loss the page had accepted. */
    confirm() {
      if (!unconfirmed) return;
      sent(JSON.parse(unconfirmed));
      unconfirmed = undefined;
      owed = undefined;
      settle();
      trySend();
      update();
    },
    /** The Rust inbox refused a VO loss; keep the original report. */
    refused(message) {
      const kept = unconfirmed ?? owed ?? message;
      unconfirmed = undefined;
      if (!kept) return;
      counts.undelivered += 1;
      holdLoss(kept);
      update();
    },
    /**
     * The map refused a pose the page had already injected: the inbox was
     * full, or Rust rejected the placement. The estimator must not keep
     * integrating as if that pose had been placed. The next pose starts a
     * new segment. An in-flight frame is dropped so it cannot continue the
     * refused segment.
     */
    coreRefused() {
      if (!worker && !stopping) return;
      counts.undelivered += 1;
      worker?.postMessage({ type: 'undelivered' });
      if (busy) dropInFlight = true;
      // Rust leaves producer state unchanged on a refused pose, so the map
      // still believes tracking. Close that interval instead of placing
      // later depth at the last admitted pose.
      if (segmentOpen && !owed && !unconfirmed) deliver(closingLoss(), true);
      else segmentOpen = false;
      markLost('map refused the pose');
      update();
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
      unconfirmed = undefined;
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
