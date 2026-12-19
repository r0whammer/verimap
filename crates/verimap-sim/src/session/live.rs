//! Live phone sensor ingest, contract v1. See docs/live-ingest.md and
//! ADR 0003.
//!
//! One [`LiveSession`] serves one data channel and one stream source. It
//! validates each message ([`parse_live_message`]), sequences it per source,
//! anchors the scene frame, and turns the newest GPS fix into a platform
//! pose that goes through the shared [`Normalizer`] exactly like simulated
//! and replayed poses. In local (indoor) mode no GPS is needed: the frame
//! starts where the phone is, and a fix only records an optional
//! georeference. Orientation is paired with poses; motion is
//! validated, counted and retained but never integrated.
//!
//! The live scene clock is the bound source's `phone-perf` clock:
//! `tick = (t_us − hello.t_us) div 100 000`. No other clock is compared
//! with it, and a second source needs a new session.

use std::collections::{BTreeMap, VecDeque};

use verimap_domain::{
    AcceptedObservation, Authority, Command, CommandError, DomainError, GeodeticAnchor, Normalizer,
    ObservationEnvelope, ObservationError, ObservationPayload, SCENE_FRAME_ID, SceneBounds,
    SiteFrame, SiteId, SourceId, SourceRegistration, TICK_MS, metres_to_mm,
};
use verimap_geometry::{EnuFrame, Quaternion, Wgs84Position};
use verimap_protocol::U64String;
use verimap_protocol::live::{
    GpsSample, LiveAnchorDto, LiveAnchorOriginDto, LiveBatchDto, LiveBatchErrorCode, LiveCountsDto,
    LiveHello, LiveIngestEventDto, LiveMessage, LiveOrientationDto, LivePhaseDto,
    LivePhoneStatusDto, LivePoseDto, LivePoseRejectDto, LivePoseRelativeDto, LivePoseSourceDto,
    LiveRejectCode, LiveRejectDto, LiveRelativeStatusDto, LiveSample, LiveStatusDto,
    LiveVisibilityDto, OrientationSample, PhoneState, RelativePoseSample, parse_live_message,
};
use verimap_protocol::scene::PointMmDto;

use crate::SCENE_CLOCK_DOMAIN;

mod depth;
pub use depth::{
    DEPTH_MAX_RANGE_M, DEPTH_MIN_RANGE_M, DEPTH_POSE_MAX_AGE_US, DEPTH_SOURCE, ELEVATED_M,
    MAX_RELATIVE_RMS, MIN_GROUND_RAYS,
};
mod inbox;
mod walk;

pub use inbox::INBOX_CAPACITY;
use inbox::Inbox;
pub use walk::{WALK_MAX_BYTES, WALK_TRAIL_LIMIT, Walk, WalkError, import_walk};

/// Most messages one batch may carry; a larger batch is refused whole.
pub const MAX_BATCH: usize = 256;
/// Default first-fix anchor threshold: horizontal 95 % accuracy, metres.
pub const ANCHOR_MAX_H_ACC_M: f64 = 20.0;
/// A sample more than this many sequences below the highest accepted one
/// is refused, because duplicates can no longer be detected.
pub const SEQ_WINDOW: u64 = 4096;
/// An orientation pairs with a fix when their `t_us` differ by at most this.
pub const ORIENTATION_PAIR_US: u64 = 250_000;
/// Version of the assumed device→camera transform (ADR 0003): 2 adds the
/// screen rotation.
pub const CAMERA_TRANSFORM_VERSION: u32 = 2;
/// Live scene half-extent east and north of the anchor, millimetres (1 km).
pub const LIVE_HALF_EXTENT_MM: i64 = 1_000_000;
/// Live scene vertical bounds relative to the anchor height, millimetres.
pub const LIVE_Z_BOUNDS_MM: (i64, i64) = (-200_000, 300_000);
/// Site identifier of every live session's scene frame.
pub const LIVE_SITE_ID: &str = "live-phone";
/// Source identifier of live platform poses in the normalizer.
pub const LIVE_POSE_SOURCE: &str = "phone-live-pose";
/// Normalizer source of relative (VIO) poses, which have their own
/// sequence space.
pub const LIVE_RELATIVE_POSE_SOURCE: &str = "phone-live-relative-pose";
/// Retained samples per kind, including late ones.
pub const HISTORY_LIMIT: usize = 512;
/// Retained admitted poses.
pub const POSE_LOG_LIMIT: usize = 128;
/// Assumed horizontal 1σ of the local-mode origin pose, metres. Nothing
/// measures it; it stands for "the phone is roughly where it started".
pub const ASSUMED_ORIGIN_SIGMA_M: f64 = 0.5;

/// Ratio of a circular bivariate normal's 95 % radius to its per-axis σ:
/// `sqrt(−2 ln 0.05)`. Browsers report 95 % horizontal accuracy.
const H95_PER_SIGMA: f64 = 2.447_746_830_680_816;
/// Ratio of a one-dimensional normal's 95 % half-width to σ.
const V95_PER_SIGMA: f64 = 1.959_963_984_540_054;
const TICK_US: u64 = TICK_MS * 1000;
const EPOCH: u32 = 1;

/// `R_device_from_camera` for the rear camera in portrait (screen angle 0):
/// a half turn about device x. Image right = device x, image down =
/// −device y, optical axis = −device z. Zero lever arm.
pub const DEVICE_FROM_CAMERA_XYZW: [f64; 4] = [1.0, 0.0, 0.0, 0.0];

/// `R_device_from_camera` for the rear camera, version 2, with the browser
/// rotating frames to keep the image upright on screen. When the screen
/// content is rotated by `angle_deg` (W3C `screen.orientation.angle`), the
/// image axes turn by `−angle_deg` about device z relative to portrait:
/// `R = Rz(−θ) · Rx(π)`, which is `[cos(θ/2), −sin(θ/2), 0, 0]`. At 90°
/// image right = −device y and image down = −device x. Zero lever arm.
pub fn device_from_camera_xyzw(angle_deg: u16) -> [f64; 4] {
    let half = f64::from(angle_deg).to_radians() / 2.0;
    [half.cos(), -half.sin(), 0.0, 0.0]
}

/// How the live scene frame gets its immutable WGS84 anchor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum AnchorPolicy {
    /// Use this anchor from the start.
    Configured(GeodeticAnchor),
    /// Use the first newest GPS fix that reports an ellipsoidal altitude,
    /// has horizontal 95 % accuracy at most `max_h_acc_m`, and is a valid
    /// site anchor (|latitude| ≤ 85°). Until then positions are unresolved.
    FirstFix {
        /// Accuracy threshold, metres.
        max_h_acc_m: f64,
    },
    /// Local (indoor) frame: no GPS needed. The scene is created at once
    /// with a nominal anchor ([`LiveAnchorOriginDto::LocalNominal`]); the
    /// origin is where the phone started. The first sample after the hello
    /// places one pose there ([`LivePoseSourceDto::AssumedOrigin`]). A GPS
    /// fix with an ellipsoidal altitude and horizontal 95 % accuracy at
    /// most `georef_max_h_acc_m` is recorded as the georeference and never
    /// moves poses.
    Local {
        /// Georeference accuracy threshold, metres.
        georef_max_h_acc_m: f64,
    },
}

impl AnchorPolicy {
    /// Local mode with the default georeference threshold.
    pub fn local() -> Self {
        Self::Local {
            georef_max_h_acc_m: ANCHOR_MAX_H_ACC_M,
        }
    }
}

impl Default for AnchorPolicy {
    fn default() -> Self {
        Self::FirstFix {
            max_h_acc_m: ANCHOR_MAX_H_ACC_M,
        }
    }
}

/// A sample kept in history.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retained {
    /// Message sequence.
    pub seq: u64,
    /// `phone-perf` microseconds.
    pub t_us: u64,
    /// Older than the newest sample of its kind when it arrived.
    pub late: bool,
    /// The payload.
    pub sample: LiveSample,
}

#[derive(Debug, Clone)]
struct Anchored {
    dto: LiveAnchorDto,
    enu: EnuFrame,
    normalizer: Normalizer,
    authority: Authority,
}

#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    received: u64,
    accepted: u64,
    duplicates: u64,
    rejected: u64,
    late: u64,
    gps: u64,
    orientation: u64,
    motion: u64,
    screen: u64,
    visibility: u64,
    poses: u64,
    unresolved: u64,
    pose_rejected: u64,
    depth_frames: u64,
    depth_accepted: u64,
    depth_rejected: u64,
}

/// Why processing stopped inside a batch.
struct Stop(LiveRejectCode);

/// The bound relative pose producer (docs/live-ingest.md#relative-pose).
#[derive(Debug, Clone)]
struct Relative {
    /// Newest accepted sample, for duplicate detection and ordering.
    last: RelativePoseSample,
    segment: u32,
    /// Scene position minus producer position for the current segment;
    /// `None` until the segment's first pose places it.
    offset_m: Option<[f64; 3]>,
    samples: u64,
    lost: u64,
    resets: u64,
    poses: u64,
    unplaced: u64,
    /// Tracking intervals, oldest first, bounded: each starts at hello or
    /// at a sample that changed between lost and tracking.
    history: VecDeque<Interval>,
}

/// A stretch of time in which the producer was continuously tracking
/// (`tracking` or `limited`) or continuously lost.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Interval {
    start_us: u64,
    lost: bool,
}

/// Where a capture time falls in the relative tracking history.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrackingSpan {
    /// Tracking from `start_us` up to, excluding, `end_us` (open if `None`).
    Tracking { start_us: u64, end_us: Option<u64> },
    /// The producer reported tracking lost at that time.
    Lost,
    /// The time is older than every retained interval.
    Expired,
}

impl Relative {
    fn dto(&self) -> LiveRelativeStatusDto {
        LiveRelativeStatusDto {
            source: self.last.source.clone(),
            tracking: self.last.tracking,
            seq: self.last.seq.into(),
            t_us: self.last.t_us.into(),
            segment: self.segment,
            samples: self.samples.into(),
            lost: self.lost.into(),
            resets: self.resets.into(),
            poses: self.poses.into(),
            unplaced: self.unplaced.into(),
        }
    }

    /// The tracking interval containing `t_us`.
    pub(crate) fn span_at(&self, t_us: u64) -> TrackingSpan {
        let Some(i) = self.history.iter().rposition(|i| i.start_us <= t_us) else {
            return TrackingSpan::Expired;
        };
        match self.history.get(i) {
            Some(Interval {
                lost: false,
                start_us,
            }) => TrackingSpan::Tracking {
                start_us: *start_us,
                end_us: self.history.get(i + 1).map(|next| next.start_us),
            },
            _ => TrackingSpan::Lost,
        }
    }

    /// Records the sample at `t_us`; only a change between lost and
    /// tracking starts a new interval, so repeated reports keep its start.
    fn record(&mut self, t_us: u64, lost: bool) {
        if self.history.back().is_some_and(|i| i.lost == lost) {
            return;
        }
        if self.history.len() == HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(Interval {
            start_us: t_us,
            lost,
        });
    }
}

/// One live phone stream feeding its own single-writer scene.
#[derive(Debug, Clone)]
pub struct LiveSession {
    policy: AnchorPolicy,
    journal_limit: usize,
    hello: Option<LiveHello>,
    anchored: Option<Anchored>,
    georeference: Option<LiveAnchorDto>,
    /// Local mode: whether the origin pose has been placed.
    origin_placed: bool,
    /// Accepted samples by sequence, within [`SEQ_WINDOW`] of the highest.
    recent: BTreeMap<u64, (u64, LiveSample)>,
    newest_gps_us: Option<u64>,
    newest_motion_us: Option<u64>,
    newest_orientation: Option<(u64, u64, OrientationSample)>,
    /// Newest in-order screen angle and its `t_us`.
    newest_screen: Option<(u64, u16)>,
    gps: VecDeque<Retained>,
    orientation: VecDeque<Retained>,
    motion: VecDeque<Retained>,
    screen: VecDeque<Retained>,
    /// Accepted boundaries survive a change of map frame on this channel.
    phone: LivePhoneStatusDto,
    poses: VecDeque<LivePoseDto>,
    /// The relative pose producer, once one has been accepted.
    relative: Option<Relative>,
    /// Admitted pose positions for a walk export, and how many fell off.
    trail: VecDeque<(u64, PointMmDto)>,
    trail_dropped: u64,
    /// Depth evidence per 1 m cell, fused across frames.
    depth_evidence: BTreeMap<(i64, i64), depth::Evidence>,
    counts: Counts,
    stopped: Option<LiveRejectCode>,
    inbox: Inbox,
}

