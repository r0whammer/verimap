/* global document, history, location, MediaRecorder */
import {
  createSensorSender,
  describeSensors,
  requestMotionPermission,
  startPhoneSensors,
} from './live-sensors.mjs';
import { readPairingCode, readTestFlag } from './live-qr.mjs';
const video = document.querySelector('video');
const status = document.querySelector('output');
const record = document.querySelector('#record');
const stop = document.querySelector('#stop');
const save = document.querySelector('#save');
const pair = document.querySelector('#pair');
const local = document.querySelector('#local');
const code = document.querySelector('#code');
const start = document.querySelector('#stream');
const sensorStatus = document.querySelector('#sensor-status');
let active;
// The guided phone test, when the scanned link asks for it (docs/phone-test.md).
let guide;

function showSensors(session) {
  if (active !== session || !session.sensors) return;
  const snapshot = session.sensors.snapshot();
  guide?.sensors(snapshot);
  const lines = describeSensors(snapshot);
  sensorStatus.replaceChildren(
    ...lines.map((text) => {
      const item = document.createElement('li');
      item.textContent = text;
      return item;
    }),
  );
  sensorStatus.hidden = false;
}

if (!globalThis.isSecureContext || !navigator.mediaDevices?.getUserMedia) {
  status.textContent = 'Open this page directly in Chrome over trusted HTTPS for camera access.';
  record.disabled = start.disabled = true;
} else {
  if (!globalThis.MediaRecorder) local.hidden = true;
  if (!globalThis.RTCPeerConnection) {
    pair.hidden = true;
    status.textContent = 'WebRTC streaming is unavailable in this browser.';
  }
}

// A scanned pairing QR code opens camera.html#code=NNNNNN. Pre-fill the form
// but wait for a tap: camera permission needs a user gesture. Remove the
// fragment at once so a reload or shared tab cannot reuse a spent code.
const { test, hash } = readTestFlag(location.hash);
const linked = readPairingCode(hash);
if (linked !== undefined) {
  history.replaceState(history.state, '', location.pathname + location.search);
  if (linked === null) {
    status.textContent =
      'The scanned link has no valid code. Enter the code shown on your desktop.';
  } else if (!start.disabled && !pair.hidden) {
    code.value = linked;
    status.textContent = 'Code filled in from the QR code. Tap Start streaming to pair.';
    start.focus();
  }
}
if (test && !start.disabled && !pair.hidden) {
  // Not before the guide is ready: it has to see the whole session.
  start.disabled = local.hidden = true;
  const { createPhoneTest } = await import('./phone-test.mjs');
  guide = createPhoneTest({
    section: document.querySelector('#guide'),
    video,
    onSaved: closeCamera,
  });
  start.disabled = false;
}

function stopTracks(stream) {
  stream?.getTracks().forEach((track) => track.stop());
}

function finish(session, message) {
  if (session !== active) return;
  active = undefined;
  clearTimeout(session.timer);
  clearInterval(session.sensorTimer);
  session.sensors?.stop();
  sensorStatus.hidden = true;
  sensorStatus.replaceChildren();
  stopTracks(session.stream);
  session.controller.abort();
  session.disconnect?.();
  video.srcObject = null;
  video.controls = true;
  video.hidden = save.hidden;
  if (!save.hidden) video.src = save.href;
  stop.hidden = true;
  // A test keeps its own page state; a new one needs a fresh scan.
  pair.hidden = !!guide || !globalThis.RTCPeerConnection;
  local.hidden = !!guide || !globalThis.MediaRecorder;
  status.textContent = message;
  guide?.ended(message);
}

function collect(session, resumedAt) {
  session.sensors = startPhoneSensors({
    sender: session.sender,
    permission: session.sensorPermission,
    onState: () => showSensors(session),
    resumedAt,
  });
  showSensors(session);
}

async function streamLive(session, pairingCode) {
  const { connectLive } = await import('./live-peer.mjs');
  if (active !== session) return;
  const disconnect = await connectLive({
    role: 'phone',
    code: pairingCode,
    stream: session.stream,
    signal: session.controller.signal,
    // Sensors are best effort: any failure here leaves the video untouched.
    onChannel(channel) {
      try {
        guide?.tap(channel);
        session.sender = createSensorSender(channel);
        collect(session);
        session.sensorTimer = setInterval(() => showSensors(session), 1000);
      } catch {
        channel.close();
      }
    },
    onKey(key) {
      guide?.paired(key, session.stream).catch((error) => {
        finish(session, 'Phone test not started: ' + error.message);
      });
    },
    onStatus(message) {
      if (active !== session) return;
      status.textContent = message;
      guide?.status(message);
    },
    onEnd(message) {
      finish(session, message || 'Stream ended. Camera off.');
    },
  });
  if (session === active) session.disconnect = disconnect;
  else disconnect();
}

