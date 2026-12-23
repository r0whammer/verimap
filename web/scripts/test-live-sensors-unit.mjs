// Node checks for the live sensor contract: node scripts/test-live-sensors-unit.mjs
import assert from 'node:assert/strict';
import {
  MAX_MESSAGE_BYTES,
  createSensorSender,
  quatFromEuler,
  rotate,
  screenAngle,
  truncateChars,
} from '../public/live-sensors.mjs';
import {
  createSensorSetup,
  createSensorTracker,
  headingDeg,
  sourceHealth,
  validateSensorMessage,
} from '../public/live-sensors-view.mjs';

const close = (actual, expected, label) =>
  actual.forEach((value, i) =>
    assert.ok(Math.abs(value - expected[i]) < 1e-12, `${label}: ${actual}`),
  );
const H = Math.SQRT1_2;

// Known W3C angles. T_enu_from_device maps device axes (x right, y top edge,
// z out of the screen) into ENU (x east, y north, z up).
close(quatFromEuler(0, 0, 0), [0, 0, 0, 1], 'flat, top edge north');
close(quatFromEuler(90, 0, 0), [0, 0, H, H], 'alpha 90');
// alpha 90: turned counter-clockwise seen from above, so the top edge faces west.
close(rotate(quatFromEuler(90, 0, 0), [0, 1, 0]), [-1, 0, 0], 'alpha 90 top edge');
assert.equal(Math.round(headingDeg(quatFromEuler(90, 0, 0))), 270);
assert.equal(Math.round(headingDeg(quatFromEuler(0, 0, 0))), 0);
// beta 90: upright, top edge up, screen facing south (toward the user facing north).
close(rotate(quatFromEuler(0, 90, 0), [0, 1, 0]), [0, 0, 1], 'beta 90 top edge');
close(rotate(quatFromEuler(0, 90, 0), [0, 0, 1]), [0, -1, 0], 'beta 90 screen');
// gamma 90: rolled right, right edge down.
close(rotate(quatFromEuler(0, 0, 90), [1, 0, 0]), [0, 0, -1], 'gamma 90 right edge');
// Composition is Z then X' then Y'': alpha 90 then beta 90 puts the screen east.
const q = quatFromEuler(90, 90, 0);
close(rotate(q, [0, 1, 0]), [0, 0, 1], 'alpha 90 beta 90 top edge');
close(rotate(q, [0, 0, 1]), [1, 0, 0], 'alpha 90 beta 90 screen');
// Matches the matrix Rz(a) Rx(b) Ry(g) written out for arbitrary angles.
{
  const [a, b, g] = [30, -40, 25].map((d) => (d * Math.PI) / 180);
  const [ca, sa, cb, sb, cg, sg] = [
    Math.cos(a),
    Math.sin(a),
    Math.cos(b),
    Math.sin(b),
    Math.cos(g),
    Math.sin(g),
  ];
  const m = [
    [ca * cg - sa * sb * sg, -sa * cb, ca * sg + sa * sb * cg],
    [sa * cg + ca * sb * sg, ca * cb, sa * sg - ca * sb * cg],
    [-cb * sg, sb, cb * cg],
  ];
  const quat = quatFromEuler(30, -40, 25);
  for (let col = 0; col < 3; col++) {
    const axis = [0, 0, 0];
    axis[col] = 1;
    close(rotate(quat, axis), [m[0][col], m[1][col], m[2][col]], 'matrix column ' + col);
  }
  assert.ok(Math.abs(Math.hypot(...quat) - 1) < 1e-15);
  assert.ok(quat[3] >= 0);
}
// w >= 0 canonical sign even past 180 degrees.
assert.ok(quatFromEuler(359, 0, 0)[3] > 0);

// Code-point truncation never leaves a lone surrogate.
assert.equal(truncateChars('a😀b', 2), 'a😀');

