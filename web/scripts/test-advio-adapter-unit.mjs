// Convert the synthetic ADVIO-like fixture and check the live recording.
// node web/scripts/test-advio-adapter-unit.mjs
import assert from 'node:assert/strict';
import { cpSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { parseRecording } from '../public/live-record.mjs';

const dir = mkdtempSync(join(tmpdir(), 'verimap-advio-'));
const out = join(dir, 'walk.jsonl');
const script = fileURLToPath(new URL('./advio-to-live-recording.mjs', import.meta.url));
const fixture = fileURLToPath(new URL('../../fixtures/advio-mini', import.meta.url));
try {
  const ran = spawnSync(process.execPath, [script, fixture, out], { encoding: 'utf8' });
  assert.equal(ran.status, 0, ran.stderr);
  const parsed = parseRecording(readFileSync(out, 'utf8'));
  const kinds = parsed.messages.map((m) => JSON.parse(m.data).kind);
  assert.equal(kinds[0], 'hello');
  assert.equal(kinds.filter((k) => k === 'gps').length, 3);
  assert.equal(kinds.filter((k) => k === 'orientation').length, 3);
  assert.equal(kinds.filter((k) => k === 'motion').length, 3);
  const firstGps = parsed.messages.map((m) => JSON.parse(m.data)).find((m) => m.kind === 'gps');
  assert.equal(firstGps.lat_deg, 38.75);
  assert.equal(firstGps.lon_deg, -98.35);
  const firstOri = parsed.messages
    .map((m) => JSON.parse(m.data))
    .find((m) => m.kind === 'orientation');
  assert.equal(firstOri.absolute, false);
  assert.deepEqual(firstOri.quat_xyzw, [0, 0, 0, 1]);
  const first = readFileSync(out, 'utf8');
  const again = spawnSync(process.execPath, [script, fixture, out], { encoding: 'utf8' });
  assert.equal(again.status, 0, again.stderr);
  assert.equal(readFileSync(out, 'utf8'), first);

  // A malformed value is refused with its line, not written as null.
  const bad = join(dir, 'bad');
  cpSync(fixture, bad, { recursive: true });
  for (const row of ['1,nan,0,0', '1,,0,0', '1,0,0']) {
    writeFileSync(join(bad, 'gyro.csv'), `0.05,0,0,0\n${row}\n`);
    const refused = spawnSync(process.execPath, [script, bad, join(dir, 'bad.jsonl')], {
      encoding: 'utf8',
    });
    assert.notEqual(refused.status, 0);
    assert.match(refused.stderr, /gyro\.csv:2: expected 4 finite numbers/);
  }
} finally {
  rmSync(dir, { recursive: true, force: true });
}
