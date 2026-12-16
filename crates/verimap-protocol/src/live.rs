//! Live phone sensor messages, contract v1, and the results the live
//! ingest reports back. See docs/live-ingest.md.
//!
//! A phone sends one JSON text message per sample over the
//! `verimap-sensors` data channel. [`parse_live_message`] bounds, parses and
//! validates one message completely, returning a typed
//! [`LiveParseError`] before anything else sees it. Sequencing, anchoring
//! and pose construction happen later, in `verimap-sim::live`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::U64String;
use crate::scene::PointMmDto;

/// Largest accepted message, in bytes of UTF-8 JSON, checked before parsing.
pub const LIVE_MAX_MESSAGE_BYTES: usize = 2048;
/// The only supported contract major version.
pub const LIVE_CONTRACT_VERSION: u64 = 1;
/// The one clock domain contract v1 defines: the phone's monotonic
/// `performance.now()` clock, per stream source, in integer microseconds.
pub const PHONE_PERF_CLOCK: &str = "phone-perf";
/// Longest accepted user-agent text, in Unicode scalar values.
pub const UA_MAX_CHARS: usize = 200;
/// Hex digits in a source identifier (128 bits).
pub const SOURCE_HEX_DIGITS: usize = 32;
/// A received quaternion may differ from unit norm by at most this much.
/// Browser orientation values are rounded `f64` from `f32` sensor fusion,
/// so the transport tolerance is looser than the geometry crate's `1e-9`.
/// Accepted quaternions are divided by their norm before use.
pub const QUAT_NORM_TOLERANCE: f64 = 1e-3;
/// Largest accepted horizontal or vertical accuracy, metres (95 %).
pub const MAX_ACCURACY_M: f64 = 10_000.0;
/// Largest accepted acceleration magnitude, m/s² (about 20 g; phone
/// accelerometers saturate near 16 g).
pub const MAX_ACCEL_MPS2: f64 = 200.0;
/// Largest accepted angular-rate magnitude, rad/s (about 2,900 °/s; phone
/// gyroscopes saturate near 2,000 °/s).
pub const MAX_GYRO_RPS: f64 = 50.0;
/// Largest accepted ground speed, m/s.
pub const MAX_SPEED_MPS: f64 = 500.0;
/// Largest accepted motion sampling interval, milliseconds.
pub const MAX_INTERVAL_MS: f64 = 1_000.0;
/// Lowest accepted ellipsoidal altitude, metres.
pub const MIN_ALTITUDE_M: f64 = -12_000.0;
/// Highest accepted ellipsoidal altitude, metres.
pub const MAX_ALTITUDE_M: f64 = 100_000.0;

