// Visual odometry spike (docs/live-vo.md): pure math, the estimator's
// message contract, and a synthetic rendered walk with known motion whose
// estimated path must stay within the documented error bound.
import assert from 'node:assert/strict';
import {
  VO_SOURCE,
  buildPyramid,
  createEstimator,
  detectCorners,
  floorPoint,
  grayFrom,
  matrixQuat,
  createTurnTracker,
  orientationAt,
  quatMatrix,
  slerp,
  solveMotion,
  solveTranslation,
  trackPoint,
} from '../public/live-vo.mjs';
import { cameraQuat, cameraRotation, pinhole, renderFrame, walkPath } from './live-vo-synth.mjs';
import { VO_HOLD_MS, createVoController, voSummary } from '../public/live-vo-client.mjs';

const close = (a, b, eps, label) =>
  assert.ok(Math.abs(a - b) <= eps, `${label ?? ''} ${a} vs ${b} (±${eps})`);

// Quaternions: matrix round trip, identity, slerp midpoint and shortest arc.
const q = matrixQuat(cameraRotation(30, 40, 5));
quatMatrix(q).forEach((v, i) => close(v, cameraRotation(30, 40, 5)[i], 1e-9, 'round trip'));
assert.deepEqual(quatMatrix([0, 0, 0, 1]), [1, 0, 0, 0, 1, 0, 0, 0, 1]);
for (const [h, p, r] of [
  [0, 0, 0],
  [180, 10, 0],
  [90, -80, 170],
  [270, 85, -90],
]) {
  const m = cameraRotation(h, p, r);
  quatMatrix(matrixQuat(m)).forEach((v, i) => close(v, m[i], 1e-9, `quat ${h},${p},${r}`));
}
const yaw = (deg) => [0, 0, Math.sin((deg * Math.PI) / 360), Math.cos((deg * Math.PI) / 360)];
slerp(yaw(0), yaw(40), 0.5).forEach((v, i) => close(v, yaw(20)[i], 1e-9, 'slerp'));
slerp(
  yaw(10),
  yaw(30).map((v) => -v),
  0.5,
).forEach((v, i) => close(v, yaw(20)[i], 1e-9, 'shortest arc'));
slerp(yaw(10), yaw(10.01), 0.5).forEach((v, i) => close(v, yaw(10.005)[i], 1e-9, 'near'));

// Camera orientation lookup: interpolate inside a bracket, hold a nearby
// sample, otherwise nothing.
const samples = [
  { tUs: 1_000_000, q: yaw(0) },
  { tUs: 1_200_000, q: yaw(20) },
  { tUs: 2_000_000, q: yaw(40) },
];
assert.deepEqual(orientationAt(samples, 1_000_000), { q: yaw(0), held: false });
const mid = orientationAt(samples, 1_100_000);
assert.equal(mid.held, false);
mid.q.forEach((v, i) => close(v, yaw(10)[i], 1e-9, 'bracket'));
assert.deepEqual(orientationAt(samples, 1_250_000), { q: yaw(20), held: true }, 'gap too wide');
assert.deepEqual(orientationAt(samples, 1_950_000), { q: yaw(40), held: true });
assert.deepEqual(orientationAt(samples, 2_050_000), { q: yaw(40), held: true }, 'after newest');
assert.deepEqual(orientationAt(samples, 950_000), { q: yaw(0), held: true }, 'before oldest');
assert.equal(orientationAt(samples, 1_500_000), null);
assert.equal(orientationAt([], 1), null);
assert.equal(orientationAt(samples, 2_200_000), null);

// The gyro shows whether the phone turned after its last orientation.
{
  const track = (rate, { from = 0, to = 5000, skip = () => false } = {}, turns) => {
    turns ??= createTurnTracker();
    const marks = {};
    for (let ms = from; ms <= to; ms += 20) {
      if (!skip(ms)) turns.add({ t_us: String(ms * 1000), gyro_rps: rate(ms) });
      marks[ms] = turns.at(ms * 1000);
    }
    return (a, b) => turns.unturned(marks[a], marks[b]);
  };
  const still = track(() => [0.001, 0, 0]);
  assert.equal(still(100, 5000), true, 'long after the kept motion samples');
  assert.equal(track((ms) => [0.05 * Math.sin(ms / 50), 0, 0])(100, 5000), true, 'tremor');
  const slow = track(() => [0, 0.02, 0]);
  assert.equal(slow(100, 900), true);
  assert.equal(slow(100, 1100), false, 'a slow turn adds up');
  const gap = track(() => [0, 0, 0], { skip: (ms) => ms > 1000 && ms < 1200 });
  assert.equal(gap(100, 1000), true);
  assert.equal(gap(100, 1300), false, 'nothing is known across a gap');
  assert.equal(gap(100, 1180), false, 'no recent motion sample');
  const turns = createTurnTracker();
  assert.equal(turns.unturned(turns.at(0), turns.at(0)), false, 'no motion sensor');
  for (const bad of [null, [0, 0], [0, NaN, 0], ['0', 0, 0]])
    turns.add({ t_us: '10', gyro_rps: bad });
  turns.add({ t_us: 'x', gyro_rps: [0, 0, 0] });
  turns.add();
  assert.equal(turns.at(10), undefined);
}

// Floor geometry: a camera 1.4 m up pitched 45° down sees the floor 1.4 m
// ahead at the image centre; rays above the horizon margin or beyond range
// have no floor point.
const W = 320;
const H = 240;
const camera = pinhole(W, H);
const K = { fx: camera.fx, fy: camera.fy, cx: camera.cx - 0.5, cy: camera.cy - 0.5 };
const down45 = cameraRotation(0, 45);
const centre = floorPoint(down45, K, [K.cx, K.cy], 1.4);
centre.forEach((v, i) => close(v, [0, 1.4, -1.4][i], 1e-9, 'floor'));
assert.equal(floorPoint(cameraRotation(0, 0), K, [K.cx, K.cy], 1.4), null, 'horizon');
assert.equal(floorPoint(cameraRotation(0, 10), K, [K.cx, K.cy], 1.4), null, 'beyond 6 m');
assert.ok(floorPoint(cameraRotation(0, 10), K, [K.cx, K.cy], 1.4, { maxRangeM: 9 }));

