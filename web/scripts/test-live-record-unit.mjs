// Deterministic tests for web/public/live-record.mjs (no browser needed):
// node web/scripts/test-live-record-unit.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
  MAX_DATA_BYTES,
  MAX_LINE_BYTES,
  MAX_MESSAGES,
  MAX_UA_CHARS,
  RecordingError,
  createRecorder,
  createReplayChannel,
  headerLine,
  messageLine,
  parseRecording,
  playRecording,
  serializeRecording,
} from '../public/live-record.mjs';

const root = new URL('../../fixtures/', import.meta.url);
const sensorLines = readFileSync(new URL('live-sensors-v1/valid.jsonl', root), 'utf8')
  .split('\n')
  .filter(Boolean);
const walk = readFileSync(new URL('live-recording-v1/walk.jsonl', root), 'utf8');

function code(text) {
  try {
    parseRecording(text);
  } catch (error) {
    assert.ok(error instanceof RecordingError);
    return [error.line, error.code];
  }
  assert.fail('expected a RecordingError');
}
const meta = { createdUnixMs: 1765800000000, userAgent: 'ua', skipped: 0, stoppedAtCap: false };
const header = (overrides = {}) =>
  JSON.stringify({ ...JSON.parse(headerLine({ ...meta, messages: 1 })), ...overrides });
const file = (head, ...lines) => [head, ...lines].join('\n') + '\n';
const msg = (rx, data = 'x') => messageLine(rx, data);

// The fixture parses to the sensor fixture's raw lines, verbatim.
const parsed = parseRecording(walk);
assert.deepEqual(
  parsed.messages.map((m) => m.data),
  sensorLines,
);
assert.equal(parsed.header.messages, sensorLines.length);
assert.equal(parsed.header.createdUnixMs, '1765800000000');
assert.equal(parsed.header.userAgent, 'VeriMap synthetic fixture');
// The generator reproduces the committed fixture exactly.
assert.equal(
  serializeRecording(parsed.messages, {
    createdUnixMs: 1765800000000,
    userAgent: 'VeriMap synthetic fixture',
    skipped: 0,
    stoppedAtCap: false,
  }),
  walk,
);

// Header rules.
assert.deepEqual(code(''), [0, 'empty']);
assert.deepEqual(code('\n'), [0, 'empty']);
assert.deepEqual(code('nope\n'), [1, 'malformed']);
assert.deepEqual(code(file('[]')), [1, 'unsupported_format']);
assert.deepEqual(code(file(header({ format: 'x' }))), [1, 'unsupported_format']);
assert.deepEqual(code(file(header({ version: 2, extra: 1 }))), [1, 'unsupported_version']);
assert.deepEqual(code(file(header({ extra: 1 }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ created_unix_ms: 5 }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ created_unix_ms: '018' }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ created_unix_ms: '18446744073709551616' }), msg(0))), [
  1,
  'malformed',
]);
assert.deepEqual(code(file(header({ messages: -1 }))), [1, 'malformed']);
assert.deepEqual(code(file(header({ messages: 1.5 }))), [1, 'malformed']);
assert.deepEqual(code(file(header({ skipped: '0' }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ stopped_at_cap: 0 }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ user_agent: 7 }), msg(0))), [1, 'malformed']);
assert.deepEqual(code(file(header({ user_agent: 'a\u0007' }), msg(0))), [1, 'invalid_text']);
assert.deepEqual(code(file(header({ user_agent: 'u'.repeat(MAX_UA_CHARS + 1) }), msg(0))), [
  1,
  'invalid_text',
]);
assert.deepEqual(code(file(header({ messages: MAX_MESSAGES + 1 }))), [1, 'too_many_messages']);
assert.equal(parseRecording(file(header({ user_agent: null }), msg(0))).header.userAgent, null);

