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
/// Largest accepted relative-pose coordinate magnitude, metres, per axis.
/// The live site is ±1 km; scene normalization checks the site itself.
pub const RELATIVE_MAX_POSITION_M: f64 = 2_000.0;
/// Largest accepted relative-pose 1σ, metres.
pub const RELATIVE_MAX_SIGMA_M: f64 = 100.0;
/// Longest relative-pose source namespace (before the colon).
pub const RELATIVE_SOURCE_NAMESPACE_MAX: usize = 32;
/// Longest relative-pose source name (after the colon).
pub const RELATIVE_SOURCE_NAME_MAX: usize = 64;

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
    /// Phone page visibility change on the ordered sensor channel.
    Visibility {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Per-source message sequence.
        #[schemars(with = "U64String")]
        seq: String,
        /// `phone-perf` microseconds of the change.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Whether collection stopped or restarted.
        state: PhoneState,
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
    /// A pose from an external relative pose product (visual odometry or
    /// VIO), in that product's own gravity-aligned local frame. It has its
    /// own source and sequence, separate from the phone's hello and `seq`,
    /// so the desktop can inject it into the same ingest. See
    /// docs/live-ingest.md#relative-pose.
    RelativePose {
        /// Contract major version; must be 1.
        #[schemars(range(min = 1, max = 1))]
        v: u64,
        /// Namespaced producer identifier, `namespace:name`, for example
        /// `desktop-vio:frame-tap`.
        #[schemars(regex(pattern = r"^[a-z][a-z0-9-]{0,31}:[A-Za-z0-9._-]{1,64}$"))]
        source: String,
        /// Per-producer sequence, independent of the phone's `seq`.
        #[schemars(with = "U64String")]
        seq: String,
        /// Capture time of the measured camera frame, `phone-perf`
        /// microseconds of the bound phone source.
        #[schemars(with = "U64String")]
        t_us: String,
        /// Tracking state. `lost` carries no pose.
        tracking: LiveTrackingDto,
        /// True when the producer re-initialised its frame origin at this
        /// sample: it starts a new segment.
        reset: bool,
        /// Device position in the producer's frame, metres (x, y
        /// horizontal, z up). Null exactly when `tracking` is `lost`.
        #[serde(default)]
        position_m: Option<[f64; 3]>,
        /// `T_local_from_camera` rotation `[x, y, z, w]` (VeriMap camera
        /// optical axes). Null exactly when `tracking` is `lost`.
        #[serde(default)]
        quat_xyzw: Option<[f64; 4]>,
        /// Horizontal 1σ, metres, in (0, 100]. Null exactly when `tracking`
        /// is `lost`.
        #[serde(default)]
        sigma_m: Option<f64>,
    },
}

/// Tracking state of a relative pose producer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveTrackingDto {
    /// Tracking normally.
    Tracking,
    /// Tracking with reduced quality; the pose is still reported.
    Limited,
    /// Tracking lost: no pose. The map shows the loss and does not move.
    Lost,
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

/// Explicit phone page transitions, independent of transport health.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PhoneState {
    /// The page was hidden.
    Paused,
    /// The page became visible again.
    Resumed,
}

/// A validated relative pose (present unless tracking is lost).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RelativePose {
    /// Device position in the producer's frame, metres.
    pub position_m: [f64; 3],
    /// Unit `T_local_from_camera` rotation, `[x, y, z, w]`.
    pub quat_xyzw: [f64; 4],
    /// Horizontal 1σ, metres.
    pub sigma_m: f64,
}

/// A validated relative pose message.
#[derive(Debug, Clone, PartialEq)]
pub struct RelativePoseSample {
    /// Namespaced producer identifier.
    pub source: String,
    /// Per-producer sequence.
    pub seq: u64,
    /// `phone-perf` capture time, microseconds.
    pub t_us: u64,
    /// Tracking state.
    pub tracking: LiveTrackingDto,
    /// Starts a new segment (new producer origin).
    pub reset: bool,
    /// The pose; `None` exactly when `tracking` is `Lost`.
    pub pose: Option<RelativePose>,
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
    /// Phone page visibility change.
    Visibility(PhoneState),
}

