// A walk with known positions and matching phone sensor messages, for the
// walk replay tests: 3 s standing still, then a straight line.
import { cameraQuat } from './live-vo-synth.mjs';

const START_US = 5_000_000;
const STILL_S = 3;

export function straightWalk({ distanceM = 3, speed = 0.6, fps = 10, pitchDeg = 40 } = {}) {
  const seconds = STILL_S + distanceM / speed + 1;
  const path = Array.from({ length: Math.round(seconds * fps) + 1 }, (_, i) => {
    const t = i / fps;
    const y = Math.min(distanceM, Math.max(0, (t - STILL_S) * speed));
    return {
      tUs: START_US + Math.round(t * 1e6),
      C: [0, y, 1.4],
      heading: 0,
      pitch: pitchDeg + (y > 0 ? 2 * Math.sin(t * 2.1) : 0),
      roll: y > 0 ? 1.5 * Math.sin(t * 1.3) : 0,
    };
  });
  const at = (s) => START_US + s * 1e6;
  return {
    path,
    distanceM,
    still: [at(0.5), at(STILL_S - 0.2)],
    walk: [at(STILL_S), at(STILL_S + distanceM / speed + 0.5)],
  };
}

// The camera looks out of the back of an upright phone: device axes are the
// camera's, turned half a turn about x.
const deviceQuat = ([x, y, z, w]) => [w, z, -y, -x];

/** Contract v1 sensor messages of that walk, at 20 orientations/s. */
export function walkMessages({ path }, { pausedUs, shiftUs = 0 } = {}) {
  const messages = [];
  let seq = 0;
  const add = (kind, tUs, fields) =>
    messages.push(
      JSON.stringify({ v: 1, kind, seq: String(seq++), t_us: String(tUs + shiftUs), ...fields }),
    );
  const start = path[0].tUs - 100_000;
  messages.push(
    JSON.stringify({
      v: 1,
      kind: 'hello',
      source: '0123456789abcdef0123456789abcdef',
      clock: 'phone-perf',
      wall_unix_ms: '1765800000000',
      t_us: String(start + shiftUs),
      ua: 'synthetic',
    }),
  );
  add('screen', start + 1, { angle_deg: 0 });
  let paused = false;
  for (const [i, p] of path.entries()) {
    const next = path[i + 1] ?? p;
    for (const part of [0, 0.5]) {
      const tUs = p.tUs + Math.round(part * (next.tUs - p.tUs));
      if (i === path.length - 1 && part) break;
      const inside = pausedUs && tUs >= pausedUs[0] && tUs <= pausedUs[1];
      if (inside && !paused) add('visibility', pausedUs[0], { state: 'paused' });
      if (!inside && paused) {
        add('visibility', pausedUs[1], { state: 'resumed' });
        add('screen', pausedUs[1] + 1, { angle_deg: 0 });
      }
      paused = inside;
      if (inside) continue;
      const mix = (key) => p[key] + part * (next[key] - p[key]);
      const quat = deviceQuat(cameraQuat(mix('heading'), mix('pitch'), mix('roll')));
      const norm = Math.hypot(...quat);
      add('orientation', tUs, { absolute: false, quat_xyzw: quat.map((v) => v / norm) });
    }
  }
  return messages;
}
