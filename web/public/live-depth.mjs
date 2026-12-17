/* global document, ImageData, OffscreenCanvas */
// EXPERIMENTAL opt-in processor for the live frame tap (ADR 0004).
//
// Runs Depth Anything V2 Small (Apache-2.0) with ONNX Runtime Web (MIT) on the
// desktop. Both are fetched once by scripts/fetch-live-depth.sh, checked
// against pinned SHA-256 hashes and served by scripts/live-server.mjs from a
// gitignored directory under /live-depth/. Nothing is loaded from a CDN.
//
// The output is RELATIVE inverse depth (affine-invariant disparity): larger
// means nearer, with unknown scale and shift per frame. It is NOT metres and
// must not be turned into 3D points or map chunks without a separate scale
// and shift estimate (ADR 0004). The preview is for inspection only.

export { createDepthProcessor } from './live-depth-client.mjs';

const BASE = '/live-depth/';
const MEAN = [0.485, 0.456, 0.406];
const STD = [0.229, 0.224, 0.225];

// Model input sides must be multiples of the ViT patch size (14).
export function inputSize(width, height, longSide = 266) {
  const scale = longSide / Math.max(width, height);
  const round = (n) => Math.max(14, Math.round((n * scale) / 14) * 14);
  return { width: round(width), height: round(height) };
}

function canvas(width, height) {
  if (typeof OffscreenCanvas === 'function') return new OffscreenCanvas(width, height);
  const c = document.createElement('canvas');
  c.width = width;
  c.height = height;
  return c;
}

// Average-pool a row-major map so its long side is at most `longSide` cells
// (8–64; the core's depth-frame bounds). Non-finite inputs are skipped; a
// cell with none becomes 0 (far). Cell (gx, gy) covers source columns
// [gx·w/gw, (gx+1)·w/gw), so the pinhole scales by gw/w.
export function poolGrid(values, width, height, longSide = 48) {
  const scale = Math.min(1, longSide / Math.max(width, height));
  const gw = Math.min(64, Math.max(8, Math.round(width * scale)));
  const gh = Math.min(64, Math.max(8, Math.round(height * scale)));
  const out = new Float32Array(gw * gh);
  for (let gy = 0; gy < gh; gy++) {
    const y0 = Math.floor((gy * height) / gh);
    const y1 = Math.max(y0 + 1, Math.floor(((gy + 1) * height) / gh));
    for (let gx = 0; gx < gw; gx++) {
      const x0 = Math.floor((gx * width) / gw);
      const x1 = Math.max(x0 + 1, Math.floor(((gx + 1) * width) / gw));
      let sum = 0;
      let n = 0;
      for (let y = y0; y < y1; y++) {
        for (let x = x0; x < x1; x++) {
          const v = values[y * width + x];
          if (Number.isFinite(v)) {
            sum += v;
            n++;
          }
        }
      }
      out[gy * gw + gx] = n ? sum / n : 0;
    }
  }
  return { width: gw, height: gh, values: out };
}

// Compact turbo-like ramp, near = warm.
function colour(t) {
  const r = Math.min(1, Math.max(0, 1.5 - Math.abs(4 * t - 3)));
  const g = Math.min(1, Math.max(0, 1.5 - Math.abs(4 * t - 2)));
  const b = Math.min(1, Math.max(0, 1.5 - Math.abs(4 * t - 1)));
  return [r * 255, g * 255, b * 255];
}

export async function createInferenceEngine({ longSide = 266 } = {}) {
  const ort = await import(BASE + 'ort.webgpu.min.mjs');
  // Explicit local path for the WebAssembly runtime; never a CDN.
  ort.env.wasm.wasmPaths = BASE;
  let session;
  let provider;
  const errors = [];
  for (const ep of ['webgpu', 'wasm']) {
    try {
      session = await ort.InferenceSession.create(BASE + 'depth-anything-v2-small.onnx', {
        executionProviders: [ep],
      });
      provider = ep;
      break;
    } catch (error) {
      errors.push(`${ep}: ${error?.message ?? error}`);
    }
  }
  if (!session) throw new Error('Could not start depth model. ' + errors.join('; '));
  const scratch = { canvas: undefined, context: undefined };
  return {
    name: `Depth Anything V2 Small (${provider}, relative)`,
    provider,
    async process(frame) {
      const t0 = performance.now();
      const size = inputSize(frame.width, frame.height, longSide);
      if (scratch.canvas?.width !== size.width || scratch.canvas.height !== size.height) {
        scratch.canvas = canvas(size.width, size.height);
        scratch.context = scratch.canvas.getContext('2d', { willReadFrequently: true });
      }
      const src = canvas(frame.width, frame.height);
      src.getContext('2d').putImageData(frame.image, 0, 0);
      scratch.context.drawImage(src, 0, 0, size.width, size.height);
      const { data } = scratch.context.getImageData(0, 0, size.width, size.height);
      const plane = size.width * size.height;
      const input = new Float32Array(3 * plane);
      for (let i = 0; i < plane; i++) {
        for (let c = 0; c < 3; c++)
          input[c * plane + i] = (data[4 * i + c] / 255 - MEAN[c]) / STD[c];
      }
      const t1 = performance.now();
      const feeds = {
        [session.inputNames[0]]: new ort.Tensor('float32', input, [1, 3, size.height, size.width]),
      };
      const output = (await session.run(feeds))[session.outputNames[0]];
      const t2 = performance.now();
      const [outHeight, outWidth] = output.dims.slice(-2);
      const values = output.data;
      let min = Infinity;
      let max = -Infinity;
      for (const v of values) {
        if (Number.isFinite(v)) {
          if (v < min) min = v;
          if (v > max) max = v;
        }
      }
      const preview = new ImageData(outWidth, outHeight);
      const span = max - min || 1;
      for (let i = 0; i < outWidth * outHeight; i++) {
        const v = values[i];
        const rgb = Number.isFinite(v) ? colour((v - min) / span) : [0, 0, 0];
        preview.data.set([...rgb, 255], 4 * i);
      }
      // A small grid for the map core (scale is recovered there, not here).
      const grid = poolGrid(values, outWidth, outHeight);
      output.dispose?.();
      const timings = {
        preprocessMs: t1 - t0,
        inferenceMs: t2 - t1,
        postprocessMs: performance.now() - t2,
      };
      return {
        width: outWidth,
        height: outHeight,
        relativeInverseDepth: { min, max },
        grid,
        preview,
        timings,
        summary:
          `relative inverse depth ${outWidth}×${outHeight} · ` +
          `infer ${timings.inferenceMs.toFixed(0)} ms · pre ${timings.preprocessMs.toFixed(0)} ms`,
      };
    },
    dispose() {
      void session.release?.();
    },
  };
}
