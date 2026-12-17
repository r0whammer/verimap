// Independent QR decoder used only by tests (test-live-qr-unit.mjs and
// test-live-qr.mjs). Written from the ISO/IEC 18004 tables rather than the
// encoder's formulas in web/public/live-qr.mjs. Level M, versions 1–10,
// byte mode. Throws an AssertionError naming the first failed check.
import assert from 'node:assert/strict';

// ISO/IEC 18004 Table 1 (total codewords), Table E.1 (alignment centres) and
// Table 9 (level M blocks: [count, total codewords, data codewords]).
const TOTAL = [26, 44, 70, 100, 134, 172, 196, 242, 292, 346];
const ALIGN = [
  [],
  [6, 18],
  [6, 22],
  [6, 26],
  [6, 30],
  [6, 34],
  [6, 22, 38],
  [6, 24, 42],
  [6, 26, 46],
  [6, 28, 50],
];
const BLOCKS_M = [
  [[1, 26, 16]],
  [[1, 44, 28]],
  [[1, 70, 44]],
  [[2, 50, 32]],
  [[2, 67, 43]],
  [[4, 43, 27]],
  [[4, 49, 31]],
  [
    [2, 60, 38],
    [2, 61, 39],
  ],
  [
    [3, 58, 36],
    [2, 59, 37],
  ],
  [
    [4, 69, 43],
    [1, 70, 44],
  ],
];
// Mask conditions in the standard's (row i, column j) form.
const MASK = [
  (i, j) => (i + j) % 2 === 0,
  (i) => i % 2 === 0,
  (i, j) => j % 3 === 0,
  (i, j) => (i + j) % 3 === 0,
  (i, j) => (Math.floor(i / 2) + Math.floor(j / 3)) % 2 === 0,
  (i, j) => ((i * j) % 2) + ((i * j) % 3) === 0,
  (i, j) => (((i * j) % 2) + ((i * j) % 3)) % 2 === 0,
  (i, j) => (((i * j) % 3) + ((i + j) % 2)) % 2 === 0,
];

// Polynomial remainder over GF(2), bit by bit.
function gf2Remainder(value, generator) {
  const degree = Math.floor(Math.log2(generator));
  for (let bit = Math.floor(Math.log2(value || 1)); bit >= degree; bit--) {
    if ((value >>> bit) & 1) value ^= generator << (bit - degree);
  }
  return value;
}

// GF(256) log/antilog tables, primitive polynomial 0x11d.
const EXP = new Array(512);
const LOG = new Array(256);
for (let i = 0, x = 1; i < 255; i++, x = x & 0x80 ? ((x << 1) ^ 0x11d) & 0xff : x << 1) {
  EXP[i] = EXP[i + 255] = x;
  LOG[x] = i;
}
const mul = (a, b) => (a && b ? EXP[LOG[a] + LOG[b]] : 0);

