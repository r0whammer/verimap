// WebXR view coordinates are right/up/back. The phone optical frame is
// right/down/forward. Rotate optical -> view -> XR local -> demo ENU.
export function opticalPose({ position, orientation }) {
  const { x, y, z, w } = orientation;
  // Hamilton product Rx(90°) * orientation * Rx(180°), normalized for Rust.
  const q = [w - x, z + y, z - y, -x - w];
  const norm = Math.hypot(...q);
  const position_m = [position.x, -position.z, position.y];
  // Leave room for all nearby depth points inside the demo site.
  if (
    !(norm > 0) ||
    !Number.isFinite(norm) ||
    !position_m.every((v, i) => Math.abs(v) <= (i === 2 ? 10 : 90))
  ) {
    throw new Error('Tracking is invalid or outside the demo scan area.');
  }
  return { position_m, xyzw: q.map((v) => v / norm) };
}

export function sampleFrame(view, depth, tick) {
  const p = view.projectionMatrix;
  if (
    ![p[0], p[5]].every((v) => Number.isFinite(v) && v > 0) ||
    ![p[8], p[9]].every(Number.isFinite)
  )
    throw new Error('Invalid AR projection.');
  const surface = [];
  for (let row = 0; row < 9; row++) {
    for (let col = 0; col < 12; col++) {
      const u = (col + 0.5) / 12,
        v = (row + 0.5) / 9;
      // getDepthInMeters takes normalized view coordinates, origin top left.
      const z = depth.getDepthInMeters(u, v);
      if (!(z >= 0.2 && z <= 7.5)) continue;
      const x = ((2 * u - 1 + p[8]) * z) / p[0],
        y = ((2 * v - 1 - p[9]) * z) / p[5];
      if (Math.hypot(x, y, z) > 8) continue;
      const camera_m = [x, y, z].map((n) => Math.round(n * 1000) / 1000);
      surface.push({ camera_m, occupancy_bp: 5000 });
    }
  }
  return { tick, ...opticalPose(view.transform), sigma_m: 1, detections: [], surface };
}

export function recordingHeader(view, viewport) {
  // phone-v1 only has one focal length. It is unused for surface points,
  // which are unprojected with the actual per-frame asymmetric projection.
  return {
    format: 'phone-v1',
    site: 'demo-site-alpha',
    size_px: [viewport.width, viewport.height],
    focal_px: (viewport.width * view.projectionMatrix[0]) / 2,
  };
}
