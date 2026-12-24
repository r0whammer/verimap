//! The path of the phone through the room, and what its motion sensors feel.

use std::f64::consts::{PI, TAU};

use crate::lens::Lens;
use crate::math::{Quat, V3, hash, sin_cos, smooth_step, unit, v3};
use crate::options::Options;
use crate::room::{Block, Room};

/// Time for one lap. The phone moves at about 0.4 m/s.
pub const LAP_S: f64 = 20.0;
/// Motion samples per second.
pub const MOTION_HZ: u32 = 200;
/// Standard gravity, m/s².
pub const GRAVITY: f64 = 9.80665;
/// Half axes of the oval path, metres: about 0.9 m from every wall.
const OVAL: (f64, f64) = (1.4, 0.95);
/// Direction from the middle of the room to the north-east corner.
const CORNER_ANGLE: f64 = 0.664;
/// Camera height in metres and upward tilt in radians, for each lap.
const LEVELS: [(f64, f64); 3] = [(1.4, -0.14), (1.85, -0.38), (0.95, 0.12)];

/// Position and orientation of the camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// Optical center in the world, metres.
    pub position: V3,
    /// Rotation from phone axes to world axes. Phone axes are x right, y up
    /// and z back towards the person, as seen in the image.
    pub rotation: Quat,
}

impl Pose {
    /// Rotation from COLMAP camera axes (x right, y down, z forward) to world
    /// axes: half a turn about x before the phone's rotation.
    pub fn camera_rotation(&self) -> Quat {
        let half_turn = Quat {
            w: 0.0,
            v: v3(1.0, 0.0, 0.0),
        };
        self.rotation.after(half_turn)
    }

    /// World direction of a direction in COLMAP camera axes.
    pub fn look(&self, dir: V3) -> V3 {
        self.camera_rotation().rotate(dir)
    }

    /// A world point in COLMAP camera axes; its z is the depth.
    pub fn to_camera(&self, point: V3) -> V3 {
        let inverse = self.camera_rotation().inverse();
        inverse.rotate(point - self.position)
    }
}

/// One reading of the motion sensors, in phone axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Motion {
    /// Turning speed, rad/s, right-handed.
    pub gyro: V3,
    /// Acceleration minus gravity, m/s²: a phone at rest reads +9.8 on the
    /// axis that points up.
    pub accel: V3,
}

/// A smooth walk around the room that looks across it.
#[derive(Debug, Clone)]
pub struct Walk {
    seed: u64,
    laps: u32,
    /// For the missed corner: how far, in radians, the view stays away from it.
    keep_away: Option<f64>,
}

impl Walk {
    /// Plans the walk for these options.
    pub fn new(options: &Options, lens: &Lens) -> Walk {
        let mut walk = Walk {
            seed: hash(u64::from(options.seed), 0x3A1C),
            laps: options.laps,
            keep_away: None,
        };
        if options.missed_corner {
            // The narrowest gap that keeps the whole corner out of the image.
            let sees = |gap: &f64| {
                let try_out = Walk {
                    keep_away: Some(*gap),
                    ..walk.clone()
                };
                try_out.sees(&Room::corner(), lens)
            };
            let gap = (3..18).map(|i| f64::from(i) * 0.1).find(|gap| !sees(gap));
            walk.keep_away = Some(gap.unwrap_or(1.8));
        }
        walk
    }

    /// Length of the walk.
    pub fn duration_s(&self) -> f64 {
        LAP_S * f64::from(self.laps)
    }

    /// A wave between -1 and 1 whose start depends on the seed.
    fn wave(&self, id: u64, hz: f64, t: f64) -> f64 {
        sin_cos(TAU * (hz * t + unit(hash(self.seed, id)))).0
    }

