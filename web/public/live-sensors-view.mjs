/* global document */
// Desktop side of the `verimap-sensors` data channel: validation, per-kind
// statistics and a compact text-only panel. See docs/live-sensors.md.
import { MAX_MESSAGE_BYTES, SENSOR_VERSION, UA_MAX_CHARS, byteLength } from './live-sensors.mjs';

// A kind is stale when nothing valid has arrived for this long (desktop
// receipt clock; the phone clock is never compared with the desktop clock).
// Screen messages arrive only on rotation, so they never go stale.
export const STALE_MS = { gps: 10000, orientation: 2000, motion: 2000, screen: Infinity };
export const RATE_WINDOW_MS = 2000;
const MAX_RATE_SAMPLES = 512;
const U64_MAX = 2n ** 64n - 1n;
export const QUAT_NORM_TOLERANCE = 1e-3;

const u64 = (x) =>
  typeof x === 'string' && /^(0|[1-9][0-9]{0,19})$/.test(x) && BigInt(x) <= U64_MAX;
const range = (lo, hi) => (x) => typeof x === 'number' && Number.isFinite(x) && x >= lo && x <= hi;
const nullable = (check) => (x) => x === null || check(x);
// Bounds mirror verimap-protocol::live (the Rust ingest is authoritative).
const vec3 = (bound) => (x) =>
  Array.isArray(x) && x.length === 3 && x.every(range(-bound, bound)) && Math.hypot(...x) <= bound;
const positive = (hi) => (x) => range(0, hi)(x) && x > 0;
const quat = (x) =>
  Array.isArray(x) &&
  x.length === 4 &&
  x.every(range(-1 - QUAT_NORM_TOLERANCE, 1 + QUAT_NORM_TOLERANCE)) &&
  Math.abs(Math.hypot(...x) - 1) <= QUAT_NORM_TOLERANCE;
const exact = (value) => (x) => x === value;
const common = { v: exact(SENSOR_VERSION), kind: () => true, seq: u64, t_us: u64 };

// Every field is required and no other field is accepted.
const SCHEMAS = {
  hello: {
    v: exact(SENSOR_VERSION),
    kind: () => true,
    source: (x) => typeof x === 'string' && /^[0-9a-f]{32}$/.test(x),
    clock: exact('phone-perf'),
    wall_unix_ms: u64,
    t_us: u64,
    ua: (x) => typeof x === 'string' && Array.from(x).length <= UA_MAX_CHARS,
  },
  gps: {
    ...common,
    fix_unix_ms: u64,
    lat_deg: range(-90, 90),
    lon_deg: range(-180, 180),
    alt_ellipsoid_m: nullable(range(-12000, 100000)),
    h_acc_m: positive(10000),
    v_acc_m: nullable(positive(10000)),
    heading_deg: nullable((x) => range(0, 360)(x) && x < 360),
    speed_mps: nullable(range(0, 500)),
  },
  orientation: { ...common, absolute: (x) => typeof x === 'boolean', quat_xyzw: quat },
  motion: {
    ...common,
    accel_mps2: nullable(vec3(200)),
    accel_incl_gravity_mps2: nullable(vec3(200)),
    gyro_rps: nullable(vec3(50)),
    interval_ms: positive(1000),
  },
  visibility: { ...common, state: (x) => x === 'paused' || x === 'resumed' },
  screen: { ...common, angle_deg: (x) => [0, 90, 180, 270].includes(x) },
};

