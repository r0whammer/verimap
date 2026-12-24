//! What the camera reports, and the checks it must pass first.

use core::fmt;

use crate::numeric::V3;

/// Depth farther than this cannot come from a phone and is refused, in metres.
pub const MAX_DEPTH_M: f32 = 100.0;
/// Camera positions farther than this from the world's origin are refused, in
/// metres.
pub const MAX_POSITION_M: f32 = 1000.0;
/// The largest accepted depth image, in pixels.
pub const MAX_DEPTH_PIXELS: usize = 1 << 20;
/// How far the squared length of an orientation may be from 1.
const ORIENTATION_TOLERANCE: f32 = 1e-3;

/// Whether the phone knows where it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tracking {
    /// Position and orientation can be trusted.
    Good,
    /// They cannot. The update is ignored, whatever else it contains.
    Lost,
}

/// Where the camera is and which way it looks, in the world frame.
///
/// The camera's own axes are x right in the image, y down and z forward.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraPose {
    /// Position in metres.
    pub position: [f32; 3],
    /// Rotation from camera to world as a unit quaternion `[x, y, z, w]`.
    pub orientation: [f32; 4],
}

impl CameraPose {
    /// Converts a pose whose camera axes are x right, y up and z backward, as
    /// ARCore and OpenGL use. The world frame stays the same.
    pub fn from_arcore(position: [f32; 3], [x, y, z, w]: [f32; 4]) -> Self {
        Self {
            position,
            orientation: [w, z, -y, -x],
        }
    }
}

/// Lens details in pixels **of the depth image**, not of the color image.
/// Pixel centers are at whole numbers. Lens distortion must be removed first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// Horizontal focal length.
    pub fx: f32,
    /// Vertical focal length.
    pub fy: f32,
    /// Horizontal image center.
    pub cx: f32,
    /// Vertical image center.
    pub cy: f32,
}

/// A depth image, row by row from the top left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DepthImage<'a> {
    /// Pixels per row.
    pub width: u32,
    /// Number of rows.
    pub height: u32,
    /// Distance along the viewing direction in metres, not along the ray to
    /// the pixel. Zero means nothing was measured.
    pub metres: &'a [f32],
    /// Optional confidence per pixel, 0 (none) to 255 (full).
    pub confidence: Option<&'a [u8]>,
}

/// One update from the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraView<'a> {
    /// Whether the pose can be trusted.
    pub tracking: Tracking,
    /// Where the depth image was taken from.
    pub pose: CameraPose,
    /// Lens details of the depth image.
    pub lens: Lens,
    /// The depth image.
    pub depth: DepthImage<'a>,
    /// How sharp the picture is, 0 or more. Any measure works, as long as the
    /// two sharpness settings match it.
    pub sharpness: f32,
    /// Average brightness of the picture, 0 (black) to 1 (white).
    pub brightness: f32,
}

/// Why an update was refused. Nothing changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    /// NaN or an infinity.
    NotFinite {
        /// The offending value.
        field: &'static str,
    },
    /// A number that cannot be right.
    OutOfRange {
        /// The offending value.
        field: &'static str,
    },
    /// The orientation is not a unit quaternion.
    OrientationNotUnit,
    /// The depth image is empty, too large, or its data does not match its
    /// width and height.
    DepthSize,
    /// The confidence image does not have one value per depth pixel.
    ConfidenceSize,
    /// A depth is not a number, negative, or above [`MAX_DEPTH_M`].
    BadDepth {
        /// Position in the depth data.
        index: usize,
    },
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFinite { field } => write!(f, "{field}: not a finite number"),
            Self::OutOfRange { field } => write!(f, "{field}: out of range"),
            Self::OrientationNotUnit => write!(f, "orientation is not a unit quaternion"),
            Self::DepthSize => write!(f, "depth image size does not match its data"),
            Self::ConfidenceSize => write!(f, "confidence image does not match the depth image"),
            Self::BadDepth { index } => write!(f, "depth value {index} is impossible"),
        }
    }
}

impl std::error::Error for InputError {}

/// A camera that passed every check.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    pub position: V3,
    pub right: V3,
    pub down: V3,
    pub forward: V3,
    pub lens: Lens,
}

