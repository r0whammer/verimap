// Steps of the guided phone test and the rules that decide them
// (docs/phone-test.md). No DOM here: phone-test.mjs draws the steps.
import { screenName } from './live-sensors.mjs';

export const STILL_MS = 10_000;
export const LOCK_MS = 5000;
/** Mean rotation above this while "still" means the phone was moving. */
export const STILL_MAX_RPS = 0.15;
const LOCK_SETTLE_MS = 3000;
const MIN_MOTION = 50;
const MIN_ORIENTATION = 20;

const pass = (detail = '') => ({ status: 'pass', detail });

/**
 * `kind` decides the controls:
 *   auto      check(probe) returns a result once the phone shows it
 *   question  the person answers Pass or Fail
 *   timed     runs for STILL_MS after Start, then finish(probe) decides
 *   walk      runs from Start to Done, with a distance
 * `waiting(probe)` explains what is missing so far.
 */
export const STEPS = [
  {
    id: 'connect',
    kind: 'auto',
    title: 'Connect to the desktop',
    text: 'Keep this page open. This step passes by itself when video is connected.',
    check: ({ status }) => (status === 'Live' ? pass() : undefined),
    waiting: ({ status }) => status ?? 'Connecting…',
  },
  {
    id: 'desktop-video',
    kind: 'question',
    title: 'Check the desktop video',
    text: 'Move the phone a little. Does the picture on the desktop follow it?',
  },
  {
    id: 'sensors',
    kind: 'auto',
    title: 'Motion sensors',
    text: 'Tilt the phone gently until this step passes.',
    check({ sensors }) {
      const { motion, orientation } = sensors?.stats.sent ?? {};
      if (!(motion >= MIN_MOTION && orientation >= MIN_ORIENTATION)) return undefined;
      return pass(
        sensors.orientation === 'absolute' ? 'Compass-referenced' : 'Relative, no compass',
      );
    },
    waiting({ sensors }) {
      const off = ['denied', 'unavailable'];
      if (off.includes(sensors?.motion) || off.includes(sensors?.orientation))
        return 'No sensor data. Allow the Sensors permission for this browser in Android settings. To retry, reload this page and scan again.';
      return 'Waiting for sensor data…';
    },
  },
  {
    id: 'gps',
    kind: 'auto',
    title: 'GPS',
    text: 'Optional indoors. Skip this step if no fix arrives.',
    check: ({ sensors }) =>
      sensors?.gps === 'active' ? pass(`Fix ±${Math.round(sensors.gpsAccuracy)} m`) : undefined,
    waiting: ({ sensors }) =>
      sensors?.gps === 'denied' ? 'Location is blocked for this site.' : 'Waiting for a fix…',
  },
  {
    id: 'landscape',
    kind: 'auto',
    title: 'Rotate to landscape',
    text: 'Turn the phone on its side. Auto-rotate must be on.',
    check: ({ sensors }) =>
      [90, 270].includes(sensors?.screenAngle) ? pass(`${sensors.screenAngle}°`) : undefined,
    waiting: ({ sensors }) => `Screen is ${screenName(sensors?.screenAngle)}.`,
  },
  {
    id: 'portrait',
    kind: 'auto',
    title: 'Rotate back to portrait',
    text: 'Hold the phone upright again.',
    check: ({ sensors }) => (sensors?.screenAngle === 0 ? pass() : undefined),
    waiting: ({ sensors }) => `Screen is ${screenName(sensors?.screenAngle)}.`,
  },
  {
    id: 'still',
    kind: 'timed',
    title: 'Hold still',
    text: 'Hold the phone at chest height and tilt it down so the floor fills most of the picture. Tap Start, then hold still for 10 seconds.',
    finish({ gyroRps }) {
      if (gyroRps === undefined)
        return { status: 'fail', detail: 'No rotation data arrived while still' };
      const detail = `Mean rotation ${gyroRps.toFixed(2)} rad/s`;
      return gyroRps <= STILL_MAX_RPS
        ? pass(detail)
        : { status: 'fail', detail: detail + ', the phone was moving' };
    },
  },
  {
    id: 'walk',
    kind: 'walk',
    title: 'Walk a measured line',
    text: 'Measure a straight line on a clear floor. Stand at one end with the camera still pointing down at the floor ahead. Tap Start, walk to the other end, stop, then tap Done.',
  },
  {
    id: 'lock',
    kind: 'auto',
    title: 'Lock and unlock',
    text: 'Lock the phone, wait 10 seconds, then unlock it and return to this page.',
    check({ status, ended, lock, now }) {
      const locked = lock?.pausedMs !== undefined;
      if (ended !== undefined)
        return { status: 'fail', detail: (locked ? 'After locking: ' : '') + ended };
      if (!locked || lock.resumedMs === undefined) return undefined;
      const gap = lock.resumedMs - lock.pausedMs;
      if (gap < LOCK_MS || status !== 'Live' || now - lock.resumedMs < LOCK_SETTLE_MS)
        return undefined;
      return pass(`Resumed after ${(gap / 1000).toFixed(1)} s`);
    },
    waiting({ status, lock }) {
      if (lock?.resumedMs === undefined) return 'Waiting for you to lock the phone…';
      if (lock.resumedMs - lock.pausedMs < LOCK_MS)
        return 'That was under 5 seconds. Lock it again for longer.';
      return status === 'Live' ? 'Checking the connection…' : (status ?? 'Reconnecting…');
    },
  },
];

/** Mean rotation rate from motion messages, for the still step. */
export function createGyroMean() {
  let total = 0;
  let count = 0;
  return {
    add(text) {
      if (typeof text !== 'string' || !text.includes('"kind":"motion"')) return;
      const rate = JSON.parse(text).gyro_rps;
      if (!rate) return;
      total += Math.hypot(...rate);
      count += 1;
    },
    mean: () => (count ? total / count : undefined),
  };
}

/** The distance typed for the walk step, or undefined if unusable. */
export function walkDistance(text) {
  const value = Number(String(text).trim().replace(',', '.'));
  return value >= 1 && value <= 100 ? value : undefined;
}
