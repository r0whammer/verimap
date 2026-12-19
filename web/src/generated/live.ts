// Generated from schemas/live-sensors-v1.schema.json by web/scripts/gen-types.mjs.
// Do not edit; run `just gen`. Types only: incoming data is validated in Rust.

/**
 * A u64 as a canonical decimal string (no sign or leading zeros). Never convert it to a JavaScript Number unless it is known to be below 2^53.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "U64String".
 */
export type U64String = string;
/**
 * A live ingest answer.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveIngestEventDto".
 */
export type LiveIngestEventDto =
  | {
      /**
       * New valid messages.
       */
      accepted: number;
      /**
       * The anchor, if it was chosen during this batch.
       */
      anchor?: LiveAnchorDto | null;
      /**
       * Exact repeats.
       */
      duplicates: number;
      /**
       * Committed scene events during this batch.
       */
      events: number;
      /**
       * The local-mode georeference, if it was recorded during this batch.
       */
      georeference?: LiveAnchorDto | null;
      /**
       * Inbox state after the batch; present only when the batch was
       * drained from the session's bounded inbox.
       */
      inbox?: LiveInboxDto | null;
      /**
       * Accepted but late samples (also counted in `accepted`).
       */
      late: number;
      /**
       * Newest orientation accepted during this batch.
       */
      orientation?: LiveOrientationDto | null;
      /**
       * Valid fixes whose pose was refused.
       */
      pose_rejects: LivePoseRejectDto[];
      /**
       * Poses admitted during this batch, in order.
       */
      poses: LivePoseDto[];
      /**
       * Messages in this batch that were processed (all of them, unless
       * processing stopped).
       */
      processed: number;
      /**
       * Refused messages.
       */
      rejected: number;
      /**
       * One entry per refused message, in batch order.
       */
      rejects: LiveRejectDto[];
      status: LiveStatusDto;
      /**
       * Why processing stopped early, if it did.
       */
      stopped?: LiveRejectCode | null;
      type: 'batch';
    }
  | {
      /**
       * Cells written by this frame.
       */
      cells: number;
      /**
       * Chunks this frame changed.
       */
      chunks: LiveChunkDto[];
      /**
       * Committed scene events.
       */
      events: number;
      /**
       * The scale fit, when one was attempted and passed.
       */
      fit?: LiveDepthFitDto | null;
      /**
       * Desktop frame counter, when the frame parsed.
       */
      frame?: U64String | null;
      /**
       * Inbox state after the frame; present only when the frame was drained
       * from the session's depth slot.
       */
      inbox?: LiveInboxDto | null;
      /**
       * Back-projected points within range and the site.
       */
      points: number;
      /**
       * Why it was refused, if it was.
       */
      reject?: LiveDepthRejectDto | null;
      status: LiveStatusDto;
      /**
       * Why the session stopped, if it did.
       */
      stopped?: LiveRejectCode | null;
      type: 'depth';
    }
  | {
      code: LiveBatchErrorCode;
      /**
       * Human-readable detail.
       */
      message: string;
      type: 'error';
    };
/**
 * How the live session's anchor was chosen.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveAnchorOriginDto".
 */
export type LiveAnchorOriginDto = 'configured' | 'first_fix' | 'local_nominal';
/**
 * Stable reason for refusing one message or pose.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveRejectCode".
 */
export type LiveRejectCode =
  | 'too_large'
  | 'malformed'
  | 'unsupported_version'
  | 'unknown_kind'
  | 'invalid_u64'
  | 'u64_overflow'
  | 'non_finite'
  | 'out_of_range'
  | 'invalid_text'
  | 'unsupported_clock'
  | 'rotation_not_unit'
  | 'tracking_mismatch'
  | 'unknown_source'
  | 'out_of_order'
  | 'no_hello'
  | 'hello_conflict'
  | 'conflicting_duplicate'
  | 'outside_window'
  | 'before_hello'
  | 'visibility_conflict'
  | 'pose_rejected'
  | 'journal_full'
  | 'scene_refused';
/**
 * Tracking state of a relative pose producer.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveTrackingDto".
 */
export type LiveTrackingDto = 'tracking' | 'limited' | 'lost';
/**
 * Where a pose's position came from.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePoseSourceDto".
 */