/// One message as it appears on the data channel. The schema documents the
/// contract; parsing goes through [`parse_live_message`], which checks more
/// than the types express.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveMessageDto {
    /// First message per source; later messages carry no source.
    Hello {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// 128-bit stream source identifier, 32 hex digits.
        #[schemars(regex(pattern = r"^[0-9a-fA-F]{32}$"))]
        source: String,
        /// Clock domain of every `t_us`; must be `phone-perf`.
        clock: String,
        /// Phone wall clock at hello, Unix milliseconds. Informational only:
        /// never compared with `t_us`.
        #[schemars(with = "U64String")]
        wall_unix_ms: String,
        /// `phone-perf` microseconds at hello.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Browser user agent, at most 200 characters, no control characters.
        #[schemars(length(max = 200))]
        ua: String,
    },
    /// One geolocation fix. Accuracies are the browser's 95 % radii.
    Gps {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Per-source message sequence.
        #[schemars(with = "U64String")]
        seq: String,
        /// `phone-perf` microseconds when the fix was delivered.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Fix wall-clock time, Unix milliseconds. Never compared with `t_us`.
        #[schemars(with = "U64String")]
        fix_unix_ms: String,
        /// WGS84 latitude, degrees.
        #[schemars(range(min = -90, max = 90))]
        lat_deg: f64,
        /// WGS84 longitude, degrees.
        #[schemars(range(min = -180, max = 180))]
        lon_deg: f64,
        /// Height above the WGS84 ellipsoid, metres, if reported.
        #[serde(default)]
        alt_ellipsoid_m: Option<f64>,
        /// Horizontal accuracy, metres, > 0.
        h_acc_m: f64,
        /// Vertical accuracy, metres, > 0, if reported.
        #[serde(default)]
        v_acc_m: Option<f64>,
        /// Course over ground, degrees clockwise from true north, in [0, 360).
        #[serde(default)]
        heading_deg: Option<f64>,
        /// Ground speed, m/s.
        #[serde(default)]
        speed_mps: Option<f64>,
    },
    /// Device attitude: `T_enu_from_device` rotation.
    Orientation {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Per-source message sequence.
        #[schemars(with = "U64String")]
        seq: String,
        /// `phone-perf` microseconds of the reading.
        #[schemars(with = "U64String")]
        t_us: String,
        /// False when the yaw reference is arbitrary (not true north).
        absolute: bool,
        /// Rotation from the W3C device frame to ENU, `[x, y, z, w]`.
        quat_xyzw: [f64; 4],
    },
    /// Raw motion in the device frame. Retained, never integrated.
    Motion {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Per-source message sequence.
        #[schemars(with = "U64String")]
        seq: String,
        /// `phone-perf` microseconds of the reading.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Linear acceleration without gravity, m/s².
        #[serde(default)]
        accel_mps2: Option<[f64; 3]>,
        /// Acceleration including gravity, m/s².
        #[serde(default)]
        accel_incl_gravity_mps2: Option<[f64; 3]>,
        /// Angular rate, rad/s.
        #[serde(default)]
        gyro_rps: Option<[f64; 3]>,
        /// Sampling interval, milliseconds, in (0, 1000].
        interval_ms: f64,
    },
    /// Screen orientation: the W3C `screen.orientation.angle`. Sent after
    /// the hello and on every change. Browsers rotate camera frames with
    /// the screen, so this fixes the image axes relative to the device.
    Screen {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Per-source message sequence.
        #[schemars(with = "U64String")]
        seq: String,
        /// `phone-perf` microseconds of the change.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Degrees: one of 0, 90, 180 or 270.
        #[schemars(range(min = 0, max = 270))]
        angle_deg: u64,
    },
}

/// A validated hello.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveHello {
    /// Lowercase 32-digit hex source identifier.
    pub source: String,
    /// Phone wall clock at hello, Unix ms (informational).
    pub wall_unix_ms: u64,
    /// `phone-perf` microseconds at hello.
    pub t_us: u64,
    /// User agent text; untrusted, render as text only.
    pub ua: String,
}

/// A validated geolocation fix.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GpsSample {
    /// Fix wall-clock time, Unix ms (informational).
    pub fix_unix_ms: u64,
    /// Latitude, degrees, in [−90, 90].
    pub lat_deg: f64,
    /// Longitude, degrees, in [−180, 180].
    pub lon_deg: f64,
    /// Ellipsoidal height, metres, if reported.
    pub alt_ellipsoid_m: Option<f64>,
    /// Horizontal 95 % accuracy, metres.
    pub h_acc_m: f64,
    /// Vertical 95 % accuracy, metres, if reported.
    pub v_acc_m: Option<f64>,
    /// Course over ground, degrees from true north, if reported.
    pub heading_deg: Option<f64>,
    /// Ground speed, m/s, if reported.
    pub speed_mps: Option<f64>,
}

/// A validated orientation, normalized to unit length.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OrientationSample {
    /// True when yaw is referenced to true north.
    pub absolute: bool,
    /// Unit `T_enu_from_device` rotation, `[x, y, z, w]`.
    pub quat_xyzw: [f64; 4],
}

/// A validated motion sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotionSample {
    /// Linear acceleration, m/s², device frame.
    pub accel_mps2: Option<[f64; 3]>,
    /// Acceleration including gravity, m/s², device frame.
    pub accel_incl_gravity_mps2: Option<[f64; 3]>,
    /// Angular rate, rad/s, device frame.
    pub gyro_rps: Option<[f64; 3]>,
    /// Sampling interval, milliseconds.
    pub interval_ms: f64,
}

/// A validated screen orientation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSample {
    /// W3C `screen.orientation.angle`: 0, 90, 180 or 270 degrees.
    pub angle_deg: u16,
}

/// A validated non-hello payload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LiveSample {
    /// Geolocation fix.
    Gps(GpsSample),
    /// Device attitude.
    Orientation(OrientationSample),
    /// Raw motion.
    Motion(MotionSample),
    /// Screen orientation.
    Screen(ScreenSample),
}

