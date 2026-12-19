// Synthetic camera frames with known motion for the visual odometry spike
// (docs/live-vo.md). A ray caster renders a textured box room: floor at
// z = 0, walls and ceiling. Pixel centres use the pinhole convention of the
// frame tap (pixel-edge principal point, first pixel centre at 0.5).
import { matrixQuat } from '../public/live-vo.mjs';

export const ROOM = { x: [-4, 6], y: [-4, 8], z: 2.6 };

function hash(ix, iy, seed) {
  let h = Math.imul(ix, 374761393) + Math.imul(iy, 668265263) + Math.imul(seed, 1442695041);
  h = Math.imul(h ^ (h >>> 13), 1274126177);
  return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
}

function noise(x, y, seed) {
  const x0 = Math.floor(x);
  const y0 = Math.floor(y);
  const fx = x - x0;
  const fy = y - y0;
  const sx = fx * fx * (3 - 2 * fx);
  const sy = fy * fy * (3 - 2 * fy);
  const a = hash(x0, y0, seed);
  const b = hash(x0 + 1, y0, seed);
  const c = hash(x0, y0 + 1, seed);
  const d = hash(x0 + 1, y0 + 1, seed);
  return (1 - sy) * ((1 - sx) * a + sx * b) + sy * ((1 - sx) * c + sx * d);
}

// Grey level of a surface point (u, v metres on that surface).
export function texture(u, v, seed) {
  const n = 0.5 * noise(u * 3, v * 3, seed) + 0.3 * noise(u * 7, v * 7, seed + 7);
  return 30 + 195 * Math.min(1, Math.max(0, n + 0.2 * noise(u * 15, v * 15, seed + 13)));
}

/**
 * Camera-to-local rotation (row-major) for a heading clockwise from north
 * (+y), a downward pitch and a roll about the optical axis, all in degrees.
 * Camera axes: x right, y down, z forward.
 */
export function cameraRotation(headingDeg, pitchDeg, rollDeg = 0) {
  const [h, p, r] = [headingDeg, pitchDeg, rollDeg].map((d) => (d * Math.PI) / 180);
  const f = [Math.sin(h) * Math.cos(p), Math.cos(h) * Math.cos(p), -Math.sin(p)];
  const right0 = [Math.cos(h), -Math.sin(h), 0];
  const down0 = [
    f[1] * right0[2] - f[2] * right0[1],
    f[2] * right0[0] - f[0] * right0[2],
    f[0] * right0[1] - f[1] * right0[0],
  ];
  const right = right0.map((v, i) => Math.cos(r) * v + Math.sin(r) * down0[i]);
  const down = down0.map((v, i) => Math.cos(r) * v - Math.sin(r) * right0[i]);
  // Columns are the camera axes in the local frame.
  return [right[0], down[0], f[0], right[1], down[1], f[1], right[2], down[2], f[2]];
}

export const cameraQuat = (...angles) => matrixQuat(cameraRotation(...angles));

function shade(origin, d, room) {
  let best = Infinity;
  let value = 0;
  const hit = (t, u, v, seed) => {
    if (t > 1e-6 && t < best) {
      best = t;
      value = texture(u, v, seed);
    }
  };
  if (d[2] < 0) {
    const t = -origin[2] / d[2];
    hit(t, origin[0] + t * d[0], origin[1] + t * d[1], 1);
  }
  if (d[2] > 0) {
    const t = (room.z - origin[2]) / d[2];
    hit(t, origin[0] + t * d[0], origin[1] + t * d[1], 5);
  }
  for (const [axis, bound, seed] of [
    [0, room.x[0], 2],
    [0, room.x[1], 3],
    [1, room.y[0], 4],
    [1, room.y[1], 6],
  ]) {
    if (d[axis] === 0) continue;
    const t = (bound - origin[axis]) / d[axis];
    const other = axis === 0 ? 1 : 0;
    hit(t, origin[other] + t * d[other], origin[2] + t * d[2], seed);
  }
  return value;
}

/**
 * RGBA bytes of one frame. `R` is camera-to-local, `C` the camera centre,
 * `camera` the pinhole { fx, fy, cx, cy }. 2 × 2 supersampling.
 */
export function renderFrame({ width, height, camera, R, C, room = ROOM }) {
  const out = new Uint8ClampedArray(width * height * 4);
  const offsets = [0.25, 0.75];
  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      let sum = 0;
      for (const oy of offsets) {
        for (const ox of offsets) {
          const a = (x + ox - camera.cx) / camera.fx;
          const b = (y + oy - camera.cy) / camera.fy;
          const d = [
            R[0] * a + R[1] * b + R[2],
            R[3] * a + R[4] * b + R[5],
            R[6] * a + R[7] * b + R[8],
          ];
          sum += shade(C, d, room);
        }
      }
      const g = sum / 4;
      const i = 4 * (y * width + x);
      out[i] = out[i + 1] = out[i + 2] = g;
      out[i + 3] = 255;
    }
  }
  return out;
}

export function pinhole(width, height, longFovDeg = 69) {
  const f = Math.max(width, height) / (2 * Math.tan((longFovDeg * Math.PI) / 360));
  return { fx: f, fy: f, cx: width / 2, cy: height / 2 };
}

/**
 * A walk with known poses at `fps`: 2 m north, a 90° right turn on a 1 m
 * radius arc, then 1.5 m east, at 0.6 m/s, phone pitched down `pitchDeg`
 * with a small pitch/roll sway. Returns [{ t (s), C, heading, pitch, roll }].
 */
export function walkPath({ fps = 10, speed = 0.6, pitchDeg = 40, heightM = 1.4 } = {}) {
  const legs = [2, (Math.PI / 2) * 1, 1.5];
  const total = legs[0] + legs[1] + legs[2];
  const out = [];
  for (let i = 0; i * speed <= total * fps; i++) {
    const t = i / fps;
    const s = Math.min(total, t * speed);
    let C;
    let heading;
    if (s <= legs[0]) {
      C = [0, s];
      heading = 0;
    } else if (s <= legs[0] + legs[1]) {
      const a = s - legs[0];
      C = [1 - Math.cos(a), legs[0] + Math.sin(a)];
      heading = (a * 180) / Math.PI;
    } else {
      C = [1 + (s - legs[0] - legs[1]), legs[0] + 1];
      heading = 90;
    }
    out.push({
      t,
      C: [C[0], C[1], heightM],
      heading,
      pitch: pitchDeg + 2 * Math.sin(t * 2.1),
      roll: 1.5 * Math.sin(t * 1.3),
    });
  }
  return out;
}
