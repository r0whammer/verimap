// SPDX-License-Identifier: MIT
// Minimal first-party QR code encoder (ISO/IEC 18004) for the pairing link.
// Byte mode only, error correction level M, versions 1–10 (up to 213 bytes),
// with automatic mask selection. No network access and no dependencies.
// Structure follows the public algorithm description; tested against an
// independent decoder in web/scripts/test-live-qr-unit.mjs.

// Level M error-correction codewords per block and number of blocks, by version.
const ECC_PER_BLOCK = [10, 16, 26, 18, 24, 16, 18, 22, 22, 26];
const BLOCKS = [1, 1, 1, 2, 2, 4, 4, 4, 5, 5];
const MAX_VERSION = ECC_PER_BLOCK.length;
const FORMAT_LEVEL_M = 0;

/** Total data + EC codewords that fit in a version's data area. */
export function rawCodewords(version) {
  let modules = (16 * version + 128) * version + 64;
  if (version >= 2) {
    const align = Math.floor(version / 7) + 2;
    modules -= (25 * align - 10) * align - 55;
    if (version >= 7) modules -= 36;
  }
  return Math.floor(modules / 8);
}

/** Data codewords available at level M. */
export function dataCodewords(version) {
  return rawCodewords(version) - ECC_PER_BLOCK[version - 1] * BLOCKS[version - 1];
}

/** Centre coordinates of alignment patterns along one axis. */
export function alignmentPositions(version) {
  if (version === 1) return [];
  const count = Math.floor(version / 7) + 2;
  const size = version * 4 + 17;
  const step = Math.ceil((version * 4 + 4) / (count * 2 - 2)) * 2;
  const result = [6];
  for (let pos = size - 7; result.length < count; pos -= step) result.splice(1, 0, pos);
  return result;
}

// GF(256) with the QR polynomial x^8 + x^4 + x^3 + x^2 + 1.
export function gfMultiply(x, y) {
  let z = 0;
  for (let i = 7; i >= 0; i--) {
    z = (z << 1) ^ ((z >>> 7) * 0x11d);
    z ^= ((y >>> i) & 1) * x;
  }
  return z;
}

function reedSolomonDivisor(degree) {
  const result = new Array(degree).fill(0);
  result[degree - 1] = 1;
  let root = 1;
  for (let i = 0; i < degree; i++) {
    for (let j = 0; j < degree; j++) {
      result[j] = gfMultiply(result[j], root);
      if (j + 1 < degree) result[j] ^= result[j + 1];
    }
    root = gfMultiply(root, 2);
  }
  return result;
}

function reedSolomonRemainder(data, divisor) {
  const result = new Array(divisor.length).fill(0);
  for (const byte of data) {
    const factor = byte ^ result.shift();
    result.push(0);
    divisor.forEach((coefficient, i) => {
      result[i] ^= gfMultiply(coefficient, factor);
    });
  }
  return result;
}

/** 15-bit format information (level M and the mask), BCH-coded and masked. */
export function formatBits(mask) {
  const data = (FORMAT_LEVEL_M << 3) | mask;
  let rem = data;
  for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >>> 9) * 0x537);
  return ((data << 10) | rem) ^ 0x5412;
}

/** 18-bit version information for versions 7 and above. */
export function versionBits(version) {
  let rem = version;
  for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >>> 11) * 0x1f25);
  return (version << 12) | rem;
}