export type LivePoseSourceDto = 'gps' | 'assumed_origin' | 'relative_pose';
/**
 * Lifecycle of a live ingest session.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePhaseDto".
 */
export type LivePhaseDto = 'awaiting_hello' | 'awaiting_anchor' | 'anchored';
/**
 * Explicit phone page transitions, independent of transport health.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "PhoneState".
 */
export type PhoneState = 'paused' | 'resumed';
/**
 * Why a depth frame was refused or produced no map change.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveDepthRejectCode".
 */
export type LiveDepthRejectCode =
  | 'too_large'
  | 'malformed'
  | 'unsupported_version'
  | 'out_of_range'
  | 'no_hello'
  | 'before_hello'
  | 'visibility_conflict'
  | 'no_pose'
  | 'no_orientation'
  | 'tracking_lost'
  | 'relative_orientation'
  | 'few_ground_rays'
  | 'fit_failed'
  | 'stopped'
  | 'scene_refused';
/**
 * Why a whole batch was refused.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveBatchErrorCode".
 */
export type LiveBatchErrorCode = 'batch_too_large';
/**
 * One message as it appears on the data channel. The schema documents the
 * contract; parsing goes through [`parse_live_message`], which checks more
 * than the types express.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveMessageDto".
 */
export type LiveMessageDto =
  | {
      /**
       * Clock domain of every `t_us`; must be `phone-perf`.
       */
      clock: string;
      kind: 'hello';
      /**
       * 128-bit stream source identifier, 32 hex digits.
       */
      source: string;
      t_us: U64String;
      /**
       * Browser user agent, at most 200 characters, no control characters.
       */
      ua: string;
      /**
       * Contract major version; must be 1.
       */
      v: number;
      wall_unix_ms: U64String;
    }
  | {
      /**
       * Height above the WGS84 ellipsoid, metres, if reported.
       */
      alt_ellipsoid_m?: number | null;
      fix_unix_ms: U64String;
      /**
       * Horizontal accuracy, metres, > 0.
       */
      h_acc_m: number;
      /**
       * Course over ground, degrees clockwise from true north, in [0, 360).
       */
      heading_deg?: number | null;
      kind: 'gps';
      /**
       * WGS84 latitude, degrees.
       */
      lat_deg: number;
      /**
       * WGS84 longitude, degrees.
       */
      lon_deg: number;
      seq: U64String;
      /**
       * Ground speed, m/s.
       */
      speed_mps?: number | null;
      t_us: U64String;
      /**
       * Contract major version; must be 1.
       */
      v: number;
      /**
       * Vertical accuracy, metres, > 0, if reported.
       */
      v_acc_m?: number | null;
    }
  | {
      /**
       * False when the yaw reference is arbitrary (not true north).
       */
      absolute: boolean;
      kind: 'orientation';
      /**
       * Rotation from the W3C device frame to ENU, `[x, y, z, w]`.
       *
       * @minItems 4
       * @maxItems 4
       */
      quat_xyzw: [number, number, number, number];
      seq: U64String;
      t_us: U64String;
      /**
       * Contract major version; must be 1.
       */
      v: number;
    }
  | {
      /**
       * Acceleration including gravity, m/s².
       *
       * @minItems 3
       * @maxItems 3
       */
      accel_incl_gravity_mps2?: [number, number, number] | null;
      /**
       * Linear acceleration without gravity, m/s².
       *
       * @minItems 3
       * @maxItems 3
       */
      accel_mps2?: [number, number, number] | null;
      /**
       * Angular rate, rad/s.
       *
       * @minItems 3
       * @maxItems 3
       */
      gyro_rps?: [number, number, number] | null;
      /**
       * Sampling interval, milliseconds, in (0, 1000].
       */
      interval_ms: number;
      kind: 'motion';
      seq: U64String;
      t_us: U64String;
      /**
       * Contract major version; must be 1.
       */
      v: number;
    }
  | {
      kind: 'visibility';
      seq: U64String;
      state: PhoneState;
      t_us: U64String;
      /**
       * Contract major version; must be 1.
       */
      v: number;
    }
  | {
      /**
       * Degrees: one of 0, 90, 180 or 270.
       */
      angle_deg: number;
      kind: 'screen';
      seq: U64String;
      t_us: U64String;
      /**
       * Contract major version; must be 1.
       */
      v: number;
    }
  | {
      kind: 'relative_pose';
      /**
       * Device position in the producer's frame, metres (x, y
       * horizontal, z up). Null exactly when `tracking` is `lost`.
       *
       * @minItems 3
       * @maxItems 3
       */
      position_m?: [number, number, number] | null;
      /**
       * `T_local_from_camera` rotation `[x, y, z, w]` (VeriMap camera
       * optical axes). Null exactly when `tracking` is `lost`.
       *
       * @minItems 4
       * @maxItems 4
       */
      quat_xyzw?: [number, number, number, number] | null;
      /**
       * True when the producer re-initialised its frame origin at this
       * sample: it starts a new segment.
       */
      reset: boolean;
      seq: U64String;
      /**
       * Horizontal 1σ, metres, in (0, 100]. Null exactly when `tracking`
       * is `lost`.
       */
      sigma_m?: number | null;
      /**
       * Namespaced producer identifier, `namespace:name`, for example
       * `desktop-vio:frame-tap`.
       */
      source: string;
      t_us: U64String;
      tracking: LiveTrackingDto;
      /**
       * Contract major version; must be 1.
       */
      v: number;
    };