    /// Where the camera is `t` seconds into the walk.
    pub fn pose(&self, t: f64) -> Pose {
        let laps = t / LAP_S;
        // With the missed corner, walk back and forth instead of around.
        let angle = match self.keep_away {
            None => CORNER_ANGLE + TAU * laps,
            Some(gap) => CORNER_ANGLE - (PI - gap) * sin_cos(PI * (laps + 0.5)).0,
        };
        let (sin, cos) = sin_cos(angle);
        let [first, high, low] = LEVELS;
        let to_high = smooth_step((laps - 0.85) / 0.3);
        let to_low = smooth_step((laps - 1.85) / 0.3);
        let blend = |a: f64, b: f64, c: f64| a + (b - a) * to_high + (c - b) * to_low;
        // Slow swaying plus a quick shake from footsteps and hands.
        let sway = |id, slow: f64, quick: f64| {
            slow * self.wave(id, 0.37, t) + quick * self.wave(id + 10, 1.7, t)
        };
        let position = v3(
            OVAL.0 * cos + sway(1, 0.02, 0.004),
            OVAL.1 * sin + sway(2, 0.02, 0.004),
            blend(first.0, high.0, low.0) + sway(3, 0.015, 0.006),
        );
        let yaw = angle + PI + 0.2 * self.wave(4, 0.11, t) + sway(5, 0.01, 0.006);
        let pitch = blend(first.1, high.1, low.1) + 0.06 * self.wave(6, 0.17, t);
        let pitch = pitch + sway(7, 0.01, 0.006);
        let roll = sway(8, 0.03, 0.005);
        // Phone axes when it is held upright and looks east.
        let upright = Quat {
            w: 0.5,
            v: v3(0.5, -0.5, -0.5),
        };
        let rotation = Quat::about(v3(0.0, 0.0, 1.0), yaw)
            .after(Quat::about(v3(0.0, 1.0, 0.0), -pitch))
            .after(Quat::about(v3(1.0, 0.0, 0.0), roll))
            .after(upright);
        Pose { position, rotation }
    }

    /// Velocity `t` seconds into the walk, m/s in world axes.
    pub fn velocity(&self, t: f64) -> V3 {
        let h = 5e-4;
        (self.pose(t + h).position - self.pose(t - h).position) * (0.5 / h)
    }

    /// Exact sensor readings `t` seconds into the walk, from the change of
    /// the path over a millisecond.
    pub fn motion(&self, t: f64) -> Motion {
        let h = 5e-4;
        let [before, now, after] = [t - h, t, t + h].map(|t| self.pose(t));
        let speeding = before.position + after.position - now.position * 2.0;
        let accel = speeding * (1.0 / (h * h)) + v3(0.0, 0.0, GRAVITY);
        Motion {
            gyro: before.rotation.inverse().after(after.rotation).v * (1.0 / h),
            accel: now.rotation.inverse().rotate(accel),
        }
    }

