// Generated from schemas/worker-bridge.schema.json by web/scripts/gen-types.mjs.
// Do not edit; run `just gen`. Types only: incoming data is validated in Rust.

/**
 * The core's answer to one request.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "CoreEvent".
 */
export type CoreEvent =
  | {
      /**
       * UTF-8 file contents.
       */
      archive: string;
      type: 'session_export';
    }
  | {
      /**
       * Core (WASM) build identifier, for diagnostics only.
       */
      core_build: string;
      protocol: ProtocolVersion;
      scene: SceneUpdateDto;
      session: SessionDto;
      site: SiteDto;
      type: 'ready';
    }
  | {
      done: U64String;
      total: U64String;
      type: 'recovering';
    }
  | {
      type: 'scene';
      update: SceneUpdateDto;
    }
  | {
      detail: EntityDetailDto;
      type: 'entity_detail';
    }
  | {
      /**
       * 64-bit FNV-1a of the canonical encoding, 16 lowercase hex digits.
       */
      hash: string;
      sequence: U64String;
      tick: U64String;
      type: 'state_hash';
    }
  | {
      pending: PendingEditDto;
      type: 'pending';
    }
  | {
      /**
       * Edits sent but not yet visible in the replica, oldest first.
       */
      pending: PendingEditDto[];
      status: GatewayStatusDto;
      type: 'gateway';
      /**
       * Scene changes since the previous push, when there are any.
       */
      update?: SceneUpdateDto | null;
    }
  | {
      core_protocol: ProtocolVersion;
      type: 'incompatible';
      ui_protocol: ProtocolVersion;
    }
  | {
      code: ErrorCode;
      /**
       * Human-readable detail. Render as text only.
       */
      message: string;
      type: 'error';
    };
/**
 * Where an annotation's height came from.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PlacementDto".
 */
export type PlacementDto = 'ground_plane' | 'operator_height';
/**
 * A u64 as a canonical decimal string (no sign or leading zeros). Never convert it to a JavaScript Number unless it is known to be below 2^53.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "U64String".
 */
export type U64String = string;
/**
 * Believed class of a track: detector output, not a verified identity.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "EntityClassDto".
 */
export type EntityClassDto =
  'person' | 'animal' | 'vehicle' | 'building' | 'obstacle' | 'sensor' | 'unknown';
/**
 * How recently a track was observed, by the scene clock.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "FreshnessDto".
 */
export type FreshnessDto = 'active' | 'stale' | 'expired';
/**
 * Why a request was rejected.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "ErrorCode".
 */
export type ErrorCode =
  | 'request_too_large'
  | 'malformed_request'
  | 'invalid_field'
  | 'handshake_required'
  | 'not_found'
  | 'deleted'
  | 'precondition_failed'
  | 'wrong_mode'
  | 'journal_full'
  | 'rejected'
  | 'internal';
/**
 * Live source status, independent of scene review.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SourceHealthDto".
 */
export type SourceHealthDto = 'healthy' | 'degraded' | 'missing';
/**
 * How the live session's anchor was chosen.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "LiveAnchorOriginDto".
 */
export type LiveAnchorOriginDto = 'configured' | 'first_fix' | 'local_nominal';
/**
 * Whether the view shows the live session or a replayed past state.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "ViewModeDto".
 */
export type ViewModeDto = 'live' | 'review';
/**
 * Where a pending edit stands.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PendingStateDto".
 */
export type PendingStateDto =
  | {
      state: 'sending';
    }
  | {
      sequence: U64String;
      state: 'accepted';
    }
  | {
      /**
       * Machine-readable reason from the gateway.
       */
      code: string;
      /**
       * Explanation.
       */
      message: string;
      state: 'refused';
    }
  | {
      /**
       * What failed.
       */
      message: string;
      state: 'unknown';
    };
/**
 * The gateway stream's state (`verimap_domain::LinkState`). The worker
 * starts its replica at once, so it is never idle.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayLinkDto".
 */
export type GatewayLinkDto = 'connecting' | 'open' | 'waiting';
/**
 * One summary of the replica for display. Only `current` may be shown as
 * up to date.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayStateDto".
 */
export type GatewayStateDto =
  'current' | 'catching_up' | 'resyncing' | 'connecting' | 'reconnecting' | 'wrong_site';
/**
 * A transport step the worker performs for the core while it follows a
 * gateway. URLs are relative to the page's origin.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayActionDto".
 */