impl LiveSession {
    /// A session with `policy` and the default journal bound.
    pub fn new(policy: AnchorPolicy) -> Result<Self, DomainError> {
        Self::with_journal_limit(policy, Authority::DEFAULT_JOURNAL_LIMIT)
    }

    /// A session with an explicit journal bound, in events. A configured
    /// anchor is validated and the scene created immediately.
    pub fn with_journal_limit(
        policy: AnchorPolicy,
        journal_limit: usize,
    ) -> Result<Self, DomainError> {
        let anchored = match policy {
            AnchorPolicy::Configured(anchor) => Some(anchor_scene(
                LiveAnchorDto {
                    longitude_deg: anchor.longitude_deg(),
                    latitude_deg: anchor.latitude_deg(),
                    ellipsoidal_height_m: anchor.ellipsoidal_height_m(),
                    origin: LiveAnchorOriginDto::Configured,
                    fix_seq: None,
                    fix_t_us: None,
                    h_acc_m: None,
                    v_acc_m: None,
                },
                journal_limit,
            )?),
            AnchorPolicy::FirstFix { max_h_acc_m } => {
                if !(max_h_acc_m.is_finite() && max_h_acc_m > 0.0) {
                    return Err(DomainError::OutOfRange {
                        field: "anchor.max_h_acc_m",
                    });
                }
                None
            }
            AnchorPolicy::Local { georef_max_h_acc_m } => {
                if !(georef_max_h_acc_m.is_finite() && georef_max_h_acc_m > 0.0) {
                    return Err(DomainError::OutOfRange {
                        field: "anchor.georef_max_h_acc_m",
                    });
                }
                Some(anchor_scene(
                    LiveAnchorDto {
                        longitude_deg: 0.0,
                        latitude_deg: 0.0,
                        ellipsoidal_height_m: 0.0,
                        origin: LiveAnchorOriginDto::LocalNominal,
                        fix_seq: None,
                        fix_t_us: None,
                        h_acc_m: None,
                        v_acc_m: None,
                    },
                    journal_limit,
                )?)
            }
        };
        Ok(Self {
            policy,
            journal_limit,
            hello: None,
            anchored,
            georeference: None,
            origin_placed: false,
            recent: BTreeMap::new(),
            newest_gps_us: None,
            newest_motion_us: None,
            newest_orientation: None,
            newest_screen: None,
            gps: VecDeque::new(),
            orientation: VecDeque::new(),
            motion: VecDeque::new(),
            screen: VecDeque::new(),
            phone: LivePhoneStatusDto::default(),
            poses: VecDeque::new(),
            relative: None,
            trail: VecDeque::new(),
            trail_dropped: 0,
            depth_evidence: BTreeMap::new(),
            counts: Counts::default(),
            stopped: None,
            inbox: Inbox::default(),
        })
    }

    /// Carry only the phone clocks into a fresh map before replaying its hello.
    /// Refuse inconsistent saved inputs or attempts to change an active session.
    pub fn restore_phone(&mut self, phone: LivePhoneStatusDto) -> bool {
        let valid = match phone.visibility {
            None => phone.fix_fence_ms.is_none(),
            Some(v) if v.state == PhoneState::Paused => {
                v.gap_us.is_none() && phone.fix_fence_ms == phone.newest_fix_ms
            }
            Some(v) => {
                v.gap_us.is_some_and(|gap| gap <= v.t_us)
                    && phone.fix_fence_ms <= phone.newest_fix_ms
            }
        };
        if !valid || self.hello.is_some() || self.has_pending() {
            return false;
        }
        self.phone = phone;
        true
    }

    /// The live scene's authority, once anchored.
    pub fn authority(&self) -> Option<&Authority> {
        self.anchored.as_ref().map(|a| &a.authority)
    }

    /// Admitted poses still retained, oldest first.
    pub fn poses(&self) -> impl ExactSizeIterator<Item = &LivePoseDto> {
        self.poses.iter()
    }

    /// Retained samples of one kind (`gps`, `orientation`, `motion` or
    /// `screen`) in
    /// arrival order, late ones included.
    pub fn history(&self, kind: &str) -> impl Iterator<Item = &Retained> {
        let deque = match kind {
            "gps" => Some(&self.gps),
            "orientation" => Some(&self.orientation),
            "motion" => Some(&self.motion),
            "screen" => Some(&self.screen),
            _ => None,
        };
        deque.into_iter().flatten()
    }

    /// Processes a batch in order. A batch over [`MAX_BATCH`] is refused
    /// before any message is looked at. A full journal stops processing;
    /// later batches are refused with the same code, since the session can
    /// no longer advance its clock.
    pub fn push_batch<S: AsRef<str>>(&mut self, messages: &[S]) -> LiveIngestEventDto {
        if messages.len() > MAX_BATCH {
            return LiveIngestEventDto::Error {
                code: LiveBatchErrorCode::BatchTooLarge,
                message: format!("{} messages; at most {MAX_BATCH} per batch", messages.len()),
            };
        }
        LiveIngestEventDto::Batch(Box::new(self.process(messages)))
    }

    /// Processes at most [`MAX_BATCH`] messages (the caller checks) in order.
    fn process<S: AsRef<str>>(&mut self, messages: &[S]) -> LiveBatchDto {
        let events_before = self.journal_len();
        let mut batch = LiveBatchDto {
            processed: 0,
            accepted: 0,
            duplicates: 0,
            late: 0,
            rejected: 0,
            rejects: Vec::new(),
            anchor: None,
            georeference: None,
            poses: Vec::new(),
            pose_rejects: Vec::new(),
            orientation: None,
            events: 0,
            stopped: self.stopped,
            status: self.status(),
            inbox: None,
        };
        if self.stopped.is_none() {
            for (index, text) in (0u32..).zip(messages) {
                batch.processed += 1;
                if let Err(Stop(code)) = self.message(index, text.as_ref(), &mut batch) {
                    self.stopped = Some(code);
                    batch.stopped = Some(code);
                    break;
                }
            }
        }
        batch.events =
            u32::try_from(self.journal_len().saturating_sub(events_before)).unwrap_or(u32::MAX);
        batch.status = self.status();
        batch
    }

    fn journal_len(&self) -> usize {
        self.authority().map_or(0, |a| a.journal().len())
    }

    fn reject(
        &mut self,
        batch: &mut LiveBatchDto,
        index: u32,
        code: LiveRejectCode,
        field: Option<&str>,
    ) {
        self.counts.rejected += 1;
        batch.rejected += 1;
        batch.rejects.push(LiveRejectDto {
            index,
            code,
            field: field.map(str::to_owned),
        });
    }

    fn message(&mut self, index: u32, text: &str, batch: &mut LiveBatchDto) -> Result<(), Stop> {
        self.counts.received += 1;
        match parse_live_message(text) {
            Err(e) => self.reject(batch, index, e.code(), e.field()),
            Ok(LiveMessage::Hello(hello)) => match &self.hello {
                None => {
                    self.hello = Some(hello);
                    self.accept(batch);
                }
                Some(bound) if *bound == hello => self.duplicate(batch),
                Some(_) => self.reject(batch, index, LiveRejectCode::HelloConflict, Some("source")),
            },
            Ok(LiveMessage::Sample { seq, t_us, sample }) => {
                return self.sample(index, seq, t_us, sample, batch);
            }
            Ok(LiveMessage::RelativePose(r)) => return self.relative_pose(index, r, batch),
        }
        Ok(())
    }

    fn accept(&mut self, batch: &mut LiveBatchDto) {
        self.counts.accepted += 1;
        batch.accepted += 1;
    }

    fn duplicate(&mut self, batch: &mut LiveBatchDto) {
        self.counts.duplicates += 1;
        batch.duplicates += 1;
    }