const MASKS = [
  (x, y) => (x + y) % 2 === 0,
  (x, y) => y % 2 === 0,
  (x) => x % 3 === 0,
  (x, y) => (x + y) % 3 === 0,
  (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0,
  (x, y) => ((x * y) % 2) + ((x * y) % 3) === 0,
  (x, y) => (((x * y) % 2) + ((x * y) % 3)) % 2 === 0,
  (x, y) => (((x + y) % 2) + ((x * y) % 3)) % 2 === 0,
];
export const maskPattern = (mask, x, y) => MASKS[mask](x, y);

/** Data codewords: byte-mode header, payload, terminator and pad bytes. */
function encodeData(bytes, version) {
  const bits = [];
  const push = (value, length) => {
    for (let i = length - 1; i >= 0; i--) bits.push((value >>> i) & 1);
  };
  push(0b0100, 4);
  push(bytes.length, version < 10 ? 8 : 16);
  for (const byte of bytes) push(byte, 8);
  const capacity = dataCodewords(version) * 8;
  push(0, Math.min(4, capacity - bits.length));
  push(0, (8 - (bits.length % 8)) % 8);
  const result = [];
  for (let i = 0; i < bits.length; i += 8) {
    result.push(bits.slice(i, i + 8).reduce((acc, bit) => (acc << 1) | bit, 0));
  }
  for (let pad = 0xec; result.length < capacity / 8; pad ^= 0xec ^ 0x11) result.push(pad);
  return result;
}

/** Split into blocks, append EC codewords, and interleave (ISO 18004 §7.6). */
function interleave(data, version) {
  const blockCount = BLOCKS[version - 1];
  const eccLength = ECC_PER_BLOCK[version - 1];
  const raw = rawCodewords(version);
  const shortBlocks = blockCount - (raw % blockCount);
  const shortLength = Math.floor(raw / blockCount);
  const divisor = reedSolomonDivisor(eccLength);
  const blocks = [];
  for (let i = 0, k = 0; i < blockCount; i++) {
    const block = data.slice(k, k + shortLength - eccLength + (i < shortBlocks ? 0 : 1));
    k += block.length;
    const ecc = reedSolomonRemainder(block, divisor);
    if (i < shortBlocks) block.push(0);
    blocks.push(block.concat(ecc));
  }
  const result = [];
  for (let i = 0; i < blocks[0].length; i++) {
    blocks.forEach((block, j) => {
      if (i !== shortLength - eccLength || j >= shortBlocks) result.push(block[i]);
    });
  }
  return result;
}

/** Matrix with function patterns drawn; `reserved` marks non-data modules. */
export function functionPatterns(version) {
  const size = version * 4 + 17;
  const modules = Array.from({ length: size }, () => new Array(size).fill(false));
  const reserved = Array.from({ length: size }, () => new Array(size).fill(false));
  const set = (x, y, dark) => {
    modules[y][x] = dark;
    reserved[y][x] = true;
  };
  for (let i = 0; i < size; i++) {
    set(6, i, i % 2 === 0);
    set(i, 6, i % 2 === 0);
  }
  for (const [cx, cy] of [
    [3, 3],
    [size - 4, 3],
    [3, size - 4],
  ]) {
    for (let dy = -4; dy <= 4; dy++) {
      for (let dx = -4; dx <= 4; dx++) {
        const x = cx + dx;
        const y = cy + dy;
        const distance = Math.max(Math.abs(dx), Math.abs(dy));
        if (x >= 0 && x < size && y >= 0 && y < size) set(x, y, distance !== 2 && distance !== 4);
      }
    }
  }
  const align = alignmentPositions(version);
  const last = align.length - 1;
  align.forEach((cx, i) => {
    align.forEach((cy, j) => {
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) return;
      for (let dy = -2; dy <= 2; dy++) {
        for (let dx = -2; dx <= 2; dx++) {
          set(cx + dx, cy + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
        }
      }
    });
  });
  drawFormat(set, size, 0);
  if (version >= 7) {
    const bits = versionBits(version);
    for (let i = 0; i < 18; i++) {
      const dark = ((bits >>> i) & 1) === 1;
      const a = size - 11 + (i % 3);
      const b = Math.floor(i / 3);
      set(a, b, dark);
      set(b, a, dark);
    }
  }
  return { size, modules, reserved };
}

function drawFormat(set, size, mask) {
  const bits = formatBits(mask);
  const bit = (i) => ((bits >>> i) & 1) === 1;
  for (let i = 0; i <= 5; i++) set(8, i, bit(i));
  set(8, 7, bit(6));
  set(8, 8, bit(7));
  set(7, 8, bit(8));
  for (let i = 9; i < 15; i++) set(14 - i, 8, bit(i));
  for (let i = 0; i < 8; i++) set(size - 1 - i, 8, bit(i));
  for (let i = 8; i < 15; i++) set(8, size - 15 + i, bit(i));
  set(8, size - 8, true);
}

/** Data module coordinates in placement order (two-column zigzag). */
export function dataModuleOrder(size, reserved) {
  const order = [];
  for (let right = size - 1; right >= 1; right -= 2) {
    if (right === 6) right = 5;
    for (let vert = 0; vert < size; vert++) {
      for (let j = 0; j < 2; j++) {
        const x = right - j;
        const upward = ((right + 1) & 2) === 0;
        const y = upward ? size - 1 - vert : vert;
        if (!reserved[y][x]) order.push([x, y]);
      }
    }
  }
  return order;
}

/** ISO 18004 §7.8.3 penalty score; lower is easier to scan. */
export function penalty(modules) {
  const size = modules.length;
  let score = 0;
  const line = (get) => {
    let run = 1;
    const values = [];
    for (let i = 0; i < size; i++) values.push(get(i));
    for (let i = 1; i <= size; i++) {
      if (i < size && values[i] === values[i - 1]) run++;
      else {
        if (run >= 5) score += run - 2;
        run = 1;
      }
    }
    const text = values.map((dark) => (dark ? '1' : '0')).join('');
    for (const pattern of ['10111010000', '00001011101']) {
      for (let i = text.indexOf(pattern); i !== -1; i = text.indexOf(pattern, i + 1)) score += 40;
    }
  };
  for (let i = 0; i < size; i++) {
    line((x) => modules[i][x]);
    line((y) => modules[y][i]);
  }
  for (let y = 0; y + 1 < size; y++) {
    for (let x = 0; x + 1 < size; x++) {
      const c = modules[y][x];
      if (c === modules[y][x + 1] && c === modules[y + 1][x] && c === modules[y + 1][x + 1]) {
        score += 3;
      }
    }
  }
  const dark = modules.flat().filter(Boolean).length;
  const total = size * size;
  score += Math.floor(Math.abs(dark * 20 - total * 10) / total) * 10;
  return score;
}

/**
 * Encode `text` (UTF-8) as a QR code. Returns `{ version, mask, size, modules }`
 * where `modules[y][x]` is true for a dark module. `options.mask` forces a mask
 * (0–7); `options.minVersion` forces a larger symbol.
 */
export function encodeQr(text, options = {}) {
  const bytes = [...new TextEncoder().encode(String(text))];
  let version = Math.max(1, options.minVersion ?? 1);
  while (version <= MAX_VERSION) {
    const header = 4 + (version < 10 ? 8 : 16);
    if (header + bytes.length * 8 <= dataCodewords(version) * 8) break;
    version++;
  }
  if (version > MAX_VERSION) throw RangeError('QR payload too long');
  const codewords = interleave(encodeData(bytes, version), version);
  const { size, modules: base, reserved } = functionPatterns(version);
  const order = dataModuleOrder(size, reserved);
  const build = (mask) => {
    const modules = base.map((row) => row.slice());
    order.forEach(([x, y], i) => {
      const dark = i < codewords.length * 8 && ((codewords[i >>> 3] >>> (7 - (i & 7))) & 1) === 1;
      modules[y][x] = dark !== maskPattern(mask, x, y);
    });
    drawFormat(
      (x, y, dark) => {
        modules[y][x] = dark;
      },
      size,
      mask,
    );
    return modules;
  };
  if (options.mask !== undefined) {
    if (!Number.isInteger(options.mask) || options.mask < 0 || options.mask > 7) {
      throw RangeError('QR mask must be 0–7');
    }
    return { version, mask: options.mask, size, modules: build(options.mask) };
  }
  let best;
  for (let mask = 0; mask < 8; mask++) {
    const modules = build(mask);
    const score = penalty(modules);
    if (!best || score < best.score) best = { version, mask, size, modules, score };
  }
  delete best.score;
  return best;
}

/** SVG path data for dark modules, offset by a quiet zone of `margin` modules. */
export function qrPath({ modules }, margin = 4) {
  const parts = [];
  modules.forEach((row, y) => {
    for (let x = 0; x < row.length; x++) {
      if (!row[x]) continue;
      let end = x;
      while (end + 1 < row.length && row[end + 1]) end++;
      parts.push(`M${x + margin} ${y + margin}h${end - x + 1}v1h${-(end - x + 1)}z`);
      x = end;
    }
  });
  return parts.join('');
}

// Pairing links. The code travels in the fragment, which browsers never send
// to the server or in Referer headers.
export const pairingUrl = (origin, code) => `${origin}/camera.html#code=${code}`;

/** The same link, opening the guided phone test (docs/phone-test.md). */
export const phoneTestUrl = (origin, code) => pairingUrl(origin, code) + TEST_SUFFIX;
const TEST_SUFFIX = '&test=1';

/** Splits a camera page fragment into its pairing part and the test flag. */
export function readTestFlag(hash) {
  const text = hash ?? '';
  return text.endsWith(TEST_SUFFIX)
    ? { test: true, hash: text.slice(0, -TEST_SUFFIX.length) }
    : { test: false, hash: text };
}

/** The six-digit code from a `#code=` fragment, `null` if invalid, `undefined` if absent. */
export function readPairingCode(hash) {
  const match = /^#code=(.*)$/s.exec(hash ?? '');
  if (!match) return undefined;
  return /^[0-9]{6}$/.test(match[1]) ? match[1] : null;
}
