/* global DeviceMotionEvent, DeviceOrientationEvent */
// Phone side of the `verimap-sensors` data channel, message contract v1.
// See docs/live-sensors.md for fields, units, frames, clocks, rates and bounds.

export const SENSOR_CHANNEL = 'verimap-sensors';
export const SENSOR_VERSION = 1;
export const MAX_MESSAGE_BYTES = 2048;
export const UA_MAX_CHARS = 200;
// Nominal caps. The minimum spacing is one period minus 1 ms so that a
// device firing at exactly 60 Hz is not throttled by timestamp jitter.
export const MOTION_MAX_HZ = 60;
export const ORIENTATION_MAX_HZ = 30;
// Back-pressure: drop a sample of this kind while the channel holds more than
// this many unsent bytes. Motion goes first; GPS and hello are never dropped.
export const MOTION_BUFFER_LIMIT = 64 * 1024;
export const ORIENTATION_BUFFER_LIMIT = 256 * 1024;
// A sensor that has produced no usable event this long after start is
// reported as unavailable on the phone page.
export const SENSOR_DETECT_MS = 4000;

const DEG = Math.PI / 180;
const encoder = new TextEncoder();
export const byteLength = (text) => encoder.encode(text).length;

// Hamilton product, quaternions as [x, y, z, w].
function multiply([ax, ay, az, aw], [bx, by, bz, bw]) {
  return [
    aw * bx + ax * bw + ay * bz - az * by,
    aw * by - ax * bz + ay * bw + az * bx,
    aw * bz + ax * by - ay * bx + az * bw,
    aw * bw - ax * bx - ay * by - az * bz,
  ];
}

/**
 * W3C DeviceOrientation angles (degrees, intrinsic Z-X'-Y'') to the unit
 * quaternion T_enu_from_device = Rz(alpha) * Rx(beta) * Ry(gamma), [x, y, z, w],
 * normalised with w >= 0. Rotating a device-frame vector by it gives ENU.
 */
export function quatFromEuler(alpha, beta, gamma) {
  const axis = (index, degrees) => {
    const q = [0, 0, 0, Math.cos((degrees * DEG) / 2)];
    q[index] = Math.sin((degrees * DEG) / 2);
    return q;
  };
  const q = multiply(multiply(axis(2, alpha), axis(0, beta)), axis(1, gamma));
  const scale = (q[3] < 0 ? -1 : 1) / Math.hypot(...q);
  return q.map((c) => c * scale + 0);
}

/** Rotate vector v by unit quaternion q (used by tests and documentation). */
export function rotate(q, [x, y, z]) {
  const [qx, qy, qz, qw] = q;
  const r = multiply(multiply(q, [x, y, z, 0]), [-qx, -qy, -qz, qw]);
  return r.slice(0, 3);
}

/** Phone-perf clock: integer microseconds since performance.timeOrigin. */
export const microseconds = (ms) => String(Math.max(0, Math.round(ms * 1000)));

function randomHex(bytes) {
  return Array.from(crypto.getRandomValues(new Uint8Array(bytes)), (b) =>
    b.toString(16).padStart(2, '0'),
  ).join('');
}

/** Truncate by Unicode code point so the JSON never contains a lone surrogate. */
export const truncateChars = (text, max) =>
  Array.from(String(text ?? ''))
    .slice(0, max)
    .join('');

/**
 * Bounded, throttled sender for one stream. `channel` is an RTCDataChannel (or
 * anything with send, readyState, bufferedAmount and addEventListener).
 */
