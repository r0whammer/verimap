import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseRecording, serializeRecording } from '../public/live-record.mjs';

const command = fileURLToPath(new URL('./check-live-recording.mjs', import.meta.url));
const fixture = readFileSync(
  new URL('../../fixtures/live-recording-v1/walk.jsonl', import.meta.url),
  'utf8',
);
const folder = mkdtempSync(join(tmpdir(), 'verimap-validation-'));
const file = join(folder, 'private-walk.jsonl');
const { messages } = parseRecording(fixture);
const hello = JSON.parse(messages[0].data);
const meta = {
  createdUnixMs: 1765800000000,
  userAgent: 'private-browser',
  stoppedAtCap: false,
  skipped: 0,
};
function check(input, expected = 0, mode = '--local') {
  writeFileSync(file, input);
  const { status, stdout, stderr } = spawnSync(process.execPath, [command, file, mode], {
    encoding: 'utf8',
  });
  assert.equal(status, expected, stderr);
  const output = stdout + stderr;
  for (const secret of [
    'private-walk',
    'private-browser',
    hello.source,
    hello.ua,
    hello.wall_unix_ms,
    '-98.35',
    '38.75',
    'longitude_deg',
    'latitude_deg',
    'state_hash',
  ]) {
    assert.ok(!output.includes(secret), 'diagnostics leaked a private field');
  }
  return JSON.parse(output);
}
try {
  const gps = check(fixture, 0, '--gps');
  assert.equal(gps.deterministic, true);
  assert.equal(gps.batch_invariant, true);
  assert.equal(gps.counts.poses, '3');
  assert.equal(gps.counts.late, '3');
  assert.equal(gps.counts.duplicates, '1');
  assert.equal(gps.receipt_gaps.gps.longest_ms, 240);
  assert.equal(check(fixture).counts.poses, '1');
  const orientation = JSON.parse(messages[1].data);
  const local = [
    messages[0],
    ...Array.from({ length: 300 }, (_, i) => ({
      rx_ms: 10 + i * 50 + (i >= 150 ? 3000 : 0),
      data: JSON.stringify({ ...orientation, seq: String(i), t_us: String(5100000 + i * 50000) }),
    })),
  ];
  const text = serializeRecording(local, { ...meta, skipped: 1, stoppedAtCap: true });
  const walk = check(text);
  assert.equal(walk.batch_invariant, true);
  assert.equal(walk.counts.orientation, '300');
  assert.equal(walk.receipt_gaps.orientation.stale_intervals, 1);
  assert.deepEqual(walk.issues, ['no_motion', 'recording_cap', 'skipped_messages']);
  assert.ok(check(text, 3, '--gps').issues.includes('no_usable_gps_fix'));
  const rejected = check(
    serializeRecording([...local, { rx_ms: 20000, data: 'private-browser' }], meta),
    3,
  );
  assert.equal(rejected.reject_codes.malformed, 1);
  assert.ok(check(serializeRecording([], meta), 3).issues.includes('missing_hello'));
  assert.equal(
    check(fixture.trim().split('\n').slice(0, -1).join('\n'), 1).error,
    'count_mismatch',
  );
  assert.equal(check('private-browser', 1).error, 'malformed');
  assert.equal(check(Buffer.from([255]), 1).error, 'unreadable_file_or_invalid_utf8');
  console.log('Local and GPS replay, batching, gaps, privacy and input refusal passed.');
} finally {
  rmSync(folder, { recursive: true, force: true });
}
