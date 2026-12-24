// EXPERIMENTAL desktop visual odometry spike (#106, docs/live-vo.md).
//
// Pure functions and a small stateful estimator, with no DOM, so the worker
// (live-vo-worker.mjs) and the Node tests (web/scripts/test-live-vo-unit.mjs)
// run the same code. The estimator only PRODUCES `relative_pose` messages
// (docs/live-ingest.md#relative-pose); the Rust live session validates and
// places them.
//
// Method, per pair of consecutive frames:
//   1. Shi–Tomasi corners on a smoothed grey image, one per grid cell, kept
//      only where the camera ray meets the floor within range.
//   2. Pyramidal Lucas–Kanade tracking, seeded with the rotation-only
//      prediction from the phone's orientation, with a forward–backward check.
//   3. Each tracked corner is placed on the floor plane in the previous frame
//      (phone orientation + declared camera height: the same assumption as the
//      depth floor fit), which gives metric depth.
//   4. With rotation known, horizontal translation is linear in the
//      reprojection constraints. A deterministic one-point RANSAC and
//      reweighted least squares reject wall, furniture and mistracked points.
// Insufficient or inconsistent evidence reports `lost`. Motion is never
// extrapolated. Not SLAM: no map of features, no loop closure, drift grows.

export const VO_SOURCE = 'desktop-vio:frame-tap';

export const VO_DEFAULTS = Object.freeze({
  levels: 4, // pyramid levels (level 0 = input resolution)
  window: 5, // LK half window: 11 × 11 pixels
  iterations: 20,
  epsilon: 0.01, // LK convergence, pixels
  minEigen: 1, // corner and LK texture floor (grey levels² per pixel)
  maxCorners: 160,
  cell: 16, // corner grid cell, pixels
  border: 8,
  fbMaxPx: 1, // forward–backward disagreement limit
  minDownDeg: 8, // a floor ray points at least this far below the horizon
  maxRangeM: 6, // floor points further than this are too foreshortened
  inlierPx: 2, // reprojection inlier threshold
  minTracks: 12, // fewer floor inliers: lost
  goodTracks: 30, // fewer: limited
  minInlierRatio: 0.5,
  maxSpeedMps: 3,
  maxGapUs: 1_000_000, // frames further apart than this are not compared
  sigmaBaseM: 0.05,
  driftPerM: 0.05, // σ grows 5 cm per metre travelled (assumed, see docs)
  maxSigmaM: 99,
  hypotheses: 80,
  rotationSigmaDeg: 1, // prior on the per-pair orientation correction
  maxCorrectionDeg: 4, // larger corrections: the phone orientation is inconsistent
});

const FAR_BELOW = (deg) => -Math.sin((deg * Math.PI) / 180);

/** RGBA bytes to luminance (0–255 floats). */
export function grayFrom(rgba, width, height) {
  const data = new Float32Array(width * height);
  for (let i = 0; i < data.length; i++)
    data[i] = 0.299 * rgba[4 * i] + 0.587 * rgba[4 * i + 1] + 0.114 * rgba[4 * i + 2];
  return { width, height, data };
}

// Separable [1 2 1]/4 smoothing with clamped borders.
function smooth({ width, height, data }) {
  const tmp = new Float32Array(data.length);
  const out = new Float32Array(data.length);
  for (let y = 0; y < height; y++) {
    const row = y * width;
    for (let x = 0; x < width; x++) {
      const l = data[row + Math.max(0, x - 1)];
      const r = data[row + Math.min(width - 1, x + 1)];
      tmp[row + x] = 0.25 * l + 0.5 * data[row + x] + 0.25 * r;
    }
  }
  for (let y = 0; y < height; y++) {
    const up = Math.max(0, y - 1) * width;
    const down = Math.min(height - 1, y + 1) * width;
    for (let x = 0; x < width; x++)
      out[y * width + x] = 0.25 * tmp[up + x] + 0.5 * tmp[y * width + x] + 0.25 * tmp[down + x];
  }
  return { width, height, data: out };
}

function halve({ width, height, data }) {
  const w = width >> 1;
  const h = height >> 1;
  const out = new Float32Array(w * h);
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const i = 2 * y * width + 2 * x;
      out[y * w + x] = 0.25 * (data[i] + data[i + 1] + data[i + width] + data[i + width + 1]);
    }
  }
  return { width: w, height: h, data: out };
}

function gradients(level) {
  const { width, height, data } = level;
  const gx = new Float32Array(data.length);
  const gy = new Float32Array(data.length);
  for (let y = 0; y < height; y++) {
    const up = Math.max(0, y - 1) * width;
    const down = Math.min(height - 1, y + 1) * width;
    for (let x = 0; x < width; x++) {
      const i = y * width + x;
      gx[i] =
        0.5 * (data[y * width + Math.min(width - 1, x + 1)] - data[y * width + Math.max(0, x - 1)]);
      gy[i] = 0.5 * (data[down + x] - data[up + x]);
    }
  }
  return { ...level, gx, gy };
}

