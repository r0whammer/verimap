// Page side of the offline shell: registers sw.js, reports whether the app is
// cached, and offers a waiting bundle as "Update ready". It reloads only
// after the operator asks for it, and only once the new bundle controls the
// page; the saved session is then recovered from IndexedDB as on any reload.
// Type-only import: the app and sw.js must not share a runtime chunk, so
// that sw.js stays one self-contained classic script.
import type { BundleInfo, ShellReply, ShellRequest } from './bundle.ts';

export interface WorkerLike {
  readonly state: string;
  postMessage(message: ShellRequest, transfer: Transferable[]): void;
  addEventListener(type: 'statechange', listener: () => void): void;
}

export interface RegistrationLike {
  readonly installing: WorkerLike | null;
  readonly waiting: WorkerLike | null;
  readonly active: WorkerLike | null;
  addEventListener(type: 'updatefound', listener: () => void): void;
}

export interface ContainerLike {
  readonly controller: WorkerLike | null;
  register(url: string, options: RegistrationOptions): Promise<RegistrationLike | undefined>;
  addEventListener(type: 'controllerchange', listener: () => void): void;
}

export interface ShellEnv {
  /** False outside production builds (and in the benchmark build). */
  readonly enabled: boolean;
  readonly secure: boolean;
  readonly container: ContainerLike | undefined;
  /** URL of sw.js and the registration scope, from Vite's base. */
  readonly base: string;
  readonly uiBuild: string;
  readonly protocol: { readonly major: number; readonly minor: number };
  readonly reload: () => void;
  /** Milliseconds to wait for a service worker's answer. */
  readonly timeoutMs: number;
}

export interface UpdateOffer {
  readonly next: BundleInfo | null;
  /** The new bundle speaks a different worker protocol major version. */
  readonly protocolChange: boolean;
  /** Why the last attempt to apply it did not start, if it did not. */
  readonly blocked: string | null;
  readonly applying: boolean;
}

export interface ShellSnapshot {
  readonly status: 'off' | 'installing' | 'cached' | 'failed';
  /** One sentence for the operator. */
  readonly detail: string;
  /** The bundle serving this page, when a service worker controls it. */
  readonly current: BundleInfo | null;
  readonly update: UpdateOffer | null;
}

export interface OfflineShell {
  readonly getSnapshot: () => ShellSnapshot;
  readonly subscribe: (listener: () => void) => () => void;
  /** Activates the waiting bundle and reloads, unless something blocks it. */
  readonly applyUpdate: () => void;
}

export const DEFAULT_TIMEOUT_MS = 10_000;

export function isShellReply(data: unknown): data is ShellReply {
  if (typeof data !== 'object' || data === null || !('type' in data)) return false;
  if (data.type === 'verimap-bundle') {
    return 'info' in data && typeof data.info === 'object' && data.info !== null;
  }
  return data.type === 'verimap-activate' && 'ok' in data && typeof data.ok === 'boolean';
}

/** Sends `request` to `worker` and waits for its reply, or `null` on timeout. */
export function ask(
  worker: WorkerLike,
  request: ShellRequest,
  timeoutMs: number,
): Promise<ShellReply | null> {
  return new Promise((resolve) => {
    const channel = new MessageChannel();
    const timer = setTimeout(() => {
      channel.port1.close();
      resolve(null);
    }, timeoutMs);
    channel.port1.onmessage = (event: MessageEvent) => {
      clearTimeout(timer);
      channel.port1.close();
      resolve(isShellReply(event.data) ? event.data : null);
    };
    worker.postMessage(request, [channel.port2]);
  });
}

async function info(worker: WorkerLike, timeoutMs: number): Promise<BundleInfo | null> {
  const reply = await ask(worker, { type: 'verimap-bundle' }, timeoutMs);
  return reply?.type === 'verimap-bundle' ? reply.info : null;
}

