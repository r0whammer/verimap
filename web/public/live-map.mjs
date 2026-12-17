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
  return {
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
    destroy: () => widget.destroy(),
  };
}

// Messages the viewer forwards to the map worker per post, and most posted
// but not yet taken off the transport by the worker. Past that limit the
// worker is stalled (a long synchronous call or a slow WASM start), and new
// messages are dropped here and counted, so the transport stays bounded.
// The Rust inbox behind it bounds and sheds by meaning (docs/live-ingest.md).
export const POST_BATCH = 256;
export const TRANSIT_LIMIT = 4096;

// Microseconds as a u64 decimal string to seconds, without passing the
// whole value through a Number.
function seconds(us) {
  return Number(BigInt(us) / 1000n) / 1000;
}

// One line of queue, drop and freshness state for the map panel.
export function ingestSummary(inbox, { transit = 0, dropped = 0, ageMs } = {}) {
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
      ]
        .filter(([n]) => n !== '0')
        .map(([n, label]) => n + ' ' + label)
    : [];
  if (dropped) losses.push(dropped + ' dropped (map worker stalled)');
  parts.push(losses.length ? losses.join(', ') : 'no drops');
  const behind = inbox ? seconds(inbox.backlog_us) : 0;
  if (behind >= 0.05) parts.push('behind ' + behind.toFixed(1) + ' s (phone clock)');
  if (transit) parts.push(transit + ' in transit');
  if (ageMs === undefined) parts.push('no map update yet');
  else
    parts.push(
      ageMs < 1000 ? 'map fresh' : 'last map update ' + Math.round(ageMs / 1000) + ' s ago',
    );
  return parts.join(' · ');
}

const MODE_KEY = 'verimap.live.mapMode';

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
  const ingestLine = document.querySelector('#map-ingest');
  panel.hidden = false;
  let mode = savedMode();
  select.value = mode;
  select.disabled = false;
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
    hello,
    screen,
    lastFix,
    lastOrientation,
    heading,
    relative,
    anchor,
    georeference,
    spacing,
    generation = 0;
  const path = [];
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
    batch = [hello, screen].filter(Boolean);
    posted = acked = dropped = 0;
    inbox = lastAnswer = undefined;
    ingestLine.textContent = '';
    path.length = 0;
    lastFix = lastOrientation = -Infinity;
    heading = anchor = georeference = spacing = undefined;
    relative = false;
    title.textContent = mode === 'gps' ? 'Phone trail · North up' : 'Indoor map · Start = origin';
    status.textContent = mode === 'gps' ? 'Starting live GPS…' : 'Starting indoor map…';
    worker = new Worker('./live-map-worker.mjs', { type: 'module' });
    worker.onerror = fail;
    worker.onmessage = ({ data }) => {
      if (current === generation) handle(data);
    };
    worker.postMessage({ type: 'init', mode });
    flush();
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
    if (posted - acked + batch.length >= TRANSIT_LIMIT) {
      dropped += 1;
      return;
    }
    batch.push(data);
    if (batch.length >= POST_BATCH) flush();
  }
  function showIngest() {
    const ageMs = lastAnswer === undefined ? undefined : performance.now() - lastAnswer;
    ingestLine.textContent = ingestSummary(inbox, {
      transit: posted - acked + batch.length,
      dropped,
      ageMs,
    });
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
      ].join(' · ');
    } else {
      const sigma = path.at(-1).sigma_mm / 1000;
      status.textContent = [
        now - lastFix > 10000 ? 'Last fix stale' : 'GPS',
        'σ ' + sigma.toFixed(1) + ' m',
        camera(angle),
        path.length + (path.length === 1 ? ' fix' : ' fixes'),
        spacing + ' m grid',
      ].join(' · ');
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
  function handle(data) {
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
    lastAnswer = performance.now();
    if (data.acked !== undefined) acked = data.acked;
    if (data.inbox) inbox = data.inbox;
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
  select.addEventListener('change', change);
  channel.addEventListener('message', receive);
  channel.addEventListener('close', disconnect);
  start();
  timer = setInterval(() => {
    flush();
    refresh();
    showIngest();
  }, 100);
  return disconnect;
}