/**
 * Root type for `schemas/live-sensors-v1.schema.json`.
 */
export interface LiveSensorsSchema {
  depth_frame: LiveDepthFrameDto;
  event: LiveIngestEventDto;
  message: LiveMessageDto;
}
/**
 * One pooled relative depth frame (desktop → core).
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveDepthFrameDto".
 */
export interface LiveDepthFrameDto {
  /**
   * Declared camera height above the ground plane, metres (0.3–3).
   */
  camera_height_m: number;
  /**
   * Principal point x, grid pixels from the left edge.
   */
  cx: number;
  /**
   * Principal point y, grid pixels from the top edge.
   */
  cy: number;
  /**
   * True when the field of view was not calibrated and a default was used.
   */
  fov_assumed: boolean;
  frame: U64String;
  /**
   * Focal length along x, grid pixels.
   */
  fx: number;
  /**
   * Focal length along y, grid pixels.
   */
  fy: number;
  /**
   * Grid height, pixels (8–64).
   */
  height: number;
  /**
   * Row-major relative inverse depth, `width × height` values; larger is
   * nearer. Not metres.
   */
  inverse_depth: number[];
  t_uncertainty_us: U64String;
  t_us: U64String;
  /**
   * Contract major version; must be 1.
   */
  v: number;
  /**
   * Grid width, pixels (8–64).
   */
  width: number;
}
/**
 * The immutable WGS84 anchor of the live scene frame.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveAnchorDto".
 */
export interface LiveAnchorDto {
  /**
   * Height above the WGS84 ellipsoid, metres (not mean sea level).
   */
  ellipsoidal_height_m: number;
  /**
   * Sequence of the anchoring fix (first-fix policy only).
   */
  fix_seq?: U64String | null;
  /**
   * `phone-perf` microseconds of the anchoring fix (first-fix only).
   */
  fix_t_us?: U64String | null;
  /**
   * Horizontal 95 % accuracy of the anchoring fix, metres.
   */
  h_acc_m?: number | null;
  /**
   * Latitude, degrees north.
   */
  latitude_deg: number;
  /**
   * Longitude, degrees east.
   */
  longitude_deg: number;
  origin: LiveAnchorOriginDto;
  /**
   * Vertical 95 % accuracy of the anchoring fix, metres.
   */
  v_acc_m?: number | null;
}
/**
 * The session's bounded inbox between the data channel and processing
 * (docs/live-ingest.md#bounded-inbox). Every message offered is counted
 * exactly once: still queued, drained into a batch, or in one of the shed
 * and refused counters.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveInboxDto".
 */
export interface LiveInboxDto {
  backlog_us: U64String;
  /**
   * Most messages the inbox holds.
   */
  capacity: number;
  coalesced_orientation: U64String;
  depth_drained: U64String;
  depth_offered: U64String;
  /**
   * Whether a depth frame is waiting in the slot. It waits while sensor
   * messages are queued, so depth never delays a sensor batch.
   */
  depth_pending: boolean;
  depth_superseded: U64String;
  drained: U64String;
  offered: U64String;
  oversized: U64String;
  /**
   * Most messages ever waiting at once.
   */
  peak: number;
  /**
   * Messages waiting now.
   */
  queued: number;
  refused: U64String;
  shed_invalid: U64String;
  shed_motion: U64String;
}
/**
 * Device attitude, as the camera sees it.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveOrientationDto".
 */