export type GatewayActionDto =
  | {
      type: 'fetch_checkpoint';
    }
  | {
      after: U64String;
      connection: U64String;
      type: 'subscribe';
    }
  | {
      type: 'disconnect';
    }
  | {
      after: U64String;
      limit: U64String;
      type: 'fetch_events';
    }
  | {
      after: U64String;
      connection: U64String;
      type: 'probe';
    }
  | {
      /**
       * The `OperatorCommandDto` JSON.
       */
      body: string;
      pending: U64String;
      /**
       * The bearer token.
       */
      token: string;
      type: 'post_command';
    };
/**
 * A request from the UI thread.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "UiRequest".
 */
export type UiRequest =
  | {
      protocol: ProtocolVersion;
      type: 'hello';
      /**
       * UI build identifier, for diagnostics only.
       */
      ui_build: string;
    }
  | {
      camera_fault?: FaultDto;
      pose_fault?: FaultDto;
      /**
       * Scene ticks to simulate.
       */
      ticks: number;
      type: 'advance';
    }
  | {
      at: PointMDto;
      /**
       * ID and revision when editing.
       */
      target?: PathTargetDto | null;
      type: 'put_correction';
    }
  | {
      /**
       * Closure is implicit for polygons.
       */
      closed: boolean;
      /**
       * Display label.
       */
      label: string;
      placement: PlacementDto;
      /**
       * Existing annotation and revision when editing.
       */
      target?: PathTargetDto | null;
      type: 'put_path';
      /**
       * Ground-plane vertices in order.
       *
       * @maxItems 256
       */
      vertices: PointMDto[];
    }
  | {
      at: PlacedPointDto;
      /**
       * Label, 1–128 bytes of UTF-8 without control characters.
       */
      label: string;
      type: 'add_marker';
    }
  | {
      /**
       * New position.
       */
      at?: PlacedPointDto | null;
      base_revision: U64String;
      /**
       * Annotation ID.
       */
      id: string;
      /**
       * New label.
       */
      label?: string | null;
      type: 'edit_marker';
    }
  | {
      base_revision: U64String;
      /**
       * Annotation ID.
       */
      id: string;
      type: 'delete_annotation';
    }
  | {
      base_revision: U64String;
      /**
       * Original annotation ID.
       */
      id: string;
      type: 'undo_annotation';
    }
  | {
      base_revision: U64String;
      /**
       * Track ID.
       */
      id: string;
      type: 'remove_entity';
    }
  | {
      /**
       * Track ID.
       */
      id: string;
      type: 'inspect_entity';
    }
  | {
      tick: U64String;
      type: 'review';
    }
  | {
      /**
       * Scene ticks to move.
       */
      ticks: number;
      type: 'review_step';
    }
  | {
      type: 'go_live';
    }
  | {
      type: 'state_hash';
    }
  | {
      type: 'export_session';
    }
  | {
      /**
       * Uncompressed VeriMap file, transported separately from small requests.
       */
      archive: string;
      /**
       * Run the estimator instead of applying committed fixes.
       */
      observations: boolean;
      type: 'import_session';
    }
  | {
      /**
       * UTF-8 phone-v1 JSON; the core enforces the 4 MiB input budget.
       */
      capture: string;
      type: 'open_capture';
    }
  | {
      type: 'close_capture';
    }
  | {
      /**
       * The gateway's session token, needed to edit. Without one the
       * view is read-only. Kept in worker memory only, never saved.
       */
      token?: string | null;
      type: 'connect_gateway';
    }
  | {
      type: 'leave_gateway';
    }
  | {
      id: U64String;
      type: 'dismiss_pending';
    };
/**
 * Fault applied to one simulated source during a live advance.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "FaultDto".
 */
export type FaultDto =
  | 'off'
  | 'duplicate'
  | 'reorder'
  | 'delay'
  | 'missing'
  | 'malformed'
  | 'burst'
  | 'missing_transform';

/**
 * Schema root naming every bridge message type, so generated TypeScript
 * declares each exactly once. Never sent on the wire.
 */
export interface WorkerBridge {
  event: CoreEvent;
  outbox: GatewayOutboxDto;
  request: UiRequest;
}
/**
 * A bridge protocol version. See docs/protocol.md for when each part changes.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "ProtocolVersion".
 */
export interface ProtocolVersion {
  /**
   * Incompatible changes.
   */
  major: number;
  /**
   * Backward-compatible additions.
   */
  minor: number;
}
/**
 * A change to what the view shows.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SceneUpdateDto".
 */
