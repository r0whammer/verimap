/* global VideoDecoder, EncodedVideoChunk, OffscreenCanvas */
// Page side of scripts/replay-walks.mjs: decodes the saved video frame by
// frame and hands tap-sized pictures with phone times to the replay.
import init, { LiveIngest } from '../src/wasm/verimap_core.js';
import { fitWithin } from '../public/live-frames.mjs';
import { alignVideo, rateLimit, replayWalk } from './walk-replay.mjs';
import { readWebm } from './webm-frames.mjs';

const CODECS = { V_VP8: 'vp8', V_VP9: 'vp09.00.10.08', 'V_MPEG4/ISO/AVC': 'avc1.42e01f' };
const WAITING = 8; // decoded frames held at once

/** The avc1 string of the stream's own parameter set: profile and level. */
function avcCodec(data) {
  for (let i = 0; i + 7 < data.length && i < 4096; i += 1)
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 31) === 7)
      return (
        'avc1.' +
        [...data.subarray(i + 4, i + 7)].map((b) => b.toString(16).padStart(2, '0')).join('')
      );
  return CODECS['V_MPEG4/ISO/AVC'];
}

async function* decode(video) {
  let codec = CODECS[video.codec];
  if (!codec) throw Error('Unsupported video codec ' + video.codec);
  if (video.codec === 'V_MPEG4/ISO/AVC' && !video.private) codec = avcCodec(video.frames[0].data);
  const ready = [];
  let failed;
  let wake = () => {};
  const decoder = new VideoDecoder({
    output(frame) {
      ready.push(frame);
      wake();
    },
    error(error) {
      failed = error;
      wake();
    },
  });
  // Software decoding gives the same pixels on every computer.
  const config = { codec, description: video.private, hardwareAcceleration: 'prefer-software' };
  if (!(await VideoDecoder.isConfigSupported(config)).supported)
    throw Error('This browser cannot decode ' + codec);
  decoder.configure(config);
  let done = false;
  const feed = (async () => {
    for (const { tMs, key, data } of video.frames) {
      while (!failed && (decoder.decodeQueueSize > WAITING || ready.length > WAITING))
        await new Promise((resolve) => setTimeout(resolve, 1));
      if (failed) return;
      decoder.decode(
        new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: tMs * 1000, data }),
      );
    }
    await decoder.flush();
  })()
    .catch((error) => (failed ??= error))
    .finally(() => {
      done = true;
      wake();
    });
  try {
    for (;;) {
      if (failed) throw failed;
      const frame = ready.shift();
      if (frame) yield frame;
      else if (done) break;
      else await new Promise((resolve) => (wake = resolve));
    }
  } finally {
    for (const frame of ready) frame.close();
    await feed;
    if (decoder.state !== 'closed') decoder.close();
  }
}

/** `walk` is the served directory; returns plain data for the report. */
export async function run({ walk, videos, options = {}, withDepth }) {
  const get = async (name) => {
    const response = await fetch(walk + name);
    if (!response.ok) throw Error('Missing ' + name);
    return response;
  };
  const lines = async (name) => (await (await get(name)).text()).split('\n').filter(Boolean);
  await init();
  const previews = (await lines('frames.jsonl')).map((line) => JSON.parse(line));
  const [, ...messages] = (await lines('sensors.jsonl')).map((line) => JSON.parse(line).data);

  const segments = [];
  for (const [index, { name, started_us: startedUs }] of videos.entries()) {
    const video = readWebm(new Uint8Array(await (await get(name)).arrayBuffer()));
    const own = previews.filter((frame) => frame.segment === index);
    const captured = own.length > 0 && own.every((frame) => Number.isFinite(frame.capture_ms));
    const found = alignVideo(
      video.frames.map((frame) => frame.tMs),
      own.map((frame) => (captured ? frame.capture_ms : frame.now_ms)),
    );
    segments.push({
      name,
      video,
      offsetMs: found?.offsetMs ?? Number(startedUs) / 1000 - video.frames[0].tMs,
      // Without matching frames only the recorder's start is known.
      clock: found ? (captured ? 'capture' : 'display') : 'recorder start',
      p95Ms: found?.p95Ms ?? null,
      medianMs: found?.medianMs ?? null,
      // Another match fits nearly as well: possibly wrong by a frame.
      unsure: !!found && found.otherMs < 3 * Math.max(0.5, found.p95Ms),
      cut: video.cut,
    });
  }

  async function* frames() {
    const use = rateLimit();
    let canvas;
    let context;
    for (const { video, offsetMs, p95Ms } of segments)
      for await (const frame of decode(video)) {
        const ms = frame.timestamp / 1000 + offsetMs;
        if (!(ms >= 0) || !use(ms)) {
          frame.close();
          continue;
        }
        const size = fitWithin(frame.displayWidth, frame.displayHeight, 320, 240);
        if (canvas?.width !== size.width || canvas.height !== size.height) {
          canvas = new OffscreenCanvas(size.width, size.height);
          context = canvas.getContext('2d', { willReadFrequently: true });
        }
        context.drawImage(frame, 0, 0, size.width, size.height);
        frame.close();
        const imageData = context.getImageData(0, 0, size.width, size.height);
        yield {
          tUs: Math.round(ms * 1000),
          uncertaintyUs: Math.ceil((p95Ms ?? 150) * 1000),
          ...size,
          imageData,
          image: imageData.data.slice(),
        };
      }
  }
  const depth = withDepth
    ? await (await import('../public/live-depth-client.mjs')).createDepthProcessor({})
    : undefined;
  try {
    const result = await replayWalk({
      messages,
      frames: frames(),
      createSession: () => LiveIngest.local(),
      depth,
      ...options,
    });
    return {
      ...result,
      depthProvider: depth ? depth.provider : null,
      segments: segments.map(({ video, ...rest }) => ({ ...rest, frames: video.frames.length })),
    };
  } finally {
    depth?.dispose();
  }
}
