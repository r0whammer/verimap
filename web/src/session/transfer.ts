// Session file checks that run in the UI before the core sees the file. The
// core validates the contents; this only bounds and decodes the transfer and
// explains the export capacity the core reports.
import type { U64String } from '../generated/protocol.ts';

/** Largest session file the core accepts; checked again in Rust. */
export const MAX_SESSION_BYTES = 32 * 1024 * 1024;

export type ReadResult = { ok: true; archive: string } | { ok: false; message: string };

/** Reads a session file as strict UTF-8. Only a decoding failure is reported
 * as an encoding problem; a failed read says why it failed. */
export async function readSessionFile(file: Blob): Promise<ReadResult> {
  if (file.size > MAX_SESSION_BYTES) {
    return { ok: false, message: 'Session exceeds the 32 MiB limit' };
  }
  let bytes: ArrayBuffer;
  try {
    bytes = await file.arrayBuffer();
  } catch (e) {
    // Browsers reject with a DOMException, e.g. `NotReadableError: ...`.
    return { ok: false, message: `Cannot read this file: ${String(e)}` };
  }
  try {
    const decoder = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
    return { ok: true, archive: decoder.decode(bytes) };
  } catch {
    return { ok: false, message: 'Cannot read this session as UTF-8' };
  }
}

/** The phone-v1 input budget (docs/phone-replay.md), enforced in Rust. */
export const MAX_CAPTURE_BYTES = 4 * 1024 * 1024;

/** Reads at most one byte past the phone capture budget, so the core still
 * refuses an oversized file without the UI loading all of it. Decoding is
 * lossy on purpose: a replacement character never shortens the text, and the
 * core's strict phone-v1 parser rejects it wherever it appears. Validation
 * stays in Rust; only a failed read is reported here. */
export async function readCaptureFile(file: Blob): Promise<ReadResult> {
  let bytes: ArrayBuffer;
  try {
    bytes = await file.slice(0, MAX_CAPTURE_BYTES + 1).arrayBuffer();
  } catch (e) {
    return { ok: false, message: `Cannot read this file: ${String(e)}` };
  }
  return { ok: true, archive: new TextDecoder('utf-8', { ignoreBOM: true }).decode(bytes) };
}

export interface ExportCapacity {
  /** Always shown, e.g. `12 of 4096 tracks and markers`. */
  readonly text: string;
  /** Set when export is impossible or within 10 % of the limit. */
  readonly warning: string | null;
}

/** Describes how many more tracks and markers (tombstones included) the
 * session can gain and still be exported. */
export function exportCapacity(objects: U64String, limit: U64String): ExportCapacity {
  const used = BigInt(objects);
  const max = BigInt(limit);
  const text = `${objects} of ${limit} tracks and markers, including deleted`;
  if (used > max) {
    return {
      text,
      warning: 'Over the export limit: this session can no longer be exported.',
    };
  }
  const left = max - used;
  if (left * 10n <= max) {
    return {
      text,
      warning: `Export limit nearly reached: ${left.toString()} more before export stops working.`,
    };
  }
  return { text, warning: null };
}