/** Smoothed image pyramid with gradients; stops before a side drops below 16. */
export function buildPyramid(gray, levels = VO_DEFAULTS.levels) {
  const out = [gradients(smooth(gray))];
  while (out.length < levels && out.at(-1).width >= 32 && out.at(-1).height >= 32)
    out.push(gradients(halve(out.at(-1))));
  return out;
}

// Bilinear sample with clamped coordinates.
function sample(values, width, height, x, y) {
  const cx = Math.min(width - 1.001, Math.max(0, x));
  const cy = Math.min(height - 1.001, Math.max(0, y));
  const x0 = Math.floor(cx);
  const y0 = Math.floor(cy);
  const fx = cx - x0;
  const fy = cy - y0;
  const i = y0 * width + x0;
  return (
    (1 - fy) * ((1 - fx) * values[i] + fx * values[i + 1]) +
    fy * ((1 - fx) * values[i + width] + fx * values[i + width + 1])
  );
}

const minEigen = (a, b, c) => (a + c) / 2 - Math.sqrt(((a - c) / 2) ** 2 + b * b);

/**
 * Shi–Tomasi corners on pyramid level 0: the strongest pixel per grid cell
 * whose 5 × 5 structure tensor's smaller eigenvalue (per pixel) is at least
 * `minEigen`. Skips cells in `occupied` and points `accept` refuses.
 * Returns `[x, y]` pixel-index coordinates, strongest first.
 */
export function detectCorners(level, options = {}) {
  const { maxCorners, cell, border, minEigen: floor } = { ...VO_DEFAULTS, ...options };
  const accept = options.accept ?? (() => true);
  const occupied = options.occupied ?? new Set();
  const { width, height, gx, gy } = level;
  const columns = Math.ceil(width / cell);
  const best = new Map();
  const r = 2;
  const n = (2 * r + 1) ** 2;
  for (let y = Math.max(border, r); y < height - Math.max(border, r); y++) {
    for (let x = Math.max(border, r); x < width - Math.max(border, r); x++) {
      const key = Math.floor(y / cell) * columns + Math.floor(x / cell);
      if (occupied.has(key)) continue;
      let a = 0;
      let b = 0;
      let c = 0;
      for (let dy = -r; dy <= r; dy++) {
        for (let dx = -r; dx <= r; dx++) {
          const i = (y + dy) * width + x + dx;
          a += gx[i] * gx[i];
          b += gx[i] * gy[i];
          c += gy[i] * gy[i];
        }
      }
      const score = minEigen(a / n, b / n, c / n);
      if (score >= floor && score > (best.get(key)?.score ?? -1)) best.set(key, { x, y, score });
    }
  }
  return [...best.values()]
    .filter((p) => accept(p.x, p.y))
    .sort((p, q) => q.score - p.score || p.y - q.y || p.x - q.x)
    .slice(0, maxCorners)
    .map((p) => [p.x, p.y]);
}

/** The grid cell of a point, as detectCorners numbers them. */
export function cellOf(x, y, width, cell = VO_DEFAULTS.cell) {
  return Math.floor(y / cell) * Math.ceil(width / cell) + Math.floor(x / cell);
}

/**
 * Pyramidal Lucas–Kanade (Bouguet). Tracks pixel `[x, y]` of pyramid `a`
 * into pyramid `b`, starting from `guess` in `b`. Returns `[x, y]` or null
 * when the window lacks texture, the solution diverges or leaves the image.
 */
export function trackPoint(a, b, [x, y], guess = [x, y], options = {}) {
  const { window: r, iterations, epsilon, minEigen: floor } = { ...VO_DEFAULTS, ...options };
  const top = Math.min(a.length, b.length) - 1;
  let g = [(guess[0] - x) / 2 ** top, (guess[1] - y) / 2 ** top];
  const side = 2 * r + 1;
  const ix = new Float32Array(side * side);
  const iy = new Float32Array(side * side);
  const ia = new Float32Array(side * side);
  for (let level = top; level >= 0; level--) {
    const A = a[level];
    const B = b[level];
    const scale = 2 ** level;
    const px = (x + 0.5) / scale - 0.5;
    const py = (y + 0.5) / scale - 0.5;
    let gxx = 0;
    let gxy = 0;
    let gyy = 0;
    let k = 0;
    for (let dy = -r; dy <= r; dy++) {
      for (let dx = -r; dx <= r; dx++, k++) {
        ix[k] = sample(A.gx, A.width, A.height, px + dx, py + dy);
        iy[k] = sample(A.gy, A.width, A.height, px + dx, py + dy);
        ia[k] = sample(A.data, A.width, A.height, px + dx, py + dy);
        gxx += ix[k] * ix[k];
        gxy += ix[k] * iy[k];
        gyy += iy[k] * iy[k];
      }
    }
    const count = side * side;
    if (minEigen(gxx / count, gxy / count, gyy / count) < floor / 4) return null;
    const det = gxx * gyy - gxy * gxy;
    let vx = 0;
    let vy = 0;
    for (let it = 0; it < iterations; it++) {
      const qx = px + g[0] + vx;
      const qy = py + g[1] + vy;
      // Windows may overlap the border (samples clamp); the point may not.
      if (!(qx >= 0 && qy >= 0 && qx <= B.width - 1 && qy <= B.height - 1)) return null;
      let bx = 0;
      let by = 0;
      k = 0;
      for (let dy = -r; dy <= r; dy++) {
        for (let dx = -r; dx <= r; dx++, k++) {
          const e = ia[k] - sample(B.data, B.width, B.height, qx + dx, qy + dy);
          bx += e * ix[k];
          by += e * iy[k];
        }
      }
      const nx = (gyy * bx - gxy * by) / det;
      const ny = (gxx * by - gxy * bx) / det;
      vx += nx;
      vy += ny;
      if (Math.hypot(nx, ny) < epsilon) break;
    }
    g = level > 0 ? [2 * (g[0] + vx), 2 * (g[1] + vy)] : [g[0] + vx, g[1] + vy];
  }
  const out = [x + g[0], y + g[1]];
  return out.every(Number.isFinite) ? out : null;
}