export function createSensorSender(channel, options = {}) {
  const limits = {
    motion: options.motionBufferLimit ?? MOTION_BUFFER_LIMIT,
    orientation: options.orientationBufferLimit ?? ORIENTATION_BUFFER_LIMIT,
  };
  const minGap = { motion: 1000 / MOTION_MAX_HZ - 1, orientation: 1000 / ORIENTATION_MAX_HZ - 1 };
  const last = {};
  const stats = {
    sent: { hello: 0, gps: 0, orientation: 0, motion: 0, screen: 0, visibility: 0 },
    dropped: { motion: 0, orientation: 0 },
    throttled: { motion: 0, orientation: 0 },
    notOpen: 0,
    early: 0,
    oversize: 0,
    errors: 0,
  };
  const source = randomHex(16);
  // The hello marks the stream origin on the phone-perf clock. Samples
  // captured before it are refused by the Rust ingest (before_hello), so the
  // origin is fixed here, before any sensor listener starts, not when the
  // channel opens.
  const originMs = options.originMs ?? performance.now(); // option for tests
  const originWallMs = Date.now();
  // A sender outlives individual geolocation watches. Only a successful
  // send advances the high-water mark, including a buffered fix sent on open.
  let newestFix = -1n;
  let fixFence = -1n;
  let seq = 0n;
  let helloSent = false;
  // GPS and screen messages are never dropped: the newest of each is held
  // until the channel opens.
  const pending = new Map();

  function write(message) {
    const text = JSON.stringify(message);
    if (byteLength(text) > MAX_MESSAGE_BYTES) {
      stats.oversize++;
      return false;
    }
    try {
      channel.send(text);
      return true;
    } catch {
      stats.errors++;
      return false;
    }
  }
  function hello() {
    if (helloSent) return true;
    helloSent = write({
      v: SENSOR_VERSION,
      kind: 'hello',
      source,
      clock: 'phone-perf',
      wall_unix_ms: String(originWallMs),
      t_us: microseconds(originMs),
      ua: truncateChars(globalThis.navigator?.userAgent, UA_MAX_CHARS),
    });
    if (helloSent) stats.sent.hello++;
    return helloSent;
  }
  function submit(kind, fields, tMs) {
    const fix = kind === 'gps' ? BigInt(fields.fix_unix_ms) : undefined;
    if (fix !== undefined && fix <= fixFence) return false;
    if (tMs < originMs) {
      stats.early++;
      return false;
    }
    if (channel.readyState !== 'open' || !hello()) {
      if (kind === 'gps' || kind === 'screen') pending.set(kind, [fields, tMs]);
      else stats.notOpen++;
      return false;
    }
    if (kind in minGap) {
      const previous = last[kind];
      if (previous !== undefined && tMs >= previous && tMs - previous < minGap[kind]) {
        stats.throttled[kind]++;
        return false;
      }
      if (channel.bufferedAmount > limits[kind]) {
        stats.dropped[kind]++;
        return false;
      }
    }
    const message = {
      v: SENSOR_VERSION,
      kind,
      seq: String(seq),
      t_us: microseconds(tMs),
      ...fields,
    };
    if (!write(message)) return false;
    seq++;
    if (fix !== undefined && fix > newestFix) newestFix = fix;
    if (kind === 'visibility') {
      if (fields.state === 'paused') fixFence = newestFix;
      delete last.motion;
      delete last.orientation;
    }
    last[kind] = tMs;
    stats.sent[kind]++;
    return true;
  }
  function onOpen() {
    if (!hello()) return;
    const held = [...pending].sort((a, b) => a[1][1] - b[1][1]);
    pending.clear();
    for (const [kind, [fields, tMs]] of held) submit(kind, fields, tMs);
  }
  channel.addEventListener?.('open', onOpen);
  if (channel.readyState === 'open') onOpen();
  return { source, stats, submit, write };
}

const vector = (v) => {
  const values = v ? [v.x, v.y, v.z] : [];
  return values.length && values.every(Number.isFinite) ? values : null;
};
const optional = (value) => (Number.isFinite(value) ? value : null);

/**
 * Ask for motion/orientation permission where the browser requires it (iOS
 * Safari). Call synchronously from the user gesture, before any await.
 */
export function requestMotionPermission() {
  const asks = [globalThis.DeviceMotionEvent, globalThis.DeviceOrientationEvent]
    .filter((type) => typeof type?.requestPermission === 'function')
    .map((type) => type.requestPermission().catch(() => 'denied'));
  if (!asks.length) return Promise.resolve('granted');
  return Promise.all(asks).then((results) =>
    results.every((result) => result === 'granted') ? 'granted' : 'denied',
  );
}

async function permissionState(name) {
  try {
    return (await navigator.permissions.query({ name })).state;
  } catch {
    return 'unknown';
  }
}

/**
 * Collect devicemotion, deviceorientation(absolute) and geolocation and hand
 * them to `sender`. Never throws for a missing or denied sensor: the state is
 * reported through `onState` and `snapshot()` instead.
 */