// Sender: hello first, seq per sent message, throttling, back-pressure, size.
function fakeChannel() {
  return {
    readyState: 'open',
    bufferedAmount: 0,
    sent: [],
    send(text) {
      this.sent.push(text);
    },
  };
}
{
  const channel = fakeChannel();
  const sender = createSensorSender(channel, { originMs: 0 });
  const motion = {
    accel_mps2: [0, 0, 0],
    accel_incl_gravity_mps2: [0, 0, 9.81],
    gyro_rps: [0, 0, 0],
    interval_ms: 16,
  };
  assert.ok(sender.submit('motion', motion, 1000));
  assert.ok(!sender.submit('motion', motion, 1005)); // throttled, under 60 Hz spacing
  assert.ok(sender.submit('motion', motion, 1016.7));
  channel.bufferedAmount = 64 * 1024 + 1;
  assert.ok(!sender.submit('motion', motion, 1100)); // dropped
  const gps = {
    fix_unix_ms: '1765800000000',
    lat_deg: 51.5,
    lon_deg: -0.12,
    alt_ellipsoid_m: null,
    h_acc_m: 5,
    v_acc_m: null,
    heading_deg: null,
    speed_mps: null,
  };
  assert.ok(sender.submit('gps', gps, 1101)); // never dropped
  channel.bufferedAmount = 0;
  assert.ok(!sender.write({ pad: 'x'.repeat(MAX_MESSAGE_BYTES) }));
  assert.deepEqual(sender.stats.throttled, { motion: 1, orientation: 0 });
  assert.deepEqual(sender.stats.dropped, { motion: 1, orientation: 0 });
  assert.equal(sender.stats.oversize, 1);
  const messages = channel.sent.map((text) => JSON.parse(text));
  assert.deepEqual(
    messages.map((m) => m.kind),
    ['hello', 'motion', 'motion', 'gps'],
  );
  assert.deepEqual(
    messages.slice(1).map((m) => m.seq),
    ['0', '1', '2'],
  );
  assert.equal(messages[1].t_us, '1000000');
  assert.match(messages[0].source, /^[0-9a-f]{32}$/);
  // Everything the sender produces passes the desktop validator.
  const tracker = createSensorTracker();
  channel.sent.forEach((text, i) => assert.ok(tracker.receive(text, i), text));
  const snap = tracker.snapshot(10);
  assert.equal(snap.motion.count, 2);
  assert.equal(snap.gps.count, 1);
  assert.equal(snap.counts.gaps, 0);
}
// GPS before the channel opens is held and sent after hello.
{
  const channel = fakeChannel();
  channel.readyState = 'connecting';
  const listeners = {};
  channel.addEventListener = (type, fn) => (listeners[type] = fn);
  const sender = createSensorSender(channel, { originMs: 0 });
  sender.submit('orientation', { absolute: true, quat_xyzw: [0, 0, 0, 1] }, 5);
  sender.submit(
    'gps',
    {
      fix_unix_ms: '1',
      lat_deg: 0,
      lon_deg: 0,
      alt_ellipsoid_m: 1,
      h_acc_m: 1,
      v_acc_m: 1,
      heading_deg: 0,
      speed_mps: 0,
    },
    6,
  );
  channel.readyState = 'open';
  listeners.open();
  assert.deepEqual(
    channel.sent.map((t) => JSON.parse(t).kind),
    ['hello', 'gps'],
  );
  assert.equal(sender.stats.notOpen, 1);
}
// Samples captured before the hello's origin are not sent (Rust: before_hello).
{
  const channel = fakeChannel();
  const sender = createSensorSender(channel, { originMs: 100 });
  assert.ok(!sender.submit('orientation', { absolute: true, quat_xyzw: [0, 0, 0, 1] }, 99));
  assert.ok(sender.submit('orientation', { absolute: true, quat_xyzw: [0, 0, 0, 1] }, 100));
  const [hello, sample] = channel.sent.map((t) => JSON.parse(t));
  assert.equal(hello.t_us, '100000');
  assert.equal(sample.t_us, '100000');
  assert.equal(sender.stats.early, 1);
}

