// UI-thread side of the core worker: starts it, negotiates the protocol,
// and carries requests and their answers. Domain decisions stay in the Rust
// core; this module only moves messages and tracks whether the core is
// usable.
import { UI_BUILD } from '../build-info.ts';
import {
  PROTOCOL_VERSION,
  type CoreEvent,
  type ProtocolVersion,
  type SceneUpdateDto,
  type SessionDto,
  type SiteDto,
  type U64String,
  type UiRequest,
} from '../generated/protocol.ts';

/** What the UI knows about the core. */
export type CoreStatus =
  | { readonly state: 'starting' }
  | {
      /** Before `ready`: the worker is replaying the saved session. */
      readonly state: 'recovering';
      /** Committed events replayed and checked so far. */
      readonly done: U64String;
      /** Committed events in the saved session. */
      readonly total: U64String;
    }
  | {
      readonly state: 'ready';
      readonly protocol: ProtocolVersion;
      readonly coreBuild: string;
      readonly site: SiteDto;
      readonly session: SessionDto;
      /** The complete scene at the handshake. */
      readonly initialScene: SceneUpdateDto;
    }
  | {
      readonly state: 'incompatible';
      readonly coreProtocol: ProtocolVersion;
      readonly uiProtocol: ProtocolVersion;
    }
  | { readonly state: 'failed'; readonly reason: string };

/** The part of `Worker` the bridge uses; tests substitute a fake. */
export interface WorkerPort {
  postMessage(message: UiRequest): void;
  terminate(): void;
  onmessage: ((event: MessageEvent) => void) | null;
  onerror: ((event: ErrorEvent) => void) | null;
}

/** How long the core may go without a sign of life before it answers
 * `hello`: to load and start, and then between two `recovering` progress
 * events. Recovering a long saved session may take longer than this in
 * total; it fails only if it stops making progress. */
export const HANDSHAKE_TIMEOUT_MS = 15_000;

/** Events that answer a request (everything but the handshake events and
 * gateway pushes). */
export type CoreAnswer = Exclude<
  CoreEvent,
  { type: 'ready' } | { type: 'incompatible' } | { type: 'recovering' } | { type: 'gateway' }
>;

/** Gateway status, pending edits and scene changes, pushed by the worker
 * while the view follows a gateway. It answers no request. */
export type GatewayPush = Extract<CoreEvent, { type: 'gateway' }>;

const EVENT_TYPES: readonly string[] = [
  'ready',
  'recovering',
  'scene',
  'entity_detail',
  'state_hash',
  'session_export',
  'pending',
  'gateway',
  'incompatible',
  'error',
] satisfies readonly CoreEvent['type'][];

function isCoreEvent(data: unknown): data is CoreEvent {
  return (
    typeof data === 'object' &&
    data !== null &&
    'type' in data &&
    typeof data.type === 'string' &&
    EVENT_TYPES.includes(data.type)
  );
}

function startCoreWorker(): WorkerPort {
  return new Worker(new URL('./core.worker.ts', import.meta.url), {
    type: 'module',
    name: 'verimap-core',
  });
}

function unavailable(reason: string): CoreAnswer {
  return { type: 'error', code: 'internal', message: reason };
}

export class CoreBridge {
  #status: CoreStatus = { state: 'starting' };
  readonly #listeners = new Set<(status: CoreStatus) => void>();
  readonly #pushListeners = new Set<(push: GatewayPush) => void>();
  readonly #worker: WorkerPort;
  #timer: ReturnType<typeof setTimeout> | undefined;
  /** Answers still expected, oldest first. The worker answers every
   * request exactly once and in order, so the next answer is always for
   * the oldest pending request. */
  readonly #pending: ((event: CoreAnswer) => void)[] = [];
  #helloAnswered = false;

  constructor(worker: WorkerPort = startCoreWorker()) {
    this.#worker = worker;
    worker.onmessage = (event) => {
      this.#receive(event.data);
    };
    worker.onerror = (event) => {
      this.#fail(`core worker error: ${event.message || 'unknown'}`);
    };
    this.#arm(`core did not answer within ${HANDSHAKE_TIMEOUT_MS / 1000} s`);
    worker.postMessage({ type: 'hello', protocol: PROTOCOL_VERSION, ui_build: UI_BUILD });
  }