    fn sample(
        &mut self,
        index: u32,
        seq: u64,
        t_us: u64,
        sample: LiveSample,
        batch: &mut LiveBatchDto,
    ) -> Result<(), Stop> {
        let Some(hello_us) = self.hello.as_ref().map(|h| h.t_us) else {
            self.reject(batch, index, LiveRejectCode::NoHello, None);
            return Ok(());
        };
        if let Some(seen) = self.recent.get(&seq) {
            if *seen == (t_us, sample) {
                self.duplicate(batch);
            } else {
                self.reject(
                    batch,
                    index,
                    LiveRejectCode::ConflictingDuplicate,
                    Some("seq"),
                );
            }
            return Ok(());
        }
        let highest = self.recent.last_key_value().map(|(k, _)| *k);
        if highest.is_some_and(|h| seq < h.saturating_sub(SEQ_WINDOW)) {
            self.reject(batch, index, LiveRejectCode::OutsideWindow, Some("seq"));
            return Ok(());
        }
        let Some(since_hello) = t_us.checked_sub(hello_us) else {
            self.reject(batch, index, LiveRejectCode::BeforeHello, Some("t_us"));
            return Ok(());
        };
        // A visibility boundary must follow every accepted sequence. A late
        // sample must belong to the current visible interval on both axes.
        let paused = self
            .phone
            .visibility
            .is_some_and(|v| v.state == PhoneState::Paused);
        let invalid = match sample {
            LiveSample::Visibility(state) => {
                (state == PhoneState::Paused) == paused || highest.is_some_and(|h| seq <= h)
            }
            // Compare only timestamps from the geolocation provider.
            LiveSample::Gps(g) => {
                paused
                    || self
                        .phone
                        .fix_fence_ms
                        .is_some_and(|f| g.fix_unix_ms <= f.0)
            }
            _ => paused,
        };
        // Transitions may share a timestamp. A measurement stamped at the
        // boundary itself is refused, as depth is: it could predate it.
        let transition = matches!(sample, LiveSample::Visibility(_));
        if invalid
            || self.phone.visibility.is_some_and(|v| {
                seq <= v.seq.0 || t_us < v.t_us.0 || (t_us == v.t_us.0 && !transition)
            })
        {
            self.reject(batch, index, LiveRejectCode::VisibilityConflict, None);
            return Ok(());
        }
        self.recent.insert(seq, (t_us, sample));
        let top = highest.map_or(seq, |h| h.max(seq));
        self.recent = self.recent.split_off(&top.saturating_sub(SEQ_WINDOW));
        self.accept(batch);
        let tick = since_hello / TICK_US;
        if !transition {
            self.place_origin(seq, t_us, tick, batch)?;
        }
        match sample {
            LiveSample::Visibility(state) => {
                if state == PhoneState::Paused {
                    self.phone.fix_fence_ms = self.phone.newest_fix_ms;
                }
                self.retain(seq, t_us, false, sample, batch);
                self.counts.visibility += 1;
                // Keep the scene, path and anchor. Start sensor pairing and
                // rate estimation afresh, even for a sub-250 ms pause.
                self.newest_orientation = None;
                self.newest_screen = None;
                self.newest_motion_us = None;
                self.orientation.clear();
                self.screen.clear();
                self.motion.clear();
                batch.orientation = None;
            }
            LiveSample::Motion(_) => {
                self.counts.motion += 1;
                let late = newer(&mut self.newest_motion_us, t_us);
                self.retain(seq, t_us, late, sample, batch);
            }
            LiveSample::Orientation(o) => {
                self.counts.orientation += 1;
                let late = self
                    .newest_orientation
                    .is_some_and(|(_, newest, _)| t_us <= newest);
                self.retain(seq, t_us, late, sample, batch);
                if !late {
                    self.newest_orientation = Some((seq, t_us, o));
                    batch.orientation = orientation_dto(seq, t_us, o, self.newest_screen);
                    if let Some(anchored) = &mut self.anchored {
                        Self::advance_clock(anchored, tick)?;
                    }
                }
            }
            LiveSample::Screen(sc) => {
                self.counts.screen += 1;
                let late = self.newest_screen.is_some_and(|(newest, _)| t_us <= newest);
                self.retain(seq, t_us, late, sample, batch);
                if !late {
                    self.newest_screen = Some((t_us, sc.angle_deg));
                }
            }
            LiveSample::Gps(g) => {
                self.counts.gps += 1;
                self.phone.newest_fix_ms =
                    self.phone.newest_fix_ms.max(Some(U64String(g.fix_unix_ms)));
                let late = newer(&mut self.newest_gps_us, t_us);
                self.retain(seq, t_us, late, sample, batch);
                if !late {
                    if let AnchorPolicy::Local { georef_max_h_acc_m } = self.policy {
                        self.try_georeference(georef_max_h_acc_m, seq, t_us, &g, batch);
                    } else {
                        self.try_anchor(seq, t_us, &g, batch);
                        self.place(seq, t_us, tick, &g, batch)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// One relative pose sample: ordered per producer, then placed in the
    /// scene frame through the normalizer (local mode only).
    fn relative_pose(
        &mut self,
        index: u32,
        r: RelativePoseSample,
        batch: &mut LiveBatchDto,
    ) -> Result<(), Stop> {
        let Some(hello_us) = self.hello.as_ref().map(|h| h.t_us) else {
            self.reject(batch, index, LiveRejectCode::NoHello, None);
            return Ok(());
        };
        match self.relative.as_ref().map(|s| relative_order(&s.last, &r)) {
            Some(Err(None)) => {
                self.duplicate(batch);
                return Ok(());
            }
            Some(Err(Some((code, field)))) => {
                self.reject(batch, index, code, Some(field));
                return Ok(());
            }
            None | Some(Ok(())) => {}
        }
        let Some(since_hello) = r.t_us.checked_sub(hello_us) else {
            self.reject(batch, index, LiveRejectCode::BeforeHello, Some("t_us"));
            return Ok(());
        };
        // Relative poses measure camera frames on the same `phone-perf`
        // clock. None is captured while the page is hidden, and one stamped
        // at or before the latest boundary could predate the pause.
        if self
            .phone
            .visibility
            .is_some_and(|v| v.state == PhoneState::Paused || r.t_us <= v.t_us.0)
        {
            self.reject(
                batch,
                index,
                LiveRejectCode::VisibilityConflict,
                Some("t_us"),
            );
            return Ok(());
        }
        let tick = since_hello / TICK_US;
        // Stage the producer's next state; nothing changes until the pose,
        // if any, has passed the normalizer.
        let previous = self.relative.as_ref();
        let reset = previous.is_some() && r.reset;
        let segment = previous.map_or(1, |s| s.segment.saturating_add(u32::from(reset)));
        let offset_m = previous.and_then(|s| s.offset_m).filter(|_| !reset);
        let placed = match (r.pose, self.policy, self.anchored.as_mut()) {
            (Some(pose), AnchorPolicy::Local { .. }, Some(anchored)) => {
                // A segment starts at the last admitted position: no motion
                // is assumed between that pose and the producer's new origin.
                let [px, py, pz] = pose.position_m;
                let offset = offset_m.unwrap_or_else(|| {
                    let [lx, ly, lz] = self.poses.back().map_or([0.0; 3], |p| metres(&p.position));
                    [lx - px, ly - py, lz - pz]
                });
                let [ox, oy, oz] = offset;
                let position_m = [ox + px, oy + py, oz + pz];
                let source = LIVE_RELATIVE_POSE_SOURCE;
                match normalize_pose(anchored, source, r.seq, tick, position_m, pose.sigma_m) {
                    Ok(normalized) => Some((pose, offset, normalized)),
                    Err(field) => {
                        self.reject(batch, index, LiveRejectCode::PoseRejected, field);
                        self.pose_refused(r.seq, field, Some(r.source), batch);
                        return Ok(());
                    }
                }
            }
            _ => None,
        };
        if let Some(anchored) = &mut self.anchored {
            Self::advance_clock(anchored, tick)?;
        }
        self.accept(batch);
        let state = self.relative.get_or_insert_with(|| Relative {
            last: r.clone(),
            segment: 1,
            offset_m: None,
            samples: 0,
            lost: 0,
            resets: 0,
            poses: 0,
            unplaced: 0,
            history: VecDeque::from([Interval {
                start_us: hello_us,
                lost: false,
            }]),
        });
        state.last = r.clone();
        state.samples += 1;
        state.resets += u64::from(reset);
        state.segment = segment;
        state.offset_m = offset_m;
        state.record(r.t_us, r.pose.is_none());
        let Some((pose, offset, normalized)) = placed else {
            if r.pose.is_none() {
                state.lost += 1;
            } else {
                state.unplaced += 1;
            }
            return Ok(());
        };
        let rebased = state.offset_m.is_none();
        state.offset_m = Some(offset);
        state.poses += 1;
        // The assumed origin would move the trail back to the start.
        self.origin_placed = true;
        let relative = LivePoseRelativeDto {
            segment,
            tracking: r.tracking,
            rebased,
            quat_xyzw: pose.quat_xyzw,
        };
        self.admit(
            (r.seq, r.t_us, tick),
            PoseKind::Relative(relative, r.source),
            Ok(normalized),
            batch,
        );
        Ok(())
    }

    fn retain(
        &mut self,
        seq: u64,
        t_us: u64,
        late: bool,
        sample: LiveSample,
        batch: &mut LiveBatchDto,
    ) {
        if late {
            self.counts.late += 1;
            batch.late += 1;
        }
        let deque = match sample {
            LiveSample::Gps(_) => &mut self.gps,
            LiveSample::Orientation(_) => &mut self.orientation,
            LiveSample::Motion(_) => &mut self.motion,
            LiveSample::Screen(_) => &mut self.screen,
            LiveSample::Visibility(state) => {
                // A resume always follows an accepted pause at or before t_us.
                let gap_us = self
                    .phone
                    .visibility
                    .filter(|v| v.state == PhoneState::Paused)
                    .map(|v| U64String(t_us - v.t_us.0));
                self.phone.visibility = Some(LiveVisibilityDto {
                    state,
                    seq: U64String(seq),
                    t_us: U64String(t_us),
                    gap_us,
                });
                return;
            }
        };
        if deque.len() == HISTORY_LIMIT {
            deque.pop_front();
        }
        deque.push_back(Retained {
            seq,
            t_us,
            late,
            sample,
        });
    }

    fn advance_clock(anchored: &mut Anchored, tick: u64) -> Result<(), Stop> {
        if tick <= anchored.authority.store().tick() {
            return Ok(());
        }
        match anchored
            .authority
            .submit(Command::AdvanceClock { to_tick: tick })
        {
            Ok(_) => Ok(()),
            Err(error) => Err(Self::clock_error(error)),
        }
    }

    fn clock_error(error: CommandError) -> Stop {
        match error {
            CommandError::JournalFull { .. } => Stop(LiveRejectCode::JournalFull),
            _ => Stop(LiveRejectCode::SceneRefused),
        }
    }

    fn try_anchor(&mut self, seq: u64, t_us: u64, g: &GpsSample, batch: &mut LiveBatchDto) {
        let AnchorPolicy::FirstFix { max_h_acc_m } = self.policy else {
            return;
        };
        if self.anchored.is_some() || g.h_acc_m > max_h_acc_m {
            return;
        }
        let Some(height) = g.alt_ellipsoid_m else {
            return;
        };
        let dto = LiveAnchorDto {
            longitude_deg: g.lon_deg,
            latitude_deg: g.lat_deg,
            ellipsoidal_height_m: height,
            origin: LiveAnchorOriginDto::FirstFix,
            fix_seq: Some(seq.into()),
            fix_t_us: Some(t_us.into()),
            h_acc_m: Some(g.h_acc_m),
            v_acc_m: g.v_acc_m,
        };
        if let Ok(anchored) = anchor_scene(dto.clone(), self.journal_limit) {
            self.anchored = Some(anchored);
            batch.anchor = Some(dto);
        }
    }

    fn try_georeference(
        &mut self,
        georef_max_h_acc_m: f64,
        seq: u64,
        t_us: u64,
        g: &GpsSample,
        batch: &mut LiveBatchDto,
    ) {
        if self.georeference.is_some() || g.h_acc_m > georef_max_h_acc_m {
            return;
        }
        let Some(height) = g.alt_ellipsoid_m else {
            return;
        };
        if GeodeticAnchor::new(g.lon_deg, g.lat_deg, height).is_err() {
            return;
        }
        let dto = LiveAnchorDto {
            longitude_deg: g.lon_deg,
            latitude_deg: g.lat_deg,
            ellipsoidal_height_m: height,
            origin: LiveAnchorOriginDto::FirstFix,
            fix_seq: Some(seq.into()),
            fix_t_us: Some(t_us.into()),
            h_acc_m: Some(g.h_acc_m),
            v_acc_m: g.v_acc_m,
        };
        self.georeference = Some(dto.clone());
        batch.georeference = Some(dto);
    }

    /// Local mode: places the single assumed pose at the origin, once.
    fn place_origin(
        &mut self,
        seq: u64,
        t_us: u64,
        tick: u64,
        batch: &mut LiveBatchDto,
    ) -> Result<(), Stop> {
        // Local mode always has a scene, created with the session.
        let (false, AnchorPolicy::Local { .. }, Some(anchored)) =
            (self.origin_placed, self.policy, self.anchored.as_mut())
        else {
            return Ok(());
        };
        self.origin_placed = true;
        Self::advance_clock(anchored, tick)?;
        let normalized = normalize_pose(
            anchored,
            LIVE_POSE_SOURCE,
            seq,
            tick,
            [0.0; 3],
            ASSUMED_ORIGIN_SIGMA_M,
        );
        self.admit((seq, t_us, tick), PoseKind::Origin, normalized, batch);
        Ok(())
    }

    fn place(
        &mut self,
        seq: u64,
        t_us: u64,
        tick: u64,
        g: &GpsSample,
        batch: &mut LiveBatchDto,
    ) -> Result<(), Stop> {
        let (Some(anchored), Some(height)) = (self.anchored.as_mut(), g.alt_ellipsoid_m) else {
            self.counts.unresolved += 1;
            return Ok(());
        };
        let enu = Wgs84Position::new(g.lon_deg, g.lat_deg, height)
            .and_then(|p| anchored.enu.enu_from_geodetic(p));
        let Ok(position_m) = enu else {
            self.pose_refused(seq, Some("position"), None, batch);
            return Ok(());
        };
        Self::advance_clock(anchored, tick)?;
        let normalized = normalize_pose(
            anchored,
            LIVE_POSE_SOURCE,
            seq,
            tick,
            position_m,
            g.h_acc_m / H95_PER_SIGMA,
        );
        let vertical_sigma_mm = g
            .v_acc_m
            .and_then(|v| metres_to_mm("v_acc_m", v / V95_PER_SIGMA).ok())
            .and_then(|mm| u32::try_from(mm).ok());
        self.admit(
            (seq, t_us, tick),
            PoseKind::Gps(vertical_sigma_mm),
            normalized,
            batch,
        );
        Ok(())
    }

    /// Logs a normalized pose, or records its refusal.
    fn admit(
        &mut self,
        (seq, t_us, tick): (u64, u64, u64),
        kind: PoseKind,
        normalized: Result<(PointMmDto, u32), Option<&'static str>>,
        batch: &mut LiveBatchDto,
    ) {
        let (source, vertical_sigma_mm, relative) = match kind {
            PoseKind::Origin => (LivePoseSourceDto::AssumedOrigin, None, None),
            PoseKind::Gps(vertical) => (LivePoseSourceDto::Gps, vertical, None),
            PoseKind::Relative(dto, producer) => {
                (LivePoseSourceDto::RelativePose, None, Some((dto, producer)))
            }
        };
        let (position, sigma_mm) = match normalized {
            Ok(pose) => pose,
            Err(field) => {
                self.pose_refused(seq, field, relative.map(|(_, p)| p), batch);
                return;
            }
        };
        let orientation = self
            .newest_orientation
            .filter(|(_, at, _)| at.abs_diff(t_us) <= ORIENTATION_PAIR_US)
            .and_then(|(o_seq, at, o)| orientation_dto(o_seq, at, o, self.newest_screen));
        let dto = LivePoseDto {
            seq: seq.into(),
            t_us: t_us.into(),
            tick: tick.into(),
            source,
            position,
            sigma_mm,
            vertical_sigma_mm,
            orientation,
            relative: relative.map(|(dto, _)| dto),
        };
        self.counts.poses += 1;
        self.record_trail(tick, position);
        if self.poses.len() == POSE_LOG_LIMIT {
            self.poses.pop_front();
        }
        self.poses.push_back(dto.clone());
        batch.poses.push(dto);
    }

    fn pose_refused(
        &mut self,
        seq: u64,
        field: Option<&str>,
        relative_source: Option<String>,
        batch: &mut LiveBatchDto,
    ) {
        self.counts.pose_rejected += 1;
        batch.pose_rejects.push(LivePoseRejectDto {
            seq: seq.into(),
            code: LiveRejectCode::PoseRejected,
            field: field.map(str::to_owned),
            relative_source,
        });
    }

    /// Current state, as reported after each batch.
    pub fn status(&self) -> LiveStatusDto {
        let phase = match (&self.hello, &self.anchored) {
            (None, _) => LivePhaseDto::AwaitingHello,
            (Some(_), None) => LivePhaseDto::AwaitingAnchor,
            (Some(_), Some(_)) => LivePhaseDto::Anchored,
        };
        let authority = self.authority();
        let c = self.counts;
        let n = |v: u64| U64String(v);
        LiveStatusDto {
            phase,
            phone: self.phone,
            source: self.hello.as_ref().map(|h| h.source.clone()),
            anchor: self.anchored.as_ref().map(|a| a.dto.clone()),
            georeference: self.georeference.clone(),
            camera_transform_version: CAMERA_TRANSFORM_VERSION,
            tick: n(authority.map_or(0, |a| a.store().tick())),
            journal_events: n(u64::try_from(self.journal_len()).unwrap_or(u64::MAX)),
            state_hash: authority.map(|a| format!("{:016x}", a.store().state_hash())),
            motion_rate_hz: self.motion_rate_hz(),
            counts: LiveCountsDto {
                received: n(c.received),
                accepted: n(c.accepted),
                duplicates: n(c.duplicates),
                rejected: n(c.rejected),
                late: n(c.late),
                gps: n(c.gps),
                orientation: n(c.orientation),
                motion: n(c.motion),
                screen: n(c.screen),
                visibility: n(c.visibility),
                poses: n(c.poses),
                unresolved: n(c.unresolved),
                pose_rejected: n(c.pose_rejected),
                depth_frames: n(c.depth_frames),
                depth_accepted: n(c.depth_accepted),
                depth_rejected: n(c.depth_rejected),
            },
            relative: self.relative.as_ref().map(Relative::dto),
        }
    }

    /// Samples per second over the retained in-order motion samples.
    fn motion_rate_hz(&self) -> Option<f64> {
        let mut times = self.motion.iter().filter(|r| !r.late).map(|r| r.t_us);
        let first = times.next()?;
        let (count, last) = times.fold((1u32, first), |(n, _), t| (n.saturating_add(1), t));
        let span_us = last.checked_sub(first).filter(|s| *s > 0)?;
        #[allow(clippy::cast_precision_loss)]
        let span_s = span_us as f64 / 1e6;
        Some(f64::from(count - 1) / span_s)
    }
}

/// Orders a relative pose after the producer's newest accepted one: `Ok`
/// when it is new, `Err(None)` for an exact repeat, otherwise the refusal.
fn relative_order(
    last: &RelativePoseSample,
    r: &RelativePoseSample,
) -> Result<(), Option<(LiveRejectCode, &'static str)>> {
    if last.source != r.source {
        Err(Some((LiveRejectCode::UnknownSource, "source")))
    } else if r == last {
        Err(None)
    } else if r.seq == last.seq {
        Err(Some((LiveRejectCode::ConflictingDuplicate, "seq")))
    } else if r.seq < last.seq {
        Err(Some((LiveRejectCode::OutOfOrder, "seq")))
    } else if r.t_us <= last.t_us {
        Err(Some((LiveRejectCode::OutOfOrder, "t_us")))
    } else {
        Ok(())
    }
}

/// What kind of pose [`LiveSession::admit`] logs.
enum PoseKind {
    /// The local-mode assumed origin.
    Origin,
    /// A GPS fix, with its vertical 1σ if reported.
    Gps(Option<u32>),
    /// A relative pose and its producer.
    Relative(LivePoseRelativeDto, String),
}

/// A scene point in metres.
#[allow(clippy::cast_precision_loss)]
fn metres(p: &PointMmDto) -> [f64; 3] {
    [p.x_mm, p.y_mm, p.z_mm].map(|mm| mm as f64 / 1000.0)
}

/// Records `t_us` as the newest of its kind unless it is not newer; returns
/// whether the sample is late.
fn newer(newest: &mut Option<u64>, t_us: u64) -> bool {
    if newest.is_some_and(|n| t_us <= n) {
        return true;
    }
    *newest = Some(t_us);
    false
}

/// `T_enu_from_camera = T_enu_from_device · T_device_from_camera`, using
/// the newest screen angle (portrait when none was reported). The angle in
/// force when the orientation is processed is used, not one interpolated
/// to its `t_us`; a rotation briefly mislabels the frames around it.
fn orientation_dto(
    seq: u64,
    t_us: u64,
    o: OrientationSample,
    screen: Option<(u64, u16)>,
) -> Option<LiveOrientationDto> {
    let [x, y, z, w] = o.quat_xyzw;
    let angle = screen.map_or(0, |(_, a)| a);
    let [cx, cy, cz, cw] = device_from_camera_xyzw(angle);
    let device = Quaternion::from_xyzw(x, y, z, w).ok()?;
    let camera = Quaternion::from_xyzw(cx, cy, cz, cw).ok()?;
    Some(LiveOrientationDto {
        seq: seq.into(),
        t_us: t_us.into(),
        absolute: o.absolute,
        screen_angle_deg: angle,
        screen_reported: screen.is_some(),
        camera_xyzw: (device * camera).xyzw(),
    })
}

/// Passes a scene position through the live normalizer, received at the
/// later of the scene clock and `tick`; the clock itself is unchanged.
/// Returns the admitted position and horizontal
/// 1σ, or the refused field.
fn normalize_pose(
    anchored: &mut Anchored,
    source: &str,
    seq: u64,
    tick: u64,
    position_m: [f64; 3],
    sigma_m: f64,
) -> Result<(PointMmDto, u32), Option<&'static str>> {
    let envelope = ObservationEnvelope {
        source_id: source.into(),
        source_session: 1,
        sequence: seq,
        acquired_tick: tick,
        clock_domain: SCENE_CLOCK_DOMAIN.into(),
        received_tick: anchored.authority.store().tick().max(tick),
        frame_id: SCENE_FRAME_ID.into(),
        transform_version: 1,
        payload: ObservationPayload::Pose {
            position_m,
            sigma_m,
        },
    };
    match anchored.normalizer.normalize(&envelope) {
        Ok(AcceptedObservation::Pose(pose)) => Ok((
            PointMmDto::from(&pose.position),
            pose.uncertainty.sigma_mm(),
        )),
        Err(ObservationError::Invalid(d)) => Err(Some(d.field())),
        _ => Err(None),
    }
}

/// Fixed extent for both newly anchored sessions and imported walks.
fn live_bounds() -> Result<SceneBounds, DomainError> {
    let h = LIVE_HALF_EXTENT_MM;
    SceneBounds::new((-h, h), (-h, h), LIVE_Z_BOUNDS_MM)
}

/// The live site at `anchor`, its ENU frame, normalizer and authority.
fn anchor_scene(dto: LiveAnchorDto, journal_limit: usize) -> Result<Anchored, DomainError> {
    let bounds = live_bounds()?;
    let origin = Wgs84Position::new(
        dto.longitude_deg,
        dto.latitude_deg,
        dto.ellipsoidal_height_m,
    )
    .map_err(|_| DomainError::OutOfRange { field: "anchor" })?;
    let anchor = GeodeticAnchor::new(
        dto.longitude_deg,
        dto.latitude_deg,
        dto.ellipsoidal_height_m,
    )?;
    let id = SiteId::new(LIVE_SITE_ID)?;
    let site = SiteFrame::new(id, "Live phone session", anchor, bounds)?;
    let mut normalizer = Normalizer::new(bounds);
    for source in [LIVE_POSE_SOURCE, LIVE_RELATIVE_POSE_SOURCE] {
        normalizer.register(SourceRegistration {
            id: SourceId::new("source_id", source)?,
            session: 1,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            frame_id: SCENE_FRAME_ID.into(),
            transform_version: 1,
        });
    }
    Ok(Anchored {
        dto,
        enu: EnuFrame::at(origin),
        normalizer,
        authority: Authority::new(site, EPOCH, journal_limit),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::{Value, json};
    use verimap_protocol::live::LiveTrackingDto;

    const SOURCE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
    const T0: u64 = 5_000_000;

    fn hello() -> String {
        json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":T0.to_string(),"ua":"test"})
        .to_string()
    }

    fn gps(seq: u64, t_us: u64, lat: f64, lon: f64, alt: Option<f64>, h_acc: f64) -> String {
        json!({"v":1,"kind":"gps","seq":seq.to_string(),"t_us":t_us.to_string(),
           "fix_unix_ms":(1_765_800_000_000u64 + t_us).to_string(),"lat_deg":lat,"lon_deg":lon,
           "alt_ellipsoid_m":alt,"h_acc_m":h_acc,"v_acc_m":3.92,
           "heading_deg":null,"speed_mps":null})
        .to_string()
    }

    fn site_fix(seq: u64, t_us: u64) -> String {
        gps(seq, t_us, 38.75, -98.35, Some(0.0), 4.0)
    }

    fn orientation(seq: u64, t_us: u64, absolute: bool, q: [f64; 4]) -> String {
        json!({"v":1,"kind":"orientation","seq":seq.to_string(),"t_us":t_us.to_string(),
           "absolute":absolute,"quat_xyzw":q})
        .to_string()
    }

    fn motion(seq: u64, t_us: u64) -> String {
        json!({"v":1,"kind":"motion","seq":seq.to_string(),"t_us":t_us.to_string(),
           "accel_mps2":[0.0,0.1,0.0],"accel_incl_gravity_mps2":[0.0,9.8,0.0],
           "gyro_rps":[0.01,0.0,0.0],"interval_ms":16.0})
        .to_string()
    }

    fn batch(session: &mut LiveSession, messages: &[String]) -> LiveBatchDto {
        match session.push_batch(messages) {
            LiveIngestEventDto::Batch(b) => *b,
            other => panic!("{other:?}"),
        }
    }

    pub(super) fn visibility(seq: u64, t_us: u64, state: &str) -> String {
        json!({"v":1,"kind":"visibility","seq":seq.to_string(),"t_us":t_us.to_string(),"state":state}).to_string()
    }

    #[test]
    fn restoring_bad_or_late_phone_state_leaves_the_session_unchanged() {
        let mut s = first_fix();
        let mut phone = LivePhoneStatusDto {
            newest_fix_ms: Some(U64String(42)),
            fix_fence_ms: Some(U64String(42)),
            visibility: None,
        };
        assert!(!s.restore_phone(phone));
        let mut boundary = LiveVisibilityDto {
            state: PhoneState::Paused,
            seq: U64String(3),
            t_us: U64String(50),
            gap_us: Some(U64String(51)),
        };
        phone.visibility = Some(boundary);
        assert!(!s.restore_phone(phone));
        boundary.state = PhoneState::Resumed;
        phone.visibility = Some(boundary);
        assert!(!s.restore_phone(phone));
        boundary.gap_us = Some(U64String(20));
        phone.visibility = Some(boundary);
        phone.fix_fence_ms = Some(U64String(43));
        assert!(!s.restore_phone(phone));
        phone.fix_fence_ms = Some(U64String(42));
        assert!(s.offer(&hello()));
        assert!(!s.restore_phone(phone));
        assert_eq!(s.status().phone, LivePhoneStatusDto::default());
    }

    #[test]
    fn phone_status_carries_only_accepted_boundaries_across_map_changes() {
        let mut indoor = LiveSession::new(AnchorPolicy::local()).unwrap();
        assert_eq!(indoor.status().phone, LivePhoneStatusDto::default());
        let initial = batch(
            &mut indoor,
            &[hello(), site_fix(0, T0 + 10), site_fix(1, T0)],
        );
        let phone = initial.status.phone;
        assert!(phone.visibility.is_none() && phone.fix_fence_ms.is_none());
        assert_eq!(
            phone.newest_fix_ms,
            Some(U64String(1_765_800_000_000 + T0 + 10))
        );

        let mut outdoor = first_fix();
        assert!(outdoor.restore_phone(phone));
        let paused = batch(&mut outdoor, &[hello(), visibility(2, T0 + 20, "paused")]);
        let phone = paused.status.phone;
        assert_eq!(phone.fix_fence_ms, phone.newest_fix_ms);
        assert_eq!(
            phone.visibility,
            Some(LiveVisibilityDto {
                state: PhoneState::Paused,
                seq: U64String(2),
                t_us: U64String(T0 + 20),
                gap_us: None,
            })
        );
        assert!(!outdoor.restore_phone(LivePhoneStatusDto::default()));
        let refused = batch(&mut outdoor, &[visibility(3, T0 + 19, "resumed")]);
        assert_eq!(codes(&refused), [(0, "visibility_conflict")]);
        assert_eq!(refused.status.phone, phone);

        let mut indoor = LiveSession::new(AnchorPolicy::local()).unwrap();
        assert!(!indoor.restore_phone(LivePhoneStatusDto {
            fix_fence_ms: None,
            ..phone
        }));
        assert!(indoor.restore_phone(phone));
        let resumed = batch(&mut indoor, &[hello(), visibility(3, T0 + 50, "resumed")]);
        let phone = resumed.status.phone;
        assert_eq!(
            phone.visibility,
            Some(LiveVisibilityDto {
                state: PhoneState::Resumed,
                seq: U64String(3),
                t_us: U64String(T0 + 50),
                gap_us: Some(U64String(30)),
            })
        );

        let mut outdoor = first_fix();
        assert!(outdoor.restore_phone(phone));
        let mut cached: Value = serde_json::from_str(&site_fix(4, T0 + 60)).unwrap();
        cached["fix_unix_ms"] = json!(phone.fix_fence_ms);
        let b = batch(&mut outdoor, &[hello(), cached.to_string()]);
        assert_eq!(codes(&b), [(1, "visibility_conflict")]);
        assert_eq!(b.status.phone, phone);
        assert!(b.status.anchor.is_none() && b.poses.is_empty());
        assert_eq!(batch(&mut outdoor, &[site_fix(5, T0 + 70)]).poses.len(), 1);
        let b = batch(
            &mut outdoor,
            &[
                visibility(6, T0 + 80, "paused"),
                visibility(7, T0 + 80, "resumed"),
            ],
        );
        assert_eq!(
            b.status.phone.visibility.unwrap().gap_us,
            Some(U64String(0))
        );
    }

    #[test]
    fn pause_keeps_the_anchor_but_separates_sensor_intervals() {
        let mut s = first_fix();
        let pause = visibility(5, T0 + 50, "paused");
        let resume = visibility(8, T0 + 100, "resumed");
        let b = batch(
            &mut s,
            &[
                hello(),
                site_fix(0, T0),
                screen(1, T0 + 1, 90),
                orientation(3, T0 + 3, true, [0., 0., 0., 1.]),
                motion(4, T0 + 4),
                visibility(2, T0 + 5, "paused"),
                resume.clone(),
                pause.clone(),
                pause,
                site_fix(6, T0 + 60),
                visibility(7, T0 + 49, "resumed"),
                resume,
                site_fix(7, T0 + 105),
                gps(9, T0 + 99, 38.751, -98.35, Some(0.), 4.),
                site_fix(10, T0 + 110),
            ],
        );
        assert_eq!(
            codes(&b),
            [5, 6, 9, 10, 12, 13].map(|i| (i, "visibility_conflict"))
        );
        assert_eq!(b.duplicates, 1);
        assert_eq!(b.status.counts.visibility.0, 2);
        assert_eq!(b.poses.len(), 2);
        assert_eq!(b.poses[0].position, b.poses[1].position);
        assert!(b.poses[1].orientation.is_none() && b.orientation.is_none());
        assert!(s.newest_screen.is_none() && s.motion.is_empty());
        balanced(&b.status);
    }

    #[test]
    fn resume_refuses_samples_at_the_boundary_and_cached_fixes() {
        let mut s = first_fix();
        // Fresh callback time and sequence, but the pre-pause fix time.
        let mut cached: Value = serde_json::from_str(&site_fix(5, T0 + 300)).unwrap();
        cached["fix_unix_ms"] = json!((1_765_800_000_000u64 + T0 + 10).to_string());
        cached["lat_deg"] = json!(38.751);
        let b = batch(
            &mut s,
            &[
                hello(),
                site_fix(0, T0),
                site_fix(1, T0 + 10),
                visibility(2, T0 + 100, "paused"),
                visibility(3, T0 + 200, "resumed"),
                // Stamped at the resume instant: it could predate it.
                orientation(4, T0 + 200, true, [0., 0., 0., 1.]),
                cached.to_string(),
                site_fix(6, T0 + 400),
            ],
        );
        assert_eq!(
            codes(&b),
            [(5, "visibility_conflict"), (6, "visibility_conflict")]
        );
        assert_eq!(b.poses.len(), 3);
        assert!(b.poses.iter().all(|p| p.position == b.poses[0].position));
        balanced(&b.status);
    }

    fn first_fix() -> LiveSession {
        LiveSession::new(AnchorPolicy::default()).unwrap()
    }

    fn codes(b: &LiveBatchDto) -> Vec<(u32, &'static str)> {
        b.rejects
            .iter()
            .map(|r| (r.index, r.code.as_str()))
            .collect()
    }

    fn balanced(status: &LiveStatusDto) {
        let c = &status.counts;
        assert_eq!(c.received.0, c.accepted.0 + c.duplicates.0 + c.rejected.0);
        let relative = status.relative.as_ref().map_or(0, |r| r.samples.0);
        assert_eq!(
            c.accepted.0,
            1 + c.gps.0 + c.orientation.0 + c.motion.0 + c.screen.0 + c.visibility.0 + relative
        );
    }

    #[test]
    fn local_mode_needs_no_gps_and_places_one_assumed_origin_pose() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let status = s.status();
        assert_eq!(status.phase, LivePhaseDto::AwaitingHello);
        let anchor = status.anchor.unwrap();
        assert_eq!(anchor.origin, LiveAnchorOriginDto::LocalNominal);
        assert_eq!(anchor.fix_seq, None);
        assert!(s.authority().is_some());
        assert!(status.state_hash.is_some());

        let q = [0.0, 0.0, 0.0, 1.0];
        let b = batch(
            &mut s,
            &[
                hello(),
                orientation(0, T0 + 1_000, false, q),
                orientation(1, T0 + 2_000, false, q),
                motion(2, T0 + 250_000),
            ],
        );
        assert_eq!(b.status.phase, LivePhaseDto::Anchored);
        assert_eq!(b.poses.len(), 1, "one pose, at the first sample");
        let pose = &b.poses[0];
        assert_eq!(pose.source, LivePoseSourceDto::AssumedOrigin);
        assert_eq!((pose.seq.0, pose.tick.0), (0, 0));
        assert_eq!(
            (pose.position.x_mm, pose.position.y_mm, pose.position.z_mm),
            (0, 0, 0)
        );
        assert_eq!(pose.sigma_mm, 500);
        assert_eq!(pose.vertical_sigma_mm, None);
        // The pose was placed before its own orientation was applied.
        assert_eq!(pose.orientation, None);
        // Orientation still flows for the camera direction.
        assert_eq!(b.orientation.as_ref().unwrap().seq, U64String(1));
        // Motion does not advance the scene clock.
        assert_eq!(b.status.tick, U64String(0));
        assert_eq!(b.status.georeference, None);
        assert_eq!(b.status.counts.unresolved, U64String(0));
        balanced(&b.status);
    }

    #[test]
    fn local_mode_records_an_optional_georeference_without_moving_poses() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let b = batch(
            &mut s,
            &[
                hello(),
                // Too inaccurate, no altitude, invalid anchor: not recorded.
                gps(0, T0 + 100_000, 38.75, -98.35, Some(0.0), 20.5),
                gps(1, T0 + 200_000, 38.75, -98.35, None, 3.0),
                gps(2, T0 + 300_000, 86.0, 0.0, Some(0.0), 3.0),
            ],
        );
        assert_eq!(b.georeference, None);
        assert_eq!(b.poses.len(), 1);
        assert_eq!(b.poses[0].source, LivePoseSourceDto::AssumedOrigin);
        let b = batch(
            &mut s,
            &[
                gps(3, T0 + 400_000, 38.75, -98.35, Some(12.0), 20.0),
                gps(4, T0 + 500_000, 38.76, -98.36, Some(15.0), 2.0),
            ],
        );
        let georef = b.georeference.clone().unwrap();
        assert_eq!(georef.origin, LiveAnchorOriginDto::FirstFix);
        assert_eq!(georef.fix_seq, Some(U64String(3)));
        assert!((georef.ellipsoidal_height_m - 12.0).abs() < 1e-12);
        assert_eq!(b.status.georeference, Some(georef));
        // Fixes never produce poses or unresolved counts in local mode, and
        // the anchor stays the nominal local one.
        assert!(b.poses.is_empty());
        assert_eq!(b.status.counts.poses, U64String(1));
        assert_eq!(b.status.counts.unresolved, U64String(0));
        assert_eq!(
            b.status.anchor.unwrap().origin,
            LiveAnchorOriginDto::LocalNominal
        );
        assert_eq!(s.history("gps").count(), 5);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                LiveSession::new(AnchorPolicy::Local {
                    georef_max_h_acc_m: bad
                })
                .unwrap_err(),
                DomainError::OutOfRange {
                    field: "anchor.georef_max_h_acc_m"
                }
            );
        }
    }

    #[test]
    fn local_mode_stops_when_the_journal_cannot_hold_the_origin_pose() {
        let mut s = LiveSession::with_journal_limit(AnchorPolicy::local(), 0).unwrap();
        let b = batch(&mut s, &[hello(), motion(0, T0 + 300_000)]);
        assert_eq!(b.stopped, Some(LiveRejectCode::JournalFull));
        assert!(b.poses.is_empty());
    }

    #[test]
    fn samples_need_a_hello_and_a_second_hello_must_match() {
        let mut s = first_fix();
        assert_eq!(s.status().phase, LivePhaseDto::AwaitingHello);
        let other_source = hello().replace(SOURCE, &"f".repeat(32));
        let b = batch(
            &mut s,
            &[
                site_fix(0, T0),
                hello(),
                hello(),
                other_source,
                motion(0, T0 + 1),
            ],
        );
        assert_eq!(codes(&b), [(0, "no_hello"), (3, "hello_conflict")]);
        assert_eq!((b.accepted, b.duplicates, b.rejected), (2, 1, 2));
        assert_eq!(b.status.phase, LivePhaseDto::AwaitingAnchor);
        assert_eq!(b.status.source.as_deref(), Some(SOURCE));
        assert_eq!(b.rejects[1].field.as_deref(), Some("source"));
        balanced(&b.status);
    }

    #[test]
    fn duplicates_conflicts_reordering_and_late_samples() {
        let mut s = first_fix();
        let b = batch(
            &mut s,
            &[
                hello(),
                motion(1, T0 + 20_000),
                motion(1, T0 + 20_000),
                // Same sequence, different content.
                motion(1, T0 + 30_000),
                // Reordered sequence but newer acquisition: applied.
                motion(0, T0 + 40_000),
                // New sequence, older acquisition: late, kept in history.
                motion(2, T0 + 10_000),
                orientation(3, T0 + 50_000, true, [0.0, 0.0, 0.0, 1.0]),
                orientation(4, T0 + 50_000, false, [0.0, 0.0, 1.0, 0.0]),
            ],
        );
        assert_eq!(codes(&b), [(3, "conflicting_duplicate")]);
        assert_eq!((b.duplicates, b.late, b.accepted), (1, 2, 6));
        let motion: Vec<_> = s.history("motion").map(|r| (r.seq, r.late)).collect();
        assert_eq!(motion, [(1, false), (0, false), (2, true)]);
        // An equal timestamp is not newer: the first orientation stays current.
        assert_eq!(b.orientation.as_ref().unwrap().seq, U64String(3));
        assert!(b.orientation.as_ref().unwrap().absolute);
        assert_eq!(s.history("orientation").count(), 2);
        assert_eq!(s.history("unknown").count(), 0);
        // Two in-order samples 20 ms apart.
        assert!((b.status.motion_rate_hz.unwrap() - 50.0).abs() < 1e-9);
        balanced(&b.status);
    }

    #[test]
    fn before_hello_and_outside_window_are_refused_without_effect() {
        let mut s = first_fix();
        let b = batch(
            &mut s,
            &[
                hello(),
                motion(0, T0 - 1),
                motion(SEQ_WINDOW + 10, T0 + 1),
                motion(9, T0 + 2),
                motion(10, T0 + 3),
            ],
        );
        assert_eq!(codes(&b), [(1, "before_hello"), (3, "outside_window")]);
        assert_eq!(b.rejects[0].field.as_deref(), Some("t_us"));
        // Refusals left no trace; the next sequence is accepted.
        let b = batch(&mut s, &[motion(SEQ_WINDOW + 11, T0 + 4)]);
        assert_eq!(b.rejected, 0);
        // The window slid: sequence 10 is no longer remembered and is refused.
        let b = batch(&mut s, &[motion(10, T0 + 3)]);
        assert_eq!(codes(&b), [(0, "outside_window")]);
        assert!(s.recent.len() <= usize::try_from(SEQ_WINDOW).unwrap() + 1);
        balanced(&s.status());
    }

    #[test]
    fn positions_stay_unresolved_until_a_good_fix_anchors_the_scene() {
        let mut s = first_fix();
        let b = batch(
            &mut s,
            &[
                hello(),
                // Too inaccurate.
                gps(0, T0 + 100_000, 38.75, -98.35, Some(0.0), 20.5),
                // No ellipsoidal altitude.
                gps(1, T0 + 200_000, 38.75, -98.35, None, 3.0),
                // Accurate, but not a valid site anchor (|lat| > 85°).
                gps(2, T0 + 300_000, 86.0, 0.0, Some(0.0), 3.0),
            ],
        );
        assert_eq!(b.anchor, None);
        assert!(b.poses.is_empty());
        assert_eq!(b.status.phase, LivePhaseDto::AwaitingAnchor);
        assert_eq!(b.status.counts.unresolved, U64String(3));
        assert_eq!(b.status.state_hash, None);
        assert!(s.authority().is_none());

        // Exactly at the threshold anchors; later fixes resolve relative to it.
        let b = batch(
            &mut s,
            &[
                gps(
                    3,
                    T0 + 1_250_000,
                    38.75,
                    -98.35,
                    Some(0.0),
                    ANCHOR_MAX_H_ACC_M,
                ),
                gps(4, T0 + 2_000_000, 38.749, -98.351, Some(-12.5), 4.0),
            ],
        );
        let anchor = b.anchor.clone().unwrap();
        assert_eq!(anchor.origin, LiveAnchorOriginDto::FirstFix);
        assert_eq!(
            (
                anchor.longitude_deg,
                anchor.latitude_deg,
                anchor.ellipsoidal_height_m
            ),
            (-98.35, 38.75, 0.0)
        );
        assert_eq!(anchor.fix_seq, Some(U64String(3)));
        assert_eq!(anchor.fix_t_us, Some(U64String(T0 + 1_250_000)));
        assert_eq!(b.status.anchor, Some(anchor));
        assert_eq!(b.status.phase, LivePhaseDto::Anchored);
        let positions: Vec<_> = b.poses.iter().map(|p| p.position).collect();
        assert_eq!(
            positions,
            [
                PointMmDto {
                    x_mm: 0,
                    y_mm: 0,
                    z_mm: 0
                },
                // Fixture from scripts/enu_reference.py: south-west and below.
                PointMmDto {
                    x_mm: -86_931,
                    y_mm: -111_010,
                    z_mm: -12_502
                },
            ]
        );
        let ticks: Vec<_> = b.poses.iter().map(|p| p.tick.0).collect();
        assert_eq!(ticks, [12, 20]);
        // 20 m (95 %) is 8.171 m per axis; v_acc 3.92 m (95 %) is 2.0 m.
        assert_eq!(b.poses[0].sigma_mm, 8_171);
        assert_eq!(b.poses[0].vertical_sigma_mm, Some(2_000));
        assert_eq!(b.poses[1].sigma_mm, 1_634);
        let authority = s.authority().unwrap();
        assert_eq!(authority.store().tick(), 20);
        assert_eq!(authority.store().site().id().as_str(), LIVE_SITE_ID);
        assert_eq!(b.events, 2);
        assert_eq!(b.status.journal_events, U64String(2));
        assert_eq!(s.poses().len(), 2);
        balanced(&b.status);
    }

    #[test]
    fn configured_anchor_resolves_the_first_fix_and_policy_is_validated() {
        let anchor = GeodeticAnchor::new(-98.35, 38.75, 0.0).unwrap();
        let mut s = LiveSession::new(AnchorPolicy::Configured(anchor)).unwrap();
        assert_eq!(s.status().phase, LivePhaseDto::AwaitingHello);
        assert_eq!(
            s.status().anchor.unwrap().origin,
            LiveAnchorOriginDto::Configured
        );
        // An inaccurate fix does not anchor, but it is placed.
        let b = batch(
            &mut s,
            &[hello(), gps(0, T0, 38.7505, -98.3485, Some(30.0), 50.0)],
        );
        assert_eq!(b.anchor, None);
        assert_eq!(
            b.poses[0].position,
            PointMmDto {
                x_mm: 130_395,
                y_mm: 55_507,
                z_mm: 29_998
            }
        );
        assert_eq!(b.poses[0].tick, U64String(0));
        assert_eq!(b.events, 0);
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            assert_eq!(
                LiveSession::new(AnchorPolicy::FirstFix { max_h_acc_m: bad }).unwrap_err(),
                DomainError::OutOfRange {
                    field: "anchor.max_h_acc_m"
                }
            );
        }
    }

    #[test]
    fn late_fixes_do_not_move_the_platform_and_out_of_site_poses_are_refused() {
        let mut s = first_fix();
        let b = batch(
            &mut s,
            &[
                hello(),
                site_fix(0, T0 + 1_000_000),
                // Late: older than the newest fix.
                gps(1, T0 + 500_000, 38.7505, -98.3485, Some(30.0), 4.0),
                // About 1.1 km north: outside the live site.
                gps(2, T0 + 2_000_000, 38.76, -98.35, Some(0.0), 4.0),
                // σ above the 100 m scene limit.
                gps(3, T0 + 3_000_000, 38.75, -98.35, Some(0.0), 300.0),
            ],
        );
        assert_eq!(b.poses.len(), 1);
        assert_eq!(b.late, 1);
        let rejects: Vec<_> = b
            .pose_rejects
            .iter()
            .map(|r| (r.seq.0, r.code.as_str(), r.field.as_deref()))
            .collect();
        assert_eq!(
            rejects,
            [
                (2, "pose_rejected", Some("position")),
                (3, "pose_rejected", Some("uncertainty.sigma")),
            ]
        );
        assert_eq!(b.status.counts.pose_rejected, U64String(2));
        let gps: Vec<_> = s.history("gps").map(|r| (r.seq, r.late)).collect();
        assert_eq!(gps, [(0, false), (1, true), (2, false), (3, false)]);
        assert_eq!(
            s.poses().next().unwrap().position,
            PointMmDto {
                x_mm: 0,
                y_mm: 0,
                z_mm: 0
            }
        );
        balanced(&b.status);
    }

    #[test]
    fn orientation_pairs_within_the_window_through_the_camera_transform() {
        let mut s = first_fix();
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let b = batch(
            &mut s,
            &[
                hello(),
                // Device flat, screen up, top edge north: identity T_enu_from_device.
                orientation(0, T0 + 1_000_000, true, [0.0, 0.0, 0.0, 1.0]),
                site_fix(1, T0 + 1_000_000 + ORIENTATION_PAIR_US),
                site_fix(2, T0 + 1_000_001 + 2 * ORIENTATION_PAIR_US),
                // Upright portrait facing north: +90° about east.
                orientation(3, T0 + 2_000_000, false, [h, 0.0, 0.0, h]),
                site_fix(4, T0 + 2_100_000),
            ],
        );
        let paired: Vec<_> = b
            .poses
            .iter()
            .map(|p| p.orientation.as_ref().map(|o| o.seq.0))
            .collect();
        assert_eq!(paired, [Some(0), None, Some(3)]);
        let flat = b.poses[0].orientation.as_ref().unwrap();
        // Camera forward is device −z: straight down.
        let forward = rotate(flat.camera_xyzw, [0.0, 0.0, 1.0]);
        close(forward, [0.0, 0.0, -1.0]);
        let upright = b.orientation.as_ref().unwrap();
        assert!(!upright.absolute);
        // Upright: camera looks along the device's back, i.e. north, with
        // image down pointing down.
        close(
            rotate(upright.camera_xyzw, [0.0, 0.0, 1.0]),
            [0.0, 1.0, 0.0],
        );
        close(
            rotate(upright.camera_xyzw, [0.0, 1.0, 0.0]),
            [0.0, 0.0, -1.0],
        );
        close(
            rotate(upright.camera_xyzw, [1.0, 0.0, 0.0]),
            [1.0, 0.0, 0.0],
        );
    }

    fn rotate(q: [f64; 4], v: [f64; 3]) -> [f64; 3] {
        let [x, y, z, w] = q;
        Quaternion::from_xyzw(x, y, z, w)
            .unwrap()
            .rotate(v)
            .unwrap()
    }

    fn close(a: [f64; 3], b: [f64; 3]) {
        for i in 0..3 {
            assert!((a[i] - b[i]).abs() < 1e-9, "{a:?} vs {b:?}");
        }
    }

    #[test]
    fn oversized_batches_are_refused_whole() {
        let mut s = first_fix();
        let messages = vec![hello(); MAX_BATCH + 1];
        let LiveIngestEventDto::Error { code, message } = s.push_batch(&messages) else {
            panic!("expected an error");
        };
        assert_eq!(code, LiveBatchErrorCode::BatchTooLarge);
        assert!(message.contains("257"));
        assert_eq!(s.status().counts, LiveCountsDto::default());
        let b = batch(&mut s, &vec![hello(); MAX_BATCH]);
        assert_eq!((b.processed, b.accepted, b.duplicates), (256, 1, 255));
    }

    #[test]
    fn a_full_journal_stops_processing_and_later_batches() {
        let mut s = LiveSession::with_journal_limit(AnchorPolicy::default(), 1).unwrap();
        let b = batch(
            &mut s,
            &[
                hello(),
                site_fix(0, T0 + 100_000),
                motion(1, T0 + 150_000),
                orientation(2, T0 + 200_000, true, [0.0, 0.0, 0.0, 1.0]),
                motion(3, T0 + 300_000),
            ],
        );
        assert_eq!(b.stopped, Some(LiveRejectCode::JournalFull));
        assert_eq!(b.processed, 4);
        assert_eq!(b.events, 1);
        let b = batch(&mut s, &[motion(4, T0 + 400_000)]);
        assert_eq!(
            (b.processed, b.stopped),
            (0, Some(LiveRejectCode::JournalFull))
        );
        assert_eq!(s.history("motion").count(), 1);
    }

    #[test]
    fn history_and_pose_logs_are_bounded() {
        let mut s = LiveSession::new(AnchorPolicy::Configured(
            GeodeticAnchor::new(-98.35, 38.75, 0.0).unwrap(),
        ))
        .unwrap();
        batch(&mut s, &[hello()]);
        let mut seq = 0;
        for chunk in 0..4u64 {
            let messages: Vec<String> = (0..200u64)
                .map(|i| {
                    seq += 1;
                    let t = T0 + (chunk * 200 + i) * 10_000;
                    if i % 2 == 0 {
                        motion(seq, t)
                    } else {
                        site_fix(seq, t)
                    }
                })
                .collect();
            let b = batch(&mut s, &messages);
            assert_eq!(b.rejected, 0);
        }
        assert_eq!(s.history("motion").count(), 400);
        assert_eq!(s.history("gps").count(), 400);
        assert_eq!(s.poses().len(), POSE_LOG_LIMIT);
        for _ in 0..3 {
            let messages: Vec<String> = (0..200u64)
                .map(|i| {
                    seq += 1;
                    motion(seq, T0 + 10_000_000 + seq * 1000 + i)
                })
                .collect();
            batch(&mut s, &messages);
        }
        assert_eq!(s.history("motion").count(), HISTORY_LIMIT);
        assert_eq!(s.status().counts.poses, U64String(400));
    }

    #[test]
    fn splitting_a_stream_into_batches_does_not_change_the_outcome() {
        let stream = fixture("valid.jsonl");
        let mut whole = first_fix();
        batch(&mut whole, &stream);
        let mut single = first_fix();
        for line in &stream {
            batch(&mut single, std::slice::from_ref(line));
        }
        assert_eq!(whole.status(), single.status());
        assert_eq!(
            whole.authority().unwrap().journal(),
            single.authority().unwrap().journal()
        );
        assert!(whole.poses().eq(single.poses()));
    }

    fn fixture(name: &str) -> Vec<String> {
        let text = match name {
            "valid.jsonl" => include_str!("../../../../fixtures/live-sensors-v1/valid.jsonl"),
            _ => include_str!("../../../../fixtures/live-sensors-v1/invalid.jsonl"),
        };
        text.lines().map(str::to_owned).collect()
    }

    /// The checked-in expected outcomes are what this build produces; the
    /// browser WASM check compares against the same file.
    #[test]
    fn fixtures_match_their_expected_outcomes() {
        let expected: Value = serde_json::from_str(include_str!(
            "../../../../fixtures/live-sensors-v1/expected.json"
        ))
        .unwrap();
        for (name, key) in [("valid.jsonl", "valid"), ("invalid.jsonl", "invalid")] {
            let mut s = first_fix();
            let got = serde_json::to_value(s.push_batch(&fixture(name))).unwrap();
            assert_eq!(got, expected[key], "{name}");
        }
    }

    fn arbitrary_message() -> impl Strategy<Value = String> {
        let seq = 0u64..64;
        let t = T0 - 50_000..T0 + 5_000_000;
        prop_oneof![
            Just(hello()),
            (seq.clone(), t.clone()).prop_map(|(s, t)| motion(s, t)),
            (seq.clone(), t.clone(), any::<bool>()).prop_map(|(s, t, a)| orientation(
                s,
                t,
                a,
                [0.0, 0.0, 0.0, 1.0]
            )),
            (
                seq.clone(),
                t.clone(),
                -0.01f64..0.01,
                -0.01f64..0.01,
                1.0f64..40.0
            )
                .prop_map(|(s, t, dlat, dlon, acc)| gps(
                    s,
                    t,
                    38.75 + dlat,
                    -98.35 + dlon,
                    Some(1.0),
                    acc
                )),
            ".{0,40}",
        ]
    }

    proptest! {
        #[test]
        fn any_stream_keeps_counters_balanced_and_is_deterministic(
            messages in prop::collection::vec(arbitrary_message(), 0..80),
        ) {
            let mut a = first_fix();
            let first = a.push_batch(&messages);
            let mut b = first_fix();
            prop_assert_eq!(&first, &b.push_batch(&messages));
            let status = a.status();
            let c = &status.counts;
            prop_assert_eq!(c.received.0, c.accepted.0 + c.duplicates.0 + c.rejected.0);
            prop_assert!(c.poses.0 + c.unresolved.0 + c.pose_rejected.0 <= c.gps.0);
            if let Some(authority) = a.authority() {
                // The clock never runs backwards and replay rebuilds the state.
                let ticks: Vec<u64> = authority
                    .journal()
                    .iter()
                    .map(|e| e.tick)
                    .collect();
                prop_assert!(ticks.windows(2).all(|w| w[0] < w[1]));
                let rebuilt = authority.replay_to(authority.store().last_sequence()).unwrap();
                prop_assert_eq!(rebuilt.state_hash(), authority.store().state_hash());
            }
        }
    }

    fn screen(seq: u64, t_us: u64, angle: u64) -> String {
        json!({"v":1,"kind":"screen","seq":seq.to_string(),"t_us":t_us.to_string(),"angle_deg":angle})
        .to_string()
    }

    fn near(a: [f64; 3], b: [f64; 3]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-12)
    }

