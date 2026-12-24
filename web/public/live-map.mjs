/* global document, Worker */
import { createSensorSetup } from './live-sensors-view.mjs';
import { createVoController, voSummary } from './live-vo-client.mjs';
import { VO_SOURCE } from './live-vo.mjs';
// The live server serves the local Cesium distribution. Defer loading it
// until a pose is admitted, so video still works without map assets.
let bundle;
function cesium() {
  return (bundle ??= new Promise((resolve, reject) => {
    const script = document.createElement('script');
    script.src = './cesium/Cesium.js';
    script.onload = () => resolve(globalThis.Cesium);
    script.onerror = () => {
      bundle = undefined;
      reject(Error('Cesium unavailable'));
    };
    document.head.append(script);
  }));
}

// Rotate the optical +Z axis into ENU. Very steep orientations have no
// bearing. A relative orientation's yaw is arbitrary, so it has no compass
// bearing; in a local frame it still shows turning, when `relative` is set.
export function bearing(orientation, relative = false) {
  if (!orientation || !(orientation.absolute || relative)) return null;
  const [x, y, z, w] = orientation.camera_xyzw;
  const east = 2 * (x * z + y * w);
  const north = 2 * (y * z - x * w);
  if (Math.hypot(east, north) < 0.1) return null;
  return ((Math.atan2(east, north) * 180) / Math.PI + 360) % 360;
}

// Assumed long-edge field of view when none was calibrated: roughly a
// Pixel 7 main camera at 1× in a 4:3 WebRTC frame. Unverified; frames say so.
export const ASSUMED_LONG_FOV_DEG = 69;
// Capture time when the browser gives only the receive time (Chromium omits
// captureTime): receive − 80 ms, ±150 ms. A documented guess, not measured.
const RECEIVE_LATENCY_US = 80_000;
const RECEIVE_UNCERTAINTY_US = 150_000;

/**
 * Phone `phone-perf` capture time of a frame tap frame in µs, with its
 * uncertainty, or undefined before the phone clock is mapped.
 */
export function phoneFrameTime(time = {}) {
  let tUs, uncertaintyUs;
  if (Number.isSafeInteger(time.phoneCaptureUs)) {
    tUs = time.phoneCaptureUs;
    uncertaintyUs = time.clockUncertaintyUs ?? RECEIVE_UNCERTAINTY_US;
  } else if (Number.isSafeInteger(time.phoneReceiveUs)) {
    tUs = time.phoneReceiveUs - RECEIVE_LATENCY_US;
    uncertaintyUs = (time.clockUncertaintyUs ?? 0) + RECEIVE_UNCERTAINTY_US;
  } else return undefined;
  return tUs < 0 ? undefined : { tUs, uncertaintyUs };
}

/** The frame's calibrated pinhole, or one with the assumed field of view. */
export function frameCamera(frame) {
  if (frame.camera) return { camera: frame.camera, fovAssumed: false };
  const focal =
    Math.max(frame.width, frame.height) / (2 * Math.tan((ASSUMED_LONG_FOV_DEG * Math.PI) / 360));
  return {
    camera: { fx: focal, fy: focal, cx: frame.width / 2, cy: frame.height / 2 },
    fovAssumed: true,
  };
}

/**
 * The core's depth frame for one depth result, or the reason it can't be
 * built. Scale and placement are decided in Rust; this only packages the
 * pooled grid with its time and pinhole at grid resolution.
 */
export function depthFrame(result, frame, { counter, cameraHeightM }) {
  const grid = result?.grid;
  if (!grid || !(grid.values?.length === grid.width * grid.height))
    return { skip: 'no depth grid' };
  const time = phoneFrameTime(frame?.time);
  if (!time) return { skip: 'waiting for the phone clock' };
  const { tUs, uncertaintyUs } = time;
  const { camera, fovAssumed } = frameCamera(frame);
  return {
    json: JSON.stringify({
      v: 1,
      frame: String(counter),
      t_us: String(tUs),
      t_uncertainty_us: String(Math.min(1_000_000, Math.ceil(uncertaintyUs))),
      width: grid.width,
      height: grid.height,
      fx: (camera.fx * grid.width) / frame.width,
      fy: (camera.fy * grid.height) / frame.height,
      cx: grid.width / 2,
      cy: grid.height / 2,
      fov_assumed: fovAssumed,
      camera_height_m: cameraHeightM,
      inverse_depth: Array.from(grid.values, (v) => Math.round(v * 1e4) / 1e4),
    }),
  };
}

