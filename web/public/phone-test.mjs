/* global MediaRecorder */
// The guided phone test on camera.html (docs/phone-test.md). It watches the
// real pairing, camera and sensor code of that page, shows one step at a
// time, and records raw video, frame times and sensor messages for replay.
import { STEPS, STILL_MS, createGyroMean, walkDistance } from './phone-test-steps.mjs';
import { createUploader } from './phone-test-upload.mjs';
import { createRecorder } from './live-record.mjs';
import { microseconds } from './live-sensors.mjs';

const VIDEO_BPS = 5_000_000;
const MAX_FRAMES = 60_000;
const MAX_SEGMENTS = 30;
const TYPES = ['video/webm;codecs=h264', 'video/webm;codecs=vp8', 'video/webm', 'video/mp4'];

/** Mounts the guide in `section`; `video` is the phone's own preview. */
export function createPhoneTest({ section, video, onSaved }) {
  const find = (selector) => section.querySelector(selector);
  const ui = {
    progress: find('#guide-progress'),
    title: find('h2'),
    text: find('#guide-text'),
    live: find('#guide-live'),
    distanceRow: find('#guide-distance-row'),
    distance: find('#guide-distance'),
    note: find('#guide-note'),
    noteRow: find('#guide-note-row'),
    main: find('#guide-main'),
    pass: find('#guide-pass'),
    fail: find('#guide-fail'),
    skip: find('#guide-skip'),
    redo: find('#guide-redo'),
    save: find('#guide-save'),
    summary: find('#guide-summary'),
  };
  const results = new Map();
  const videos = [];
  const frames = [];
  const recorder = createRecorder();
  const probe = {};
  let index = 0;
  let step;
  let startedMs; // of the current step, or of its Start tap
  let decided = false; // the current step waits for Continue
  let running = false; // a timed or walk step is between Start and its end
  let gyro;
  let uploader;
  let segment;
  let stream;
  let timer;
  let wakeLock;
  let leaving = false;
  let framesFull = false;

  // --- Recording ---------------------------------------------------------
  function startSegment() {
    if (!stream || segment || leaving || videos.length >= MAX_SEGMENTS) return;
    const entry = { name: '', mime: '', started_us: '', stopped: '' };
    if (!globalThis.MediaRecorder) return;
    const mimeType = TYPES.find((type) => MediaRecorder.isTypeSupported(type));
    let media;
    try {
      media = new MediaRecorder(stream, { mimeType, videoBitsPerSecond: VIDEO_BPS });
    } catch {
      return;
    }
    entry.mime = media.mimeType || mimeType || '';
    entry.name = `video-${videos.length}.${entry.mime.includes('mp4') ? 'mp4' : 'webm'}`;
    const own = { media, entry };
    own.done = new Promise((resolve) => {
      media.onstart = () => (entry.started_us = microseconds(performance.now()));
      media.ondataavailable = ({ data }) => {
        if (!data.size || entry.stopped) return;
        if (!uploader.append(entry.name, data)) {
          entry.stopped = 'The desktop could not store video fast enough';
          if (media.state !== 'inactive') media.stop();
        }
      };
      media.onerror = () => (entry.stopped ||= 'The browser stopped recording');
      media.onstop = resolve;
    });
    media.start(1000);
    segment = own;
    videos.push(entry);
  }
  async function stopSegment() {
    const own = segment;
    segment = undefined;
    if (!own) return;
    if (own.media.state !== 'inactive') own.media.stop();
    await Promise.race([own.done, new Promise((resolve) => setTimeout(resolve, 3000))]);
  }
  // Frame times share the sensor clock (phone performance.now()).
  function watchFrames() {
    if (!video.requestVideoFrameCallback) return;
    video.requestVideoFrameCallback((now, data) => {
      if (leaving) return;
      if (frames.length < MAX_FRAMES) {
        frames.push(
          JSON.stringify({
            segment: segment ? videos.length - 1 : null,
            now_ms: now,
            capture_ms: data.captureTime ?? null,
            media_s: data.mediaTime,
            width: data.width,
            height: data.height,
          }) + '\n',
        );
      } else framesFull = true;
      watchFrames();
    });
  }
  function report(complete) {
    return new Blob([
      JSON.stringify({
        format: 'verimap-phone-test',
        version: 1,
        created_unix_ms: String(Date.now()),
        user_agent: navigator.userAgent.slice(0, 512),
        complete,
        frames_full: framesFull,
        steps: STEPS.filter(({ id }) => results.has(id)).map(({ id }) => results.get(id)),
        videos,
      }),
    ]);
  }
  function save(complete, everything) {
    if (!uploader) return;
    if (everything) {
      uploader.replace(
        'sensors.jsonl',
        new Blob(recorder.parts({ createdUnixMs: Date.now(), userAgent: navigator.userAgent })),
      );
      uploader.replace('frames.jsonl', new Blob(frames));
    }
    uploader.replace('report.json', report(complete));
  }
  async function keepAwake() {
    try {
      wakeLock = await navigator.wakeLock?.request('screen');
    } catch {
      // Not available: the screen may dim while walking.
    }
  }

  // --- Steps -------------------------------------------------------------
  const current = () => ({ ...probe, now: performance.now(), gyroRps: gyro?.mean() });

  function show(result) {
    ui.progress.textContent = `Step ${index + 1} of ${STEPS.length}`;
    ui.title.textContent = step.title;
    ui.text.textContent = step.text;
    ui.live.textContent = result ? `${result.status}: ${result.detail}` : '';
    ui.distanceRow.hidden = step.kind !== 'walk' || running || decided;
    ui.pass.hidden = step.kind !== 'question';
    ui.fail.hidden = running || decided;
    ui.skip.hidden = running || decided;
    ui.noteRow.hidden = running;
    ui.main.hidden = !decided && (step.kind === 'timed' ? running : step.kind !== 'walk');
    ui.main.textContent = decided ? 'Continue' : running ? 'Done' : 'Start';
    ui.redo.hidden = !decided || !uploader || probe.ended !== undefined;
  }
  function open(position) {
    index = position;
    step = STEPS[index];
    if (!step) {
      void complete();
      return;
    }
    running = decided = false;
    startedMs = performance.now();
    if (step.id === 'lock') {
      probe.lock = undefined;
      // The browser may be killed while locked: store everything first.
      save(false, true);
    }
    ui.note.value = '';
    show();
  }
  function decide(result, extra = {}) {
    running = false;
    results.set(step.id, {
      id: step.id,
      title: step.title,
      ...result,
      note: ui.note.value.trim().slice(0, 500),
      started_us: microseconds(startedMs),
      ended_us: microseconds(performance.now()),
      ...extra,
    });
    save(false, false);
  }
  function next() {
    // A note typed after an automatic result still counts.
    const result = results.get(step.id);
    if (result) result.note = ui.note.value.trim().slice(0, 500);
    // Nothing after a lost call can be tested.
    open(probe.ended === undefined ? index + 1 : STEPS.length);
  }
  function answer(status) {
    decide({ status, detail: '' });
    next();
  }
  ui.pass.onclick = () => answer('pass');
  ui.fail.onclick = () => answer('fail');
  ui.skip.onclick = () => answer('skip');
  ui.redo.onclick = () => open(index);
  ui.main.onclick = () => {
    if (decided) {
      next();
      return;
    }
    if (!running) {
      if (step.kind === 'walk' && walkDistance(ui.distance.value) === undefined) {
        ui.live.textContent = 'Enter a distance from 1 to 100 metres.';
        return;
      }
      running = true;
      startedMs = performance.now();
      gyro = createGyroMean();
      show();
      return;
    }
    settle(
      { status: 'pass', detail: 'Recorded. The estimate is in the summary' },
      { distance_m: walkDistance(ui.distance.value) },
    );
  };
  // Shows a result and waits for Continue, so a person can redo the step.
  function settle(result, extra) {
    decided = true;
    decide(result, extra);
    show(result);
  }

  function tick() {
    if (!step || decided) return;
    const now = current();
    if (step.kind === 'auto') {
      const result = step.check(now);
      if (result?.status === 'pass') {
        decide(result);
        open(index + 1);
        return;
      }
      if (result) {
        settle(result);
        return;
      }
      ui.live.textContent = step.waiting(now);
    } else if (step.kind === 'timed' && running) {
      const left = STILL_MS - (now.now - startedMs);
      if (left <= 0) settle(step.finish(now));
      else ui.live.textContent = `Hold still… ${Math.ceil(left / 1000)}`;
    } else if (step.kind === 'walk' && running) ui.live.textContent = 'Recording your walk…';
  }

  // --- Saving ------------------------------------------------------------
  async function complete() {
    step = undefined;
    leaving = true;
    clearInterval(timer);
    for (const key of ['distanceRow', 'noteRow', 'main', 'pass', 'fail', 'skip', 'redo', 'save'])
      ui[key].hidden = true;
    ui.progress.textContent = '';
    ui.title.textContent = 'Saving the test';
    ui.text.textContent = 'Keep this page open.';
    ui.live.textContent = '';
    try {
      await stopSegment();
      if (!uploader) throw Error('The test never connected to the desktop.');
      save(true, true);
      await uploader.settle();
      const { summary } = await uploader.finish();
      ui.title.textContent = 'Test saved';
      ui.text.textContent = 'You can close this page. The files are on the desktop.';
      ui.summary.textContent = summary;
      ui.summary.hidden = false;
      void wakeLock?.release().catch(() => {});
      onSaved();
    } catch (error) {
      ui.title.textContent = 'Not saved';
      ui.text.textContent = error.message;
      ui.save.hidden = !uploader;
    }
  }
  ui.save.onclick = () => {
    uploader.retry();
    void complete();
  };

  section.hidden = false;
  ui.title.textContent = 'Guided phone test';
  ui.text.textContent = 'Tap Start streaming to begin.';
  for (const key of ['distanceRow', 'noteRow', 'main', 'pass', 'fail', 'skip', 'redo', 'save'])
    ui[key].hidden = true;

  // Hooks called by camera.mjs, in the order they happen.
  return {
    /** Keeps every message actually sent on the sensor channel. */
    tap(channel) {
      const send = channel.send.bind(channel);
      recorder.start();
      channel.send = (text) => {
        send(text);
        recorder.record(text);
        if (running) gyro?.add(text);
      };
    },
    /** The phone joined: claims a test on the server and starts recording. */
    async paired(key, live) {
      const response = await fetch('/phone-test/start', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ key }),
      });
      const data = await response.json();
      if (!response.ok) throw Error(data.error || 'Could not start the phone test.');
      if (leaving || probe.ended !== undefined) return;
      uploader = createUploader({
        token: data.token,
        onLost(name, reason) {
          const entry = videos.find((item) => item.name === name);
          if (entry) entry.stopped = reason.slice(0, 100);
        },
      });
      stream = live;
      startSegment();
      watchFrames();
      void keepAwake();
      open(0);
      timer = setInterval(tick, 200);
    },
    status(message) {
      probe.status = message;
    },
    sensors(snapshot) {
      probe.sensors = snapshot;
    },
    visibility(hidden, now) {
      if (hidden) {
        probe.lock = { pausedMs: now };
        void stopSegment();
      } else {
        if (probe.lock) probe.lock.resumedMs = now;
        void keepAwake();
        startSegment();
      }
    },
    /** The call ended. What was recorded can still be saved. */
    ended(message) {
      if (leaving || probe.ended !== undefined) return;
      probe.ended = message.slice(0, 300);
      if (!step) {
        ui.text.textContent = message + ' Reload this page and scan again.';
        return;
      }
      if (step.id === 'lock') return; // tick() turns this into its result
      if (decided) return;
      settle({ status: 'fail', detail: 'The call ended: ' + probe.ended });
    },
  };
}
