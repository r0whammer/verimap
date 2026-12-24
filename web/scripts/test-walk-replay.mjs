// Replay of saved walks (docs/replay-walks.md) in Node: WebM reading, matching
// video with the phone clock, and a rendered walk through the real estimator
// and Rust session. Needs `just wasm`.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { initSync, LiveIngest } from '../src/wasm/verimap_core.js';
import { estimateMovement, parsePoses } from '../../scripts/phone-test-summary.mjs';
import { cameraRotation, pinhole, renderFrame } from './live-vo-synth.mjs';
import { straightWalk, walkMessages } from './synthetic-walk.mjs';
import { alignVideo, rateLimit, replayWalk } from './walk-replay.mjs';
import { readWebm } from './webm-frames.mjs';

// --- WebM ----------------------------------------------------------------
const element = (id, body, unknown) => [
  ...id,
  ...(unknown
    ? [0x01, 255, 255, 255, 255, 255, 255, 255]
    : [0x40 | (body.length >> 8), body.length & 255]),
  ...body,
];
const text = (value) => [...value].map((c) => c.charCodeAt(0));
const header = element([0x1a, 0x45, 0xdf, 0xa3], element([0x42, 0x82], text('webm')));
const block = (ms, flags, ...data) => element([0xa3], [0x81, ms >> 8, ms & 255, flags, ...data]);
const cluster = (ms, ...blocks) =>
  element(
    [0x1f, 0x43, 0xb6, 0x75],
    [...element([0xe7], [ms >> 8, ms & 255]), ...blocks.flat()],
    true,
  );
const segment = (...clusters) =>
  element(
    [0x18, 0x53, 0x80, 0x67],
    [
      ...element(
        [0x16, 0x54, 0xae, 0x6b],
        element(
          [0xae],
          [
            ...element([0x86], text('V_VP8')),
            ...element([0xe0], [...element([0xb0], [2, 128]), ...element([0xba], [1, 224])]),
          ],
        ),
      ),
      ...clusters.flat(),
    ],
    true,
  );
const good = [
  ...header,
  ...segment(cluster(0, block(0, 0x80, 1, 2), block(33, 0, 3)), cluster(500, block(1, 0, 4))),
];
const read = readWebm(Uint8Array.from(good));
assert.deepEqual([read.codec, read.width, read.height, read.cut], ['V_VP8', 640, 480, false]);
assert.deepEqual(
  read.frames.map((f) => [f.tMs, f.key, ...f.data]),
  [
    [0, true, 1, 2],
    [33, false, 3],
    [501, false, 4],
  ],
);
// A recording cut off by a lost phone keeps its complete frames.
const cut = readWebm(Uint8Array.from(good.slice(0, -1)));
assert.deepEqual([cut.cut, cut.frames.length], [true, 2]);
assert.throws(() => readWebm(Uint8Array.from([1, 2, 3, 4])), /Not a WebM/);
assert.throws(() => readWebm(Uint8Array.from(header)), /No video frames/);
assert.throws(
  () => readWebm(Uint8Array.from([...header, ...segment(cluster(0, block(0, 0x82, 1)))])),
  /Laced/,
);

// --- Matching clocks -----------------------------------------------------
const jitter = (i) => 33.4 * i + 6 * Math.sin(i * 1.7) + 4 * Math.sin(i * 0.61);
const preview = Array.from({ length: 300 }, (_, i) => 5000 + jitter(i));
// The recorder starts 7 frames later, rounds to ms, and a frame is missing.
const video = preview.slice(7).map((t) => Math.round(t - preview[7]));
video.splice(40, 1);
const aligned = alignVideo(video, preview);
assert.ok(Math.abs(aligned.offsetMs - preview[7]) < 1, JSON.stringify(aligned));
assert.ok(aligned.p95Ms <= 1);
assert.ok(aligned.otherMs > 1.5, 'only one match fits');
// Perfectly even frames fit anywhere, which must show.
const even = Array.from({ length: 100 }, (_, i) => 1000 + 100 * i);
assert.equal(alignVideo(even.slice(0, 50), even).otherMs, 0);
// Unrelated times are visibly worse, so the reported error means something.
assert.ok(
  alignVideo(
    video.map((t) => t * 1.03),
    preview,
  ).p95Ms > 5,
);
assert.equal(alignVideo(video.slice(0, 3), preview), undefined);
const use = rateLimit(5);
assert.deepEqual([0, 100, 199, 300, 399].map(use), [true, false, true, false, true]);