function drawSite(C, element, anchor, minRadius) {
  const widget = new C.CesiumWidget(element, {
    globe: false,
    baseLayer: false,
    skyBox: false,
    skyAtmosphere: false,
    requestRenderMode: true,
    maximumRenderTimeChange: Infinity,
    showRenderLoopErrors: false,
    scene3DOnly: true,
  });
  const scene = widget.scene;
  scene.backgroundColor = C.Color.fromCssColorString('#091721');
  scene.screenSpaceCameraController.enableInputs = false;
  const origin = C.Cartesian3.fromDegrees(
    anchor.longitude_deg,
    anchor.latitude_deg,
    anchor.ellipsoidal_height_m,
  );
  const transform = C.Transforms.eastNorthUpToFixedFrame(origin);
  const world = (e, n) =>
    C.Matrix4.multiplyByPoint(transform, new C.Cartesian3(e, n, 0), new C.Cartesian3());
  const lines = scene.primitives.add(new C.PolylineCollection());
  const points = scene.primitives.add(new C.PointPrimitiveCollection());
  const mint = C.Color.fromCssColorString('#73e8c6');
  const phone = points.add({
    position: origin,
    pixelSize: 12,
    color: mint,
    outlineColor: C.Color.WHITE,
    outlineWidth: 2,
  });
  const line = (color, width) =>
    lines.add({ positions: [], width, material: C.Material.fromType('Color', { color }) });
  const trail = line(mint, 3);
  const ring = line(C.Color.fromCssColorString('#6eaaff'), 2);
  const direction = line(C.Color.fromCssColorString('#ffc567'), 4);
  const grid = Array.from({ length: 26 }, () => line(C.Color.fromCssColorString('#213e50'), 1));
  let radius = minRadius;
  let previousAngle;
  // One batched primitive per surface chunk; replaced when that chunk changes.
  const chunkPrimitives = new Map();
  const empty = C.Color.fromCssColorString('#2f8f80').withAlpha(0.55);
  const occupied = C.Color.fromCssColorString('#ff9f43');
  function drawChunk(chunk, floorMm) {
    const key = chunk.ix + ',' + chunk.iy;
    const old = chunkPrimitives.get(key);
    if (old) scene.primitives.remove(old);
    if (!chunk.cells.length) return chunkPrimitives.delete(key);
    const instances = chunk.cells.map((cell) => {
      const east = chunk.origin_x_mm / 1000 + (cell.index % 32) + 0.5;
      const north = chunk.origin_y_mm / 1000 + Math.floor(cell.index / 32) + 0.5;
      const top = cell.height_mm / 1000;
      const bottom = cell.occupancy_bp ? Math.min(floorMm / 1000, top - 0.05) : top - 0.05;
      const height = Math.max(0.05, top - bottom);
      return new C.GeometryInstance({
        geometry: C.BoxGeometry.fromDimensions({
          vertexFormat: C.PerInstanceColorAppearance.VERTEX_FORMAT,
          dimensions: new C.Cartesian3(0.94, 0.94, height),
        }),
        modelMatrix: C.Matrix4.multiplyByTranslation(
          transform,
          new C.Cartesian3(east, north, bottom + height / 2),
          new C.Matrix4(),
        ),
        attributes: {
          color: C.ColorGeometryInstanceAttribute.fromColor(
            cell.occupancy_bp
              ? occupied.withAlpha(0.45 + (0.55 * cell.occupancy_bp) / 10000)
              : empty,
          ),
        },
      });
    });
    const primitive = new C.Primitive({
      geometryInstances: instances,
      appearance: new C.PerInstanceColorAppearance({ flat: true, translucent: true }),
      asynchronous: false,
    });
    // Below the trail and phone marker, which were added first.
    scene.primitives.add(primitive, 0);
    chunkPrimitives.set(key, primitive);
  }
  return {
    chunks(list, floorMm) {
      for (const chunk of list) drawChunk(chunk, floorMm);
      scene.requestRender();
    },
    update(path) {
      const { x_mm, y_mm } = path.at(-1).position;
      const sigma = path.at(-1).sigma_mm / 1000;
      const x = x_mm / 1000,
        y = y_mm / 1000;
      phone.position = world(x, y);
      previousAngle = undefined;
      if (path.length > 1)
        trail.positions = path.map(({ position: p }) => world(p.x_mm / 1000, p.y_mm / 1000));
      ring.positions = Array.from({ length: 65 }, (_, i) => {
        const a = (i * Math.PI) / 32;
        return world(x + sigma * Math.cos(a), y + sigma * Math.sin(a));
      });
      radius = Math.max(
        minRadius,
        2 * sigma,
        ...path.map(({ position: p }) => 1.2 * Math.hypot(p.x_mm / 1000 - x, p.y_mm / 1000 - y)),
      );
      const step = 10 ** Math.floor(Math.log10(radius / 2));
      const spacing = step * Math.ceil(radius / 5 / step);
      const east = Math.round(x / spacing) * spacing,
        north = Math.round(y / spacing) * spacing;
      for (let i = 0; i < 13; i++) {
        const u = east + (i - 6) * spacing,
          v = north + (i - 6) * spacing;
        grid[i].positions = [world(u, north - 6 * spacing), world(u, north + 6 * spacing)];
        grid[i + 13].positions = [world(east - 6 * spacing, v), world(east + 6 * spacing, v)];
      }
      const center = C.Matrix4.multiplyByTranslation(
        transform,
        new C.Cartesian3(x, y, 0),
        new C.Matrix4(),
      );
      scene.camera.lookAtTransform(
        center,
        new C.HeadingPitchRange(0, -Math.PI / 2, radius / Math.tan(scene.camera.frustum.fovy / 2)),
      );
      scene.requestRender();
      return spacing;
    },
    heading(angle) {
      if (angle === previousAngle) return;
      previousAngle = angle;
      direction.show = angle !== null;
      if (angle !== null) {
        const pos = C.Matrix4.multiplyByPoint(
          C.Matrix4.inverseTransformation(transform, new C.Matrix4()),
          phone.position,
          new C.Cartesian3(),
        );
        const a = (angle * Math.PI) / 180;
        direction.positions = [
          phone.position,
          world(pos.x + radius * 0.28 * Math.sin(a), pos.y + radius * 0.28 * Math.cos(a)),
        ];
      }
      scene.requestRender();
    },
    destroy: () => {
      chunkPrimitives.clear();
      widget.destroy();
    },
  };
}