/** Row-major rotation matrix of a unit quaternion `[x, y, z, w]`. */
export function quatMatrix([x, y, z, w]) {
  return [
    1 - 2 * (y * y + z * z),
    2 * (x * y - z * w),
    2 * (x * z + y * w),
    2 * (x * y + z * w),
    1 - 2 * (x * x + z * z),
    2 * (y * z - x * w),
    2 * (x * z - y * w),
    2 * (y * z + x * w),
    1 - 2 * (x * x + y * y),
  ];
}

/** Unit quaternion `[x, y, z, w]` of a row-major rotation matrix. */
export function matrixQuat(m) {
  const [m00, m01, m02, m10, m11, m12, m20, m21, m22] = m;
  const trace = m00 + m11 + m22;
  let q;
  if (trace > 0) {
    const s = 2 * Math.sqrt(trace + 1);
    q = [(m21 - m12) / s, (m02 - m20) / s, (m10 - m01) / s, s / 4];
  } else if (m00 > m11 && m00 > m22) {
    const s = 2 * Math.sqrt(1 + m00 - m11 - m22);
    q = [s / 4, (m01 + m10) / s, (m02 + m20) / s, (m21 - m12) / s];
  } else if (m11 > m22) {
    const s = 2 * Math.sqrt(1 + m11 - m00 - m22);
    q = [(m01 + m10) / s, s / 4, (m12 + m21) / s, (m02 - m20) / s];
  } else {
    const s = 2 * Math.sqrt(1 + m22 - m00 - m11);
    q = [(m02 + m20) / s, (m12 + m21) / s, s / 4, (m10 - m01) / s];
  }
  const n = Math.hypot(...q);
  return q.map((v) => v / n);
}

/** Spherical interpolation between unit quaternions, shortest arc. */
export function slerp(a, b, t) {
  let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
  const sign = dot < 0 ? -1 : 1;
  dot *= sign;
  let wa = 1 - t;
  let wb = t * sign;
  if (dot < 0.9995) {
    const theta = Math.acos(dot);
    wa = Math.sin((1 - t) * theta) / Math.sin(theta);
    wb = (Math.sin(t * theta) / Math.sin(theta)) * sign;
  }
  const q = a.map((v, i) => wa * v + wb * b[i]);
  const n = Math.hypot(...q);
  return q.map((v) => v / n);
}

/**
 * Camera orientation at phone time `tUs` from samples `{tUs, q}` sorted by
 * time (the live map's accepted `orientation` answers, `camera_xyzw`).
 * Interpolates between the samples either side when they are at most
 * `maxGapUs` apart (`held: false`). Otherwise uses the nearest sample within
 * `maxHoldUs` (`held: true`). Otherwise null.
 */
export function orientationAt(samples, tUs, { maxGapUs = 300_000, maxHoldUs = 100_000 } = {}) {
  let before;
  let after;
  for (const s of samples) {
    if (s.tUs <= tUs) before = s;
    else {
      after = s;
      break;
    }
  }
  if (before?.tUs === tUs) return { q: before.q, held: false };
  if (before && after && after.tUs - before.tUs <= maxGapUs)
    return {
      q: slerp(before.q, after.q, (tUs - before.tUs) / (after.tUs - before.tUs)),
      held: false,
    };
  const near = [before, after]
    .filter((s) => s && Math.abs(s.tUs - tUs) <= maxHoldUs)
    .sort((p, q) => Math.abs(p.tUs - tUs) - Math.abs(q.tUs - tUs))[0];
  return near ? { q: near.q, held: true } : null;
}

const MOTION_GAP_US = 100_000;
const KEEP_MOTION = 128; // about 2 s at 60 Hz
const MAX_TURN_RAD = Math.PI / 180;