export function decodeQr(matrix) {
  const size = matrix.length;
  const version = (size - 17) / 4;
  assert.ok(Number.isInteger(version) && version >= 1 && version <= 10, `size ${size}`);
  const dark = (i, j) => matrix[i][j] === true || matrix[i][j] === '1';
  for (const row of matrix) assert.equal(row.length, size);

  // Finder patterns with separators, and timing patterns.
  for (const [r0, c0] of [
    [0, 0],
    [0, size - 7],
    [size - 7, 0],
  ]) {
    for (let i = -1; i <= 7; i++) {
      for (let j = -1; j <= 7; j++) {
        const r = r0 + i;
        const c = c0 + j;
        if (r < 0 || c < 0 || r >= size || c >= size) continue;
        const ring = Math.max(Math.abs(i - 3), Math.abs(j - 3));
        assert.equal(dark(r, c), ring <= 1 || ring === 3, `finder at ${r},${c}`);
      }
    }
  }
  for (let k = 8; k < size - 8; k++) {
    assert.equal(dark(6, k), k % 2 === 0, 'horizontal timing');
    assert.equal(dark(k, 6), k % 2 === 0, 'vertical timing');
  }
  assert.ok(dark(size - 8, 8), 'dark module');

  // Format information: both copies, BCH(15,5) with generator 0x537.
  const read = (cells) => cells.reduce((acc, [r, c]) => (acc << 1) | (dark(r, c) ? 1 : 0), 0);
  const first = [
    ...[0, 1, 2, 3, 4, 5, 7, 8].map((c) => [8, c]),
    ...[7, 5, 4, 3, 2, 1, 0].map((r) => [r, 8]),
  ];
  const second = [
    ...[0, 1, 2, 3, 4, 5, 6].map((k) => [size - 1 - k, 8]),
    ...[7, 6, 5, 4, 3, 2, 1, 0].map((k) => [8, size - 1 - k]),
  ];
  const format = read(first) ^ 0x5412;
  assert.equal(read(second) ^ 0x5412, format, 'format copies differ');
  assert.equal(gf2Remainder(format, 0x537), 0, 'format BCH');
  assert.equal(format >>> 13, 0b00, 'error-correction level M');
  const mask = (format >>> 10) & 7;

  const reserved = Array.from({ length: size }, () => new Array(size).fill(false));
  const reserve = (r, c, h, w) => {
    for (let i = r; i < r + h; i++) for (let j = c; j < c + w; j++) reserved[i][j] = true;
  };
  reserve(0, 0, 9, 9);
  reserve(0, size - 8, 9, 8);
  reserve(size - 8, 0, 8, 9);
  reserve(6, 0, 1, size);
  reserve(0, 6, size, 1);
  const centres = ALIGN[version - 1];
  for (const r of centres) {
    for (const c of centres) {
      // Skip only the three centres that fall inside a finder pattern.
      if ((r < 9 && c < 9) || (r < 9 && c > size - 9) || (r > size - 9 && c < 9)) continue;
      for (let i = -2; i <= 2; i++) {
        for (let j = -2; j <= 2; j++) {
          assert.equal(dark(r + i, c + j), Math.max(Math.abs(i), Math.abs(j)) !== 1, 'alignment');
        }
      }
      reserve(r - 2, c - 2, 5, 5);
    }
  }
  if (version >= 7) {
    // Version information: 6 × 3 blocks, BCH(18,6) with generator 0x1f25.
    let a = 0;
    let b = 0;
    for (let k = 17; k >= 0; k--) {
      const i = Math.floor(k / 3);
      const j = size - 11 + (k % 3);
      a = (a << 1) | (dark(i, j) ? 1 : 0); // upper right: row i, column j
      b = (b << 1) | (dark(j, i) ? 1 : 0); // lower left: transposed
    }
    assert.equal(a, b, 'version copies differ');
    assert.equal(a >>> 12, version);
    assert.equal(gf2Remainder(a, 0x1f25), 0, 'version BCH');
    reserve(0, size - 11, 6, 3);
    reserve(size - 11, 0, 3, 6);
  }

  // Read the zigzag from the bottom-right corner.
  const bits = [];
  let upward = true;
  for (let col = size - 1; col > 0; col -= 2) {
    if (col === 6) col--;
    for (let step = 0; step < size; step++) {
      const row = upward ? size - 1 - step : step;
      for (const c of [col, col - 1]) {
        if (!reserved[row][c]) bits.push(dark(row, c) !== MASK[mask](row, c) ? 1 : 0);
      }
    }
    upward = !upward;
  }
  const codewords = [];
  for (let k = 0; k + 8 <= bits.length; k += 8) {
    codewords.push(bits.slice(k, k + 8).reduce((acc, bit) => (acc << 1) | bit, 0));
  }
  assert.equal(codewords.length, TOTAL[version - 1], 'codeword count');
  assert.ok(bits.length - codewords.length * 8 < 8, 'remainder bits');

  // De-interleave: data codewords column by column, then EC codewords.
  const blocks = BLOCKS_M[version - 1].flatMap(([count, total, data]) =>
    Array.from({ length: count }, () => ({ total, data, words: [] })),
  );
  let next = 0;
  const maxData = Math.max(...blocks.map((block) => block.data));
  for (let k = 0; k < maxData; k++) {
    for (const block of blocks) if (k < block.data) block.words.push(codewords[next++]);
  }
  const ec = blocks[0].total - blocks[0].data;
  for (let k = 0; k < ec; k++) for (const block of blocks) block.words.push(codewords[next++]);
  assert.equal(next, codewords.length);

  // Every syndrome S_k = c(α^k), k < ec, is zero for a valid codeword.
  for (const block of blocks) {
    for (let k = 0; k < ec; k++) {
      const syndrome = block.words.reduce((acc, word) => mul(acc, EXP[k]) ^ word, 0);
      assert.equal(syndrome, 0, 'Reed–Solomon syndrome');
    }
  }

  // Byte-mode segment, terminator and pad codewords.
  const data = blocks.flatMap((block) => block.words.slice(0, block.data));
  const stream = data.flatMap((word) => [7, 6, 5, 4, 3, 2, 1, 0].map((s) => (word >>> s) & 1));
  let at = 0;
  const take = (n) => {
    let value = 0;
    for (let k = 0; k < n; k++) value = (value << 1) | stream[at++];
    return value;
  };
  assert.equal(take(4), 0b0100, 'byte mode');
  const length = take(version < 10 ? 8 : 16);
  const bytes = Array.from({ length }, () => take(8));
  const terminator = Math.min(4, stream.length - at);
  assert.equal(take(terminator), 0, 'terminator');
  while (at % 8) assert.equal(take(1), 0, 'zero padding');
  for (let pad = 0xec; at < stream.length; pad ^= 0xec ^ 0x11) assert.equal(take(8), pad, 'pad');
  return {
    version,
    mask,
    text: new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(bytes)),
  };
}