function describe(env: ShellEnv, current: BundleInfo | null): string {
  if (!current) return 'App files are cached for offline use from the next load.';
  const mib = (current.bytes / (1024 * 1024)).toFixed(1);
  if (
    current.uiBuild !== env.uiBuild ||
    current.protocol.major !== env.protocol.major ||
    current.protocol.minor !== env.protocol.minor
  ) {
    // The page and its cached bundle come from different builds: possible
    // only if the page was fetched around the cache, e.g. a forced reload.
    return `This page (build ${env.uiBuild}) differs from the cached bundle (build ${current.uiBuild}). Reload to use one version.`;
  }
  return `Available offline: build ${current.uiBuild}, ${current.files} files, ${mib} MiB.`;
}

export function startOfflineShell(env: ShellEnv): OfflineShell {
  const listeners = new Set<() => void>();
  let snapshot: ShellSnapshot = {
    status: 'off',
    detail: '',
    current: null,
    update: null,
  };
  let registration: RegistrationLike | undefined;
  const set = (change: Partial<ShellSnapshot>) => {
    snapshot = { ...snapshot, ...change };
    for (const listener of listeners) listener();
  };
  const off = (detail: string) => {
    set({ status: 'off', detail });
  };

  const offer = async (waiting: WorkerLike) => {
    const next = await info(waiting, env.timeoutMs);
    set({
      update: {
        next,
        protocolChange: next !== null && next.protocol.major !== env.protocol.major,
        blocked: null,
        applying: false,
      },
    });
  };

  const settle = async (container: ContainerLike) => {
    const worker = container.controller;
    const current = worker ? await info(worker, env.timeoutMs) : null;
    set({ status: 'cached', current, detail: describe(env, current) });
  };

  // A worker that is installing becomes either an offer (when a bundle
  // already controls this page) or the first cache, or it fails.
  const followed = new WeakSet<WorkerLike>();
  const follow = (container: ContainerLike, worker: WorkerLike) => {
    if (followed.has(worker)) return;
    followed.add(worker);
    const update = container.controller !== null;
    if (!update) set({ status: 'installing', detail: 'Caching app files for offline use…' });
    worker.addEventListener('statechange', () => {
      if (worker.state === 'installed' && update) void offer(worker);
      else if (worker.state === 'activated' && !update) void settle(container);
      else if (worker.state === 'redundant') {
        set(
          update
            ? { detail: 'An update failed to download completely; this version stays in use.' }
            : { status: 'failed', detail: 'App files could not be cached for offline use.' },
        );
      }
    });
  };

  const start = async (container: ContainerLike) => {
    container.addEventListener('controllerchange', () => {
      // Only the operator's own request reloads the page.
      if (snapshot.update?.applying) env.reload();
    });
    try {
      registration = await container.register(`${env.base}sw.js`, {
        scope: env.base,
        updateViaCache: 'none',
      });
    } catch (error) {
      set({
        status: 'failed',
        detail: `Offline cache unavailable: ${error instanceof Error ? error.message : String(error)}`,
      });
      return;
    }
    // A browser policy or test harness can suppress registration.
    if (!registration) {
      off('Service worker registration is disabled.');
      return;
    }
    const reg = registration;
    reg.addEventListener('updatefound', () => {
      if (reg.installing) follow(container, reg.installing);
    });
    if (reg.installing) follow(container, reg.installing);
    else if (reg.active) await settle(container);
    if (reg.waiting && container.controller) {
      if (snapshot.status !== 'cached') await settle(container);
      await offer(reg.waiting);
    }
  };

  if (!env.enabled) off('Offline cache is part of production builds only.');
  else if (!env.secure) off('Offline cache needs HTTPS or localhost (docs/demo-lan.md).');
  else if (!env.container) off('This browser does not support service workers.');
  else void start(env.container);

  return {
    getSnapshot: () => snapshot,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    applyUpdate: () => {
      const update = snapshot.update;
      const waiting = registration?.waiting;
      if (!update || update.applying || !waiting) return;
      set({ update: { ...update, applying: true, blocked: null } });
      void ask(waiting, { type: 'verimap-activate' }, env.timeoutMs).then((reply) => {
        if (reply?.type === 'verimap-activate' && reply.ok) return;
        const reason =
          reply?.type === 'verimap-activate'
            ? reply.reason
            : 'The update did not answer; try again.';
        set({ update: { ...update, applying: false, blocked: reason } });
      });
    },
  };
}
