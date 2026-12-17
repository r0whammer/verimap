// Service worker behaviour, written against small interfaces so unit tests
// can drive it. sw.ts binds it to the real ServiceWorkerGlobalScope.
//
// Rules (CLAUDE.md §8): one complete versioned bundle per cache; a new
// bundle is installed only when every file arrived with the digest the build
// recorded, so a server that changed mid-download cannot produce a mixed
// cache; a new bundle waits until the page asks for it (never skipWaiting on
// its own); only same-origin files listed in the manifest are served from
// the cache and nothing is fetched from another origin.
import {
  bundleInfo,
  CACHE_PREFIX,
  cacheName,
  hex,
  isShellRequest,
  type BundleFile,
  type BundleManifest,
  type ShellReply,
} from './bundle.ts';

export interface CacheLike {
  match(request: string): Promise<Response | undefined>;
  put(request: string, response: Response): Promise<void>;
}

export interface CacheStorageLike {
  open(name: string): Promise<CacheLike>;
  keys(): Promise<string[]>;
  delete(name: string): Promise<boolean>;
}

export interface WindowClientLike {
  readonly url: string;
}

export interface ExtendableEventLike {
  waitUntil(promise: Promise<unknown>): void;
}

export interface FetchEventLike extends ExtendableEventLike {
  readonly request: Request;
  respondWith(response: Promise<Response>): void;
}

export interface MessageEventLike extends ExtendableEventLike {
  readonly data: unknown;
  readonly ports: readonly { postMessage(message: ShellReply): void }[];
}

export interface WorkerScopeLike {
  readonly registration: { readonly scope: string };
  readonly caches: CacheStorageLike;
  readonly clients: {
    matchAll(options: {
      type: 'window';
      includeUncontrolled: boolean;
    }): Promise<readonly WindowClientLike[]>;
  };
  skipWaiting(): Promise<void>;
  addEventListener(
    type: 'install' | 'activate',
    listener: (event: ExtendableEventLike) => void,
  ): void;
  addEventListener(type: 'fetch', listener: (event: FetchEventLike) => void): void;
  addEventListener(type: 'message', listener: (event: MessageEventLike) => void): void;
}

export interface WorkerDeps {
  fetch(request: Request): Promise<Response>;
  sha256(bytes: ArrayBuffer): Promise<string>;
}

/** Downloads at a time while installing. */
export const PARALLEL = 6;

export const BLOCKED_BY_TABS = 'Close other VeriMap tabs, then reload to update.';

export function browserDeps(): WorkerDeps {
  return {
    fetch: (request) => fetch(request),
    sha256: async (bytes) => hex(await crypto.subtle.digest('SHA-256', bytes)),
  };
}

/** Pages of the app itself: the scope URL and its index.html. */
function appPage(scope: string, url: string): boolean {
  const { origin, pathname } = new URL(url);
  const root = new URL(scope);
  return (
    origin === root.origin &&
    (pathname === root.pathname || pathname === `${root.pathname}index.html`)
  );
}

// Runs `task` over `items`, at most `limit` at a time. After the first
// failure no new task starts, and the call settles only once every running
// task has finished, so a caller's cleanup cannot race a late cache write.
async function runLimited<T>(items: readonly T[], limit: number, task: (item: T) => Promise<void>) {
  let next = 0;
  let failed = false;
  const lane = async (): Promise<void> => {
    while (!failed && next < items.length) {
      const item = items[next++] as T;
      try {
        await task(item);
      } catch (error) {
        failed = true;
        throw error;
      }
    }
  };
  const lanes = await Promise.allSettled(
    Array.from({ length: Math.min(limit, items.length) }, lane),
  );
  const rejected = lanes.find((lane) => lane.status === 'rejected');
  if (rejected) throw rejected.reason;
}