// Validator rejects.
const good =
  '{"v":1,"kind":"orientation","seq":"0","t_us":"5","absolute":false,"quat_xyzw":[0,0,0,1]}';
assert.ok(validateSensorMessage(good).ok);
for (const [data, reason] of [
  [new ArrayBuffer(4), 'not text'],
  ['x'.repeat(2049), 'too large'],
  ['{"v":1', 'not JSON'],
  ['[1]', 'not an object'],
  [good.replace('"v":1', '"v":2'), 'unsupported version'],
  [good.replace('orientation', 'toString'), 'unknown kind'],
  [good.replace('"absolute":false,', ''), 'wrong fields'],
  [good.replace('}', ',"extra":1}'), 'wrong fields'],
  [good.replace('"seq":"0"', '"seq":"01"'), 'bad seq'],
  [good.replace('"seq":"0"', '"seq":0'), 'bad seq'],
  [good.replace('"seq":"0"', '"seq":"18446744073709551616"'), 'bad seq'],
  [good.replace('[0,0,0,1]', '[0,0,0,2]'), 'bad quat_xyzw'],
  [good.replace('[0,0,0,1]', '[0,0,1]'), 'bad quat_xyzw'],
  [good.replace('false', '"no"'), 'bad absolute'],
  [
    '{"v":1,"kind":"gps","seq":"0","t_us":"0","fix_unix_ms":"0","lat_deg":91,"lon_deg":0,"alt_ellipsoid_m":null,"h_acc_m":1,"v_acc_m":null,"heading_deg":null,"speed_mps":null}',
    'bad lat_deg',
  ],
  [
    '{"v":1,"kind":"gps","seq":"0","t_us":"0","fix_unix_ms":"0","lat_deg":1,"lon_deg":0,"alt_ellipsoid_m":null,"h_acc_m":-1,"v_acc_m":null,"heading_deg":null,"speed_mps":null}',
    'bad h_acc_m',
  ],
  [
    '{"v":1,"kind":"motion","seq":"0","t_us":"0","accel_mps2":[1,2,1e400],"accel_incl_gravity_mps2":null,"gyro_rps":null,"interval_ms":16}',
    'bad accel_mps2',
  ],
  [
    '{"v":1,"kind":"hello","source":"ABC","clock":"phone-perf","wall_unix_ms":"1","t_us":"1","ua":""}',
    'bad source',
  ],
]) {
  assert.deepEqual(validateSensorMessage(data), { ok: false, reason }, String(data).slice(0, 80));
}
// Sequencing: before hello, duplicate, gap, new source resets.
{
  const tracker = createSensorTracker();
  const hello = (s) =>
    `{"v":1,"kind":"hello","source":"${s.repeat(32)}","clock":"phone-perf","wall_unix_ms":"1","t_us":"1","ua":"x"}`;
  const at = (seq) => good.replace('"seq":"0"', `"seq":"${seq}"`);
  assert.ok(!tracker.receive(good, 0));
  assert.ok(tracker.receive(hello('a'), 0));
  assert.ok(!tracker.receive(hello('a'), 0));
  assert.ok(tracker.receive(at(0), 0));
  assert.ok(!tracker.receive(at(0), 0));
  assert.ok(tracker.receive(at(3), 0));
  let snap = tracker.snapshot(1);
  assert.equal(snap.counts.gaps, 2);
  assert.deepEqual(snap.counts.reasons, {
    'before hello': 1,
    'duplicate hello': 1,
    'stale or duplicate seq': 1,
  });
  assert.equal(snap.orientation.count, 2);
  assert.equal(snap.orientation.stale, false);
  assert.equal(snap.orientation.rateHz, 1);
  snap = tracker.snapshot(2001);
  assert.equal(snap.orientation.stale, true);
  assert.equal(snap.orientation.rateHz, 0);
  assert.ok(tracker.receive(hello('b'), 3000));
  assert.ok(tracker.receive(at(0), 3000));
  assert.equal(tracker.snapshot(3000).orientation.count, 1);
}
// Desktop poses in a replayed recording are not rejected phone samples.
{
  const tracker = createSensorTracker();
  tracker.receive('{"v":1,"kind":"relative_pose","source":"desktop-vio:frame-tap"}', 0);
  assert.equal(tracker.snapshot(0).counts.rejected, 0);
  tracker.receive('{"v":1,"kind":"other"}', 0);
  assert.equal(tracker.snapshot(0).counts.rejected, 1);
}
// Phone-source health uses receipt age and rejects, not GPS indoors.
{
  const tracker = createSensorTracker();
  const hello = `{"v":1,"kind":"hello","source":"${'c'.repeat(32)}","clock":"phone-perf","wall_unix_ms":"1","t_us":"1","ua":"x"}`;
  assert.equal(sourceHealth(tracker.snapshot(0), 'connecting'), 'missing');
  assert.ok(tracker.receive(hello, 0));
  assert.equal(sourceHealth(tracker.snapshot(0), 'open'), 'degraded');
  const orientation = `{"v":1,"kind":"orientation","seq":"0","t_us":"2","absolute":false,"quat_xyzw":[0,0,0,1]}`;
  const motion = `{"v":1,"kind":"motion","seq":"1","t_us":"3","accel_mps2":[0,0,0],"accel_incl_gravity_mps2":null,"gyro_rps":null,"interval_ms":16}`;
  assert.ok(tracker.receive(orientation, 10));
  assert.ok(tracker.receive(motion, 10));
  assert.equal(sourceHealth(tracker.snapshot(10), 'open'), 'healthy');
  assert.equal(sourceHealth(tracker.snapshot(2011), 'open'), 'degraded');
  assert.equal(sourceHealth(tracker.snapshot(10), 'closed'), 'missing');
  // One bad message degrades the source for ten seconds, not for good.
  tracker.receive('not JSON', 20);
  assert.equal(sourceHealth(tracker.snapshot(20), 'open'), 'degraded');
  const at = (kind, seq) =>
    kind.replace(/"seq":"\d+","t_us":"\d+"/, `"seq":"${seq}","t_us":"${seq + 2}"`);
  assert.ok(tracker.receive(at(orientation, 2), 10_020));
  assert.ok(tracker.receive(at(motion, 3), 10_020));
  assert.equal(sourceHealth(tracker.snapshot(10_020), 'open'), 'degraded');
  assert.equal(sourceHealth(tracker.snapshot(10_021), 'open'), 'healthy');
}
// A pause is sequenced even under back-pressure. A recording or map
// started mid-stream keeps the boundary, without a stale screen angle.
{
  const channel = fakeChannel();
  const sender = createSensorSender(channel, { originMs: 0 });
  sender.submit('screen', { angle_deg: 90 }, 1);
  channel.bufferedAmount = 1_000_000;
  sender.submit('visibility', { state: 'paused' }, 2);
  sender.submit('visibility', { state: 'resumed' }, 12);
  sender.submit('screen', { angle_deg: 0 }, 13);
  const tracker = createSensorTracker();
  const setup = createSensorSetup();
  for (const text of channel.sent) {
    assert.ok(tracker.receive(text, 0));
    setup.receive(text);
  }
  assert.deepEqual(setup.messages(), [channel.sent[0], ...channel.sent.slice(2)]);
  assert.deepEqual(setup.mapMessages(), [channel.sent[0], channel.sent.at(-1)]);
  const transition = (state, t_us) =>
    JSON.stringify({ v: 1, kind: 'visibility', seq: '4', t_us, state });
  assert.ok(!tracker.receive(transition('hidden', '15000'), 1));
  // The wire panel counts a structurally valid repeated resume. Only
  // Rust decides whether it is a valid boundary.
  assert.ok(tracker.receive(transition('resumed', '10000'), 1));
  assert.equal(tracker.snapshot(1).screen.count, 0);
  const escaped = '{"v":1,"kind":"visib\\u0069lity","seq":"5","t_us":"16000","state":"paused"}';
  assert.equal(setup.receive(escaped), 'paused');
}
// Geolocation timestamps can lag Date.now(). Use only successful sends,
// including the newest fix if callbacks arrive out of order.
{
  const channel = fakeChannel();
  const sender = createSensorSender(channel, { originMs: 0 });
  const fix = (ms) => sender.submit('gps', { fix_unix_ms: String(ms) }, 10);
  const pause = () => sender.submit('visibility', { state: 'paused' }, 10);
  const resume = () => sender.submit('visibility', { state: 'resumed' }, 10);
  pause();
  resume();
  assert.ok(fix(0));
  assert.ok(fix(100));
  assert.ok(fix(98));
  const send = channel.send;
  channel.send = () => {
    throw Error('send failed');
  };
  assert.ok(!fix(200));
  channel.send = send;
  pause();
  resume();
  assert.ok(!fix(99));
  assert.ok(!fix(100));
  assert.ok(fix(101));
  assert.ok(fix(101)); // The fence stays fixed until the next pause.
  pause();
  resume();
  assert.ok(!fix(101));
  assert.ok(fix(102));
  assert.deepEqual(
    channel.sent.slice(1).map((m) => JSON.parse(m).seq),
    Array.from({ length: 12 }, (_, i) => String(i)),
  );
}
console.log('Live sensor contract checks passed');

