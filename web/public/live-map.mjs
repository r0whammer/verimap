/* global document, Worker */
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
 * The core's depth frame for one depth result, or the reason it can't be
 * built. Scale and placement are decided in Rust; this only packages the
 * pooled grid with its time and pinhole at grid resolution.
 */
export function depthFrame(result, frame, { counter, cameraHeightM }) {
  const grid = result?.grid;
  if (!grid || !(grid.values?.length === grid.width * grid.height))
    return { skip: 'no depth grid' };
  const t = frame?.time ?? {};
  let tUs, uncertaintyUs;
  if (Number.isSafeInteger(t.phoneCaptureUs)) {
    tUs = t.phoneCaptureUs;
    uncertaintyUs = t.clockUncertaintyUs ?? RECEIVE_UNCERTAINTY_US;
  } else if (Number.isSafeInteger(t.phoneReceiveUs)) {
    tUs = t.phoneReceiveUs - RECEIVE_LATENCY_US;
    uncertaintyUs = (t.clockUncertaintyUs ?? 0) + RECEIVE_UNCERTAINTY_US;
  } else return { skip: 'waiting for the phone clock' };
  if (tUs < 0) return { skip: 'waiting for the phone clock' };
  let camera = frame.camera;
  const fovAssumed = !camera;
  if (!camera) {
    const focal =
      Math.max(frame.width, frame.height) / (2 * Math.tan((ASSUMED_LONG_FOV_DEG * Math.PI) / 360));
    camera = { fx: focal, fy: focal };
  }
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

const MODE_KEY = 'verimap.live.mapMode';
const HEIGHT_KEY = 'verimap.live.cameraHeightM';
export const DEFAULT_CAMERA_HEIGHT_M = 1.4;

const DEPTH_REASONS = {
  no_hello: 'waiting for sensors',
  before_hello: 'frame from before the sensors started',
  no_pose: 'no position yet',
  no_orientation: 'no orientation near the frame time',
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

// The sender sends hello once and screen only on rotation. Remember the
// latest of each so a mode switch can start a fresh ingest mid-stream.
function kind(text) {
  if (!text.includes('"hello"') && !text.includes('"screen"')) return null;
  try {
    return JSON.parse(text).kind;
  } catch {
    return null;
  }
}

export function attachLiveMap(channel) {
  const panel = document.querySelector('#map-panel');
  const status = document.querySelector('#map-status');
  const element = document.querySelector('#map');
  const title = document.querySelector('#map-title');
  const select = document.querySelector('#map-mode');
  const heightInput = document.querySelector('#map-height');
  panel.hidden = false;
  try {
    const saved = Number(globalThis.localStorage?.getItem(HEIGHT_KEY));
    if (heightInput && saved >= 0.3 && saved <= 3) heightInput.value = String(saved);
  } catch {
    // Storage unavailable: keep the default.
  }
  let mode = savedMode();
  select.value = mode;
  select.disabled = false;
  let worker,
    busy,
    closed = false,
    drawing = false,
    site,
    batch = [],
    timer,
    hello,
    screen,
    lastFix,
    lastOrientation,
    heading,
    relative,
    anchor,
    georeference,
    spacing,
    depthBusy = false,
    depthCounter = 0,
    depthStatus = '',
    generation = 0;
  const path = [];
  const chunks = new Map();
  function stopWorker() {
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
    busy = true;
    batch = [hello, screen].filter(Boolean);
    path.length = 0;
    lastFix = lastOrientation = -Infinity;
    heading = anchor = georeference = spacing = undefined;
    relative = false;
    chunks.clear();
    depthBusy = false;
    depthStatus = '';
    title.textContent = mode === 'gps' ? 'Phone trail · North up' : 'Indoor map · Start = origin';
    status.textContent = mode === 'gps' ? 'Starting live GPS…' : 'Starting indoor map…';
    worker = new Worker('./live-map-worker.mjs', { type: 'module' });
    worker.onerror = fail;
    worker.onmessage = ({ data }) => {
      if (current === generation) handle(data);
    };
    worker.postMessage({ type: 'init', mode });
  }
  function detach(error) {
    if (closed) return;
    closed = true;
    clearInterval(timer);
    stopWorker();
    select.disabled = true;
    select.removeEventListener('change', change);
    channel.removeEventListener('message', receive);
    channel.removeEventListener('close', disconnect);
    panel.hidden = !error;
    status.textContent = error || '';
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
  function change() {
    mode = select.value === 'gps' ? 'gps' : 'local';
    saveMode(mode);
    start();
  }
  function receive({ data }) {
    // The sensor panel counts invalid and oversized wire payloads.
    if (typeof data !== 'string' || data.length > 2048) return;
    const k = kind(data);
    if (k === 'hello') hello ??= data;
    else if (k === 'screen') screen = data;
    if (batch.length >= 256) {
      detach('Map stopped: sensor buffer exceeded. Pair again.');
      return;
    }
    batch.push(data);
  }
  function camera(angle) {
    if (angle === null || angle === undefined) return 'No camera bearing';
    return 'Camera ' + (Math.round(angle) % 360) + '°' + (relative ? ' (relative)' : '');
  }
  function refresh() {
    if (!site) return;
    const now = performance.now();
    const angle = now - lastOrientation > 2000 ? null : heading;
    if (mode === 'local') {
      status.textContent = [
        'Local frame',
        'Position assumed at start (no visual tracking yet)',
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
  async function render() {
    if (drawing) return;
    drawing = true;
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
      // A pose that arrived while drawing for an older generation.
      if (!closed && current !== generation && path.length) void render();
    }
  }
  function floorMm() {
    const z = path.at(-1)?.position.z_mm ?? 0;
    return z - cameraHeight(heightInput) * 1000;
  }
  function handleDepth(data) {
    depthBusy = false;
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
  function handle(data) {
    if (data.type === 'depth') {
      handleDepth(data);
      return;
    }
    busy = false;
    if (data.type === 'error' || data.stopped) {
      detach('Map stopped: ' + (data.code || data.stopped));
      return;
    }
    if (data.type === 'ready') {
      status.textContent =
        data.mode === 'gps'
          ? 'Waiting for GPS with altitude and accuracy within 20 m.'
          : 'Indoor: the map starts where the phone is. Waiting for sensors…';
      return;
    }
    if (data.georeference) georeference = data.georeference;
    if (data.orientation) {
      lastOrientation = performance.now();
      relative = mode === 'local' && !data.orientation.absolute;
      heading = bearing(data.orientation, mode === 'local');
    }
    if (data.poses.length) {
      anchor = data.status.anchor;
      path.push(...data.poses);
      if (path.length > 128) path.splice(0, path.length - 128);
      lastFix = performance.now();
      void render();
    }
  }
  heightInput?.addEventListener('change', () => {
    try {
      globalThis.localStorage?.setItem(HEIGHT_KEY, String(cameraHeight(heightInput)));
    } catch {
      // Storage unavailable: the value lasts this page.
    }
  });
  select.addEventListener('change', change);
  channel.addEventListener('message', receive);
  channel.addEventListener('close', disconnect);
  start();
  timer = setInterval(() => {
    if (!busy && batch.length && worker) {
      busy = true;
      worker.postMessage(batch);
      batch = [];
    }
    refresh();
  }, 100);
  // Depth results from the frame tap. One frame in flight; others are
  // dropped while the core is busy (the tap already drops at inference).
  disconnect.depth = (result, frame) => {
    if (closed || !worker || depthBusy) return false;
    const built = depthFrame(result, frame, {
      counter: ++depthCounter,
      cameraHeightM: cameraHeight(heightInput),
    });
    if (built.skip) {
      depthStatus = 'Depth: ' + built.skip;
      return false;
    }
    depthBusy = true;
    worker.postMessage({ type: 'depth', frame: built.json });
    return true;
  };
  // Messages waiting for the worker, so a replay can pace itself.
  disconnect.pending = () => batch.length;
  return disconnect;
}