/**
 * Follows the phone's gyro. Browsers send no `orientation` while the phone
 * is still, so the last sample holds for as long as the gyro shows that the
 * phone has not turned since. `add` takes a `motion` message. `at` marks a
 * phone time; `unturned` says whether two marks are joined by motion samples
 * without a gap over 100 ms that add up to a turn of at most 1°.
 */
export function createTurnTracker() {
  const kept = [];
  let run = 0;
  return {
    add({ t_us: time, gyro_rps: gyro } = {}) {
      const tUs = Number(time);
      const last = kept.at(-1);
      if (!Number.isSafeInteger(tUs) || tUs <= (last?.tUs ?? -1)) return;
      if (!Array.isArray(gyro) || gyro.length !== 3 || !gyro.every(Number.isFinite)) return;
      const joined = last && tUs - last.tUs <= MOTION_GAP_US;
      if (!joined) run += 1;
      const dt = joined ? (tUs - last.tUs) / 1e6 : 0;
      const turn = gyro.map((rate, i) => (joined ? last.turn[i] : 0) + rate * dt);
      kept.push({ tUs, run, turn });
      if (kept.length > KEEP_MOTION) kept.shift();
    },
    at(tUs) {
      const found = kept.findLast((m) => m.tUs <= tUs);
      return found && tUs - found.tUs <= MOTION_GAP_US ? found : undefined;
    },
    unturned: (a, b) =>
      !!a && a.run === b?.run && Math.hypot(...a.turn.map((v, i) => b.turn[i] - v)) <= MAX_TURN_RAD,
  };
}

const mul = (m, [x, y, z]) => [
  m[0] * x + m[1] * y + m[2] * z,
  m[3] * x + m[4] * y + m[5] * z,
  m[6] * x + m[7] * y + m[8] * z,
];
const mulT = (m, [x, y, z]) => [
  m[0] * x + m[3] * y + m[6] * z,
  m[1] * x + m[4] * y + m[7] * z,
  m[2] * x + m[5] * y + m[8] * z,
];

/**
 * Floor point of pixel-index `[x, y]` relative to the camera centre, in the
 * local frame (z up), for a camera `heightM` above the floor. `K` uses pixel
 * index coordinates (first pixel centre at 0). Null above the horizon margin
 * or beyond `maxRangeM`.
 */
export function floorPoint(R, K, [x, y], heightM, options = {}) {
  const { minDownDeg, maxRangeM } = { ...VO_DEFAULTS, ...options };
  const ray = mul(R, [(x - K.cx) / K.fx, (y - K.cy) / K.fy, 1]);
  const length = Math.hypot(...ray);
  if (!(ray[2] / length < FAR_BELOW(minDownDeg))) return null;
  const lambda = heightM / -ray[2];
  if (lambda * length > maxRangeM) return null;
  return ray.map((v) => lambda * v);
}

// Reprojection of local point `X − t` (t = [tx, ty, 0]) into a camera with
// rotation R and pinhole K, in pixels, or null behind the camera.
function project(R, K, X, t) {
  const q = mulT(R, [X[0] - t[0], X[1] - t[1], X[2]]);
  if (!(q[2] > 1e-6)) return null;
  return [K.fx * (q[0] / q[2]) + K.cx, K.fy * (q[1] / q[2]) + K.cy, q[2]];
}

// The two linear constraint rows on [tx, ty] from observation `uv` of local
// point X in the camera (R, K): (m_i − a_i m_2) · (X − t) = 0.
function rows(R, K, X, [u, v]) {
  const a = [(u - K.cx) / K.fx, (v - K.cy) / K.fy];
  const out = [];
  for (let i = 0; i < 2; i++) {
    // Row i of Rᵀ is column i of R.
    const c = [R[i] - a[i] * R[2], R[3 + i] - a[i] * R[5], R[6 + i] - a[i] * R[8]];
    out.push([c[0], c[1], c[0] * X[0] + c[1] * X[1] + c[2] * X[2]]);
  }
  return out;
}

function solve2(n00, n01, n11, b0, b1) {
  const det = n00 * n11 - n01 * n01;
  if (!(Math.abs(det) > 1e-12 * Math.max(1, n00 * n11))) return null;
  return [(n11 * b0 - n01 * b1) / det, (n00 * b1 - n01 * b0) / det];
}

function residuals(R, K, matches, t, inlierPx) {
  let sum = 0;
  const inliers = [];
  for (let i = 0; i < matches.length; i++) {
    const { X, uv } = matches[i];
    const p = project(R, K, X, t);
    if (!p) continue;
    const e = Math.hypot(p[0] - uv[0], p[1] - uv[1]);
    if (e <= inlierPx) {
      inliers.push(i);
      sum += e * e;
    }
  }
  return { inliers, rms: inliers.length ? Math.sqrt(sum / inliers.length) : Infinity };
}

/**
 * Horizontal translation `[tx, ty]` (metres, local frame) of a camera with
 * rotation R and pinhole K that observes local points `X` (relative to the
 * previous camera centre) at pixels `uv`. Deterministic one-point RANSAC over
 * evenly spaced matches, then reweighted least squares on the inliers.
 */
