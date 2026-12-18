import { open } from 'node:fs/promises';
import { RecordingError } from '../public/live-record.mjs';

export async function readBoundedText(path, maxBytes) {
  const file = await open(path, 'r');
  try {
    const stat = await file.stat();
    if (!stat.isFile()) throw new RecordingError(0, 'not_a_file');
    const { size } = stat;
    if (size > maxBytes) throw new RecordingError(0, 'too_large');
    // Read at most one byte beyond the original size, even if the file grows.
    const bytes = Buffer.alloc(size + 1);
    let offset = 0;
    while (offset < bytes.length) {
      const { bytesRead } = await file.read(bytes, offset, bytes.length - offset);
      if (!bytesRead) break;
      offset += bytesRead;
    }
    if (offset !== size) throw new RecordingError(0, 'file_changed');
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(0, size));
  } finally {
    await file.close();
  }
}