impl LiveSample {
    /// The message kind on the wire.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Gps(_) => "gps",
            Self::Orientation(_) => "orientation",
            Self::Motion(_) => "motion",
            Self::Screen(_) => "screen",
            Self::Visibility(_) => "visibility",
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
    /// An external relative pose, sequenced per its own producer.
    RelativePose(RelativePoseSample),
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
    /// A relative pose whose pose fields do not match its tracking state:
    /// `lost` with a pose or a reset, or another state without one.
    TrackingMismatch {
        /// Field name.
        field: &'static str,
    },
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
            Self::TrackingMismatch { .. } => LiveRejectCode::TrackingMismatch,
        }
    }

    /// The offending field, when one is known.
    pub fn field(self) -> Option<&'static str> {
        match self {
            Self::InvalidU64 { field }
            | Self::U64Overflow { field }
            | Self::NonFinite { field }
            | Self::OutOfRange { field }
            | Self::InvalidText { field }
            | Self::TrackingMismatch { field } => Some(field),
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
        Some(
            "hello" | "gps" | "orientation" | "motion" | "screen" | "visibility" | "relative_pose",
        ) => {}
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
        LiveMessageDto::Visibility {
            seq, t_us, state, ..
        } => Ok(LiveMessage::Sample {
            seq: u64_field("seq", &seq)?,
            t_us: u64_field("t_us", &t_us)?,
            sample: LiveSample::Visibility(state),
        }),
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
        LiveMessageDto::RelativePose {
            v: _,
            source,
            seq,
            t_us,
            tracking,
            reset,
            position_m,
            quat_xyzw,
            sigma_m,
        } => {
            if !relative_source_ok(&source) {
                return Err(LiveParseError::InvalidText { field: "source" });
            }
            let (seq, t_us) = (u64_field("seq", &seq)?, u64_field("t_us", &t_us)?);
            let pose = match (tracking, position_m, quat_xyzw, sigma_m) {
                (LiveTrackingDto::Lost, None, None, None) if !reset => None,
                (LiveTrackingDto::Lost, None, None, None) => {
                    return Err(LiveParseError::TrackingMismatch { field: "reset" });
                }
                (LiveTrackingDto::Lost, ..) => {
                    return Err(LiveParseError::TrackingMismatch { field: "tracking" });
                }
                (_, Some(position), Some(q), Some(sigma)) => {
                    for c in position {
                        within(
                            "position_m",
                            c,
                            -RELATIVE_MAX_POSITION_M,
                            RELATIVE_MAX_POSITION_M,
                        )?;
                    }
                    finite("sigma_m", sigma)?;
                    if sigma <= 0.0 || sigma > RELATIVE_MAX_SIGMA_M {
                        return Err(LiveParseError::OutOfRange { field: "sigma_m" });
                    }
                    Some(RelativePose {
                        position_m: position,
                        quat_xyzw: unit_quaternion(q)?,
                        sigma_m: sigma,
                    })
                }
                _ => return Err(LiveParseError::TrackingMismatch { field: "tracking" }),
            };
            Ok(LiveMessage::RelativePose(RelativePoseSample {
                source,
                seq,
                t_us,
                tracking,
                reset,
                pose,
            }))
        }
    }
}

/// `namespace:name`: a lowercase namespace starting with a letter (letters,
/// digits, hyphens, at most 32), then a name of 1 to 64 letters, digits,
/// `.`, `_` or `-`.
fn relative_source_ok(source: &str) -> bool {
    let Some((namespace, name)) = source.split_once(':') else {
        return false;
    };
    let namespace_ok = namespace.len() <= RELATIVE_SOURCE_NAMESPACE_MAX
        && namespace
            .bytes()
            .next()
            .is_some_and(|b| b.is_ascii_lowercase())
        && namespace
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let name_ok = (1..=RELATIVE_SOURCE_NAME_MAX).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    namespace_ok && name_ok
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
    /// A relative pose whose pose fields contradict its tracking state.
    TrackingMismatch,
    /// A relative pose from a producer other than the one this session
    /// bound first; start a new live session for another producer.
    UnknownSource,
    /// A relative pose whose `seq` or capture `t_us` is not newer than the
    /// producer's newest accepted one. Segments and resets depend on
    /// order, so it is refused rather than kept as late history.
    OutOfOrder,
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
    /// Out-of-order visibility change, paused input or a sample from before resume.
    VisibilityConflict,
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
            Self::TrackingMismatch => "tracking_mismatch",
            Self::UnknownSource => "unknown_source",
            Self::OutOfOrder => "out_of_order",
            Self::NoHello => "no_hello",
            Self::HelloConflict => "hello_conflict",
            Self::ConflictingDuplicate => "conflicting_duplicate",
            Self::OutsideWindow => "outside_window",
            Self::BeforeHello => "before_hello",
            Self::VisibilityConflict => "visibility_conflict",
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
    /// For a relative pose: its producer (`seq` is then the producer's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative_source: Option<String>,
}

/// How the live session's anchor was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LiveAnchorOriginDto {
    /// Supplied when the session was created.
    Configured,
    /// The first GPS fix that met the accuracy threshold.
    FirstFix,
    /// Local (indoor) mode: a nominal placeholder at 0°, 0°, 0 m that only
    /// gives the renderer a frame. Scene coordinates are metres from where
    /// the phone started; they are not geographic positions.
    LocalNominal,
}

/// Where a pose's position came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LivePoseSourceDto {
    /// A GPS fix converted to ENU from the anchor.
    Gps,
    /// Local mode: assumed at the local origin with an assumed σ. No
    /// position was measured.
    AssumedOrigin,
    /// Local mode: an external relative pose (visual odometry or VIO)
    /// placed in the scene frame (docs/live-ingest.md#relative-pose).
    RelativePose,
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
    /// Where the position came from.
    pub source: LivePoseSourceDto,
    /// Device position, scene millimetres (ENU from the anchor).
    pub position: PointMmDto,
    /// Horizontal 1σ, millimetres.
    pub sigma_mm: u32,
    /// Vertical 1σ, millimetres, if the fix reported a vertical accuracy.
    pub vertical_sigma_mm: Option<u32>,
    /// Nearest orientation within the pairing window, if any.
    pub orientation: Option<LiveOrientationDto>,
    /// For a relative pose: its segment, tracking state and rotation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<LivePoseRelativeDto>,
}

/// What a relative pose adds to a [`LivePoseDto`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LivePoseRelativeDto {
    /// Segment number, from 1; a reset starts the next one.
    pub segment: u32,
    /// `tracking` or `limited`.
    pub tracking: LiveTrackingDto,
    /// True for the first pose of a segment, which is placed at the last
    /// admitted position (assumed: no motion since then).
    pub rebased: bool,
    /// `T_local_from_camera` as received, normalized, `[x, y, z, w]`. The
    /// producer's yaw reference is arbitrary.
    pub quat_xyzw: [f64; 4],
}

