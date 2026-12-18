import { expect, test, vi } from 'vitest';
import {
  browserDeps,
  installServiceWorker,
  type WorkerScopeLike,
  type FetchEventLike,
  type MessageEventLike,
  type ExtendableEventLike,
} from './serviceWorker.ts';
import { cacheName, type BundleManifest } from './bundle.ts';

const base = 'https://example.test/';
const deps = browserDeps();
const manifest: BundleManifest = {
  version: 1,
  bundle: 'b'.repeat(32),
  uiBuild: 'dev',
  protocol: { major: 0, minor: 8 },
  files: [
    {
      path: 'index.html',
      bytes: 2,
      sha256: await deps.sha256(new TextEncoder().encode('ok').buffer),
    },
  ],
};
function harness(bundle: BundleManifest = manifest) {
  const store = new Map<string, Map<string, Response>>();
  const listeners = new Map<string, (event: never) => void>();
  const windows = [{ url: base }];
  const skipWaiting = vi.fn(async () => {
    await Promise.resolve();
  });
  const scope: WorkerScopeLike = {
    registration: { scope: base },
    clients: { matchAll: () => Promise.resolve(windows) },
    skipWaiting,
    caches: {
      keys: () => Promise.resolve([...store.keys()]),
      delete: (name) => Promise.resolve(store.delete(name)),
      open: (name) => {
        const entries = store.get(name) ?? new Map<string, Response>();
        store.set(name, entries);
        return Promise.resolve({
          match: (url) => Promise.resolve(entries.get(url)?.clone()),
          // Like Chromium, a write to an open cache that was deleted
          // brings it back under the same name.
          put: (url, response) => {
            entries.set(url, response);
            store.set(name, entries);
            return Promise.resolve();
          },
        });
      },
    },
    addEventListener(type, listener) {
      listeners.set(type, listener);
    },
  };
  installServiceWorker(scope, bundle, deps);
  function emit(type: string, event: ExtendableEventLike | FetchEventLike | MessageEventLike) {
    listeners.get(type)?.(event as never);
  }
  function lifecycle(type: string) {
    let done: Promise<unknown> | undefined;
    emit(type, {
      waitUntil: (promise) => {
        done = promise;
      },
    });
    return done;
  }
  function request(path: string, method = 'GET', mode = 'navigate') {
    let result: Promise<Response> | undefined;
    emit('fetch', {
      request: { url: new URL(path, base).href, method, mode } as Request,
      waitUntil: vi.fn(),
      respondWith: (promise) => {
        result = promise;
      },
    });
    return result;
  }
  async function message(type: string, withPort = true) {
    let done: Promise<unknown> | undefined;
    const postMessage = vi.fn();
    emit('message', {
      data: { type },
      ports: withPort ? [{ postMessage }] : [],
      waitUntil: (promise) => {
        done = promise;
      },
    });
    await done;
    return postMessage;
  }
  return { store, caches: scope.caches, lifecycle, request, message, windows, skipWaiting };
}
test('install verifies downloads, reuses only exact bytes and cleans only obsolete app caches', async () => {
  const { store, lifecycle, request } = harness();
  const fetch = vi.fn(() => Promise.resolve(new Response('ok')));
  vi.stubGlobal('fetch', fetch);
  try {
    store.set('other', new Map());
    store.set('verimap-bundle-old', new Map());
    await lifecycle('install');
    await lifecycle('install');
    expect(fetch).toHaveBeenCalledTimes(1);
    await lifecycle('activate');
    expect([...store.keys()]).toEqual(['other', cacheName(manifest)]);
    expect(await (await request('?a'))?.text()).toBe('ok');
    expect(await (await request('index.html', 'GET', 'cors'))?.text()).toBe('ok');
    expect(request('live.html')).toBeUndefined();
    expect(request('', 'POST')).toBeUndefined();
    expect(request('https://elsewhere.test/')).toBeUndefined();
    store.clear();
    fetch.mockResolvedValueOnce(new Response('no'));
    await expect(request('')).rejects.toThrow('content differs');
    for (const body of ['bad', 'no']) {
      store.set('verimap-bundle-old', new Map([[base + 'index.html', new Response(body)]]));
      fetch.mockResolvedValueOnce(new Response(body));
      await expect(lifecycle('install')).rejects.toThrow('content differs');
      expect(store.has(cacheName(manifest))).toBe(false);
    }
    fetch.mockResolvedValueOnce(new Response(null, { status: 404 }));
    await expect(lifecycle('install')).rejects.toThrow('404');
    fetch.mockResolvedValueOnce(new Response(new TextEncoder().encode('ok')));
    await lifecycle('install');
  } finally {
    vi.unstubAllGlobals();
  }
});
test('only activate on explicit request with no other app windows', async () => {
  const { message, windows, skipWaiting } = harness();
  expect(await message('unknown')).not.toHaveBeenCalled();
  expect(await message('verimap-activate', false)).not.toHaveBeenCalled();
  expect(await message('verimap-bundle')).toHaveBeenCalledWith({
    type: 'verimap-bundle',
    info: {
      bundle: manifest.bundle,
      uiBuild: 'dev',
      protocol: manifest.protocol,
      bytes: 2,
      files: 1,
    },
  });
  windows.push({ url: base + 'index.html' });
  expect(await message('verimap-activate')).toHaveBeenCalledWith(
    expect.objectContaining({ ok: false }),
  );
  expect(skipWaiting).not.toHaveBeenCalled();
  windows.pop();
  windows.push({ url: base + 'camera.html' }, { url: 'https://elsewhere.test/' });
  for (const error of [new Error('failed'), 'failed']) {
    skipWaiting.mockRejectedValueOnce(error);
    expect(await message('verimap-activate')).toHaveBeenCalledWith(
      expect.objectContaining({ reason: 'failed' }),
    );
  }
  expect(await message('verimap-activate')).toHaveBeenCalledWith(
    expect.objectContaining({ ok: true }),
  );
});