// --- A rendered walk ------------------------------------------------------
initSync({ module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)) });
const walk = straightWalk();
const size = { width: 320, height: 240 };
const rendered = walk.path
  .filter((_, i) => i % 2 === 0) // 5 frames/s
  .map((p) => ({
    tUs: p.tUs,
    ...size,
    image: renderFrame({
      ...size,
      camera: pinhole(320, 240),
      R: cameraRotation(p.heading, p.pitch, p.roll),
      C: p.C,
    }),
  }));
async function* source(frames = rendered) {
  // The estimator owns the pixels it gets.
  for (const frame of frames) yield { ...frame, image: frame.image.slice() };
}
const createSession = () => LiveIngest.local();
const run = (options = {}, messages = walkMessages(walk), frames) =>
  replayWalk({ messages, frames: source(frames), createSession, ...options });
const moved = (result, [from, to]) =>
  estimateMovement(parsePoses(result.poses.join('\n')), from, to);

const first = await run();
assert.equal(first.lost, 0);
assert.equal(first.processed, rendered.length);
assert.match(first.stateHash, /^[0-9a-f]{16}$/);
const walked = moved(first, walk.walk);
assert.ok(Math.abs(walked.meters - walk.distanceM) < 0.15, JSON.stringify(walked));
assert.ok(moved(first, walk.still).meters < 0.03);
assert.deepEqual(await run(), first, 'the same walk gives the same result');

// A deliberately bad setting is visible in the numbers: too few corners.
const worse = await run({ vo: { maxCorners: 8 } });
assert.ok(worse.lost > 0);
assert.equal(moved(worse, walk.walk).meters, undefined);

// A browser sends no orientation while the phone is still. The gyro shows
// that it did not turn, so tracking continues; without a gyro it is lost.
const quiet = walkMessages(walk).filter((text) => {
  const { kind, t_us: tUs } = JSON.parse(text);
  return kind !== 'orientation' || tUs < walk.still[0] + 200_000 || tUs > walk.still[1];
});
const gyro = Array.from({ length: 150 }, (_, i) =>
  JSON.stringify({
    v: 1,
    kind: 'motion',
    seq: '0',
    t_us: String(walk.path[0].tUs + i * 20_000),
    accel_mps2: null,
    accel_incl_gravity_mps2: null,
    gyro_rps: [0.001, 0, 0],
    interval_ms: 20,
  }),
);
const inOrder = [...quiet, ...gyro]
  .map((text) => JSON.parse(text))
  .sort((a, b) => a.t_us - b.t_us)
  .map((message, i) => JSON.stringify(i ? { ...message, seq: String(i - 1) } : message));
assert.ok((await run({}, quiet)).lost > 0);
const held = await run({}, inOrder);
assert.equal(held.lost, 0);
assert.ok(moved(held, walk.still).meters < 0.03);

// A screen lock interrupts tracking; nothing is measured across it.
const pause = walk.walk[0] + 1_000_000;
const locked = await run(
  {},
  walkMessages(walk, { pausedUs: [pause, pause + 2_000_000] }),
  rendered.filter((f) => f.tUs < pause || f.tUs > pause + 2_000_000),
);
assert.equal(locked.lost, 1);
assert.match(moved(locked, walk.walk).reason, /lost/);

// Depth frames reach the map at the tracked positions.
const depth = {
  async process({ width, height }) {
    const grid = { width: 16, height: 12, values: new Float32Array(192) };
    const camera = pinhole(width, height);
    const down = (40 * Math.PI) / 180;
    for (let i = 0; i < 192; i += 1) {
      const y = (((i >> 4) + 0.5) * height) / 12;
      const b = (y - camera.cy) / camera.fy;
      grid.values[i] = Math.max(0.01, (Math.sin(down) + b * Math.cos(down)) / 1.4);
    }
    return { grid };
  },
};
const mapped = await run({ depth });
assert.ok(mapped.depthAccepted > 0 && mapped.cells > 0, JSON.stringify({ ...mapped, poses: 0 }));
assert.deepEqual(await run({ depth }), mapped);
console.log(
  `Walk replay: ${walked.meters.toFixed(2)} of ${walk.distanceM} m, ${mapped.cells} cells, repeatable: passed.`,
);
