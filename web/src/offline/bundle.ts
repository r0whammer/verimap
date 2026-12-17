// The precache manifest that the build embeds in sw.js, and the messages the
// page and the service worker exchange. Shared by both sides; no browser
// globals, so it runs in unit tests.

/** One file of the bundle, relative to the service worker's scope. */
export interface BundleFile {
  readonly path: string;
  /** Lowercase hex SHA-256 of the exact bytes the server must return. */
  readonly sha256: string;
  readonly bytes: number;
}

/** Everything the app loads offline, as one versioned unit. */
export interface BundleManifest {
  readonly version: 1;
  /** Content hash of every file path and digest; names the cache. */
  readonly bundle: string;
  /** VERIMAP_BUILD_ID of the UI and WASM core in this bundle. */
  readonly uiBuild: string;
  /** Worker protocol version compiled into this bundle. */
  readonly protocol: { readonly major: number; readonly minor: number };
  readonly files: readonly BundleFile[];
}

/** What a service worker reports about the bundle it serves. */
export interface BundleInfo {
  readonly bundle: string;
  readonly uiBuild: string;
  readonly protocol: { readonly major: number; readonly minor: number };
  readonly files: number;
  readonly bytes: number;
}

export const CACHE_PREFIX = 'verimap-bundle-';
export const MAX_FILES = 4096;
export const MAX_FILE_BYTES = 64 * 1024 * 1024;
export const MAX_BUNDLE_BYTES = 256 * 1024 * 1024;

/** Page → service worker. Each request carries a reply port. */
export type ShellRequest =
  { readonly type: 'verimap-bundle' } | { readonly type: 'verimap-activate' };

/** Service worker → page, on the request's reply port. */
export type ShellReply =
  | { readonly type: 'verimap-bundle'; readonly info: BundleInfo }
  | { readonly type: 'verimap-activate'; readonly ok: true }
  | { readonly type: 'verimap-activate'; readonly ok: false; readonly reason: string };

const HEX64 = /^[0-9a-f]{64}$/;
const BUNDLE_ID = /^[0-9a-f]{16,64}$/;
// Relative, slash-separated, no dot segments, no query or fragment.
const PATH = /^(?!.*(?:^|\/)\.{1,2}(?:\/|$))[A-Za-z0-9_.-]+(?:\/[A-Za-z0-9_.-]+)*$/;
const BUILD = /^[A-Za-z0-9_.+-]{1,64}$/;

function record(value: unknown, what: string): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw new Error(`bundle manifest: ${what} is not an object`);
  }
  return value as Record<string, unknown>;
}

function count(value: unknown, max: number, what: string): number {
  if (typeof value !== 'number' || !Number.isSafeInteger(value) || value < 0 || value > max) {
    throw new Error(`bundle manifest: invalid ${what}`);
  }
  return value;
}

function text(value: unknown, pattern: RegExp, what: string): string {
  if (typeof value !== 'string' || !pattern.test(value)) {
    throw new Error(`bundle manifest: invalid ${what}`);
  }
  return value;
}

/** Validates the embedded manifest fully; throws a descriptive error. */
export function parseManifest(source: string): BundleManifest {
  const root = record(JSON.parse(source) as unknown, 'manifest');
  if (root['version'] !== 1) throw new Error('bundle manifest: unsupported version');
  const protocol = record(root['protocol'], 'protocol');
  const files = root['files'];
  if (!Array.isArray(files) || files.length === 0 || files.length > MAX_FILES) {
    throw new Error('bundle manifest: invalid file list');
  }
  const seen = new Set<string>();
  let total = 0;
  const parsed = files.map((value: unknown): BundleFile => {
    const file = record(value, 'file');
    const path = text(file['path'], PATH, 'file path');
    if (seen.has(path)) throw new Error(`bundle manifest: duplicate ${path}`);
    seen.add(path);
    const bytes = count(file['bytes'], MAX_FILE_BYTES, `size of ${path}`);
    total += bytes;
    return { path, sha256: text(file['sha256'], HEX64, `digest of ${path}`), bytes };
  });
  if (total > MAX_BUNDLE_BYTES) throw new Error('bundle manifest: bundle too large');
  if (!seen.has('index.html')) throw new Error('bundle manifest: index.html missing');
  return {
    version: 1,
    bundle: text(root['bundle'], BUNDLE_ID, 'bundle id'),
    uiBuild: text(root['uiBuild'], BUILD, 'UI build'),
    protocol: {
      major: count(protocol['major'], 0xffff, 'protocol major'),
      minor: count(protocol['minor'], 0xffff, 'protocol minor'),
    },
    files: parsed,
  };
}

export function cacheName(manifest: BundleManifest): string {
  return CACHE_PREFIX + manifest.bundle;
}

export function bundleInfo(manifest: BundleManifest): BundleInfo {
  return {
    bundle: manifest.bundle,
    uiBuild: manifest.uiBuild,
    protocol: manifest.protocol,
    files: manifest.files.length,
    bytes: manifest.files.reduce((sum, file) => sum + file.bytes, 0),
  };
}

export function isShellRequest(data: unknown): data is ShellRequest {
  return (
    typeof data === 'object' &&
    data !== null &&
    'type' in data &&
    (data.type === 'verimap-bundle' || data.type === 'verimap-activate')
  );
}

/** Lowercase hex encoding of a digest. */
export function hex(digest: ArrayBuffer): string {
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, '0')).join('');
}