export interface SceneUpdateDto {
  /**
   * Annotations added or changed.
   */
  annotations: AnnotationDto[];
  /**
   * Surface chunks added or replaced.
   */
  chunks: ChunkDto[];
  /**
   * Latest transient scene-mm batch. Omission retains it on deltas.
   */
  depth_preview?: PointMmDto[] | null;
  /**
   * Tracks added or changed.
   */
  entities: EntityDto[];
  /**
   * Why the request stopped early, when the changes above are only part
   * of what was asked (for example a full journal stops the simulation).
   */
  problem?: ProblemDto | null;
  /**
   * Annotation IDs no longer present.
   */
  removed_annotations: string[];
  /**
   * Chunk ids no longer present, `ix,iy`.
   */
  removed_chunks: string[];
  /**
   * Track IDs no longer present (deleted, or absent in a review state).
   */
  removed_entities: string[];
  /**
   * When true, the lists below are the complete view: discard
   * everything else. When false, they are changes to apply.
   */
  replace: boolean;
  stats: IngestStatsDto;
  timeline: TimelineDto;
}
/**
 * An operator annotation.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "AnnotationDto".
 */
export interface AnnotationDto {
  /**
   * Whether this path is a polygon.
   */
  closed: boolean;
  /**
   * Stable ID, `namespace:local`.
   */
  id: string;
  /**
   * Label. Untrusted: render as text only.
   */
  label: string;
  placement: PlacementDto;
  position: PointMmDto;
  revision: U64String;
  /**
   * Ordered vertices for paths, empty for markers.
   */
  vertices: PointMmDto[];
}
/**
 * A scene position in integer millimetres (ENU from the anchor). Values
 * are within ±10⁸, so they are exact as JSON numbers.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PointMmDto".
 */
export interface PointMmDto {
  /**
   * East.
   */
  x_mm: number;
  /**
   * North.
   */
  y_mm: number;
  /**
   * Up.
   */
  z_mm: number;
}
/**
 * A 32 × 32 surface chunk in the scene frame.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "ChunkDto".
 */
export interface ChunkDto {
  /**
   * Row-major cells, 32 × 32. A height grid does not represent overhangs.
   */
  cells: CellDto[];
  /**
   * `ix,iy`, the key the view uses to upsert the chunk.
   */
  id: string;
  /**
   * Easting chunk index. Negative is west of the anchor.
   */
  ix: number;
  /**
   * Northing chunk index.
   */
  iy: number;
  revision: U64String;
}
/**
 * One reconstructed cell. Unknown cells have `known: false`, height 0, and
 * occupancy 0. That is not the same as an observed empty cell.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "CellDto".
 */
export interface CellDto {
  /**
   * Height above the anchor, millimetres. Zero when unknown.
   */
  height_mm: number;
  /**
   * Whether a sensor has reported this cell.
   */
  known: boolean;
  /**
   * Occupancy in basis points. Zero when unknown or observed empty.
   */
  occupancy_bp: number;
}
/**
 * A track as the map shows it.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "EntityDto".
 */
export interface EntityDto {
  class: EntityClassDto;
  /**
   * Detector confidence, basis points (0–10000). Not a calibrated
   * probability.
   */
  confidence_bp: number;
  freshness: FreshnessDto;
  /**
   * Stable track ID, `namespace:local`. Not a real-world identity.
   */
  id: string;
  last_observed_tick: U64String;
  position: PointMmDto;
  revision: U64String;
  /**
   * Horizontal 1σ uncertainty, millimetres.
   */
  sigma_mm: number;
  source: SourceRefDto;
}
/**
 * The observation a state came from.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SourceRefDto".
 */
export interface SourceRefDto {
  sequence: U64String;
  /**
   * Reporting source.
   */
  source_id: string;
}
/**
 * A problem reported alongside a partial result.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "ProblemDto".
 */
export interface ProblemDto {
  code: ErrorCode;
  /**
   * Human-readable detail. Render as text only.
   */
  message: string;
}
/**
 * Live adapter health and observation counts since the session started.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "IngestStatsDto".
 */
