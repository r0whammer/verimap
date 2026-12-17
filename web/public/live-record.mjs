/* global document, confirm */
// Record the raw `verimap-sensors` data channel and replay it without a
// phone (docs/live-recording.md). The file format matches the Rust parser
// in crates/verimap-protocol/src/recording.rs; message contents are not
// interpreted here: replay feeds them to the same Rust validation path.

import { validateSensorMessage } from './live-sensors-view.mjs';

export const RECORDING_FORMAT = 'verimap-live-recording';
export const RECORDING_VERSION = 1;
/** Largest file accepted for replay (same as the Rust parser). */
export const MAX_FILE_BYTES = 64 * 1024 * 1024;
/** The recorder stops at this size, header reserve included. */
export const MAX_RECORD_BYTES = 48 * 1024 * 1024;
export const MAX_MESSAGES = 200_000;
export const MAX_LINE_BYTES = 64 * 1024;
export const MAX_DATA_BYTES = 8192;
export const MAX_UA_CHARS = 512;
export const MAX_RX_MS = 1e10;
const HEADER_RESERVE = 4096;
const HEADER_KEYS = [
  'format',
  'version',
  'created_unix_ms',
  'user_agent',
  'messages',
  'skipped',
  'stopped_at_cap',
].sort();
const U64_MAX = 18446744073709551615n;

const encoder = new TextEncoder();
const utf8 = (text) => encoder.encode(text).length;

export class RecordingError extends Error {
  constructor(line, code) {
    super(line ? `line ${line}: ${code}` : code);
    this.line = line;
    this.code = code;
  }
}

function cleanAgent(agent) {
  if (typeof agent !== 'string') return null;
  return Array.from(agent.replace(/\p{Cc}/gu, ''))
    .slice(0, MAX_UA_CHARS)
    .join('');
}

/** The header line (without newline). */
export function headerLine({ messages, createdUnixMs, userAgent, skipped, stoppedAtCap }) {
  return JSON.stringify({
    format: RECORDING_FORMAT,
    version: RECORDING_VERSION,
    created_unix_ms: String(Math.max(0, Math.trunc(createdUnixMs))),
    user_agent: cleanAgent(userAgent),
    messages,
    skipped,
    stopped_at_cap: stoppedAtCap,
  });
}

/** One message line (without newline). */
export const messageLine = (rxMs, data) => JSON.stringify({ rx_ms: rxMs, data });

/** A whole recording as text, from `{ rx_ms, data }` messages. */
export function serializeRecording(messages, meta) {
  const lines = messages.map((m) => messageLine(m.rx_ms, m.data) + '\n');
  return headerLine({ ...meta, messages: messages.length }) + '\n' + lines.join('');
}

/**
 * Bounded in-memory recorder. record() keeps a text message verbatim with
 * its receive time (ms since start(), never decreasing). Non-text and
 * messages over MAX_DATA_BYTES are counted in `skipped`. At the byte or
 * message cap recording stops and `stoppedAtCap` is set: nothing is dropped
 * silently.
 */
export function createRecorder({
  maxBytes = MAX_RECORD_BYTES,
  maxMessages = MAX_MESSAGES,
  now = () => performance.now(),
} = {}) {
  let lines = [];
  let bytes = HEADER_RESERVE;
  let origin = 0;
  let lastRx = 0;
  let recording = false;
  let skipped = 0;
  let stoppedAtCap = false;
  let saved = true;
  return {
    start(context = []) {
      lines = [];
      bytes = HEADER_RESERVE;
      origin = now();
      lastRx = 0;
      recording = true;
      skipped = 0;
      stoppedAtCap = false;
      saved = false;
      for (const data of context) this.record(data, origin);
    },
    stop() {
      recording = false;
    },
    record(data, received = now()) {
      if (!recording) return false;
      if (typeof data !== 'string' || data.length > MAX_DATA_BYTES || utf8(data) > MAX_DATA_BYTES) {
        skipped += 1;
        return false;
      }
      const rx = Math.max(lastRx, Math.round((received - origin) * 1000) / 1000);
      const line = messageLine(rx, data) + '\n';
      const size = utf8(line);
      if (lines.length >= maxMessages || bytes + size > maxBytes) {
        recording = false;
        stoppedAtCap = true;
        return false;
      }
      lines.push(line);
      saved = false;
      bytes += size;
      lastRx = rx;
      if (lines.length === maxMessages || bytes === maxBytes) {
        recording = false;
        stoppedAtCap = true;
      }
      return true;
    },
    markSaved() {
      saved = true;
    },
    state() {
      return {
        recording,
        messages: lines.length,
        bytes: lines.length ? bytes - HEADER_RESERVE : 0,
        maxBytes,
        skipped,
        stoppedAtCap,
        saved,
      };
    },
    /** File parts for a Blob: the header line, then every message line. */
    parts({ createdUnixMs, userAgent }) {
      const head = headerLine({
        messages: lines.length,
        createdUnixMs,
        userAgent,
        skipped,
        stoppedAtCap,
      });
      return [head + '\n', ...lines];
    },
  };
}

