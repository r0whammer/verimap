import { describe, expect, it } from 'vitest';
import {
  MAX_CAPTURE_BYTES,
  MAX_SESSION_BYTES,
  exportCapacity,
  readCaptureFile,
  readSessionFile,
} from './transfer.ts';

function failing(reason: Error): Blob {
  return {
    size: 1,
    arrayBuffer: () => Promise.reject(reason),
  } as unknown as Blob;
}

describe('readSessionFile', () => {
  it('decodes UTF-8 and keeps a leading byte order mark', async () => {
    expect(await readSessionFile(new Blob(['\uFEFFVeriMap/1 é\n']))).toEqual({
      ok: true,
      archive: '\uFEFFVeriMap/1 é\n',
    });
  });

  it('reports invalid UTF-8 as an encoding problem', async () => {
    expect(await readSessionFile(new Blob([new Uint8Array([0x56, 0xff, 0x0a])]))).toEqual({
      ok: false,
      message: 'Cannot read this session as UTF-8',
    });
  });

  it('reports a failed read as a read failure, not an encoding problem', async () => {
    const gone = new DOMException('file was removed', 'NotReadableError');
    expect(await readSessionFile(failing(gone))).toEqual({
      ok: false,
      message: 'Cannot read this file: NotReadableError: file was removed',
    });
  });

  it('refuses an oversized file before reading it', async () => {
    const huge = {
      size: MAX_SESSION_BYTES + 1,
      arrayBuffer: () => Promise.reject(new Error('read')),
    };
    expect(await readSessionFile(huge as unknown as Blob)).toEqual({
      ok: false,
      message: 'Session exceeds the 32 MiB limit',
    });
  });
});

describe('exportCapacity', () => {
  it('shows usage and warns near and over the limit', () => {
    expect(exportCapacity('12', '4096')).toEqual({
      text: '12 of 4096 tracks and markers, including deleted',
      warning: null,
    });
    expect(exportCapacity('3686', '4096').warning).toBeNull();
    expect(exportCapacity('3687', '4096').warning).toBe(
      'Export limit nearly reached: 409 more before export stops working.',
    );
    expect(exportCapacity('4096', '4096').warning).toBe(
      'Export limit nearly reached: 0 more before export stops working.',
    );
    expect(exportCapacity('18446744073709551615', '4096').warning).toBe(
      'Over the export limit: this session can no longer be exported.',
    );
  });
});

describe('readCaptureFile', () => {
  it('passes the text through, byte order mark included', async () => {
    expect(await readCaptureFile(new Blob(['﻿{"format":"phone-v1"}']))).toEqual({
      ok: true,
      archive: '﻿{"format":"phone-v1"}',
    });
  });

  it('leaves invalid UTF-8 to the core as replacement characters', async () => {
    expect(await readCaptureFile(new Blob([new Uint8Array([0x7b, 0xff, 0x7d])]))).toEqual({
      ok: true,
      archive: '{�}',
    });
  });

  it('reads one byte past the budget so the core can refuse an oversized file', async () => {
    const read = await readCaptureFile(new Blob([new Uint8Array(MAX_CAPTURE_BYTES + 10).fill(32)]));
    expect(read).toEqual({ ok: true, archive: ' '.repeat(MAX_CAPTURE_BYTES + 1) });
    // A truncated multi-byte character still leaves the text over budget.
    const tail = new Uint8Array(MAX_CAPTURE_BYTES + 2).fill(32);
    tail.set([0xe2, 0x82], MAX_CAPTURE_BYTES - 1);
    const cut = await readCaptureFile(new Blob([tail]));
    expect(cut.ok && new TextEncoder().encode(cut.archive).length).toBeGreaterThan(
      MAX_CAPTURE_BYTES,
    );
  });

  it('reports a failed read', async () => {
    const gone = new DOMException('file was removed', 'NotReadableError');
    const blob = { slice: () => failing(gone) } as unknown as Blob;
    expect(await readCaptureFile(blob)).toEqual({
      ok: false,
      message: 'Cannot read this file: NotReadableError: file was removed',
    });
  });
});