function recordLocal(session) {
  const recorder = new MediaRecorder(session.stream);
  session.recorder = recorder;
  const parts = [];
  recorder.ondataavailable = ({ data }) => {
    if (data.size) parts.push(data);
  };
  recorder.onerror = () => finish(session, 'Recording failed. Close other camera apps and retry.');
  recorder.onstop = () => {
    if (active !== session) return;
    if (!parts.length) {
      finish(session, 'No video captured. Try recording for a few seconds.');
      return;
    }
    const type = parts[0].type || recorder.mimeType;
    if (!save.hidden) URL.revokeObjectURL(save.href);
    save.href = URL.createObjectURL(new Blob(parts, { type }));
    save.download = 'verimap-' + Date.now() + (type.includes('mp4') ? '.mp4' : '.webm');
    save.hidden = false;
    finish(session, 'Camera off. Preview your clip or save it before leaving.');
  };
  recorder.start(1000);
  status.textContent = 'Recording video · stops automatically after 30 seconds.';
  session.timer = setTimeout(closeCamera, 30000);
}

async function begin(pairingCode, sensorPermission) {
  if (active) return;
  const session = { controller: new AbortController(), sensorPermission };
  active = session;
  pair.hidden = local.hidden = true;
  video.pause();
  video.removeAttribute('src');
  video.hidden = true;
  stop.hidden = false;
  stop.textContent = 'Cancel';
  status.textContent = 'Waiting for camera permission…';
  try {
    session.stream = await navigator.mediaDevices.getUserMedia({
      video: { facingMode: { ideal: 'environment' }, width: { ideal: 1280 } },
      audio: false,
    });
    if (session !== active) {
      stopTracks(session.stream);
      return;
    }
    if (document.hidden) {
      finish(session, 'Camera closed while the tab was hidden.');
      return;
    }
    session.stream.getVideoTracks()[0].onended = () => {
      if (active === session) closeCamera();
    };
    video.controls = false;
    video.hidden = false;
    video.srcObject = session.stream;
    await video.play();
    if (active !== session) return;
    if (pairingCode) {
      stop.textContent = 'Stop streaming';
      status.textContent = 'Connecting to desktop…';
      await streamLive(session, pairingCode);
    } else {
      stop.textContent = 'Stop recording';
      recordLocal(session);
    }
  } catch (error) {
    finish(
      session,
      error.name === 'NotAllowedError'
        ? 'Camera blocked. Check camera access for this site and for Chrome in Android settings.'
        : error.message || 'Unable to start. Please retry.',
    );
  }
}

function closeCamera() {
  if (!active) return;
  if (active.recorder) {
    if (active.recorder.state === 'recording') active.recorder.stop();
    stopTracks(active?.stream);
    return;
  }
  finish(active, 'Camera off. Streaming stopped.');
}

document.querySelector('form').onsubmit = (event) => {
  event.preventDefault();
  if (start.disabled || !/^[0-9]{6}$/.test(code.value) || active) return;
  // iOS only grants motion access from inside the tap, before any await.
  void begin(code.value, requestMotionPermission());
};
record.onclick = () => {
  if (!save.hidden && !globalThis.confirm('Replace this clip? Save it first to keep it.')) return;
  void begin();
};
stop.onclick = closeCamera;
document.addEventListener('visibilitychange', () => {
  const session = active;
  if (!session?.sender) {
    // Local recordings and unfinished pairing still close on hide.
    if (document.hidden) closeCamera();
    return;
  }
  const hidden = document.hidden;
  if (hidden === !!session.paused) return;
  const now = performance.now();
  const track = session.stream.getVideoTracks()[0];
  if (hidden) {
    track.enabled = false;
    session.sensors?.stop();
    session.sensors = undefined;
  }
  const state = hidden ? 'paused' : 'resumed';
  if (!session.sender.submit('visibility', { state }, now)) {
    finish(session, 'Could not report phone visibility. Camera off. Pair again.');
    return;
  }
  session.paused = hidden;
  guide?.visibility(hidden, now);
  if (!hidden) {
    track.enabled = true;
    collect(session, now);
    void video.play().catch(() => {
      if (active === session && !session.paused) closeCamera();
    });
  }
});
globalThis.addEventListener('pagehide', closeCamera);
