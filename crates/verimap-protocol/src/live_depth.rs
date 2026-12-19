//! Desktop depth frames for a live session, version 1. See
//! docs/live-depth-map.md and ADR 0004.
//!
//! The desktop runs a relative monocular depth model on decoded phone video
//! and sends a small pooled grid of RELATIVE inverse depth (unknown scale and
//! shift) with the frame's estimated `phone-perf` time and pinhole
//! intrinsics at grid resolution. The core, not the browser, recovers scale
//! from a ground plane and decides what reaches the map. Every field is
//! validated here before any state changes.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::U64String;
use crate::live::{LiveInboxDto, LiveRejectCode, LiveStatusDto};

/// Depth frame contract major version.
pub const LIVE_DEPTH_VERSION: u64 = 1;
/// Largest accepted depth frame, bytes, checked before parsing.
pub const LIVE_DEPTH_MAX_BYTES: usize = 128 * 1024;
/// Smallest grid side, pixels.
pub const LIVE_DEPTH_MIN_SIDE: u32 = 8;
/// Largest grid side, pixels.
pub const LIVE_DEPTH_MAX_SIDE: u32 = 64;
/// Camera height above the ground plane, metres: accepted range.
pub const LIVE_DEPTH_HEIGHT_RANGE_M: (f64, f64) = (0.3, 3.0);
/// Largest accepted clock-mapping uncertainty, microseconds.
pub const LIVE_DEPTH_MAX_T_UNCERTAINTY_US: u64 = 1_000_000;
/// Largest accepted magnitude of one relative inverse-depth value.
pub const LIVE_DEPTH_MAX_VALUE: f64 = 1.0e6;

/// One pooled relative depth frame (desktop → core).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveDepthFrameDto {
    /// Contract major version; must be 1.
    #[schemars(range(min = 1, max = 1))]
    pub v: u64,
    /// Desktop depth frame counter, for provenance.
    pub frame: U64String,
    /// Estimated `phone-perf` microseconds of the exposure.
    pub t_us: U64String,
    /// Uncertainty of that estimate, microseconds (at most 1 s).
    pub t_uncertainty_us: U64String,
    /// Grid width, pixels (8–64).
    #[schemars(range(min = 8, max = 64))]
    pub width: u32,
    /// Grid height, pixels (8–64).
    #[schemars(range(min = 8, max = 64))]
    pub height: u32,
    /// Focal length along x, grid pixels.
    pub fx: f64,
    /// Focal length along y, grid pixels.
    pub fy: f64,
    /// Principal point x, grid pixels from the left edge.
    pub cx: f64,
    /// Principal point y, grid pixels from the top edge.
    pub cy: f64,
    /// True when the field of view was not calibrated and a default was used.
    pub fov_assumed: bool,
    /// Declared camera height above the ground plane, metres (0.3–3).
    pub camera_height_m: f64,
    /// Row-major relative inverse depth, `width × height` values; larger is
    /// nearer. Not metres.
    pub inverse_depth: Vec<f64>,
}

/// A validated depth frame.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveDepthFrame {
    /// Desktop frame counter.
    pub frame: u64,
    /// `phone-perf` microseconds.
    pub t_us: u64,
    /// Clock-mapping uncertainty, microseconds.
    pub t_uncertainty_us: u64,
    /// Grid width.
    pub width: usize,
    /// Grid height.
    pub height: usize,
    /// Intrinsics `[fx, fy, cx, cy]`, grid pixels.
    pub intrinsics: [f64; 4],
    /// Whether the field of view was assumed.
    pub fov_assumed: bool,
    /// Camera height, metres.
    pub camera_height_m: f64,
    /// Row-major relative inverse depth.
    pub inverse_depth: Vec<f64>,
}

/// Why a depth frame was refused or produced no map change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveDepthRejectCode {
    /// Frame over the byte limit.
    TooLarge,
    /// Not a well-formed depth frame.
    Malformed,
    /// Contract major version other than 1.
    UnsupportedVersion,
    /// A value outside its documented range.
    OutOfRange,
    /// No sensor hello yet, so there is no scene clock.
    NoHello,
    /// `t_us` earlier than the hello's.
    BeforeHello,
    /// Paused, or capture could precede the latest resume.
    VisibilityConflict,
    /// No admitted pose (GPS mode before a good fix), or the newest GPS
    /// pose is more than 2 s from the frame.
    NoPose,
    /// No orientation within 250 ms of the frame.
    NoOrientation,
    /// The relative pose producer reported tracking lost at the frame's
    /// capture time; no pose is assumed across the loss.
    TrackingLost,
    /// GPS mode needs an absolute (compass) orientation.
    RelativeOrientation,
    /// Too few rays look down at the ground plane within range.
    FewGroundRays,
    /// The ground-plane scale fit failed its checks.
    FitFailed,
    /// The session has stopped (journal full or refused clock).
    Stopped,
    /// The scene refused a chunk.
    SceneRefused,
}