impl LiveSample {
    /// The message kind on the wire.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Gps(_) => "gps",
            Self::Orientation(_) => "orientation",
            Self::Motion(_) => "motion",
            Self::Screen(_) => "screen",
        }
    }
}

/// One validated message.
#[derive(Debug, Clone, PartialEq)]
pub enum LiveMessage {
    /// Stream start.
    Hello(LiveHello),
    /// A sequenced sample in the source's `phone-perf` clock.
    Sample {
        /// Per-source sequence.
        seq: u64,
        /// `phone-perf` microseconds.
        t_us: u64,
        /// The payload.
        sample: LiveSample,
    },
}

/// Why one message was refused. Nothing is changed by a refused message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveParseError {
    /// Over [`LIVE_MAX_MESSAGE_BYTES`].
    TooLarge,
    /// Not JSON, not an object, a missing or mistyped field, an unknown
    /// field, or a number JSON cannot represent finitely.
    Malformed,
    /// `v` is an integer other than [`LIVE_CONTRACT_VERSION`].
    UnsupportedVersion,
    /// `kind` is not one of the contract's kinds.
    UnknownKind,
    /// A u64 field is not a canonical decimal string.
    InvalidU64 {
        /// Field name.
        field: &'static str,
    },
    /// A u64 field has canonical digits but exceeds `u64::MAX`.
    U64Overflow {
        /// Field name.
        field: &'static str,
    },
    /// NaN or an infinity.
    NonFinite {
        /// Field name.
        field: &'static str,
    },
    /// A finite value outside its documented range.
    OutOfRange {
        /// Field name.
        field: &'static str,
    },
    /// Text that is too long, contains control characters, or is not a
    /// 32-digit hex source identifier.
    InvalidText {
        /// Field name.
        field: &'static str,
    },
    /// `clock` is not `phone-perf`.
    UnsupportedClock,
    /// The quaternion norm is not within [`QUAT_NORM_TOLERANCE`] of 1.
    RotationNotUnit,
}

impl LiveParseError {
    /// The wire reject code.
    pub fn code(self) -> LiveRejectCode {
        match self {
            Self::TooLarge => LiveRejectCode::TooLarge,
            Self::Malformed => LiveRejectCode::Malformed,
            Self::UnsupportedVersion => LiveRejectCode::UnsupportedVersion,
            Self::UnknownKind => LiveRejectCode::UnknownKind,
            Self::InvalidU64 { .. } => LiveRejectCode::InvalidU64,
            Self::U64Overflow { .. } => LiveRejectCode::U64Overflow,
            Self::NonFinite { .. } => LiveRejectCode::NonFinite,
            Self::OutOfRange { .. } => LiveRejectCode::OutOfRange,
            Self::InvalidText { .. } => LiveRejectCode::InvalidText,
            Self::UnsupportedClock => LiveRejectCode::UnsupportedClock,
            Self::RotationNotUnit => LiveRejectCode::RotationNotUnit,
        }
    }

    /// The offending field, when one is known.
    pub fn field(self) -> Option<&'static str> {
        match self {
            Self::InvalidU64 { field }
            | Self::U64Overflow { field }
            | Self::NonFinite { field }
            | Self::OutOfRange { field }
            | Self::InvalidText { field } => Some(field),
            Self::RotationNotUnit => Some("quat_xyzw"),
            Self::UnsupportedClock => Some("clock"),
            Self::UnsupportedVersion => Some("v"),
            Self::UnknownKind => Some("kind"),
            Self::TooLarge | Self::Malformed => None,
        }
    }
}

impl core::fmt::Display for LiveParseError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let code = self.code().as_str();
        match self.field() {
            Some(field) => write!(f, "{code}: {field}"),
            None => f.write_str(code),
        }
    }
}

impl std::error::Error for LiveParseError {}

/// Parses and validates one data-channel message. The size is checked
/// before parsing, `v` before `kind`, and `kind` before the payload.
pub fn parse_live_message(text: &str) -> Result<LiveMessage, LiveParseError> {
    if text.len() > LIVE_MAX_MESSAGE_BYTES {
        return Err(LiveParseError::TooLarge);
    }
    let value: Value = serde_json::from_str(text).map_err(|_| LiveParseError::Malformed)?;
    let object = value.as_object().ok_or(LiveParseError::Malformed)?;
    match object.get("v").map(Value::as_u64) {
        Some(Some(LIVE_CONTRACT_VERSION)) => {}
        Some(Some(_)) => return Err(LiveParseError::UnsupportedVersion),
        _ => return Err(LiveParseError::Malformed),
    }
    match object.get("kind").and_then(Value::as_str) {
        Some("hello" | "gps" | "orientation" | "motion" | "screen") => {}
        Some(_) => return Err(LiveParseError::UnknownKind),
        None => return Err(LiveParseError::Malformed),
    }
    let dto: LiveMessageDto =
        serde_json::from_value(value).map_err(|_| LiveParseError::Malformed)?;
    validate(dto)
}