export function startPhoneSensors({
  sender,
  permission = Promise.resolve('granted'),
  onState,
  resumedAt,
}) {
  const state = {
    motion: 'waiting',
    orientation: 'waiting',
    gps: 'waiting',
    gpsAccuracy: null,
    screen: 'waiting',
    screenAngle: null,
  };
  let stopped = false;
  let absoluteSeen = false;
  let lastMotionMs;
  let watch;
  const snapshot = () => ({ ...state, stats: sender.stats });
  const set = (kind, value) => {
    if (stopped || state[kind] === value) return;
    state[kind] = value;
    onState?.(snapshot());
  };
  // DOM event timeStamp shares performance.now()'s origin in current
  // browsers. Fall back to handling time when it is missing or implausible.
  const eventTime = (event) => {
    const now = performance.now();
    const t = event?.timeStamp;
    return Number.isFinite(t) && t > 0 && t <= now + 1000 && t >= now - 60000 ? t : now;
  };

  function onMotion(event) {
    if (resumedAt !== undefined && event.timeStamp <= resumedAt) return;
    const rate = event.rotationRate;
    const gyro =
      rate && [rate.beta, rate.gamma, rate.alpha].every(Number.isFinite)
        ? [rate.beta * DEG, rate.gamma * DEG, rate.alpha * DEG]
        : null;
    const accel = vector(event.acceleration);
    const gravity = vector(event.accelerationIncludingGravity);
    if (!accel && !gravity && !gyro) {
      if (state.motion === 'waiting') set('motion', 'unavailable');
      return;
    }
    set('motion', 'active');
    // The Rust ingest requires 0 < interval_ms <= 1000. Use the browser's
    // interval, else the gap since the previous motion event; skip the
    // sample when neither is known (normally only the first one).
    const t = eventTime(event);
    const gap = lastMotionMs === undefined ? NaN : t - lastMotionMs;
    lastMotionMs = t;
    const interval = [event.interval, gap].find((x) => Number.isFinite(x) && x > 0 && x <= 1000);
    if (interval === undefined) return;
    sender.submit(
      'motion',
      {
        accel_mps2: accel,
        accel_incl_gravity_mps2: gravity,
        gyro_rps: gyro,
        interval_ms: interval,
      },
      t,
    );
  }
  function orientation(event, absoluteEvent) {
    if (resumedAt !== undefined && event.timeStamp <= resumedAt) return;
    const { alpha, beta, gamma } = event;
    if (![alpha, beta, gamma].every(Number.isFinite)) {
      if (state.orientation === 'waiting') set('orientation', 'unavailable');
      return;
    }
    const absolute = absoluteEvent || event.absolute === true;
    if (absolute) absoluteSeen = true;
    else if (absoluteSeen) return;
    set('orientation', absolute ? 'absolute' : 'relative');
    sender.submit(
      'orientation',
      { absolute, quat_xyzw: quatFromEuler(alpha, beta, gamma) },
      eventTime(event),
    );
  }
  const onAbsolute = (event) => orientation(event, true);
  const onRelative = (event) => orientation(event, false);

  // A callback from an old watch may already be queued when clearWatch runs.
  function onPosition(position) {
    if (stopped) return;
    const t = performance.now();
    const c = position.coords;
    if (
      !Number.isFinite(c.latitude) ||
      !Number.isFinite(c.longitude) ||
      !(c.accuracy > 0) ||
      !Number.isFinite(position.timestamp)
    )
      return;
    state.gpsAccuracy = c.accuracy;
    if (state.gps === 'active') onState?.(snapshot());
    set('gps', 'active');
    sender.submit(
      'gps',
      {
        fix_unix_ms: String(Math.max(0, Math.round(position.timestamp))),
        lat_deg: c.latitude,
        lon_deg: c.longitude,
        alt_ellipsoid_m: optional(c.altitude),
        h_acc_m: c.accuracy,
        v_acc_m: c.altitudeAccuracy > 0 ? c.altitudeAccuracy : null,
        heading_deg: Number.isFinite(c.heading) ? ((c.heading % 360) + 360) % 360 : null,
        speed_mps: optional(c.speed),
      },
      t,
    );
  }
  function onPositionError(error) {
    if (state.gps === 'active' && error.code === 3) return;
    set('gps', error.code === 1 ? 'denied' : error.code === 3 ? 'timeout' : 'unavailable');
  }

  // Browsers rotate camera frames with the screen, so the desktop needs the
  // W3C screen angle to know the image axes (docs/live-sensors.md). Sent at
  // start and on every change, never throttled or dropped.
  let lastAngle;
  function onScreen() {
    const angle = screenAngle();
    if (angle === null) {
      set('screen', 'unavailable');
      return;
    }
    if (angle === lastAngle) return;
    lastAngle = angle;
    state.screenAngle = angle;
    if (state.screen === 'active') onState?.(snapshot());
    set('screen', 'active');
    sender.submit('screen', { angle_deg: angle }, performance.now());
  }
  const screenOrientation = globalThis.screen?.orientation;
  if (screenOrientation?.addEventListener) screenOrientation.addEventListener('change', onScreen);
  else globalThis.addEventListener?.('orientationchange', onScreen);
  onScreen();

  const geolocation = globalThis.navigator?.geolocation;
  if (geolocation) {
    watch = geolocation.watchPosition(onPosition, onPositionError, {
      enableHighAccuracy: true,
      maximumAge: 0,
      timeout: 30000,
    });
  } else set('gps', 'unavailable');

  const detect = setTimeout(() => {
    if (state.motion === 'waiting') set('motion', 'unavailable');
    if (state.orientation === 'waiting') set('orientation', 'unavailable');
  }, SENSOR_DETECT_MS);

  void (async () => {
    const granted = (await permission) === 'granted';
    const accelerometer = await permissionState('accelerometer');
    if (stopped) return;
    if (!granted || accelerometer === 'denied') {
      set('motion', 'denied');
      set('orientation', 'denied');
      return;
    }
    if (typeof DeviceMotionEvent === 'undefined') set('motion', 'unavailable');
    else globalThis.addEventListener('devicemotion', onMotion);
    if (typeof DeviceOrientationEvent === 'undefined') set('orientation', 'unavailable');
    else {
      globalThis.addEventListener('deviceorientationabsolute', onAbsolute);
      globalThis.addEventListener('deviceorientation', onRelative);
    }
  })();

  return {
    snapshot,
    stop() {
      stopped = true;
      clearTimeout(detect);
      if (watch !== undefined) geolocation.clearWatch(watch);
      globalThis.removeEventListener('devicemotion', onMotion);
      globalThis.removeEventListener('deviceorientationabsolute', onAbsolute);
      globalThis.removeEventListener('deviceorientation', onRelative);
      if (screenOrientation?.removeEventListener)
        screenOrientation.removeEventListener('change', onScreen);
      else globalThis.removeEventListener?.('orientationchange', onScreen);
    },
  };
}