test('a failed install drains downloads and awaits cache deletion before rejecting', async () => {
  const body = (text: string) => new TextEncoder().encode(text).buffer;
  const files = await Promise.all(
    ['a', 'b', 'c', 'd', 'e', 'f', 'g', 'h'].map(async (name) => ({
      path: `${name}.js`,
      bytes: 2,
      sha256: await deps.sha256(body('ok')),
    })),
  );
  const many: BundleManifest = { ...manifest, bundle: 'c'.repeat(32), files };
  const { store, caches, lifecycle } = harness(many);
  let release!: () => void;
  const slow = new Promise<void>((resolve) => {
    release = resolve;
  });
  let finishDeletion!: () => void;
  const deletion = new Promise<void>((resolve) => {
    finishDeletion = resolve;
  });
  const remove = vi.spyOn(caches, 'delete').mockImplementation(async (name) => {
    await deletion;
    return store.delete(name);
  });
  const requested: string[] = [];
  const fetch = vi.fn(async (request: Request) => {
    const path = new URL(request.url).pathname;
    requested.push(path);
    // a.js is cut short; b.js is still downloading when a.js fails.
    if (path === '/a.js') return new Response('x');
    if (path === '/b.js') await slow;
    return new Response('ok');
  });
  vi.stubGlobal('fetch', fetch);
  try {
    const install = lifecycle('install');
    let settled = false;
    void install?.catch(() => {
      settled = true;
    });
    // Let the four other lanes commit their validated responses. A short
    // timer could pass just because the failure had not been processed yet.
    await vi.waitFor(() => {
      expect(store.get(cacheName(many))?.size).toBe(4);
    });
    // The install waits for b.js instead of deleting the cache under it.
    expect(remove).not.toHaveBeenCalled();
    expect(settled).toBe(false);
    expect(requested).toEqual(['/a.js', '/b.js', '/c.js', '/d.js', '/e.js', '/f.js']);
    release();
    await vi.waitFor(() => {
      expect(remove).toHaveBeenCalledWith(cacheName(many));
    });
    expect(store.get(cacheName(many))?.has(base + 'b.js')).toBe(true);
    expect(settled).toBe(false);
    finishDeletion();
    await expect(install).rejects.toThrow('content differs');
    expect(store.has(cacheName(many))).toBe(false);
    expect(requested).toHaveLength(6);
  } finally {
    vi.unstubAllGlobals();
  }
});