  get status(): CoreStatus {
    return this.#status;
  }

  /** Calls `listener` on every status change; returns an unsubscribe function. */
  subscribe(listener: (status: CoreStatus) => void): () => void {
    this.#listeners.add(listener);
    return () => this.#listeners.delete(listener);
  }

  /** Calls `listener` with every gateway push; returns an unsubscribe function. */
  onPush(listener: (push: GatewayPush) => void): () => void {
    this.#pushListeners.add(listener);
    return () => this.#pushListeners.delete(listener);
  }

  /** Sends `request` and resolves with the core's answer. If the core is
   * not ready, or stops before answering, resolves with an `internal`
   * error instead; it never rejects. */
  request(request: Exclude<UiRequest, { type: 'hello' }>): Promise<CoreAnswer> {
    if (this.#status.state !== 'ready') {
      return Promise.resolve(unavailable(`core is ${this.#status.state}`));
    }
    return new Promise((resolve) => {
      this.#pending.push(resolve);
      this.#worker.postMessage(request);
    });
  }

  dispose(): void {
    clearTimeout(this.#timer);
    this.#listeners.clear();
    this.#pushListeners.clear();
    this.#worker.terminate();
    this.#flush('core stopped');
  }

  #receive(data: unknown): void {
    // A stopped worker's queued messages must not revive the session.
    if (this.#status.state === 'failed') return;
    if (!isCoreEvent(data)) {
      this.#fail('core sent an unrecognized event');
      return;
    }
    if (!this.#helloAnswered && data.type === 'recovering') {
      // Progress, not an answer: the deadline restarts.
      this.#arm(`saved session recovery stalled for ${HANDSHAKE_TIMEOUT_MS / 1000} s`);
      this.#set({ state: 'recovering', done: data.done, total: data.total });
      return;
    }
    if (!this.#helloAnswered) {
      this.#helloAnswered = true;
      this.#handshake(data);
      return;
    }
    // A durable-write failure and any other post-handshake internal fault
    // poison the worker. Leave Failed in place; a notice must not restore Ready.
    if (
      data.type === 'ready' ||
      data.type === 'incompatible' ||
      data.type === 'recovering' ||
      (data.type === 'error' && data.code === 'internal')
    ) {
      const reason =
        data.type === 'error' ? data.message : `core sent an unexpected ${data.type} event`;
      this.#fail(reason);
      return;
    }
    if (data.type === 'gateway') {
      for (const listener of this.#pushListeners) listener(data);
      return;
    }
    const resolve = this.#pending.shift();
    if (!resolve) {
      this.#fail(`core sent an unexpected ${data.type} event`);
      return;
    }
    resolve(data);
  }

  #handshake(data: CoreEvent): void {
    clearTimeout(this.#timer);
    switch (data.type) {
      case 'ready':
        this.#set({
          state: 'ready',
          protocol: data.protocol,
          coreBuild: data.core_build,
          site: data.site,
          session: data.session,
          initialScene: data.scene,
        });
        break;
      case 'incompatible':
        // Stop talking to a core this UI does not understand.
        this.#worker.terminate();
        this.#set({
          state: 'incompatible',
          coreProtocol: data.core_protocol,
          uiProtocol: data.ui_protocol,
        });
        break;
      case 'error':
        this.#fail(`${data.code}: ${data.message}`);
        break;
      default:
        this.#fail(`core answered hello with ${data.type}`);
    }
  }

  /** (Re)starts the handshake deadline. #handshake, #fail and dispose
   * clear it, so it fires only while starting or recovering. */
  #arm(reason: string): void {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(() => {
      this.#fail(reason);
    }, HANDSHAKE_TIMEOUT_MS);
  }

  #fail(reason: string): void {
    // A second fault (for example terminate firing onerror) must not replace
    // the reason that stopped the writer, or revive a flushed session.
    if (this.#status.state === 'failed') return;
    clearTimeout(this.#timer);
    this.#set({ state: 'failed', reason });
    this.#worker.terminate();
    this.#flush(reason);
  }

  #flush(reason: string): void {
    for (const resolve of this.#pending.splice(0)) resolve(unavailable(reason));
  }

  #set(status: CoreStatus): void {
    this.#status = status;
    for (const listener of this.#listeners) listener(status);
  }
}