export function solveTranslation(R, K, matches, options = {}) {
  const { inlierPx, hypotheses } = { ...VO_DEFAULTS, ...options };
  if (!matches.length) return { t: null, inliers: [], rms: Infinity };
  const step = Math.max(1, matches.length / hypotheses);
  let best = { inliers: [], rms: Infinity, t: null };
  for (let h = 0; h < matches.length; h += step) {
    const { X, uv } = matches[Math.floor(h)];
    const [r0, r1] = rows(R, K, X, uv);
    const t = solve2(
      r0[0] * r0[0] + r1[0] * r1[0],
      r0[0] * r0[1] + r1[0] * r1[1],
      r0[1] * r0[1] + r1[1] * r1[1],
      r0[0] * r0[2] + r1[0] * r1[2],
      r0[1] * r0[2] + r1[1] * r1[2],
    );
    if (!t) continue;
    const score = residuals(R, K, matches, t, inlierPx);
    if (
      score.inliers.length > best.inliers.length ||
      (score.inliers.length === best.inliers.length && score.rms < best.rms)
    )
      best = { ...score, t };
  }
  for (let pass = 0; pass < 3 && best.inliers.length >= 2; pass++) {
    let n00 = 0;
    let n01 = 0;
    let n11 = 0;
    let b0 = 0;
    let b1 = 0;
    for (const i of best.inliers) {
      const { X, uv } = matches[i];
      // Weight algebraic rows by focal / depth to approximate pixel error.
      const depth = project(R, K, X, best.t)?.[2] ?? 1;
      const w = (K.fx / depth) ** 2;
      for (const [cx, cy, d] of rows(R, K, X, uv)) {
        n00 += w * cx * cx;
        n01 += w * cx * cy;
        n11 += w * cy * cy;
        b0 += w * cx * d;
        b1 += w * cy * d;
      }
    }
    const t = solve2(n00, n01, n11, b0, b1);
    if (!t) break;
    const score = residuals(R, K, matches, t, inlierPx);
    if (score.inliers.length < best.inliers.length) break;
    best = { ...score, t };
  }
  return best;
}

// Rodrigues rotation of v by the rotation vector w (radians).
function rotateBy(w, v) {
  const angle = Math.hypot(...w);
  if (angle < 1e-12) return v;
  const k = w.map((c) => c / angle);
  const c = Math.cos(angle);
  const s = Math.sin(angle);
  const dot = k[0] * v[0] + k[1] * v[1] + k[2] * v[2];
  const cross = [k[1] * v[2] - k[2] * v[1], k[2] * v[0] - k[0] * v[2], k[0] * v[1] - k[1] * v[0]];
  return v.map((x, i) => x * c + cross[i] * s + k[i] * dot * (1 - c));
}

// Pixel of local point X − t seen by a camera with rotation R·Exp(w)
// (w in camera axes), or null behind the camera.
function projectCorrected(R, K, X, [tx, ty, wx, wy, wz]) {
  const q = rotateBy([-wx, -wy, -wz], mulT(R, [X[0] - tx, X[1] - ty, X[2]]));
  if (!(q[2] > 1e-6)) return null;
  return [K.fx * (q[0] / q[2]) + K.cx, K.fy * (q[1] / q[2]) + K.cy];
}

// Solves the n × n system A x = b (row-major, modified in place) by
// Gaussian elimination with partial pivoting; null when singular.
function solveLinear(A, b, n) {
  for (let col = 0; col < n; col++) {
    let pivot = col;
    for (let r = col + 1; r < n; r++)
      if (Math.abs(A[r * n + col]) > Math.abs(A[pivot * n + col])) pivot = r;
    if (!(Math.abs(A[pivot * n + col]) > 1e-12)) return null;
    if (pivot !== col) {
      for (let c = 0; c < n; c++)
        [A[col * n + c], A[pivot * n + c]] = [A[pivot * n + c], A[col * n + c]];
      [b[col], b[pivot]] = [b[pivot], b[col]];
    }
    for (let r = col + 1; r < n; r++) {
      const f = A[r * n + col] / A[col * n + col];
      for (let c = col; c < n; c++) A[r * n + c] -= f * A[col * n + c];
      b[r] -= f * b[col];
    }
  }
  const x = new Array(n).fill(0);
  for (let r = n - 1; r >= 0; r--) {
    let sum = b[r];
    for (let c = r + 1; c < n; c++) sum -= A[r * n + c] * x[c];
    x[r] = sum / A[r * n + r];
  }
  return x;
}