fn validate(dto: LiveMessageDto) -> Result<LiveMessage, LiveParseError> {
    match dto {
        LiveMessageDto::Hello {
            v: _,
            source,
            clock,
            wall_unix_ms,
            t_us,
            ua,
        } => {
            let source_ok =
                source.len() == SOURCE_HEX_DIGITS && source.bytes().all(|b| b.is_ascii_hexdigit());
            if !source_ok {
                return Err(LiveParseError::InvalidText { field: "source" });
            }
            if clock != PHONE_PERF_CLOCK {
                return Err(LiveParseError::UnsupportedClock);
            }
            let wall_unix_ms = u64_field("wall_unix_ms", &wall_unix_ms)?;
            let t_us = u64_field("t_us", &t_us)?;
            if ua.chars().count() > UA_MAX_CHARS || ua.chars().any(char::is_control) {
                return Err(LiveParseError::InvalidText { field: "ua" });
            }
            Ok(LiveMessage::Hello(LiveHello {
                source: source.to_ascii_lowercase(),
                wall_unix_ms,
                t_us,
                ua,
            }))
        }
        LiveMessageDto::Gps {
            v: _,
            seq,
            t_us,
            fix_unix_ms,
            lat_deg,
            lon_deg,
            alt_ellipsoid_m,
            h_acc_m,
            v_acc_m,
            heading_deg,
            speed_mps,
        } => {
            let (seq, t_us) = (u64_field("seq", &seq)?, u64_field("t_us", &t_us)?);
            let fix_unix_ms = u64_field("fix_unix_ms", &fix_unix_ms)?;
            let sample = GpsSample {
                fix_unix_ms,
                lat_deg: within("lat_deg", lat_deg, -90.0, 90.0)?,
                lon_deg: within("lon_deg", lon_deg, -180.0, 180.0)?,
                alt_ellipsoid_m: alt_ellipsoid_m
                    .map(|h| within("alt_ellipsoid_m", h, MIN_ALTITUDE_M, MAX_ALTITUDE_M))
                    .transpose()?,
                h_acc_m: accuracy("h_acc_m", h_acc_m)?,
                v_acc_m: v_acc_m.map(|a| accuracy("v_acc_m", a)).transpose()?,
                heading_deg: heading_deg
                    .map(|h| {
                        finite("heading_deg", h)?;
                        if (0.0..360.0).contains(&h) {
                            Ok(h)
                        } else {
                            Err(LiveParseError::OutOfRange {
                                field: "heading_deg",
                            })
                        }
                    })
                    .transpose()?,
                speed_mps: speed_mps
                    .map(|s| within("speed_mps", s, 0.0, MAX_SPEED_MPS))
                    .transpose()?,
            };
            Ok(LiveMessage::Sample {
                seq,
                t_us,
                sample: LiveSample::Gps(sample),
            })
        }
        LiveMessageDto::Orientation {
            v: _,
            seq,
            t_us,
            absolute,
            quat_xyzw,
        } => {
            let (seq, t_us) = (u64_field("seq", &seq)?, u64_field("t_us", &t_us)?);
            Ok(LiveMessage::Sample {
                seq,
                t_us,
                sample: LiveSample::Orientation(OrientationSample {
                    absolute,
                    quat_xyzw: unit_quaternion(quat_xyzw)?,
                }),
            })
        }
        LiveMessageDto::Motion {
            v: _,
            seq,
            t_us,
            accel_mps2,
            accel_incl_gravity_mps2,
            gyro_rps,
            interval_ms,
        } => {
            let (seq, t_us) = (u64_field("seq", &seq)?, u64_field("t_us", &t_us)?);
            finite("interval_ms", interval_ms)?;
            if interval_ms <= 0.0 || interval_ms > MAX_INTERVAL_MS {
                return Err(LiveParseError::OutOfRange {
                    field: "interval_ms",
                });
            }
            let vector = |field, v: Option<[f64; 3]>, max| {
                v.map(|v| bounded_vector(field, v, max)).transpose()
            };
            Ok(LiveMessage::Sample {
                seq,
                t_us,
                sample: LiveSample::Motion(MotionSample {
                    accel_mps2: vector("accel_mps2", accel_mps2, MAX_ACCEL_MPS2)?,
                    accel_incl_gravity_mps2: vector(
                        "accel_incl_gravity_mps2",
                        accel_incl_gravity_mps2,
                        MAX_ACCEL_MPS2,
                    )?,
                    gyro_rps: vector("gyro_rps", gyro_rps, MAX_GYRO_RPS)?,
                    interval_ms,
                }),
            })
        }
        LiveMessageDto::Screen {
            v: _,
            seq,
            t_us,
            angle_deg,
        } => {
            let (seq, t_us) = (u64_field("seq", &seq)?, u64_field("t_us", &t_us)?);
            let angle_deg = match angle_deg {
                0 => 0,
                90 => 90,
                180 => 180,
                270 => 270,
                _ => return Err(LiveParseError::OutOfRange { field: "angle_deg" }),
            };
            Ok(LiveMessage::Sample {
                seq,
                t_us,
                sample: LiveSample::Screen(ScreenSample { angle_deg }),
            })
        }
    }
}

