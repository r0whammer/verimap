/* global document, location */
import { connectLive } from './live-peer.mjs';
import { createSensorView } from './live-sensors-view.mjs';
import { attachLiveMap } from './live-map.mjs';
import { attachLiveFrames } from './live-frames.mjs';
import { attachRecordingPanel } from './live-record.mjs';
import { attachWalkPanel } from './live-walk.mjs';
import { encodeQr, pairingUrl, phoneTestUrl, qrPath } from './live-qr.mjs';
import { createPoseUpload } from './phone-test-desktop.mjs';

const get = (selector) => document.querySelector(selector);
const video = get('video');
const depthButton = get('#map-depth');
const depthNotice = get('#depth-notice');
let depthActive = false;
// Depth results go to the current session's map, which decides whether to
// send them to the core.
const frames = attachLiveFrames(video, undefined, {
  onDepthState(state, reason) {
    depthActive = state === 'ready' || state === 'loading';
    depthButton.textContent = {
      off: 'Map with depth',
      loading: 'Cancel depth loading',
      ready: 'Stop depth mapping',
      error: 'Retry depth mapping',
    }[state];
    depthNotice.textContent =
      state === 'error'
        ? 'Depth stopped. Check the local model files and retry. ' + reason
        : state === 'loading'
          ? 'Loading depth model…'
          : '';
  },
  onResult(result, frame) {
    if (result?.grid) current?.detachMap?.depth?.(result, frame);
  },
  // Frames for the experimental visual odometry, only while it is on.
  sampler: {
    wants: () => current?.detachMap?.wantsFrames?.() === true,
    take: (frame) => current?.detachMap?.videoFrame?.(frame),
  },
});
if (depthButton && frames) {
  depthButton.onclick = () => frames.enableDepth(!depthActive);
}
const status = get('#status');
const gap = get('#phone-gap');
function showStatus(message) {
  if (message === 'Live' && current?.mapStopped) message = 'Map stopped';
  else if (message === 'Live' && current?.visibility?.state === 'paused') message = 'Phone paused';
  else if (message === 'Live' && current?.waiting) message = 'Video stalled';
  status.classList.toggle('live', message === 'Live');
  status.textContent = message;
}
const code = get('#code');
const stop = get('#stop');
const retry = get('#retry');
const play = get('#play');
const link = get('#url');
const copy = get('#copy');
const sensors = createSensorView(get('#sensors'));
// Replay feeds a recorded walk to a fresh map session in place of a phone.
const recording = attachRecordingPanel({
  onReplay(channel) {
    finish('Replaying a recording without a phone. Pair again for live data.');
    depthButton.hidden = true;
    sensors.attach(channel);
    const detachMap = attachLiveMap(channel, { replay: true });
    return {
      cleanup() {
        detachMap();
        sensors.detach();
      },
      // Keep headroom below the map's 256-message buffer.
      room: () => 200 - detachMap.pending(),
    };
  },
});
// A walk saved by an earlier page opens read-only, like a replay, in place
// of pairing. New live maps save through the panel's options.
const walk = attachWalkPanel({
  onView() {
    recording.stopReplay();
    finish('Viewing the saved walk read-only. Pair again for live data.');
    depthButton.hidden = true;
    const restored = { detachMap: attachLiveMap(new EventTarget(), { restore: true }) };
    current = restored;
  },
});
const saving = { save: walk.options, onSave: walk.update };
const qr = get('#qr');
// The guided phone test (docs/phone-test.md): the QR code opens the steps on
// the phone, and positions estimated here are saved with the test.
const testing = new URLSearchParams(location.search).has('test');
const poses = testing ? createPoseUpload() : undefined;
get(testing ? '#test-on' : '#test-off').hidden = false;
if (testing) get('#map-vo').checked = true;
function keepPose(text) {
  recording.record(text);
  poses?.add(text);
}
/**
 * Injects one external relative pose message (contract v1 `relative_pose`,
 * docs/live-ingest.md#relative-pose) produced on this desktop into the
 * current map session. Returns false when no map is attached or its
 * transport is full.
 */
