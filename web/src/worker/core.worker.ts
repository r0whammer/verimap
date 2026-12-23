// The worker owns both the speculative Rust session and its durable prefix.
// Never publish a speculative update or reuse the core after a failed write.
import type {
  CoreEvent,
  GatewayActionDto,
  GatewayOutboxDto,
  UiRequest,
} from '../generated/protocol.ts';
import init, { Core, debug_truth } from '../wasm/verimap_core.js';

declare const self: DedicatedWorkerGlobalScope;

const STORE = 'journal';
const BUDGET = 32 * 1024 * 1024;
const encoder = new TextEncoder();
// The bridge fails startup after 15 s without a sign of life, so report
// recovery progress well within that, however long the whole replay takes.
const PROGRESS_MS = 1_000;

interface Head {
  format: string;
  sequence: number;
  bytes: number;
}

/** One committed request and the events it produced. */
interface RequestBatch {
  request: string;
  events: string;
}

/** A successful session-file import replaces the durable prefix in one batch. */
interface ImportBatch {
  archive: string;
  observations: boolean;
  events: string;
}

type Batch = RequestBatch | ImportBatch;

function isImportBatch(batch: Batch): batch is ImportBatch {
  return 'archive' in batch;
}

function openJournal(initial: Head): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const open = indexedDB.open('verimap', 1);
    open.onupgradeneeded = () => {
      open.result.createObjectStore(STORE).add(initial, 0);
    };
    open.onblocked = () => {
      reject(new Error('Close other VeriMap tabs and reload.'));
    };
    open.onerror = () => {
      reject(open.error ?? new Error('Journal open failed'));
    };
    open.onsuccess = () => {
      const db = open.result;
      db.onversionchange = () => {
        db.close();
      };
      resolve(db);
    };
  });
}

// Run all writes synchronously in the get callback. A synchronous exception
// after add() must abort too, otherwise a batch could outlive its metadata.
function append(db: IDBDatabase, before: Head, after: Head, batch: Batch): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    const store = tx.objectStore(STORE);
    const read = store.get(0);
    tx.oncomplete = () => {
      resolve();
    };
    tx.onabort = () => {
      reject(tx.error ?? new Error('Journal transaction aborted'));
    };
    read.onsuccess = () => {
      try {
        const head = read.result as Head;
        if (
          head.format !== before.format ||
          head.sequence !== before.sequence ||
          head.bytes !== before.bytes
        ) {
          throw new Error('Session changed in another tab. Reload to continue.');
        }
        store.add(batch, after.sequence);
        store.put(after, 0);
      } catch (error) {
        tx.abort();
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    };
  });
}

function readPage<T>(db: IDBDatabase, range: IDBKeyRange, limit: number): Promise<T[]> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE);
    const read = tx.objectStore(STORE).getAll(range, limit);
    tx.oncomplete = () => {
      resolve(read.result as T[]);
    };
    tx.onabort = () => {
      reject(tx.error ?? new Error('Journal read failed'));
    };
  });
}

function handle(core: Core, request: string): CoreEvent {
  return JSON.parse(core.handle(request)) as CoreEvent;
}

function applyBatch(core: Core, batch: Batch): void {
  if (isImportBatch(batch)) {
    // Bulk import bypasses the 64 KiB JSON request limit used by handle().
    const event = JSON.parse(core.import_session(batch.archive, batch.observations)) as CoreEvent;
    if (event.type === 'error') {
      throw new Error(event.message);
    }
    return;
  }
  handle(core, batch.request);
}

function size(batch: Batch): number {
  if (isImportBatch(batch)) {
    return (
      encoder.encode(batch.events).length +
      encoder.encode(batch.archive).length +
      (batch.observations ? 1 : 0)
    );
  }
  return encoder.encode(batch.events).length + encoder.encode(batch.request).length;
}

