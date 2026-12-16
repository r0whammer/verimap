// Exercise the browser exporter and real Rust importer without a phone.
import { execFileSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';
import { recordingHeader, sampleFrame } from '../web/public/pixel-depth.mjs';

const view = {
  projectionMatrix: [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, -1, 0, 0, -1, 0],
  transform: {
    position: { x: 0, y: 0, z: 0 },
    orientation: { x: 0, y: 0, z: 0, w: 1 },
  },
};
const depth = { getDepthInMeters: () => 2.5 };
const frames = Array.from({ length: 300 }, (_, index) => {
  view.transform.position.x = index / 50;
  return sampleFrame(view, depth, 1 + 2 * index);
});
const header = recordingHeader(view, { width: 1000, height: 1000 });
const dir = mkdtempSync(join(tmpdir(), 'verimap-walk-'));
const file = join(dir, 'walk.json');
try {
  function replay(samples) {
    writeFileSync(file, JSON.stringify({ ...header, frames: samples }));
    const args = ['run', '--quiet', '-p', 'verimap-sim', '--example', 'phone_replay', '--', file];
    return JSON.parse(execFileSync('cargo', args, { encoding: 'utf8' }));
  }
  const first = replay(frames.slice(0, 1));
  const walk = replay(frames);
  assert.equal(walk.frames, frames.length);
  assert.ok(first.known_cells > 0 && walk.known_cells > first.known_cells);
  console.log('Synthetic walk verified', walk);
} finally {
  rmSync(file, { force: true });
  rmSync(dir, { recursive: true });
}
