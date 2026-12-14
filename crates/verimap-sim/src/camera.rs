//! Pinhole measurements. Pixel coordinates start at the upper left.
//! The optical frame is right, down, forward. Depth is axial, in metres.
use verimap_domain::{EntityClass, ObservationEnvelope};
use verimap_geometry::RigidTransform;

/// Intrinsics for square pixels and a centred principal point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Calibration {
    /// Image dimensions in pixels.
    pub size: [u32; 2],
    /// Focal length in pixels.
    pub focal_px: f64,
}

/// A camera-local identifier is meaningful only inside its source session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CameraTrack {
    /// Reporting camera.
    pub source: String,
    /// Source session.
    pub session: u32,
    /// Local track number.
    pub local: u32,
}

/// Image evidence, independent of a scene fix.
#[derive(Clone, Debug, PartialEq)]
pub struct ImageDetection {
    /// Source track.
    pub track: CameraTrack,
    /// Detector classification.
    pub class: EntityClass,
    /// Confidence in basis points.
    pub confidence_bp: u16,
    /// Left, top, right, bottom pixel edges.
    pub bounds: [f64; 4],
    /// Optical-axis depth at the box centre.
    pub depth_m: Option<f64>,
    /// Intrinsics at acquisition.
    pub calibration: Calibration,
}

/// A malformed measurement is distinct from a valid unresolved box.
#[derive(Debug, PartialEq, Eq)]
pub enum CameraError {
    /// Invalid intrinsics, box or confidence.
    InvalidImage,
    /// Non-positive depth or non-finite geometry.
    InvalidGeometry,
}

impl ImageDetection {
    /// Resolve the box centre using measured depth or an explicitly known
    /// horizontal surface. Missing pose or no forward intersection gives None.
    pub fn resolve(
        &self,
        pose: Option<RigidTransform>,
        surface_z: Option<f64>,
    ) -> Result<Option<[f64; 3]>, CameraError> {
        let [w, h] = self.calibration.size.map(f64::from);
        let f = self.calibration.focal_px;
        let [l, t, r, b] = self.bounds;
        if !(0.0 <= l
            && l < r
            && r <= w
            && 0.0 <= t
            && t < b
            && b <= h
            && f.is_finite()
            && f > 0.0
            && self.confidence_bp <= 10000)
        {
            return Err(CameraError::InvalidImage);
        }
        if self.depth_m.is_some_and(|d| !d.is_finite() || d <= 0.0)
            || surface_z.is_some_and(|z| !z.is_finite())
        {
            return Err(CameraError::InvalidGeometry);
        }
        let Some(pose) = pose else { return Ok(None) };
        let ray = [(l + r - w) / (2.0 * f), (t + b - h) / (2.0 * f), 1.0];
        let depth = if let Some(d) = self.depth_m {
            d
        } else if let Some(z) = surface_z {
            let [_, _, dz] = pose
                .rotation()
                .rotate(ray)
                .map_err(|_| CameraError::InvalidGeometry)?;
            if dz.abs() < 1e-10 {
                return Ok(None);
            }
            let [_, _, origin] = pose.translation_m();
            let d = (z - origin) / dz;
            if d <= 0.0 {
                return Ok(None);
            }
            d
        } else {
            return Ok(None);
        };
        pose.apply(ray.map(|v| v * depth))
            .map(Some)
            .map_err(|_| CameraError::InvalidGeometry)
    }
}

/// Delivered measurement with its optional normalized scene proposal.
#[derive(Debug, Clone)]
pub(crate) struct Frame {
    pub acquired_tick: u64,
    pub image: ImageDetection,
    pub fix: Option<ObservationEnvelope>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> ImageDetection {
        ImageDetection {
            track: CameraTrack {
                source: "a".into(),
                session: 1,
                local: 1,
            },
            class: EntityClass::Vehicle,
            confidence_bp: 8000,
            bounds: [55., 25., 65., 35.],
            depth_m: Some(10.),
            calibration: Calibration {
                size: [100, 80],
                focal_px: 50.,
            },
        }
    }

    #[test]
    fn depth_pose_and_forward_surface_are_explicit() {
        let mut image = sample();
        let pose = Some(RigidTransform::identity());
        assert_eq!(image.resolve(None, Some(10.)), Ok(None));
        assert_eq!(image.resolve(pose, None), Ok(Some([2., -2., 10.])));
        image.depth_m = None;
        assert_eq!(image.resolve(pose, None), Ok(None));
        assert_eq!(image.resolve(pose, Some(-1.)), Ok(None));
        assert_eq!(image.resolve(pose, Some(10.)), Ok(Some([2., -2., 10.])));
    }

    #[test]
    fn reject_bad_boxes_depth_and_calibration() {
        let mut image = sample();
        for bounds in [
            [-1., 0., 1., 1.],
            [0., 0., 101., 1.],
            [0., 0., 1., 81.],
            [1., 1., 1., 2.],
            [0., f64::NAN, 1., 1.],
        ] {
            image.bounds = bounds;
            assert_eq!(image.resolve(None, None), Err(CameraError::InvalidImage));
        }
        let mut image = sample();
        for d in [0., -1., f64::INFINITY, f64::NAN] {
            image.depth_m = Some(d);
            assert_eq!(image.resolve(None, None), Err(CameraError::InvalidGeometry));
        }
        image.calibration.focal_px = 0.;
        assert_eq!(image.resolve(None, None), Err(CameraError::InvalidImage));
    }

    #[test]
    fn local_numbers_are_scoped_to_camera_and_session() {
        let a = sample().track;
        assert_ne!(
            a,
            CameraTrack {
                source: "b".into(),
                ..a.clone()
            }
        );
        assert_ne!(
            a,
            CameraTrack {
                session: 2,
                ..a.clone()
            }
        );
    }
}