    #[test]
    fn camera_transform_follows_screen_rotation() {
        let image_axes = |angle| {
            let [x, y, z, w] = device_from_camera_xyzw(angle);
            let q = Quaternion::from_xyzw(x, y, z, w).unwrap();
            let r = |v| q.rotate(v).unwrap();
            (r([1.0, 0.0, 0.0]), r([0.0, 1.0, 0.0]), r([0.0, 0.0, 1.0]))
        };
        assert_eq!(device_from_camera_xyzw(0), DEVICE_FROM_CAMERA_XYZW);
        // Portrait: image right = device x, image down = -device y.
        let (right, down, forward) = image_axes(0);
        assert!(near(right, [1.0, 0.0, 0.0]) && near(down, [0.0, -1.0, 0.0]));
        assert!(near(forward, [0.0, 0.0, -1.0]));
        // Screen content rotated 90 degrees (phone turned counter-clockwise, top
        // to the left): world up is device +x, so image down = -device x and
        // image right = -device y.
        let (right, down, forward) = image_axes(90);
        assert!(near(right, [0.0, -1.0, 0.0]) && near(down, [-1.0, 0.0, 0.0]));
        assert!(near(forward, [0.0, 0.0, -1.0]));
        let (right, down, _) = image_axes(180);
        assert!(near(right, [-1.0, 0.0, 0.0]) && near(down, [0.0, 1.0, 0.0]));
        let (right, down, _) = image_axes(270);
        assert!(near(right, [0.0, 1.0, 0.0]) && near(down, [1.0, 0.0, 0.0]));
    }