/** W3C screen angle snapped to 0, 90, 180 or 270, or null if unknown. */
export function screenAngle() {
  const angle = globalThis.screen?.orientation?.angle ?? globalThis.orientation;
  if (!Number.isFinite(angle)) return null;
  return (((Math.round(angle / 90) * 90) % 360) + 360) % 360;
}

/** Plain words for a screen angle. */
export const screenName = (angle) =>
  angle === 90 || angle === 270
    ? 'landscape'
    : angle === 180
      ? 'portrait (upside down)'
      : 'portrait';

/** Plain-text lines describing sensor state for the phone page. */
export function describeSensors({
  motion,
  orientation,
  gps,
  gpsAccuracy,
  screen,
  screenAngle: angle,
  stats,
}) {
  const lines = [
    {
      waiting: 'GPS: waiting for a fix…',
      active: `GPS: fix ±${Math.round(gpsAccuracy ?? 0)} m`,
      denied: 'GPS denied (optional: indoor maps work without it).',
      timeout: 'GPS: no fix yet (optional indoors).',
      unavailable: 'GPS unavailable.',
    }[gps],
    {
      waiting: 'Motion: waiting…',
      active: 'Motion: sending',
      denied: 'Motion sensors denied. Allow the Sensors permission for the browser.',
      unavailable: 'No motion sensors.',
    }[motion],
    {
      waiting: 'Orientation: waiting…',
      absolute: 'Orientation: sending (compass-referenced)',
      relative: 'Orientation: sending (relative, no compass)',
      denied: 'Orientation denied. Allow the Sensors permission for the browser.',
      unavailable: 'No orientation sensor.',
    }[orientation],
    {
      waiting: 'Screen: checking rotation…',
      active: `Screen: ${screenName(angle)} (${angle}°)`,
      unavailable: 'Screen rotation unknown; assuming portrait.',
    }[screen],
  ];
  const dropped = stats.dropped.motion + stats.dropped.orientation;
  if (dropped)
    lines.push(
      `Slow link: dropped ${stats.dropped.motion} motion, ${stats.dropped.orientation} orientation samples.`,
    );
  if (stats.errors || stats.oversize) lines.push(`Send errors: ${stats.errors + stats.oversize}.`);
  return lines;
}