// Translation from exact correspondences, with 30% gross outliers.
{
  const R2 = cameraRotation(12, 44, 2);
  const truth = [0.21, -0.08];
  const matches = [];
  for (let i = 0; i < 40; i++) {
    const X = [-1.5 + (i % 8) * 0.4, 1 + Math.floor(i / 8) * 0.5, -1.4];
    const c = [X[0] - truth[0], X[1] - truth[1], X[2]];
    const p = [
      R2[0] * c[0] + R2[3] * c[1] + R2[6] * c[2],
      R2[1] * c[0] + R2[4] * c[1] + R2[7] * c[2],
      R2[2] * c[0] + R2[5] * c[1] + R2[8] * c[2],
    ];
    let uv = [K.fx * (p[0] / p[2]) + K.cx, K.fy * (p[1] / p[2]) + K.cy];
    if (i % 10 < 3) uv = [uv[0] + 25 + i, uv[1] - 17];
    matches.push({ X, uv });
  }
  const fit = solveTranslation(R2, K, matches);
  close(fit.t[0], truth[0], 1e-6, 'tx');
  close(fit.t[1], truth[1], 1e-6, 'ty');
  assert.equal(fit.inliers.length, 28);
  assert.equal(solveTranslation(R2, K, []).t, null);
}

// Motion with an orientation error: the observations come from a camera
// rotated 1.5° from the one the solver is told about. Translation alone
// cannot explain them; translation plus a correction can.
{
  const told = cameraRotation(12, 44, 2);
  const actual = cameraRotation(12.8, 45.2, 2.6);
  const truth = [0.12, 0.05];
  const matches = [];
  for (let i = 0; i < 60; i++) {
    const X = [-1.5 + (i % 10) * 0.3, 1 + Math.floor(i / 10) * 0.4, -1.4];
    const c = [X[0] - truth[0], X[1] - truth[1], X[2]];
    const p = [
      actual[0] * c[0] + actual[3] * c[1] + actual[6] * c[2],
      actual[1] * c[0] + actual[4] * c[1] + actual[7] * c[2],
      actual[2] * c[0] + actual[5] * c[1] + actual[8] * c[2],
    ];
    let uv = [K.fx * (p[0] / p[2]) + K.cx, K.fy * (p[1] / p[2]) + K.cy];
    if (i % 10 < 2) uv = [uv[0] - 30, uv[1] + 12 + i];
    matches.push({ X, uv });
  }
  const plain = solveTranslation(told, K, matches);
  assert.ok(plain.inliers.length < 40, `translation only: ${plain.inliers.length} inliers`);
  const fit = solveMotion(told, K, matches);
  assert.equal(fit.inliers.length, 48);
  close(fit.t[0], truth[0], 0.01, 'corrected tx');
  close(fit.t[1], truth[1], 0.01, 'corrected ty');
  assert.ok(fit.rms < 0.5, `rms ${fit.rms}`);
  const deg = (Math.hypot(...fit.w) * 180) / Math.PI;
  assert.ok(deg > 1 && deg < 2, `correction ${deg}°`);
  assert.equal(solveMotion(told, K, matches.slice(0, 2)).t, null);
}

// Corner detection and Lucas–Kanade on rendered frames: a 3 px shift is
// recovered to a tenth of a pixel; a flat image has no corners.
{
  const R = cameraRotation(0, 50);
  const a = renderFrame({ width: W, height: H, camera, R, C: [0, 0, 1.4] });
  const b = renderFrame({ width: W, height: H, camera, R, C: [0, 0.02, 1.4] });
  const pa = buildPyramid(grayFrom(a, W, H));
  const pb = buildPyramid(grayFrom(b, W, H));
  assert.equal(pa.length, 4);
  assert.deepEqual([pa[3].width, pa[3].height], [40, 30]);
  const corners = detectCorners(pa[0]);
  assert.ok(corners.length > 100, `corners ${corners.length}`);
  // Forward motion moves floor points down the image; compare with the
  // geometric prediction for each corner.
  let checked = 0;
  for (const p of corners.slice(0, 40)) {
    const X = floorPoint(R, K, p, 1.4);
    if (!X) continue;
    const c = [X[0], X[1] - 0.02, X[2]];
    const cam = [
      R[0] * c[0] + R[3] * c[1] + R[6] * c[2],
      R[1] * c[0] + R[4] * c[1] + R[7] * c[2],
      R[2] * c[0] + R[5] * c[1] + R[8] * c[2],
    ];
    const expected = [K.fx * (cam[0] / cam[2]) + K.cx, K.fy * (cam[1] / cam[2]) + K.cy];
    const got = trackPoint(pa, pb, p);
    assert.ok(got, 'tracked');
    assert.ok(Math.hypot(got[0] - expected[0], got[1] - expected[1]) < 0.15, `${got} ${expected}`);
    checked++;
  }
  assert.ok(checked > 20);
  const flat = new Uint8ClampedArray(W * H * 4).fill(128);
  const pf = buildPyramid(grayFrom(flat, W, H));
  assert.deepEqual(detectCorners(pf[0]), []);
  assert.equal(trackPoint(pf, pf, [100, 100]), null, 'no texture');
  assert.equal(trackPoint(pa, pb, [100, 100], [-50, 100]), null, 'leaves the image');
}

