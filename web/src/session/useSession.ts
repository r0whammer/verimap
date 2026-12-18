// The UI's handle on the core session: one worker for the component's
// lifetime, the scene snapshot built from the core's answers, and playback.
// Every scene change comes from the core; this hook only decides when to
// ask (playback pacing, coalescing a dragged scrubber) and keeps the answers
// in order.
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type {
  EntityDetailDto,
  FaultDto,
  GatewayStatusDto,
  PendingEditDto,
  PlacedPointDto,
  TimelineDto,
  U64String,
  UiRequest,
} from '../generated/protocol.ts';
import { applyUpdate, type SceneSnapshot } from '../scene/model.ts';
import { CoreBridge, type CoreAnswer, type CoreStatus } from '../worker/bridge.ts';
import { detailFor, requestDetail, type DetailView, type KeyedDetail } from './entityDetail.ts';
import { readCaptureFile, readSessionFile } from './transfer.ts';

export const SPEEDS = [1, 2, 5, 10] as const;
export type Speed = (typeof SPEEDS)[number];

export interface StateHash {
  readonly tick: U64String;
  readonly sequence: U64String;
  readonly hash: string;
}

/** An accepted creation: the new annotation's ID, or null when it was sent
 * to the gateway and is pending there. Null overall when refused. */
export type Created = { readonly id: string | null } | null;

/** The gateway link and the edits waiting on it, from the worker's pushes. */
export interface GatewayView {
  readonly status: GatewayStatusDto;
  readonly pending: readonly PendingEditDto[];
}

export interface MarkerEdit {
  readonly label?: string;
  readonly at?: PlacedPointDto;
}

type Faults = Record<'camera_fault' | 'pose_fault', FaultDto>;
const NO_FAULTS: Faults = { camera_fault: 'off', pose_fault: 'off' };

export interface Session {
  readonly faults: Faults;
  readonly setFaults: (faults: Faults) => void;
  readonly core: CoreStatus;
  /** What the current view shows (live or reviewed history). */
  readonly scene: SceneSnapshot | null;
  readonly playing: boolean;
  readonly speed: Speed;
  /** The latest request failure, as text for the operator. */
  readonly notice: string | null;
  readonly stateHash: StateHash | null;
  readonly play: () => void;
  readonly pause: () => void;
  readonly setSpeed: (speed: Speed) => void;
  /** One tick forward: live, or through reviewed history. */
  readonly step: () => void;
  /** Shows history up to `tick` (read-only). Rapid calls coalesce. */
  readonly scrub: (tick: U64String) => void;
  readonly goLive: () => void;
  /** Successful creation or replacement returns the annotation ID. */
  readonly putGeometry: (
    request: Extract<UiRequest, { type: 'put_path' | 'put_correction' }>,
  ) => Promise<Created>;
  readonly addMarker: (label: string, at: PlacedPointDto) => Promise<Created>;
  /** Resolves with whether the core accepted the edit. */
  readonly editMarker: (id: string, baseRevision: U64String, edit: MarkerEdit) => Promise<boolean>;
  readonly deleteAnnotation: (id: string, baseRevision: U64String) => Promise<boolean>;
  readonly undoTarget: { id: string; revision: U64String; deleted: boolean } | null;
  readonly undo: () => Promise<Created>;
  readonly removeEntity: (id: string, baseRevision: U64String) => Promise<boolean>;
  /** The entity's detail in the current view; no notice on failure. */
  readonly inspect: (id: string) => Promise<EntityDetailDto | null>;
  readonly transferring: boolean;
  readonly exportSession: () => Promise<void>;
  readonly importSession: (file: File, observations: boolean) => Promise<boolean>;
  /** Shows a recorded phone-v1 capture, or with `walk` a live walk file
   * (up to 32 MiB), instead of the demo; the demo session and its saved
   * journal are kept. Resolves with whether the core accepted it. */
  readonly openCapture: (file: File, walk?: boolean) => Promise<boolean>;
  /** Discards the capture and shows the demo session as it was left. */
  readonly closeCapture: () => Promise<void>;
  readonly computeStateHash: () => void;
  readonly dismissNotice: () => void;
  /** Set while the view follows a gateway, from its latest push. */
  readonly gateway: GatewayView | null;
  /** Follows the same-origin gateway; an empty token means read-only. */
  readonly connectGateway: (token: string) => Promise<void>;
  /** Shows the independent local session again. */
  readonly leaveGateway: () => Promise<void>;
  readonly dismissPending: (id: U64String) => void;
}

/** A timeline request waiting to be sent. `step` is resolved to `advance`
 * or `review_step` when sent, from the mode of the latest answer. */
