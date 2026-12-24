//! Where the viewer stands and looks. Plain math with no graphics types.

use std::f32::consts::{FRAC_PI_2, TAU};

use glam::{Vec2, Vec3};

/// Vertical field of view, in radians.
const VERTICAL_FOV: f32 = 60.0 * std::f32::consts::PI / 180.0;
/// Keeps the view from flipping over at straight up and straight down.
const PITCH_LIMIT: f32 = FRAC_PI_2 - 0.02;

/// A camera that keeps the horizon level.
///
/// `focus` is the distance to the point that orbiting turns around.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// Position in scan units.
    pub position: Vec3,
    /// Turn around the up direction, in radians.
    pub yaw: f32,
    /// Tilt above the horizon, in radians.
    pub pitch: f32,
    /// Distance to the orbit point, in scan units.
    pub focus: f32,
    up: Vec3,
    /// Size of the scan. Speeds and clipping follow it.
    scale: f32,
}

/// One frame's worth of movement, already in radians and scan units.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Motion {
    /// Turn in place (yaw, pitch).
    pub look: Vec2,
    /// Turn around the focus point (yaw, pitch).
    pub orbit: Vec2,
    /// Move sideways, up and forward.
    pub travel: Vec3,
}

impl Motion {
    /// True when nothing moves.
    pub fn is_still(&self) -> bool {
        *self == Self::default()
    }
}

/// A picking ray with a unit direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Start of the ray.
    pub origin: Vec3,
    /// Unit direction.
    pub direction: Vec3,
}

impl Camera {
    /// Stand at `position` and look at `target`.
    ///
    /// Unusable input (no up direction, or a target at the camera) falls back
    /// to a level view instead of producing a broken camera.
    pub fn looking_at(position: Vec3, target: Vec3, up: Vec3, scale: f32) -> Self {
        let up = up.try_normalize().unwrap_or(Vec3::NEG_Y);
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        let (north, east) = level_axes(up);
        let to_target = target - position;
        let distance = to_target.length();
        let direction = to_target.try_normalize().unwrap_or(north);
        Self {
            position,
            yaw: direction.dot(east).atan2(direction.dot(north)),
            pitch: direction
                .dot(up)
                .clamp(-1.0, 1.0)
                .asin()
                .clamp(-PITCH_LIMIT, PITCH_LIMIT),
            focus: if distance > 0.0 { distance } else { scale },
            up,
            scale,
        }
    }

    /// Unit vector the camera looks along.
    pub fn forward(&self) -> Vec3 {
        let (north, east) = level_axes(self.up);
        let level = north * self.yaw.cos() + east * self.yaw.sin();
        level * self.pitch.cos() + self.up * self.pitch.sin()
    }

    /// Unit vector to the right of the view.
    pub fn right(&self) -> Vec3 {
        self.forward().cross(self.up).normalize_or_zero()
    }

    /// Size of the scan this camera moves in.
    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Apply one frame of movement.
    pub fn apply(&mut self, motion: Motion) {
        if motion.orbit != Vec2::ZERO {
            let pivot = self.position + self.forward() * self.focus;
            self.turn(motion.orbit);
            self.position = pivot - self.forward() * self.focus;
        }
        if motion.look != Vec2::ZERO {
            self.turn(motion.look);
        }
        let step = self.right() * motion.travel.x
            + self.up * motion.travel.y
            + self.forward() * motion.travel.z;
        if step.is_finite() {
            self.position += step;
        }
    }

    fn turn(&mut self, by: Vec2) {
        if by.is_finite() {
            self.yaw = (self.yaw + by.x).rem_euclid(TAU);
            self.pitch = (self.pitch + by.y).clamp(-PITCH_LIMIT, PITCH_LIMIT);
        }
    }

    /// Unit vectors to the right, up and forward in the picture.
    pub fn axes(&self) -> (Vec3, Vec3, Vec3) {
        let (right, forward) = (self.right(), self.forward());
        (right, right.cross(forward), forward)
    }

    /// Half the width and height of the view at a distance of one unit.
    pub fn half_view(&self, aspect: f32) -> Vec2 {
        Vec2::new(aspect, 1.0) * (VERTICAL_FOV * 0.5).tan()
    }

    /// Things closer than this are not drawn.
    pub fn near(&self) -> f32 {
        self.scale * 0.005
    }

    /// Radians that one point of screen height covers near the view center.
    pub fn radians_per_point(&self, view_height: f32) -> f32 {
        VERTICAL_FOV / view_height.max(1.0)
    }

    /// The ray through a point of the view. `at` runs from (0, 0) in the top
    /// left corner to (1, 1) in the bottom right one.
    pub fn ray(&self, at: Vec2, aspect: f32) -> Ray {
        let (right, up, forward) = self.axes();
        let half = self.half_view(aspect);
        let across = (at.x * 2.0 - 1.0) * half.x;
        let upward = (1.0 - at.y * 2.0) * half.y;
        Ray {
            origin: self.position,
            direction: (forward + right * across + up * upward).normalize(),
        }
    }