/// Parses a canonical decimal `u64`, separating malformed text from
/// overflow.
fn u64_field(field: &'static str, s: &str) -> Result<u64, LiveParseError> {
    let digits = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !digits || (s.len() > 1 && s.starts_with('0')) {
        return Err(LiveParseError::InvalidU64 { field });
    }
    match U64String::parse(s) {
        Some(U64String(v)) => Ok(v),
        None => Err(LiveParseError::U64Overflow { field }),
    }
}

fn finite(field: &'static str, v: f64) -> Result<f64, LiveParseError> {
    if v.is_finite() {
        Ok(v)
    } else {
        Err(LiveParseError::NonFinite { field })
    }
}

fn within(field: &'static str, v: f64, min: f64, max: f64) -> Result<f64, LiveParseError> {
    finite(field, v)?;
    if (min..=max).contains(&v) {
        Ok(v)
    } else {
        Err(LiveParseError::OutOfRange { field })
    }
}

fn accuracy(field: &'static str, v: f64) -> Result<f64, LiveParseError> {
    finite(field, v)?;
    if v > 0.0 && v <= MAX_ACCURACY_M {
        Ok(v)
    } else {
        Err(LiveParseError::OutOfRange { field })
    }
}

fn bounded_vector(
    field: &'static str,
    v: [f64; 3],
    max_norm: f64,
) -> Result<[f64; 3], LiveParseError> {
    for c in v {
        finite(field, c)?;
    }
    let [x, y, z] = v;
    if (x * x + y * y + z * z).sqrt() > max_norm {
        return Err(LiveParseError::OutOfRange { field });
    }
    Ok(v)
}

fn unit_quaternion(q: [f64; 4]) -> Result<[f64; 4], LiveParseError> {
    for c in q {
        finite("quat_xyzw", c)?;
    }
    let [x, y, z, w] = q;
    let norm = (x * x + y * y + z * z + w * w).sqrt();
    if (norm - 1.0).abs() > QUAT_NORM_TOLERANCE {
        return Err(LiveParseError::RotationNotUnit);
    }
    Ok([x / norm, y / norm, z / norm, w / norm])
}

/// Stable reason for refusing one message or pose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveRejectCode {
    /// Message over 2048 bytes.
    TooLarge,
    /// Not a well-formed contract message.
    Malformed,
    /// Contract major version other than 1.
    UnsupportedVersion,
    /// Unknown `kind`.
    UnknownKind,
    /// A u64 field is not a canonical decimal string.
    InvalidU64,
    /// A u64 field exceeds the u64 range.
    U64Overflow,
    /// NaN or infinity.
    NonFinite,
    /// A value outside its documented range.
    OutOfRange,
    /// Text too long, with control characters, or not a hex source.
    InvalidText,
    /// Clock other than `phone-perf`.
    UnsupportedClock,
    /// Quaternion norm outside the tolerance.
    RotationNotUnit,
    /// A sample arrived before any hello on this channel.
    NoHello,
    /// A second hello that differs from the first; start a new live
    /// session instead.
    HelloConflict,
    /// Same sequence as an accepted sample but different content.
    ConflictingDuplicate,
    /// Too far below the highest accepted sequence to deduplicate.
    OutsideWindow,
    /// `t_us` earlier than the hello's `t_us`.
    BeforeHello,
    /// The pose failed scene normalization (outside the live site, or an
    /// uncertainty beyond the scene limit).
    PoseRejected,
    /// The scene journal is full; nothing after this was processed.
    JournalFull,
    /// The scene refused a clock advance for another reason; nothing after
    /// this was processed.
    SceneRefused,
}