impl CameraView<'_> {
    pub(crate) fn check(&self) -> Result<Camera, InputError> {
        self.depth.check()?;
        let [px, py, pz] = self.pose.position;
        let [x, y, z, w] = self.pose.orientation;
        let Lens { fx, fy, cx, cy } = self.lens;
        // Image sides are at most 2^20, which f32 holds exactly.
        let (width, height) = (self.depth.width as f32, self.depth.height as f32);
        // From an extreme fisheye to a telescope.
        let longest = width.max(height);
        let (short, long) = (longest * 0.04, longest * 100.0);
        for (field, value, low, high) in [
            ("position.x", px, -MAX_POSITION_M, MAX_POSITION_M),
            ("position.y", py, -MAX_POSITION_M, MAX_POSITION_M),
            ("position.z", pz, -MAX_POSITION_M, MAX_POSITION_M),
            ("orientation.x", x, -2.0, 2.0),
            ("orientation.y", y, -2.0, 2.0),
            ("orientation.z", z, -2.0, 2.0),
            ("orientation.w", w, -2.0, 2.0),
            ("lens.fx", fx, short, long),
            ("lens.fy", fy, short, long),
            ("lens.cx", cx, 0.0, width),
            ("lens.cy", cy, 0.0, height),
            ("sharpness", self.sharpness, 0.0, f32::MAX),
            ("brightness", self.brightness, 0.0, 1.0),
        ] {
            if !value.is_finite() {
                return Err(InputError::NotFinite { field });
            }
            if !(low..=high).contains(&value) {
                return Err(InputError::OutOfRange { field });
            }
        }
        let norm = x * x + y * y + z * z + w * w;
        if (norm - 1.0).abs() > ORIENTATION_TOLERANCE {
            return Err(InputError::OrientationNotUnit);
        }
        let s = 2.0 / norm;
        Ok(Camera {
            position: self.pose.position,
            right: [
                1.0 - s * (y * y + z * z),
                s * (x * y + z * w),
                s * (x * z - y * w),
            ],
            down: [
                s * (x * y - z * w),
                1.0 - s * (x * x + z * z),
                s * (y * z + x * w),
            ],
            forward: [
                s * (x * z + y * w),
                s * (y * z - x * w),
                1.0 - s * (x * x + y * y),
            ],
            lens: self.lens,
        })
    }
}