// The estimator's message contract.
const T0 = 7_000_000;
function frameAt(i, pose, extra = {}) {
  const R = cameraRotation(pose.heading, pose.pitch, pose.roll);
  return {
    image: renderFrame({ width: W, height: H, camera, R, C: pose.C }),
    width: W,
    height: H,
    camera,
    tUs: T0 + Math.round(pose.t * 1e6),
    quat: matrixQuat(R),
    heightM: 1.4,
    ...extra,
  };
}
{
  const e = createEstimator();
  const still = { t: 0, C: [0, 0, 1.4], heading: 0, pitch: 45, roll: 0 };
  const first = e.step(frameAt(0, still));
  assert.deepEqual([first.message, first.reason], [null, 'first frame']);
  const stale = e.step(frameAt(0, still));
  assert.equal(stale.message, null, 'same capture time is not compared');
  assert.match(stale.reason, /not increasing/);
  const moved = e.step(frameAt(1, { ...still, t: 0.1, C: [0, 0.05, 1.4] }));
  const pose = JSON.parse(moved.message);
  assert.deepEqual(Object.keys(pose), [
    'v',
    'kind',
    'source',
    'seq',
    't_us',
    'tracking',
    'reset',
    'position_m',
    'quat_xyzw',
    'sigma_m',
  ]);
  assert.equal(pose.source, VO_SOURCE);
  assert.deepEqual(
    [pose.seq, pose.t_us, pose.tracking, pose.reset],
    ['0', '7100000', 'tracking', true],
  );
  close(pose.position_m[0], 0, 0.01, 'x');
  close(pose.position_m[1], 0.05, 0.01, 'y');
  assert.equal(pose.position_m[2], 0);
  assert.ok(pose.sigma_m >= 0.05 && pose.sigma_m < 0.06);
  // A held orientation is reported as limited tracking.
  const held = JSON.parse(
    e.step(frameAt(2, { ...still, t: 0.2, C: [0, 0.1, 1.4] }, { held: true })).message,
  );
  assert.deepEqual([held.seq, held.tracking, held.reset], ['1', 'limited', false]);
  // A featureless frame is a loss, reported once; recovery starts a segment.
  const blank = { ...frameAt(3, { ...still, t: 0.3 }), image: new Uint8ClampedArray(W * H * 4) };
  const lost = e.step(blank);
  assert.deepEqual(JSON.parse(lost.message), {
    v: 1,
    kind: 'relative_pose',
    source: VO_SOURCE,
    seq: '2',
    t_us: '7200001',
    tracking: 'lost',
    reset: false,
    position_m: null,
    quat_xyzw: null,
    sigma_m: null,
  });
  assert.match(lost.reason, /few floor features/);
  const again = e.step({ ...blank, tUs: blank.tUs + 100_000 });
  assert.equal(again.message, null, 'one report per loss');
  assert.equal(again.state, 'lost');
  e.step(frameAt(5, { ...still, t: 0.5, C: [0, 0.2, 1.4] }));
  const recovered = JSON.parse(e.step(frameAt(6, { ...still, t: 0.6, C: [0, 0.25, 1.4] })).message);
  assert.deepEqual([recovered.seq, recovered.tracking, recovered.reset], ['3', 'tracking', true]);
  close(recovered.position_m[1], 0.05, 0.01, 'segment restarts at its own origin');
  // No orientation, an invalid camera, or looking at the horizon: lost.
  const noQuat = e.step(frameAt(7, { ...still, t: 0.7 }, { quat: null }));
  assert.equal(JSON.parse(noQuat.message).tracking, 'lost');
  assert.match(noQuat.reason, /no orientation/);
  assert.equal(JSON.parse(noQuat.message).t_us, '7600001', 'just after the last compared frame');
  e.notDelivered();
  const badCamera = e.step(frameAt(8, { ...still, t: 0.8 }, { heightM: 5 }));
  assert.equal(JSON.parse(badCamera.message).seq, '5', 'undelivered loss is reported again');
  assert.match(badCamera.reason, /invalid/);
  assert.equal(JSON.parse(badCamera.message).t_us, '7800000', 'no frame to compare with');
  const sky = createEstimator();
  sky.step(frameAt(0, { ...still, pitch: -20 }));
  const level = sky.step(frameAt(1, { ...still, t: 0.1, pitch: -20 }));
  assert.equal(JSON.parse(level.message).tracking, 'lost');
  // Teleporting between frames is inconsistent, not motion.
  const jump = createEstimator();
  jump.step(frameAt(0, still));
  const far = jump.step(frameAt(1, { ...still, t: 0.1, C: [0.6, 0.4, 1.4] }));
  assert.equal(JSON.parse(far.message).tracking, 'lost', far.reason);
  // A long gap between frames is a loss (reported once), not a comparison;
  // the next pose starts a new segment.
  const gap = createEstimator();
  gap.step(frameAt(0, still));
  const gapLost = gap.step(frameAt(1, { ...still, t: 1.5 }));
  assert.equal(JSON.parse(gapLost.message).tracking, 'lost');
  assert.equal(gapLost.reason, '1.5 s since the last frame');
  assert.equal(JSON.parse(gapLost.message).t_us, '7000001', 'the gap is not tracked');
  const gapPose = JSON.parse(gap.step(frameAt(2, { ...still, t: 1.6, C: [0, 0.05, 1.4] })).message);
  assert.deepEqual([gapPose.tracking, gapPose.reset], ['tracking', true]);
  // A changed camera height (or size or camera model) likewise.
  const taller = gap.step(frameAt(3, { ...still, t: 1.7, C: [0, 0.1, 1.4] }, { heightM: 1.5 }));
  assert.equal(JSON.parse(taller.message).tracking, 'lost');
  assert.equal(taller.reason, 'frame size, camera model or height changed');
  // Two frames after a lost one with no pose between: one report only.
  assert.equal(gap.step(frameAt(4, { ...still, t: 3 }, { heightM: 1.5 })).message, null);
}
// Review repro: frames at 0, 0.1, 0.2, 1.4 and 1.5 s, truth 0 → 0.05 → 0.1
// → 1.0 → 1.05 m north. The 1.2 s gap must not continue the old segment
// (which reported 0.15 m with reset false): it is a loss, then a new one.
{
  const e = createEstimator();
  const at = (t, y) => frameAt(0, { t, C: [0, y, 1.4], heading: 0, pitch: 45, roll: 0 });
  const out = [
    [0, 0],
    [0.1, 0.05],
    [0.2, 0.1],
    [1.4, 1.0],
    [1.5, 1.05],
  ].map(([t, y]) => e.step(at(t, y)));
  assert.equal(out[0].message, null);
  const m = out.slice(1).map((r) => JSON.parse(r.message));
  assert.deepEqual(
    m.map((x) => [x.tracking, x.reset]),
    [
      ['tracking', true],
      ['tracking', false],
      ['lost', false],
      ['tracking', true],
    ],
  );
  // Stamped just after the last compared frame (0.2 s), not at 1.4 s: the
  // map must not place depth captured inside the gap.
  assert.equal(m[2].t_us, String(T0 + 200_001));
  close(m[1].position_m[1], 0.1, 0.01, 'before the gap');
  close(m[3].position_m[1], 0.05, 0.01, 'after the gap: a new segment origin');
  assert.equal(e.stats().resets, 2);
}