// Messages the viewer forwards to the map worker per post, and most posted
// but not yet taken off the transport by the worker. Past that limit the
// worker is stalled (a long synchronous call or a slow WASM start), and new
// messages are dropped here and counted, so the transport stays bounded.
// The Rust inbox behind it bounds and sheds by meaning (docs/live-ingest.md).
export const POST_BATCH = 256;
export const TRANSIT_LIMIT = 4096;
// Depth frames posted but not yet offered to the core's depth slot. Past
// that the viewer keeps only the newest frame until the worker catches up.
export const DEPTH_TRANSIT_LIMIT = 2;

// Microseconds as a u64 decimal string to seconds, without passing the
// whole value through a Number.
function seconds(us) {
  return Number(BigInt(us) / 1000n) / 1000;
}

// One line of queue, drop and freshness state for the map panel.
export function ingestSummary(inbox, { transit = 0, dropped = 0, depthStalled = 0, ageMs } = {}) {
  const parts = [];
  if (inbox) {
    parts.push('Queue ' + inbox.queued + '/' + inbox.capacity + ' (peak ' + inbox.peak + ')');
  }
  const losses = inbox
    ? [
        [inbox.shed_motion, 'motion shed'],
        [inbox.coalesced_orientation, 'orientations coalesced'],
        [inbox.shed_invalid, 'invalid shed'],
        [inbox.refused, 'refused (queue full)'],
        [inbox.oversized, 'oversized'],
        [inbox.depth_superseded, 'depth frames superseded'],
      ]
        .filter(([n]) => n !== '0')
        .map(([n, label]) => n + ' ' + label)
    : [];
  if (dropped) losses.push(dropped + ' dropped (map worker stalled)');
  if (depthStalled) losses.push(depthStalled + ' depth frames superseded (map worker stalled)');
  parts.push(losses.length ? losses.join(', ') : 'no drops');
  const behind = inbox ? seconds(inbox.backlog_us) : 0;
  if (behind >= 0.05) parts.push('behind ' + behind.toFixed(1) + ' s (phone clock)');
  if (inbox?.depth_pending) parts.push('depth frame waiting');
  if (transit) parts.push(transit + ' in transit');
  if (ageMs === undefined) parts.push('no map update yet');
  else
    parts.push(
      ageMs < 1000 ? 'map fresh' : 'last map update ' + Math.round(ageMs / 1000) + ' s ago',
    );
  return parts.join(' · ');
}

/**
 * Indoor position line: assumed at the start until a relative pose producer
 * (visual odometry) reports, then its tracking state. Lost tracking is its
 * own state: the trail holds still and nothing is extrapolated.
 */
export function trackingSummary(relative, lastPose) {
  if (!relative) return 'Position assumed at start (no visual tracking yet)';
  const segment = relative.segment > 1 ? ' · segment ' + relative.segment : '';
  if (relative.tracking === 'lost')
    return 'Tracking lost (' + relative.source + ') · position held, not moving' + segment;
  const p = lastPose?.position;
  const metres = p ? Math.hypot(p.x_mm, p.y_mm) / 1000 : 0;
  const poses = Number(relative.poses);
  return (
    [
      (relative.tracking === 'limited' ? 'Tracking limited' : 'Visual tracking') +
        ' (' +
        relative.source +
        ')',
      poses + (poses === 1 ? ' pose' : ' poses'),
      metres.toFixed(1) + ' m from start',
    ].join(' · ') + segment
  );
}

const MODE_KEY = 'verimap.live.mapMode';
const HEIGHT_KEY = 'verimap.live.cameraHeightM';
export const DEFAULT_CAMERA_HEIGHT_M = 1.4;

const DEPTH_REASONS = {
  no_hello: 'waiting for sensors',
  before_hello: 'frame from before the sensors started',
  visibility_conflict: 'frame overlaps a phone pause',
  no_pose: 'no position yet',
  no_orientation: 'no orientation near the frame time',
  tracking_lost: 'visual tracking lost at the frame time',
  relative_orientation: 'outdoor mode needs a compass orientation',
  few_ground_rays: 'tilt the phone down so the floor is visible',
  fit_failed: 'could not fit the floor; aim at open floor',
  stopped: 'map stopped',
  scene_refused: 'the map refused the update',
};

function cameraHeight(input) {
  const value = input?.valueAsNumber;
  return Number.isFinite(value) && value >= 0.3 && value <= 3 ? value : DEFAULT_CAMERA_HEIGHT_M;
}

function savedMode() {
  try {
    return globalThis.localStorage?.getItem(MODE_KEY) === 'gps' ? 'gps' : 'local';
  } catch {
    return 'local';
  }
}

function saveMode(mode) {
  try {
    globalThis.localStorage?.setItem(MODE_KEY, mode);
  } catch {
    // Storage can be unavailable (private mode); the choice lasts this page.
  }
}