    #[test]
    fn orientation_uses_newest_in_order_screen_angle() {
        let mut s = first_fix();
        let q = [0.0, 0.0, 0.0, 1.0];
        let b = batch(&mut s, &[hello(), orientation(0, T0 + 10, true, q)]);
        let o = b.orientation.unwrap();
        assert_eq!((o.screen_angle_deg, o.screen_reported), (0, false));
        assert_eq!(o.camera_xyzw, DEVICE_FROM_CAMERA_XYZW);
        let b = batch(
            &mut s,
            &[
                screen(1, T0 + 20, 90),
                screen(2, T0 + 15, 270), // late: history only
                orientation(3, T0 + 30, true, q),
            ],
        );
        assert!(codes(&b).is_empty());
        assert_eq!(b.late, 1);
        let o = b.orientation.unwrap();
        assert_eq!((o.screen_angle_deg, o.screen_reported), (90, true));
        assert_eq!(o.camera_xyzw, device_from_camera_xyzw(90));
        assert_eq!(s.history("screen").count(), 2);
        let status = s.status();
        assert_eq!(status.counts.screen.0, 2);
        assert_eq!(status.camera_transform_version, 2);
        balanced(&status);
    }

    #[test]
    fn refused_clock_and_invalid_fixes_do_not_produce_poses() {
        assert!(matches!(
            LiveSession::clock_error(CommandError::NothingToChange),
            Stop(LiveRejectCode::SceneRefused)
        ));
        let mut session = first_fix();
        let mut output = batch(&mut session, &[hello()]);
        let mut fix = GpsSample {
            fix_unix_ms: 0,
            lat_deg: 0.0,
            lon_deg: f64::NAN,
            alt_ellipsoid_m: Some(0.0),
            h_acc_m: 1.0,
            v_acc_m: None,
            heading_deg: None,
            speed_mps: None,
        };
        session.try_anchor(1, T0, &fix, &mut output);
        assert!(session.anchored.is_none());
        fix.lon_deg = 0.0;
        session.try_anchor(2, T0, &fix, &mut output);
        assert!(session.anchored.is_some());
        fix.lat_deg = 91.0;
        assert!(session.place(3, T0, 1, &fix, &mut output).is_ok());
        assert_eq!(session.counts.pose_rejected, 1);
        fix.lat_deg = 0.0;
        assert!(session.place(4, T0, 2, &fix, &mut output).is_ok());
        // Duplicate sequence at the normalizer boundary.
        assert!(session.place(4, T0, 2, &fix, &mut output).is_ok());
        assert_eq!(session.counts.pose_rejected, 2);
        assert_eq!(session.poses().len(), 1);
    }

