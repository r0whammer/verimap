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

// Rotate the optical +Z axis into ENU. Very steep and relative orientations
// cannot determine an absolute camera bearing.
export function bearing(orientation) {
  if (!orientation?.absolute) return null;
  const [x, y, z, w] = orientation.camera_xyzw;
  const east = 2 * (x * z + y * w);
  const north = 2 * (y * z - x * w);
  if (Math.hypot(east, north) < 0.1) return null;
  return ((Math.atan2(east, north) * 180) / Math.PI + 360) % 360;
}

function drawSite(C, element, anchor) {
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
  let radius = 40;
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
        40,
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

export function attachLiveMap(channel) {
  const panel = document.querySelector('#map-panel');
  const status = document.querySelector('#map-status');
  const element = document.querySelector('#map');
  panel.hidden = false;
  status.textContent = 'Starting live GPS…';
  const worker = new Worker('./live-map-worker.mjs', { type: 'module' });
  let busy = true,
    closed = false,
    drawing = false,
    site,
    batch = [],
    timer;
  let lastFix = -Infinity,
    lastOrientation = -Infinity,
    heading = null,
    anchor,
    spacing;
  const path = [];
  function detach(error) {
    if (closed) return;
    closed = true;
    clearInterval(timer);
    worker.terminate();
    channel.removeEventListener('message', receive);
    channel.removeEventListener('close', disconnect);
    site?.destroy();
    element.replaceChildren();
    element.hidden = true;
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
  function receive({ data }) {
    // The sensor panel counts invalid and oversized wire payloads.
    if (typeof data !== 'string' || data.length > 2048) return;
    if (batch.length >= 256) {
      detach('Map stopped: sensor buffer exceeded. Pair again.');
      return;
    }
    batch.push(data);
  }
  function refresh() {
    if (!site) return;
    const now = performance.now();
    const angle = now - lastOrientation > 2000 ? null : heading;
    const sigma = path.at(-1).sigma_mm / 1000;
    status.textContent = [
      now - lastFix > 10000 ? 'Last fix stale' : 'GPS',
      'σ ' + sigma.toFixed(1) + ' m',
      angle === null ? 'No camera bearing' : 'Camera ' + (Math.round(angle) % 360) + '°',
      path.length + (path.length === 1 ? ' fix' : ' fixes'),
      spacing + ' m grid',
    ].join(' · ');
    site.heading(angle);
  }
  async function render() {
    if (drawing) return;
    drawing = true;
    try {
      if (!site) {
        const C = await cesium();
        if (closed) return;
        element.hidden = false;
        site = drawSite(C, element, anchor);
      }
      spacing = site.update(path);
      refresh();
    } catch {
      fail();
    } finally {
      drawing = false;
    }
  }
  worker.onerror = fail;
  worker.onmessage = ({ data }) => {
    busy = false;
    if (data.type === 'error' || data.stopped) {
      detach('Map stopped: ' + (data.code || data.stopped));
      return;
    }
    if (data.type === 'ready') {
      status.textContent = 'Waiting for GPS with altitude and accuracy within 20 m.';
      return;
    }
    if (data.orientation) {
      lastOrientation = performance.now();
      heading = bearing(data.orientation);
    }
    if (data.poses.length) {
      anchor = data.status.anchor;
      path.push(...data.poses);
      if (path.length > 128) path.splice(0, path.length - 128);
      lastFix = performance.now();
      void render();
    }
  };
  channel.addEventListener('message', receive);
  channel.addEventListener('close', disconnect);
  timer = setInterval(() => {
    if (!busy && batch.length) {
      busy = true;
      worker.postMessage(batch);
      batch = [];
    }
    refresh();
  }, 100);
  return disconnect;
}