export interface LiveOrientationDto {
  /**
   * False when yaw is arbitrary: do not read a heading from it.
   */
  absolute: boolean;
  /**
   * `T_enu_from_camera` rotation `[x, y, z, w]`, image axes right,
   * down, forward (device→camera transform version in the status).
   *
   * @minItems 4
   * @maxItems 4
   */
  camera_xyzw: [number, number, number, number];
  /**
   * Screen angle the camera transform used: the newest `screen` sample,
   * or 0 (portrait) when none has been received.
   */
  screen_angle_deg: number;
  /**
   * Whether `screen_angle_deg` was reported (false: assumed portrait).
   */
  screen_reported: boolean;
  seq: U64String;
  t_us: U64String;
}
/**
 * A valid GPS fix whose pose was not admitted to the scene.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePoseRejectDto".
 */
export interface LivePoseRejectDto {
  code: LiveRejectCode;
  /**
   * Field reported by normalization.
   */
  field?: string | null;
  /**
   * For a relative pose: its producer (`seq` is then the producer's).
   */
  relative_source?: string | null;
  seq: U64String;
}
/**
 * A platform pose admitted by scene normalization.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePoseDto".
 */
export interface LivePoseDto {
  /**
   * Nearest orientation within the pairing window, if any.
   */
  orientation?: LiveOrientationDto | null;
  position: PointMmDto;
  /**
   * For a relative pose: its segment, tracking state and rotation.
   */
  relative?: LivePoseRelativeDto | null;
  seq: U64String;
  /**
   * Horizontal 1σ, millimetres.
   */
  sigma_mm: number;
  source: LivePoseSourceDto;
  t_us: U64String;
  tick: U64String;
  /**
   * Vertical 1σ, millimetres, if the fix reported a vertical accuracy.
   */
  vertical_sigma_mm?: number | null;
}
/**
 * A scene position in integer millimetres (ENU from the anchor). Values
 * are within ±10⁸, so they are exact as JSON numbers.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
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
 * What a relative pose adds to a [`LivePoseDto`].
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePoseRelativeDto".
 */
export interface LivePoseRelativeDto {
  /**
   * `T_local_from_camera` as received, normalized, `[x, y, z, w]`. The
   * producer's yaw reference is arbitrary.
   *
   * @minItems 4
   * @maxItems 4
   */
  quat_xyzw: [number, number, number, number];
  /**
   * True for the first pose of a segment, which is placed at the last
   * admitted position (assumed: no motion since then).
   */
  rebased: boolean;
  /**
   * Segment number, from 1; a reset starts the next one.
   */
  segment: number;
  tracking: LiveTrackingDto;
}
/**
 * One refused message in a batch.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveRejectDto".
 */
export interface LiveRejectDto {
  code: LiveRejectCode;
  /**
   * Offending field, when known.
   */
  field?: string | null;
  /**
   * Zero-based position in the submitted batch.
   */
  index: number;
}
/**
 * Live session state after a batch.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveStatusDto".
 */
export interface LiveStatusDto {
  /**
   * The anchor, once chosen.
   */
  anchor?: LiveAnchorDto | null;
  /**
   * Device→camera transform version applied to orientations.
   */
  camera_transform_version: number;
  counts: LiveCountsDto;
  /**
   * Local mode only: the first GPS fix that met the georeference
   * threshold (`origin: first_fix`). Recorded for reference; it never
   * moves local poses.
   */
  georeference?: LiveAnchorDto | null;
  journal_events: U64String;
  /**
   * Motion rate over the retained samples, Hz, when two or more exist.
   */
  motion_rate_hz?: number | null;
  phase: LivePhaseDto;
  phone: LivePhoneStatusDto;
  /**
   * The relative pose producer, once one has been accepted.
   */
  relative?: LiveRelativeStatusDto | null;
  /**
   * Bound source, once hello arrived.
   */
  source?: string | null;
  /**
   * Canonical scene state hash, 16 hex digits, once anchored.
   */
  state_hash?: string | null;
  tick: U64String;
}
/**
 * Counters since the live session started. Every processed message
 * (accepted, duplicate or rejected) is counted once in `received`.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveCountsDto".
 */