// The synthetic walk: 2 m north, a 90° turn on a 1 m arc, 1.5 m east, at
// 0.6 m/s and 10 frames/s, phone pitched ~40° down with sway, orientation
// noise 0.2° per axis. Positions are compared after aligning the start
// (the first pose is the segment origin, as the Rust session places it).
const BOUND = { finalFraction: 0.05, maxM: 0.25 };
// The rendered frames are the same for every run; render them once.
const walkImages = [];
function walk({ noiseDeg = 0.2, heightAssumed = 1.4 } = {}) {
  const path = walkPath();
  const e = createEstimator();
  let seed = 1;
  const rand = () => {
    seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
    return seed / 4294967296 - 0.5;
  };
  const stepMs = [];
  const poses = [];
  let origin;
  let length = 0;
  for (let i = 0; i < path.length; i++) {
    const p = path[i];
    if (i) length += Math.hypot(p.C[0] - path[i - 1].C[0], p.C[1] - path[i - 1].C[1]);
    const R = cameraRotation(p.heading, p.pitch, p.roll);
    const noisy = cameraRotation(
      p.heading + noiseDeg * 2 * rand(),
      p.pitch + noiseDeg * 2 * rand(),
      p.roll + noiseDeg * 2 * rand(),
    );
    const image = (walkImages[i] ??= renderFrame({ width: W, height: H, camera, R, C: p.C }));
    const started = performance.now();
    const out = e.step({
      image,
      width: W,
      height: H,
      camera,
      tUs: T0 + Math.round(p.t * 1e6),
      quat: matrixQuat(noisy),
      heightM: heightAssumed,
    });
    stepMs.push(performance.now() - started);
    if (!out.message) continue;
    const m = JSON.parse(out.message);
    assert.notEqual(m.tracking, 'lost', `frame ${i}: ${out.reason}`);
    if (m.reset) origin = { est: m.position_m, truth: p.C };
    const est = [m.position_m[0] - origin.est[0], m.position_m[1] - origin.est[1]];
    const truth = [p.C[0] - origin.truth[0], p.C[1] - origin.truth[1]];
    poses.push({ est, truth, error: Math.hypot(est[0] - truth[0], est[1] - truth[1]) });
  }
  stepMs.sort((a, b) => a - b);
  const medianMs = stepMs[stepMs.length >> 1];
  return { poses, length, frames: path.length, stats: e.stats(), medianMs };
}
const result = walk();
const final = result.poses.at(-1);
const maxError = Math.max(...result.poses.map((p) => p.error));
console.log(
  `synthetic walk: ${result.frames} frames, ${result.poses.length} poses, ` +
    `path ${result.length.toFixed(2)} m, final error ${final.error.toFixed(3)} m ` +
    `(${((100 * final.error) / result.length).toFixed(1)}%), max ${maxError.toFixed(3)} m` +
    `, median step ${result.medianMs.toFixed(1)} ms (Node, 320×240)`,
);
assert.equal(result.poses.length, result.frames - 1, 'every pair after the first tracked');
assert.equal(result.stats.resets, 1);
assert.ok(final.error <= BOUND.finalFraction * result.length, 'final error bound');
assert.ok(maxError <= BOUND.maxM, 'max error bound');
// Scale follows the declared camera height: 10% too high, ~10% too long.
const tall = walk({ heightAssumed: 1.54 });
const ratio = Math.hypot(...tall.poses.at(-1).est) / Math.hypot(...final.est);
close(ratio, 1.1, 0.02, 'scale follows the declared height');
// Stop: a final loss report after the last pose, continuing the sequence;
// nothing before the first pose. A restarted estimator continues `firstSeq`.
{
  const e = createEstimator({ firstSeq: 7 });
  assert.equal(e.stop(), null, 'nothing to stop before a pose');
  const still = { t: 0, C: [0, 0, 1.4], heading: 0, pitch: 45, roll: 0 };
  e.step(frameAt(0, still));
  assert.equal(
    JSON.parse(e.step(frameAt(1, { ...still, t: 0.1, C: [0, 0.05, 1.4] })).message).seq,
    '7',
  );
  const stop = JSON.parse(e.stop());
  assert.deepEqual([stop.seq, stop.t_us, stop.tracking], ['8', '7100001', 'lost']);
  assert.equal(e.stop(), null, 'already lost');
  assert.equal(e.stats().nextSeq, 9);
}