/** Returns { ok: true, message } or { ok: false, reason }. Never throws. */
export function validateSensorMessage(data) {
  if (typeof data !== 'string') return { ok: false, reason: 'not text' };
  if (data.length > MAX_MESSAGE_BYTES || byteLength(data) > MAX_MESSAGE_BYTES)
    return { ok: false, reason: 'too large' };
  let message;
  try {
    message = JSON.parse(data);
  } catch {
    return { ok: false, reason: 'not JSON' };
  }
  if (typeof message !== 'object' || message === null || Array.isArray(message))
    return { ok: false, reason: 'not an object' };
  if (message.v !== SENSOR_VERSION) return { ok: false, reason: 'unsupported version' };
  const schema = Object.hasOwn(SCHEMAS, message.kind) ? SCHEMAS[message.kind] : undefined;
  if (!schema) return { ok: false, reason: 'unknown kind' };
  const keys = Object.keys(message);
  if (keys.length !== Object.keys(schema).length || keys.some((key) => !Object.hasOwn(schema, key)))
    return { ok: false, reason: 'wrong fields' };
  for (const [key, check] of Object.entries(schema))
    if (!check(message[key])) return { ok: false, reason: 'bad ' + key };
  return { ok: true, message };
}

// Recordings prepend the raw visibility messages. A mode switch instead
// transfers Rust's accepted timing state separately from hello and screen.
export function createSensorSetup() {
  let hello, pause, resume, screen;
  return {
    messages: () => [hello, pause, resume, screen].filter(Boolean),
    mapMessages: () => [hello, screen].filter(Boolean),
    receive(text) {
      if (typeof text !== 'string' || text.length > MAX_MESSAGE_BYTES) return;
      // Classify the decoded kind: `"visib\u0069lity"` is a visibility
      // message even though the literal substring is absent.
      let kind;
      try {
        kind = JSON.parse(text)?.kind;
      } catch {
        return;
      }
      if (kind !== 'hello' && kind !== 'screen' && kind !== 'visibility') return;
      const message = validateSensorMessage(text).message;
      if (message?.kind === 'hello') hello ??= text;
      if (message?.kind === 'screen') screen = text;
      if (message?.kind === 'visibility') {
        if (message.state === 'paused') {
          pause = text;
          resume = undefined;
        } else resume = text;
        screen = undefined;
        return message.state;
      }
    },
  };
}

const KINDS = ['gps', 'orientation', 'motion', 'screen'];

/** Per-stream sequencing and per-kind statistics. `now` is desktop ms. */
export function createSensorTracker() {
  let source = null;
  let hello = null;
  let expected = 0n;
  let kinds;
  const counts = { accepted: 0, rejected: 0, gaps: 0, reasons: {} };
  let rejectedAt = null;
  const resetKinds = () => {
    kinds = Object.fromEntries(
      KINDS.map((kind) => [kind, { count: 0, last: null, at: null, times: [] }]),
    );
  };
  resetKinds();
  function reject(reason, now) {
    rejectedAt = now;
    counts.rejected++;
    counts.reasons[reason] = (counts.reasons[reason] ?? 0) + 1;
    return false;
  }
  function receive(data, now) {
    const result = validateSensorMessage(data);
    if (!result.ok) {
      // A replayed recording also carries poses this desktop produced. They
      // are not phone samples; the map core validates them.
      if (result.reason === 'unknown kind' && JSON.parse(data).kind === 'relative_pose')
        return false;
      return reject(result.reason, now);
    }
    const message = result.message;
    if (message.kind === 'hello') {
      if (message.source === source) return reject('duplicate hello', now);
      source = message.source;
      hello = message;
      expected = 0n;
      resetKinds();
      counts.accepted++;
      return true;
    }
    if (!source) return reject('before hello', now);
    const seq = BigInt(message.seq);
    if (seq < expected) return reject('stale or duplicate seq', now);
    if (seq > expected)
      counts.gaps += Number(seq - expected > 1000000n ? 1000000n : seq - expected);
    expected = seq + 1n;
    counts.accepted++;
    // This panel counts wire traffic. Only the map core accepts boundaries.
    if (message.kind === 'visibility') {
      resetKinds();
      return true;
    }
    const kind = kinds[message.kind];
    kind.count++;
    kind.last = message;
    kind.at = now;
    kind.times.push(now);
    if (kind.times.length > MAX_RATE_SAMPLES) kind.times.shift();
    return true;
  }
  function snapshot(now) {
    const perKind = {};
    for (const name of KINDS) {
      const kind = kinds[name];
      while (kind.times.length && kind.times[0] <= now - RATE_WINDOW_MS) kind.times.shift();
      const age = kind.at === null ? null : now - kind.at;
      perKind[name] = {
        count: kind.count,
        last: kind.last,
        ageMs: age,
        rateHz: kind.times.length / (RATE_WINDOW_MS / 1000),
        stale: age === null || age > STALE_MS[name],
      };
    }
    return {
      source,
      hello,
      counts: { ...counts, reasons: { ...counts.reasons } },
      rejectAgeMs: rejectedAt === null ? null : now - rejectedAt,
      ...perKind,
    };
  }
  return { receive, snapshot };
}