    const VIO: &str = "desktop-vio:test";

    /// A relative pose; `pose` is `(position_m, sigma_m)`, `None` for lost.
    fn rel(
        seq: u64,
        t_us: u64,
        tracking: &str,
        reset: bool,
        pose: Option<([f64; 3], f64)>,
    ) -> String {
        let (position, quat, sigma) = match pose {
            Some((p, s)) => (json!(p), json!([0.0, 0.0, 0.0, 1.0]), json!(s)),
            None => (Value::Null, Value::Null, Value::Null),
        };
        json!({"v":1,"kind":"relative_pose","source":VIO,"seq":seq.to_string(),
           "t_us":t_us.to_string(),"tracking":tracking,"reset":reset,
           "position_m":position,"quat_xyzw":quat,"sigma_m":sigma})
        .to_string()
    }

    fn track(seq: u64, t_us: u64, p: [f64; 3]) -> String {
        rel(seq, t_us, "tracking", false, Some((p, 0.05)))
    }

    fn mm(p: &LivePoseDto) -> (i64, i64, i64) {
        (p.position.x_mm, p.position.y_mm, p.position.z_mm)
    }

    #[test]
    fn relative_poses_move_the_local_trail_through_loss_and_reset() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let q = [0.0, 0.0, 0.0, 1.0];
        let b = batch(&mut s, &[hello(), orientation(0, T0 + 50_000, false, q)]);
        assert_eq!(b.poses[0].source, LivePoseSourceDto::AssumedOrigin);
        assert_eq!(b.status.relative, None);
        let b = batch(
            &mut s,
            &[
                // The producer's own origin is elsewhere: the first pose is
                // placed at the last admitted position (the start).
                track(0, T0 + 100_000, [5.0, 5.0, 0.0]),
                track(1, T0 + 200_000, [6.0, 5.0, 0.0]),
                rel(
                    2,
                    T0 + 300_000,
                    "limited",
                    false,
                    Some(([7.0, 5.5, 0.2], 0.3)),
                ),
            ],
        );
        assert!(b.rejects.is_empty(), "{:?}", b.rejects);
        let got: Vec<_> = b.poses.iter().map(mm).collect();
        assert_eq!(got, [(0, 0, 0), (1000, 0, 0), (2000, 500, 200)]);
        let first = &b.poses[0];
        assert_eq!(first.source, LivePoseSourceDto::RelativePose);
        assert_eq!((first.seq.0, first.tick.0, first.sigma_mm), (0, 1, 50));
        let r = first.relative.as_ref().unwrap();
        assert_eq!(
            (r.segment, r.rebased, r.tracking),
            (1, true, LiveTrackingDto::Tracking)
        );
        assert_eq!(r.quat_xyzw, q);
        assert!(!b.poses[1].relative.as_ref().unwrap().rebased);
        // The pairing with the phone's own orientation still applies.
        assert_eq!(first.orientation.as_ref().unwrap().seq, U64String(0));
        assert_eq!(
            b.poses[2].relative.as_ref().unwrap().tracking,
            LiveTrackingDto::Limited
        );
        assert_eq!(b.poses[2].sigma_mm, 300);
        assert_eq!(b.status.tick, U64String(3));
        let status = b.status.relative.clone().unwrap();
        assert_eq!(status.source, VIO);
        assert_eq!(
            (status.segment, status.tracking),
            (1, LiveTrackingDto::Limited)
        );
        assert_eq!((status.samples.0, status.poses.0, status.lost.0), (3, 3, 0));

