//! The phone's lens: from camera directions to pixels and back.
//!
//! Camera axes here are those of COLMAP and OpenCV: x right, y down, z
//! forward, as seen in the image. Pixel positions are continuous with the
//! origin at the outer top-left corner of the image, so the middle of the
//! top-left pixel is (0.5, 0.5).

use crate::math::{V3, v3};
use crate::options::Options;

/// A pinhole lens with optional radial distortion (COLMAP's `OPENCV` model
/// with `p1 = p2 = 0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Focal length in pixels, the same in both directions.
    pub focal: f64,
    /// Radial distortion; zero without the option.
    pub k1: f64,
    /// Second radial term.
    pub k2: f64,
}

impl Lens {
    /// The long side of the image spans 67 degrees, like a phone's main
    /// camera.
    pub fn new(options: &Options) -> Lens {
        let (k1, k2) = if options.distortion {
            (0.04, 0.01)
        } else {
            (0.0, 0.0)
        };
        Lens {
            width: options.width,
            height: options.height,
            focal: 0.75 * f64::from(options.width.max(options.height)),
            k1,
            k2,
        }
    }

    /// Pixel position of the optical axis: the middle of the image.
    pub fn center(&self) -> (f64, f64) {
        (f64::from(self.width) * 0.5, f64::from(self.height) * 0.5)
    }

    fn stretch(&self, x: f64, y: f64) -> f64 {
        let r2 = x * x + y * y;
        1.0 + r2 * (self.k1 + r2 * self.k2)
    }

    /// Pixel position of a point in camera axes, or `None` if it is behind
    /// the camera or outside the image.
    pub fn project(&self, p: V3) -> Option<(f64, f64)> {
        let (x, y) = (p.x / p.z, p.y / p.z);
        let k = self.stretch(x, y) * self.focal;
        let (cx, cy) = self.center();
        let (px, py) = (cx + k * x, cy + k * y);
        let inside = (0.0..2.0 * cx).contains(&px) && (0.0..2.0 * cy).contains(&py);
        (p.z > 0.0 && inside).then_some((px, py))
    }

    /// Direction, in camera axes with z = 1, that a pixel position looks in.
    pub fn ray(&self, px: f64, py: f64) -> V3 {
        let (cx, cy) = self.center();
        let bent = ((px - cx) / self.focal, (py - cy) / self.focal);
        // Each round shrinks the error at least tenfold for this lens.
        let straighten = |(x, y), _| {
            let k = self.stretch(x, y);
            (bent.0 / k, bent.1 / k)
        };
        let rounds = if self.k1 == 0.0 { 0 } else { 16 };
        let (x, y) = (0..rounds).fold(bent, straighten);
        v3(x, y, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lens(distortion: bool) -> Lens {
        Lens::new(&Options {
            distortion,
            ..Options::small()
        })
    }

    #[test]
    fn right_and_down_in_the_camera_are_right_and_down_in_the_image() {
        let lens = lens(false);
        assert_eq!(lens.project(v3(0.0, 0.0, 2.0)), Some((180.0, 320.0)));
        assert_eq!(lens.project(v3(0.5, 0.0, 2.0)), Some((300.0, 320.0)));
        assert_eq!(lens.project(v3(0.0, 1.0, 2.0)), Some((180.0, 560.0)));
        assert_eq!(lens.project(v3(0.0, 0.0, -2.0)), None);
        assert_eq!(lens.project(v3(2.0, 0.0, 2.0)), None);
        assert_eq!(lens.project(v3(0.0, 2.0, 2.0)), None);
    }

    #[test]
    fn rays_return_to_the_pixel_they_came_from() {
        for lens in [lens(false), lens(true)] {
            for (px, py) in [(0.0, 0.0), (0.5, 639.5), (180.0, 320.0), (359.9, 12.0)] {
                let (x, y) = lens.project(lens.ray(px, py) * 3.0).unwrap();
                assert!((x - px).abs() + (y - py).abs() < 1e-9, "{x} {y}");
            }
        }
    }

    #[test]
    fn distortion_moves_the_image_corners_outward_by_a_few_percent() {
        let edge = v3(0.3, 0.6, 1.0);
        let (straight, bent) = (lens(false).project(edge), lens(true).project(edge));
        let (straight, bent) = (straight.unwrap(), bent.unwrap());
        let grown = (bent.1 - 320.0) / (straight.1 - 320.0);
        assert!((1.01..1.05).contains(&grown), "{grown}");
    }
}