export function installServiceWorker(
  scope: WorkerScopeLike,
  manifest: BundleManifest,
  deps: WorkerDeps,
): void {
  const current = cacheName(manifest);
  const base = scope.registration.scope;
  const byUrl = new Map(manifest.files.map((file) => [new URL(file.path, base).href, file]));
  const index = new URL('index.html', base).href;

  // A file already cached by an earlier bundle (or an interrupted attempt at
  // this one) is reused only if its bytes still have the expected digest.
  async function reuse(url: string, file: BundleFile, names: readonly string[]) {
    for (const name of names) {
      const hit = await (await scope.caches.open(name)).match(url);
      if (!hit) continue;
      const body = await hit.arrayBuffer();
      if (body.byteLength === file.bytes && (await deps.sha256(body)) === file.sha256) {
        return new Response(body, { headers: hit.headers });
      }
    }
    return null;
  }

  async function download(url: string, file: BundleFile): Promise<Response> {
    const response = await deps.fetch(
      new Request(url, { cache: 'no-cache', credentials: 'same-origin', redirect: 'error' }),
    );
    if (!response.ok) throw new Error(`${file.path}: HTTP ${response.status}`);
    const body = await response.arrayBuffer();
    if (body.byteLength !== file.bytes || (await deps.sha256(body)) !== file.sha256) {
      throw new Error(`${file.path}: content differs from this bundle`);
    }
    const type = response.headers.get('content-type');
    return new Response(body, { headers: type ? { 'content-type': type } : {} });
  }

  async function precache(): Promise<void> {
    const names = (await scope.caches.keys()).filter((name) => name.startsWith(CACHE_PREFIX));
    const cache = await scope.caches.open(current);
    try {
      await runLimited([...byUrl], PARALLEL, async ([url, file]) => {
        const response = (await reuse(url, file, names)) ?? (await download(url, file));
        await cache.put(url, response);
      });
    } catch (error) {
      // Never leave a partial bundle behind under the complete bundle's name.
      await scope.caches.delete(current);
      throw error;
    }
  }

  async function dropOldBundles(): Promise<void> {
    const names = await scope.caches.keys();
    await Promise.all(
      names
        .filter((name) => name.startsWith(CACHE_PREFIX) && name !== current)
        .map((name) => scope.caches.delete(name)),
    );
  }

  async function respond(url: string, file: BundleFile): Promise<Response> {
    const hit = await (await scope.caches.open(current)).match(url);
    if (hit) return hit;
    // Eviction must never let newer server bytes into a running bundle.
    return download(url, file);
  }

  async function activate(): Promise<ShellReply> {
    const windows = await scope.clients.matchAll({ type: 'window', includeUncontrolled: true });
    // The page that asked is one of them; any other app tab still runs the
    // old bundle and would be switched to the new files underneath it.
    if (windows.filter((client) => appPage(base, client.url)).length > 1) {
      return { type: 'verimap-activate', ok: false, reason: BLOCKED_BY_TABS };
    }
    await scope.skipWaiting();
    return { type: 'verimap-activate', ok: true };
  }

  scope.addEventListener('install', (event) => {
    event.waitUntil(precache());
  });
  scope.addEventListener('activate', (event) => {
    event.waitUntil(dropOldBundles());
  });
  scope.addEventListener('fetch', (event) => {
    const { request } = event;
    if (request.method !== 'GET') return;
    const url = new URL(request.url);
    url.search = '';
    const key = request.mode === 'navigate' && appPage(base, url.href) ? index : url.href;
    const file = byUrl.get(key);
    if (file) event.respondWith(respond(key, file));
  });
  scope.addEventListener('message', (event) => {
    const port = event.ports[0];
    if (!port || !isShellRequest(event.data)) return;
    const reply: Promise<ShellReply> =
      event.data.type === 'verimap-bundle'
        ? Promise.resolve({ type: 'verimap-bundle', info: bundleInfo(manifest) })
        : activate().catch((error: unknown) => ({
            type: 'verimap-activate',
            ok: false,
            reason: error instanceof Error ? error.message : String(error),
          }));
    event.waitUntil(
      reply.then((message) => {
        port.postMessage(message);
      }),
    );
  });
}