// Gauss–Newton on [tx, ty, wx, wy, wz] over `indices`, pixel residuals
// plus a zero-mean prior on the rotation correction (σ = sigmaRad, in
// units of one pixel of reprojection error).
function refineMotion(R, K, matches, indices, start, { iterations = 4, sigmaRad }) {
  let p = start.slice();
  const prior = 1 / (sigmaRad * sigmaRad);
  const h = 1e-6;
  for (let it = 0; it < iterations; it++) {
    const A = new Array(25).fill(0);
    const b = new Array(5).fill(0);
    for (let j = 2; j < 5; j++) {
      A[j * 5 + j] += prior;
      b[j] -= prior * p[j];
    }
    for (const i of indices) {
      const { X, uv } = matches[i];
      const base = projectCorrected(R, K, X, p);
      if (!base) continue;
      const r = [base[0] - uv[0], base[1] - uv[1]];
      const J = [];
      for (let k = 0; k < 5; k++) {
        const q = p.slice();
        q[k] += h;
        const moved = projectCorrected(R, K, X, q);
        J.push(moved ? [(moved[0] - base[0]) / h, (moved[1] - base[1]) / h] : [0, 0]);
      }
      for (let a = 0; a < 5; a++) {
        for (let c = 0; c < 5; c++) A[a * 5 + c] += J[a][0] * J[c][0] + J[a][1] * J[c][1];
        b[a] -= J[a][0] * r[0] + J[a][1] * r[1];
      }
    }
    const step = solveLinear(A, b, 5);
    if (!step || !step.every(Number.isFinite)) return null;
    p = p.map((v, k) => v + step[k]);
    if (Math.hypot(step[0], step[1]) < 1e-7 && Math.hypot(step[2], step[3], step[4]) < 1e-7) break;
  }
  return p;
}

function scoreMotion(R, K, matches, p, inlierPx) {
  let sum = 0;
  const inliers = [];
  for (let i = 0; i < matches.length; i++) {
    const q = projectCorrected(R, K, matches[i].X, p);
    if (!q) continue;
    const e = Math.hypot(q[0] - matches[i].uv[0], q[1] - matches[i].uv[1]);
    if (e <= inlierPx) {
      inliers.push(i);
      sum += e * e;
    }
  }
  return { inliers, rms: inliers.length ? Math.sqrt(sum / inliers.length) : Infinity };
}

/**
 * Like solveTranslation, but also estimates a small rotation correction
 * `w` (radians, camera axes: the camera is R·Exp(w)) that absorbs error in
 * the phone's orientation between the two frames. Deterministic
 * three-point RANSAC with Gauss–Newton, a Gaussian prior on `w`
 * (σ `rotationSigmaDeg`), then refinement on the inliers.
 */
export function solveMotion(R, K, matches, options = {}) {
  const { inlierPx, hypotheses, rotationSigmaDeg } = { ...VO_DEFAULTS, ...options };
  const sigmaRad = (rotationSigmaDeg * Math.PI) / 180;
  const none = { t: null, w: null, inliers: [], rms: Infinity };
  const n = matches.length;
  if (n < 3) return none;
  let best = none;
  const third = Math.floor(n / 3);
  const step = Math.max(1, third / hypotheses);
  for (let h = 0; h < third; h += step) {
    const i = Math.floor(h);
    const sample = [i, i + third, i + 2 * third].filter((k) => k < n);
    const start = solveTranslation(
      R,
      K,
      sample.map((k) => matches[k]),
      { inlierPx: Infinity },
    );
    if (!start.t) continue;
    const p = refineMotion(R, K, matches, sample, [...start.t, 0, 0, 0], { sigmaRad });
    if (!p) continue;
    const score = scoreMotion(R, K, matches, p, inlierPx);
    if (
      score.inliers.length > best.inliers.length ||
      (score.inliers.length === best.inliers.length && score.rms < best.rms)
    )
      best = { ...score, p };
  }
  for (let pass = 0; pass < 3 && best.inliers.length >= 3; pass++) {
    const p = refineMotion(R, K, matches, best.inliers, best.p, { sigmaRad });
    if (!p) break;
    const score = scoreMotion(R, K, matches, p, inlierPx);
    if (score.inliers.length < best.inliers.length) break;
    best = { ...score, p };
  }
  if (!best.p) return none;
  return { t: best.p.slice(0, 2), w: best.p.slice(2), inliers: best.inliers, rms: best.rms };
}

const round = (v, digits) => Math.round(v * 10 ** digits) / 10 ** digits;

/**
 * One relative pose producer. `step(frame)` takes
 *   { image: RGBA bytes, width, height,
 *     camera: { fx, fy, cx, cy } (pixel-edge principal point, at this size),
 *     tUs: phone-perf capture time (safe integer µs),
 *     quat: T_local_from_camera [x, y, z, w] at tUs, or null,
 *     held: true when quat is a nearby sample rather than interpolated,
 *     heightM: camera height above the floor }
 * and returns { message (JSON text or null), state, reason, ... }.
 * Messages: a `lost` report when evidence fails or two consecutive frames
 * cannot be compared (a gap over `maxGapUs`, or a changed size, camera model
 * or height), once per loss, and a pose after every successful pair. A loss
 * is stamped 1 µs after the previous frame (if any), so the map's tracking
 * interval ends where measurement ended. The first pose after a loss starts a new
 * segment (`reset: true`): motion during the loss is lost, not invented.
 */