const plain = (value) => value !== null && typeof value === 'object' && !Array.isArray(value);
const sameKeys = (value, keys) => {
  const own = Object.keys(value).sort();
  return own.length === keys.length && own.every((k, i) => k === keys[i]);
};
const count = (value) => Number.isInteger(value) && value >= 0;

function parseJson(text, line) {
  try {
    return JSON.parse(text);
  } catch {
    throw new RecordingError(line, 'malformed');
  }
}

function parseHeader(text) {
  const value = parseJson(text, 1);
  const fail = (code) => {
    throw new RecordingError(1, code);
  };
  if (!plain(value) || value.format !== RECORDING_FORMAT) fail('unsupported_format');
  if (value.version !== RECORDING_VERSION) fail('unsupported_version');
  const ms = value.created_unix_ms;
  if (
    !sameKeys(value, HEADER_KEYS) ||
    typeof ms !== 'string' ||
    !/^(0|[1-9]\d{0,19})$/.test(ms) ||
    BigInt(ms) > U64_MAX ||
    !(value.user_agent === null || typeof value.user_agent === 'string') ||
    !(Number.isInteger(value.messages) && value.messages >= 0) ||
    !count(value.skipped) ||
    typeof value.stopped_at_cap !== 'boolean'
  )
    fail('malformed');
  const ua = value.user_agent;
  if (ua !== null && (Array.from(ua).length > MAX_UA_CHARS || /\p{Cc}/u.test(ua)))
    fail('invalid_text');
  if (value.messages > MAX_MESSAGES) fail('too_many_messages');
  return {
    createdUnixMs: ms,
    userAgent: ua,
    messages: value.messages,
    skipped: value.skipped,
    stoppedAtCap: value.stopped_at_cap,
  };
}

/**
 * Parses recording text with the Rust parser's limits and rules. Throws a
 * RecordingError with a line number (0: the whole file) and a code.
 */
export function parseRecording(text) {
  if (typeof text !== 'string') throw new RecordingError(0, 'malformed');
  if (text.length > MAX_FILE_BYTES || utf8(text) > MAX_FILE_BYTES)
    throw new RecordingError(0, 'too_large');
  const body = text.endsWith('\n') ? text.slice(0, -1) : text;
  if (!body) throw new RecordingError(0, 'empty');
  let header;
  const messages = [];
  let previous = 0;
  // Avoid allocating millions of strings for a file full of newlines.
  for (let start = 0, line = 1; start <= body.length; line += 1) {
    const end = body.indexOf('\n', start);
    const raw = body.slice(start, end < 0 ? body.length : end);
    start = end < 0 ? body.length + 1 : end + 1;
    if (
      raw.length > MAX_LINE_BYTES ||
      (raw.length * 3 > MAX_LINE_BYTES && utf8(raw) > MAX_LINE_BYTES)
    )
      throw new RecordingError(line, 'line_too_long');
    const textLine = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    if (!header) {
      header = parseHeader(textLine);
      continue;
    }
    if (messages.length >= header.messages) throw new RecordingError(line, 'count_mismatch');
    const value = parseJson(textLine, line);
    if (
      !plain(value) ||
      !sameKeys(value, ['data', 'rx_ms']) ||
      typeof value.rx_ms !== 'number' ||
      typeof value.data !== 'string'
    )
      throw new RecordingError(line, 'malformed');
    if (!(value.rx_ms >= 0 && value.rx_ms <= MAX_RX_MS))
      throw new RecordingError(line, 'invalid_rx_ms');
    if (utf8(value.data) > MAX_DATA_BYTES) throw new RecordingError(line, 'data_too_large');
    if (value.rx_ms < previous) throw new RecordingError(line, 'rx_decreasing');
    previous = value.rx_ms;
    messages.push({ rx_ms: value.rx_ms, data: value.data });
  }
  if (messages.length !== header.messages) throw new RecordingError(0, 'count_mismatch');
  return { header, messages };
}

