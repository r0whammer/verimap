// Regenerates fixtures/live-recording-v1/walk.jsonl from the sensor fixture:
// node web/scripts/make-live-recording-fixture.mjs
import { readFileSync, writeFileSync } from 'node:fs';
import { serializeRecording } from '../public/live-record.mjs';

const root = new URL('../../fixtures/', import.meta.url);
const lines = readFileSync(new URL('live-sensors-v1/valid.jsonl', root), 'utf8')
  .split('\n')
  .filter(Boolean);
// Synthetic desktop receive times: 40 ms apart, with a burst of two.
const messages = lines.map((data, i) => ({ rx_ms: i * 40 + (i === 5 ? -40 : 0) + 0.25, data }));
writeFileSync(
  new URL('live-recording-v1/walk.jsonl', root),
  serializeRecording(messages, {
    createdUnixMs: 1765800000000,
    userAgent: 'VeriMap synthetic fixture',
    skipped: 0,
    stoppedAtCap: false,
  }),
);