// One trace per map. Hold only completed worker steps so downloads made in
// the middle of a scan always end at a reproducible scene state.
function beginTrace(mode, worker) {
  const arm = document.querySelector('#trace-arm');
  if (!arm?.checked) return undefined;
  arm.checked = false;
  arm.disabled = true;
  const save = document.querySelector('#trace-save');
  const stop = document.querySelector('#trace-stop');
  const clear = document.querySelector('#trace-clear');
  const status = document.querySelector('#trace-status');
  const lines = [];
  let bytes = 256; // Reserve room for the header, including the drain count.
  const encoder = new TextEncoder();
  let frames = 0;
  let ended = false;
  const summary = () => `${frames} depth frames · ${(bytes / 1048576).toFixed(2)} MiB`;
  status.textContent = 'Recording map inputs…';
  stop.hidden = false;
  stop.onclick = () => {
    worker.postMessage({ type: 'stop-trace' });
    end('Stopped');
  };
  clear.disabled = true;
  clear.onclick = () => {
    lines.length = 0;
    save.disabled = clear.disabled = true;
    arm.disabled = false;
    save.onclick = clear.onclick = null;
    status.removeAttribute('title');
    status.textContent = 'Discarded';
  };
  save.disabled = true;
  save.onclick = () => {
    const link = document.createElement('a');
    link.download = 'verimap-map-inputs-' + Date.now() + '.jsonl';
    const header = { format: 'verimap-map-inputs', version: 1, mode, drains: lines.length };
    const parts = [JSON.stringify(header) + '\n', ...lines];
    link.href = URL.createObjectURL(new Blob(parts, { type: 'application/x-ndjson' }));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 30000);
  };
  function end(reason = 'Map ended') {
    if (ended) return;
    ended = true;
    stop.hidden = true;
    stop.onclick = null;
    clear.disabled = false;
    status.title = 'Discard the previous map inputs to arm another recording.';
    status.textContent = reason + ' · ' + summary();
  }
  return {
    end,
    add(step) {
      if (ended) return;
      const line = JSON.stringify(step) + '\n';
      const size = encoder.encode(line).length;
      if (bytes + size > 32 * 1048576 || lines.length >= 100000) {
        worker.postMessage({ type: 'stop-trace' });
        end('Recording limit reached');
        return;
      }
      bytes += size;
      frames += step.offers.filter((offer) => typeof offer === 'string').length;
      lines.push(line);
      save.disabled = false;
      status.textContent = 'Recording · ' + summary();
    },
  };
}

/** One line for the map panel describing a save report from the worker. */
export function saveSummary(report) {
  const head = report.head;
  const saved = head
    ? head.events +
      (head.events === 1 ? ' event' : ' events') +
      ' (' +
      (head.bytes / 1048576).toFixed(2) +
      ' MiB)'
    : 'nothing';
  switch (report.state) {
    case 'saved':
      return 'Saved in this browser: ' + saved + ' · up to date';
    case 'save':
    case 'saving':
      return 'Saving in this browser… saved so far: ' + saved;
    case 'hold':
      return (
        'Not saved yet: keep or discard the earlier saved walk first (' +
        report.held +
        ' steps held in memory)'
      );
    case 'full':
    case 'failed':
      if (report.conflict)
        return (
          'NOT SAVED: ' +
          report.reason +
          ' Nothing from this map is saved in this browser; it is lost on reload.'
        );
      return (
        'NOT SAVED: ' + report.reason + ' Saved: ' + saved + '. Later changes are lost on reload.'
      );
    default:
      return (
        'Not saved' +
        (report.reason ? ': ' + report.reason : '') +
        ' · this map is lost on reload' +
        (head ? ' after ' + saved : '')
      );
  }
}

/**
 * Attaches the map to a sensor channel. `save()` gives the worker's save
 * options for each new map and `onSave(report, map)` receives its save
 * reports (live-walk.mjs). With `restore`, the saved walk is re-executed
 * read-only instead and `channel` is ignored. `createVo` makes the visual
 * odometry controller (tests wrap it). `onVisibility` receives the Rust
 * phone boundary; `onError` reports a stopped map.
 */