export function injectRelativePose(text) {
  return current?.detachMap?.relativePose?.(text) ?? false;
}
function showCode(value) {
  const url = value
    ? (testing ? phoneTestUrl : pairingUrl)(location.origin, value)
    : location.origin + '/camera.html';
  link.href = link.textContent = url;
  code.textContent = value ?? '······';
  qr.classList.toggle('pending', !value);
  if (!value) {
    qr.querySelector('path').removeAttribute('d');
    return;
  }
  const symbol = encodeQr(url);
  const side = symbol.size + 8;
  qr.setAttribute('viewBox', `0 0 ${side} ${side}`);
  qr.querySelector('path').setAttribute('d', qrPath(symbol, 4));
}
showCode();
copy.hidden = !navigator.clipboard;
copy.onclick = async () => {
  try {
    await navigator.clipboard.writeText(link.href);
    copy.textContent = 'Copied';
  } catch {
    copy.textContent = 'Copy manually';
  }
  setTimeout(() => {
    copy.textContent = 'Copy link';
  }, 2500);
};

// Ignore callbacks from a previous attempt, including a late pairing response.
let current;
function finish(message) {
  frames?.enableDepth(false);
  const session = current;
  current = undefined;
  poses?.stop();
  session?.close?.();
  session?.detachMap?.();
  recording.detach();
  sensors.detach();
  video.srcObject = null;
  video.hidden = play.hidden = stop.hidden = get('#instructions').hidden = true;
  showCode();
  get('section').hidden = retry.hidden = false;
  get('h1').textContent = 'Session ended';
  gap.hidden = true;
  status.classList.remove('live');
  status.textContent = message || 'Phone disconnected.';
}

async function pair() {
  recording.stopReplay('Replay stopped for pairing.');
  current?.detachMap?.(); // A saved walk being viewed.
  const session = {};
  current = session;
  retry.hidden = true;
  get('#instructions').hidden = stop.hidden = false;
  stop.textContent = 'Stop pairing';
  get('h1').textContent = 'Pair your phone';
  showCode();
  status.textContent = 'Starting pairing…';
  try {
    const close = await connectLive({
      role: 'desktop',
      onKey: (key) => poses?.start(key),
      onCode(value) {
        if (current !== session || video.srcObject) return;
        showCode(value);
        status.textContent = 'Waiting for phone…';
      },
      onStatus(message) {
        if (current === session) {
          session.connection = message;
          showStatus(message);
        }
      },
      onStream(stream) {
        if (current !== session) return;
        get('section').hidden = true;
        showCode();
        stop.textContent = 'Stop stream';
        video.hidden = false;
        video.srcObject = stream;
        status.textContent = 'Waiting for video…';
        video.play().catch(() => {
          if (current === session && video.srcObject === stream) play.hidden = false;
        });
      },
      onEnd(message) {
        if (current === session) finish(message);
      },
      onChannel(channel) {
        if (current === session) {
          depthButton.hidden = false;
          recording.attach(channel);
          sensors.attach(channel);
          session.detachMap?.();
          session.visibility = undefined;
          session.mapStopped = false;
          gap.hidden = true;
          session.detachMap = attachLiveMap(channel, {
            ...saving,
            onRelativePose: keepPose,
            onVisibility(boundary) {
              if (current !== session) return;
              session.visibility = boundary;
              gap.hidden = boundary.gap_us === null;
              if (!gap.hidden)
                gap.textContent = 'Phone gap: ' + BigInt(boundary.gap_us) / 1000n + ' ms';
              showStatus(session.connection ?? 'Live');
            },
            onError() {
              if (current !== session) return;
              session.mapStopped = true;
              gap.hidden = true;
              showStatus(session.connection ?? 'Live');
            },
          });
        } else channel.close();
      },
    });
    if (current === session) session.close = close;
    else close();
  } catch (error) {
    if (current === session) finish(error.message || 'Could not start pairing.');
  }
}

video.onwaiting = () => {
  if (!current || !video.srcObject || !video.currentTime) return;
  current.waiting = true;
  showStatus(current.connection ?? 'Live');
};
video.onplaying = () => {
  if (!video.srcObject) return;
  play.hidden = true;
  if (current) current.waiting = false;
  showStatus(current?.connection ?? 'Live');
};
play.onclick = () => video.play().catch(() => finish('Could not play video.'));
stop.onclick = () => finish('Stopped on this desktop.');
retry.onclick = pair;
globalThis.addEventListener('pagehide', () => finish('Pair again to reconnect.'));
void pair();