// Message rules.
assert.deepEqual(code(file(header(), msg(0), msg(1))), [3, 'count_mismatch']);
assert.deepEqual(code(file(header({ messages: 2 }), msg(0))), [0, 'count_mismatch']);
assert.deepEqual(code(file(header(), '{"rx_ms":1,"data":"a","x":1}')), [2, 'malformed']);
assert.deepEqual(code(file(header(), '{"rx_ms":"1","data":"a"}')), [2, 'malformed']);
assert.deepEqual(code(file(header(), '{"rx_ms":1,"data":7}')), [2, 'malformed']);
assert.deepEqual(code(file(header(), 'null')), [2, 'malformed']);
assert.deepEqual(code(file(header(), '')), [2, 'malformed']);
assert.deepEqual(code(file(header(), msg(-1))), [2, 'invalid_rx_ms']);
assert.deepEqual(code(file(header(), msg(2e10))), [2, 'invalid_rx_ms']);
assert.deepEqual(code(file(header(), msg(1, 'é'.repeat(MAX_DATA_BYTES / 2 + 1)))), [
  2,
  'data_too_large',
]);
assert.deepEqual(code(file(header({ messages: 2 }), msg(5), msg(4))), [3, 'rx_decreasing']);
assert.deepEqual(code(file(header(), 'x'.repeat(MAX_LINE_BYTES + 1))), [2, 'line_too_long']);
assert.deepEqual(
  code(file(header(), msg(1, '\u0001'.repeat(MAX_DATA_BYTES)) + ' '.repeat(30000))),
  [2, 'line_too_long'],
);
assert.deepEqual(code(42), [0, 'malformed']);
// CRLF and a missing final newline are tolerated.
assert.equal(parseRecording(file(header(), msg(0)).replace(/\n/g, '\r\n')).messages.length, 1);
assert.equal(parseRecording(header() + '\n' + msg(0)).messages.length, 1);
assert.equal(new RecordingError(0, 'too_large').message, 'too_large');

// Recorder: verbatim, monotone times, counted skips, visible stop at the cap.
let clock = 1000;
const recorder = createRecorder({ maxBytes: 4096 + 120, maxMessages: 3, now: () => clock });
assert.equal(recorder.record('ignored while off'), false);
assert.deepEqual(recorder.state(), {
  recording: false,
  messages: 0,
  bytes: 0,
  maxBytes: 4216,
  skipped: 0,
  stoppedAtCap: false,
  saved: true,
});
recorder.start();
clock = 1010.12345;
assert.equal(recorder.record('{"a":1}'), true);
assert.equal(recorder.record(new ArrayBuffer(4)), false);
assert.equal(recorder.record('x'.repeat(MAX_DATA_BYTES + 1)), false);
assert.equal(recorder.record('é'.repeat(MAX_DATA_BYTES / 2 + 1)), false);
assert.equal(recorder.state().skipped, 3);
clock = 1005; // never goes backwards in the file
assert.equal(recorder.record('b"\n'), true);
assert.equal(recorder.state().saved, false);
assert.equal(recorder.record('y'.repeat(80)), false, 'byte cap');
assert.equal(recorder.state().stoppedAtCap, true);
assert.equal(recorder.state().recording, false);
assert.equal(recorder.record('after cap'), false);
const text = recorder.parts({ createdUnixMs: 42.9, userAgent: 'agent\u0000x' }).join('');
const round = parseRecording(text);
assert.deepEqual(round.messages, [
  { rx_ms: 10.123, data: '{"a":1}' },
  { rx_ms: 10.123, data: 'b"\n' },
]);
assert.deepEqual(round.header, {
  createdUnixMs: '42',
  userAgent: 'agentx',
  messages: 2,
  skipped: 3,
  stoppedAtCap: true,
});
recorder.markSaved();
assert.equal(recorder.state().saved, true);
recorder.start();
assert.equal(recorder.state().messages, 0);
recorder.record('1');
recorder.markSaved();
recorder.record('2');
assert.equal(recorder.state().saved, false);
recorder.record('3');
assert.equal(recorder.state().recording, false);
assert.equal(recorder.record('4'), false, 'message cap');
assert.equal(recorder.state().messages, 3);
assert.equal(recorder.state().stoppedAtCap, true);
recorder.start(['setup']);
assert.deepEqual(parseRecording(recorder.parts(meta).join('')).messages, [
  { rx_ms: 0, data: 'setup' },
]);
recorder.start();
recorder.record('z');
recorder.stop();
assert.equal(recorder.state().recording, false);
assert.equal(recorder.state().stoppedAtCap, false);
assert.equal(
  JSON.parse(headerLine({ ...meta, userAgent: undefined, messages: 0 })).user_agent,
  null,
);
assert.equal(
  JSON.parse(headerLine({ ...meta, createdUnixMs: -5, messages: 0 })).created_unix_ms,
  '0',
);