impl LiveRejectCode {
    /// The snake_case wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TooLarge => "too_large",
            Self::Malformed => "malformed",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnknownKind => "unknown_kind",
            Self::InvalidU64 => "invalid_u64",
            Self::U64Overflow => "u64_overflow",
            Self::NonFinite => "non_finite",
            Self::OutOfRange => "out_of_range",
            Self::InvalidText => "invalid_text",
            Self::UnsupportedClock => "unsupported_clock",
            Self::RotationNotUnit => "rotation_not_unit",
            Self::NoHello => "no_hello",
            Self::HelloConflict => "hello_conflict",
            Self::ConflictingDuplicate => "conflicting_duplicate",
            Self::OutsideWindow => "outside_window",
            Self::BeforeHello => "before_hello",
            Self::PoseRejected => "pose_rejected",
            Self::JournalFull => "journal_full",
            Self::SceneRefused => "scene_refused",
        }
    }
}

/// One refused message in a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveRejectDto {
    /// Zero-based position in the submitted batch.
    pub index: u32,
    /// Why.
    pub code: LiveRejectCode,
    /// Offending field, when known.
    pub field: Option<String>,
}

/// A valid GPS fix whose pose was not admitted to the scene.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LivePoseRejectDto {
    /// Sequence of the GPS message.
    pub seq: U64String,
    /// Always `pose_rejected`.
    pub code: LiveRejectCode,
    /// Field reported by normalization.
    pub field: Option<String>,
}

/// How the live session's anchor was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveAnchorOriginDto {
    /// Supplied when the session was created.
    Configured,
    /// The first GPS fix that met the accuracy threshold.
    FirstFix,
}

/// The immutable WGS84 anchor of the live scene frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveAnchorDto {
    /// Longitude, degrees east.
    pub longitude_deg: f64,
    /// Latitude, degrees north.
    pub latitude_deg: f64,
    /// Height above the WGS84 ellipsoid, metres (not mean sea level).
    pub ellipsoidal_height_m: f64,
    /// How it was chosen.
    pub origin: LiveAnchorOriginDto,
    /// Sequence of the anchoring fix (first-fix policy only).
    pub fix_seq: Option<U64String>,
    /// `phone-perf` microseconds of the anchoring fix (first-fix only).
    pub fix_t_us: Option<U64String>,
    /// Horizontal 95 % accuracy of the anchoring fix, metres.
    pub h_acc_m: Option<f64>,
    /// Vertical 95 % accuracy of the anchoring fix, metres.
    pub v_acc_m: Option<f64>,
}

/// Device attitude, as the camera sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveOrientationDto {
    /// Sequence of the orientation message.
    pub seq: U64String,
    /// `phone-perf` microseconds.
    pub t_us: U64String,
    /// False when yaw is arbitrary: do not read a heading from it.
    pub absolute: bool,
    /// Screen angle the camera transform used: the newest `screen` sample,
    /// or 0 (portrait) when none has been received.
    pub screen_angle_deg: u16,
    /// Whether `screen_angle_deg` was reported (false: assumed portrait).
    pub screen_reported: bool,
    /// `T_enu_from_camera` rotation `[x, y, z, w]`, image axes right,
    /// down, forward (device→camera transform version in the status).
    pub camera_xyzw: [f64; 4],
}

/// A platform pose admitted by scene normalization.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LivePoseDto {
    /// Sequence of the GPS message.
    pub seq: U64String,
    /// `phone-perf` microseconds of the fix.
    pub t_us: U64String,
    /// Live scene tick of the fix.
    pub tick: U64String,
    /// Device position, scene millimetres (ENU from the anchor).
    pub position: PointMmDto,
    /// Horizontal 1σ, millimetres.
    pub sigma_mm: u32,
    /// Vertical 1σ, millimetres, if the fix reported a vertical accuracy.
    pub vertical_sigma_mm: Option<u32>,
    /// Nearest orientation within the pairing window, if any.
    pub orientation: Option<LiveOrientationDto>,
}