/// The bound relative pose producer's state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveRelativeStatusDto {
    /// Namespaced producer identifier.
    pub source: String,
    /// Tracking state of its newest accepted sample.
    pub tracking: LiveTrackingDto,
    /// Newest accepted producer sequence.
    pub seq: U64String,
    /// `phone-perf` capture time of its newest accepted sample.
    pub t_us: U64String,
    /// Current segment, from 1.
    pub segment: u32,
    /// Accepted samples.
    pub samples: U64String,
    /// Accepted samples that reported tracking lost.
    pub lost: U64String,
    /// Accepted resets (segments started after the first).
    pub resets: U64String,
    /// Relative poses admitted to the scene.
    pub poses: U64String,
    /// Accepted samples not placed because the session is not in local
    /// mode (outdoors GPS positions the phone).
    pub unplaced: U64String,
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
    /// Accepted phone visibility changes.
    pub visibility: U64String,
    /// Poses admitted to the scene.
    pub poses: U64String,
    /// Newest fixes that could not be placed: before the anchor or without
    /// an ellipsoidal altitude.
    pub unresolved: U64String,
    /// Fixes whose pose scene normalization refused.
    pub pose_rejected: U64String,
    /// Desktop depth frames submitted.
    pub depth_frames: U64String,
    /// Depth frames that passed the scale fit and reached the map.
    pub depth_accepted: U64String,
    /// Depth frames refused (invalid, no pose or orientation, failed fit).
    pub depth_rejected: U64String,
}

/// Most recent accepted visibility boundary on the phone clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveVisibilityDto {
    /// State after the transition.
    pub state: PhoneState,
    /// Source sequence of the transition.
    pub seq: U64String,
    /// Phone performance time in microseconds.
    pub t_us: U64String,
    /// At resume, elapsed phone microseconds since the matching pause.
    pub gap_us: Option<U64String>,
}

/// Timing state that follows the same phone across map frame changes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LivePhoneStatusDto {
    /// Absent until the first accepted pause.
    pub visibility: Option<LiveVisibilityDto>,
    /// Largest accepted geolocation fix timestamp in milliseconds.
    pub newest_fix_ms: Option<U64String>,
    /// Value of `newest_fix_ms` at the latest pause.
    pub fix_fence_ms: Option<U64String>,
}

/// Live session state after a batch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveStatusDto {
    /// Lifecycle.
    pub phase: LivePhaseDto,
    /// Accepted phone boundaries, independent of anchoring and video playback.
    pub phone: LivePhoneStatusDto,
    /// Bound source, once hello arrived.
    pub source: Option<String>,
    /// The anchor, once chosen.
    pub anchor: Option<LiveAnchorDto>,
    /// Local mode only: the first GPS fix that met the georeference
    /// threshold (`origin: first_fix`). Recorded for reference; it never
    /// moves local poses.
    pub georeference: Option<LiveAnchorDto>,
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
    /// The relative pose producer, once one has been accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relative: Option<LiveRelativeStatusDto>,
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
    /// The local-mode georeference, if it was recorded during this batch.
    pub georeference: Option<LiveAnchorDto>,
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
    /// Inbox state after the batch; present only when the batch was
    /// drained from the session's bounded inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<LiveInboxDto>,
}

/// The session's bounded inbox between the data channel and processing
/// (docs/live-ingest.md#bounded-inbox). Every message offered is counted
/// exactly once: still queued, drained into a batch, or in one of the shed
/// and refused counters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LiveInboxDto {
    /// Most messages the inbox holds.
    pub capacity: u32,
    /// Messages waiting now.
    pub queued: u32,
    /// Most messages ever waiting at once.
    pub peak: u32,
    /// Messages offered since the session started.
    pub offered: U64String,
    /// Messages handed to processing.
    pub drained: U64String,
    /// Motion samples shed to make room. Motion is retained only and never
    /// integrated, so shedding it changes no scene state.
    pub shed_motion: U64String,
    /// Orientations dropped because a newer queued orientation superseded
    /// them.
    pub coalesced_orientation: U64String,
    /// Messages that would have been rejected as invalid, shed to make room.
    pub shed_invalid: U64String,
    /// Hello, GPS, screen or unsuperseded orientation messages refused
    /// because the inbox was full of messages it may not shed.
    pub refused: U64String,
    /// Messages over 2048 bytes, refused before queueing.
    pub oversized: U64String,
    /// How far processing is behind in the phone's own clock: newest
    /// offered sample `t_us` minus the oldest queued sample `t_us`, in
    /// microseconds; 0 when nothing timed is queued.
    pub backlog_us: U64String,
    /// Desktop depth frames offered to the keep-only-latest depth slot.
    pub depth_offered: U64String,
    /// Depth frames taken from the slot and processed.
    pub depth_drained: U64String,
    /// Depth frames replaced in the slot by a newer frame before they were
    /// processed. A superseded frame committed nothing.
    pub depth_superseded: U64String,
    /// Whether a depth frame is waiting in the slot. It waits while sensor
    /// messages are queued, so depth never delays a sensor batch.
    pub depth_pending: bool,
}