const REJECT_WINDOW_MS = 10_000;

/**
 * Phone-source health for the live viewer. `missing` means the channel is
 * gone or no hello has arrived. `degraded` means orientation or motion is
 * stale, or the panel rejected a message in the last REJECT_WINDOW_MS, so
 * one bad message does not mark the source for good. GPS is optional
 * indoors, so a
 * missing GPS fix alone does not degrade the source. Clocks stay on the
 * phone's `phone-perf` domain; this check uses desktop receipt age only.
 */
export function sourceHealth(snapshot, linkState) {
  if (linkState === 'closed' || !snapshot?.hello) return 'missing';
  const { rejectAgeMs, orientation, motion } = snapshot;
  const rejecting = rejectAgeMs !== null && rejectAgeMs <= REJECT_WINDOW_MS;
  if (rejecting || orientation.stale || motion.stale) return 'degraded';
  return 'healthy';
}

/** Heading of the device's top edge (+y) clockwise from north, in degrees. */
export function headingDeg([x, y, z, w]) {
  // Second column of the rotation matrix: device +y expressed in ENU.
  const east = 2 * (x * y - z * w);
  const north = 1 - 2 * (x * x + z * z);
  if (Math.hypot(east, north) < 1e-6) return null;
  return ((Math.atan2(east, north) * 180) / Math.PI + 360) % 360;
}

const STYLE = `
.vm-sensors{margin-top:1rem;padding:.75rem 1rem;border:1px solid #284351;border-radius:.8rem;background:#0d202c;font-size:.9rem}
.vm-sensors h2{font-size:1rem;margin:0 0 .4rem}
.vm-sensors dl{display:grid;grid-template-columns:max-content 1fr;gap:.2rem .9rem;margin:0}
.vm-sensors dt{font-weight:600}
.vm-sensors dd{margin:0;overflow-wrap:anywhere;font-variant-numeric:tabular-nums;color:#c5d7df}
.vm-sensors [data-stale="true"]{color:#f6c579}
`;

const fixed = (value, digits) => (value === null ? '—' : value.toFixed(digits));
const age = (ms) =>
  ms === null
    ? 'never'
    : ms < 1000
      ? `${Math.round(ms)} ms ago`
      : `${(ms / 1000).toFixed(1)} s ago`;

/**
 * Text-only panel inside `container`. attach(channel) starts listening to an
 * RTCDataChannel; detach() stops and hides the panel.
 */
