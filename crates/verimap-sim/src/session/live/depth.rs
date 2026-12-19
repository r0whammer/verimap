//! Desktop depth frames into live surface chunks. See
//! docs/live-depth-map.md and ADR 0004 (option C1).
//!
//! A frame carries RELATIVE inverse depth `d ≈ s / Z + t` with unknown `s`
//! and `t`. With the frame's orientation (gravity) and a declared camera
//! height, every ray that points below the horizon would hit a level
//! ground plane at a known depth `Z_g`. A deterministic trimmed
//! least-squares fit of `d` against `1 / Z_g` over those rays recovers `s`
//! and `t`; rays that see furniture instead of floor are trimmed as
//! outliers. Frames that fail the checks are refused, never guessed.
//! Accepted pixels are back-projected from the nearest pose and binned into
//! 1 m cells. Each cell's point counts are fused across frames (bounded by
//! halving past [`EVIDENCE_CAP`] points, so old frames fade): mostly-elevated
//! cells become occupied at their newest elevated top, the rest observed
//! empty at ground height. One noisy frame therefore no longer flips a
//! well-observed cell.
//!
//! Free space: each accepted ray (at most [`FREE_RAY_BUDGET`] per frame) is
//! marched in integer millimetres across the 1 m grid from the camera to
//! the cell before its endpoint. A traversed cell gets a free vote when the
//! ray passes below the cell's fused top (occupied) or within
//! [`ELEVATED_M`] of the floor (otherwise). Votes, capped at
//! [`MAX_FREE_PER_CELL`] per cell and frame and ignored where the same frame
//! sees an elevated point, fold in as non-elevated points, so a moved
//! obstacle fades to observed empty over a few frames.
//!
//! This is a floating-point estimate outside the proof boundary. It is
//! not SLAM: the pose is assumed (local mode) or GPS-derived, so whole
//! frames inherit its error. Fusion damps per-frame flicker but cannot
//! correct a wrong pose.

use std::collections::BTreeMap;
use std::num::TryFromIntError;

use verimap_domain::{
    CELL_COUNT, CHUNK_EDGE, Cell, ChunkId, Command, CommandError, DomainError, ObservationRef,
    SCENE_FRAME, SceneBounds, ScenePoint, SourceId, SurfaceChunk,
};
use verimap_geometry::{GeometryError, Quaternion};
use verimap_protocol::U64String;
use verimap_protocol::live::{
    LiveIngestEventDto, LivePoseSourceDto, LiveRejectCode, LiveSample, PhoneState,
};
use verimap_protocol::live_depth::{
    LiveCellDto, LiveChunkDto, LiveDepthFitDto, LiveDepthFrame, LiveDepthParseError,
    LiveDepthRejectCode, LiveDepthRejectDto, LiveDepthResultDto, parse_live_depth,
};

use super::{
    AnchorPolicy, Anchored, LiveSession, ORIENTATION_PAIR_US, Stop, TICK_US, TrackingSpan,
    orientation_dto,
};

/// Provenance source of live depth chunks.
pub const DEPTH_SOURCE: &str = "phone-live-depth";
/// Nearest accepted depth along the optical axis, metres.
pub const DEPTH_MIN_RANGE_M: f64 = 0.3;
/// Farthest accepted depth along the optical axis, metres.
pub const DEPTH_MAX_RANGE_M: f64 = 8.0;
/// A GPS pose further than this from the frame time is too old.
pub const DEPTH_POSE_MAX_AGE_US: u64 = 2_000_000;
/// A ray must point at least this far below the horizon (sine of the
/// angle, about 10°) to count as a ground ray.
const MIN_DOWN_SIN: f64 = 0.17;
/// Fewest ground rays to attempt a fit.
pub const MIN_GROUND_RAYS: usize = 48;
/// Fraction of ground rays kept by each trimming pass.
const KEEP_FRACTION: f64 = 0.6;
const TRIM_PASSES: usize = 3;
/// Largest accepted `rms / spread` of the kept rays.
pub const MAX_RELATIVE_RMS: f64 = 0.15;
/// A point higher than this above the ground plane is elevated.
pub const ELEVATED_M: f64 = 0.25;
/// A cell needs this fraction of elevated points to be occupied.
const OCCUPIED_FRACTION: f64 = 0.3;
/// Chunk edge in 1 m cells, as a coordinate.
const EDGE: i64 = 32;
/// Fewest points for a cell to be written.
const MIN_POINTS_PER_CELL: u32 = 2;

/// A cell's fused evidence halves once it holds more points than this.
pub const EVIDENCE_CAP: u32 = 64;
/// Most rays marched for free space per frame; larger frames are strided.
pub const FREE_RAY_BUDGET: usize = 1024;
/// Most free-space votes one frame adds to one cell.
pub const MAX_FREE_PER_CELL: u32 = 16;
/// Longest marched segment per axis, millimetres (bounds the cells per ray).
const MAX_MARCH_MM: i128 = 16_000;
/// [`ELEVATED_M`] in millimetres.
const ELEVATED_MM: i64 = 250;

/// Point counts for one cell, fused across accepted frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Evidence {
    points: u32,
    elevated: u32,
    /// Newest elevated top, scene millimetres.
    top_mm: Option<i64>,
}

impl Evidence {
    /// Elevated fraction for an occupied cell, shared by carving and mapping.
    fn occupied_fraction(self) -> Option<f64> {
        let fraction = f64::from(self.elevated) / f64::from(self.points);
        (fraction >= OCCUPIED_FRACTION).then_some(fraction)
    }

    /// Add one frame's bin (free votes count as non-elevated points), then
    /// halve until within [`EVIDENCE_CAP`].
    fn fold(self, bin: &Bin) -> Self {
        let free = bin.free_votes();
        let mut points = self.points.saturating_add(bin.points).saturating_add(free);
        let mut elevated = self.elevated.saturating_add(bin.elevated);
        while points > EVIDENCE_CAP {
            points /= 2;
            elevated /= 2;
        }
        let top_mm = (bin.elevated > 0).then_some(bin.top_mm).or(self.top_mm);
        Self {
            points,
            elevated,
            top_mm,
        }
    }
}

#[derive(Default)]
struct Bin {
    points: u32,
    elevated: u32,
    top_mm: i64,
    /// Rays that passed through the cell low enough to contradict it.
    free: u32,
}

impl Bin {
    fn empty() -> Self {
        Self {
            top_mm: i64::MIN,
            ..Self::default()
        }
    }

    /// Free votes that count: capped, and none when this same frame also
    /// sees something elevated in the cell (a ray can cross the free part
    /// of a 1 m cell in front of a surface that stands inside it).
    fn free_votes(&self) -> u32 {
        if self.elevated > 0 {
            0
        } else {
            self.free.min(MAX_FREE_PER_CELL)
        }
    }

    /// Whether this frame says enough about the cell to write it.
    fn counts(&self) -> bool {
        self.points.saturating_add(self.free_votes()) >= MIN_POINTS_PER_CELL
    }
}

/// One frame's bins per 1 m cell (east, north metres).
type Bins = BTreeMap<(i64, i64), Bin>;

/// A fraction `num / den` of a segment, `den > 0`.
type Along = (i128, i128);

/// Where the segment leaves cell `cell` along one axis.
fn crossing(cell: i128, from: i128, delta: i128) -> Along {
    let num = if delta > 0 {
        (cell + 1) * 1000 - from
    } else {
        from - cell * 1000
    };
    (num, delta.abs())
}

/// Calls `visit` for each 1 m cell the segment `from → to` (scene mm)
/// passes through before the cell holding `to`, in order, with the lowest
/// z of the segment inside that cell. Integer-exact: crossings compare as
/// fractions, and an exact corner steps diagonally. Segments longer than
/// [`MAX_MARCH_MM`] on any axis are not marched.
fn march(from: [i64; 3], to: [i64; 3], mut visit: impl FnMut((i64, i64), i64)) {
    let cell = |mm: i64| mm.div_euclid(1000);
    let end = (cell(to[0]), cell(to[1]));
    let (mut cx, mut cy) = (cell(from[0]), cell(from[1]));
    let f = from.map(i128::from);
    let t = to.map(i128::from);
    let d = [t[0] - f[0], t[1] - f[1], t[2] - f[2]];
    if d.iter().any(|v| v.abs() > MAX_MARCH_MM) {
        return;
    }
    let z_at =
        |(num, den): Along| i64::try_from(f[2] + (d[2] * num).div_euclid(den)).unwrap_or(to[2]);
    // Fractions compare by cross-multiplication; denominators are positive.
    let first = |a: Along, b: Option<Along>| b.is_none_or(|b| a.0 * b.1 <= b.0 * a.1);
    let mut entry: Along = (0, 1);
    while (cx, cy) != end {
        let tx = (cx != end.0).then(|| crossing(i128::from(cx), f[0], d[0]));
        let ty = (cy != end.1).then(|| crossing(i128::from(cy), f[1], d[1]));
        let step_x = tx.is_some_and(|a| first(a, ty));
        let step_y = ty.is_some_and(|b| first(b, tx));
        let exit = if step_x { tx } else { ty }.unwrap_or(entry);
        // A ray starting on a boundary can leave its cell at fraction zero.
        if entry.0 * exit.1 < exit.0 * entry.1 {
            visit((cx, cy), z_at(entry).min(z_at(exit)));
        }
        if step_x {
            cx += (end.0 - cx).signum();
        }
        if step_y {
            cy += (end.1 - cy).signum();
        }
        entry = exit;
    }
}