// The page-side controller (live-vo-client.mjs) with a worker stand-in that
// runs the same estimator, and manual time.
{
  let clock = 0;
  let timers = [];
  const fakeWorker = () => {
    let estimator;
    const w = {
      posted: [],
      terminated: false,
      postMessage(message, transfer = []) {
        w.posted.push({ type: message.type, transferred: transfer.length });
        queueMicrotask(() => {
          if (message.type === 'start') estimator = createEstimator({ firstSeq: message.firstSeq });
          else if (message.type === 'undelivered') estimator.notDelivered();
          else if (message.type === 'interrupt') estimator.interrupt();
          else if (message.type === 'stop')
            w.onmessage({ data: { type: 'stopped', message: estimator.stop() } });
          else if (message.type === 'frame') {
            estimator.continueFrom(message.nextSeq);
            const result = estimator.step(message.frame);
            w.onmessage({ data: { type: 'step', result, stats: estimator.stats(), ms: 4 } });
          }
        });
      },
      terminate() {
        w.terminated = true;
      },
    };
    return w;
  };
  const flush = () => new Promise((resolve) => setTimeout(resolve, 0));
  const injected = [];
  let accept = true;
  let worker;
  let updates = 0;
  const vo = createVoController({
    inject: (text) => {
      injected.push(JSON.parse(text));
      return accept;
    },
    createWorker: () => (worker = fakeWorker()),
    now: () => clock,
    setTimer: (fn, ms) => {
      const t = { fn, at: clock + ms };
      timers.push(t);
      return t;
    },
    clearTimer: (t) => {
      timers = timers.filter((x) => x !== t);
    },
    firstSeq: 3,
    onUpdate: () => updates++,
  });
  const runTimers = () => {
    const due = timers.filter((t) => t.at <= clock);
    timers = timers.filter((t) => t.at > clock);
    for (const t of due) t.fn();
  };
  const pose = (i) => ({ t: i * 0.1, C: [0, 0.05 * i, 1.4], heading: 0, pitch: 45, roll: 0 });
  const input = (i) => {
    const f = frameAt(i, pose(i));
    return { image: f.image, width: W, height: H, camera, tUs: f.tUs, heightM: 1.4 };
  };
  const orient = (i, dt = 0) => ({
    t_us: String(T0 + i * 100_000 + dt),
    camera_xyzw: cameraQuat(0, 45),
  });
  await flush();
  assert.equal(worker.posted[0].type, 'start');
  // Frame 0 waits for an orientation after its capture time, then goes with
  // an interpolated one; its pixels are transferred.
  vo.orientation(orient(0, -50_000));
  vo.frame(input(0));
  assert.equal(worker.posted.length, 1, 'held for a later orientation');
  vo.orientation(orient(0, 50_000));
  assert.deepEqual(worker.posted[1], { type: 'frame', transferred: 1 });
  await flush();
  assert.equal(vo.summary().reason, 'first frame');
  // The rate cap: 100 ms later is too soon at 5 frames/s.
  clock = 100;
  vo.frame(input(1));
  assert.equal(vo.summary().rateSkipped, 1);
  // No phone clock: counted, not sent.
  clock = 300;
  vo.frame({ ...input(1), tUs: undefined });
  assert.equal(vo.summary().noClock, 1);
  // Frame 1 is bracketed already; it produces a pose with seq 3.
  vo.orientation(orient(1, 50_000));
  clock = 500;
  vo.frame(input(1));
  await flush();
  assert.deepEqual(
    [injected[0].seq, injected[0].tracking, injected[0].reset],
    ['3', 'tracking', true],
  );
  assert.equal(vo.summary().sent, 1);
  // Without a later orientation, the frame waits at most holdMs and then
  // goes with the nearest sample held: limited tracking.
  clock = 800;
  vo.frame(input(2));
  assert.equal(timers.length, 1);
  clock = 800 + VO_HOLD_MS;
  runTimers();
  await flush();
  assert.deepEqual([injected[1].seq, injected[1].tracking], ['4', 'limited']);
  // A frame arriving while one waits replaces it (dropped).
  vo.orientation(orient(4, 50_000));
  clock = 1100;
  vo.frame(input(3)); // bracketed (2.95 → 4.05): sent at once, worker busy
  clock = 1300;
  vo.frame(input(4)); // waits: worker busy
  assert.equal(vo.summary().dropped, 0);
  clock = 1500;
  accept = false; // the map's transport is full for frame 3's pose
  vo.frame(input(4)); // replaces the waiting frame... same capture time
  assert.equal(vo.summary().dropped, 1);
  await flush();
  await flush();
  assert.equal(vo.summary().undelivered, 2, 'frames 3 and 4: refused by the map');
  assert.ok(worker.posted.some((m) => m.type === 'undelivered'));
  accept = true;
  // Frame 4 (the replacement) went after frame 3 and starts a new segment.
  vo.orientation(orient(6, 50_000));
  clock = 1800;
  vo.frame(input(5));
  await flush();
  const after = injected.at(-1);
  assert.equal(after.reset, true, 'the next delivered pose starts a segment');
  assert.ok(voSummary(vo.summary()).startsWith('VO (experimental): tracking'));
  assert.ok(updates > 3);
  // Stop: one loss report continuing the sequence, then the worker ends.
  await vo.stop();
  const last = injected.at(-1);
  assert.equal(last.tracking, 'lost');
  assert.equal(Number(last.seq), Number(after.seq) + 1);
  assert.equal(vo.summary().nextSeq, Number(last.seq) + 1);
  assert.ok(worker.terminated);
  vo.frame(input(6));
  assert.equal(vo.summary().offered, 9, 'stopped: frames are ignored');
  await vo.stop();
  vo.dispose();
  assert.equal(
    voSummary({
      ...vo.summary(),
      state: 'lost',
      reason: 'few floor features',
      dropped: 2,
      noClock: 1,
      undelivered: 1,
    }),
    'VO (experimental): lost — few floor features · ' +
      `${vo.summary().inliers}/${vo.summary().tracks} floor tracks agree · ` +
      `${vo.summary().travelledM.toFixed(2)} m estimated · ` +
      `${vo.summary().processed} frames · 4 ms mean · 2 dropped (busy) · 1 without phone clock · 1 not delivered`,
  );

  // A controller with its own map stand-in, fed frames 0 and 1 so that one
  // pose (seq 0) is delivered.
  async function tracked(options = {}) {
    const c = { injected: [], accept: true, worker: undefined };
    clock = 10_000;
    timers = [];
    c.vo = createVoController({
      inject: (text) => {
        c.injected.push(JSON.parse(text));
        return c.accept;
      },
      createWorker: () => (c.worker = fakeWorker()),
      now: () => clock,
      setTimer: (fn, ms) => {
        const t = { fn, at: clock + ms };
        timers.push(t);
        return t;
      },
      clearTimer: (t) => {
        timers = timers.filter((x) => x !== t);
      },
      ...options,
    });
    await flush();
    for (const i of [0, 1]) {
      c.vo.orientation(orient(i, 50_000));
      clock += 1000;
      c.vo.frame(input(i));
      await flush();
    }
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [['0', 'tracking']],
    );
    return c;
  }
  // The map refused a pose the page had already injected. The estimator
  // starts a new segment, and an in-flight frame is dropped.
  {
    const c = await tracked();
    c.vo.coreRefused();
    assert.equal(c.vo.summary().undelivered, 1);
    assert.equal(c.vo.summary().state, 'lost');
    assert.equal(c.vo.summary().reason, 'map refused the pose');
    assert.ok(c.worker.posted.some((m) => m.type === 'undelivered'));
    assert.equal(c.injected.at(-1).tracking, 'lost', 'the map is told tracking ended');
    await flush();
    c.vo.orientation(orient(2, 50_000));
    clock += 1000;
    c.vo.frame(input(2));
    await flush();
    assert.equal(c.injected.at(-1).reset, true, 'the next pose starts a segment');
    assert.equal(c.injected.at(-1).tracking, 'tracking');
    // Rust refuses a reused sequence as a conflicting duplicate, which
    // would lose the reset and continue the refused segment.
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [
        ['0', 'tracking'],
        ['1', 'lost'],
        ['2', 'tracking'],
      ],
    );
    c.vo.dispose();
  }
  // The same holds when a phone pause closes the segment between frames.
  {
    const c = await tracked();
    c.vo.visibility({ state: 'paused', t_us: String(T0 + 150_000) });
    c.vo.visibility({ state: 'resumed', t_us: String(T0 + 160_000) });
    await flush();
    for (const i of [2, 3]) {
      c.vo.orientation(orient(i, 50_000));
      clock += 1000;
      c.vo.frame(input(i));
      await flush();
    }
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking, m.reset]),
      [
        ['0', 'tracking', true],
        ['1', 'lost', false],
        ['2', 'tracking', true],
      ],
    );
    c.vo.dispose();
  }
  {
    const c = await tracked();
    c.vo.orientation(orient(2, 50_000));
    clock += 1000;
    c.vo.frame(input(2));
    c.vo.coreRefused();
    await flush();
    assert.equal(
      c.injected.filter((m) => m.tracking !== 'lost').length,
      1,
      'the in-flight pose after a refusal is dropped',
    );
    assert.equal(c.injected.at(-1).tracking, 'lost');
    assert.equal(c.vo.summary().undelivered, 2);
    c.vo.dispose();
  }
  const settled = (promise) => {
    let done = false;
    void promise.then(() => (done = true));
    return () => done;
  };
  // The map refuses the final loss report from stop(): kept and retried,
  // and stop() resolves only once it is through.
  {
    const c = await tracked();
    c.accept = false;
    const done = settled(c.vo.stop());
    assert.equal(c.vo.alive(), false, 'stopping: no more frames');
    await flush();
    assert.equal(c.injected.at(-1).tracking, 'lost');
    assert.equal(c.vo.summary().lossPending, true);
    assert.match(voSummary(c.vo.summary()), /retrying the loss report/);
    assert.ok(c.worker.terminated);
    assert.equal(done(), false, 'still owed');
    clock += 200;
    runTimers();
    await flush();
    assert.equal(done(), false);
    c.accept = true;
    clock += 200;
    runTimers();
    await flush();
    assert.equal(done(), true);
    const retried = c.injected.slice(1);
    assert.equal(retried.length, 3, 'first try and two retries');
    assert.ok(retried.every((m) => m.seq === '1' && m.tracking === 'lost'));
    assert.deepEqual(
      [c.vo.summary().sent, c.vo.summary().lossPending, c.vo.summary().nextSeq],
      [2, false, 2],
    );
    assert.equal(timers.length, 0);
  }
  // Never accepted: stop() still resolves after `retries`, and says so.
  {
    const c = await tracked({ retries: 3 });
    c.accept = false;
    const done = settled(c.vo.stop());
    await flush();
    for (let i = 0; i < 3; i++) {
      clock += 200;
      runTimers();
    }
    await flush();
    assert.equal(done(), true);
    assert.equal(c.injected.length, 5, 'the pose, the first try and three retries');
    assert.equal(c.vo.summary().lossUndelivered, true);
    assert.match(voSummary(c.vo.summary()), /loss not delivered: the map may hold the last pose/);
    assert.equal(timers.length, 0);
  }
  // Disposing drops an owed report and resolves a waiting stop().
  {
    const c = await tracked();
    c.accept = false;
    const done = settled(c.vo.stop());
    await flush();
    c.vo.dispose();
    await flush();
    assert.equal(done(), true);
    assert.equal(timers.length, 0);
    await c.vo.stop();
  }
  // The worker crashes after a delivered pose: the controller is dead (no
  // frames wanted) and reports the loss itself, continuing the sequence,
  // retried if refused; a later stop() waits for it.
  {
    const c = await tracked();
    c.accept = false;
    c.worker.onerror();
    assert.ok(c.worker.terminated);
    assert.equal(c.vo.alive(), false);
    assert.equal(c.vo.summary().alive, false);
    const lost = c.injected.at(-1);
    assert.deepEqual(
      [lost.source, lost.seq, lost.t_us, lost.tracking, lost.reset, lost.position_m],
      [VO_SOURCE, '1', String(T0 + 100_001), 'lost', false, null],
    );
    assert.match(
      voSummary(c.vo.summary()),
      /^VO \(experimental\): error — estimator worker failed/,
    );
    const offered = c.vo.summary().offered;
    c.vo.frame(input(2));
    assert.equal(c.vo.summary().offered, offered, 'a dead controller takes no frames');
    const done = settled(c.vo.stop());
    await flush();
    assert.equal(done(), false, 'the loss is still owed');
    c.accept = true;
    clock += 200;
    runTimers();
    await flush();
    assert.equal(done(), true);
    assert.equal(c.injected.at(-1).seq, '1');
    assert.equal(c.vo.summary().nextSeq, 2);
  }
  // A crash before any delivered pose has nothing to report.
  {
    const c = { injected: [] };
    const dead = createVoController({
      inject: (text) => c.injected.push(text) > 0,
      createWorker: () => (c.worker = fakeWorker()),
    });
    await flush();
    c.worker.onerror();
    assert.equal(c.injected.length, 0);
    assert.equal(dead.alive(), false);
    await dead.stop();
  }
  // Review race: stop() is queued while the worker steps a frame that ends
  // in a loss (a 3 s gap). The map refuses that loss; the worker's estimator
  // then believes tracking is already lost and stops with nothing to say,
  // and the 'undelivered' notice arrives after it has gone. The segment the
  // map heard is still open, so the controller sends the loss itself, just
  // after the last delivered pose, and retries it.
  {
    const c = await tracked({ retries: 3 });
    c.vo.orientation(orient(31, 50_000));
    clock += 1000;
    c.vo.frame(input(31));
    assert.equal(c.worker.posted.at(-1).type, 'frame');
    c.accept = false;
    const done = settled(c.vo.stop());
    await flush();
    const refused = c.injected[1];
    assert.deepEqual(
      [refused.seq, refused.t_us, refused.tracking],
      ['1', String(T0 + 100_001), 'lost'],
    );
    assert.equal(c.injected.length, 2, 'the original refused loss is kept');
    assert.equal(c.vo.summary().lossPending, true);
    assert.equal(done(), false, 'the loss is owed');
    c.accept = true;
    clock += 200;
    runTimers();
    await flush();
    assert.equal(done(), true);
    assert.deepEqual(
      [c.injected.at(-1).seq, c.injected.at(-1).t_us, c.vo.summary().lossPending],
      ['1', String(T0 + 100_001), false],
    );
    assert.equal(c.vo.summary().nextSeq, 2);
  }
  // The same race when nothing was delivered after a loss: no extra report.
  {
    const c = await tracked();
    c.vo.orientation(orient(31, 50_000));
    clock += 1000;
    c.vo.frame(input(31));
    await c.vo.stop();
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [
        ['0', 'tracking'],
        ['1', 'lost'],
      ],
    );
  }
  // A refused gap loss keeps its original timestamp through undelivered
  // handling and stop: a later frame must not restamp it.
  {
    const c = await tracked({ retries: 3 });
    c.accept = false;
    c.vo.orientation(orient(31, 50_000));
    clock += 1000;
    c.vo.frame(input(31));
    await flush();
    const refused = c.injected.at(-1);
    assert.deepEqual(
      [refused.seq, refused.t_us, refused.tracking],
      ['1', String(T0 + 100_001), 'lost'],
    );
    assert.equal(
      c.worker.posted.some((m) => m.type === 'undelivered'),
      false,
      'a refused loss is not handed back to the estimator',
    );
    const done = settled(c.vo.stop());
    await flush();
    assert.equal(c.injected.at(-1).t_us, String(T0 + 100_001));
    assert.equal(done(), false);
    c.accept = true;
    clock += 200;
    runTimers();
    await flush();
    assert.equal(done(), true);
    assert.equal(c.injected.at(-1).t_us, String(T0 + 100_001));
    assert.ok(c.injected.slice(1).every((m) => m.seq === '1' && m.tracking === 'lost'));
  }
  // Pause at 5.5 s and resume at 6.5 s: the closing loss is after the
  // resume boundary, not backdated into the pause.
  {
    const c = await tracked();
    c.vo.visibility({ state: 'paused', t_us: String(T0 + 500_000) });
    c.vo.visibility({ state: 'resumed', t_us: String(T0 + 1_500_000) });
    const lost = c.injected.at(-1);
    assert.deepEqual([lost.tracking, lost.t_us, lost.seq], ['lost', String(T0 + 1_500_001), '1']);
    assert.equal(c.vo.summary().lossPending, false);
    assert.equal(c.vo.summary().state, 'lost');
    assert.match(voSummary(c.vo.summary()), /^VO \(experimental\): lost — phone paused/);
  }
  // Pause and resume inside one in-flight step: the pose that answers after
  // resume is dropped, and only the closing loss is injected.
  {
    const c = { injected: [], accept: true, worker: undefined };
    clock = 10_000;
    timers = [];
    const delayedWorker = () => {
      let estimator;
      const queued = [];
      let holding = false;
      let held;
      const w = {
        posted: [],
        terminated: false,
        release() {
          if (!held) return;
          const message = held;
          held = undefined;
          holding = false;
          handle(message);
          drain();
        },
        postMessage(message, transfer = []) {
          w.posted.push({ type: message.type, transferred: transfer.length });
          queued.push(message);
          queueMicrotask(drain);
        },
        terminate() {
          w.terminated = true;
        },
      };
      const handle = (message) => {
        if (message.type === 'start') estimator = createEstimator({ firstSeq: message.firstSeq });
        else if (message.type === 'undelivered') estimator.notDelivered();
        else if (message.type === 'interrupt') estimator.interrupt();
        else if (message.type === 'stop')
          w.onmessage({ data: { type: 'stopped', message: estimator.stop() } });
        else if (message.type === 'frame') {
          const result = estimator.step(message.frame);
          w.onmessage({ data: { type: 'step', result, stats: estimator.stats(), ms: 4 } });
        }
      };
      const drain = () => {
        if (holding || w.terminated) return;
        while (queued.length) {
          const message = queued.shift();
          if (message.type === 'frame') {
            holding = true;
            held = message;
            return;
          }
          handle(message);
        }
      };
      return w;
    };
    c.vo = createVoController({
      inject: (text) => {
        c.injected.push(JSON.parse(text));
        return c.accept;
      },
      createWorker: () => (c.worker = delayedWorker()),
      now: () => clock,
      setTimer: (fn, ms) => {
        const t = { fn, at: clock + ms };
        timers.push(t);
        return t;
      },
      clearTimer: (t) => {
        timers = timers.filter((x) => x !== t);
      },
    });
    await flush();
    for (const i of [0, 1]) {
      c.vo.orientation(orient(i, 50_000));
      clock += 1000;
      c.vo.frame(input(i));
      await flush();
      c.worker.release();
      await flush();
    }
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [['0', 'tracking']],
    );
    c.vo.orientation(orient(2, 50_000));
    clock += 1000;
    c.vo.frame(input(2));
    await flush();
    assert.equal(c.worker.posted.at(-1).type, 'frame');
    c.vo.visibility({ state: 'paused', t_us: String(T0 + 250_000) });
    c.vo.visibility({ state: 'resumed', t_us: String(T0 + 350_000) });
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [['0', 'tracking']],
      'the closing loss waits until the in-flight pose is dropped',
    );
    c.worker.release();
    await flush();
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [
        ['0', 'tracking'],
        ['1', 'lost'],
      ],
    );
    assert.equal(c.injected.at(-1).t_us, String(T0 + 350_001));
    assert.equal(c.vo.summary().state, 'lost');
    assert.equal(c.vo.summary().sent, 2);
    assert.ok(c.vo.summary().undelivered >= 1);
  }
  // Pause with a frame in flight, then the worker crashes: resume must still
  // deliver the held loss instead of waiting for an answer that never comes.
  {
    const c = { injected: [], accept: true, worker: undefined };
    clock = 10_000;
    timers = [];
    const delayedWorker = () => {
      let estimator;
      const queued = [];
      let holding = false;
      let held;
      const w = {
        posted: [],
        terminated: false,
        release() {
          if (!held) return;
          const message = held;
          held = undefined;
          holding = false;
          handle(message);
          drain();
        },
        postMessage(message, transfer = []) {
          w.posted.push({ type: message.type, transferred: transfer.length });
          queued.push(message);
          queueMicrotask(drain);
        },
        terminate() {
          w.terminated = true;
        },
      };
      const handle = (message) => {
        if (w.terminated) return;
        if (message.type === 'start') estimator = createEstimator({ firstSeq: message.firstSeq });
        else if (message.type === 'undelivered') estimator.notDelivered();
        else if (message.type === 'interrupt') estimator.interrupt();
        else if (message.type === 'stop')
          w.onmessage({ data: { type: 'stopped', message: estimator.stop() } });
        else if (message.type === 'frame') {
          const result = estimator.step(message.frame);
          w.onmessage({ data: { type: 'step', result, stats: estimator.stats(), ms: 4 } });
        }
      };
      const drain = () => {
        if (holding || w.terminated) return;
        while (queued.length) {
          const message = queued.shift();
          if (message.type === 'frame') {
            holding = true;
            held = message;
            return;
          }
          handle(message);
        }
      };
      return w;
    };
    c.vo = createVoController({
      inject: (text) => {
        c.injected.push(JSON.parse(text));
        return c.accept;
      },
      createWorker: () => (c.worker = delayedWorker()),
      now: () => clock,
      setTimer: (fn, ms) => {
        const t = { fn, at: clock + ms };
        timers.push(t);
        return t;
      },
      clearTimer: (t) => {
        timers = timers.filter((x) => x !== t);
      },
    });
    await flush();
    for (const i of [0, 1]) {
      c.vo.orientation(orient(i, 50_000));
      clock += 1000;
      c.vo.frame(input(i));
      await flush();
      c.worker.release();
      await flush();
    }
    c.vo.orientation(orient(2, 50_000));
    clock += 1000;
    c.vo.frame(input(2));
    await flush();
    c.vo.visibility({ state: 'paused', t_us: String(T0 + 250_000) });
    c.worker.onerror();
    assert.equal(c.vo.summary().lossPending, true, 'crash while paused holds the loss');
    c.vo.visibility({ state: 'resumed', t_us: String(T0 + 350_000) });
    assert.deepEqual(
      c.injected.map((m) => [m.seq, m.tracking]),
      [
        ['0', 'tracking'],
        ['1', 'lost'],
      ],
    );
    assert.equal(c.injected.at(-1).t_us, String(T0 + 350_001));
    assert.equal(c.vo.summary().lossPending, false);
    const done = settled(c.vo.stop());
    await flush();
    assert.equal(done(), true, 'stop resolves after the crash loss is delivered');
  }
  // Page-side batching is not inbox delivery: a later refusal retries the
  // same loss, and confirm() is what marks it sent.
  {
    const c = await tracked({ holdLosses: true });
    c.vo.orientation(orient(31, 50_000));
    clock += 1000;
    c.vo.frame(input(31));
    await flush();
    assert.equal(c.injected.at(-1).tracking, 'lost');
    assert.equal(c.vo.summary().lossPending, true);
    assert.equal(c.vo.summary().sent, 1, 'the pose, not the unconfirmed loss');
    c.vo.refused(JSON.stringify(c.injected.at(-1)));
    assert.equal(c.vo.summary().lossPending, true);
    clock += 200;
    runTimers();
    await flush();
    assert.equal(c.injected.filter((m) => m.tracking === 'lost').length, 2);
    c.vo.confirm();
    assert.equal(c.vo.summary().lossPending, false);
    assert.equal(c.vo.summary().sent, 2);
  }
}
console.log(
  'Live VO unit: quaternions, floor geometry, RANSAC, LK, messages, controller and walk passed.',
);
// The same bound with 1° orientation noise per axis and frame, which the
// per-pair rotation correction absorbs.
{
  const noisy = walk({ noiseDeg: 1 });
  const error = noisy.poses.at(-1).error;
  assert.ok(error <= BOUND.finalFraction * noisy.length, 'final error bound, 1° noise');
  assert.ok(
    Math.max(...noisy.poses.map((p) => p.error)) <= BOUND.maxM,
    'max error bound, 1° noise',
  );
  console.log(
    `with 1° orientation noise: final error ${error.toFixed(3)} m ` +
      `(${((100 * error) / noisy.length).toFixed(1)}%), ` +
      `max ${Math.max(...noisy.poses.map((p) => p.error)).toFixed(3)} m`,
  );
}
