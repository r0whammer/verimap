/* global document, XRWebGLLayer */
import { sampleFrame, recordingHeader } from './pixel-depth.mjs';

const status = document.querySelector('#status');
const start = document.querySelector('#start');
const stop = document.querySelector('#stop');
const save = document.querySelector('#save');
let recording;

async function checkSupport() {
  start.disabled = true;
  start.textContent = 'Checking AR…';
  try {
    if (!globalThis.isSecureContext) {
      throw new Error(
        'This connection is not secure. Open the trusted HTTPS scan URL on your Pixel.',
      );
    }
    if (globalThis.self !== globalThis.top) {
      throw new Error(
        'Open the scan URL directly in Chrome on your Pixel, outside this embedded preview.',
      );
    }
    if (!navigator.xr || !(await navigator.xr.isSessionSupported('immersive-ar'))) {
      if (!/Android/i.test(navigator.userAgent)) {
        throw new Error(
          'Open this page on your Pixel 7 in Chrome. The desktop preview cannot scan. Use the computer’s trusted HTTPS LAN address on the phone, not localhost.',
        );
      }
      throw new Error(
        (navigator.xr
          ? 'Chrome could not start immersive AR.'
          : 'This browser does not expose WebXR.') +
          ' Open directly in Chrome and update Chrome and Google Play Services for AR, then retry.',
      );
    }
    status.textContent =
      'Ready. Allow camera and AR access when prompted. Depth support is checked on start.';
    start.textContent = 'Start scan';
    start.onclick = startScan;
  } catch (error) {
    status.textContent = error.message;
    start.textContent = 'Retry AR check';
    start.onclick = checkSupport;
  } finally {
    start.disabled = false;
  }
}

async function capture() {
  start.disabled = true;
  status.textContent = 'Requesting AR and CPU depth…';
  let session;
  try {
    session = await navigator.xr.requestSession('immersive-ar', {
      requiredFeatures: ['depth-sensing', 'dom-overlay'],
      domOverlay: { root: document.querySelector('#overlay') },
      depthSensing: {
        usagePreference: ['cpu-optimized'],
        dataFormatPreference: ['luminance-alpha', 'float32'],
      },
    });
  } catch (error) {
    start.disabled = false;
    status.textContent =
      'Could not start AR. Check permissions and CPU depth support. ' + error.message;
    return;
  }

  let ended = false;
  let reason = '';
  let frames = [];
  function finish(message) {
    if (ended || reason) return;
    reason = message;
    stop.disabled = true;
    session.end().catch((error) => {
      status.textContent = error.message;
    });
  }
  session.addEventListener(
    'end',
    () => {
      ended = true;
      stop.hidden = true;
      start.hidden = false;
      start.disabled = false;
      save.hidden = !recording;
      status.textContent =
        (reason || 'AR session ended.') + ' ' + frames.length + ' frames captured.';
    },
    { once: true },
  );
  start.hidden = true;
  save.hidden = true;
  stop.hidden = false;
  stop.disabled = false;
  stop.onclick = () => finish('Scan stopped.');
  try {
    const gl = document
      .createElement('canvas')
      .getContext('webgl2', { xrCompatible: true, alpha: true });
    if (!gl) throw new Error('WebGL 2 is unavailable.');
    const layer = new XRWebGLLayer(session, gl);
    session.updateRenderState({ baseLayer: layer });
    const space = await session.requestReferenceSpace('local');
    if (ended || reason) return;
    space.addEventListener('reset', () => finish('Tracking origin changed. Start a new scan.'));
    let firstTime,
      lastTime = -Infinity;
    status.textContent = 'Move slowly to establish tracking…';
    function scan(time, frame) {
      if (ended || reason) return;
      try {
        gl.bindFramebuffer(gl.FRAMEBUFFER, layer.framebuffer);
        gl.clear(gl.COLOR_BUFFER_BIT);
        if (time - lastTime >= 200) {
          lastTime = time;
          const pose = frame.getViewerPose(space);
          const view = pose?.views[0];
          const depth = view && !pose.emulatedPosition && frame.getDepthInformation(view);
          firstTime ??= time;
          const tick = 1 + Math.floor((time - firstTime) / 100);
          const exposure = depth && sampleFrame(view, depth, tick);
          if (exposure && exposure.surface.length) {
            if (!frames.length)
              recording = { ...recordingHeader(view, layer.getViewport(view)), frames };
            frames.push(exposure);
            status.textContent =
              frames.length + ' / 300 frames · ' + exposure.surface.length + ' points this frame';
            if (frames.length >= 300) return finish('Scan limit reached.');
          } else {
            status.textContent =
              'Waiting for tracking and depth. Move slowly past a textured surface.';
          }
        }
        session.requestAnimationFrame(scan);
      } catch (error) {
        finish(error.message);
      }
    }
    session.requestAnimationFrame(scan);
  } catch (error) {
    finish(error.message);
  }
}

save.onclick = () => {
  const link = document.createElement('a');
  link.href = URL.createObjectURL(
    new Blob([JSON.stringify(recording)], { type: 'application/json' }),
  );
  link.download = 'phone-v1-' + Date.now() + '.json';
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 30000);
};
function startScan() {
  if (
    !recording ||
    globalThis.confirm('Replace the current scan? Download it first to keep a copy.')
  )
    void capture();
}
void checkSupport();
