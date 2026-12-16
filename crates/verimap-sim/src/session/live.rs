//! Live phone sensor ingest, contract v1. See docs/live-ingest.md and
//! ADR 0003.
//!
//! One [`LiveSession`] serves one data channel and one stream source. It
//! validates each message ([`parse_live_message`]), sequences it per source,
//! anchors the scene frame, and turns the newest GPS fix into a platform
//! pose that goes through the shared [`Normalizer`] exactly like simulated
//! and replayed poses. Orientation is paired with poses; motion is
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
    LiveHello, LiveIngestEventDto, LiveMessage, LiveOrientationDto, LivePhaseDto, LivePoseDto,
    LivePoseRejectDto, LiveRejectCode, LiveRejectDto, LiveSample, LiveStatusDto, OrientationSample,
    parse_live_message,
};
use verimap_protocol::scene::PointMmDto;

use crate::SCENE_CLOCK_DOMAIN;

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
/// Retained samples per kind, including late ones.
pub const HISTORY_LIMIT: usize = 512;
/// Retained admitted poses.
pub const POSE_LOG_LIMIT: usize = 128;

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
    poses: u64,
    unresolved: u64,
    pose_rejected: u64,
}

/// Why processing stopped inside a batch.
struct Stop(LiveRejectCode);

/// One live phone stream feeding its own single-writer scene.
#[derive(Debug, Clone)]
pub struct LiveSession {
    policy: AnchorPolicy,
    journal_limit: usize,
    hello: Option<LiveHello>,
    anchored: Option<Anchored>,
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
    poses: VecDeque<LivePoseDto>,
    counts: Counts,
    stopped: Option<LiveRejectCode>,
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
                anchor,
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
        };
        Ok(Self {
            policy,
            journal_limit,
            hello: None,
            anchored,
            recent: BTreeMap::new(),
            newest_gps_us: None,
            newest_motion_us: None,
            newest_orientation: None,
            newest_screen: None,
            gps: VecDeque::new(),
            orientation: VecDeque::new(),
            motion: VecDeque::new(),
            screen: VecDeque::new(),
            poses: VecDeque::new(),
            counts: Counts::default(),
            stopped: None,
        })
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
        let events_before = self.journal_len();
        let mut batch = LiveBatchDto {
            processed: 0,
            accepted: 0,
            duplicates: 0,
            late: 0,
            rejected: 0,
            rejects: Vec::new(),
            anchor: None,
            poses: Vec::new(),
            pose_rejects: Vec::new(),
            orientation: None,
            events: 0,
            stopped: self.stopped,
            status: self.status(),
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
        LiveIngestEventDto::Batch(Box::new(batch))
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
        self.recent.insert(seq, (t_us, sample));
        let top = highest.map_or(seq, |h| h.max(seq));
        self.recent = self.recent.split_off(&top.saturating_sub(SEQ_WINDOW));
        self.accept(batch);
        let tick = since_hello / TICK_US;
        match sample {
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
                    self.advance_clock(tick)?;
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
                let late = newer(&mut self.newest_gps_us, t_us);
                self.retain(seq, t_us, late, sample, batch);
                if !late {
                    self.try_anchor(seq, t_us, &g, batch);
                    self.place(seq, t_us, tick, &g, batch)?;
                }
            }
        }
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

    fn advance_clock(&mut self, tick: u64) -> Result<(), Stop> {
        let Some(anchored) = self.anchored.as_mut() else {
            return Ok(());
        };
        if tick <= anchored.authority.store().tick() {
            return Ok(());
        }
        match anchored
            .authority
            .submit(Command::AdvanceClock { to_tick: tick })
        {
            Ok(_) => Ok(()),
            Err(CommandError::JournalFull { .. }) => Err(Stop(LiveRejectCode::JournalFull)),
            Err(_) => Err(Stop(LiveRejectCode::SceneRefused)),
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
        let Ok(anchor) = GeodeticAnchor::new(g.lon_deg, g.lat_deg, height) else {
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
        if let Ok(anchored) = anchor_scene(anchor, dto.clone(), self.journal_limit) {
            self.anchored = Some(anchored);
            batch.anchor = Some(dto);
        }
    }

    fn place(
        &mut self,
        seq: u64,
        t_us: u64,
        tick: u64,
        g: &GpsSample,
        batch: &mut LiveBatchDto,
    ) -> Result<(), Stop> {
        let (Some(anchored), Some(height)) = (self.anchored.as_ref(), g.alt_ellipsoid_m) else {
            self.counts.unresolved += 1;
            return Ok(());
        };
        let enu = Wgs84Position::new(g.lon_deg, g.lat_deg, height)
            .and_then(|p| anchored.enu.enu_from_geodetic(p));
        let Ok(position_m) = enu else {
            self.pose_refused(seq, Some("position"), batch);
            return Ok(());
        };
        self.advance_clock(tick)?;
        let Some(anchored) = self.anchored.as_mut() else {
            return Ok(());
        };
        let envelope = ObservationEnvelope {
            source_id: LIVE_POSE_SOURCE.into(),
            source_session: 1,
            sequence: seq,
            acquired_tick: tick,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            received_tick: anchored.authority.store().tick(),
            frame_id: SCENE_FRAME_ID.into(),
            transform_version: 1,
            payload: ObservationPayload::Pose {
                position_m,
                sigma_m: g.h_acc_m / H95_PER_SIGMA,
            },
        };
        let pose = match anchored.normalizer.normalize(&envelope) {
            Ok(AcceptedObservation::Pose(pose)) => pose,
            other => {
                let field = match other {
                    Err(ObservationError::Invalid(d)) => Some(d.field()),
                    _ => None,
                };
                self.pose_refused(seq, field, batch);
                return Ok(());
            }
        };
        let orientation = self
            .newest_orientation
            .filter(|(_, at, _)| at.abs_diff(t_us) <= ORIENTATION_PAIR_US)
            .and_then(|(o_seq, at, o)| orientation_dto(o_seq, at, o, self.newest_screen));
        let vertical_sigma_mm = g
            .v_acc_m
            .and_then(|v| metres_to_mm("v_acc_m", v / V95_PER_SIGMA).ok())
            .and_then(|mm| u32::try_from(mm).ok());
        let dto = LivePoseDto {
            seq: seq.into(),
            t_us: t_us.into(),
            tick: tick.into(),
            position: PointMmDto::from(&pose.position),
            sigma_mm: pose.uncertainty.sigma_mm(),
            vertical_sigma_mm,
            orientation,
        };
        self.counts.poses += 1;
        if self.poses.len() == POSE_LOG_LIMIT {
            self.poses.pop_front();
        }
        self.poses.push_back(dto.clone());
        batch.poses.push(dto);
        Ok(())
    }

    fn pose_refused(&mut self, seq: u64, field: Option<&str>, batch: &mut LiveBatchDto) {
        self.counts.pose_rejected += 1;
        batch.pose_rejects.push(LivePoseRejectDto {
            seq: seq.into(),
            code: LiveRejectCode::PoseRejected,
            field: field.map(str::to_owned),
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
            source: self.hello.as_ref().map(|h| h.source.clone()),
            anchor: self.anchored.as_ref().map(|a| a.dto.clone()),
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
                poses: n(c.poses),
                unresolved: n(c.unresolved),
                pose_rejected: n(c.pose_rejected),
            },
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

/// The live site at `anchor`, its ENU frame, normalizer and authority.
fn anchor_scene(
    anchor: GeodeticAnchor,
    dto: LiveAnchorDto,
    journal_limit: usize,
) -> Result<Anchored, DomainError> {
    let h = LIVE_HALF_EXTENT_MM;
    let bounds = SceneBounds::new((-h, h), (-h, h), LIVE_Z_BOUNDS_MM)?;
    let site = SiteFrame::new(
        SiteId::new(LIVE_SITE_ID)?,
        "Live phone session",
        anchor,
        bounds,
    )?;
    let origin = Wgs84Position::new(
        anchor.longitude_deg(),
        anchor.latitude_deg(),
        anchor.ellipsoidal_height_m(),
    )
    .map_err(|_| DomainError::OutOfRange { field: "anchor" })?;
    let mut normalizer = Normalizer::new(bounds);
    normalizer.register(SourceRegistration {
        id: SourceId::new("source_id", LIVE_POSE_SOURCE)?,
        session: 1,
        clock_domain: SCENE_CLOCK_DOMAIN.into(),
        frame_id: SCENE_FRAME_ID.into(),
        transform_version: 1,
    });
    Ok(Anchored {
        dto,
        enu: EnuFrame::at(origin),
        normalizer,
        authority: Authority::new(site, EPOCH, journal_limit),
    })
}

#[cfg(test)]
mod tests;
