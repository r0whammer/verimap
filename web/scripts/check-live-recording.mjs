// Local, aggregate-only diagnostics for a desktop sensor recording. Never
// print file paths, raw exceptions, messages, hashes or session state.
import { readBoundedText } from './read-bounded-text.mjs';
import { readFile } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { MAX_FILE_BYTES, parseRecording, RecordingError } from '../public/live-record.mjs';
import { STALE_MS, validateSensorMessage } from '../public/live-sensors-view.mjs';

// Measure gaps on the desktop receipt clock only. The phone's monotonic
// timestamps are from a different origin. A mid-walk start can skip sequences.
function gaps(messages) {
  const result = {};
  const last = {};
  for (const kind of ['gps', 'orientation', 'motion']) {
    result[kind] = { longest_ms: null, stale_intervals: 0 };
  }
  for (const { rx_ms: at, data } of messages) {
    const kind = validateSensorMessage(data).message?.kind;
    if (!Object.hasOwn(result, kind)) continue;
    if (last[kind] !== undefined) {
      const elapsed = at - last[kind];
      const entry = result[kind];
      entry.longest_ms = Math.max(entry.longest_ms ?? 0, Math.round(elapsed));
      if (elapsed > STALE_MS[kind]) entry.stale_intervals++;
    }
    last[kind] = at;
  }
  return result;
}

function replay(session, messages, batchSize) {
  const hash = createHash('sha256');
  const rejects = {};
  let stopped = null;
  try {
    for (let i = 0; i < messages.length; i += batchSize) {
      const answer = session.push(messages.slice(i, i + batchSize).map((m) => m.data));
      hash.update(answer).update('\n');
      const batch = JSON.parse(answer);
      if (batch.type !== 'batch') throw new Error();
      for (const { code } of batch.rejects) rejects[code] = (rejects[code] ?? 0) + 1;
      if (batch.stopped) {
        stopped = batch.stopped;
        break;
      }
    }
    const status = session.status();
    return { status, outcomes: hash.update(status).digest('hex'), rejects, stopped };
  } finally {
    session.free();
  }
}

async function main([file, mode = '--local', ...extra]) {
  if (!file || !['--gps', '--local'].includes(mode) || extra.length) {
    console.error('Usage: node web/scripts/check-live-recording.mjs WALK.jsonl [--local|--gps]');
    return 1;
  }
  let failure = 'unreadable_file_or_invalid_utf8';
  try {
    const { header, messages } = parseRecording(await readBoundedText(file, MAX_FILE_BYTES));
    failure = 'wasm_unavailable_run_just_wasm';
    const { initSync, LiveIngest } = await import('../src/wasm/verimap_core.js');
    initSync({
      module: await readFile(new URL('../src/wasm/verimap_core_bg.wasm', import.meta.url)),
    });
    failure = 'replay_failed';
    const run = (size) =>
      replay(mode === '--local' ? LiveIngest.local() : new LiveIngest(), messages, size);
    const first = run(256);
    const deterministic = first.outcomes === run(256).outcomes;
    const batchInvariant = first.status === run(40).status;
    const { phase, counts, state_hash, georeference, journal_events } = JSON.parse(first.status);
    const issues = [];
    if (phase === 'awaiting_hello') issues.push('missing_hello');
    if (phase === 'awaiting_anchor') issues.push('no_usable_gps_fix');
    if (!Number(counts.orientation)) issues.push('no_orientation');
    if (!Number(counts.motion)) issues.push('no_motion');
    if (header.stoppedAtCap) issues.push('recording_cap');
    if (header.skipped) issues.push('skipped_messages');
    if (Number(counts.rejected)) issues.push('rejected_messages');
    if (first.stopped) issues.push('ingest_stopped');
    const complete = Number(counts.received) === messages.length && !first.stopped;
    const useful =
      phase === 'anchored' &&
      state_hash &&
      (mode === '--gps'
        ? Number(counts.poses) > 0
        : Number(counts.orientation) + Number(counts.motion) > 0);
    const exit =
      !deterministic || !batchInvariant
        ? 2
        : !complete || !useful || Number(counts.rejected)
          ? 3
          : 0;
    console.log(
      JSON.stringify(
        {
          mode: mode.slice(2),
          deterministic,
          batch_invariant: batchInvariant,
          complete,
          phase,
          gps_reference: mode === '--gps' ? phase === 'anchored' : !!georeference,
          duration_ms: messages.length ? Math.round(messages.at(-1).rx_ms - messages[0].rx_ms) : 0,
          messages: messages.length,
          skipped: header.skipped,
          stopped_at_cap: header.stoppedAtCap,
          counts,
          journal_events,
          reject_codes: first.rejects,
          stopped: first.stopped,
          receipt_gaps: gaps(messages),
          issues,
        },
        null,
        2,
      ),
    );
    return exit;
  } catch (error) {
    console.error(
      JSON.stringify(
        error instanceof RecordingError
          ? { error: error.code, line: error.line }
          : { error: failure },
      ),
    );
    return 1;
  }
}

process.exitCode = await main(process.argv.slice(2));