export interface IngestStatsDto {
  accepted: U64String;
  camera_faults: U64String;
  detector_health: SourceHealthDto;
  duplicates: U64String;
  /**
   * Age in live scene ticks of the freshest retained track, if any.
   */
  freshness_ticks?: number | null;
  late: U64String;
  pose_faults: U64String;
  pose_health: SourceHealthDto;
  poses: U64String;
  /**
   * Input overflows and normalization stalls, saturating.
   */
  queue_backpressure: number;
  /**
   * Source deliveries discarded before ingestion, saturating.
   */
  queue_dropped: number;
  /**
   * Maximum source deliveries admitted per tick.
   */
  queue_input_limit: number;
  /**
   * Largest source batch admitted since starting or restoring.
   */
  queue_input_peak: number;
  /**
   * Maximum batch awaiting ordered application.
   */
  queue_normalized_limit: number;
  /**
   * Largest batch awaiting ordered application.
   */
  queue_normalized_peak: number;
  received: U64String;
  rejected: U64String;
  unresolved: U64String;
}
/**
 * Where the view is in the session.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "TimelineDto".
 */
export interface TimelineDto {
  archive_object_limit: U64String;
  archive_objects: U64String;
  /**
   * Set while a recorded capture replaces the demo view. Its journal is
   * in memory only; `live_*` then mean the end of the capture.
   */
  capture?: CaptureDto | null;
  /**
   * Set while the view follows a gateway's scene as a replica. `live_*`
   * and `journal_events` then describe the replica, which keeps no
   * journal of its own.
   */
  connected?: boolean;
  journal_events: U64String;
  journal_limit: U64String;
  live_sequence: U64String;
  live_tick: U64String;
  mode: ViewModeDto;
  sequence: U64String;
  tick: U64String;
}
/**
 * A recorded phone capture shown instead of the demo session. Its scene
 * frame is the capture's local origin mapped onto the demo site, with no
 * surveyed or GPS alignment.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "CaptureDto".
 */
export interface CaptureDto {
  /**
   * Last camera centre at or before this tick, absent before the first exposure.
   */
  camera?: PointMmDto | null;
  frames: U64String;
  known_cells: U64String;
  /**
   * Recorded camera or phone positions at or before this tick, oldest
   * first: the newest 512 (`CAPTURE_TRAIL_POINTS`) of them.
   */
  trail?: PointMmDto[];
  /**
   * Set when the capture is a live walk exported from the live viewer.
   */
  walk?: WalkCaptureDto | null;
}
/**
 * Where an opened live walk came from (docs/live-ingest.md#walk-export).
 * Its scene frame is drawn at the demo site's anchor, like a phone capture.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "WalkCaptureDto".
 */
export interface WalkCaptureDto {
  origin: LiveAnchorOriginDto;
  /**
   * Distinct observation sources in the journal, sorted. Untrusted text.
   */
  sources: string[];
  trail_dropped: U64String;
}
/**
 * Versions and parameters of the running session.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SessionDto".
 */
export interface SessionDto {
  /**
   * Committed-event format and reducer version.
   */
  event_schema_version: number;
  /**
   * Ticks without observation before a track is expired.
   */
  expire_after_ticks: number;
  /**
   * Synthetic scene version.
   */
  scene_version: number;
  seed: U64String;
  /**
   * Simulator behavior version.
   */
  simulator_version: number;
  /**
   * Ticks without observation before a track is stale.
   */
  stale_after_ticks: number;
  /**
   * Scene time per tick, milliseconds.
   */
  tick_ms: number;
}
/**
 * A site's identity, anchor, and scene bounds (docs/coordinates.md).
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SiteDto".
 */
export interface SiteDto {
  anchor: GeodeticAnchorDto;
  bounds: SceneBoundsDto;
  /**
   * Display name, at most 128 bytes. Untrusted: render as text only.
   */
  name: string;
  /**
   * Lowercase slug, at most 64 bytes.
   */
  site_id: string;
}
/**
 * A WGS84 position. Height is above the ellipsoid, not mean sea level.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GeodeticAnchorDto".
 */
export interface GeodeticAnchorDto {
  /**
   * Metres above the WGS84 ellipsoid.
   */
  ellipsoidal_height_m: number;
  /**
   * Degrees, north positive; sites are limited to ±85°.
   */
  latitude_deg: number;
  /**
   * Degrees, east positive.
   */
  longitude_deg: number;
}
/**
 * Per-axis scene bounds in millimetres: x east, y north, z up.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "SceneBoundsDto".
 */
export interface SceneBoundsDto {
  x: AxisBoundsDto;
  y: AxisBoundsDto;
  z: AxisBoundsDto;
}
/**
 * A closed interval of scene coordinates in integer millimetres.
 *
 * Values are within ±10⁸, so they are exact as JSON numbers in JavaScript.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "AxisBoundsDto".
 */
