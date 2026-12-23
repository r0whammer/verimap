// Convert one ADVIO iPhone folder into a verimap-live-recording JSONL file.
// See docs/advio-adapter.md. The output contains location: keep it off GitHub.
//
//   node web/scripts/advio-to-live-recording.mjs ADVIO_IPHONE_DIR OUT.jsonl
import { readFileSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { serializeRecording } from '../public/live-record.mjs';

const G = 9.80665;
const SOURCE = 'ad710000000000000000000000000020';
const PLACEHOLDER_UNIX_MS = 1_514_764_800_000; // 2018-01-01; ADVIO CSVs have no Unix time

const dir = process.argv[2];
const out = process.argv[3];
if (!dir || !out) {
  console.error('usage: advio-to-live-recording.mjs ADVIO_IPHONE_DIR OUT.jsonl');
  process.exit(1);
}

/** Rows of finite numbers in time order; anything else names its line. */
function csv(name, columns) {
  const rows = readFileSync(join(dir, name), 'utf8')
    .trimEnd()
    .split(/\r?\n/)
    .map((line, i) => {
      const cells = line.split(',');
      const row = cells.map(Number);
      if (
        row.length < columns ||
        cells.some((cell) => cell.trim() === '') ||
        !row.every(Number.isFinite)
      )
        throw new Error(`${name}:${i + 1}: expected ${columns} finite numbers`);
      return row;
    });
  return rows.sort((a, b) => a[0] - b[0]);
}

const tUs = (seconds) => String(Math.round(seconds * 1_000_000));
const unixMs = (seconds) => String(PLACEHOLDER_UNIX_MS + Math.round(seconds * 1000));

function normalizeQuatWxyz([w, x, y, z]) {
  const n = Math.hypot(x, y, z, w);
  if (!(n > 0) || !Number.isFinite(n)) throw new Error('ARKIT quaternion is not finite');
  return [x / n, y / n, z / n, w / n];
}

const locations = csv('platform-locations.csv', 6);
const arkit = csv('arkit.csv', 8);
const accel = csv('accelerometer.csv', 4);
const gyro = csv('gyro.csv', 4);

const accelScale = accel.some((row) => Math.max(...row.slice(1).map(Math.abs)) > 4) ? 1 : G;

// Both streams are in time order, so the nearest row only moves forward.
let gyroAt = 0;
function nearestGyro(t) {
  while (
    gyroAt + 1 < gyro.length &&
    Math.abs(gyro[gyroAt + 1][0] - t) < Math.abs(gyro[gyroAt][0] - t)
  )
    gyroAt += 1;
  return Math.abs(gyro[gyroAt][0] - t) <= 0.02 ? gyro[gyroAt] : null;
}

const samples = [];
for (const [t, lat, lon, hAcc, alt, vAcc] of locations) {
  samples.push({
    t,
    kind: 'gps',
    body: {
      lat_deg: lat,
      lon_deg: lon,
      alt_ellipsoid_m: alt,
      h_acc_m: hAcc,
      v_acc_m: vAcc,
      heading_deg: null,
      speed_mps: null,
      fix_unix_ms: unixMs(t),
    },
  });
}
for (const [t, , , , qw, qx, qy, qz] of arkit) {
  samples.push({
    t,
    kind: 'orientation',
    body: { absolute: false, quat_xyzw: normalizeQuatWxyz([qw, qx, qy, qz]) },
  });
}
let lastMotionT = accel[0][0];
for (const [t, ax, ay, az] of accel) {
  const g = nearestGyro(t);
  const interval = Math.min(1000, Math.max(0.1, (t - lastMotionT) * 1000 || 10));
  lastMotionT = t;
  samples.push({
    t,
    kind: 'motion',
    body: {
      accel_mps2: null,
      accel_incl_gravity_mps2: [ax * accelScale, ay * accelScale, az * accelScale],
      gyro_rps: g ? [g[1], g[2], g[3]] : null,
      interval_ms: interval,
    },
  });
}
samples.sort((a, b) => a.t - b.t || a.kind.localeCompare(b.kind));

const hello = {
  v: 1,
  kind: 'hello',
  source: SOURCE,
  clock: 'phone-perf',
  wall_unix_ms: String(PLACEHOLDER_UNIX_MS),
  t_us: '0',
  ua: 'ADVIO iPhone adapter',
};
const messages = [{ rx_ms: 0, data: JSON.stringify(hello) }];
let seq = 0;
for (const sample of samples) {
  const data = JSON.stringify({
    v: 1,
    kind: sample.kind,
    seq: String(seq++),
    t_us: tUs(sample.t),
    ...sample.body,
  });
  messages.push({ rx_ms: sample.t * 1000, data });
}

writeFileSync(
  out,
  serializeRecording(messages, {
    createdUnixMs: PLACEHOLDER_UNIX_MS,
    userAgent: 'ADVIO iPhone adapter',
    skipped: 0,
    stoppedAtCap: false,
  }),
);
console.error(`wrote ${messages.length} messages to ${out}`);