export function attachLiveMap(
  channel,
  {
    replay = false,
    restore = false,
    save,
    onSave,
    onVisibility,
    onError,
    onRelativePose,
    createVo = createVoController,
  } = {},
) {
  const panel = document.querySelector('#map-panel');
  const saveLine = document.querySelector('#map-save');
  const status = document.querySelector('#map-status');
  const element = document.querySelector('#map');
  const title = document.querySelector('#map-title');
  const select = document.querySelector('#map-mode');
  const ingestLine = document.querySelector('#map-ingest');
  const heightInput = document.querySelector('#map-height');
  const walkSave = document.querySelector('#walk-save');
  const walkStatus = document.querySelector('#walk-status');
  panel.hidden = false;
  try {
    const saved = Number(globalThis.localStorage?.getItem(HEIGHT_KEY));
    if (heightInput && saved >= 0.3 && saved <= 3) heightInput.value = String(saved);
  } catch {
    // Storage unavailable: keep the default.
  }
  let mode = savedMode();
  select.value = mode;
  select.disabled = restore;
  let worker,
    closed = false,
    drawing = false,
    dirty = false,
    inbox,
    posted = 0,
    acked = 0,
    dropped = 0,
    lastAnswer,
    site,
    batch = [],
    timer,
    phone,
    pendingMode,
    modeSwitching = false,
    saveSettled = true,
    settlePosted = false,
    boundaryPosted = 0,
    boundaryAt = -Infinity,
    lastFix,
    lastOrientation,
    heading,
    relative,
    anchor,
    georeference,
    tracking,
    spacing,
    depthPosted = 0,
    depthAcked = 0,
    depthHeld,
    depthStalled = 0,
    depthCounter = 0,
    depthStatus = '',
    generation = 0;
  const setup = createSensorSetup();
  const path = [];
  const chunks = new Map();
  let trace;
  const voBox = document.querySelector('#map-vo');
  const voLine = document.querySelector('#map-vo-status');
  let vo,
    voStopping,
    voSeq = 0;
  if (voBox) voBox.disabled = replay || restore;
  function stopWorker() {
    trace?.end();
    trace = undefined;
    worker?.terminate();
    worker = undefined;
    site?.destroy();
    site = undefined;
    element.replaceChildren();
    element.hidden = true;
  }
  function start() {
    stopWorker();
    generation += 1;
    const current = generation;
    batch = setup.mapMessages();
    boundaryPosted = 0;
    posted = acked = dropped = 0;
    inbox = lastAnswer = undefined;
    settlePosted = false;
    saveSettled = true;
    ingestLine.textContent = '';
    if (walkStatus) walkStatus.textContent = '';
    path.length = 0;
    lastFix = lastOrientation = -Infinity;
    heading = anchor = georeference = tracking = spacing = undefined;
    relative = false;
    chunks.clear();
    depthPosted = depthAcked = depthStalled = 0;
    depthHeld = undefined;
    depthStatus = '';
    title.textContent = mode === 'gps' ? 'Phone trail · North up' : 'Indoor map · Start = origin';
    status.textContent = mode === 'gps' ? 'Starting live GPS…' : 'Starting indoor map…';
    if (saveLine) {
      saveLine.textContent = '';
      delete saveLine.dataset.hash;
      delete saveLine.dataset.state;
    }
    worker = new Worker('./live-map-worker.mjs', { type: 'module' });
    if (!replay && !restore) trace = beginTrace(mode, worker);
    worker.onerror = fail;
    worker.onmessage = ({ data }) => {
      if (!closed && current === generation) handle(data);
    };
    if (restore) {
      title.textContent = 'Saved walk · read-only';
      status.textContent = 'Restoring the saved walk…';
      worker.postMessage({ type: 'init', restore: true });
      return;
    }
    const options = replay
      ? { state: 'off', reason: 'Replays are not saved.' }
      : (save?.() ?? { state: 'off' });
    worker.postMessage({ type: 'init', mode, trace: !!trace, save: options, phone });
    if (walkSave) walkSave.disabled = false;
    flush();
    // A new core session: a new relative pose producer sequence.
    disposeVo();
    voSeq = 0;
    startVo();
  }
  // EXPERIMENTAL visual odometry (docs/live-vo.md), off unless #map-vo is
  // checked. Its relative poses join the sensor stream like any producer's.
  function startVo() {
    if (closed || vo || !voBox?.checked) return;
    if (replay || restore) {
      voLine.textContent = 'Visual odometry needs live video.';
      return;
    }
    if (mode !== 'local') {
      voLine.textContent = 'Visual odometry (experimental) works only in the indoor map.';
      return;
    }
    const own = createVo({
      firstSeq: voSeq,
      holdLosses: true,
      inject: relativePose,
      onUpdate(summary) {
        // While stopping, its retries and their outcome still show.
        if (vo !== own && voStopping !== own) return;
        voSeq = summary.nextSeq;
        voLine.textContent = voSummary(summary);
      },
    });
    vo = own;
    voLine.textContent = 'Visual odometry (experimental): waiting for video frames.';
  }
  function stopVo() {
    const own = vo;
    vo = undefined;
    if (!own) {
      voLine.textContent = '';
      return;
    }
    voLine.textContent = 'Visual odometry off: stopping…';
    voStopping = own;
    const current = generation;
    void own.stop().then(() => {
      if (voStopping !== own) return;
      voStopping = undefined;
      if (current !== generation) return;
      const last = own.summary();
      voSeq = Math.max(voSeq, last.nextSeq);
      voLine.textContent = last.lossUndelivered
        ? 'Visual odometry off; loss not delivered: the map may hold the last pose.'
        : 'Visual odometry off; the trail holds still.';
      // A mode switch restarts VO only after the replacement session starts.
      if (pendingMode) switchWhenDrained();
      else if (!modeSwitching) startVo();
    });
  }
  function disposeVo() {
    vo?.dispose();
    voStopping?.dispose();
    vo = voStopping = undefined;
    if (voLine) voLine.textContent = '';
  }
  function toggleVo() {
    if (!voBox.checked) stopVo();
    else if (!voStopping) startVo();
  }
  function flush() {
    if (!worker || !batch.length) return;
    posted += batch.length;
    worker.postMessage({ type: 'messages', messages: batch });
    batch = [];
  }
  function detach(error) {
    if (closed) return;
    closed = true;
    clearInterval(timer);
    disposeVo();
    stopWorker();
    select.disabled = true;
    if (restore && saveLine && !error) saveLine.textContent = '';
    if (walkSave) walkSave.disabled = true;
    select.removeEventListener('change', change);
    voBox?.removeEventListener('change', toggleVo);
    if (voBox) voBox.disabled = true;
    heightInput?.removeEventListener('change', saveHeight);
    channel.removeEventListener('message', receive);
    channel.removeEventListener('close', disconnect);
    panel.hidden = !error;
    status.textContent = error || '';
    if (error) onError?.(error);
  }
  function disconnect() {
    detach();
    panel.hidden = true;
  }
  function fail() {
    detach(
      'Map unavailable. Build the WASM and Cesium assets and check WebGL. Video can continue.',
    );
  }
  // Finish draining the old worker, then wait for its saved-walk write,
  // before transferring phone clocks. Keep messages that arrive during the
  // switch for the new worker, in order.
  function change() {
    flush();
    select.disabled = true;
    modeSwitching = true;
    pendingMode = [];
    // Stop the old session's VO first. Its closing loss belongs to the old
    // worker, not the replacement map.
    if (vo) stopVo();
    saveSettled = !worker;
    settlePosted = false;
    switchWhenDrained();
  }
  function switchWhenDrained() {
    if (!pendingMode) return;
    // Wait until the old estimator has delivered its closing loss.
    if (voStopping) return;
    // Offer acks are not enough: saver.add() runs only after the drain that
    // reports them, and a stale inbox.queued can still look empty.
    if (posted !== acked || inbox?.queued) return;
    if (!saveSettled) {
      if (!settlePosted && worker) {
        settlePosted = true;
        worker.postMessage({ type: 'save-settle' });
      }
      return;
    }
    const held = pendingMode;
    pendingMode = undefined;
    settlePosted = false;
    select.disabled = false;
    mode = select.value === 'gps' ? 'gps' : 'local';
    saveMode(mode);
    start();
    modeSwitching = false;
    for (const data of held) {
      // Phone messages wait for the new session. Desktop VO poses belong
      // to the old producer and must not be replayed.
      try {
        const parsed = JSON.parse(data);
        if (parsed?.kind === 'relative_pose' && parsed.source === 'desktop-vio:frame-tap') continue;
      } catch {
        // receive() already ignores malformed payloads.
      }
      receive({ data });
    }
  }
  function receive({ data }) {
    // The sensor panel counts invalid and oversized wire payloads.
    if (typeof data !== 'string' || data.length > 2048) return;
    if (closed) return;
    if (pendingMode) {
      if (pendingMode.length >= TRANSIT_LIMIT)
        detach('Map stopped: worker stalled during a mode change.');
      else pendingMode.push(data);
      return;
    }
    const transition = setup.receive(data);
    if (posted - acked + batch.length >= TRANSIT_LIMIT) {
      if (transition) detach('Map stopped: worker stalled during a phone visibility change.');
      dropped += 1;
      return;
    }
    if (transition) {
      // Do not let a depth post overtake a buffered pause. Send the
      // boundary on its own so the worker can detect a refused offer.
      flush();
      // Hold depth until Rust has decided whether to accept this message.
      boundaryAt = performance.now();
      boundaryPosted = posted + 1;
      if (depthHeld !== undefined) depthStalled += 1;
      depthHeld = undefined;
      const notifyVo = () => {
        try {
          (vo ?? voStopping)?.visibility(JSON.parse(data));
        } catch {
          // The sensor panel already counted a malformed payload.
        }
      };
      // Pause: stop VO before the boundary is queued, so a pose cannot
      // follow it. Resume: queue the boundary first. Rust refuses a loss
      // while the session is still paused, even if the loss is stamped
      // after the upcoming resume time.
      if (transition === 'paused') notifyVo();
      posted += 1;
      worker.postMessage({ type: 'visibility', messages: [data] });
      if (transition !== 'paused') notifyVo();
      return;
    }
    batch.push(data);
    if (batch.length >= POST_BATCH) flush();
    if (vo && data.includes('"kind":"motion"')) {
      try {
        vo.motion(JSON.parse(data));
      } catch {
        // The sensor panel already counted a malformed payload.
      }
    }
  }
  function showIngest() {
    const ageMs = lastAnswer === undefined ? undefined : performance.now() - lastAnswer;
    ingestLine.textContent = ingestSummary(inbox, {
      transit: posted - acked + batch.length,
      dropped,
      depthStalled,
      ageMs,
    });
  }
  function camera(angle) {
    if (angle === null || angle === undefined) return 'No camera bearing';
    return 'Camera ' + (Math.round(angle) % 360) + '°' + (relative ? ' (relative)' : '');
  }
  function refresh() {
    if (!site) {
      // Tracking can be lost before the first position draws the site.
      if (mode === 'local' && tracking?.tracking === 'lost')
        status.textContent = 'Tracking lost (' + tracking.source + ') · waiting for first position';
      return;
    }
    const now = performance.now();
    const angle = now - lastOrientation > 2000 ? null : heading;
    if (mode === 'local') {
      status.textContent = [
        'Local frame',
        trackingSummary(tracking, path.at(-1)),
        camera(angle),
        georeference
          ? 'GPS reference ±' + georeference.h_acc_m.toFixed(0) + ' m'
          : 'No GPS reference (optional)',
        spacing + ' m grid',
        depthStatus,
      ]
        .filter(Boolean)
        .join(' · ');
    } else {
      const sigma = path.at(-1).sigma_mm / 1000;
      status.textContent = [
        now - lastFix > 10000 ? 'Last fix stale' : 'GPS',
        'σ ' + sigma.toFixed(1) + ' m',
        camera(angle),
        path.length + (path.length === 1 ? ' fix' : ' fixes'),
        spacing + ' m grid',
        depthStatus,
      ]
        .filter(Boolean)
        .join(' · ');
    }
    site.heading(angle ?? null);
  }
  // Draw requests that arrive while drawing coalesce into one more draw of
  // the newest path, so an admitted pose is never left undrawn.
  async function render() {
    if (drawing) {
      dirty = true;
      return;
    }
    drawing = true;
    dirty = false;
    const current = generation;
    try {
      if (!site) {
        const C = await cesium();
        if (closed || current !== generation) return;
        element.hidden = false;
        site = drawSite(C, element, anchor, mode === 'local' ? 8 : 40);
        if (chunks.size) site.chunks([...chunks.values()], floorMm());
      }
      spacing = site.update(path);
      refresh();
    } catch {
      fail();
    } finally {
      drawing = false;
      // A pose that arrived while drawing, possibly for a newer generation.
      if (!closed && (dirty || current !== generation) && path.length) void render();
    }
  }
  function floorMm() {
    const z = path.at(-1)?.position.z_mm ?? 0;
    return z - cameraHeight(heightInput) * 1000;
  }
  function handleDepth(data) {
    if (data.stopped) {
      detach('Map stopped: ' + data.stopped);
      return;
    }
    if (data.reject) {
      depthStatus = 'Depth: ' + (DEPTH_REASONS[data.reject.code] ?? data.reject.code);
      return;
    }
    const known = data.chunks.reduce((n, c) => n + c.cells.length, 0);
    for (const chunk of data.chunks) chunks.set(chunk.ix + ',' + chunk.iy, chunk);
    const total = [...chunks.values()].reduce((n, c) => n + c.cells.length, 0);
    const fit = data.fit;
    depthStatus =
      `Depth: ${total} cells mapped (+${data.cells} this frame${known ? '' : ', no change'})` +
      ` · floor fit ${fit.inliers}/${fit.ground_rays}` +
      (fit.fov_assumed ? ' · FOV assumed' : '');
    if (site && data.chunks.length) site.chunks(data.chunks, floorMm());
  }
  // The core writes the file; the page only names and saves it.
  function saveWalk(data) {
    walkSave.disabled = false;
    if (data.error) {
      walkStatus.textContent = 'Walk not exported: ' + data.error;
      return;
    }
    const link = document.createElement('a');
    link.download = 'verimap-walk-' + Date.now() + '.txt';
    link.href = URL.createObjectURL(new Blob([data.archive], { type: 'text/plain' }));
    link.click();
    setTimeout(() => URL.revokeObjectURL(link.href), 30000);
    walkStatus.textContent =
      `Walk saved: ${data.chunks} ${data.chunks === 1 ? 'chunk' : 'chunks'} · scene hash ${data.hash}` +
      ` · ${(data.archive.length / 1048576).toFixed(2)} MiB. Open it under Session in the Map app.`;
  }
  if (walkSave) {
    walkSave.disabled = false;
    walkSave.onclick = () => {
      if (!worker) return;
      walkSave.disabled = true;
      worker.postMessage({ type: 'export-walk' });
    };
  }
  function handle(data) {
    if (data.type === 'walk') {
      saveWalk(data);
      return;
    }
    if (data.trace) trace?.add(data.trace);
    if (data.type === 'error') {
      detach('Map stopped: ' + data.code);
      return;
    }
    if (data.type === 'vo-offered') {
      const target = vo ?? voStopping;
      if (data.refused?.length) for (const message of data.refused) target?.refused(message);
      else target?.confirm();
      return;
    }
    if (data.type === 'vo-pose-refused') {
      (vo ?? voStopping)?.coreRefused();
      return;
    }
    if (data.type === 'save') {
      if (saveLine) {
        saveLine.textContent = saveSummary(data);
        saveLine.dataset.state = data.state;
        if (data.head) saveLine.dataset.hash = data.head.hash ?? '';
        else delete saveLine.dataset.hash;
      }
      onSave?.(data, disconnect);
      return;
    }
    if (data.type === 'save-settled') {
      saveSettled = true;
      if (pendingMode) switchWhenDrained();
      return;
    }
    if (data.type === 'restoring') {
      saveLine.textContent =
        'Restoring the saved walk… ' + data.done + '/' + data.total + ' batches';
      return;
    }
    if (data.type === 'restored') {
      const head = data.head;
      saveLine.textContent =
        'Saved walk · read-only · ' +
        head.events +
        ' events, ' +
        head.depthFrames +
        ' depth frames re-executed · scene ' +
        (head.hash ?? 'not anchored');
      saveLine.dataset.state = 'restored';
      saveLine.dataset.hash = head.hash ?? '';
      if (!path.length) status.textContent = 'The saved walk has no position yet.';
      return;
    }
    if (data.type === 'restore-failed') {
      detach('Saved walk not restored: ' + data.reason);
      if (saveLine) saveLine.dataset.state = 'restore-failed';
      return;
    }
    if (data.type === 'ready') {
      if (data.restoring) {
        mode = data.mode === 'gps' ? 'gps' : 'local';
        select.value = mode;
        status.textContent = 'Restoring the saved walk…';
        return;
      }
      status.textContent =
        data.mode === 'gps'
          ? 'Waiting for GPS with altitude and accuracy within 20 m.'
          : 'Indoor: the map starts where the phone is. Waiting for sensors…';
      return;
    }
    lastAnswer = performance.now();
    if (data.acked !== undefined) acked = data.acked;
    if (data.depthAcked !== undefined) depthAcked = data.depthAcked;
    if (data.inbox) inbox = data.inbox;
    postDepth();
    if (data.type === 'depth') {
      handleDepth(data);
      return;
    }
    if (data.stopped) {
      detach('Map stopped: ' + data.stopped);
      return;
    }
    const previous = phone?.visibility;
    phone = data.status.phone;
    if (acked >= boundaryPosted && !inbox?.queued) boundaryPosted = 0;
    if (previous?.seq !== phone.visibility?.seq) {
      onVisibility?.(phone.visibility);
      lastFix = lastOrientation = -Infinity;
      heading = undefined;
      depthStatus = '';
    }
    if (pendingMode) {
      switchWhenDrained();
      return;
    }
    if (data.georeference) georeference = data.georeference;
    if (data.status?.relative) tracking = data.status.relative;
    if (
      data.pose_rejects?.some((reject) => reject.relative_source === VO_SOURCE) &&
      (vo ?? voStopping)
    )
      (vo ?? voStopping).coreRefused();
    if (data.orientation) {
      lastOrientation = performance.now();
      relative = mode === 'local' && !data.orientation.absolute;
      heading = bearing(data.orientation, mode === 'local');
      vo?.orientation(data.orientation);
    }
    if (data.poses.length) {
      anchor = data.status.anchor;
      path.push(...data.poses);
      if (path.length > 128) path.splice(0, path.length - 128);
      lastFix = performance.now();
      void render();
    }
  }
  function saveHeight() {
    try {
      globalThis.localStorage?.setItem(HEIGHT_KEY, String(cameraHeight(heightInput)));
    } catch {
      // Storage unavailable: the value lasts this page.
    }
  }
  heightInput?.addEventListener('change', saveHeight);
  select.addEventListener('change', change);
  voBox?.addEventListener('change', toggleVo);
  channel.addEventListener('message', receive);
  channel.addEventListener('close', disconnect);
  start();
  timer = setInterval(() => {
    flush();
    refresh();
    showIngest();
  }, 100);
  // Posts the held depth frame unless DEPTH_TRANSIT_LIMIT frames are still
  // on their way to a stalled worker.
  function postDepth() {
    if (!worker || depthHeld === undefined || depthPosted - depthAcked >= DEPTH_TRANSIT_LIMIT)
      return;
    // Sensor messages received before the frame, including relative poses
    // waiting for the periodic flush, reach the worker first.
    flush();
    depthPosted += 1;
    worker.postMessage({ type: 'depth', frame: depthHeld });
    depthHeld = undefined;
  }
  // Depth results from the frame tap (which already drops frames at
  // inference). The core keeps only the latest waiting frame and processes
  // it after queued sensor messages (docs/live-ingest.md#depth-slot). While
  // the worker is stalled the viewer holds only the latest frame and counts
  // the ones it replaces.
  disconnect.depth = (result, frame) => {
    if (
      closed ||
      !worker ||
      pendingMode ||
      boundaryPosted ||
      phone?.visibility?.state === 'paused' ||
      frame?.time?.sampledAt < boundaryAt
    )
      return false;
    const built = depthFrame(result, frame, {
      counter: ++depthCounter,
      cameraHeightM: cameraHeight(heightInput),
    });
    if (built.skip) {
      depthStatus = 'Depth: ' + built.skip;
      return false;
    }
    if (depthHeld !== undefined) depthStalled += 1;
    depthHeld = built.json;
    postDepth();
    return true;
  };
  // External relative pose messages (docs/live-ingest.md#relative-pose)
  // produced on this desktop, for example by an estimator on the frame tap,
  // join the sensor stream here and reach the core's bounded inbox in order.
  // Returns false when the map is closed or the transport is full.
  function relativePose(text) {
    if (closed || !worker || typeof text !== 'string' || text.length > 2048) return false;
    // During a mode switch the current worker is still the old session.
    // Do not hold desktop VO poses for replay onto the replacement map.
    if (posted - acked + batch.length >= TRANSIT_LIMIT) {
      dropped += 1;
      return false;
    }
    batch.push(text);
    // Sensor recording listens to the phone channel only. Desktop-produced
    // poses still have to be kept, or a replay cannot rebuild the same walk.
    onRelativePose?.(text);
    // Losses must reach the inbox before a later depth frame, and the
    // controller waits for the worker's offer result.
    flush();
    return true;
  }
  disconnect.relativePose = relativePose;
  // Frame tap frames for the experimental visual odometry, only while it is
  // on (the tap copies pixels only when this says so). The frame's pixels
  // are transferred to the estimator worker. A crashed estimator wants none.
  disconnect.wantsFrames = () => !closed && !pendingMode && !!vo?.alive();
  disconnect.videoFrame = (frame) => {
    if (closed || pendingMode || !vo?.alive() || !frame?.image) return false;
    vo.frame({
      image: frame.image.data ?? frame.image,
      width: frame.width,
      height: frame.height,
      camera: frameCamera(frame).camera,
      tUs: phoneFrameTime(frame.time)?.tUs,
      heightM: cameraHeight(heightInput),
    });
    return true;
  };
  // Admitted positions on the drawn trail (scene millimetres), for tests.
  disconnect.trail = () => path.map((pose) => pose.position);
  // Messages waiting for the worker, so a replay can pace itself.
  disconnect.pending = () => pendingMode?.length ?? batch.length;
  // Changes the current map's saving (live-walk.mjs).
  disconnect.save = (state, before, reason) =>
    worker?.postMessage({ type: 'save', state, before, reason });
  return disconnect;
}