export interface LiveCountsDto {
  accepted: U64String;
  depth_accepted: U64String;
  depth_frames: U64String;
  depth_rejected: U64String;
  duplicates: U64String;
  gps: U64String;
  late: U64String;
  motion: U64String;
  orientation: U64String;
  pose_rejected: U64String;
  poses: U64String;
  received: U64String;
  rejected: U64String;
  screen: U64String;
  unresolved: U64String;
  visibility: U64String;
}
/**
 * Timing state that follows the same phone across map frame changes.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LivePhoneStatusDto".
 */
export interface LivePhoneStatusDto {
  /**
   * Value of `newest_fix_ms` at the latest pause.
   */
  fix_fence_ms?: U64String | null;
  /**
   * Largest accepted geolocation fix timestamp in milliseconds.
   */
  newest_fix_ms?: U64String | null;
  /**
   * Absent until the first accepted pause.
   */
  visibility?: LiveVisibilityDto | null;
}
/**
 * Most recent accepted visibility boundary on the phone clock.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveVisibilityDto".
 */
export interface LiveVisibilityDto {
  /**
   * At resume, elapsed phone microseconds since the matching pause.
   */
  gap_us?: U64String | null;
  seq: U64String;
  state: PhoneState;
  t_us: U64String;
}
/**
 * The bound relative pose producer's state.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveRelativeStatusDto".
 */
export interface LiveRelativeStatusDto {
  lost: U64String;
  poses: U64String;
  resets: U64String;
  samples: U64String;
  /**
   * Current segment, from 1.
   */
  segment: number;
  seq: U64String;
  /**
   * Namespaced producer identifier.
   */
  source: string;
  t_us: U64String;
  tracking: LiveTrackingDto;
  unplaced: U64String;
}
/**
 * A chunk changed by a depth frame, with all of its known cells.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveChunkDto".
 */
export interface LiveChunkDto {
  /**
   * Known cells (unknown cells are omitted).
   */
  cells: LiveCellDto[];
  /**
   * Chunk column.
   */
  ix: number;
  /**
   * Chunk row.
   */
  iy: number;
  /**
   * West edge, scene millimetres.
   */
  origin_x_mm: number;
  /**
   * South edge, scene millimetres.
   */
  origin_y_mm: number;
}
/**
 * One observed cell of a changed chunk.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveCellDto".
 */
export interface LiveCellDto {
  /**
   * Surface height, scene millimetres (relative to the anchor height).
   */
  height_mm: number;
  /**
   * Row-major index, `north × 32 + east`.
   */
  index: number;
  /**
   * Occupancy, basis points; 0 is observed empty.
   */
  occupancy_bp: number;
}
/**
 * The ground-plane scale fit: `inverse_depth ≈ scale / Z + shift`.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveDepthFitDto".
 */
export interface LiveDepthFitDto {
  /**
   * Camera height used, metres.
   */
  camera_height_m: number;
  /**
   * Whether the field of view was assumed rather than calibrated.
   */
  fov_assumed: boolean;
  /**
   * Rays that hit the ground plane within range.
   */
  ground_rays: number;
  /**
   * Rays kept by the trimmed fit.
   */
  inliers: number;
  /**
   * RMS divided by the kept rays' inverse-depth spread; at most 0.15.
   */
  relative_rms: number;
  /**
   * Root-mean-square residual of the kept rays, relative units.
   */
  rms: number;
  /**
   * Scale `s` (relative units × metres).
   */
  scale: number;
  /**
   * Shift `t` (relative units).
   */
  shift: number;
}
/**
 * A refused depth frame.
 *
 * This interface was referenced by `LiveSensorsSchema`'s JSON-Schema
 * via the `definition` "LiveDepthRejectDto".
 */
export interface LiveDepthRejectDto {
  code: LiveDepthRejectCode;
  /**
   * Offending field, when known.
   */
  field?: string | null;
}

/** Live sensor contract major version these types were generated from. */
export const LIVE_CONTRACT_VERSION = 1;
