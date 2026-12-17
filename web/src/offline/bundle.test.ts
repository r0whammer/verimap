import { expect, test, vi } from 'vitest';
import { parseManifest, MAX_FILES, MAX_FILE_BYTES, isShellRequest } from './bundle.ts';

const file = { path: 'index.html', sha256: '0'.repeat(64), bytes: 12 };
const valid = {
  version: 1,
  bundle: 'a'.repeat(32),
  protocol: { major: 0, minor: 8 },
  uiBuild: 'dev',
  files: [file],
};
test('reject malformed, ambiguous or oversized manifests', () => {
  expect(parseManifest(JSON.stringify(valid))).toEqual(valid);
  for (const value of [
    null,
    [],
    42,
    {},
    { ...valid, protocol: null },
    ...[
      null,
      [],
      Array<unknown>(MAX_FILES + 1).fill(file),
      [null],
      [file, file],
      [{ ...file, path: 'x' }],
      [{ ...file, path: '../x' }],
      [{ ...file, bytes: -1 }],
      [{ ...file, bytes: 1.5 }],
      [{ ...file, bytes: '1' }],
      [{ ...file, bytes: MAX_FILE_BYTES + 1 }],
      [{ ...file, sha256: null }],
      Array.from({ length: 5 }, (_, i) => ({ ...file, path: String(i), bytes: MAX_FILE_BYTES })),
    ].map((files) => ({ ...valid, files })),
  ]) {
    expect(() => parseManifest(JSON.stringify(value))).toThrow();
  }
  for (const value of [null, 1, {}, { type: 'other' }]) expect(isShellRequest(value)).toBe(false);
});
test('worker entry binds the embedded manifest to the browser scope', async () => {
  const installServiceWorker = vi.fn();
  vi.stubGlobal('self', {});
  vi.doMock('./bundle.ts', () => ({ parseManifest: () => valid }));
  vi.doMock('./serviceWorker.ts', () => ({ installServiceWorker, browserDeps: () => ({}) }));
  try {
    await import('./sw.ts');
    expect(installServiceWorker).toHaveBeenCalledWith(self, valid, {});
  } finally {
    vi.unstubAllGlobals();
    vi.doUnmock('./bundle.ts');
    vi.doUnmock('./serviceWorker.ts');
  }
});
