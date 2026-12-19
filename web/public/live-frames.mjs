/* global document, ImageData, OffscreenCanvas, Option */
import { intrinsics, mountCalibration } from './live-intrinsics.mjs';

// Desktop frame tap for the live viewer (ADR 0004).
//
// Samples decoded frames from a <video> at a bounded rate, downsizes them to a
// bounded resolution and hands them to one pluggable processor at a time.
// A frame that arrives while the processor is still busy is dropped and
// counted; frames are never queued.
//
// Timestamps attached to each frame (all from requestVideoFrameCallback
// metadata where available, https://wicg.github.io/video-rvfc/):
//   sampledAt, presentationTime, expectedDisplayTime, captureTime, receiveTime
//     DOMHighResTimeStamp milliseconds on THIS desktop page's performance.now()
//     clock. captureTime is the browser's best-effort estimate of when the
//     phone captured the frame, mapped onto the desktop clock using RTCP sender
//     reports. It can be absent or unreliable, especially early in a call.
//   mediaTime
//     seconds on the <video> element's media timeline. It may be zero or start
//     at an arbitrary value for a live WebRTC stream.
//   rtpTimestamp
//     the RTP media clock of the received track (90 kHz for video), with a
//     random initial offset chosen by the sender; it wraps at 2^32.
// None of these is the phone's `phone-perf` clock used by the phone sensor
// samples. Pairing frames with phone poses needs an explicit clock-offset
// estimate. Only mapped frames carry phoneCaptureUs and clockUncertaintyUs.
// The latter excludes the browser's unknown captureTime estimation error.
import { clockForStream } from './live-clock.mjs';

/**
 * @typedef {object} TapFrame
 * @property {number} index         sequence number of frames handed to the processor
 * @property {ImageData} image      RGBA pixels at the bounded resolution
 * @property {number} width
 * @property {number} height
 * @property {object} [camera]     estimated pinhole intrinsics at the tap size, if calibrated
 * @property {number} sourceWidth   decoded video size before downsizing
 * @property {number} sourceHeight
 * @property {'rvfc'|'timer'} source how the frame was sampled
 * @property {object} time          see the clock notes above; absent fields are undefined
 *
 * @typedef {object} FrameProcessor
 * @property {string} name
 * @property {(frame: TapFrame) => unknown | Promise<unknown>} process
 *   May return { summary?: string, preview?: ImageData, timings?: object }.
 * @property {() => void} [dispose]
 */

const finite = (value) => (Number.isFinite(value) ? value : undefined);