// Screen rotation: snapped W3C angle, held until open, validated on desktop.
{
  const saved = Object.getOwnPropertyDescriptor(globalThis, 'screen');
  const angleOf = (angle) => {
    Object.defineProperty(globalThis, 'screen', {
      value: { orientation: { angle } },
      configurable: true,
    });
    return screenAngle();
  };
  assert.equal(angleOf(0), 0);
  assert.equal(angleOf(90), 90);
  assert.equal(angleOf(270), 270);
  assert.equal(angleOf(-90), 270);
  assert.equal(angleOf(360), 0);
  assert.equal(angleOf(undefined), null);
  if (saved) Object.defineProperty(globalThis, 'screen', saved);
  else delete globalThis.screen;

  const channel = fakeChannel();
  channel.readyState = 'connecting';
  const listeners = {};
  channel.addEventListener = (type, fn) => (listeners[type] = fn);
  const sender = createSensorSender(channel, { originMs: 0 });
  sender.submit('screen', { angle_deg: 0 }, 3);
  sender.submit('screen', { angle_deg: 90 }, 8); // newest replaces the held one
  sender.submit(
    'gps',
    {
      fix_unix_ms: '1',
      lat_deg: 1,
      lon_deg: 2,
      alt_ellipsoid_m: null,
      h_acc_m: 4,
      v_acc_m: null,
      heading_deg: null,
      speed_mps: null,
    },
    6,
  );
  channel.readyState = 'open';
  listeners.open();
  const sent = channel.sent.map((t) => JSON.parse(t));
  assert.deepEqual(
    sent.map((m) => [m.kind, m.seq, m.angle_deg]),
    [
      ['hello', undefined, undefined],
      ['gps', '0', undefined],
      ['screen', '1', 90],
    ],
  );
  const tracker = createSensorTracker();
  channel.sent.forEach((text, i) => assert.ok(tracker.receive(text, i), text));
  assert.equal(tracker.snapshot(10).screen.last.angle_deg, 90);
  assert.equal(tracker.snapshot(1e9).screen.stale, false);

  const screen = (angle) =>
    JSON.stringify({ v: 1, kind: 'screen', seq: '0', t_us: '1', angle_deg: angle });
  for (const angle of [0, 90, 180, 270]) assert.ok(validateSensorMessage(screen(angle)).ok);
  for (const angle of [45, 90.5, 360, -90, '90', null])
    assert.ok(!validateSensorMessage(screen(angle)).ok, String(angle));
}
console.log('Screen rotation checks passed');