        // Tracking lost: a distinct state, no pose, nothing moves.
        let b = batch(&mut s, &[rel(3, T0 + 400_000, "lost", false, None)]);
        assert!(b.poses.is_empty());
        assert_eq!(b.accepted, 1);
        let status = b.status.relative.clone().unwrap();
        assert_eq!(status.tracking, LiveTrackingDto::Lost);
        assert_eq!(
            (status.lost.0, status.seq.0, status.t_us.0),
            (1, 3, T0 + 400_000)
        );
        assert_eq!(
            b.status.tick,
            U64String(4),
            "the loss still advances the clock"
        );
        assert_eq!(s.poses().len(), 4);

        // A reset starts segment 2 at the last admitted position.
        let b = batch(
            &mut s,
            &[
                rel(
                    4,
                    T0 + 900_000,
                    "tracking",
                    true,
                    Some(([-3.0, 1.0, 0.0], 0.05)),
                ),
                track(5, T0 + 1_000_000, [-2.0, 1.0, 0.0]),
            ],
        );
        let got: Vec<_> = b.poses.iter().map(mm).collect();
        assert_eq!(got, [(2000, 500, 200), (3000, 500, 200)]);
        let r = b.poses[0].relative.as_ref().unwrap();
        assert_eq!((r.segment, r.rebased), (2, true));
        let status = b.status.relative.clone().unwrap();
        assert_eq!((status.segment, status.resets.0, status.poses.0), (2, 1, 5));
        assert_eq!(status.tracking, LiveTrackingDto::Tracking);
        // Phone samples never add the assumed origin again.
        let b = batch(&mut s, &[motion(1, T0 + 1_100_000)]);
        assert!(b.poses.is_empty());
        assert_eq!(b.status.counts.poses, U64String(6));
        balanced(&b.status);
        // A journal replay reproduces the live state.
        let authority = s.authority().unwrap();
        let rebuilt = authority
            .replay_to(authority.store().last_sequence())
            .unwrap();
        assert_eq!(rebuilt.state_hash(), authority.store().state_hash());
    }

    #[test]
    fn relative_poses_before_any_phone_sample_replace_the_assumed_origin() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let b = batch(
            &mut s,
            &[
                hello(),
                track(0, T0 + 100_000, [1.0, 2.0, 0.0]),
                orientation(0, T0 + 150_000, false, [0.0, 0.0, 0.0, 1.0]),
                track(1, T0 + 200_000, [1.0, 3.0, 0.0]),
            ],
        );
        let sources: Vec<_> = b.poses.iter().map(|p| p.source).collect();
        assert_eq!(sources, [LivePoseSourceDto::RelativePose; 2]);
        assert_eq!(mm(&b.poses[1]), (0, 1000, 0));
        // The first pose had no orientation yet; the second pairs with it.
        assert!(b.poses[0].orientation.is_none() && b.poses[1].orientation.is_some());
    }

    #[test]
    fn relative_pose_refusals_have_no_effect() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let b = batch(&mut s, &[track(0, T0 + 100_000, [0.0; 3])]);
        assert_eq!(codes(&b), [(0, "no_hello")]);
        let b = batch(
            &mut s,
            &[
                hello(),
                track(0, T0 - 1, [0.0; 3]),
                track(0, T0 + 100_000, [0.0; 3]),
            ],
        );
        assert_eq!(codes(&b), [(1, "before_hello")]);
        assert_eq!(b.rejects[0].field.as_deref(), Some("t_us"));
        let before = s.status();
        let other = track(1, T0 + 200_000, [1.0, 0.0, 0.0]).replace(VIO, "phone-vio:other");
        let b = batch(
            &mut s,
            &[
                other,
                // An exact repeat of the newest sample is a duplicate.
                track(0, T0 + 100_000, [0.0; 3]),
                track(0, T0 + 100_000, [9.0, 0.0, 0.0]),
                track(1, T0 + 100_000, [1.0, 0.0, 0.0]),
                track(1, T0 + 50_000, [1.0, 0.0, 0.0]),
                rel(1, T0 + 200_000, "lost", true, None),
                rel(1, T0 + 200_000, "tracking", false, None),
                track(1, T0 + 200_000, [2_000.5, 0.0, 0.0]),
                track(1, T0 + 200_000, [1.0, 0.0, 0.0]).replace("[0.0,0.0,0.0,1.0]", "[0,0,0,2]"),
            ],
        );
        assert_eq!(
            codes(&b),
            [
                (0, "unknown_source"),
                (2, "conflicting_duplicate"),
                (3, "out_of_order"),
                (4, "out_of_order"),
                (5, "tracking_mismatch"),
                (6, "tracking_mismatch"),
                (7, "out_of_range"),
                (8, "rotation_not_unit"),
            ]
        );
        let fields: Vec<_> = b.rejects.iter().map(|r| r.field.as_deref()).collect();
        assert_eq!(
            fields,
            [
                Some("source"),
                Some("seq"),
                Some("t_us"),
                Some("t_us"),
                Some("reset"),
                Some("tracking"),
                Some("position_m"),
                Some("quat_xyzw"),
            ]
        );
        assert_eq!(b.duplicates, 1);
        let after = s.status();
        assert_eq!(after.relative, before.relative);
        assert_eq!(after.journal_events, before.journal_events);
        assert_eq!(s.poses().len(), 1);
        // A lower sequence than the newest is out of order even when its
        // time is newer.
        batch(&mut s, &[track(5, T0 + 300_000, [0.0; 3])]);
        let b = batch(&mut s, &[track(4, T0 + 400_000, [0.0; 3])]);
        assert_eq!(codes(&b), [(0, "out_of_order")]);
        assert_eq!(b.rejects[0].field.as_deref(), Some("seq"));
        balanced(&b.status);
    }

    #[test]
    fn rejected_reset_does_not_rebase_or_advance_time() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let before = batch(&mut s, &[hello(), track(0, T0, [0.0; 3])]);
        let reset = rel(
            1,
            T0 + 300_000,
            "tracking",
            true,
            Some(([99.0, 0.0, 0.0], 0.0001)),
        );
        let refused = batch(&mut s, &[reset]);
        assert_eq!(refused.pose_rejects[0].code, LiveRejectCode::PoseRejected);
        let next = batch(&mut s, &[track(2, T0 + 400_000, [1.0, 0.0, 0.0])]);
        assert_eq!(mm(&next.poses[0]), (1000, 0, 0));
        assert_eq!(refused.events, 0);
        assert_eq!(refused.status.tick, before.status.tick);
        assert_eq!(refused.status.relative, before.status.relative);
        balanced(&refused.status);
    }

    #[test]
    fn relative_poses_outside_the_site_are_refused_with_their_producer() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let b = batch(
            &mut s,
            &[
                hello(),
                track(0, T0 + 100_000, [0.0; 3]),
                track(1, T0 + 200_000, [1_500.0, 0.0, 0.0]),
            ],
        );
        assert_eq!(b.poses.len(), 1);
        let reject = &b.pose_rejects[0];
        assert_eq!(
            (reject.seq.0, reject.code),
            (1, LiveRejectCode::PoseRejected)
        );
        assert_eq!(reject.relative_source.as_deref(), Some(VIO));
        assert_eq!(reject.field.as_deref(), Some("position"));
        // The whole sample is refused: the producer state stays as it was.
        assert_eq!(codes(&b), [(2, "pose_rejected")]);
        assert_eq!(b.rejects[0].field.as_deref(), Some("position"));
        let status = b.status.relative.clone().unwrap();
        assert_eq!((status.samples.0, status.poses.0, status.seq.0), (1, 1, 0));
        assert_eq!(b.status.counts.pose_rejected, U64String(1));
        assert_eq!(b.status.tick, U64String(1));
        balanced(&b.status);
        // The refusal does not reset the segment's offset.
        let b = batch(&mut s, &[track(2, T0 + 300_000, [2.0, 0.0, 0.0])]);
        assert_eq!(mm(&b.poses[0]), (2000, 0, 0));
        assert!(!b.poses[0].relative.as_ref().unwrap().rebased);
    }

    #[test]
    fn outdoors_relative_poses_are_retained_but_never_placed() {
        let mut s = first_fix();
        let b = batch(
            &mut s,
            &[
                hello(),
                track(0, T0 + 100_000, [1.0, 0.0, 0.0]),
                rel(1, T0 + 200_000, "lost", false, None),
                site_fix(0, T0 + 300_000),
                track(2, T0 + 400_000, [2.0, 0.0, 0.0]),
            ],
        );
        let sources: Vec<_> = b.poses.iter().map(|p| p.source).collect();
        assert_eq!(sources, [LivePoseSourceDto::Gps]);
        let status = b.status.relative.clone().unwrap();
        assert_eq!(
            (status.samples.0, status.unplaced.0, status.lost.0),
            (3, 2, 1)
        );
        assert_eq!(status.poses, U64String(0));
        // Anchored: relative samples still advance the scene clock.
        assert_eq!(b.status.tick, U64String(4));
        balanced(&b.status);
    }

    #[test]
    fn relative_history_is_bounded() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        batch(&mut s, &[hello()]);
        let all: Vec<String> = (0..HISTORY_LIMIT as u64 + 10)
            .map(|i| track(i, T0 + 1_000 * (i + 1), [0.0; 3]))
            .collect();
        for chunk in all.chunks(MAX_BATCH) {
            let b = batch(&mut s, chunk);
            assert!(b.rejects.is_empty());
        }
        // One uninterrupted interval since hello, however many samples.
        let relative = s.relative.as_ref().unwrap();
        assert_eq!(relative.history.len(), 1);
        let open = TrackingSpan::Tracking {
            start_us: T0,
            end_us: None,
        };
        assert_eq!(relative.span_at(T0), open);
        assert_eq!(s.poses().len(), POSE_LOG_LIMIT);
        // Alternating loss and recovery keeps only the newest intervals.
        let mut seq = HISTORY_LIMIT as u64 + 10;
        let mut t = T0 + 1_000_000;
        for _ in 0..HISTORY_LIMIT {
            batch(
                &mut s,
                &[
                    rel(seq, t, "lost", false, None),
                    track(seq + 1, t + 10, [0.0; 3]),
                ],
            );
            seq += 2;
            t += 20;
        }
        let relative = s.relative.as_ref().unwrap();
        assert_eq!(relative.history.len(), HISTORY_LIMIT);
        assert_eq!(relative.span_at(T0), TrackingSpan::Expired);
        assert_eq!(relative.span_at(t - 15), TrackingSpan::Lost);
        let newest = TrackingSpan::Tracking {
            start_us: t - 10,
            end_us: None,
        };
        assert_eq!(relative.span_at(t), newest);
        let closed = TrackingSpan::Tracking {
            start_us: t - 30,
            end_us: Some(t - 20),
        };
        assert_eq!(relative.span_at(t - 25), closed);
    }

    #[test]
    fn the_synthetic_vio_walk_moves_the_local_trail() {
        let walk = include_str!("../../../../fixtures/live-relative-pose-v1/walk.jsonl");
        let mut messages: Vec<String> = fixture("valid.jsonl").into_iter().take(5).collect();
        messages.extend(walk.lines().map(str::to_owned));
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let b = batch(&mut s, &messages);
        assert!(b.rejects.is_empty(), "{:?}", b.rejects);
        assert_eq!(b.poses[0].source, LivePoseSourceDto::AssumedOrigin);
        let trail: Vec<_> = b.poses[1..].iter().map(mm).collect();
        assert_eq!(trail.len(), 19);
        assert!(trail[..11].windows(2).all(|w| w[1].0 > w[0].0), "east");
        assert_eq!(trail[10], (2000, 0, 0));
        assert_eq!(
            trail[11],
            (2000, 0, 0),
            "the reset is placed where tracking was lost"
        );
        assert_eq!(trail[18], (2000, 1400, 0));
        let r = b.status.relative.unwrap();
        assert_eq!(
            (r.samples.0, r.poses.0, r.lost.0, r.resets.0),
            (21, 19, 2, 1)
        );
        assert_eq!((r.segment, r.tracking), (2, LiveTrackingDto::Tracking));
        assert_eq!(b.status.tick, U64String(46));
    }
}
