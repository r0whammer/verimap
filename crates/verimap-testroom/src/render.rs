//! Draws what the camera sees, one ray at a time, on the processor.

use crate::lens::Lens;
use crate::math::{Quat, V3, hash, unit, v3};
use crate::options::Options;
use crate::room::Room;
use crate::walk::{Pose, Walk};

/// Exposure time with motion blur, seconds.
const EXPOSURE_S: f64 = 1.0 / 30.0;

/// Everything needed to draw any frame.
#[derive(Debug, Clone)]
pub struct Scene {
    /// The options it was made from.
    pub options: Options,
    /// Walls and furniture.
    pub room: Room,
    /// The camera's lens.
    pub lens: Lens,
    /// The camera's path.
    pub walk: Walk,
}

/// One frame, row by row from the top left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Red, green and blue per pixel, brightened with a gamma of 2.
    pub rgb: Vec<u8>,
    /// Distance along the viewing axis (not along the ray) to the surface in
    /// the middle of each pixel, in millimeters. On a mirror this is the
    /// distance to the glass.
    pub depth_mm: Vec<u16>,
}

impl Scene {
    /// Builds the room and plans the walk.
    pub fn new(options: &Options) -> Scene {
        let lens = Lens::new(options);
        Scene {
            options: options.clone(),
            room: Room::new(options.seed, options.mirror),
            walk: Walk::new(options, &lens),
            lens,
        }
    }

    /// Seconds into the walk at which a frame is taken.
    pub fn time(&self, frame: u32) -> f64 {
        self.walk.duration_s() * f64::from(frame) / f64::from(self.options.frames)
    }

    /// The exact camera pose of a frame. With blur, this is the middle of the
    /// exposure.
    pub fn pose(&self, frame: u32) -> Pose {
        self.walk.pose(self.time(frame))
    }

    /// Pixel position at which a camera sees a point on a surface directly:
    /// not hidden, outside the image or only in the mirror.
    pub fn view(&self, camera: &Pose, point: V3) -> Option<(f64, f64)> {
        let pixel = self.lens.project(camera.to_camera(point))?;
        let to_point = point - camera.position;
        let first = self.room.cast(camera.position, to_point)?;
        let gap = (first.t - 1.0).abs() * to_point.length();
        (gap < 1e-3).then_some(pixel)
    }

    /// Draws a frame.
    pub fn render(&self, frame: u32) -> Frame {
        let (pose, time) = (self.pose(frame), self.time(frame));
        let (open, close, samples) = if self.options.blur {
            let half = EXPOSURE_S * 0.5;
            (self.walk.pose(time - half), self.walk.pose(time + half), 16)
        } else {
            (pose, pose, 4)
        };
        let (from, move_by) = (open.position, close.position - open.position);
        let (turn, end) = (open.camera_rotation(), close.camera_rotation());
        let (turn_w, turn_v) = (end.w - turn.w, end.v - turn.v);
        let spread = 1.0 / self.lens.focal;
        let seed = hash(u64::from(self.options.seed), u64::from(frame));

        let pixels = (0..self.lens.height).flat_map(|y| (0..self.lens.width).map(move |x| (x, y)));
        let mut rgb = Vec::new();
        let mut depth_mm = Vec::new();
        for (x, y) in pixels {
            let random = hash(hash(seed, u64::from(y)), u64::from(x));
            let (x, y) = (f64::from(x), f64::from(y));
            let mut sum = v3(0.0, 0.0, 0.0);
            for sample in 0..samples {
                let n = f64::from(sample);
                // An even spread of points over the pixel (the R2 sequence).
                let place = |step: f64| (0.5 + n * step) - (0.5 + n * step).floor();
                let ray = self
                    .lens
                    .ray(x + place(0.754_877_666), y + place(0.569_840_291));
                // Within an exposure the turn is so small that blending the
                // two rotations is exact to far less than a pixel.
                let part = (n + unit(random)) / f64::from(samples);
                let rotation = Quat {
                    w: turn.w + turn_w * part,
                    v: turn.v + turn_v * part,
                };
                let light = self
                    .room
                    .light(from + move_by * part, rotation.rotate(ray), spread);
                sum = sum + light;
            }
            let light = sum * (1.0 / f64::from(samples));
            rgb.extend(self.develop(light, random));
            let hit = self
                .room
                .cast(pose.position, pose.look(self.lens.ray(x + 0.5, y + 0.5)));
            depth_mm.push(millimeters(hit.map_or(0.0, |hit| hit.t)));
        }
        Frame { rgb, depth_mm }
    }

    /// Turns light into a stored pixel, in the dark with sensor noise.
    fn develop(&self, light: V3, random: u64) -> [u8; 3] {
        let mut channels = <[f64; 3]>::from(light);
        if self.options.dark {
            for (channel, i) in channels.iter_mut().zip(1..) {
                *channel *= 0.04;
                *channel += bell(hash(random, i)) * (4e-6 + *channel * 6e-4).sqrt();
            }
        }
        channels.map(|channel| byte(channel.max(0.0).sqrt()))
    }
}