// Replay channel.
const channel = createReplayChannel();
const seen = [];
let closes = 0;
channel.addEventListener('message', (event) => seen.push(event.data));
channel.addEventListener('close', () => (closes += 1));
assert.equal(channel.readyState, 'open');
channel.send('hi');
channel.close();
channel.close();
assert.deepEqual(seen, ['hi']);
assert.equal(closes, 1);
assert.equal(channel.readyState, 'closed');

// Paced playback with a fake clock and scheduler.
function harness(messages, options) {
  let now = 0;
  const queue = [];
  const out = createReplayChannel();
  const got = [];
  const progress = [];
  let ended = 0;
  out.addEventListener('message', (event) => got.push(event.data));
  const player = playRecording(messages, out, {
    now: () => now,
    schedule: (fn) => (queue.push(fn), queue.length),
    cancel: (id) => (queue[id - 1] = null),
    onProgress: (p) => progress.push(p),
    onEnd: () => (ended += 1),
    ...options,
  });
  const step = (ms) => {
    now += ms;
    const fn = queue.shift();
    fn?.();
  };
  return { player, got, progress, step, ended: () => ended, queue };
}
const timed = [0, 0, 100, 250, 1000].map((rx, i) => ({ rx_ms: rx + 500, data: String(i) }));
let h = harness(timed, { speed: 2 });
assert.deepEqual(h.got, ['0', '1']);
h.step(50); // due 100 ms into the recording
assert.deepEqual(h.got, ['0', '1', '2']);
h.step(75); // 250
assert.deepEqual(h.got, ['0', '1', '2', '3']);
assert.equal(h.player.done, false);
h.step(400); // 1050
assert.deepEqual(h.got, ['0', '1', '2', '3', '4']);
assert.equal(h.ended(), 1);
assert.equal(h.player.done, true);
assert.deepEqual(h.progress.at(-1), {
  sent: 5,
  total: 5,
  positionMs: 1000,
  durationMs: 1000,
  behindMs: 0,
});
// The per-tick cap limits the pace and reports lag.
const burst = Array.from({ length: 10 }, (_, i) => ({ rx_ms: 0, data: String(i) }));
h = harness(burst, { maxPerTick: 4 });
assert.equal(h.got.length, 4);
h.step(1000);
assert.equal(h.got.length, 8);
assert.equal(h.progress.at(-1).behindMs, 1000);
h.player.stop();
assert.equal(h.queue[0], null, 'stop cancels the pending tick');
h.step(10);
assert.equal(h.got.length, 8);
h.player.stop();
// A full consumer buffer pauses playback; it resumes when room frees up.
let free = 3;
h = harness(burst, { room: () => free });
assert.equal(h.got.length, 3);
free = -2;
h.step(50);
assert.equal(h.got.length, 3);
assert.equal(h.player.done, false);
free = 2.5;
h.step(50);
assert.equal(h.got.length, 5);
free = Infinity;
h.step(50);
assert.equal(h.got.length, 10);
assert.equal(h.ended(), 1);
// An empty recording ends at once.
h = harness([], {});
assert.equal(h.ended(), 1);
assert.deepEqual(h.progress[0], { sent: 0, total: 0, positionMs: 0, durationMs: 0, behindMs: 0 });

// Desktop-produced relative poses are ordinary recording lines.
{
  const poses = createRecorder({ now: () => 0 });
  poses.start();
  const line =
    '{"v":1,"kind":"relative_pose","source":"desktop-vio:frame-tap","seq":"0","t_us":"1","tracking":"lost","reset":false,"position_m":null,"quat_xyzw":null,"sigma_m":null}';
  assert.equal(poses.record(line), true);
  const parsed = parseRecording(poses.parts({ createdUnixMs: 1, userAgent: null }).join(''));
  assert.equal(parsed.messages[0].data, line);
}

console.log('live-record unit tests passed');