/// A refused depth frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveDepthRejectDto {
    /// Why.
    pub code: LiveDepthRejectCode,
    /// Offending field, when known.
    pub field: Option<String>,
}

/// Parse failure for a depth frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDepthParseError {
    /// Over [`LIVE_DEPTH_MAX_BYTES`].
    TooLarge,
    /// Malformed JSON or shape.
    Malformed,
    /// Version other than 1.
    UnsupportedVersion,
    /// A value outside its range.
    OutOfRange {
        /// The field.
        field: &'static str,
    },
}

impl LiveDepthParseError {
    /// The wire reject.
    pub fn reject(self) -> LiveDepthRejectDto {
        let (code, field) = match self {
            Self::TooLarge => (LiveDepthRejectCode::TooLarge, None),
            Self::Malformed => (LiveDepthRejectCode::Malformed, None),
            Self::UnsupportedVersion => (LiveDepthRejectCode::UnsupportedVersion, Some("v")),
            Self::OutOfRange { field } => (LiveDepthRejectCode::OutOfRange, Some(field)),
        };
        LiveDepthRejectDto {
            code,
            field: field.map(str::to_owned),
        }
    }
}

/// Parses and validates one depth frame.
pub fn parse_live_depth(text: &str) -> Result<LiveDepthFrame, LiveDepthParseError> {
    if text.len() > LIVE_DEPTH_MAX_BYTES {
        return Err(LiveDepthParseError::TooLarge);
    }
    let dto: LiveDepthFrameDto =
        serde_json::from_str(text).map_err(|_| LiveDepthParseError::Malformed)?;
    if dto.v != LIVE_DEPTH_VERSION {
        return Err(LiveDepthParseError::UnsupportedVersion);
    }
    let range = |field, ok: bool| {
        if ok {
            Ok(())
        } else {
            Err(LiveDepthParseError::OutOfRange { field })
        }
    };
    let side = LIVE_DEPTH_MIN_SIDE..=LIVE_DEPTH_MAX_SIDE;
    range("width", side.contains(&dto.width))?;
    range("height", side.contains(&dto.height))?;
    let (width, height) = (dto.width as usize, dto.height as usize);
    range("inverse_depth", dto.inverse_depth.len() == width * height)?;
    range(
        "inverse_depth",
        dto.inverse_depth
            .iter()
            .all(|v| v.abs() <= LIVE_DEPTH_MAX_VALUE),
    )?;
    let longest = f64::from(dto.width.max(dto.height));
    // Comparisons also reject NaN and infinity (JSON cannot carry them).
    let focal = |f: f64| f > 0.0 && f <= 100.0 * longest;
    range("fx", focal(dto.fx))?;
    range("fy", focal(dto.fy))?;
    range("cx", (0.0..=f64::from(dto.width)).contains(&dto.cx))?;
    range("cy", (0.0..=f64::from(dto.height)).contains(&dto.cy))?;
    let (low, high) = LIVE_DEPTH_HEIGHT_RANGE_M;
    range(
        "camera_height_m",
        (low..=high).contains(&dto.camera_height_m),
    )?;
    range(
        "t_uncertainty_us",
        dto.t_uncertainty_us.0 <= LIVE_DEPTH_MAX_T_UNCERTAINTY_US,
    )?;
    Ok(LiveDepthFrame {
        frame: dto.frame.0,
        t_us: dto.t_us.0,
        t_uncertainty_us: dto.t_uncertainty_us.0,
        width,
        height,
        intrinsics: [dto.fx, dto.fy, dto.cx, dto.cy],
        fov_assumed: dto.fov_assumed,
        camera_height_m: dto.camera_height_m,
        inverse_depth: dto.inverse_depth,
    })
}

/// The ground-plane scale fit: `inverse_depth ≈ scale / Z + shift`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveDepthFitDto {
    /// Scale `s` (relative units × metres).
    pub scale: f64,
    /// Shift `t` (relative units).
    pub shift: f64,
    /// Rays that hit the ground plane within range.
    pub ground_rays: u32,
    /// Rays kept by the trimmed fit.
    pub inliers: u32,
    /// Root-mean-square residual of the kept rays, relative units.
    pub rms: f64,
    /// RMS divided by the kept rays' inverse-depth spread; at most 0.15.
    pub relative_rms: f64,
    /// Camera height used, metres.
    pub camera_height_m: f64,
    /// Whether the field of view was assumed rather than calibrated.
    pub fov_assumed: bool,
}

/// One observed cell of a changed chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveCellDto {
    /// Row-major index, `north × 32 + east`.
    pub index: u16,
    /// Surface height, scene millimetres (relative to the anchor height).
    pub height_mm: i32,
    /// Occupancy, basis points; 0 is observed empty.
    pub occupancy_bp: u16,
}