    /// Whether any part of `block`, or of 0.1 m around it, is ever inside the
    /// image. Furniture in the way is ignored.
    pub fn sees(&self, block: &Block, lens: &Lens) -> bool {
        let margin = v3(0.1, 0.1, 0.1);
        let low = block.min_m - margin;
        let size = block.max_m + margin - low;
        let steps = |n: u32| (0..=n).map(move |i| f64::from(i) / f64::from(n));
        steps(self.laps * 200).any(|part| {
            let pose = self.pose(part * self.duration_s());
            let seen = |fraction: V3| {
                let point = low + size.scale(fraction);
                lens.project(pose.to_camera(point)).is_some()
            };
            steps(4).any(|x| steps(4).any(|y| steps(12).any(|z| seen(v3(x, y, z)))))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(options: &Options) -> Walk {
        Walk::new(options, &Lens::new(options))
    }

    fn times(walk: &Walk, step: f64) -> impl Iterator<Item = f64> + use<> {
        let end = walk.duration_s();
        (0..)
            .map(move |i| f64::from(i) * step)
            .take_while(move |t| *t <= end)
    }

    #[test]
    fn the_phone_is_upright_and_looks_across_the_room() {
        let full = walk(&Options::full());
        for t in times(&full, 0.25) {
            let pose = full.pose(t);
            let up = pose.rotation.rotate(v3(0.0, 1.0, 0.0));
            assert!(up.z > 0.85, "{t}: {up:?}");
            let ahead = pose.look(v3(0.0, 0.0, 1.0));
            let from_middle = v3(pose.position.x, pose.position.y, 0.0);
            assert!(ahead.dot(from_middle) < -0.6, "{t}");
            let right = pose.look(v3(1.0, 0.0, 0.0));
            assert!((ahead.cross(right).dot(up) + 1.0).abs() < 1e-12, "{t}");
        }
    }

    #[test]
    fn the_phone_keeps_clear_of_walls_and_furniture() {
        let room = Room::new(1, true);
        let full = walk(&Options::full());
        for t in times(&full, 0.1) {
            let from = full.pose(t).position;
            for i in 0..200 {
                let (sin, cos) = sin_cos(f64::from(i) * 2.4);
                let z = f64::from(i) / 100.0 - 0.995;
                let ring = (1.0 - z * z).sqrt();
                let hit = room.cast(from, v3(ring * cos, ring * sin, z)).unwrap();
                assert!(hit.t > 0.3, "{t}: {} at {}", hit.solid.name, hit.t);
            }
        }
    }

    #[test]
    fn neighboring_frames_overlap_and_move_sideways() {
        for options in [Options::small(), Options::full()] {
            let walk = walk(&options);
            let step = walk.duration_s() / f64::from(options.frames);
            for t in times(&walk, step).take(options.frames as usize - 1) {
                let (a, b) = (walk.pose(t), walk.pose(t + step));
                let moved = a.to_camera(b.position);
                assert!((0.03..0.3).contains(&moved.length()), "{t}: {moved:?}");
                assert!(moved.x.abs() > 0.6 * moved.length(), "{t}: {moved:?}");
                let forward = v3(0.0, 0.0, 1.0);
                let turned = a.look(forward).cross(b.look(forward)).length();
                assert!(turned < 0.2, "{t}: {turned}");
            }
        }
    }

    #[test]
    fn the_missed_corner_is_never_in_view() {
        for (width, height) in [(360, 640), (640, 360), (400, 400), (4096, 32)] {
            let normal = Options {
                width,
                height,
                laps: 3,
                ..Options::small()
            };
            let missed = Options {
                missed_corner: true,
                ..normal.clone()
            };
            let lens = Lens::new(&normal);
            assert!(walk(&normal).sees(&Room::corner(), &lens));
            assert!(
                !walk(&missed).sees(&Room::corner(), &lens),
                "{width}x{height}"
            );
        }
    }

    /// Adding up the sensor readings must lead along the path. This uses only
    /// the definition of the readings, not the way they were made.
    #[test]
    fn motion_readings_lead_along_the_path() {
        for missed_corner in [false, true] {
            let walk = walk(&Options {
                laps: 3,
                missed_corner,
                ..Options::small()
            });
            let dt = 1.0 / f64::from(MOTION_HZ);
            let (mut pose, mut velocity) = (walk.pose(0.0), walk.velocity(0.0));
            let mut last = walk.motion(0.0);
            for t in times(&walk, dt).skip(1) {
                let next = walk.motion(t);
                let turn = (last.gyro + next.gyro) * 0.5;
                let step = Quat::about(turn * (1.0 / turn.length()), turn.length() * dt);
                let rotation = pose.rotation.after(step);
                let felt = pose.rotation.rotate(last.accel) + rotation.rotate(next.accel);
                let accel = felt * 0.5 - v3(0.0, 0.0, GRAVITY);
                let position = pose.position + velocity * dt + accel * (0.5 * dt * dt);
                velocity = velocity + accel * dt;
                pose = Pose { position, rotation };
                last = next;
                let truth = walk.pose(t);
                let drift = (pose.position - truth.position).length();
                assert!(drift < 0.05, "{t}: {drift} m");
                let off = truth.rotation.inverse().after(pose.rotation).v.length();
                assert!(off < 1e-3, "{t}: {off}");
            }
        }
    }

    #[test]
    fn the_seed_changes_only_the_hand_shake() {
        let at = |seed| {
            walk(&Options {
                seed,
                ..Options::small()
            })
            .pose(7.0)
        };
        assert_eq!(at(1), at(1));
        let apart = (at(1).position - at(2).position).length();
        assert!(apart > 0.0 && apart < 0.1, "{apart}");
    }
}