/**
 * A stand-in for an open RTCDataChannel: consumers listen for 'message'
 * and 'close' events. close() fires 'close' once.
 */
export function createReplayChannel() {
  const channel = new EventTarget();
  channel.label = 'verimap-sensors';
  channel.readyState = 'open';
  channel.send = (data) => channel.dispatchEvent(new MessageEvent('message', { data }));
  channel.close = () => {
    if (channel.readyState === 'closed') return;
    channel.readyState = 'closed';
    channel.dispatchEvent(new Event('close'));
  };
  return channel;
}

/**
 * Dispatches recorded messages on `channel` at `speed` × the recorded pace.
 * At most `maxPerTick` messages go out per tick, so the live map's
 * 256-message buffer has room for bursts, and never more than `room()`
 * (the consumer's free buffer space), so a slow map worker pauses the
 * replay instead of overflowing. When either limits the pace, progress
 * reports how far behind the recording it is.
 */
export function playRecording(
  messages,
  channel,
  {
    speed = 1,
    tickMs = 50,
    maxPerTick = 40,
    room = () => Infinity,
    now = () => performance.now(),
    schedule = setTimeout,
    cancel = clearTimeout,
    onProgress = () => {},
    onEnd = () => {},
  } = {},
) {
  const first = messages[0]?.rx_ms ?? 0;
  const duration = (messages.at(-1)?.rx_ms ?? 0) - first;
  const start = now();
  let next = 0;
  let timer;
  let stopped = false;
  function tick() {
    timer = undefined;
    if (stopped) return;
    const due = first + (now() - start) * speed;
    const limit = Math.min(maxPerTick, Math.max(0, Math.floor(room())));
    for (let sent = 0; next < messages.length && messages[next].rx_ms <= due; sent += 1) {
      if (sent >= limit) break;
      channel.send(messages[next].data);
      next += 1;
    }
    const done = next >= messages.length;
    onProgress({
      sent: next,
      total: messages.length,
      positionMs: Math.min(due - first, duration),
      durationMs: duration,
      behindMs: done ? 0 : Math.max(0, (due - messages[next].rx_ms) / speed),
    });
    if (done) {
      stopped = true;
      onEnd();
      return;
    }
    timer = schedule(tick, tickMs);
  }
  tick();
  return {
    stop() {
      stopped = true;
      if (timer !== undefined) cancel(timer);
      timer = undefined;
    },
    get done() {
      return stopped;
    },
  };
}

const megabytes = (bytes) => (bytes / (1024 * 1024)).toFixed(1) + ' MB';
const seconds = (ms) => (ms / 1000).toFixed(1) + ' s';

/**
 * Wires the recording panel of live.html. attach(channel) records a live
 * channel while "Record sensors" is on; detach() stops recording when the
 * phone session ends. onReplay(channel) must attach the map (and sensor
 * view) to a replay channel and return `{ cleanup, room }`: a cleanup
 * function and the number of messages the map can still buffer.
 */