impl DepthImage<'_> {
    fn check(&self) -> Result<(), InputError> {
        let pixels = u64::from(self.width) * u64::from(self.height);
        let len = self.metres.len();
        if len == 0 || len > MAX_DEPTH_PIXELS || len as u64 != pixels {
            return Err(InputError::DepthSize);
        }
        if self.confidence.is_some_and(|c| c.len() != len) {
            return Err(InputError::ConfidenceSize);
        }
        // Counting instead of stopping early lets the compiler check several
        // pixels at once. NaN fails the comparison too.
        let possible = |d: &f32| *d >= 0.0 && *d <= MAX_DEPTH_M;
        let good: usize = self.metres.iter().map(|d| usize::from(possible(d))).sum();
        if good != len {
            let index = self.metres.iter().take_while(|d| possible(d)).count();
            return Err(InputError::BadDepth { index });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numeric::dot;

    const DEPTH: [f32; 6] = [1.0, 2.0, 0.0, 1.0, 2.0, 100.0];

    fn view() -> CameraView<'static> {
        CameraView {
            tracking: Tracking::Good,
            pose: CameraPose {
                position: [1.0, 2.0, 3.0],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
            lens: Lens {
                fx: 3.0,
                fy: 3.0,
                cx: 1.0,
                cy: 0.5,
            },
            depth: DepthImage {
                width: 3,
                height: 2,
                metres: &DEPTH,
                confidence: None,
            },
            sharpness: 0.5,
            brightness: 0.5,
        }
    }

    fn error(change: impl FnOnce(&mut CameraView<'static>)) -> InputError {
        let mut v = view();
        change(&mut v);
        v.check().unwrap_err()
    }

    #[test]
    fn a_plain_view_gives_the_camera_axes() {
        let camera = view().check().unwrap();
        assert_eq!(camera.right, [1.0, 0.0, 0.0]);
        assert_eq!(camera.down, [0.0, 1.0, 0.0]);
        assert_eq!(camera.forward, [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_turned_camera_keeps_right_handed_axes() {
        let mut v = view();
        v.pose.orientation = [0.5, -0.5, 0.1, 0.7];
        let camera = v.check().unwrap();
        for (a, b) in [
            (camera.right, camera.down),
            (camera.down, camera.forward),
            (camera.forward, camera.right),
        ] {
            assert!(dot(a, b).abs() < 1e-6);
            assert!((dot(a, a) - 1.0).abs() < 1e-6);
        }
        // Rotating (0, 0, 1) by q = [x, y, z, w], worked out by hand.
        assert!((camera.forward[0] - (2.0 * (0.05 - 0.35))).abs() < 1e-6);
    }

    #[test]
    fn arcore_looks_along_negative_z_with_y_up() {
        let mut v = view();
        v.pose = CameraPose::from_arcore([0.0; 3], [0.0, 0.0, 0.0, 1.0]);
        let camera = v.check().unwrap();
        assert_eq!(camera.right, [1.0, 0.0, 0.0]);
        assert_eq!(camera.down, [0.0, -1.0, 0.0]);
        assert_eq!(camera.forward, [0.0, 0.0, -1.0]);
        // A quarter turn to the left around the world's up axis.
        let h = core::f32::consts::FRAC_1_SQRT_2;
        v.pose = CameraPose::from_arcore([0.0; 3], [0.0, h, 0.0, h]);
        let camera = v.check().unwrap();
        assert!((camera.forward[0] + 1.0).abs() < 1e-6, "{camera:?}");
        assert!((camera.down[1] + 1.0).abs() < 1e-6, "{camera:?}");
    }

    #[test]
    fn impossible_numbers_are_named() {
        let not_finite = |field| InputError::NotFinite { field };
        let out_of_range = |field| InputError::OutOfRange { field };
        assert_eq!(
            error(|v| v.pose.position[1] = f32::NAN),
            not_finite("position.y")
        );
        assert_eq!(
            error(|v| v.pose.orientation[0] = f32::INFINITY),
            not_finite("orientation.x")
        );
        assert_eq!(
            error(|v| v.sharpness = f32::INFINITY),
            not_finite("sharpness")
        );
        assert_eq!(
            error(|v| v.pose.position[0] = 1001.0),
            out_of_range("position.x")
        );
        assert_eq!(error(|v| v.lens.fx = 0.0), out_of_range("lens.fx"));
        assert_eq!(error(|v| v.lens.fy = -3.0), out_of_range("lens.fy"));
        assert_eq!(error(|v| v.lens.cx = 3.5), out_of_range("lens.cx"));
        assert_eq!(error(|v| v.sharpness = -1.0), out_of_range("sharpness"));
        assert_eq!(error(|v| v.brightness = 1.5), out_of_range("brightness"));
        assert_eq!(
            error(|v| v.pose.orientation[3] = 0.9),
            InputError::OrientationNotUnit
        );
    }

    #[test]
    fn depth_images_must_be_complete_and_possible() {
        assert_eq!(error(|v| v.depth.width = 4), InputError::DepthSize);
        assert_eq!(
            error(|v| {
                v.depth.width = 0;
                v.depth.metres = &[];
            }),
            InputError::DepthSize
        );
        assert_eq!(
            error(|v| v.depth.confidence = Some(&[1, 2])),
            InputError::ConfidenceSize
        );
        for bad in [-0.1, 100.5, f32::NAN, f32::INFINITY] {
            let depth = [1.0, 1.0, 1.0, bad, 1.0, bad];
            let mut v = view();
            v.depth.metres = &depth;
            assert_eq!(v.check(), Err(InputError::BadDepth { index: 3 }));
        }
        let large = vec![1.0; MAX_DEPTH_PIXELS + 1];
        let mut v = view();
        v.depth.metres = &large;
        assert_eq!(v.check(), Err(InputError::DepthSize));
    }

    #[test]
    fn errors_explain_themselves() {
        for (error, text) in [
            (InputError::NotFinite { field: "a" }, "a: not a finite"),
            (InputError::OutOfRange { field: "a" }, "a: out of range"),
            (InputError::OrientationNotUnit, "unit quaternion"),
            (InputError::DepthSize, "depth image size"),
            (InputError::ConfidenceSize, "confidence image"),
            (InputError::BadDepth { index: 7 }, "depth value 7"),
        ] {
            assert!(error.to_string().contains(text), "{error}");
        }
    }
}