/// Adds free-space votes to `bins` for up to [`FREE_RAY_BUDGET`] rays from
/// `camera` to the accepted `ends` (strided evenly in pixel order), judged
/// against the fused `evidence` from before this frame. A camera outside
/// the site marches nothing. Returns the number of rays marched.
fn free_space(
    bounds: &SceneBounds,
    camera: &ScenePoint,
    ends: &[[i64; 3]],
    ground_mm: i64,
    evidence: &BTreeMap<(i64, i64), Evidence>,
    bins: &mut Bins,
) -> usize {
    if !bounds.contains(camera) {
        return 0;
    }
    let from = [camera.x_mm(), camera.y_mm(), camera.z_mm()];
    let floor_limit = ground_mm.saturating_add(ELEVATED_MM);
    let stride = ends.len().div_ceil(FREE_RAY_BUDGET).max(1);
    let mut marched = 0;
    for end in ends.iter().step_by(stride) {
        marched += 1;
        // Both ends lie in the (convex) site, so every traversed cell does.
        march(from, *end, |key, low_mm| {
            let limit = evidence
                .get(&key)
                .filter(|e| e.occupied_fraction().is_some())
                .and_then(|e| e.top_mm)
                .unwrap_or(floor_limit);
            if low_mm < limit {
                let bin = bins.entry(key).or_insert_with(Bin::empty);
                bin.free = bin.free.saturating_add(1);
            }
        });
    }
    marched
}

enum Refusal {
    Reject(LiveDepthRejectCode, Option<&'static str>),
    Stop(LiveRejectCode),
}

impl From<Stop> for Refusal {
    fn from(Stop(code): Stop) -> Self {
        Self::Stop(code)
    }
}

/// Domain, geometry and integer failures after validation would be core
/// bugs or scene limits; they refuse the frame without a partial commit
/// where they can occur before any submission.
impl From<DomainError> for Refusal {
    fn from(_: DomainError) -> Self {
        Self::Reject(LiveDepthRejectCode::SceneRefused, None)
    }
}

impl From<GeometryError> for Refusal {
    fn from(_: GeometryError) -> Self {
        Self::Reject(LiveDepthRejectCode::SceneRefused, None)
    }
}

impl From<TryFromIntError> for Refusal {
    fn from(_: TryFromIntError) -> Self {
        Self::Reject(LiveDepthRejectCode::SceneRefused, None)
    }
}

impl From<CommandError> for Refusal {
    fn from(error: CommandError) -> Self {
        match error {
            CommandError::JournalFull { .. } => Self::Stop(LiveRejectCode::JournalFull),
            _ => Self::Reject(LiveDepthRejectCode::SceneRefused, Some("chunk")),
        }
    }
}

struct Fit {
    scale: f64,
    shift: f64,
    inliers: usize,
    rms: f64,
    relative_rms: f64,
}

/// Ordinary least squares of `d = s·q + t`; `None` when `q` has no spread.
fn least_squares(pairs: &[(f64, f64)]) -> Option<(f64, f64)> {
    #[allow(clippy::cast_precision_loss)]
    let n = pairs.len() as f64;
    let (sq, sd) = pairs
        .iter()
        .fold((0.0, 0.0), |(a, b), (q, d)| (a + q, b + d));
    let (mq, md) = (sq / n, sd / n);
    let (cov, var) = pairs.iter().fold((0.0, 0.0), |(c, v), (q, d)| {
        (c + (q - mq) * (d - md), v + (q - mq) * (q - mq))
    });
    if var <= 1e-12 * n {
        return None;
    }
    let s = cov / var;
    Some((s, md - s * mq))
}

/// Deterministic trimmed fit over `(1 / Z_ground, inverse_depth)` pairs.
fn trimmed_fit(pairs: &[(f64, f64)]) -> Option<Fit> {
    let mut kept: Vec<(f64, f64)> = pairs.to_vec();
    let (mut s, mut t) = least_squares(&kept)?;
    for _ in 0..TRIM_PASSES {
        let mut ranked: Vec<(f64, usize)> = pairs
            .iter()
            .enumerate()
            .map(|(i, (q, d))| ((d - (s * q + t)).abs(), i))
            .collect();
        ranked.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss
        )]
        let keep = ((pairs.len() as f64) * KEEP_FRACTION).ceil() as usize;
        kept = ranked
            .iter()
            .take(keep)
            .filter_map(|(_, i)| pairs.get(*i).copied())
            .collect();
        (s, t) = least_squares(&kept)?;
    }
    #[allow(clippy::cast_precision_loss)]
    let n = kept.len() as f64;
    let rms = (kept
        .iter()
        .map(|(q, d)| (d - (s * q + t)).powi(2))
        .sum::<f64>()
        / n)
        .sqrt();
    let (low, high) = kept
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), (_, d)| {
            (l.min(*d), h.max(*d))
        });
    let spread = high - low;
    let relative_rms = if spread > 0.0 {
        rms / spread
    } else {
        f64::INFINITY
    };
    Some(Fit {
        scale: s,
        shift: t,
        inliers: kept.len(),
        rms,
        relative_rms,
    })
}