/// A roughly bell-shaped random number with mean 0 and deviation 1.
fn bell(seed: u64) -> f64 {
    2.0 * (unit(hash(seed, 1)) + unit(hash(seed, 2)) + unit(hash(seed, 3))) - 3.0
}

/// 0 to 1 as a byte.
pub(crate) fn byte(value: f64) -> u8 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
    let byte = (value.clamp(0.0, 1.0) * 255.0).round() as u8;
    byte
}

/// Meters as whole millimeters; a small room never reaches the 65 m limit.
fn millimeters(meters: f64) -> u16 {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // clamped
    let mm = (meters.clamp(0.0, 65.0) * 1000.0).round() as u16;
    mm
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tiny() -> Options {
        Options {
            width: 45,
            height: 80,
            frames: 12,
            ..Options::small()
        }
    }

    fn render(options: &Options) -> Frame {
        Scene::new(options).render(3)
    }

    fn mean(values: impl ExactSizeIterator<Item = f64>) -> f64 {
        let n = values.len() as f64;
        values.sum::<f64>() / n
    }

    /// Average brightness step between neighboring pixels.
    fn sharpness(frame: &Frame) -> f64 {
        let step = |w: &[u8]| (f64::from(w[0]) - f64::from(w[3])).abs();
        mean(
            frame
                .rgb
                .windows(4)
                .step_by(3)
                .map(step)
                .collect::<Vec<_>>()
                .into_iter(),
        )
    }

    fn brightness(frame: &Frame) -> f64 {
        mean(frame.rgb.iter().map(|b| f64::from(*b)))
    }

    #[test]
    fn frames_are_exposed_well_and_full_of_detail() {
        let frame = render(&Options {
            width: 90,
            height: 160,
            ..tiny()
        });
        assert_eq!(frame.rgb.len(), 90 * 160 * 3);
        assert_eq!(frame.depth_mm.len(), 90 * 160);
        assert!(
            (90.0..180.0).contains(&brightness(&frame)),
            "{}",
            brightness(&frame)
        );
        assert!(sharpness(&frame) > 3.0, "{}", sharpness(&frame));
        assert!(frame.depth_mm.iter().all(|mm| (400..6000).contains(mm)));
    }

    #[test]
    fn blur_softens_the_picture_but_keeps_depth_exact() {
        let sharp = Options {
            width: 60,
            height: 240,
            ..tiny()
        };
        let blurred = Options {
            blur: true,
            ..sharp.clone()
        };
        let (sharp, blurred) = (render(&sharp), render(&blurred));
        let ratio = sharpness(&blurred) / sharpness(&sharp);
        assert!(ratio < 0.96, "{ratio}");
        assert_eq!(sharp.depth_mm, blurred.depth_mm);
    }

    #[test]
    fn a_dim_room_is_dark_and_noisy() {
        let dark = Options {
            dark: true,
            ..tiny()
        };
        let (normal, dim) = (render(&tiny()), render(&dark));
        let ratio = brightness(&dim) / brightness(&normal);
        assert!((0.1..0.3).contains(&ratio), "{ratio}");
        let noise: Vec<_> = (0..normal.rgb.len())
            .map(|i| f64::from(dim.rgb[i]) - 0.2 * f64::from(normal.rgb[i]))
            .collect();
        let deviation = mean(noise.iter().map(|v| v * v)).sqrt();
        assert!((1.0..12.0).contains(&deviation), "{deviation}");
    }

    #[test]
    fn a_point_is_in_view_only_without_something_in_front() {
        let scene = Scene::new(&tiny());
        // Straight above the table, looking down.
        let above = Pose {
            position: v3(0.0, 0.0, 2.0),
            rotation: Quat {
                w: 1.0,
                v: v3(0.0, 0.0, 0.0),
            },
        };
        let (x, y) = scene.view(&above, v3(0.0, 0.2, 0.44)).unwrap();
        assert!((x - 22.5).abs() < 1e-9 && y < 40.0, "{x} {y}");
        assert_eq!(scene.view(&above, v3(0.0, 0.2, 0.01)), None);
        assert_eq!(scene.view(&above, v3(2.0, 0.0, 0.01)), None);
    }

    #[test]
    fn a_ray_that_meets_nothing_gives_black_and_no_depth() {
        let mut scene = Scene::new(&tiny());
        scene.room.solids.clear();
        let frame = scene.render(0);
        assert!(frame.rgb.iter().all(|b| *b == 0));
        assert!(frame.depth_mm.iter().all(|mm| *mm == 0));
    }

    #[test]
    fn numbers_are_stored_within_their_limits() {
        assert_eq!([-1.0, 0.5, 2.0].map(byte), [0, 128, 255]);
        assert_eq!([0.0, 1.2345, 99.0].map(millimeters), [0, 1235, 65000]);
    }
}
