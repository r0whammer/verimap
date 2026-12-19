// Check each recorded worker drain against the scene produced on the desktop.
// Keep location, depth grids, identifying hashes and file paths out of stdout.
import { readBoundedText } from './read-bounded-text.mjs';
import { readFile } from 'node:fs/promises';

const limit = 32 * 1024 * 1024;
let line = 1;
let failure = 'invalid_capture';
async function replay(path) {
  const text = await readBoundedText(path, limit);
  const rows = text.trimEnd().split('\n', 100002);
  if (rows.length < 2 || rows.length > 100001) throw Error();
  const { format, version, mode, drains } = JSON.parse(rows[0]);
  if (
    format !== 'verimap-map-inputs' ||
    version !== 1 ||
    !['gps', 'local'].includes(mode) ||
    drains !== rows.length - 1
  )
    throw Error();
  failure = 'wasm_unavailable_run_just_wasm';
  const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
  initSync({
    module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
  });
  failure = 'invalid_capture';
  const session = mode === 'gps' ? new LiveIngest() : LiveIngest.local();
  const chunks = new Map();
  let depthOffered = 0;
  let status;
  try {
    for (const row of rows.slice(1)) {
      line++;
      const { offers, hash, phone } = JSON.parse(row);
      if (
        phone !== undefined &&
        (line !== 2 ||
          typeof phone !== 'string' ||
          phone.length > 512 ||
          !session.restorePhone(phone))
      )
        throw Error();
      if (!Array.isArray(offers) || offers.length > 4098) throw Error();
      for (const offer of offers) {
        if (typeof offer === 'string' && offer.length <= 131072) {
          session.offerDepth(offer);
          depthOffered++;
        } else if (
          Array.isArray(offer) &&
          offer.length > 0 &&
          offer.length <= 256 &&
          offer.every((s) => typeof s === 'string' && s.length <= 2048)
        )
          session.offer(offer);
        else throw Error();
      }
      // A batch containing only refused offers can also trigger a worker drain.
      if (!offers.length && !session.hasPending()) throw Error();
      const answer = JSON.parse(session.drain());
      status = JSON.parse(session.status());
      if (status.state_hash !== hash) {
        failure = 'scene_hash_mismatch';
        throw Error();
      }
      if (answer.type === 'depth' && !answer.reject) {
        for (const chunk of answer.chunks)
          chunks.set(chunk.ix + ',' + chunk.iy, chunk.cells.length);
      }
    }
    const knownCells = [...chunks.values()].reduce((sum, n) => sum + n, 0);
    console.log(
      JSON.stringify({
        mode,
        drains: line - 1,
        matched: true,
        pending: session.hasPending(),
        depthOffered,
        accepted: Number(status.counts.depth_accepted),
        rejected: Number(status.counts.depth_rejected),
        knownCells,
      }),
    );
    if (!knownCells) process.exitCode = 3;
  } finally {
    session.free();
  }
}

if (process.argv.length !== 3) {
  console.error('Usage: node web/scripts/replay-map-inputs.mjs CAPTURE.jsonl');
  process.exitCode = 1;
} else {
  replay(process.argv[2]).catch(() => {
    console.error(JSON.stringify({ error: failure, line }));
    process.exitCode = failure === 'scene_hash_mismatch' ? 2 : 1;
  });
}