export function fitWithin(width, height, maxWidth, maxHeight) {
  if (!(width > 0 && height > 0)) return { width: 0, height: 0 };
  const scale = Math.min(1, maxWidth / width, maxHeight / height);
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

function makeCanvas(width, height) {
  if (typeof OffscreenCanvas === 'function') return new OffscreenCanvas(width, height);
  const canvas = document.createElement('canvas');
  canvas.width = width;
  canvas.height = height;
  return canvas;
}

/**
 * @param {HTMLVideoElement} video
 * @param {{maxFps?: number, maxWidth?: number, maxHeight?: number,
 *   processor?: FrameProcessor, onResult?: (result: unknown, frame: TapFrame) => void,
 *   onError?: (error: unknown) => void}} [options]
 */
export function createFrameTap(video, options = {}) {
  const config = {
    // Bounded: at most 30 frames/s and 1280×1280 pixels handed to processors.
    maxFps: Math.min(30, Math.max(0.1, options.maxFps ?? 5)),
    maxWidth: Math.min(1280, Math.max(16, options.maxWidth ?? 320)),
    maxHeight: Math.min(1280, Math.max(16, options.maxHeight ?? 240)),
  };
  let processor = options.processor;
  let running = false;
  let busy = false;
  let handle;
  let lastAccepted = -Infinity;
  let canvas;
  let context;
  const completions = [];
  const stats = {
    seen: 0, // video frames observed by the tap
    rateSkipped: 0, // not sampled because of the rate cap (expected, not a drop)
    sampled: 0, // passed the rate cap
    dropped: 0, // sampled while the processor was busy: discarded
    sampledOut: 0, // also handed to the sampler (experimental visual odometry)
    processed: 0,
    errors: 0,
    lastLatencyMs: undefined,
    maxLatencyMs: undefined,
    meanLatencyMs: undefined,
    fps: 0,
    source: undefined,
    lastTime: undefined,
    lastSummary: undefined,
    lastError: undefined,
  };
  let latencyTotal = 0;
  const rvfc = typeof video.requestVideoFrameCallback === 'function';

  function schedule() {
    if (!running) return;
    if (rvfc) handle = video.requestVideoFrameCallback(onFrame);
    // Fallback: poll at the rate cap. Timestamps are then only sampledAt and
    // mediaTime (video.currentTime); repeated frames cannot be detected.
    else handle = setTimeout(() => onFrame(performance.now(), undefined), 1000 / config.maxFps);
  }

  function onFrame(now, metadata) {
    if (!running) return;
    schedule();
    stats.seen++;
    if (!(video.videoWidth > 0 && video.videoHeight > 0)) return;
    // 2 ms tolerance so a 30 Hz source is not aliased down by jitter.
    if (now - lastAccepted < 1000 / config.maxFps - 2) {
      stats.rateSkipped++;
      return;
    }
    lastAccepted = now;
    stats.sampled++;
    // A second consumer (the experimental visual odometry) gets every
    // sampled frame while it asks, independent of the processor being busy.
    const sample = options.sampler?.wants() === true;
    const process = !!processor && !busy;
    if (processor && busy) stats.dropped++;
    // No processor selected (e.g. still loading): nothing to drop.
    if (!process && !sample) return;
    const size = fitWithin(video.videoWidth, video.videoHeight, config.maxWidth, config.maxHeight);
    if (!canvas || canvas.width !== size.width || canvas.height !== size.height) {
      canvas = makeCanvas(size.width, size.height);
      context = canvas.getContext('2d', { willReadFrequently: true });
    }
    context.drawImage(video, 0, 0, size.width, size.height);
    const time = {
      sampledAt: now,
      mediaTime: metadata ? finite(metadata.mediaTime) : finite(video.currentTime),
      presentationTime: finite(metadata?.presentationTime),
      expectedDisplayTime: finite(metadata?.expectedDisplayTime),
      captureTime: finite(metadata?.captureTime),
      receiveTime: finite(metadata?.receiveTime),
      rtpTimestamp: finite(metadata?.rtpTimestamp),
      presentedFrames: finite(metadata?.presentedFrames),
    };
    Object.assign(time, clockForStream(video.srcObject)?.frameTime(time));
    // Each consumer gets its own pixels (the sampler may transfer them).
    /** @returns {TapFrame} */
    const describe = () => ({
      index: stats.processed + stats.errors,
      image: context.getImageData(0, 0, size.width, size.height),
      width: size.width,
      height: size.height,
      sourceWidth: video.videoWidth,
      camera: intrinsics(size.width, size.height, options.longFov?.()),
      sourceHeight: video.videoHeight,
      source: metadata ? 'rvfc' : 'timer',
      time,
    });
    stats.source = metadata ? 'rvfc' : 'timer';
    stats.lastTime = time;
    if (sample) {
      stats.sampledOut++;
      options.sampler.take(describe());
    }
    if (process) void run(processor, describe());
  }

  async function run(target, frame) {
    busy = true;
    const start = performance.now();
    try {
      const result = await target.process(frame);
      if (target !== processor) return;
      const latency = performance.now() - start;
      stats.processed++;
      latencyTotal += latency;
      stats.lastLatencyMs = latency;
      stats.maxLatencyMs = Math.max(stats.maxLatencyMs ?? 0, latency);
      stats.meanLatencyMs = latencyTotal / stats.processed;
      completions.push(performance.now());
      if (result && typeof result.summary === 'string') stats.lastSummary = result.summary;
      if (target === processor) options.onResult?.(result, frame);
    } catch (error) {
      if (target !== processor) return;
      stats.errors++;
      stats.lastError = String(error?.message ?? error);
      options.onError?.(error);
    } finally {
      busy = false;
    }
  }

  return {
    config,
    get processor() {
      return processor;
    },
    get running() {
      return running;
    },
    get rvfc() {
      return rvfc;
    },
    /** Swap processors. An in-flight call finishes but its result is not reported. */
    setProcessor(next) {
      if (processor && processor !== next) processor.dispose?.();
      processor = next;
    },
    start() {
      if (running) return;
      running = true;
      schedule();
    },
    stop() {
      running = false;
      if (handle === undefined) return;
      if (rvfc) video.cancelVideoFrameCallback(handle);
      else clearTimeout(handle);
      handle = undefined;
    },
    /** Snapshot of counters; fps counts completed processor calls in the last 2 s. */
    stats() {
      const now = performance.now();
      while (completions.length && completions[0] < now - 2000) completions.shift();
      stats.fps = completions.length / 2;
      return { ...stats, busy };
    },
  };
}

// Frame-difference motion: mean absolute luminance change from the previous
// sampled frame, in grey levels (0–255), with a magnitude preview. It proves
// the pipeline; it is not a spatial measurement.
export function createMotionProcessor() {
  let previous;
  return {
    name: 'Motion (frame difference)',
    process(frame) {
      const { data } = frame.image;
      const pixels = frame.width * frame.height;
      const luma = new Uint8ClampedArray(pixels);
      for (let i = 0; i < pixels; i++) {
        luma[i] = (data[4 * i] * 77 + data[4 * i + 1] * 150 + data[4 * i + 2] * 29) >> 8;
      }
      const preview = new ImageData(frame.width, frame.height);
      let total = 0;
      const comparable = previous?.length === pixels;
      for (let i = 0; i < pixels; i++) {
        const diff = comparable ? Math.abs(luma[i] - previous[i]) : 0;
        total += diff;
        const v = Math.min(255, diff * 4);
        preview.data.set([v, v >> 1, 255 - v, 255], 4 * i);
      }
      previous = luma;
      const motion = comparable ? total / pixels : undefined;
      return {
        motion,
        preview,
        summary: motion === undefined ? 'first frame' : `motion ${motion.toFixed(2)} grey levels`,
      };
    },
    dispose() {
      previous = undefined;
    },
  };
}

function formatMs(value) {
  return value === undefined ? '—' : value.toFixed(1) + ' ms';
}

/**
 * Adds a toggle button and a small stats overlay to `container`.
 * `extraProcessors` maps option labels to async factories, e.g. the opt-in
 * depth processor, so heavy code loads only when chosen.
 */
export function mountFrameTap(container, video, { extraProcessors = {}, ...options } = {}) {
  // Declared before the elements it uses; only called after they exist.
  const showPreview = (result, frame) => {
    if (benchmark && result?.timings) measure(result);
    options.onResult?.(result, frame);
    if (panel.hidden || !(result?.preview instanceof ImageData)) return;
    preview.width = result.preview.width;
    preview.height = result.preview.height;
    preview.getContext('2d').putImageData(result.preview, 0, 0);
  };
  const tap = createFrameTap(video, {
    ...options,
    onResult: showPreview,
    longFov: () => calibration(),
    onError(error) {
      if (benchmark) endBenchmark('Benchmark failed. Check the error below.');
      if (select.value === DEPTH_LABEL) {
        tap.setProcessor(undefined);
        run.hidden = true;
        options.onDepthState?.('error', error.message);
      }
      options.onError?.(error);
    },
    processor: createMotionProcessor(),
  });
  const toggle = document.createElement('button');
  toggle.type = 'button';
  toggle.textContent = 'Frame stats';
  toggle.setAttribute('aria-expanded', 'false');
  toggle.style.minHeight = '44px';
  const panel = document.createElement('div');
  panel.hidden = true;
  panel.setAttribute('role', 'region');
  panel.setAttribute('aria-label', 'Frame processing statistics');
  Object.assign(panel.style, {
    position: 'fixed',
    right: '0.75rem',
    bottom: '4.5rem',
    zIndex: '2',
    maxHeight: 'calc(100dvh - 6rem)',
    overflow: 'auto',
    maxWidth: 'min(22rem, calc(100% - 1.5rem))',
    padding: '0.6rem 0.75rem',
    borderRadius: '0.55rem',
    background: '#091721e6',
    border: '1px solid #35505e',
    font: '0.8rem/1.4 monospace',
  });
  const select = document.createElement('select');
  select.setAttribute('aria-label', 'Frame processor');
  select.style.minHeight = '44px';
  select.style.maxWidth = '100%';
  const labels = ['Motion (frame difference)', ...Object.keys(extraProcessors)];
  for (const label of labels) select.append(new Option(label, label));
  const text = document.createElement('pre');
  text.style.margin = '0.4rem 0';
  text.style.whiteSpace = 'pre-wrap';
  const preview = document.createElement('canvas');
  preview.setAttribute('aria-label', 'Processor preview');
  preview.style.width = '100%';
  preview.style.imageRendering = 'pixelated';
  const run = document.createElement('button');
  run.type = 'button';
  run.hidden = true;
  run.textContent = 'Benchmark depth';
  const report = document.createElement('output');
  report.style.display = 'block';
  report.setAttribute('aria-live', 'polite');
  panel.append(select, run, report);
  const calibration = mountCalibration(panel, video);
  panel.append(text, preview);
  container.append(toggle, panel);

  let benchmark;
  function endBenchmark(message) {
    benchmark = undefined;
    report.textContent = message;
    run.disabled = false;
  }
  run.onclick = () => {
    if (!tap.running) return endBenchmark('Start the live video first.');
    benchmark = { samples: [] };
    run.disabled = true;
    report.textContent = 'Warming up…';
  };
  function measure(result) {
    const { samples } = benchmark;
    if (!benchmark.size) {
      benchmark.size = [result.width, result.height];
      benchmark.dropped = tap.stats().dropped;
      benchmark.start = performance.now();
    } else {
      const [width, height] = benchmark.size;
      if (width !== result.width || height !== result.height)
        return endBenchmark('Frame shape changed. Run the benchmark again.');
      samples.push(result.timings.inferenceMs);
      if (samples.length === 5) {
        const fps = (samples.length * 1000) / (performance.now() - benchmark.start);
        samples.sort((a, b) => a - b);
        return endBenchmark(
          `${tap.processor.provider} · ${width}×${height} · 5 frames · median inference ${formatMs(samples[2])} · ${fps.toFixed(1)} processed fps · ${tap.stats().dropped - benchmark.dropped} busy drops`,
        );
      }
    }
    report.textContent = `Measuring ${samples.length}/5…`;
  }
  video.addEventListener('pause', () => {
    if (benchmark) endBenchmark('Benchmark interrupted.');
  });
  let controller;
  let loading = '';
  select.onchange = async () => {
    controller?.abort();
    controller = new AbortController();
    const { signal } = controller;
    run.hidden = true;
    endBenchmark('');
    loading = '';
    preview.width = 0;
    const label = select.value;
    if (label === labels[0]) {
      tap.setProcessor(createMotionProcessor());
      options.onDepthState?.('off');
      return;
    }
    if (label === DEPTH_LABEL) options.onDepthState?.('loading');
    loading = `Loading ${label}…`;
    tap.setProcessor(undefined);
    try {
      const next = await extraProcessors[label]({ signal });
      if (signal.aborted) return next.dispose?.();
      tap.setProcessor(next);
      run.hidden = !next.provider;
      loading = '';
      if (label === DEPTH_LABEL) options.onDepthState?.('ready');
    } catch (error) {
      if (signal.aborted) return;
      loading = `${label} unavailable: ${error?.message ?? error}`;
      if (label === DEPTH_LABEL) options.onDepthState?.('error', loading);
    }
  };
  video.addEventListener('emptied', () => {
    select.selectedIndex = 0;
    void select.onchange();
  });
  const render = () => {
    const s = tap.stats();
    const t = s.lastTime ?? {};
    const sync = clockForStream(video.srcObject)?.estimate();
    text.textContent = [
      loading,
      `processor ${tap.processor?.name ?? 'none'}${s.busy ? ' (busy)' : ''}`,
      `cap ${tap.config.maxFps} fps · ${tap.config.maxWidth}×${tap.config.maxHeight} · ${s.source ?? '—'}`,
      `processed ${s.fps.toFixed(1)} fps · total ${s.processed}`,
      `dropped (busy) ${s.dropped} · rate-skipped ${s.rateSkipped} · errors ${s.errors}`,
      s.sampledOut ? `also to visual odometry ${s.sampledOut}` : '',
      `latency last ${formatMs(s.lastLatencyMs)} · mean ${formatMs(s.meanLatencyMs)} · max ${formatMs(s.maxLatencyMs)}`,
      `mediaTime ${t.mediaTime?.toFixed(3) ?? '—'} s · rtp ${t.rtpTimestamp ?? '—'}`,
      `capture−receive ${t.captureTime !== undefined && t.receiveTime !== undefined ? (t.receiveTime - t.captureTime).toFixed(1) + ' ms' : '—'}`,
      sync
        ? `phone offset ${formatMs(sync.offsetMs)} | RTT ${formatMs(sync.rttMs)}`
        : 'phone clock unavailable or warming up',
      sync && t.phoneCaptureUs !== undefined
        ? `phone capture ~${t.phoneCaptureUs} us | clock only +/-${t.clockUncertaintyUs} us`
        : sync && t.phoneReceiveUs !== undefined
          ? `phone receive ~${t.phoneReceiveUs} us (capture unknown)`
          : 'phone capture time unavailable',
      s.lastSummary ?? '',
      s.lastError ? `last error: ${s.lastError}` : '',
    ]
      .filter(Boolean)
      .join('\n');
  };
  let timer;
  toggle.onclick = () => {
    panel.hidden = !panel.hidden;
    toggle.setAttribute('aria-expanded', String(!panel.hidden));
    clearInterval(timer);
    if (!panel.hidden) {
      render();
      timer = setInterval(render, 500);
    }
  };
  return { tap, toggle, panel };
}

/**
 * Viewer hook: one call from live-viewer.mjs. Mounts the toggle into
 * #frame-tap, runs the tap while the video plays and offers the experimental
 * depth processor only on explicit selection.
 */
export const DEPTH_LABEL = 'Depth (experimental, local model)';

export function attachLiveFrames(
  video,
  container = document.getElementById('frame-tap'),
  { onResult, onDepthState, sampler } = {},
) {
  if (!container) return undefined;
  const mounted = mountFrameTap(container, video, {
    onResult,
    onDepthState,
    sampler,
    extraProcessors: {
      [DEPTH_LABEL]: async ({ signal }) =>
        (await import('./live-depth.mjs')).createDepthProcessor({ signal }),
    },
  });
  // Select the depth processor, as if chosen in the Frame stats panel.
  mounted.enableDepth = (enabled = true) => {
    const select = mounted.panel.querySelector('select');
    if (enabled) select.value = DEPTH_LABEL;
    else select.selectedIndex = 0;
    void select.onchange();
  };
  video.addEventListener('playing', () => mounted.tap.start());
  for (const type of ['pause', 'ended', 'emptied']) {
    video.addEventListener(type, () => mounted.tap.stop());
  }
  return mounted;
}
