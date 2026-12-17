// Draws the app icons (public/icons/icon-{192,512}.png) without image
// dependencies: the favicon's yellow triangle on a full-bleed dark square,
// kept inside the maskable safe zone. Run once after changing the design:
//   node scripts/make-icons.mjs
import { writeFile } from 'node:fs/promises';
import { deflateSync } from 'node:zlib';

const BACKGROUND = [0x26, 0x30, 0x2b];
const STROKE = [0xe8, 0xc5, 0x47];
// Triangle on a 32-unit grid, scaled about the centre into the safe zone.
const SCALE = 0.8;
const TRIANGLE = [
  [6, 24],
  [16, 8],
  [26, 24],
].map(([x, y]) => [16 + (x - 16) * SCALE, 16 + (y - 16) * SCALE]);
const HALF_WIDTH = 1.5 * SCALE;
const SAMPLES = 4;

function segmentDistance(px, py, [ax, ay], [bx, by]) {
  const dx = bx - ax;
  const dy = by - ay;
  const t = Math.max(0, Math.min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)));
  return Math.hypot(px - ax - t * dx, py - ay - t * dy);
}

function coverage(size, x, y) {
  let hits = 0;
  for (let i = 0; i < SAMPLES; i++) {
    for (let j = 0; j < SAMPLES; j++) {
      const px = ((x + (i + 0.5) / SAMPLES) * 32) / size;
      const py = ((y + (j + 0.5) / SAMPLES) * 32) / size;
      const d = Math.min(
        ...TRIANGLE.map((a, k) => segmentDistance(px, py, a, TRIANGLE[(k + 1) % 3])),
      );
      if (d <= HALF_WIDTH) hits++;
    }
  }
  return hits / (SAMPLES * SAMPLES);
}

const CRC = Array.from({ length: 256 }, (_, n) => {
  let c = n;
  for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
  return c >>> 0;
});

function crc32(bytes) {
  let c = 0xffffffff;
  for (const b of bytes) c = CRC[(c ^ b) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, 'ascii');
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

function png(size) {
  const rows = Buffer.alloc(size * (1 + size * 3));
  for (let y = 0; y < size; y++) {
    const row = y * (1 + size * 3);
    for (let x = 0; x < size; x++) {
      const a = coverage(size, x, y);
      for (let c = 0; c < 3; c++) {
        rows[row + 1 + x * 3 + c] = Math.round(BACKGROUND[c] * (1 - a) + STROKE[c] * a);
      }
    }
  }
  const header = Buffer.alloc(13);
  header.writeUInt32BE(size, 0);
  header.writeUInt32BE(size, 4);
  header.set([8, 2, 0, 0, 0], 8); // 8-bit RGB, no interlace
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', header),
    chunk('IDAT', deflateSync(rows, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

for (const size of [192, 512]) {
  await writeFile(new URL(`../public/icons/icon-${size}.png`, import.meta.url), png(size));
}