    /// Where a scan position appears in the view, or `None` when it is behind
    /// the camera. The result uses the same range as [`Camera::ray`].
    pub fn project(&self, position: Vec3, aspect: f32) -> Option<Vec2> {
        let (right, up, forward) = self.axes();
        let offset = position - self.position;
        let depth = offset.dot(forward);
        let at = Vec2::new(offset.dot(right), -offset.dot(up)) / (depth * self.half_view(aspect));
        (depth > self.near()).then(|| (at + 1.0) * 0.5)
    }
}

/// Two level directions that are perpendicular to each other.
fn level_axes(up: Vec3) -> (Vec3, Vec3) {
    let reference = if up.z.abs() < 0.9 { Vec3::Z } else { Vec3::Y };
    let north = (reference - up * reference.dot(up)).normalize_or_zero();
    // Positive yaw turns right.
    (north, north.cross(up))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        a.distance(b) < 1e-4
    }

    #[test]
    fn looks_at_the_target_for_any_up_direction() {
        for up in [Vec3::Y, Vec3::NEG_Y, Vec3::Z, Vec3::new(0.2, -0.9, 0.3)] {
            let target = Vec3::new(1.0, 2.5, -3.0);
            let camera = Camera::looking_at(Vec3::new(4.0, 2.0, 1.0), target, up, 5.0);
            let reached = camera.position + camera.forward() * camera.focus;
            assert!(close(reached, target), "{up}: {reached}");
            assert!((camera.right().dot(up.normalize())).abs() < 1e-5);
        }
    }

    #[test]
    fn unusable_input_still_gives_a_usable_camera() {
        let camera = Camera::looking_at(Vec3::ONE, Vec3::ONE, Vec3::ZERO, f32::NAN);
        assert!(camera.forward().is_finite());
        assert!((camera.forward().length() - 1.0).abs() < 1e-5);
        assert_eq!(camera.scale(), 1.0);
        assert!(camera.near() > 0.0);
    }

    #[test]
    fn orbiting_keeps_the_focus_point_and_looking_keeps_the_position() {
        let start = Camera::looking_at(Vec3::ZERO, Vec3::new(0.0, 0.0, 4.0), Vec3::NEG_Y, 4.0);
        let mut orbited = start;
        orbited.apply(Motion {
            orbit: Vec2::new(0.4, 0.2),
            ..Motion::default()
        });
        let pivot = |c: &Camera| c.position + c.forward() * c.focus;
        assert!(close(pivot(&orbited), pivot(&start)));
        assert!(orbited.position.distance(start.position) > 0.5);

        let mut turned = start;
        turned.apply(Motion {
            look: Vec2::new(0.4, 0.2),
            ..Motion::default()
        });
        assert_eq!(turned.position, start.position);
        assert_ne!(turned.forward(), start.forward());
    }

    #[test]
    fn turning_right_moves_the_view_to_the_right_and_pitch_stops_at_the_poles() {
        let start = Camera::looking_at(Vec3::ZERO, Vec3::Z, Vec3::NEG_Y, 1.0);
        let mut camera = start;
        camera.apply(Motion {
            look: Vec2::new(0.1, 0.0),
            ..Motion::default()
        });
        assert!(camera.forward().dot(start.right()) > 0.0);
        camera.apply(Motion {
            look: Vec2::new(0.0, 100.0),
            ..Motion::default()
        });
        assert!(camera.pitch < FRAC_PI_2);
        camera.apply(Motion {
            look: Vec2::new(f32::NAN, 0.0),
            travel: Vec3::splat(f32::INFINITY),
            ..Motion::default()
        });
        assert!(camera.forward().is_finite() && camera.position.is_finite());
    }

    #[test]
    fn travel_follows_the_view() {
        let mut camera = Camera::looking_at(Vec3::ZERO, Vec3::Z, Vec3::NEG_Y, 1.0);
        let (right, forward) = (camera.right(), camera.forward());
        camera.apply(Motion {
            travel: Vec3::new(1.0, 2.0, 3.0),
            ..Motion::default()
        });
        assert!(close(
            camera.position,
            right + Vec3::NEG_Y * 2.0 + forward * 3.0
        ));
    }

    #[test]
    fn rays_and_projection_agree() {
        let camera = Camera::looking_at(
            Vec3::new(1.0, -1.0, 2.0),
            Vec3::new(-2.0, 0.5, 7.0),
            Vec3::NEG_Y,
            5.0,
        );
        for at in [Vec2::new(0.5, 0.5), Vec2::new(0.1, 0.8), Vec2::ONE] {
            let ray = camera.ray(at, 1.6);
            let seen = camera.project(ray.origin + ray.direction * 3.0, 1.6);
            assert!(seen.is_some_and(|seen| seen.distance(at) < 1e-3));
        }
        let behind = camera.position - camera.forward();
        assert_eq!(camera.project(behind, 1.6), None);
    }
}