type TimelineIntent =
  | { readonly kind: 'step'; readonly ticks: number; readonly playback: boolean }
  | { readonly kind: 'review'; readonly tick: U64String }
  | { readonly kind: 'live' };

type Request = Exclude<UiRequest, { type: 'hello' }>;

function describe(answer: CoreAnswer & { type: 'error' }): string {
  return `${answer.message} (${answer.code.replaceAll('_', ' ')})`;
}

function created(answer: CoreAnswer): Created {
  if (answer.type === 'pending') return { id: null };
  return answer.type === 'scene' ? { id: answer.update.annotations[0]?.id ?? null } : null;
}

function accepted(answer: CoreAnswer): boolean {
  return answer.type === 'scene' || answer.type === 'pending';
}

function atEnd(t: TimelineDto): boolean {
  return t.mode === 'review' && t.tick === t.live_tick;
}

export function useSession(): Session {
  const [core, setCore] = useState<CoreStatus>({ state: 'starting' });
  const [scene, setScene] = useState<SceneSnapshot | null>(null);
  const [playing, setPlaying] = useState(false);
  const [speed, setSpeed] = useState<Speed>(1);
  const [notice, setNotice] = useState<string | null>(null);
  const [stateHash, setStateHash] = useState<StateHash | null>(null);
  const [transferring, setTransferring] = useState(false);
  const [faults, showFaults] = useState(NO_FAULTS);
  const [gateway, setGateway] = useState<GatewayView | null>(null);
  const activeFaults = useRef(NO_FAULTS);
  const setFaults = (next: Faults) => {
    activeFaults.current = next;
    showFaults(next);
  };
  const transfer = useRef(false);
  const bridge = useRef<CoreBridge | null>(null);
  // The timeline of the latest answer, read when sending the next timeline
  // request (React state may not have caught up yet).
  const timeline = useRef<TimelineDto | null>(null);
  // Timeline requests go one at a time, so a mode change (review/live) is
  // always answered before the next step is resolved against it.
  const queue = useRef<TimelineIntent[]>([]);
  const timelineBusy = useRef(false);

  useEffect(() => {
    const b = new CoreBridge();
    bridge.current = b;
    const unsubscribe = b.subscribe((status) => {
      setCore(status);
      if (status.state === 'ready') {
        timeline.current = status.initialScene.timeline;
        setScene(applyUpdate(null, status.initialScene));
      } else {
        setPlaying(false);
      }
    });
    // Pushes come only while following a gateway, in order with answers.
    const unsubscribePush = b.onPush(({ status, pending, update }) => {
      setGateway({ status, pending });
      if (update) {
        timeline.current = update.timeline;
        setScene((previous) => applyUpdate(previous, update));
      }
    });
    return () => {
      unsubscribe();
      unsubscribePush();
      b.dispose();
      bridge.current = null;
      queue.current = [];
      timelineBusy.current = false;
    };
  }, []);

  const send = useCallback(async (request: Request, quiet = false): Promise<CoreAnswer> => {
    const b = bridge.current;
    if (!b) return { type: 'error', code: 'internal', message: 'core stopped' };
    const answer = await b.request(request);
    if (answer.type === 'scene') {
      const { update } = answer;
      timeline.current = update.timeline;
      setScene((previous) => applyUpdate(previous, update));
      if (update.problem) {
        setNotice(`${update.problem.message} (${update.problem.code.replaceAll('_', ' ')})`);
        setPlaying(false);
      }
    } else if (answer.type === 'error' && !quiet) {
      setNotice(describe(answer));
    }
    return answer;
  }, []);

  // Sends queued timeline requests one at a time until the queue is empty.
  const pump = useCallback(() => {
    const next = (): void => {
      if (timelineBusy.current) return;
      const intent = queue.current.shift();
      if (!intent) return;
      // A gateway view has no local timeline to step or review.
      if (timeline.current?.connected) {
        setPlaying(false);
        next();
        return;
      }
      let request: Request;
      if (intent.kind === 'review') request = { type: 'review', tick: intent.tick };
      else if (intent.kind === 'live') request = { type: 'go_live' };
      else if (timeline.current?.mode === 'review') {
        if (atEnd(timeline.current)) {
          // Nothing recorded beyond this point.
          if (intent.playback) setPlaying(false);
          next();
          return;
        }
        request = { type: 'review_step', ticks: intent.ticks };
      } else {
        request = { type: 'advance', ticks: intent.ticks, ...activeFaults.current };
      }
      timelineBusy.current = true;
      void send(request).then((answer) => {
        timelineBusy.current = false;
        if (intent.kind === 'step' && intent.playback) {
          if (answer.type !== 'scene' || atEnd(answer.update.timeline)) setPlaying(false);
        }
        next();
      });
    };
    next();
  }, [send]);

  const enqueue = useCallback(
    (intent: TimelineIntent) => {
      if (transfer.current) return;
      // A newer scrub target replaces one not yet sent.
      if (intent.kind === 'review') {
        queue.current = queue.current.filter((i) => i.kind !== 'review');
      }
      queue.current.push(intent);
      pump();
    },
    [pump],
  );

  const ready = core.state === 'ready';
  const tickMs = ready ? core.session.tick_ms : 100;

  // Playback: one request per tick interval, `speed` ticks each, skipped
  // while the previous one is unanswered. A slow core therefore plays
  // slower than nominal rather than building a backlog.
  useEffect(() => {
    if (!playing || !ready) return;
    const id = setInterval(() => {
      if (timelineBusy.current || queue.current.length > 0) return;
      enqueue({ kind: 'step', ticks: speed, playback: true });
    }, tickMs);
    return () => {
      clearInterval(id);
    };
  }, [playing, ready, speed, tickMs, enqueue]);

  // Before replacing the view: drop queued timeline work, then wait for any
  // in-flight advance/review so its answer cannot land after the new view.
  const settleTimeline = useCallback(async () => {
    setPlaying(false);
    queue.current = [];
    if (!timelineBusy.current) return;
    await new Promise<void>((resolve) => {
      const start = Date.now();
      const wait = (): void => {
        if (!timelineBusy.current || Date.now() - start > 30_000) resolve();
        else setTimeout(wait, 10);
      };
      wait();
    });
  }, []);

  const [undoTarget, setUndoTarget] = useState<Session['undoTarget']>(null);
  const mutate = useCallback(
    async (request: Request): Promise<CoreAnswer> => {
      const answer = await send(request);
      if (answer.type === 'pending') setNotice(null);
      if (answer.type === 'scene') {
        setNotice(null);
        const { annotations, removed_annotations, timeline } = answer.update;
        const id = annotations[0]?.id ?? removed_annotations[0];
        if (request.type === 'undo_annotation') {
          setUndoTarget(null);
        } else if (id !== undefined) {
          setUndoTarget({
            id,
            revision: timeline.sequence,
            deleted: removed_annotations.length > 0,
          });
        }
      }
      return answer;
    },
    [send],
  );

  return {
    faults,
    setFaults,
    core,
    scene,
    playing,
    speed,
    notice,
    stateHash,
    play: useCallback(() => {
      setNotice(null);
      if (timeline.current?.capture && atEnd(timeline.current)) {
        enqueue({ kind: 'review', tick: '0' });
      }
      setPlaying(true);
    }, [enqueue]),
    pause: useCallback(() => {
      setPlaying(false);
    }, []),
    setSpeed,
    step: useCallback(() => {
      enqueue({ kind: 'step', ticks: 1, playback: false });
    }, [enqueue]),
    scrub: useCallback(
      (tick: U64String) => {
        enqueue({ kind: 'review', tick });
      },
      [enqueue],
    ),
    goLive: useCallback(() => {
      enqueue({ kind: 'live' });
    }, [enqueue]),
    putGeometry: useCallback(
      async (request: Extract<UiRequest, { type: 'put_path' | 'put_correction' }>) =>
        created(await mutate(request)),
      [mutate],
    ),
    addMarker: useCallback(
      async (label: string, at: PlacedPointDto) =>
        created(await mutate({ type: 'add_marker', label, at })),
      [mutate],
    ),
    editMarker: useCallback(
      async (id: string, baseRevision: U64String, edit: MarkerEdit) => {
        const answer = await mutate({
          type: 'edit_marker',
          id,
          base_revision: baseRevision,
          label: edit.label ?? null,
          at: edit.at ?? null,
        });
        return accepted(answer);
      },
      [mutate],
    ),
    deleteAnnotation: useCallback(
      async (id: string, baseRevision: U64String) =>
        accepted(await mutate({ type: 'delete_annotation', id, base_revision: baseRevision })),
      [mutate],
    ),
    undoTarget,
    undo: useCallback(async () => {
      if (!undoTarget) return null;
      const answer = await mutate({
        type: 'undo_annotation',
        id: undoTarget.id,
        base_revision: undoTarget.revision,
      });
      return created(answer);
    }, [mutate, undoTarget]),
    removeEntity: useCallback(
      async (id: string, baseRevision: U64String) =>
        accepted(await mutate({ type: 'remove_entity', id, base_revision: baseRevision })),
      [mutate],
    ),
    inspect: useCallback(
      async (id: string) => {
        const answer = await send({ type: 'inspect_entity', id }, true);
        return answer.type === 'entity_detail' ? answer.detail : null;
      },
      [send],
    ),
    transferring,
    exportSession: async () => {
      if (transfer.current) return;
      transfer.current = true;
      setTransferring(true);
      setPlaying(false);
      try {
        const result = await send({ type: 'export_session' });
        if (result.type === 'session_export') {
          const url = URL.createObjectURL(
            new Blob([result.archive], { type: 'application/octet-stream' }),
          );
          const link = document.createElement('a');
          link.download = 'session.verimap';
          link.href = url;
          link.click();
          setTimeout(() => {
            URL.revokeObjectURL(url);
          }, 1000);
          setNotice(null);
        }
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    importSession: async (file, observations) => {
      if (transfer.current) return false;
      transfer.current = true;
      setTransferring(true);
      try {
        await settleTimeline();
        const read = await readSessionFile(file);
        if (!read.ok) {
          setNotice(read.message);
          return false;
        }
        // The bridge never rejects: a refused or failed import arrives as an
        // error answer, which `send` reports with its own code and message.
        const answer = await mutate({
          type: 'import_session',
          archive: read.archive,
          observations,
        });
        if (answer.type !== 'scene') return false;
        setFaults(NO_FAULTS);
        setStateHash(null);
        return true;
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    openCapture: async (file, walk = false) => {
      if (transfer.current) return false;
      transfer.current = true;
      setTransferring(true);
      try {
        await settleTimeline();
        // A walk is a session-sized file; Rust recognizes it by its manifest.
        const read = await (walk ? readSessionFile(file) : readCaptureFile(file));
        if (!read.ok) {
          setNotice(read.message);
          return false;
        }
        // Size, format and every frame are checked in Rust; a refusal arrives
        // as a typed error answer that `send` shows as a notice.
        const answer = await send({ type: 'open_capture', capture: read.archive });
        if (answer.type !== 'scene') return false;
        setNotice(null);
        setStateHash(null);
        return true;
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    closeCapture: async () => {
      if (transfer.current) return;
      transfer.current = true;
      setTransferring(true);
      try {
        await settleTimeline();
        const answer = await send({ type: 'close_capture' });
        if (answer.type === 'scene') setStateHash(null);
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    computeStateHash: useCallback(() => {
      // Don't show the previous result while a fresh request is pending.
      setStateHash(null);
      void send({ type: 'state_hash' }).then((answer) => {
        if (answer.type === 'state_hash') {
          setStateHash({ tick: answer.tick, sequence: answer.sequence, hash: answer.hash });
        }
      });
    }, [send]),
    dismissNotice: useCallback(() => {
      setNotice(null);
    }, []),
    gateway,
    connectGateway: async (token) => {
      if (transfer.current) return;
      transfer.current = true;
      setTransferring(true);
      try {
        await settleTimeline();
        const answer = await send({ type: 'connect_gateway', token: token === '' ? null : token });
        if (answer.type === 'scene') {
          setNotice(null);
          setStateHash(null);
          setUndoTarget(null);
        }
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    leaveGateway: async () => {
      if (transfer.current) return;
      transfer.current = true;
      setTransferring(true);
      try {
        const answer = await send({ type: 'leave_gateway' });
        if (answer.type === 'scene') {
          setGateway(null);
          setStateHash(null);
          setUndoTarget(null);
        }
      } finally {
        transfer.current = false;
        setTransferring(false);
      }
    },
    dismissPending: useCallback(
      (id: U64String) => {
        void send({ type: 'dismiss_pending', id });
      },
      [send],
    ),
  };
}

/** The selected entity's history in the current view, refreshed whenever
 * the view (mode, tick or sequence) changes. Null while unknown, not in
 * view, or while the answer for the current view is pending or failed: an
 * answer for a different view is never shown. */
export function useEntityDetail(session: Session, id: string | null): EntityDetailDto | null {
  const [latest, setLatest] = useState<KeyedDetail | null>(null);
  const inView = id !== null && session.scene?.entities.has(id) === true;
  const timeline = session.scene?.timeline;
  const mode = timeline?.mode;
  const tick = timeline?.tick;
  const sequence = timeline?.sequence;
  const view = useMemo<DetailView | null>(
    () =>
      inView && mode !== undefined && tick !== undefined && sequence !== undefined
        ? { id, mode, tick, sequence }
        : null,
    [id, inView, mode, tick, sequence],
  );
  const { inspect } = session;
  useEffect(() => {
    if (view === null) return;
    let current = true;
    void requestDetail(inspect, view).then((answer) => {
      if (current) setLatest(answer);
    });
    return () => {
      current = false;
    };
  }, [view, inspect]);
  return detailFor(latest, view);
}