/// A chunk changed by a depth frame, with all of its known cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveChunkDto {
    /// Chunk column.
    pub ix: i32,
    /// Chunk row.
    pub iy: i32,
    /// West edge, scene millimetres.
    pub origin_x_mm: i64,
    /// South edge, scene millimetres.
    pub origin_y_mm: i64,
    /// Known cells (unknown cells are omitted).
    pub cells: Vec<LiveCellDto>,
}

/// What one depth frame did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveDepthResultDto {
    /// Desktop frame counter, when the frame parsed.
    pub frame: Option<U64String>,
    /// Why it was refused, if it was.
    pub reject: Option<LiveDepthRejectDto>,
    /// The scale fit, when one was attempted and passed.
    pub fit: Option<LiveDepthFitDto>,
    /// Back-projected points within range and the site.
    pub points: u32,
    /// Cells written by this frame.
    pub cells: u32,
    /// Chunks this frame changed.
    pub chunks: Vec<LiveChunkDto>,
    /// Committed scene events.
    pub events: u32,
    /// Why the session stopped, if it did.
    pub stopped: Option<LiveRejectCode>,
    /// State after the frame.
    pub status: LiveStatusDto,
    /// Inbox state after the frame; present only when the frame was drained
    /// from the session's depth slot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<LiveInboxDto>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn frame() -> Value {
        json!({"v":1,"frame":"7","t_us":"5200000","t_uncertainty_us":"20000",
            "width":8,"height":8,"fx":8.0,"fy":8.0,"cx":4.0,"cy":4.0,
            "fov_assumed":true,"camera_height_m":1.4,"inverse_depth":vec![1.0; 64]})
    }

    fn with(pointer: &str, value: Value) -> String {
        let mut f = frame();
        *f.pointer_mut(pointer).unwrap() = value;
        f.to_string()
    }

    #[test]
    fn valid_frames_parse() {
        let f = parse_live_depth(&frame().to_string()).unwrap();
        assert_eq!(
            (f.frame, f.t_us, f.t_uncertainty_us),
            (7, 5_200_000, 20_000)
        );
        assert_eq!((f.width, f.height), (8, 8));
        assert_eq!(f.intrinsics, [8.0, 8.0, 4.0, 4.0]);
        assert!(f.fov_assumed);
        assert_eq!(f.inverse_depth.len(), 64);
    }

    #[test]
    fn invalid_frames_are_refused_with_a_field() {
        let field = |text: String| match parse_live_depth(&text) {
            Err(LiveDepthParseError::OutOfRange { field }) => field,
            other => panic!("{other:?}"),
        };
        assert_eq!(field(with("/width", json!(7))), "width");
        assert_eq!(field(with("/height", json!(65))), "height");
        assert_eq!(field(with("/inverse_depth", json!([1.0]))), "inverse_depth");
        assert_eq!(
            field(with("/inverse_depth/3", json!(2.0e6))),
            "inverse_depth"
        );
        assert_eq!(field(with("/fx", json!(0.0))), "fx");
        assert_eq!(field(with("/fy", json!(1.0e5))), "fy");
        assert_eq!(field(with("/cx", json!(8.5))), "cx");
        assert_eq!(field(with("/cy", json!(-0.5))), "cy");
        assert_eq!(
            field(with("/camera_height_m", json!(0.2))),
            "camera_height_m"
        );
        assert_eq!(
            field(with("/t_uncertainty_us", json!("1000001"))),
            "t_uncertainty_us"
        );
        assert_eq!(
            parse_live_depth(&with("/v", json!(2))),
            Err(LiveDepthParseError::UnsupportedVersion)
        );
        assert_eq!(
            parse_live_depth(&with("/t_us", json!(5))),
            Err(LiveDepthParseError::Malformed)
        );
        let mut extra = frame();
        extra["extra"] = json!(1);
        assert_eq!(
            parse_live_depth(&extra.to_string()),
            Err(LiveDepthParseError::Malformed)
        );
        let big = " ".repeat(LIVE_DEPTH_MAX_BYTES + 1);
        assert_eq!(parse_live_depth(&big), Err(LiveDepthParseError::TooLarge));
    }

    #[test]
    fn parse_errors_map_to_wire_rejects() {
        let r = LiveDepthParseError::OutOfRange { field: "fx" }.reject();
        assert_eq!(r.code, LiveDepthRejectCode::OutOfRange);
        assert_eq!(r.field.as_deref(), Some("fx"));
        assert_eq!(
            LiveDepthParseError::TooLarge.reject().code,
            LiveDepthRejectCode::TooLarge
        );
        assert_eq!(LiveDepthParseError::Malformed.reject().field, None);
        assert_eq!(
            LiveDepthParseError::UnsupportedVersion
                .reject()
                .field
                .as_deref(),
            Some("v")
        );
    }
}
