// Video frames of a WebM file written by MediaRecorder, without decoding.
// Reads only what the phone test saves: one video track, simple blocks, no
// lacing, segment and clusters of unknown size, and possibly a cut-off end.
const EBML = 0x1a45dfa3;
const SEGMENT = 0x18538067;
const CLUSTER = 0x1f43b675;
const TRACKS = 0x1654ae6b;
const TRACK = 0xae;
const INSIDE = new Set([SEGMENT, CLUSTER, TRACKS, TRACK, 0xe0, 0x1549a966, 0xa0]);

/**
 * Returns `{ codec, width, height, private, frames: [{ tMs, key, data }], cut }`.
 * `cut` says the file ends inside an element. Throws if it is not such a file.
 */
export function readWebm(bytes) {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  const out = { codec: '', width: 0, height: 0, private: undefined, frames: [], cut: false };
  let at = 0;
  let scale = 1_000_000;
  let cluster = 0;
  const number = (from, size) => {
    let value = 0;
    for (let i = 0; i < size; i += 1) value = value * 256 + bytes[from + i];
    return value;
  };
  // An EBML variable-length number; sizes drop the length marker, IDs keep it.
  const variable = (keep) => {
    const first = bytes[at];
    const size = Math.clz32(first) - 23;
    if (first === 0 || size > 8 || at + size > bytes.length) return undefined;
    let value = keep ? first : first & (0xff >> size);
    let unknown = !keep && value === 0xff >> size;
    for (let i = 1; i < size; i += 1) {
      value = value * 256 + bytes[at + i];
      unknown &&= bytes[at + i] === 0xff;
    }
    at += size;
    return unknown ? Infinity : value;
  };
  const block = (from, end, simple) => {
    const track = bytes[from];
    if (track !== 0x81) throw Error('Expected one video track.');
    const flags = bytes[from + 3];
    if (flags & 0x06) throw Error('Laced WebM blocks are not supported.');
    out.frames.push({
      tMs: ((cluster + view.getInt16(from + 1)) * scale) / 1e6,
      key: simple ? (flags & 0x80) !== 0 : out.frames.length === 0,
      data: bytes.subarray(from + 4, end),
    });
  };
  if (bytes.length < 4 || view.getUint32(0) !== EBML) throw Error('Not a WebM file.');
  while (at < bytes.length) {
    const id = variable(true);
    const size = id === undefined ? undefined : variable(false);
    if (size === undefined) {
      out.cut = true;
      break;
    }
    if (INSIDE.has(id)) continue; // Its children follow.
    const end = at + size;
    if (!(end <= bytes.length)) {
      out.cut = true;
      break;
    }
    if (id === 0x2ad7b1) scale = number(at, size);
    else if (id === 0xe7) cluster = number(at, size);
    else if (id === 0x86) out.codec = String.fromCharCode(...bytes.subarray(at, end));
    else if (id === 0x63a2) out.private = bytes.slice(at, end);
    else if (id === 0xb0) out.width = number(at, size);
    else if (id === 0xba) out.height = number(at, size);
    else if (id === 0xa3 || id === 0xa1) {
      if (size < 5) throw Error('Damaged WebM block.');
      block(at, end, id === 0xa3);
    }
    at = end;
  }
  if (!out.codec || !out.frames.length) throw Error('No video frames in the WebM file.');
  return out;
}