/// Lifecycle of a live ingest session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LivePhaseDto {
    /// No hello yet.
    AwaitingHello,
    /// Hello received; no anchor, so positions are unresolved.
    AwaitingAnchor,
    /// Anchored; poses resolve to scene coordinates.
    Anchored,
}

/// Counters since the live session started. Every processed message
/// (accepted, duplicate or rejected) is counted once in `received`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveCountsDto {
    /// Messages processed.
    pub received: U64String,
    /// Valid, new messages (including late ones).
    pub accepted: U64String,
    /// Exact repeats of accepted messages; no effect.
    pub duplicates: U64String,
    /// Refused messages.
    pub rejected: U64String,
    /// Accepted samples older than the newest of their kind; kept in
    /// history, not applied.
    pub late: U64String,
    /// Accepted GPS fixes.
    pub gps: U64String,
    /// Accepted orientations.
    pub orientation: U64String,
    /// Accepted motion samples.
    pub motion: U64String,
    /// Accepted screen-orientation samples.
    pub screen: U64String,
    /// Poses admitted to the scene.
    pub poses: U64String,
    /// Newest fixes that could not be placed: before the anchor or without
    /// an ellipsoidal altitude.
    pub unresolved: U64String,
    /// Fixes whose pose scene normalization refused.
    pub pose_rejected: U64String,
}

/// Live session state after a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveStatusDto {
    /// Lifecycle.
    pub phase: LivePhaseDto,
    /// Bound source, once hello arrived.
    pub source: Option<String>,
    /// The anchor, once chosen.
    pub anchor: Option<LiveAnchorDto>,
    /// Device→camera transform version applied to orientations.
    pub camera_transform_version: u32,
    /// Live scene tick (100 ms from the hello's `t_us`).
    pub tick: U64String,
    /// Committed scene events.
    pub journal_events: U64String,
    /// Canonical scene state hash, 16 hex digits, once anchored.
    pub state_hash: Option<String>,
    /// Motion rate over the retained samples, Hz, when two or more exist.
    pub motion_rate_hz: Option<f64>,
    /// Counters.
    pub counts: LiveCountsDto,
}

/// What one batch did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveBatchDto {
    /// Messages in this batch that were processed (all of them, unless
    /// processing stopped).
    pub processed: u32,
    /// New valid messages.
    pub accepted: u32,
    /// Exact repeats.
    pub duplicates: u32,
    /// Accepted but late samples (also counted in `accepted`).
    pub late: u32,
    /// Refused messages.
    pub rejected: u32,
    /// One entry per refused message, in batch order.
    pub rejects: Vec<LiveRejectDto>,
    /// The anchor, if it was chosen during this batch.
    pub anchor: Option<LiveAnchorDto>,
    /// Poses admitted during this batch, in order.
    pub poses: Vec<LivePoseDto>,
    /// Valid fixes whose pose was refused.
    pub pose_rejects: Vec<LivePoseRejectDto>,
    /// Newest orientation accepted during this batch.
    pub orientation: Option<LiveOrientationDto>,
    /// Committed scene events during this batch.
    pub events: u32,
    /// Why processing stopped early, if it did.
    pub stopped: Option<LiveRejectCode>,
    /// State after the batch.
    pub status: LiveStatusDto,
}

/// A live ingest answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveIngestEventDto {
    /// The batch was processed (possibly with per-message rejects).
    Batch(Box<LiveBatchDto>),
    /// The whole batch was refused before any message was processed.
    Error {
        /// Why.
        code: LiveBatchErrorCode,
        /// Human-readable detail.
        message: String,
    },
}

/// Why a whole batch was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveBatchErrorCode {
    /// More messages than the batch limit.
    BatchTooLarge,
}

/// Root type for `schemas/live-sensors-v1.schema.json`.
#[derive(JsonSchema)]
pub struct LiveSensorsSchema {
    /// One data-channel message (phone → desktop).
    pub message: LiveMessageDto,
    /// One live ingest answer (core → worker).
    pub event: LiveIngestEventDto,
}

#[cfg(test)]
mod tests;