/// A live ingest answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum LiveIngestEventDto {
    /// The batch was processed (possibly with per-message rejects).
    Batch(Box<LiveBatchDto>),
    /// A desktop depth frame was processed (possibly refused).
    Depth(Box<crate::live_depth::LiveDepthResultDto>),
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
    /// One pooled relative depth frame (desktop → core).
    pub depth_frame: crate::live_depth::LiveDepthFrameDto,
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    #[test]
    fn visibility_requires_a_versioned_sequenced_transition() {
        let mut v = json!({"v":1,"kind":"visibility","seq":"7","t_us":"42","state":"paused"});
        for (state, expected) in [
            ("paused", PhoneState::Paused),
            ("resumed", PhoneState::Resumed),
        ] {
            v["state"] = json!(state);
            let sample = LiveSample::Visibility(expected);
            assert_eq!(sample.kind(), "visibility");
            assert_eq!(
                parse(&v),
                Ok(LiveMessage::Sample {
                    seq: 7,
                    t_us: 42,
                    sample
                })
            );
        }
        for (field, value) in [
            ("state", json!("live")),
            ("extra", json!(true)),
            ("seq", json!("01")),
            ("t_us", json!("18446744073709551616")),
            ("v", json!(2)),
        ] {
            let mut bad = v.clone();
            bad[field] = value;
            assert!(parse(&bad).is_err());
        }
    }

    const SOURCE: &str = "0123456789abcdef0123456789ABCDEF";

    fn hello() -> Value {
        json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":"1000","ua":"Mozilla/5.0 (Linux; Android 16; Pixel 7)"})
    }

    fn gps() -> Value {
        json!({"v":1,"kind":"gps","seq":"0","t_us":"2000","fix_unix_ms":"1765800000001",
           "lat_deg":-33.86,"lon_deg":151.2,"alt_ellipsoid_m":40.5,"h_acc_m":4.5,
           "v_acc_m":3.0,"heading_deg":null,"speed_mps":0.4})
    }

    fn orientation() -> Value {
        json!({"v":1,"kind":"orientation","seq":"1","t_us":"3000","absolute":true,
           "quat_xyzw":[0.0,0.0,0.0,1.0004]})
    }

    fn motion() -> Value {
        json!({"v":1,"kind":"motion","seq":"2","t_us":"4000","accel_mps2":[0.1,-0.2,0.05],
           "accel_incl_gravity_mps2":[0.1,9.6,0.3],"gyro_rps":null,"interval_ms":16.7})
    }

    fn with(mut base: Value, field: &str, value: Value) -> String {
        base[field] = value;
        base.to_string()
    }

    fn parse(v: &Value) -> Result<LiveMessage, LiveParseError> {
        parse_live_message(&v.to_string())
    }

    #[test]
    fn accepts_each_kind_and_normalizes() {
        let LiveMessage::Hello(h) = parse(&hello()).unwrap() else {
            panic!("hello");
        };
        assert_eq!(h.source, SOURCE.to_ascii_lowercase());
        assert_eq!((h.wall_unix_ms, h.t_us), (1_765_800_000_000, 1000));
        let LiveMessage::Sample { seq, t_us, sample } = parse(&gps()).unwrap() else {
            panic!("gps");
        };
        assert_eq!((seq, t_us, sample.kind()), (0, 2000, "gps"));
        let LiveSample::Gps(g) = sample else {
            panic!("gps sample")
        };
        assert_eq!(g.alt_ellipsoid_m, Some(40.5));
        assert_eq!(g.heading_deg, None);
        let LiveMessage::Sample { sample, .. } = parse(&orientation()).unwrap() else {
            panic!("orientation");
        };
        assert_eq!(sample.kind(), "orientation");
        let LiveSample::Orientation(o) = sample else {
            panic!("orientation sample")
        };
        // Within tolerance, divided by its norm.
        assert_eq!(o.quat_xyzw, [0.0, 0.0, 0.0, 1.0]);
        let LiveMessage::Sample { sample, .. } = parse(&motion()).unwrap() else {
            panic!("motion");
        };
        assert_eq!(sample.kind(), "motion");
        // Nullable fields may also be omitted.
        let mut sparse = gps();
        let map = sparse.as_object_mut().unwrap();
        for key in ["alt_ellipsoid_m", "v_acc_m", "heading_deg", "speed_mps"] {
            map.remove(key);
        }
        assert!(parse(&sparse).is_ok());
    }

    #[test]
    fn size_version_and_kind_are_checked_in_order() {
        let mut big = hello();
        big["ua"] = json!("a".repeat(LIVE_MAX_MESSAGE_BYTES));
        // Oversized wins over every other problem.
        assert_eq!(parse(&big), Err(LiveParseError::TooLarge));
        let exact = format!("{:width$}", "", width = LIVE_MAX_MESSAGE_BYTES);
        assert_eq!(parse_live_message(&exact), Err(LiveParseError::Malformed));
        assert_eq!(
            parse_live_message(&with(gps(), "v", json!(2))),
            Err(LiveParseError::UnsupportedVersion)
        );
        // An unsupported version is reported before an unknown kind.
        let mut both = gps();
        both["v"] = json!(0);
        both["kind"] = json!("lidar");
        assert_eq!(parse(&both), Err(LiveParseError::UnsupportedVersion));
        assert_eq!(
            parse_live_message(&with(gps(), "kind", json!("lidar"))),
            Err(LiveParseError::UnknownKind)
        );
        for bad in [
            "",
            "[]",
            "{",
            "null",
            r#"{"kind":"gps"}"#,
            r#"{"v":"1","kind":"gps"}"#,
            r#"{"v":1.5,"kind":"gps"}"#,
            r#"{"v":-1,"kind":"gps"}"#,
            r#"{"v":1}"#,
            r#"{"v":1,"kind":7}"#,
        ] {
            assert_eq!(
                parse_live_message(bad),
                Err(LiveParseError::Malformed),
                "{bad}"
            );
        }
        // Unknown fields, missing fields, wrong types.
        assert_eq!(
            parse_live_message(&with(gps(), "extra", json!(1))),
            Err(LiveParseError::Malformed)
        );
        let mut missing = gps();
        missing.as_object_mut().unwrap().remove("h_acc_m");
        assert_eq!(parse(&missing), Err(LiveParseError::Malformed));
        assert_eq!(
            parse_live_message(&with(gps(), "seq", json!(5))),
            Err(LiveParseError::Malformed)
        );
        assert_eq!(
            parse_live_message(&with(orientation(), "quat_xyzw", json!([0, 0, 1]))),
            Err(LiveParseError::Malformed)
        );
    }

    #[test]
    fn non_finite_numbers_cannot_be_smuggled_in() {
        // JSON has no NaN/Infinity tokens, and an out-of-range literal is not a
        // finite f64: both are malformed.
        for text in [
            gps().to_string().replace("4.5", "NaN"),
            gps().to_string().replace("4.5", "Infinity"),
            gps().to_string().replace("4.5", "1e999"),
            gps().to_string().replace("-33.86", "-1e400"),
        ] {
            assert_eq!(
                parse_live_message(&text),
                Err(LiveParseError::Malformed),
                "{text}"
            );
        }
        // The finite checks themselves, for validated values.
        assert_eq!(
            finite("x", f64::NAN),
            Err(LiveParseError::NonFinite { field: "x" })
        );
        assert_eq!(
            bounded_vector("gyro_rps", [0.0, f64::INFINITY, 0.0], 1.0),
            Err(LiveParseError::NonFinite { field: "gyro_rps" })
        );
        assert_eq!(
            unit_quaternion([f64::NAN, 0.0, 0.0, 1.0]),
            Err(LiveParseError::NonFinite { field: "quat_xyzw" })
        );
        assert_eq!(
            within("lat_deg", f64::NEG_INFINITY, -90.0, 90.0),
            Err(LiveParseError::NonFinite { field: "lat_deg" })
        );
        assert_eq!(
            accuracy("h_acc_m", f64::INFINITY),
            Err(LiveParseError::NonFinite { field: "h_acc_m" })
        );
    }

    #[test]
    fn decimal_strings_distinguish_malformed_from_overflow() {
        assert_eq!(u64_field("seq", "18446744073709551615"), Ok(u64::MAX));
        for bad in ["", "01", "-1", "+1", " 1", "1.0", "1e3", "0x10", "١"] {
            assert_eq!(
                u64_field("seq", bad),
                Err(LiveParseError::InvalidU64 { field: "seq" }),
                "{bad:?}"
            );
        }
        for big in ["18446744073709551616", "99999999999999999999999"] {
            assert_eq!(
                u64_field("t_us", big),
                Err(LiveParseError::U64Overflow { field: "t_us" })
            );
        }
        assert_eq!(
            parse_live_message(&with(gps(), "t_us", json!("18446744073709551616"))),
            Err(LiveParseError::U64Overflow { field: "t_us" })
        );
        assert_eq!(
            parse_live_message(&with(hello(), "wall_unix_ms", json!("007"))),
            Err(LiveParseError::InvalidU64 {
                field: "wall_unix_ms"
            })
        );
        assert_eq!(
            parse_live_message(&with(motion(), "seq", json!("1.5"))),
            Err(LiveParseError::InvalidU64 { field: "seq" })
        );
        assert_eq!(
            parse_live_message(&with(gps(), "fix_unix_ms", json!(""))),
            Err(LiveParseError::InvalidU64 {
                field: "fix_unix_ms"
            })
        );
        assert_eq!(
            parse_live_message(&with(orientation(), "t_us", json!("x"))),
            Err(LiveParseError::InvalidU64 { field: "t_us" })
        );
    }

    #[test]
    fn ranges_are_closed_where_documented() {
        let out = |field| Err(LiveParseError::OutOfRange { field });
        let gps_case = |field: &str, value: Value| parse_live_message(&with(gps(), field, value));
        assert!(gps_case("lat_deg", json!(90.0)).is_ok());
        assert!(gps_case("lat_deg", json!(-90.0)).is_ok());
        assert_eq!(gps_case("lat_deg", json!(90.000_001)), out("lat_deg"));
        assert!(gps_case("lon_deg", json!(-180.0)).is_ok());
        assert_eq!(gps_case("lon_deg", json!(180.5)), out("lon_deg"));
        assert_eq!(gps_case("h_acc_m", json!(0.0)), out("h_acc_m"));
        assert_eq!(gps_case("h_acc_m", json!(-1.0)), out("h_acc_m"));
        assert!(gps_case("h_acc_m", json!(MAX_ACCURACY_M)).is_ok());
        assert_eq!(
            gps_case("h_acc_m", json!(MAX_ACCURACY_M + 1.0)),
            out("h_acc_m")
        );
        assert_eq!(gps_case("v_acc_m", json!(0.0)), out("v_acc_m"));
        assert_eq!(
            gps_case("alt_ellipsoid_m", json!(-12_000.1)),
            out("alt_ellipsoid_m")
        );
        assert!(gps_case("heading_deg", json!(0.0)).is_ok());
        assert_eq!(gps_case("heading_deg", json!(360.0)), out("heading_deg"));
        assert_eq!(gps_case("heading_deg", json!(-0.1)), out("heading_deg"));
        assert_eq!(gps_case("speed_mps", json!(-0.1)), out("speed_mps"));
        assert_eq!(gps_case("speed_mps", json!(501.0)), out("speed_mps"));
        let motion_case =
            |field: &str, value: Value| parse_live_message(&with(motion(), field, value));
        assert_eq!(motion_case("interval_ms", json!(0.0)), out("interval_ms"));
        assert!(motion_case("interval_ms", json!(1000.0)).is_ok());
        assert_eq!(
            motion_case("interval_ms", json!(1000.1)),
            out("interval_ms")
        );
        assert_eq!(
            motion_case("accel_mps2", json!([150.0, 150.0, 0.0])),
            out("accel_mps2")
        );
        assert_eq!(
            motion_case("accel_incl_gravity_mps2", json!([0.0, 0.0, -201.0])),
            out("accel_incl_gravity_mps2")
        );
        assert_eq!(
            motion_case("gyro_rps", json!([0.0, 51.0, 0.0])),
            out("gyro_rps")
        );
        assert!(motion_case("gyro_rps", json!([0.0, 49.9, 0.0])).is_ok());
    }

    #[test]
    fn quaternion_tolerance_and_text_rules() {
        let quat = |q: Value| parse_live_message(&with(orientation(), "quat_xyzw", q));
        assert!(quat(json!([0.0, 0.0, 0.0, 1.0 + QUAT_NORM_TOLERANCE * 0.9])).is_ok());
        assert!(quat(json!([0.0, 0.0, 0.0, -(1.0 - QUAT_NORM_TOLERANCE * 0.9)])).is_ok());
        for bad in [
            json!([0.0, 0.0, 0.0, 1.0 + QUAT_NORM_TOLERANCE * 1.1]),
            json!([0.0, 0.0, 0.0, 0.0]),
            json!([1.0, 1.0, 0.0, 0.0]),
        ] {
            assert_eq!(quat(bad), Err(LiveParseError::RotationNotUnit));
        }
        let h = std::f64::consts::FRAC_1_SQRT_2;
        let LiveMessage::Sample {
            sample: LiveSample::Orientation(o),
            ..
        } = quat(json!([h * 1.0005, 0.0, 0.0, h * 1.0005])).unwrap()
        else {
            panic!("orientation");
        };
        let [x, y, z, w] = o.quat_xyzw;
        assert!(((x * x + y * y + z * z + w * w).sqrt() - 1.0).abs() < 1e-12);

        let text = |field: &str, value: Value| parse_live_message(&with(hello(), field, value));
        let invalid = |field| Err(LiveParseError::InvalidText { field });
        assert_eq!(text("source", json!("abc")), invalid("source"));
        assert_eq!(
            text("source", json!(format!("{}g", &SOURCE[1..]))),
            invalid("source")
        );
        assert_eq!(
            text("source", json!(format!("{SOURCE}0"))),
            invalid("source")
        );
        assert_eq!(text("ua", json!("tab\there")), invalid("ua"));
        assert!(text("ua", json!("é".repeat(UA_MAX_CHARS))).is_ok());
        assert_eq!(
            text("ua", json!("a".repeat(UA_MAX_CHARS + 1))),
            invalid("ua")
        );
        assert_eq!(
            text("clock", json!("wall")),
            Err(LiveParseError::UnsupportedClock)
        );
    }

    #[test]
    fn errors_name_their_code_and_field() {
        let all = [
            LiveParseError::TooLarge,
            LiveParseError::Malformed,
            LiveParseError::UnsupportedVersion,
            LiveParseError::UnknownKind,
            LiveParseError::InvalidU64 { field: "seq" },
            LiveParseError::U64Overflow { field: "seq" },
            LiveParseError::NonFinite { field: "lat_deg" },
            LiveParseError::OutOfRange { field: "lat_deg" },
            LiveParseError::InvalidText { field: "ua" },
            LiveParseError::UnsupportedClock,
            LiveParseError::RotationNotUnit,
            LiveParseError::TrackingMismatch { field: "tracking" },
        ];
        for e in all {
            let wire = serde_json::to_value(e.code()).unwrap();
            assert_eq!(wire, json!(e.code().as_str()));
            assert!(e.to_string().starts_with(e.code().as_str()));
            if let Some(field) = e.field() {
                assert!(e.to_string().ends_with(field));
            }
        }
        for code in [
            LiveRejectCode::NoHello,
            LiveRejectCode::HelloConflict,
            LiveRejectCode::ConflictingDuplicate,
            LiveRejectCode::OutsideWindow,
            LiveRejectCode::BeforeHello,
            LiveRejectCode::VisibilityConflict,
            LiveRejectCode::PoseRejected,
            LiveRejectCode::JournalFull,
            LiveRejectCode::SceneRefused,
            LiveRejectCode::UnknownSource,
            LiveRejectCode::OutOfOrder,
        ] {
            assert_eq!(serde_json::to_value(code).unwrap(), json!(code.as_str()));
        }
    }

    #[test]
    fn schema_documents_both_directions() {
        let schema = serde_json::to_value(schemars::schema_for!(LiveSensorsSchema)).unwrap();
        let text = schema.to_string();
        for needle in [
            "phone-perf",
            "quat_xyzw",
            "pose_rejected",
            "pose_rejects",
            "relative_pose",
            "tracking_mismatch",
        ] {
            assert!(text.contains(needle), "{needle}");
        }
    }

    proptest! {
        #[test]
        fn arbitrary_text_never_panics(text in ".{0,300}") {
            let _ = parse_live_message(&text);
        }

        #[test]
        fn decimal_round_trip(v in any::<u64>()) {
            prop_assert_eq!(u64_field("seq", &v.to_string()), Ok(v));
            let overflowed = format!("{v}0");
            if v > u64::MAX / 10 {
                prop_assert_eq!(
                    u64_field("seq", &overflowed),
                    Err(LiveParseError::U64Overflow { field: "seq" })
                );
            }
        }

        #[test]
        fn accepted_quaternions_are_unit(
            q in prop::array::uniform4(-1.0f64..1.0),
            scale in 0.0f64..2.0,
        ) {
            let [x, y, z, w] = q;
            let n = (x * x + y * y + z * z + w * w).sqrt();
            prop_assume!(n > 1e-3);
            let scaled = q.map(|c| c / n * scale);
            match unit_quaternion(scaled) {
                Ok(u) => {
                    prop_assert!((scale - 1.0).abs() <= QUAT_NORM_TOLERANCE + 1e-12);
                    let [a, b, c, d] = u;
                    prop_assert!(((a * a + b * b + c * c + d * d).sqrt() - 1.0).abs() < 1e-12);
                }
                Err(e) => {
                    prop_assert_eq!(e, LiveParseError::RotationNotUnit);
                    prop_assert!((scale - 1.0).abs() >= QUAT_NORM_TOLERANCE - 1e-12);
                }
            }
        }

        #[test]
        fn latitude_outside_range_is_refused(lat in prop_oneof![-1e6f64..-90.000_001, 90.000_001f64..1e6]) {
            prop_assert_eq!(
                parse_live_message(&with(gps(), "lat_deg", json!(lat))),
                Err(LiveParseError::OutOfRange { field: "lat_deg" })
            );
        }

        #[test]
        fn valid_fixes_round_trip(
            lat in -90.0f64..=90.0,
            lon in -180.0f64..=180.0,
            acc in 0.001f64..=MAX_ACCURACY_M,
            seq in any::<u64>(),
        ) {
            let mut v = gps();
            v["lat_deg"] = json!(lat);
            v["lon_deg"] = json!(lon);
            v["h_acc_m"] = json!(acc);
            v["seq"] = json!(seq.to_string());
            let LiveMessage::Sample { seq: got, sample: LiveSample::Gps(g), .. } = parse(&v).unwrap() else {
                panic!("gps");
            };
            prop_assert_eq!(got, seq);
            // serde_json's default float parser may differ from the shortest
            // round-trip text by one unit in the last place.
            for (got, want) in [(g.lat_deg, lat), (g.lon_deg, lon), (g.h_acc_m, acc)] {
                prop_assert!((got - want).abs() <= want.abs() * 1e-15, "{got} vs {want}");
            }
        }
    }

    #[test]
    fn screen_angles_are_the_four_quadrants() {
        for angle in [0u16, 90, 180, 270] {
            let text =
                json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":angle}).to_string();
            let LiveMessage::Sample { seq, t_us, sample } = parse_live_message(&text).unwrap()
            else {
                panic!("screen");
            };
            assert_eq!((seq, t_us), (4, 9));
            assert_eq!(
                sample,
                LiveSample::Screen(ScreenSample { angle_deg: angle })
            );
            assert_eq!(sample.kind(), "screen");
        }
        for bad in [json!(45), json!(360), json!(-90)] {
            let text =
                json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":bad}).to_string();
            let err = parse_live_message(&text).unwrap_err();
            assert!(
                matches!(
                    err,
                    LiveParseError::OutOfRange { field: "angle_deg" } | LiveParseError::Malformed
                ),
                "{bad}: {err:?}"
            );
        }
        let fractional =
            json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":90.5}).to_string();
        assert_eq!(
            parse_live_message(&fractional),
            Err(LiveParseError::Malformed)
        );
        let extra = json!({"v":1,"kind":"screen","seq":"4","t_us":"9","angle_deg":0,"type":"x"})
            .to_string();
        assert_eq!(parse_live_message(&extra), Err(LiveParseError::Malformed));
    }

    fn relative() -> Value {
        json!({"v":1,"kind":"relative_pose","source":"desktop-vio:frame-tap","seq":"0",
           "t_us":"7000","tracking":"tracking","reset":false,"position_m":[0.5,-1.25,0.0],
           "quat_xyzw":[0.0,0.0,0.0,1.0002],"sigma_m":0.05})
    }

    #[test]
    fn relative_poses_parse_with_their_own_source_and_sequence() {
        let Ok(LiveMessage::RelativePose(r)) = parse(&relative()) else {
            panic!("relative pose");
        };
        assert_eq!(
            (r.source.as_str(), r.seq, r.t_us),
            ("desktop-vio:frame-tap", 0, 7000)
        );
        assert_eq!((r.tracking, r.reset), (LiveTrackingDto::Tracking, false));
        let pose = r.pose.unwrap();
        assert_eq!(pose.position_m, [0.5, -1.25, 0.0]);
        assert_eq!(pose.quat_xyzw, [0.0, 0.0, 0.0, 1.0]);
        assert_eq!(pose.sigma_m, 0.05);
        let mut limited = relative();
        limited["tracking"] = json!("limited");
        limited["reset"] = json!(true);
        let Ok(LiveMessage::RelativePose(r)) = parse(&limited) else {
            panic!("limited");
        };
        assert_eq!((r.tracking, r.reset), (LiveTrackingDto::Limited, true));
        // Lost: no pose, the fields null or absent, no reset.
        let mut lost = relative();
        lost["tracking"] = json!("lost");
        for field in ["position_m", "quat_xyzw", "sigma_m"] {
            lost[field] = Value::Null;
        }
        let Ok(LiveMessage::RelativePose(r)) = parse(&lost) else {
            panic!("lost");
        };
        assert_eq!((r.tracking, r.pose), (LiveTrackingDto::Lost, None));
        let map = lost.as_object_mut().unwrap();
        for field in ["position_m", "quat_xyzw", "sigma_m"] {
            map.remove(field);
        }
        assert!(parse(&lost).is_ok());
        // Boundaries.
        let case = |field: &str, value: Value| parse_live_message(&with(relative(), field, value));
        assert!(case("position_m", json!([2000.0, -2000.0, 0.0])).is_ok());
        assert!(case("sigma_m", json!(RELATIVE_MAX_SIGMA_M)).is_ok());
        assert!(case("source", json!(format!("a:{}", "x".repeat(64)))).is_ok());
        assert!(case("source", json!("vio2-b:x")).is_ok());
        assert!(case("source", json!(format!("{}:A.b_c-9", "a".repeat(32)))).is_ok());
    }

    #[test]
    fn relative_pose_refusals() {
        let case = |field: &str, value: Value| parse_live_message(&with(relative(), field, value));
        let out = |field| Err(LiveParseError::OutOfRange { field });
        let mismatch = |field| Err(LiveParseError::TrackingMismatch { field });
        assert_eq!(
            case("position_m", json!([2000.1, 0.0, 0.0])),
            out("position_m")
        );
        assert_eq!(
            case("position_m", json!([0.0, 0.0, -1e9])),
            out("position_m")
        );
        assert_eq!(case("sigma_m", json!(0.0)), out("sigma_m"));
        assert_eq!(case("sigma_m", json!(100.5)), out("sigma_m"));
        assert_eq!(
            case("quat_xyzw", json!([0.0, 0.0, 0.0, 0.5])),
            Err(LiveParseError::RotationNotUnit)
        );
        assert_eq!(
            case("quat_xyzw", json!([0.0, 0.0, 1.0])),
            Err(LiveParseError::Malformed)
        );
        assert_eq!(
            case("tracking", json!("relocalizing")),
            Err(LiveParseError::Malformed)
        );
        assert_eq!(
            case("seq", json!("01")),
            Err(LiveParseError::InvalidU64 { field: "seq" })
        );
        assert_eq!(
            case("t_us", json!("18446744073709551616")),
            Err(LiveParseError::U64Overflow { field: "t_us" })
        );
        // Non-finite values cannot be written in JSON; the checks still exist.
        assert_eq!(
            within("position_m", f64::NAN, -1.0, 1.0),
            Err(LiveParseError::NonFinite {
                field: "position_m"
            })
        );
        assert_eq!(
            parse_live_message(&relative().to_string().replace("0.05", "1e999")),
            Err(LiveParseError::Malformed)
        );
        for source in [
            "",
            "desktop-vio",
            ":name",
            "desktop-vio:",
            "Desktop:x",
            "9vio:x",
            "desk top:x",
            "vio:a b",
            "vio:a:b",
            "vio:é",
        ] {
            assert_eq!(
                case("source", json!(source)),
                Err(LiveParseError::InvalidText { field: "source" }),
                "{source:?}"
            );
        }
        assert_eq!(
            case("source", json!(format!("{}:x", "a".repeat(33)))),
            Err(LiveParseError::InvalidText { field: "source" })
        );
        assert_eq!(
            case("source", json!(format!("a:{}", "x".repeat(65)))),
            Err(LiveParseError::InvalidText { field: "source" })
        );
        // The pose fields must match the tracking state.
        let mut lost_with_pose = relative();
        lost_with_pose["tracking"] = json!("lost");
        assert_eq!(parse(&lost_with_pose), mismatch("tracking"));
        let mut lost_reset = relative();
        lost_reset["tracking"] = json!("lost");
        lost_reset["reset"] = json!(true);
        for field in ["position_m", "quat_xyzw", "sigma_m"] {
            lost_reset[field] = Value::Null;
        }
        assert_eq!(parse(&lost_reset), mismatch("reset"));
        for field in ["position_m", "quat_xyzw", "sigma_m"] {
            assert_eq!(case(field, Value::Null), mismatch("tracking"), "{field}");
        }
        assert_eq!(
            parse_live_message(&with(relative(), "extra", json!(0))),
            Err(LiveParseError::Malformed)
        );
        let error = LiveParseError::TrackingMismatch { field: "reset" };
        assert_eq!(error.to_string(), "tracking_mismatch: reset");
    }
}