fn saturate(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Metres to millimetres, rounded; refuses values outside `i64`.
fn metres_mm(m: f64) -> Result<i64, Refusal> {
    let mm = (m * 1000.0).round();
    if mm.is_finite() && mm.abs() < 9.0e15 {
        #[allow(clippy::cast_possible_truncation)]
        Ok(mm as i64)
    } else {
        Err(Refusal::Reject(
            LiveDepthRejectCode::SceneRefused,
            Some("height"),
        ))
    }
}

/// Back-projects every pixel whose fitted depth is in range and bins the
/// points that land inside the site into 1 m cells (east, north metres).
/// Also returns each binned point in scene millimetres, in pixel order.
fn back_project(
    anchored: &Anchored,
    rays: &[[f64; 3]],
    frame: &LiveDepthFrame,
    fit: &Fit,
    camera: [f64; 3],
) -> (Vec<[i64; 3]>, Bins) {
    let bounds = *anchored.authority.store().site().bounds();
    let ground_z = camera[2] - frame.camera_height_m;
    let mut bins: Bins = BTreeMap::new();
    let mut ends = Vec::new();
    for (ray, d) in rays.iter().zip(&frame.inverse_depth) {
        let inverse = (d - fit.shift) / fit.scale;
        if inverse <= 1.0 / DEPTH_MAX_RANGE_M || inverse > 1.0 / DEPTH_MIN_RANGE_M {
            continue;
        }
        let z = 1.0 / inverse;
        let world = [
            camera[0] + z * ray[0],
            camera[1] + z * ray[1],
            camera[2] + z * ray[2],
        ];
        let Some(p) = ScenePoint::from_metres(world[0], world[1], world[2])
            .ok()
            .filter(|p| bounds.contains(p))
        else {
            continue;
        };
        ends.push([p.x_mm(), p.y_mm(), p.z_mm()]);
        let bin = bins
            .entry((p.x_mm().div_euclid(1000), p.y_mm().div_euclid(1000)))
            .or_insert_with(Bin::empty);
        bin.points += 1;
        if world[2] > ground_z + ELEVATED_M {
            bin.elevated += 1;
            bin.top_mm = bin.top_mm.max(p.z_mm());
        }
    }
    (ends, bins)
}

/// A changed chunk with its known cells, for the renderer.
fn chunk_dto(id: ChunkId, cells: &[Cell; CELL_COUNT]) -> LiveChunkDto {
    LiveChunkDto {
        ix: id.ix(),
        iy: id.iy(),
        origin_x_mm: id.origin_x_mm(),
        origin_y_mm: id.origin_y_mm(),
        cells: (0u16..)
            .zip(cells.iter())
            .filter(|(_, c)| c.is_known())
            .map(|(index, c)| LiveCellDto {
                index,
                height_mm: c.height_mm(),
                occupancy_bp: c.occupancy_bp(),
            })
            .collect(),
    }
}

impl LiveSession {
    /// Processes one desktop depth frame (`LiveDepthFrameDto` JSON). Never
    /// panics on input; refusals change nothing but the depth counters.
    pub fn push_depth(&mut self, text: &str) -> LiveIngestEventDto {
        LiveIngestEventDto::Depth(Box::new(self.depth_result(parse_live_depth(text))))
    }

    /// Processes one already parsed (or refused) depth frame: the shared
    /// path of [`LiveSession::push_depth`] and the inbox's depth slot.
    pub(super) fn depth_result(
        &mut self,
        parsed: Result<LiveDepthFrame, LiveDepthParseError>,
    ) -> LiveDepthResultDto {
        self.counts.depth_frames += 1;
        let events_before = self.journal_len();
        let mut result = LiveDepthResultDto {
            frame: None,
            reject: None,
            fit: None,
            points: 0,
            cells: 0,
            chunks: Vec::new(),
            events: 0,
            stopped: self.stopped,
            status: self.status(),
            inbox: None,
        };
        let outcome = match parsed {
            Err(e) => Err(e.reject()),
            Ok(frame) => {
                result.frame = Some(U64String(frame.frame));
                match self.depth(&frame, &mut result) {
                    Ok(()) => Ok(()),
                    Err(Refusal::Reject(code, field)) => Err(LiveDepthRejectDto {
                        code,
                        field: field.map(str::to_owned),
                    }),
                    Err(Refusal::Stop(code)) => {
                        self.stopped = Some(code);
                        Err(LiveDepthRejectDto {
                            code: LiveDepthRejectCode::Stopped,
                            field: None,
                        })
                    }
                }
            }
        };
        match outcome {
            Ok(()) => self.counts.depth_accepted += 1,
            Err(reject) => {
                self.counts.depth_rejected += 1;
                result.reject = Some(reject);
                result.points = 0;
                result.cells = 0;
                result.chunks.clear();
            }
        }
        result.events =
            u32::try_from(self.journal_len().saturating_sub(events_before)).unwrap_or(u32::MAX);
        result.stopped = self.stopped;
        result.status = self.status();
        result
    }

    fn depth(
        &mut self,
        frame: &LiveDepthFrame,
        result: &mut LiveDepthResultDto,
    ) -> Result<(), Refusal> {
        use LiveDepthRejectCode as C;
        let reject = |code, field| Err(Refusal::Reject(code, field));
        if self.stopped.is_some() {
            return reject(C::Stopped, None);
        }
        let Some(hello_us) = self.hello.as_ref().map(|h| h.t_us) else {
            return reject(C::NoHello, None);
        };
        let Some(since_hello) = frame.t_us.checked_sub(hello_us) else {
            return reject(C::BeforeHello, Some("t_us"));
        };
        // This covers both the queued slot and inference that only finishes
        // after resume. Reject even an uncertainty interval touching the gap.
        if let Some(boundary) = self.phone.visibility
            && (boundary.state == PhoneState::Paused
                || frame.t_us.saturating_sub(frame.t_uncertainty_us) <= boundary.t_us.0)
        {
            return reject(C::VisibilityConflict, Some("t_us"));
        }
        let tick = since_hello / TICK_US;
        let local = matches!(self.policy, AnchorPolicy::Local { .. });
        // Local positions come from relative tracking: a pose only holds
        // within the uninterrupted tracking interval of the capture. GPS
        // placement does not depend on it.
        let window = match self.relative.as_ref().filter(|_| local) {
            None => (0, None),
            Some(relative) => match relative.span_at(frame.t_us) {
                TrackingSpan::Tracking { start_us, end_us } => (start_us, end_us),
                TrackingSpan::Lost => return reject(C::TrackingLost, None),
                TrackingSpan::Expired => return reject(C::NoPose, None),
            },
        };
        let in_window = |t_us: u64| t_us >= window.0 && window.1.is_none_or(|end| t_us < end);
        let journal_limit = self.journal_limit;
        // Inference can finish after a screen rotation or several GPS fixes.
        // Rotation is a step change, so never apply a later angle retroactively.
        let screen = self.screen.iter().rev().find_map(|r| match r.sample {
            LiveSample::Screen(s) if !r.late && r.t_us <= frame.t_us => Some((r.t_us, s.angle_deg)),
            _ => None,
        });
        let visibility = self.phone.visibility;
        // The assumed origin stands for every capture time only until a
        // relative pose has moved the trail.
        let moved = self.relative.as_ref().is_some_and(|r| r.poses > 0);
        // Disjoint borrows: the scene is written while poses and history
        // are read.
        let Self {
            anchored,
            poses,
            orientation,
            depth_evidence,
            ..
        } = self;
        // Poses exist only once the scene does.
        let (Some(anchored), Some(pose)) = (
            anchored.as_mut(),
            // Retained poses are ordered. On an equal gap prefer the earlier fix.
            poses
                .iter()
                .filter(|p| in_window(p.t_us.0))
                // Skip poses from before the latest pause or resume. Phone
                // poses compare in the phone's sequence; a relative pose has
                // its producer's own sequence, so it compares capture times
                // on the same `phone-perf` clock.
                .filter(|p| {
                    visibility.is_none_or(|v| match p.source {
                        LivePoseSourceDto::AssumedOrigin => !moved,
                        LivePoseSourceDto::RelativePose => p.t_us > v.t_us,
                        LivePoseSourceDto::Gps => p.seq > v.seq,
                    })
                })
                .min_by_key(|p| p.t_us.0.abs_diff(frame.t_us))
                .filter(|p| {
                    p.source == LivePoseSourceDto::AssumedOrigin
                        || p.t_us.0.abs_diff(frame.t_us) <= DEPTH_POSE_MAX_AGE_US
                }),
        ) else {
            return reject(C::NoPose, None);
        };
        #[allow(clippy::cast_precision_loss)]
        let camera = [
            pose.position.x_mm as f64 / 1000.0,
            pose.position.y_mm as f64 / 1000.0,
            pose.position.z_mm as f64 / 1000.0,
        ];
        let nearest = orientation
            .iter()
            .filter_map(|r| match r.sample {
                LiveSample::Orientation(o)
                    if !r.late && r.t_us.abs_diff(frame.t_us) <= ORIENTATION_PAIR_US =>
                {
                    Some((r.t_us.abs_diff(frame.t_us), r.seq, r.t_us, o))
                }
                _ => None,
            })
            .min_by_key(|(gap, seq, _, _)| (*gap, *seq));
        let Some((_, seq, t_us, sample)) = nearest else {
            return reject(C::NoOrientation, None);
        };
        if !sample.absolute && !local {
            return reject(C::RelativeOrientation, None);
        }
        // An accepted orientation is a unit quaternion, so this composes.
        let [x, y, z, w] = orientation_dto(seq, t_us, sample, screen)
            .map_or([0.0, 0.0, 0.0, 1.0], |o| o.camera_xyzw);
        let rotation = Quaternion::from_xyzw(x, y, z, w)?;

        // Rays in scene ENU for every grid pixel; camera depth Z scales each.
        let [fx, fy, cx, cy] = frame.intrinsics;
        let h = frame.camera_height_m;
        let mut rays = Vec::with_capacity(frame.inverse_depth.len());
        let mut pairs = Vec::new();
        for (i, d) in frame.inverse_depth.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let (u, v) = ((i % frame.width) as f64, (i / frame.width) as f64);
            let ray = rotation.rotate([(u + 0.5 - cx) / fx, (v + 0.5 - cy) / fy, 1.0])?;
            let norm = (ray[0] * ray[0] + ray[1] * ray[1] + ray[2] * ray[2]).sqrt();
            if ray[2] < -MIN_DOWN_SIN * norm {
                let z_ground = h / -ray[2];
                if (DEPTH_MIN_RANGE_M..=DEPTH_MAX_RANGE_M).contains(&z_ground) {
                    pairs.push((1.0 / z_ground, *d));
                }
            }
            rays.push(ray);
        }
        if pairs.len() < MIN_GROUND_RAYS {
            return reject(C::FewGroundRays, None);
        }
        let Some(fit) =
            trimmed_fit(&pairs).filter(|f| f.scale > 0.0 && f.relative_rms <= MAX_RELATIVE_RMS)
        else {
            return reject(C::FitFailed, None);
        };

        let (ends, mut bins) = back_project(anchored, &rays, frame, &fit, camera);
        let ground_mm = metres_mm(camera[2] - h)?;
        let at = ScenePoint::new(pose.position.x_mm, pose.position.y_mm, pose.position.z_mm)?;
        let store = anchored.authority.store();
        free_space(
            store.site().bounds(),
            &at,
            &ends,
            ground_mm,
            depth_evidence,
            &mut bins,
        );
        let mut patches: BTreeMap<ChunkId, [Cell; CELL_COUNT]> = BTreeMap::new();
        let mut written = 0usize;
        // Fused evidence is staged and kept only if the frame commits.
        let mut fused: Vec<((i64, i64), Evidence)> = Vec::new();
        for (&(east_m, north_m), bin) in bins.iter().filter(|(_, b)| b.counts()) {
            let key = (east_m, north_m);
            let evidence = depth_evidence
                .get(&key)
                .copied()
                .unwrap_or_default()
                .fold(bin);
            fused.push((key, evidence));
            let (height_mm, occupancy_bp) = if let Some(fraction) = evidence.occupied_fraction() {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let bp = (fraction * 10_000.0).round().min(10_000.0) as u16;
                (evidence.top_mm.unwrap_or(ground_mm), bp)
            } else {
                (ground_mm, 0)
            };
            let id = ChunkId::containing(east_m * 1000, north_m * 1000)?;
            let cells = patches.entry(id).or_insert_with(|| {
                store
                    .chunk(&id)
                    .map_or([Cell::unknown(); CELL_COUNT], |(_, c)| *c.cells())
            });
            // 1 m cells in 32 m chunks: the in-chunk offset is the
            // Euclidean remainder (negative coordinates included).
            let index = usize::try_from(north_m.rem_euclid(EDGE))? * CHUNK_EDGE
                + usize::try_from(east_m.rem_euclid(EDGE))?;
            let cell = Cell::observed(i32::try_from(height_mm)?, occupancy_bp)?;
            *cells
                .get_mut(index)
                .ok_or(DomainError::OutOfRange { field: "cell" })? = cell;
            written += 1;
        }
        let changed: Vec<(ChunkId, [Cell; CELL_COUNT])> = patches
            .into_iter()
            .filter(|(id, cells)| store.chunk(id).is_none_or(|(_, c)| c.cells() != cells))
            .collect();
        // All-or-nothing: refuse before committing if the journal can't hold
        // the clock advance and every chunk.
        let needed = changed.len() + usize::from(tick > store.tick());
        if anchored.authority.journal().len() + needed > journal_limit {
            return Err(Refusal::Stop(LiveRejectCode::JournalFull));
        }
        Self::advance_clock(anchored, tick)?;
        let source = SourceId::new("source", DEPTH_SOURCE)?;
        for (id, cells) in &changed {
            let chunk = SurfaceChunk::from_cells(*id, SCENE_FRAME, cells)?;
            let observed = ObservationRef {
                source: source.clone(),
                sequence: frame.frame,
            };
            let command = Command::ObserveChunk {
                chunk,
                source: observed,
            };
            anchored.authority.submit(command)?;
            result.chunks.push(chunk_dto(*id, cells));
        }
        depth_evidence.extend(fused);
        result.fit = Some(LiveDepthFitDto {
            scale: fit.scale,
            shift: fit.shift,
            ground_rays: saturate(pairs.len()),
            inliers: saturate(fit.inliers),
            rms: fit.rms,
            relative_rms: fit.relative_rms,
            camera_height_m: h,
            fov_assumed: frame.fov_assumed,
        });
        result.points = saturate(ends.len());
        result.cells = saturate(written);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn evidence_fuses_frames_and_fades_old_ones() {
        let bin = |points, elevated, top_mm| super::Bin {
            points,
            elevated,
            top_mm,
            free: 0,
        };
        let start = super::Evidence::default();
        // A well-observed occupied cell keeps its top through a frame that
        // sees no elevated point, and stays mostly elevated.
        let occupied = start.fold(&bin(20, 18, 900)).fold(&bin(4, 0, i64::MIN));
        assert_eq!(occupied.points, 24);
        assert_eq!(occupied.elevated, 18);
        assert_eq!(occupied.top_mm, Some(900));
        // A newer elevated frame replaces the top.
        assert_eq!(occupied.fold(&bin(2, 2, 1200)).top_mm, Some(1200));
        // Past the cap, counts halve together (ratio kept, history fades).
        let capped = occupied.fold(&bin(50, 50, 700));
        assert_eq!((capped.points, capped.elevated), (37, 34));
        let huge = start.fold(&bin(u32::MAX, u32::MAX, 1));
        assert!(huge.points <= super::EVIDENCE_CAP);
        assert_eq!(huge.points, huge.elevated);
    }

    use super::*;
    use crate::live::{ANCHOR_MAX_H_ACC_M, AnchorPolicy, LiveSession};
    use serde_json::json;
    use verimap_protocol::live::{LiveIngestEventDto, LiveRejectCode, LiveTrackingDto};
    use verimap_protocol::live_depth::LiveDepthResultDto;

    const SOURCE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
    const T0: u64 = 5_000_000;
    const W: usize = 32;
    const H: usize = 24;
    const F: f64 = 24.0;
    const SCALE: f64 = 2.0;
    const SHIFT: f64 = 0.1;

    fn hello() -> String {
        json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":T0.to_string(),"ua":"test"})
        .to_string()
    }

    fn orientation(seq: u64, t_us: u64, absolute: bool, q: [f64; 4]) -> String {
        json!({"v":1,"kind":"orientation","seq":seq.to_string(),"t_us":t_us.to_string(),
           "absolute":absolute,"quat_xyzw":q})
        .to_string()
    }

    fn gps(seq: u64, t_us: u64) -> String {
        json!({"v":1,"kind":"gps","seq":seq.to_string(),"t_us":t_us.to_string(),
           "fix_unix_ms":(1_765_800_000_000u64 + t_us).to_string(),"lat_deg":38.75,"lon_deg":-98.35,
           "alt_ellipsoid_m":0.0,"h_acc_m":4.0,"v_acc_m":3.92,
           "heading_deg":null,"speed_mps":null})
        .to_string()
    }

    /// Quaternion `[x, y, z, w]` of a rotation matrix given by columns.
    fn quat(c: [[f64; 3]; 3]) -> [f64; 4] {
        let m = |r: usize, k: usize| c[k][r];
        let trace = m(0, 0) + m(1, 1) + m(2, 2);
        if trace > 0.0 {
            let s = (trace + 1.0).sqrt() * 2.0;
            [
                (m(2, 1) - m(1, 2)) / s,
                (m(0, 2) - m(2, 0)) / s,
                (m(1, 0) - m(0, 1)) / s,
                s / 4.0,
            ]
        } else if m(0, 0) > m(1, 1) && m(0, 0) > m(2, 2) {
            let s = (1.0 + m(0, 0) - m(1, 1) - m(2, 2)).sqrt() * 2.0;
            [
                s / 4.0,
                (m(0, 1) + m(1, 0)) / s,
                (m(0, 2) + m(2, 0)) / s,
                (m(2, 1) - m(1, 2)) / s,
            ]
        } else if m(1, 1) > m(2, 2) {
            let s = (1.0 + m(1, 1) - m(0, 0) - m(2, 2)).sqrt() * 2.0;
            [
                (m(0, 1) + m(1, 0)) / s,
                s / 4.0,
                (m(1, 2) + m(2, 1)) / s,
                (m(0, 2) - m(2, 0)) / s,
            ]
        } else {
            let s = (1.0 + m(2, 2) - m(0, 0) - m(1, 1)).sqrt() * 2.0;
            [
                (m(0, 2) + m(2, 0)) / s,
                (m(1, 2) + m(2, 1)) / s,
                s / 4.0,
                (m(1, 0) - m(0, 1)) / s,
            ]
        }
    }

    /// `T_enu_from_device` for a portrait rear camera facing `heading`
    /// (radians clockwise from north) pitched `pitch` radians below level.
    fn device(heading: f64, pitch: f64) -> [f64; 4] {
        let (sh, ch) = heading.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        let forward = [sh * cp, ch * cp, -sp];
        let right = [ch, -sh, 0.0];
        let down = [-sh * sp, -ch * sp, -cp];
        let camera = Quaternion::from_xyzw_array(quat([right, down, forward]));
        // device = camera · (device_from_camera)⁻¹, a half turn about x.
        let half = Quaternion::from_xyzw(1.0, 0.0, 0.0, 0.0).unwrap();
        (camera * half.inverse()).xyzw()
    }

    trait FromArray {
        fn from_xyzw_array(q: [f64; 4]) -> Self;
    }
    impl FromArray for Quaternion {
        fn from_xyzw_array([x, y, z, w]: [f64; 4]) -> Self {
            Quaternion::from_xyzw(x, y, z, w).unwrap()
        }
    }

    /// Scene ENU camera ray of every test pixel (camera depth scales it).
    fn pixel_rays(heading: f64, pitch: f64) -> Vec<[f64; 3]> {
        let q = Quaternion::from_xyzw_array(device(heading, pitch))
            * Quaternion::from_xyzw(1.0, 0.0, 0.0, 0.0).unwrap();
        (0..W * H)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let (u, v) = ((i % W) as f64, (i / W) as f64);
                q.rotate([(u + 0.5 - 16.0) / F, (v + 0.5 - 12.0) / F, 1.0])
                    .unwrap()
            })
            .collect()
    }

    /// Exact relative inverse depth of a room seen from (0, 0, 0): a floor
    /// 1.4 m down and a wall `wall` metres along the heading.
    fn scene(heading: f64, pitch: f64, wall: f64) -> Vec<f64> {
        let (sh, ch) = heading.sin_cos();
        pixel_rays(heading, pitch)
            .into_iter()
            .map(|r| {
                let mut z = f64::INFINITY;
                if r[2] < 0.0 {
                    z = 1.4 / -r[2];
                }
                let along = r[0] * sh + r[1] * ch;
                if along > 0.0 {
                    let zw = wall / along;
                    let height = zw * r[2];
                    if (-1.4..=1.1).contains(&height) && zw < z {
                        z = zw;
                    }
                }
                SCALE / z + SHIFT
            })
            .collect()
    }

    fn frame_json(frame: u64, t_us: u64, values: &[f64]) -> String {
        json!({"v":1,"frame":frame.to_string(),"t_us":t_us.to_string(),
            "t_uncertainty_us":"20000","width":W,"height":H,"fx":F,"fy":F,
            "cx":16.0,"cy":12.0,"fov_assumed":true,"camera_height_m":1.4,
            "inverse_depth":values})
        .to_string()
    }

    fn depth(session: &mut LiveSession, text: &str) -> LiveDepthResultDto {
        match session.push_depth(text) {
            LiveIngestEventDto::Depth(d) => *d,
            other => panic!("{other:?}"),
        }
    }

    fn code(r: &LiveDepthResultDto) -> Option<LiveDepthRejectCode> {
        r.reject.as_ref().map(|r| r.code)
    }

    fn local_session(q: [f64; 4], absolute: bool) -> LiveSession {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let out = s.push_batch(&[hello(), orientation(0, T0 + 100_000, absolute, q)]);
        assert!(matches!(out, LiveIngestEventDto::Batch(_)));
        s
    }

    #[test]
    fn pause_fences_queued_and_delayed_frames_and_requires_fresh_pairing() {
        use super::super::tests::visibility;
        use LiveDepthRejectCode as C;
        let pitch = 30f64.to_radians();
        let q = device(0., pitch);
        let values = scene(0., pitch, 4.5);
        let old = frame_json(1, T0 + 110_000, &values);
        let fresh = frame_json(2, T0 + 200_000, &values);
        for policy in [AnchorPolicy::local(), AnchorPolicy::default()] {
            let mut s = LiveSession::new(policy).unwrap();
            s.push_batch(&[hello(), gps(0, T0), orientation(1, T0 + 100_000, true, q)]);
            let before = s.status().state_hash;
            s.offer_depth(&old);
            assert!(s.offer(&visibility(2, T0 + 120_000, "paused")));
            s.drain();
            assert_eq!(code(&depth(&mut s, &fresh)), Some(C::VisibilityConflict));
            assert!(s.offer(&visibility(3, T0 + 150_000, "resumed")));
            s.drain();
            let LiveIngestEventDto::Depth(queued) = s.drain() else {
                panic!()
            };
            assert_eq!(code(&queued), Some(C::VisibilityConflict));
            assert_eq!(
                code(&depth(&mut s, &frame_json(3, T0 + 170_000, &values))),
                Some(C::VisibilityConflict)
            );
            assert_eq!(s.status().state_hash, before);
            if policy == AnchorPolicy::default() {
                assert_eq!(code(&depth(&mut s, &fresh)), Some(C::NoPose));
                s.push_batch(&[gps(4, T0 + 175_000)]);
            }
            assert_eq!(code(&depth(&mut s, &fresh)), Some(C::NoOrientation));
            s.push_batch(&[orientation(5, T0 + 180_000, true, q)]);
            assert_eq!(code(&depth(&mut s, &old)), Some(C::VisibilityConflict));
            assert_eq!(code(&depth(&mut s, &fresh)), None);
        }
    }

    #[test]
    fn a_room_scan_recovers_scale_and_maps_floor_and_wall() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 150_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&r), None, "{r:?}");
        let fit = r.fit.clone().unwrap();
        assert!((fit.scale - SCALE).abs() < 1e-6, "{fit:?}");
        assert!((fit.shift - SHIFT).abs() < 1e-6, "{fit:?}");
        assert!(fit.relative_rms < 1e-6);
        assert!(fit.inliers < fit.ground_rays, "wall rays were trimmed");
        assert!(fit.fov_assumed);
        assert!(r.points > 0 && r.cells > 0);
        assert_eq!(r.frame, Some(U64String(1)));
        assert_eq!(r.chunks.len(), 2, "cells on both sides of x = 0");
        let cells: Vec<_> = r
            .chunks
            .iter()
            .flat_map(|c| {
                c.cells.iter().map(move |cell| {
                    let i = i64::from(cell.index);
                    (
                        c.origin_x_mm / 1000 + i % 32,
                        c.origin_y_mm / 1000 + i / 32,
                        *cell,
                    )
                })
            })
            .collect();
        // The floor in front is observed empty at ground height.
        let floor = cells.iter().find(|(e, n, _)| (*e, *n) == (0, 2)).unwrap().2;
        assert_eq!((floor.height_mm, floor.occupancy_bp), (-1400, 0));
        // The wall row (4.5 m north) is occupied and stands above the floor.
        let wall: Vec<_> = cells.iter().filter(|(_, n, _)| *n == 4).collect();
        assert!(!wall.is_empty());
        assert!(
            wall.iter()
                .all(|(_, _, c)| c.occupancy_bp >= 3000 && c.height_mm > -1000)
        );
        // Cells west of the origin index from the far edge of chunk −1.
        assert!(
            r.chunks
                .iter()
                .any(|c| c.ix == -1 && c.origin_x_mm == -32_000)
        );
        assert!(r.events >= 2);
        assert_eq!(r.status.counts.depth_accepted, U64String(1));
        assert_eq!(r.status.counts.depth_frames, U64String(1));
        let committed = s.authority().unwrap().store().chunks().count();
        assert_eq!(committed, 2);

        // The same frame again changes nothing.
        let again = depth(
            &mut s,
            &frame_json(2, T0 + 150_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&again), None);
        assert!(again.chunks.is_empty());
        assert_eq!(again.events, 0);
    }

    #[test]
    fn the_depth_slot_keeps_the_latest_frame_and_waits_for_sensors() {
        let pitch = 30f64.to_radians();
        let q = device(0.0, pitch);
        let latest = frame_json(2, T0 + 150_000, &scene(0.0, pitch, 4.5));
        let mut direct = local_session(q, false);
        let expected = depth(&mut direct, &latest);
        let mut s = local_session(q, false);
        s.offer_depth(&frame_json(1, T0 + 140_000, &scene(0.0, pitch, 2.0)));
        s.offer_depth(&latest);
        assert!(s.offer(&orientation(1, T0 + 145_000, false, q)));
        // The queued orientation is processed first; the depth frame waits.
        let LiveIngestEventDto::Batch(batch) = s.drain() else {
            panic!("sensor batch first");
        };
        let inbox = batch.inbox.unwrap();
        assert_eq!(batch.processed, 1);
        assert!(inbox.depth_pending && s.has_pending());
        let LiveIngestEventDto::Depth(got) = s.drain() else {
            panic!("depth next");
        };
        let inbox = got.inbox.clone().unwrap();
        let counts = (
            inbox.depth_offered.0,
            inbox.depth_drained.0,
            inbox.depth_superseded.0,
        );
        assert_eq!(counts, (2, 1, 1));
        assert!(!inbox.depth_pending && !s.has_pending());
        // Only the latest frame was fitted, exactly as push_depth fits it.
        assert_eq!(got.frame, Some(U64String(2)));
        assert_eq!(
            (&got.fit, got.cells, got.events),
            (&expected.fit, expected.cells, expected.events)
        );
        assert_eq!(got.chunks, expected.chunks);
        assert!(expected.inbox.is_none());
    }

    #[test]
    fn facing_south_maps_negative_coordinates() {
        let pitch = 35f64.to_radians();
        let heading = std::f64::consts::PI;
        let mut s = local_session(device(heading, pitch), false);
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 100_000, &scene(heading, pitch, 3.5)),
        );
        assert_eq!(code(&r), None, "{r:?}");
        assert!(r.chunks.iter().all(|c| c.iy == -1));
        assert!(
            r.chunks
                .iter()
                .flat_map(|c| &c.cells)
                .any(|c| c.occupancy_bp > 0)
        );
    }

    #[test]
    fn frames_without_the_needed_context_are_refused_without_effect() {
        let pitch = 30f64.to_radians();
        let values = scene(0.0, pitch, 4.5);
        // Invalid JSON.
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        let r = depth(&mut s, "{}");
        assert_eq!(code(&r), Some(LiveDepthRejectCode::Malformed));
        assert_eq!(r.frame, None);
        // No hello.
        let r = depth(&mut s, &frame_json(1, T0, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::NoHello));
        // Before the hello.
        assert!(matches!(
            s.push_batch(&[hello()]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 - 1, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::BeforeHello));
        assert_eq!(r.reject.unwrap().field.as_deref(), Some("t_us"));
        // Local mode with no sample yet has no pose.
        let r = depth(&mut s, &frame_json(1, T0 + 1, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::NoPose));
        // A pose but no orientation near the frame.
        let q = device(0.0, pitch);
        assert!(matches!(
            s.push_batch(&[orientation(0, T0 + 100_000, false, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 100_000 + 300_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::NoOrientation));
        // Looking up at the ceiling: no ground rays.
        let up = device(0.0, -40f64.to_radians());
        assert!(matches!(
            s.push_batch(&[orientation(1, T0 + 200_000, false, up)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 200_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::FewGroundRays));
        // Flat inverse depth has no positive scale.
        assert!(matches!(
            s.push_batch(&[orientation(2, T0 + 300_000, false, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 300_000, &vec![1.0; W * H]));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::FitFailed));
        // Noise has no consistent fit.
        let noise: Vec<f64> = (0..W * H)
            .map(|i| {
                #[allow(clippy::cast_precision_loss)]
                let x = ((i * 7919) % 101) as f64;
                x / 10.0
            })
            .collect();
        let r = depth(&mut s, &frame_json(1, T0 + 300_000, &noise));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::FitFailed));
        let status = s.status();
        assert_eq!(status.counts.depth_rejected, U64String(8));
        assert_eq!(status.counts.depth_accepted, U64String(0));
        assert_eq!(s.authority().unwrap().store().chunks().count(), 0);
    }

    #[test]
    fn delayed_depth_uses_the_frame_rotation_and_closest_fix() {
        let pitch = 30f64.to_radians();
        let frame = frame_json(1, T0 + 150_000, &scene(0.0, pitch, 4.5));
        let scan = |later: &[String]| {
            let mut s = LiveSession::new(AnchorPolicy::default()).unwrap();
            s.push_batch(&[
                hello(),
                gps(0, T0 + 100_000),
                json!({"v":1,"kind":"screen","seq":"1","t_us":(T0+110_000).to_string(),"angle_deg":0}).to_string(),
                orientation(2, T0 + 150_000, true, device(0.0, pitch)),
            ]);
            if !later.is_empty() {
                s.push_batch(later);
                assert_eq!(s.poses().len(), 2);
                assert_eq!(s.newest_screen.unwrap().1, 90);
            }
            let result = depth(&mut s, &frame);
            assert_eq!(code(&result), None);
            assert!(result.cells > 0);
            serde_json::to_value(result.chunks).unwrap()
        };
        let reference = scan(&[]);
        for gap in [200_000, 1_000_000, 3_000_000] {
            let moved = gps(4, T0 + gap).replace("-98.35", "-98.3499");
            assert_eq!(reference, scan(&[
                json!({"v":1,"kind":"screen","seq":"3","t_us":(T0+175_000).to_string(),"angle_deg":90}).to_string(),
                moved,
                // A late screen packet must not override the in-order history.
                json!({"v":1,"kind":"screen","seq":"5","t_us":(T0+120_000).to_string(),"angle_deg":180}).to_string(),
            ]));
        }
    }

    #[test]
    fn gps_mode_needs_an_absolute_orientation_and_a_recent_pose() {
        let pitch = 30f64.to_radians();
        let q = device(0.0, pitch);
        let values = scene(0.0, pitch, 4.5);
        let mut s = LiveSession::new(AnchorPolicy::FirstFix {
            max_h_acc_m: ANCHOR_MAX_H_ACC_M,
        })
        .unwrap();
        assert!(matches!(
            s.push_batch(&[hello(), orientation(0, T0 + 100_000, false, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 100_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::NoPose), "no anchor yet");
        assert!(matches!(
            s.push_batch(&[gps(1, T0 + 100_000)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 100_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::RelativeOrientation));
        assert!(matches!(
            s.push_batch(&[orientation(2, T0 + 150_000, true, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(1, T0 + 150_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        // A frame 2 s after the newest fix has no recent pose.
        assert!(matches!(
            s.push_batch(&[orientation(3, T0 + 2_200_000, true, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(&mut s, &frame_json(2, T0 + 2_200_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::NoPose));
    }

    #[test]
    fn a_full_journal_stops_before_any_chunk_is_committed() {
        let pitch = 30f64.to_radians();
        let q = device(0.0, pitch);
        let mut s = LiveSession::with_journal_limit(AnchorPolicy::local(), 2).unwrap();
        assert!(matches!(
            s.push_batch(&[hello(), orientation(0, T0 + 100_000, false, q)]),
            LiveIngestEventDto::Batch(_)
        ));
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 150_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&r), Some(LiveDepthRejectCode::Stopped));
        assert_eq!(r.stopped, Some(LiveRejectCode::JournalFull));
        assert_eq!(r.events, 0);
        assert!(r.chunks.is_empty() && r.points == 0);
        assert_eq!(s.authority().unwrap().store().chunks().count(), 0);
        let r = depth(
            &mut s,
            &frame_json(2, T0 + 150_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&r), Some(LiveDepthRejectCode::Stopped));
    }

    #[test]
    fn far_rays_late_orientations_and_points_outside_the_site_are_skipped() {
        // A shallow pitch: some ground rays hit beyond 8 m, the top of the
        // image sees nothing (far), and a late orientation is ignored.
        let pitch = 12f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let wrong = device(1.0, -0.5);
        assert!(matches!(
            s.push_batch(&[orientation(1, T0 + 50_000, false, wrong)]),
            LiveIngestEventDto::Batch(_)
        ));
        // One pixel nearer than 0.3 m (top left, not a ground ray).
        let mut values = scene(0.0, pitch, 30.0);
        values[0] = 1000.0;
        let r = depth(&mut s, &frame_json(1, T0 + 60_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        assert!(r.points > 0 && (r.points as usize) < W * H);
        let fit = r.fit.unwrap();
        assert!(
            (fit.scale - SCALE).abs() < 1e-6,
            "the late orientation was not used"
        );
        // A 3 m camera height puts the shallow ground rays beyond 8 m.
        let tall = frame_json(2, T0 + 60_000, &values)
            .replace("\"camera_height_m\":1.4", "\"camera_height_m\":3.0");
        assert!(tall.contains("3.0"));
        let r = depth(&mut s, &tall);
        let tall_rays = r.fit.map_or(0, |f| f.ground_rays);
        assert!(
            tall_rays < fit.ground_rays,
            "{tall_rays} vs {}",
            fit.ground_rays
        );

        // A GPS pose 996 m east of the anchor, facing east: most points fall
        // outside the ±1 km site and are skipped, never refused.
        let pitch = 30f64.to_radians();
        let east = std::f64::consts::FRAC_PI_2;
        let q = device(east, pitch);
        let mut s = LiveSession::new(AnchorPolicy::default()).unwrap();
        let near_edge = gps(2, T0 + 200_000).replace("-98.35", "-98.33854");
        let out = s.push_batch(&[
            hello(),
            gps(1, T0 + 100_000),
            near_edge.clone(),
            orientation(3, T0 + 200_000, true, q),
        ]);
        let LiveIngestEventDto::Batch(b) = out else {
            panic!("{out:?}")
        };
        assert_eq!(b.poses.len(), 2, "{near_edge} {b:?}");
        let x_mm = s.poses().last().unwrap().position.x_mm;
        assert!((993_000..999_000).contains(&x_mm), "{x_mm}");
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 200_000, &scene(east, pitch, 50.0)),
        );
        assert_eq!(code(&r), None, "{r:?}");
        assert!(r.points > 0);
        assert!(r.chunks.iter().all(|c| c.origin_x_mm < 1_000_000));
    }

    fn marched(from: [i64; 3], to: [i64; 3]) -> Vec<((i64, i64), i64)> {
        let mut cells = Vec::new();
        march(from, to, |cell, low| cells.push((cell, low)));
        cells
    }

    #[test]
    fn marching_visits_cells_before_the_endpoint_in_integer_mm() {
        // Across the chunk boundary at x = 32 m, descending: the lowest z in
        // each cell is where the ray leaves it; the endpoint cell is skipped.
        assert_eq!(
            marched([30_500, 100, 1000], [33_500, 100, -2000]),
            vec![((30, 0), 500), ((31, 0), -500), ((32, 0), -1500)]
        );
        // Negative coordinates index by floor: x = −0.5 m is cell −1, and the
        // march west from 0.5 m crosses x = 0 into cells −1 and −2.
        assert_eq!(
            marched([500, -500, 0], [-2_500, -500, 0]),
            vec![((0, -1), 0), ((-1, -1), 0), ((-2, -1), 0)]
        );
        // Ending exactly on a boundary going west stays out of the cell
        // beyond it: x = 1 m belongs to cell 1, the endpoint's cell.
        assert_eq!(marched([3_500, 0, 0], [1_000, 0, 0]).len(), 2);
        // An exact corner steps diagonally instead of touching either side.
        assert_eq!(
            marched([500, 500, 0], [2_500, 2_500, 0]),
            vec![((0, 0), 0), ((1, 1), 0)]
        );
        // Off a corner, the ray goes 4-connected in crossing order.
        assert_eq!(
            marched([-500, 500, 0], [1_500, -1_200, 0])
                .iter()
                .map(|c| c.0)
                .collect::<Vec<_>>(),
            vec![(-1, 0), (0, 0), (0, -1), (1, -1)]
        );
        // Ascending: the lowest point is where the ray enters.
        assert_eq!(
            marched([0, 0, 0], [0, 2_000, 1_000]),
            vec![((0, 0), 0), ((0, 1), 500)]
        );
        // Heading south from a grid line skips only the zero-length start.
        assert_eq!(
            marched([0, 0, 0], [0, -2_500, 0]),
            vec![((0, -1), 0), ((0, -2), 0)]
        );
        // Same cell, or a segment too long to bound: nothing.
        assert!(marched([100, 100, 0], [900, 900, -50]).is_empty());
        assert!(marched([0, 0, 0], [20_000, 0, 0]).is_empty());
        assert!(marched([0, 0, 0], [0, 0, 20_000]).is_empty());
    }

    #[test]
    fn free_space_is_bounded_per_frame_and_judged_against_the_fused_top() {
        let bounds =
            SceneBounds::new((-10_000, 10_000), (-10_000, 10_000), (-5_000, 5_000)).unwrap();
        let camera = ScenePoint::new(500, 500, 0).unwrap();
        let ends = |n: usize| vec![[4_500, 500, -1_400]; n];
        let none = BTreeMap::new();
        let run = |ends: &[[i64; 3]], evidence: &BTreeMap<(i64, i64), Evidence>| {
            let mut bins = BTreeMap::new();
            let rays = free_space(&bounds, &camera, ends, -1_400, evidence, &mut bins);
            let free: BTreeMap<_, _> = bins
                .iter()
                .map(|(k, b): (&(i64, i64), &Bin)| (*k, b.free))
                .collect();
            (rays, free)
        };
        // The budget strides large frames evenly and marches all of a small one.
        assert_eq!(run(&ends(FREE_RAY_BUDGET), &none).0, FREE_RAY_BUDGET);
        let odd = FREE_RAY_BUDGET + 1;
        assert_eq!(run(&ends(odd), &none).0, odd.div_ceil(2), "stride 2");
        assert_eq!(run(&ends(3 * FREE_RAY_BUDGET), &none).0, FREE_RAY_BUDGET);
        assert!(run(&ends(4096), &none).0 <= FREE_RAY_BUDGET);
        // A ray from 1.4 m to the floor 4 m away is within 0.25 m of the
        // floor (−1150 mm) only in its last traversed cell (lowest −1225 mm):
        // only that unknown cell gets votes, never the endpoint's cell.
        let (_, free) = run(&ends(3), &none);
        assert_eq!(free, BTreeMap::from([((3, 0), 3)]));
        // A fused obstacle top above the ray is contradicted.
        let wall = Evidence {
            points: 40,
            elevated: 30,
            top_mm: Some(1_100),
        };
        let (_, free) = run(&ends(3), &BTreeMap::from([((2, 0), wall)]));
        assert_eq!(free, BTreeMap::from([((2, 0), 3), ((3, 0), 3)]));
        // A top below the ray is not, and faded elevation uses the floor rule.
        let low = Evidence {
            top_mm: Some(-1_300),
            ..wall
        };
        let faded = Evidence {
            elevated: 0,
            ..wall
        };
        let (_, free) = run(&ends(3), &BTreeMap::from([((2, 0), low), ((1, 0), faded)]));
        assert_eq!(free, BTreeMap::from([((3, 0), 3)]));
        // Shorter rays skim the floor in an earlier cell (lowest −1167 mm).
        let (_, free) = run(&[[3_500, 500, -1_400]; 2], &none);
        assert_eq!(free, BTreeMap::from([((2, 0), 2)]));
        // A camera outside the site marches nothing.
        let outside = ScenePoint::new(50_000, 0, 0).unwrap();
        let mut bins = BTreeMap::new();
        assert_eq!(
            free_space(&bounds, &outside, &ends(3), -1_400, &none, &mut bins),
            0
        );
        // Votes are capped per cell and frame, then fold as empty points.
        let bin = Bin {
            free: 1000,
            ..Bin::empty()
        };
        assert!(bin.counts());
        assert_eq!(wall.fold(&bin).points, 40 + MAX_FREE_PER_CELL);
        assert!(
            !Bin {
                free: 1,
                ..Bin::empty()
            }
            .counts()
        );
        // The frame's own elevated hit in the cell overrides its free votes.
        let seen = Bin {
            points: 1,
            elevated: 1,
            top_mm: 900,
            free: 10,
        };
        assert!(!seen.counts());
        assert_eq!(wall.fold(&seen).points, 41);
    }

    #[test]
    fn horizontal_rays_ignore_stale_tops_in_observed_empty_cells() {
        let bounds =
            SceneBounds::new((-10_000, 10_000), (-10_000, 10_000), (-5_000, 5_000)).unwrap();
        let camera = ScenePoint::new(500, 500, 0).unwrap();
        let empty = Evidence {
            points: 40,
            elevated: 10,
            top_mm: Some(1_100),
        };
        let occupied = Evidence {
            elevated: 12,
            ..empty
        };
        let evidence = BTreeMap::from([((1, 0), empty), ((2, 0), occupied)]);
        let mut bins = Bins::new();
        free_space(
            &bounds,
            &camera,
            &[[3_500, 500, 0]; 16],
            -1_400,
            &evidence,
            &mut bins,
        );
        // The same rays contradict the top at exactly 30% occupancy.
        assert_eq!(bins[&(2, 0)].free_votes(), 16);
        let after = bins.get(&(1, 0)).map_or(empty, |bin| empty.fold(bin));
        let seen = after.fold(&Bin {
            points: 5,
            elevated: 5,
            top_mm: 900,
            free: 0,
        });
        assert_eq!((seen.elevated, seen.points), (15, 45));
    }

    /// The test scene with every pixel whose floor hit lands in `cell`
    /// (east, north metres) set to "nothing in range".
    fn masked(heading: f64, pitch: f64, wall: f64, cell: (i64, i64)) -> Vec<f64> {
        let far = SCALE / 100.0 + SHIFT;
        let mut values = scene(heading, pitch, wall);
        for (value, r) in values.iter_mut().zip(pixel_rays(heading, pitch)) {
            if r[2] < 0.0 {
                let z = 1.4 / -r[2];
                #[allow(clippy::cast_possible_truncation)]
                let hit = ((z * r[0]).floor() as i64, (z * r[1]).floor() as i64);
                if hit == cell {
                    *value = far;
                }
            }
        }
        values
    }

    fn cell_at(s: &LiveSession, east: i64, north: i64) -> Cell {
        let id = ChunkId::containing(east * 1000, north * 1000).unwrap();
        let index = usize::try_from(north.rem_euclid(EDGE)).unwrap() * CHUNK_EDGE
            + usize::try_from(east.rem_euclid(EDGE)).unwrap();
        s.authority()
            .unwrap()
            .store()
            .chunk(&id)
            .map_or(Cell::unknown(), |(_, c)| c.cells()[index])
    }

    #[test]
    fn a_traversed_cell_never_hit_becomes_observed_empty() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let values = masked(0.0, pitch, 4.5, (0, 2));
        let r = depth(&mut s, &frame_json(1, T0 + 150_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        let cell = cell_at(&s, 0, 2);
        assert!(cell.is_known(), "low rays to the cells beyond observe it");
        assert_eq!((cell.height_mm(), cell.occupancy_bp()), (-1400, 0));
        // Nothing beyond the endpoints: past the wall stays unknown.
        assert!(!cell_at(&s, 0, 5).is_known());
        // Its fused evidence is free votes only.
        assert!(
            s.depth_evidence
                .get(&(0, 2))
                .is_some_and(|e| e.elevated == 0)
        );
    }

    #[test]
    fn looking_south_does_not_clear_an_obstacle_just_north_of_the_camera() {
        let pitch = 20f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let mut north = scene(0.0, pitch, 4.5);
        // Twelve hits half a metre ahead, just above camera height.
        north[16..28].fill(SCALE / 0.5 + SHIFT);
        let r = depth(&mut s, &frame_json(1, T0 + 100_000, &north));
        assert_eq!(code(&r), None, "{r:?}");
        let obstacle = cell_at(&s, 0, 0);
        assert_eq!(obstacle.occupancy_bp(), 10_000);
        assert!(obstacle.height_mm() > 0);

        let heading = std::f64::consts::PI;
        let t = T0 + 500_000;
        s.push_batch(&[orientation(1, t, false, device(heading, pitch))]);
        let south = scene(heading, pitch, 4.5);
        for frame in 2..=3 {
            let r = depth(&mut s, &frame_json(frame, t, &south));
            assert_eq!(code(&r), None, "{r:?}");
            assert_eq!(cell_at(&s, 0, 0), obstacle);
        }
    }

    #[test]
    fn a_moved_obstacle_fades_to_observed_empty() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 150_000, &scene(0.0, pitch, 2.5)),
        );
        assert_eq!(code(&r), None, "{r:?}");
        assert!(
            cell_at(&s, 0, 2).occupancy_bp() >= 3000,
            "the wall at 2.5 m"
        );
        // The wall moves to 4.5 m. Its old cell's floor is never hit (masked),
        // so only rays passing through it say it is now free.
        let moved = masked(0.0, pitch, 4.5, (0, 2));
        let mut frames = 0;
        while cell_at(&s, 0, 2).occupancy_bp() > 0 {
            frames += 1;
            assert!(frames <= 8, "{:?}", s.depth_evidence.get(&(0, 2)));
            let r = depth(&mut s, &frame_json(1 + frames, T0 + 150_000, &moved));
            assert_eq!(code(&r), None, "{r:?}");
        }
        assert!(frames > 1, "one frame does not flip a well-observed cell");
        assert_eq!(cell_at(&s, 0, 2).height_mm(), -1400);
        assert!(
            cell_at(&s, 0, 4).occupancy_bp() >= 3000,
            "the wall's new cell"
        );
    }

    #[test]
    fn helpers_and_conversions() {
        assert!(matches!(
            Refusal::from(Stop(LiveRejectCode::SceneRefused)),
            Refusal::Stop(LiveRejectCode::SceneRefused)
        ));
        assert!(metres_mm(1.0e13).is_err());
        assert_eq!(usize::try_from(EDGE).unwrap(), CHUNK_EDGE);
        assert_eq!(metres_mm(-1.4).ok(), Some(-1400));
        assert!(matches!(
            metres_mm(f64::NAN),
            Err(Refusal::Reject(
                LiveDepthRejectCode::SceneRefused,
                Some("height")
            ))
        ));
        let scene = |r: Refusal| matches!(r, Refusal::Reject(LiveDepthRejectCode::SceneRefused, _));
        assert!(scene(DomainError::OutOfRange { field: "x" }.into()));
        assert!(scene(
            Quaternion::from_xyzw(0.0, 0.0, 0.0, 0.0)
                .unwrap_err()
                .into()
        ));
        assert!(scene(u8::try_from(300i32).unwrap_err().into()));
        assert!(matches!(
            Refusal::from(CommandError::JournalFull { limit: 1 }),
            Refusal::Stop(LiveRejectCode::JournalFull)
        ));
        assert!(scene(
            CommandError::Invalid(DomainError::OutOfRange { field: "x" }).into()
        ));
        assert!(least_squares(&[(1.0, 2.0), (1.0, 3.0)]).is_none());
        assert!(trimmed_fit(&[(1.0, 2.0), (1.0, 3.0)]).is_none());
        let flat = trimmed_fit(&[(1.0, 2.0), (2.0, 2.0), (3.0, 2.0)]).unwrap();
        assert!(flat.relative_rms.is_infinite());
        assert_eq!(saturate(usize::MAX), u32::MAX);
    }

    fn relative(seq: u64, t_us: u64, tracking: &str, reset: bool, x: Option<f64>) -> String {
        let (p, q, s) = match x {
            Some(x) => (
                json!([x, 0.0, 0.0]),
                json!([0.0, 0.0, 0.0, 1.0]),
                json!(0.05),
            ),
            None => (json!(null), json!(null), json!(null)),
        };
        json!({"v":1,"kind":"relative_pose","source":"desktop-vio:test","seq":seq.to_string(),
           "t_us":t_us.to_string(),"tracking":tracking,"reset":reset,
           "position_m":p,"quat_xyzw":q,"sigma_m":s})
        .to_string()
    }

    #[test]
    fn refused_recovery_keeps_depth_blocked() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        s.push_batch(&[
            relative(0, T0 + 110_000, "tracking", false, Some(0.0)),
            relative(1, T0 + 120_000, "lost", false, None),
            relative(2, T0 + 130_000, "tracking", false, Some(1500.0)),
        ]);
        assert_eq!(s.status().counts.pose_rejected, U64String(1));
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 140_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&r), Some(LiveDepthRejectCode::TrackingLost));
        assert_eq!(r.cells, 0);
        assert_eq!(s.status().relative.unwrap().tracking, LiveTrackingDto::Lost);
    }

    #[test]
    fn delayed_depth_cannot_use_a_closer_pose_after_loss() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        s.push_batch(&[relative(0, T0 + 110_000, "tracking", false, Some(0.0))]);
        let frame = frame_json(1, T0 + 190_000, &scene(0.0, pitch, 4.5));
        let before = depth(&mut s.clone(), &frame);
        assert!(before.cells > 0);
        s.push_batch(&[
            relative(1, T0 + 200_000, "lost", false, None),
            relative(2, T0 + 210_000, "tracking", false, Some(5.0)),
        ]);
        let delayed = depth(&mut s, &frame);
        assert_eq!(delayed.chunks, before.chunks);
    }

    #[test]
    fn gps_depth_ignores_relative_tracking_loss() {
        let pitch = 30f64.to_radians();
        let mut s = LiveSession::new(AnchorPolicy::default()).unwrap();
        s.push_batch(&[
            hello(),
            gps(0, T0 + 100_000),
            orientation(1, T0 + 110_000, true, device(0.0, pitch)),
            relative(0, T0 + 120_000, "lost", false, None),
        ]);
        let r = depth(
            &mut s,
            &frame_json(1, T0 + 130_000, &scene(0.0, pitch, 4.5)),
        );
        assert_eq!(code(&r), None);
        assert!(r.cells > 0);
    }

    #[test]
    fn repeated_loss_does_not_expire_the_start_of_the_loss() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let start = T0 + 120_000;
        for i in 0..=crate::live::HISTORY_LIMIT as u64 {
            s.push_batch(&[relative(i, start + i, "lost", false, None)]);
        }
        let r = depth(&mut s, &frame_json(1, start, &scene(0.0, pitch, 4.5)));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::TrackingLost));
    }

    #[test]
    fn expired_tracking_context_is_not_an_assumed_position() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let start = T0 + 120_000;
        for i in 0..crate::live::HISTORY_LIMIT as u64 {
            s.push_batch(&[
                relative(2 * i, start + 2 * i, "lost", false, None),
                relative(2 * i + 1, start + 2 * i + 1, "tracking", false, Some(0.0)),
            ]);
        }
        let frame = frame_json(1, start, &scene(0.0, pitch, 4.5));
        assert_eq!(
            code(&depth(&mut s, &frame)),
            Some(LiveDepthRejectCode::NoPose)
        );
        assert_eq!(
            s.relative.as_ref().unwrap().history.len(),
            crate::live::HISTORY_LIMIT
        );
    }

    #[test]
    fn depth_frames_during_tracking_loss_are_refused() {
        let pitch = 30f64.to_radians();
        let mut s = local_session(device(0.0, pitch), false);
        let values = scene(0.0, pitch, 4.5);
        s.push_batch(&[relative(0, T0 + 120_000, "tracking", false, Some(0.0))]);
        let r = depth(&mut s, &frame_json(1, T0 + 130_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        s.push_batch(&[relative(1, T0 + 140_000, "lost", false, None)]);
        let r = depth(&mut s, &frame_json(2, T0 + 150_000, &values));
        assert_eq!(code(&r), Some(LiveDepthRejectCode::TrackingLost));
        // A frame captured before the loss still uses its capture-time pose.
        let r = depth(&mut s, &frame_json(3, T0 + 135_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        s.push_batch(&[relative(2, T0 + 160_000, "tracking", true, Some(7.0))]);
        let r = depth(&mut s, &frame_json(4, T0 + 170_000, &values));
        assert_eq!(code(&r), None, "{r:?}");
        assert_eq!(s.status().counts.depth_rejected, U64String(1));
    }

    #[test]
    fn a_pause_fences_relative_poses_and_depth_skips_pre_pause_ones() {
        use super::super::tests::visibility;
        use LiveDepthRejectCode as C;
        let pitch = 30f64.to_radians();
        let q = device(0.0, pitch);
        let values = scene(0.0, pitch, 4.5);
        let mut s = local_session(q, false);
        s.push_batch(&[
            relative(0, T0 + 110_000, "tracking", false, Some(1.0)),
            visibility(1, T0 + 120_000, "paused"),
        ]);
        let rejected = |s: &mut LiveSession, line: String| {
            let before = s.status();
            let LiveIngestEventDto::Batch(b) = s.push_batch(&[line]) else {
                panic!()
            };
            assert_eq!(b.rejects.len(), 1, "{b:?}");
            assert_eq!(b.rejects[0].code, LiveRejectCode::VisibilityConflict);
            assert_eq!(b.rejects[0].field.as_deref(), Some("t_us"));
            let after = s.status();
            assert_eq!(after.state_hash, before.state_hash);
            assert_eq!(after.relative, before.relative);
        };
        // While hidden no frame is captured, so no pose can measure one.
        rejected(
            &mut s,
            relative(1, T0 + 130_000, "tracking", false, Some(1.1)),
        );
        s.push_batch(&[
            visibility(2, T0 + 150_000, "resumed"),
            orientation(3, T0 + 160_000, false, q),
        ]);
        // Stamped at or before resume: possibly from before the pause.
        rejected(
            &mut s,
            relative(1, T0 + 140_000, "tracking", false, Some(1.1)),
        );
        rejected(
            &mut s,
            relative(1, T0 + 150_000, "tracking", false, Some(1.1)),
        );
        // Neither the pre-pause relative pose nor the assumed origin it
        // moved away from places a frame captured after resume.
        let frame = frame_json(1, T0 + 180_000, &values);
        assert_eq!(code(&depth(&mut s, &frame)), Some(C::NoPose));
        s.push_batch(&[relative(1, T0 + 175_000, "tracking", false, Some(1.5))]);
        assert_eq!(s.status().relative.unwrap().poses, U64String(2));
        let r = depth(&mut s, &frame);
        assert_eq!(code(&r), None, "{r:?}");
        assert!(r.cells > 0);
    }
}