export interface AxisBoundsDto {
  /**
   * Upper end, inclusive.
   */
  max_mm: number;
  /**
   * Lower end, inclusive.
   */
  min_mm: number;
}
/**
 * A track with its observation history, for the detail panel.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "EntityDetailDto".
 */
export interface EntityDetailDto {
  entity: EntityDto;
  /**
   * Most recent fixes, oldest first (at most 16).
   */
  history: FixDto[];
  /**
   * Latest 16 image-only reports, newest delivery first.
   */
  unresolved: UnresolvedDto[];
}
/**
 * One past fix in a track's history.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "FixDto".
 */
export interface FixDto {
  acquired_tick: U64String;
  /**
   * Detector confidence, basis points.
   */
  confidence_bp: number;
  position: PointMmDto;
  revision: U64String;
  /**
   * Horizontal 1σ uncertainty, millimetres.
   */
  sigma_mm: number;
  source: SourceRefDto;
}
/**
 * Image-only camera evidence.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "UnresolvedDto".
 */
export interface UnresolvedDto {
  acquired_tick: U64String;
  /**
   * Confidence in basis points.
   */
  confidence_bp: number;
  /**
   * Camera-local track number.
   */
  local_track: number;
  received_tick: U64String;
  /**
   * Camera identifier.
   */
  source_id: string;
  /**
   * Camera session.
   */
  source_session: number;
}
/**
 * An edit sent to the gateway that the replica does not show yet.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PendingEditDto".
 */
export interface PendingEditDto {
  id: U64String;
  state: PendingStateDto;
  /**
   * What the edit does. Render as text only.
   */
  summary: string;
}
/**
 * The replica's status (`verimap_domain::ReplicaStatus`) for the UI.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayStatusDto".
 */
export interface GatewayStatusDto {
  /**
   * Milliseconds since the gateway last sent anything. The gateway
   * sends no heartbeats, so this grows on an idle open stream.
   */
  age_ms?: U64String | null;
  behind: U64String;
  /**
   * Edits are accepted now: a token was given and the stream is open.
   */
  can_edit: boolean;
  counters: GatewayCountersDto;
  /**
   * True only when the stream is open and every known event is applied.
   */
  current: boolean;
  /**
   * The most recent transport or decoding error. Render as text only.
   */
  error?: string | null;
  /**
   * The replica's most recent fault. Render as text only.
   */
  fault?: string | null;
  /**
   * Events are missing before buffered ones.
   */
  gap: boolean;
  head: U64String;
  link: GatewayLinkDto;
  /**
   * A checkpoint is being fetched.
   */
  resyncing: boolean;
  /**
   * Milliseconds until the next retry, while waiting.
   */
  retry_in_ms?: U64String | null;
  /**
   * Last applied sequence; absent before the first checkpoint.
   */
  sequence?: U64String | null;
  state: GatewayStateDto;
  /**
   * A token was given, so edits can be sent.
   */
  writer: boolean;
}
/**
 * Counts since the replica started.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayCountersDto".
 */
export interface GatewayCountersDto {
  applied: U64String;
  conflicts: U64String;
  disconnects: U64String;
  duplicates: U64String;
  gaps: U64String;
  resnapshots: U64String;
}
/**
 * What the core returns to the worker after each gateway input.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "GatewayOutboxDto".
 */
export interface GatewayOutboxDto {
  /**
   * Transport steps, in order.
   */
  actions: GatewayActionDto[];
  /**
   * A [`CoreEvent::Gateway`] to post to the UI, when anything changed.
   */
  push?: CoreEvent | null;
}
/**
 * A position the UI picked, in scene-frame metres. The core quantizes it
 * to millimetres and validates it against the site.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PointMDto".
 */
export interface PointMDto {
  /**
   * East, metres.
   */
  x_m: number;
  /**
   * North, metres.
   */
  y_m: number;
  /**
   * Up, metres.
   */
  z_m: number;
}
/**
 * Revision captured when opening the vertex editor.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PathTargetDto".
 */
export interface PathTargetDto {
  base_revision: U64String;
  /**
   * Existing path.
   */
  id: string;
}
/**
 * A picked position and where its height came from.
 *
 * This interface was referenced by `WorkerBridge`'s JSON-Schema
 * via the `definition` "PlacedPointDto".
 */
export interface PlacedPointDto {
  placement: PlacementDto;
  position: PointMDto;
}

/** Protocol version of the Rust core these types were generated from. */
export const PROTOCOL_VERSION: ProtocolVersion = { major: 0, minor: 11 };