export function createSensorView(container, { now = () => performance.now() } = {}) {
  if (!document.getElementById('vm-sensors-style')) {
    const style = document.createElement('style');
    style.id = 'vm-sensors-style';
    style.textContent = STYLE;
    document.head.append(style);
  }
  container.classList.add('vm-sensors');
  container.setAttribute('aria-label', 'Phone sensors');
  const heading = document.createElement('h2');
  heading.textContent = 'Phone sensors';
  const list = document.createElement('dl');
  const fields = {};
  for (const [key, label] of [
    ['gps', 'GPS'],
    ['orientation', 'Orientation'],
    ['motion', 'Motion'],
    ['screen', 'Screen'],
    ['health', 'Health'],
    ['link', 'Channel'],
  ]) {
    const term = document.createElement('dt');
    term.textContent = label;
    const value = document.createElement('dd');
    value.dataset.sensor = key;
    list.append(term, value);
    fields[key] = value;
  }
  container.replaceChildren(heading, list);
  container.hidden = true;

  let tracker;
  let channel;
  let timer;
  let state = 'idle';
  const onMessage = (event) => {
    tracker.receive(event.data, now());
  };
  const onOpen = () => {
    state = 'open';
    render();
  };
  const onClose = () => {
    state = 'closed';
    render();
  };

  function line(kind, snap, describe) {
    const item = snap[kind];
    const parts = [item.last ? describe(item.last) : 'no data'];
    if (kind !== 'screen') parts.push(`${item.rateHz.toFixed(1)} Hz`);
    parts.push(age(item.ageMs));
    if (item.stale && item.last) parts.push('STALE');
    fields[kind].textContent = parts.join(' · ');
    fields[kind].dataset.stale = String(item.stale);
    fields[kind].dataset.count = String(item.count);
  }
  function render() {
    if (!tracker) return;
    const snap = tracker.snapshot(now());
    line('gps', snap, (m) =>
      [
        `${m.lat_deg.toFixed(6)}, ${m.lon_deg.toFixed(6)}`,
        `±${fixed(m.h_acc_m, 1)} m`,
        m.alt_ellipsoid_m === null ? 'alt —' : `alt ${m.alt_ellipsoid_m.toFixed(1)} m (ellipsoid)`,
      ].join(' · '),
    );
    line('orientation', snap, (m) => {
      const heading = headingDeg(m.quat_xyzw);
      return [
        m.absolute ? 'absolute' : 'relative yaw',
        `${m.absolute ? 'heading' : 'yaw'} ${heading === null ? '—' : heading.toFixed(0) + '°'}`,
        `q [${m.quat_xyzw.map((c) => c.toFixed(3)).join(', ')}]`,
      ].join(' · ');
    });
    line('motion', snap, (m) => {
      const g = m.accel_incl_gravity_mps2 ?? m.accel_mps2;
      const gyro = m.gyro_rps;
      return [
        g ? `|a| ${Math.hypot(...g).toFixed(2)} m/s²` : 'accel —',
        gyro ? `|ω| ${Math.hypot(...gyro).toFixed(2)} rad/s` : 'gyro —',
      ].join(' · ');
    });
    line('screen', snap, (m) =>
      m.angle_deg === 90 || m.angle_deg === 270
        ? `landscape (${m.angle_deg}°)`
        : `portrait (${m.angle_deg}°)`,
    );
    const health = sourceHealth(snap, state);
    fields.health.textContent =
      health === 'healthy'
        ? 'healthy'
        : health === 'degraded'
          ? 'degraded: orientation or motion is stale, or messages are being rejected'
          : state === 'closed'
            ? 'missing: the phone channel is closed'
            : 'missing: waiting for the phone hello';
    fields.health.dataset.health = health;
    const c = snap.counts;
    fields.link.textContent = [
      state,
      `${c.accepted} accepted`,
      `${c.rejected} rejected`,
      `${c.gaps} lost (seq gaps)`,
    ].join(' · ');
    fields.link.dataset.accepted = String(c.accepted);
    fields.link.dataset.rejected = String(c.rejected);
    fields.link.dataset.gaps = String(c.gaps);
  }

  function detach() {
    clearInterval(timer);
    timer = undefined;
    channel?.removeEventListener('message', onMessage);
    channel?.removeEventListener('open', onOpen);
    channel?.removeEventListener('close', onClose);
    channel = undefined;
    container.hidden = true;
  }
  function attach(next) {
    detach();
    channel = next;
    tracker = createSensorTracker();
    state = next.readyState === 'open' ? 'open' : 'connecting';
    next.addEventListener('message', onMessage);
    next.addEventListener('open', onOpen);
    next.addEventListener('close', onClose);
    container.hidden = false;
    timer = setInterval(render, 250);
    render();
  }
  return { attach, detach, snapshot: () => tracker?.snapshot(now()) };
}
