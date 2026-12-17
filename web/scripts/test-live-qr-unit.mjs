// Deterministic tests for web/public/live-qr.mjs: node web/scripts/test-live-qr-unit.mjs
//
// 1. Symbols must equal libqrencode 4.1.1 output module-for-module (with the
//    same mask; fixtures/live-qr/libqrencode-4.1.1.json).
// 2. The independent decoder in qr-decode.mjs, written from the ISO 18004 tables
//    rather than the encoder's formulas, must read every symbol back to the
//    original text: format and version BCH checks, function patterns,
//    zigzag placement, unmasking, de-interleaving, Reed–Solomon syndromes
//    and byte-mode parsing.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { encodeQr, pairingUrl, qrPath, readPairingCode } from '../public/live-qr.mjs';
import { decodeQr as decode } from './qr-decode.mjs';

// 1. Byte-for-byte agreement with libqrencode, which the decoder also accepts.
const fixture = JSON.parse(
  readFileSync(new URL('../../fixtures/live-qr/libqrencode-4.1.1.json', import.meta.url), 'utf8'),
);
const seenVersions = new Set();
for (const symbol of fixture.symbols) {
  const reference = decode(symbol.rows);
  assert.equal(reference.text, symbol.text);
  assert.equal(reference.version, symbol.version);
  const ours = encodeQr(symbol.text, { mask: reference.mask });
  assert.equal(ours.version, symbol.version);
  assert.equal(ours.size, symbol.size);
  assert.deepEqual(
    ours.modules.map((row) => row.map((d) => (d ? '1' : '0')).join('')),
    symbol.rows,
    `matrix for ${JSON.stringify(symbol.text)} (mask ${reference.mask})`,
  );
  seenVersions.add(symbol.version);
}
assert.deepEqual([...seenVersions], [1, 4, 6, 8, 10]);

// 2. Round trip through the independent decoder: every mask, many lengths.
const url = pairingUrl('https://192.168.5.209:4173', '123456');
assert.equal(url, 'https://192.168.5.209:4173/camera.html#code=123456');
for (let mask = 0; mask < 8; mask++) {
  const symbol = encodeQr(url, { mask });
  assert.deepEqual(decode(symbol.modules), { version: 4, mask, text: url });
}
for (let length = 0; length <= 213; length += 7) {
  const text = Array.from({ length }, (_, i) => String.fromCharCode(32 + ((i * 37) % 95))).join('');
  const symbol = encodeQr(text);
  assert.equal(decode(symbol.modules).text, text, `length ${length}`);
}
for (const origin of ['https://10.0.0.2:4443', 'https://172.31.255.255:65535']) {
  for (const code of ['000000', '999999', '100000']) {
    const text = pairingUrl(origin, code);
    const symbol = encodeQr(text);
    assert.ok(symbol.version <= 4, 'a pairing link fits version 4');
    assert.equal(decode(symbol.modules).text, text);
  }
}
assert.equal(encodeQr('x', { minVersion: 7 }).version, 7);
assert.equal(decode(encodeQr('x', { minVersion: 7 }).modules).text, 'x');
assert.equal(decode(encodeQr(213).modules).text, '213');
assert.throws(() => encodeQr('x'.repeat(214)), RangeError);
assert.throws(() => encodeQr('x', { mask: 8 }), RangeError);
assert.throws(() => encodeQr('x', { mask: 1.5 }), RangeError);

// The decoder rejects a damaged symbol (one flipped data module).
const damaged = encodeQr(url, { mask: 2 }).modules.map((row) => row.slice());
damaged[20][20] = !damaged[20][20];
assert.throws(() => decode(damaged), /syndrome|pad|terminator|mode/);

// Automatic mask selection picks one of the eight valid masks.
const chosen = encodeQr(url);
assert.ok(chosen.mask >= 0 && chosen.mask < 8);
assert.equal(decode(chosen.modules).mask, chosen.mask);

// 3. SVG path covers exactly the dark modules, shifted by the quiet zone.
const path = qrPath(chosen, 4);
const covered = new Set();
for (const [, x, y, w] of path.matchAll(/M(\d+) (\d+)h(\d+)v1h-\3z/g)) {
  for (let k = 0; k < Number(w); k++) covered.add(`${Number(x) + k - 4},${Number(y) - 4}`);
}
const expected = new Set();
chosen.modules.forEach((row, y) => row.forEach((d, x) => d && expected.add(`${x},${y}`)));
assert.deepEqual(covered, expected);
assert.equal(path.replace(/M(\d+) (\d+)h(\d+)v1h-\3z/g, ''), '');

// 4. Pairing fragment parsing.
assert.equal(readPairingCode('#code=123456'), '123456');
assert.equal(readPairingCode('#code=000000'), '000000');
assert.equal(readPairingCode(''), undefined);
assert.equal(readPairingCode(undefined), undefined);
assert.equal(readPairingCode('#other=1'), undefined);
for (const bad of [
  '#code=',
  '#code=12345',
  '#code=1234567',
  '#code=12345a',
  '#code=123456\n',
  '#code=١٢٣٤٥٦',
]) {
  assert.equal(readPairingCode(bad), null, JSON.stringify(bad));
}

console.log('QR encoder matches libqrencode and round-trips through an independent decoder');