// Drop the previous durable prefix and write one import batch. Checked against
// the same head CAS as append so a stale tab cannot clobber a newer journal.
function replaceJournal(
  db: IDBDatabase,
  before: Head,
  after: Head,
  batch: ImportBatch,
): Promise<void> {
  return new Promise((resolve, reject) => {
    const tx = db.transaction(STORE, 'readwrite', { durability: 'strict' });
    const store = tx.objectStore(STORE);
    const read = store.get(0);
    tx.oncomplete = () => {
      resolve();
    };
    tx.onabort = () => {
      reject(tx.error ?? new Error('Journal transaction aborted'));
    };
    read.onsuccess = () => {
      try {
        const head = read.result as Head;
        if (
          head.format !== before.format ||
          head.sequence !== before.sequence ||
          head.bytes !== before.bytes
        ) {
          throw new Error('Session changed in another tab. Reload to continue.');
        }
        store.clear();
        store.put(after, 0);
        if (after.sequence > 0) {
          store.add(batch, after.sequence);
        }
      } catch (error) {
        tx.abort();
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    };
  });
}

class Journal {
  readonly db: IDBDatabase;
  head: Head;

  constructor(db: IDBDatabase, head: Head) {
    this.db = db;
    this.head = head;
  }

  // Re-executing deterministic inputs also restores the simulator, source
  // deduplication, counters and ID allocators. Require exact event equality.
  static async recover(
    core: Core,
    ready: Extract<CoreEvent, { type: 'ready' }>,
    progress: (done: number, total: number) => void,
  ): Promise<Journal> {
    const format = JSON.stringify([1, ready.session, ready.site]);
    const db = await openJournal({ format, sequence: 0, bytes: 0 });
    const [head] = await readPage<Head>(db, IDBKeyRange.only(0), 1);
    if (head?.format !== format) throw new Error('Unsupported session schema or scenario.');
    if (
      !Number.isSafeInteger(head.sequence) ||
      head.sequence < 0 ||
      head.sequence > Number(ready.scene.timeline.journal_limit) ||
      !Number.isSafeInteger(head.bytes) ||
      head.bytes < 0 ||
      head.bytes > BUDGET
    ) {
      throw new Error('Invalid journal metadata.');
    }
    let sequence = 0;
    let bytes = 0;
    let reported = Date.now();
    if (head.sequence > 0) progress(0, head.sequence);
    while (sequence < head.sequence) {
      const page = await readPage<Batch>(db, IDBKeyRange.bound(sequence, head.sequence, true), 128);
      if (!page.length) throw new Error('Missing journal batch.');
      for (const batch of page) {
        const valid = isImportBatch(batch)
          ? typeof batch.archive === 'string' &&
            typeof batch.observations === 'boolean' &&
            typeof batch.events === 'string'
          : typeof batch.request === 'string' && typeof batch.events === 'string';
        if (!valid || (bytes += size(batch)) > head.bytes) {
          throw new Error('Invalid journal batch.');
        }
        applyBatch(core, batch);
        const next = core.journal_len();
        if (
          next <= sequence ||
          next > head.sequence ||
          core.journal_since(sequence) !== batch.events
        ) {
          throw new Error('Journal replay mismatch.');
        }
        sequence = next;
        if (Date.now() - reported >= PROGRESS_MS) {
          reported = Date.now();
          progress(sequence, head.sequence);
        }
      }
    }
    if (bytes !== head.bytes) throw new Error('Journal size mismatch.');
    return new Journal(db, head);
  }

  // Any request that committed events (simulation, operator edits, surface
  // chunks) is saved before its answer is posted, whatever the answer type.
  async commit(core: Core, request: string): Promise<void> {
    const sequence = core.journal_len();
    if (sequence === this.head.sequence) return;
    const batch = { request, events: core.journal_since(this.head.sequence) };
    const bytes = this.head.bytes + size(batch);
    if (bytes > BUDGET)
      throw new Error(
        '32 MiB history limit reached. Start a new session in a separate browser profile.',
      );
    const after = { ...this.head, sequence, bytes };
    await append(this.db, this.head, after, batch);
    this.head = after;
  }

  // Import replaces the live journal; the durable prefix must match or a
  // reload would restore the pre-import session.
  async replaceWithImport(core: Core, archive: string, observations: boolean): Promise<void> {
    const events = core.journal_since(0);
    const sequence = core.journal_len();
    const batch: ImportBatch = { archive, observations, events };
    const bytes = size(batch);
    if (bytes > BUDGET)
      throw new Error(
        '32 MiB history limit reached. Start a new session in a separate browser profile.',
      );
    const after = { format: this.head.format, sequence, bytes };
    await replaceJournal(this.db, this.head, after, batch);
    this.head = after;
  }
}

let core: Core;
let journal: Journal | undefined;
let failure: string | undefined;

function monotonicMs(): bigint {
  return BigInt(Math.floor(performance.now()));
}

/** Stops the worker like a failed write: the bridge leaves Ready for Failed. */
function stop(reason: string): void {
  if (failure) return;
  journal?.db.close();
  failure = `Session stopped. ${reason} Reload to continue.`;
  self.postMessage({ type: 'error', code: 'internal', message: failure } satisfies CoreEvent);
}

// While the view follows a gateway, this moves bytes for the core and
// nothing else: it performs the core's actions with fetch and one
// WebSocket, and reports each answer, frame and close back to it. The
// gateway is same-origin (docs/gateway.md), so URLs are relative.
// Bootstrap, gaps, duplicates, flow control, reconnects and pending edits
// are decided in Rust (crates/verimap-wasm/src/gateway.rs).
class GatewayTransport {
  #socket: WebSocket | null = null;
  #timer: ReturnType<typeof setInterval> | undefined;

  /** Performs an outbox from the core and posts its push to the UI. */
  run(json: string): void {
    const outbox = JSON.parse(json) as GatewayOutboxDto;
    if (outbox.push) self.postMessage(outbox.push);
    for (const action of outbox.actions) this.#perform(action);
    // Ticks drive retries after a backoff and refresh the age shown.
    if (outbox.push && this.#timer === undefined) {
      this.#timer = setInterval(() => {
        this.#guard(() => core.gateway_tick(monotonicMs()));
      }, 1_000);
    } else if (!outbox.push && this.#timer !== undefined) {
      clearInterval(this.#timer);
      this.#timer = undefined;
    }
  }

  #guard(step: () => string): void {
    if (failure) return;
    try {
      this.run(step());
    } catch (error) {
      this.#close();
      clearInterval(this.#timer);
      stop(`Gateway transport failed: ${String(error)}`);
    }
  }

  #input(kind: string, tag: bigint, status: number, body: string): void {
    this.#guard(() => core.gateway_input(kind, tag, status, body, monotonicMs()));
  }

  #perform(action: GatewayActionDto): void {
    switch (action.type) {
      case 'fetch_checkpoint':
        void this.#get('/v1/checkpoint', 'checkpoint', 0n);
        break;
      case 'fetch_events':
        void this.#get(`/v1/events?after=${action.after}&limit=${action.limit}`, 'events', 0n);
        break;
      case 'probe':
        void this.#get(
          `/v1/events?after=${action.after}&limit=1`,
          'probe',
          BigInt(action.connection),
        );
        break;
      case 'subscribe':
        this.#subscribe(BigInt(action.connection), action.after);
        break;
      case 'disconnect':
        this.#close();
        break;
      case 'post_command':
        void this.#post(action.pending, action.body, action.token);
        break;
    }
  }

  // Status 0 reports a request that got no answer at all.
  async #get(path: string, kind: string, tag: bigint): Promise<void> {
    let status = 0;
    let body = '';
    try {
      const response = await fetch(path, { cache: 'no-store' });
      status = response.status;
      body = await response.text();
    } catch {
      // No answer at all: reported as status 0.
    }
    this.#input(kind, tag, status, body);
  }

  async #post(pending: string, command: string, token: string): Promise<void> {
    let status = 0;
    let body = '';
    try {
      const response = await fetch('/v1/commands', {
        method: 'POST',
        cache: 'no-store',
        headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${token}` },
        body: command,
      });
      status = response.status;
      body = await response.text();
    } catch {
      // No answer at all: reported as status 0.
    }
    this.#input('ack', BigInt(pending), status, body);
  }

  #subscribe(connection: bigint, after: string): void {
    this.#close();
    const url = new URL(`/v1/stream?after=${after}`, self.location.href);
    url.protocol = url.protocol === 'https:' ? 'wss:' : 'ws:';
    const socket = new WebSocket(url);
    let opened = false;
    socket.onopen = () => {
      opened = true;
    };
    socket.onmessage = (event: MessageEvent<unknown>) => {
      if (this.#socket !== socket) return;
      // The gateway sends text only; anything else fails to decode in Rust.
      this.#input('frame', connection, 0, typeof event.data === 'string' ? event.data : '');
    };
    // A browser hides why an upgrade failed; the core probes over HTTP.
    socket.onclose = () => {
      if (this.#socket !== socket) return;
      this.#socket = null;
      this.#input('closed', connection, opened ? 1 : 0, '');
    };
    this.#socket = socket;
  }

  /** Closes the stream without reporting it. */
  #close(): void {
    const socket = this.#socket;
    this.#socket = null;
    socket?.close();
  }
}

const gateway = new GatewayTransport();

async function answer(request: UiRequest): Promise<CoreEvent> {
  if (request.type === 'open_capture') {
    // Bulk path like import. A capture replays into its own scene in Rust and
    // commits nothing to the live journal, so IndexedDB is never touched.
    return JSON.parse(core.open_capture(request.capture)) as CoreEvent;
  }
  if (request.type === 'import_session') {
    // Speculative WASM import first; rejected archives leave IDB untouched.
    const event = JSON.parse(
      core.import_session(request.archive, request.observations),
    ) as CoreEvent;
    if (event.type !== 'error' && journal) {
      await journal.replaceWithImport(core, request.archive, request.observations);
    }
    return event;
  }
  const json = JSON.stringify(request);
  const event = handle(core, json);
  if (event.type === 'ready' && !journal) {
    journal = await Journal.recover(core, event, (done, total) => {
      self.postMessage({
        type: 'recovering',
        done: String(done),
        total: String(total),
      } satisfies CoreEvent);
    });
    return handle(core, json); // Complete live view after replay.
  }
  if (journal) await journal.commit(core, json);
  return event;
}

// The debug worker has no session, journal or request queue.
if (self.name === 'verimap-debug') {
  const ready = init();
  self.onmessage = (event: MessageEvent<bigint>) => {
    void ready
      .then(() => {
        self.postMessage(debug_truth(event.data));
      })
      .catch(() => {
        self.postMessage(null);
      });
  };
} else {
  let benchMemory: WebAssembly.Memory | undefined;
  let pending = init()
    .then(({ memory }) => {
      if (import.meta.env.MODE === 'bench') benchMemory = memory;
      core = new Core();
    })
    .catch((error: unknown) => {
      // Vanadium on GrapheneOS turns WebAssembly off with JavaScript JIT.
      failure =
        'WebAssembly' in self
          ? `Core failed to load: ${String(error)}`
          : 'This browser has WebAssembly turned off, and the map needs it. In Vanadium, tap the icon left of the address, open Permissions, allow JavaScript JIT, then reload.';
    });

  self.onmessage = (event: MessageEvent<UiRequest>) => {
    pending = pending.then(async () => {
      if (!failure) {
        try {
          const reply = await answer(event.data);
          if (import.meta.env.MODE === 'bench' && reply.type === 'scene') {
            Object.assign(reply, {
              acceptedAt: performance.timeOrigin + performance.now(),
              wasmBytes: benchMemory?.buffer.byteLength,
            });
          }
          self.postMessage(reply);
          // Pending edits to send, a stream to open or close, and status.
          gateway.run(core.gateway_outbox(monotonicMs()));
          return;
        } catch (error) {
          journal?.db.close();
          // code `internal` after hello: the bridge leaves Ready for Failed.
          failure = `Session stopped. No new changes acknowledged. ${String(error)} Check browser storage and reload.`;
        }
      }
      self.postMessage({ type: 'error', code: 'internal', message: failure } satisfies CoreEvent);
    });
  };
}