export function createEstimator(options = {}) {
  const o = { ...VO_DEFAULTS, ...options };
  // A producer's sequence never goes back within one map session, so an
  // estimator restarted for the same session continues it (`firstSeq`).
  let seq = Number.isSafeInteger(o.firstSeq) && o.firstSeq >= 0 ? o.firstSeq : 0;
  let previous;
  let state = 'idle';
  let needReset = true;
  let position = [0, 0, 0];
  let travelled = 0;
  let lastTUs = -Infinity;
  const stats = { frames: 0, poses: 0, lost: 0, resets: 0 };

  function emit(tUs, body) {
    const message = JSON.stringify({
      v: 1,
      kind: 'relative_pose',
      source: o.source ?? VO_SOURCE,
      seq: String(seq++),
      t_us: String(tUs),
      ...body,
    });
    return message;
  }

  function lose(tUs, reason, extra = {}) {
    stats.lost += 1;
    const message =
      state === 'lost'
        ? null
        : emit(tUs, {
            tracking: 'lost',
            reset: false,
            position_m: null,
            quat_xyzw: null,
            sigma_m: null,
          });
    state = 'lost';
    needReset = true;
    return { message, state, reason, ...extra };
  }

  function seed(pyramid, R, K, heightM, keep = []) {
    const level = pyramid[0];
    const occupied = new Set(keep.map(([x, y]) => cellOf(x, y, level.width, o.cell)));
    const fresh = detectCorners(level, {
      ...o,
      maxCorners: Math.max(0, o.maxCorners - keep.length),
      occupied,
      accept: (x, y) => floorPoint(R, K, [x, y], heightM, o) !== null,
    });
    return [...keep, ...fresh];
  }

  return {
    stats: () => ({ ...stats, state, travelledM: travelled, nextSeq: seq }),
    /**
     * Stop producing: a final `lost` report just after the last frame (null
     * before the first pose or when tracking is already lost), so the map
     * does not keep placing depth at a position nobody measures any more.
     */
    stop() {
      if (stats.poses === 0 || state === 'lost') return null;
      previous = undefined;
      lastTUs += 1;
      return lose(lastTUs, 'stopped').message;
    },
    /**
     * The controller sent messages of its own (a closing loss), so the next
     * message takes at least this sequence. The map refuses a reused one.
     */
    continueFrom(nextSeq) {
      if (Number.isSafeInteger(nextSeq)) seq = Math.max(seq, nextSeq);
    },
    /** The last message did not reach the map: the next pose starts a segment. */
    notDelivered() {
      needReset = true;
      if (state === 'lost') state = 'idle';
    },
    /**
     * A phone pause ended measurement. Drop the previous frame so the next
     * pair is not compared across the pause; the controller reports the loss.
     */
    interrupt() {
      previous = undefined;
      needReset = true;
      if (stats.poses > 0) state = 'lost';
    },
    step(frame) {
      const { image, width, height, camera, tUs, quat, held = false, heightM } = frame;
      if (!Number.isSafeInteger(tUs) || tUs <= lastTUs)
        return { message: null, state, reason: 'capture time missing or not increasing' };
      lastTUs = tUs;
      stats.frames += 1;
      // A loss is stamped just after the last frame that was compared, not
      // at this frame: nothing measured the motion in between, so the map
      // must not place depth captured there at the last pose. Every earlier
      // message is at or before that frame's time.
      const lossUs = previous ? previous.tUs + 1 : tUs;
      const valid =
        Number.isInteger(width) &&
        Number.isInteger(height) &&
        width >= 32 &&
        height >= 32 &&
        image?.length === width * height * 4 &&
        [camera?.fx, camera?.fy, camera?.cx, camera?.cy].every(Number.isFinite) &&
        camera.fx > 0 &&
        camera.fy > 0 &&
        heightM >= 0.3 &&
        heightM <= 3;
      if (!valid) {
        previous = undefined;
        return lose(lossUs, 'invalid frame or camera model');
      }
      if (!Array.isArray(quat) || quat.length !== 4 || !quat.every(Number.isFinite)) {
        previous = undefined;
        return lose(lossUs, 'no orientation near the frame time');
      }
      const R = quatMatrix(quat);
      const K = { fx: camera.fx, fy: camera.fy, cx: camera.cx - 0.5, cy: camera.cy - 0.5 };
      const pyramid = buildPyramid(grayFrom(image, width, height), o.levels);
      const prev = previous;
      const sameCamera =
        prev &&
        prev.width === width &&
        prev.height === height &&
        prev.heightM === heightM &&
        ['fx', 'fy', 'cx', 'cy'].every((k) => prev.K[k] === K[k]);
      if (!sameCamera || tUs - prev.tUs > o.maxGapUs) {
        // Nothing to compare with: a new reference frame. With a previous
        // frame this is a loss (reported once), so motion between the two
        // frames is not silently dropped and the next pose starts a segment.
        const points = seed(pyramid, R, K, heightM);
        previous = { pyramid, R, K, tUs, width, height, heightM, points };
        const extra = { tracks: 0, floor: points.length, inliers: 0 };
        if (!prev) return { message: null, state, reason: 'first frame', ...extra };
        const reason = sameCamera
          ? `${((tUs - prev.tUs) / 1e6).toFixed(1)} s since the last frame`
          : 'frame size, camera model or height changed';
        return lose(lossUs, reason, extra);
      }
      // Track the previous corners, seeded by the rotation-only prediction.
      const matches = [];
      for (const p of prev.points) {
        const ray = mul(prev.R, [
          (p[0] - prev.K.cx) / prev.K.fx,
          (p[1] - prev.K.cy) / prev.K.fy,
          1,
        ]);
        const c = mulT(R, ray);
        const guess = c[2] > 1e-6 ? [K.fx * (c[0] / c[2]) + K.cx, K.fy * (c[1] / c[2]) + K.cy] : p;
        const forward = trackPoint(prev.pyramid, pyramid, p, guess, o);
        if (!forward) continue;
        const back = trackPoint(pyramid, prev.pyramid, forward, p, o);
        if (!back || Math.hypot(back[0] - p[0], back[1] - p[1]) > o.fbMaxPx) continue;
        const X = floorPoint(prev.R, prev.K, p, heightM, o);
        if (X) matches.push({ X, uv: forward });
      }
      const fail = (reason, extra) => {
        previous = {
          pyramid,
          R,
          K,
          tUs,
          width,
          height,
          heightM,
          points: seed(pyramid, R, K, heightM),
        };
        return lose(lossUs, reason, { tracks: matches.length, ...extra });
      };
      if (matches.length < o.minTracks)
        return fail(`few floor features (${matches.length} < ${o.minTracks})`, { inliers: 0 });
      const fit = solveMotion(R, K, matches, o);
      const inliers = fit.inliers.length;
      if (!fit.t || inliers < o.minTracks)
        return fail(`inconsistent motion (${inliers} inliers)`, { inliers });
      if (inliers < o.minInlierRatio * matches.length)
        return fail(`inconsistent motion (${inliers}/${matches.length} agree)`, { inliers });
      const correctionDeg = (Math.hypot(...fit.w) * 180) / Math.PI;
      if (!(correctionDeg <= o.maxCorrectionDeg))
        return fail(`orientation disagrees with the video by ${correctionDeg.toFixed(1)}°`, {
          inliers,
        });
      const motion = Math.hypot(...fit.t);
      const speed = motion / ((tUs - prev.tUs) / 1e6);
      if (!(speed <= o.maxSpeedMps))
        return fail(`implausible speed ${speed.toFixed(1)} m/s`, { inliers });
      const reset = needReset;
      if (reset) {
        position = [0, 0, 0];
        stats.resets += 1;
      }
      needReset = false;
      position = [position[0] + fit.t[0], position[1] + fit.t[1], 0];
      travelled += motion;
      state = held || inliers < o.goodTracks ? 'limited' : 'tracking';
      stats.poses += 1;
      const message = emit(tUs, {
        tracking: state,
        reset,
        position_m: position.map((v) => round(v, 4)),
        quat_xyzw: quat.map((v) => round(v, 7)),
        sigma_m: round(Math.min(o.maxSigmaM, o.sigmaBaseM + o.driftPerM * travelled), 4),
      });
      const keep = fit.inliers
        .map((i) => matches[i].uv)
        .filter(
          ([x, y]) =>
            x >= o.border && y >= o.border && x < width - o.border && y < height - o.border,
        );
      previous = {
        pyramid,
        R,
        K,
        tUs,
        width,
        height,
        heightM,
        points: seed(pyramid, R, K, heightM, keep),
      };
      return {
        message,
        state,
        reason: '',
        tracks: matches.length,
        inliers,
        rms: fit.rms,
        motion: fit.t,
        correctionDeg,
        position,
      };
    },
  };
}

/**
 * Answers the messages of live-vo-worker.mjs (listed there) with `post`. The
 * replay of saved walks runs it without a worker, with other `options`.
 */
export function createEstimatorHandler(post, options = {}) {
  let estimator;

  return (data) => {
    if (data?.type === 'start') {
      estimator = createEstimator({ ...options, firstSeq: data.firstSeq });
      return;
    }
    if (!estimator) return;
    if (data.type === 'undelivered') estimator.notDelivered();
    else if (data.type === 'interrupt') estimator.interrupt();
    else if (data.type === 'stop') {
      post({ type: 'stopped', message: estimator.stop() });
      estimator = undefined;
    } else if (data.type === 'frame') {
      const start = performance.now();
      estimator.continueFrom(data.nextSeq);
      const result = estimator.step(data.frame);
      // Only plain values cross back: the pose message and the diagnostics.
      const { message, state, reason, tracks, inliers } = result;
      post({
        type: 'step',
        result: { message, state, reason, tracks, inliers },
        stats: estimator.stats(),
        ms: performance.now() - start,
      });
    }
  };
}
