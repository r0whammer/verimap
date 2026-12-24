//! Finding the surface under the pointer.
//!
//! A scan is a cloud of soft, semi-transparent blobs, so there is no mesh to
//! hit. The surface is taken as the distance at which the blobs along the ray
//! have together become half opaque, which is where the eye sees it.

use glam::{Quat, Vec3};

use crate::camera::Ray;

/// The part of one splat that picking needs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Splat {
    /// Center.
    pub position: Vec3,
    /// Orientation of the three axes.
    pub rotation: Quat,
    /// Standard deviation along each axis.
    pub scale: Vec3,
    /// Opacity at the center, from 0 to 1.
    pub opacity: f32,
}

/// Splats fade out at this many standard deviations, as in the renderer.
const REACH: f32 = 3.0;
/// Opacity at which a ray counts as stopped.
const SURFACE_OPACITY: f32 = 0.5;

/// The point where `ray` meets a surface, or `None` over empty space.
///
/// Splats closer than `nearest` are ignored, because the camera may stand
/// inside faint haze.
pub fn surface(splats: &[Splat], ray: Ray, nearest: f32) -> Option<Vec3> {
    let mut hits: Vec<(f32, f32)> = splats
        .iter()
        .filter_map(|splat| crossing(splat, ray, nearest))
        .collect();
    hits.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

    let mut clear = 1.0;
    for (distance, opacity) in hits {
        clear *= 1.0 - opacity;
        if 1.0 - clear >= SURFACE_OPACITY {
            return Some(ray.origin + ray.direction * distance);
        }
    }
    None
}

/// Distance along the ray and opacity where it passes closest to a splat.
fn crossing(splat: &Splat, ray: Ray, nearest: f32) -> Option<(f32, f32)> {
    let to_center = splat.position - ray.origin;
    let along = to_center.dot(ray.direction);
    let reach = splat.scale.max_element() * REACH;
    // Cheap test first: most splats are nowhere near the ray.
    if along + reach < nearest || to_center.length_squared() - along * along > reach * reach {
        return None;
    }
    let to_local = splat.rotation.inverse();
    let size = splat.scale.max(Vec3::splat(1e-9));
    let origin = to_local * -to_center / size;
    let direction = to_local * ray.direction / size;
    let distance = -origin.dot(direction) / direction.length_squared();
    let spread = (origin + direction * distance).length_squared();
    (distance >= nearest && spread <= REACH * REACH)
        .then(|| (distance, splat.opacity * (-0.5 * spread).exp()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORWARD: Ray = Ray {
        origin: Vec3::ZERO,
        direction: Vec3::Z,
    };

    fn blob(position: Vec3, scale: Vec3, opacity: f32) -> Splat {
        Splat {
            position,
            rotation: Quat::IDENTITY,
            scale,
            opacity,
        }
    }

    fn wall(z: f32, opacity: f32) -> Vec<Splat> {
        (-5..=5)
            .flat_map(|x| (-5..=5).map(move |y| (x, y)))
            .map(|(x, y)| {
                blob(
                    Vec3::new(x as f32 * 0.1, y as f32 * 0.1, z),
                    Vec3::new(0.1, 0.1, 0.001),
                    opacity,
                )
            })
            .collect()
    }

    #[test]
    fn hits_the_nearest_solid_surface() {
        let mut scan = wall(5.0, 0.9);
        scan.extend(wall(2.0, 0.9));
        let hit = surface(&scan, FORWARD, 0.05);
        assert!(
            hit.is_some_and(|p| p.distance(Vec3::Z * 2.0) < 1e-3),
            "{hit:?}"
        );
    }

    #[test]
    fn sees_through_haze_and_ignores_what_is_behind_or_too_close() {
        let mut scan = wall(3.0, 0.9);
        scan.push(blob(Vec3::Z, Vec3::splat(0.2), 0.1));
        scan.push(blob(Vec3::NEG_Z, Vec3::splat(0.2), 1.0));
        scan.push(blob(Vec3::Z * 0.01, Vec3::splat(0.002), 1.0));
        let hit = surface(&scan, FORWARD, 0.05);
        assert!(hit.is_some_and(|p| (p.z - 3.0).abs() < 1e-3), "{hit:?}");
    }

    #[test]
    fn empty_space_gives_nothing() {
        assert_eq!(surface(&[], FORWARD, 0.05), None);
        assert_eq!(surface(&wall(3.0, 0.02), FORWARD, 0.05), None);
        let aside = Ray {
            direction: Vec3::X,
            ..FORWARD
        };
        assert_eq!(surface(&wall(3.0, 0.9), aside, 0.05), None);
    }

    #[test]
    fn follows_the_tilt_of_a_flat_splat() {
        // A disc tilted 45 degrees and moved aside: the ray crosses it below
        // its center.
        let tilt = Quat::from_rotation_x(std::f32::consts::FRAC_PI_4);
        let disc = Splat {
            rotation: tilt,
            ..blob(Vec3::new(0.0, 0.2, 2.0), Vec3::new(0.5, 0.5, 0.001), 1.0)
        };
        let hit = surface(&[disc], FORWARD, 0.05);
        assert!(hit.is_some_and(|p| (p.z - 1.8).abs() < 1e-2), "{hit:?}");
    }

    #[test]
    fn a_splat_without_thickness_does_not_break_picking() {
        let flat = blob(Vec3::Z, Vec3::new(0.1, 0.1, 0.0), 1.0);
        let hit = surface(&[flat], FORWARD, 0.05);
        assert!(hit.is_some_and(|p| (p.z - 1.0).abs() < 1e-3), "{hit:?}");
    }
}