export function attachRecordingPanel({ onReplay, recorder = createRecorder() }) {
  const get = (selector) => document.querySelector(selector);
  const toggle = get('#record');
  const download = get('#record-download');
  const status = get('#record-status');
  const file = get('#replay-file');
  const speed = get('#replay-speed');
  const stopReplayButton = get('#replay-stop');
  const replayStatus = get('#replay-status');
  let channel;
  let replay;
  let createdUnixMs;
  let loadId = 0;
  let hello;
  let screen;

  function render(note) {
    const s = recorder.state();
    toggle.setAttribute('aria-pressed', String(s.recording));
    toggle.textContent = s.recording ? 'Stop recording' : 'Record sensors';
    download.disabled = s.messages === 0;
    if (note) {
      status.textContent = note;
      return;
    }
    const unit = s.messages === 1 ? 'message' : 'messages';
    const size = `${s.messages} ${unit} · ${megabytes(s.bytes)} of ${megabytes(s.maxBytes)}`;
    const skipped = s.skipped ? ` · ${s.skipped} not recorded (not text or too large)` : '';
    if (s.recording) status.textContent = `Recording: ${size}${skipped}`;
    else if (s.stoppedAtCap)
      status.textContent = `Stopped at the recording limit: ${size}${skipped}. Download it.`;
    else if (s.messages)
      status.textContent = `Recorded ${size}${skipped}${s.saved ? ' · downloaded' : ' · not downloaded'}`;
    else status.textContent = 'Off. Nothing is recorded.' + skipped;
  }
  const onMessage = (event) => {
    const data = event.data;
    if (recorder.state().recording) {
      recorder.record(data);
      render();
    }
    // The phone sends hello only once. Keep just the channel setup for
    // recordings begun after pairing, as the map does on a mode change.
    if (typeof data !== 'string' || data.length > 2048) return;
    if (!data.includes('"hello"') && !data.includes('"screen"')) return;
    const kind = validateSensorMessage(data).message?.kind;
    if (kind === 'hello') hello ??= data;
    if (kind === 'screen') screen = data;
  };
  function attach(next) {
    if (channel) detach();
    channel = next;
    channel.addEventListener('message', onMessage);
    render();
  }
  function detach() {
    channel?.removeEventListener('message', onMessage);
    channel = undefined;
    hello = screen = undefined;
    if (recorder.state().recording) {
      recorder.stop();
      render();
      status.textContent += ' · stopped: phone session ended';
    }
  }
  toggle.onclick = () => {
    const s = recorder.state();
    if (s.recording) {
      recorder.stop();
      render();
      return;
    }
    if (
      s.messages &&
      !s.saved &&
      !confirm(`Discard the previous recording (${s.messages} messages, not downloaded)?`)
    )
      return;
    createdUnixMs = Date.now();
    recorder.start([hello, screen].filter(Boolean));
    render(channel ? undefined : 'Recording: waiting for a phone to pair.');
  };
  download.onclick = () => {
    const parts = recorder.parts({ createdUnixMs, userAgent: navigator.userAgent });
    const url = URL.createObjectURL(new Blob(parts, { type: 'application/x-ndjson' }));
    const link = document.createElement('a');
    link.href = url;
    link.download = `verimap-live-${new Date().toISOString().replace(/[:.]/g, '-')}.jsonl`;
    link.click();
    setTimeout(() => URL.revokeObjectURL(url), 10000);
    recorder.markSaved();
    render();
  };

  function stopReplay(message) {
    loadId += 1;
    if (!replay) return;
    const { player, cleanup, channel: fake } = replay;
    replay = undefined;
    player.stop();
    fake.close();
    cleanup?.();
    stopReplayButton.hidden = true;
    toggle.disabled = false;
    if (message) replayStatus.textContent = message;
  }
  file.onchange = async () => {
    const chosen = file.files?.[0];
    file.value = '';
    if (!chosen) return;
    stopReplay();
    const id = loadId;
    if (chosen.size > MAX_FILE_BYTES) {
      replayStatus.textContent = `Refused: ${megabytes(chosen.size)} is over the ${megabytes(MAX_FILE_BYTES)} limit.`;
      return;
    }
    let parsed;
    try {
      const bytes = await chosen.arrayBuffer();
      if (id !== loadId) return;
      parsed = parseRecording(new TextDecoder('utf-8', { fatal: true }).decode(bytes));
    } catch (error) {
      if (id !== loadId) return;
      replayStatus.textContent =
        'Refused: not a valid recording (' + (error.message || 'unreadable') + ').';
      return;
    }
    if (!parsed.messages.length) {
      replayStatus.textContent = 'Refused: the recording has no messages.';
      return;
    }
    const fake = createReplayChannel();
    const { cleanup, room } = onReplay(fake);
    const factor = Number(speed.value) || 1;
    const name = chosen.name.slice(0, 80);
    const { stoppedAtCap, skipped } = parsed.header;
    const note =
      stoppedAtCap || skipped
        ? ' · the recorder ' +
          [stoppedAtCap && 'stopped at its limit', skipped && `skipped ${skipped} messages`]
            .filter(Boolean)
            .join(' and ')
        : '';
    stopReplayButton.hidden = false;
    toggle.disabled = true;
    replay = { cleanup, channel: fake };
    replay.player = playRecording(parsed.messages, fake, {
      speed: factor,
      room,
      onProgress({ sent, total, positionMs, durationMs, behindMs }) {
        replayStatus.textContent =
          `Replaying ${name} at ${factor}×: ${sent}/${total} messages · ` +
          `${seconds(positionMs)} of ${seconds(durationMs)}` +
          (behindMs > 500 ? ` · ${seconds(behindMs)} behind (paced to the map)` : '') +
          note;
      },
      onEnd() {
        replayStatus.textContent += ' · finished. The map keeps the final state.';
      },
    });
  };
  stopReplayButton.onclick = () => stopReplay('Replay stopped.');
  render();
  return { attach, detach, stopReplay };
}
