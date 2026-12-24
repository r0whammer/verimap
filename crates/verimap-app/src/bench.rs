//! A repeatable speed measurement: the camera turns once around while looking
//! slightly down, and every frame is timed.

use std::time::Instant;

use glam::Vec2;
use serde::{Deserialize, Serialize};

use crate::camera::{Camera, Motion};

/// Settings of a measurement, read from `bench.json`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BenchRequest {
    /// File name of the scan, next to the request.
    pub scan: String,
    /// Length of the measurement.
    pub seconds: f64,
    /// Overrides the resolution setting.
    pub resolution: Option<f32>,
    /// Overrides the shading setting.
    pub shading: Option<u8>,
    /// Overrides the splat reach setting.
    pub reach: Option<f32>,
}

/// Outcome of a measurement.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchReport {
    /// File name of the scan.
    pub scan: String,
    /// Splats in the scan.
    pub splats: usize,
    /// Size of the drawn picture.
    pub picture: [u32; 2],
    /// Graphics chip and interface.
    pub graphics: String,
    /// Seconds from the start of the app to the first picture of the scan.
    pub start_seconds: f64,
    /// Measured time.
    pub seconds: f64,
    /// Frames in that time.
    pub frames: usize,
    /// Frames per second, on average.
    pub fps: f64,
    /// Time between frames that half, 95% and 99% of them stayed under.
    pub frame_ms: [f64; 3],
    /// Frames per second in each full 30 seconds, to show slowing from heat.
    pub fps_by_half_minute: Vec<f64>,
    /// How often per second the drawing order caught up with the camera.
    pub orders_per_second: f64,
}

/// Skipped at the start, while caches and clocks settle.
const WARM_UP: f64 = 2.0;
/// Seconds for one turn.
const TURN: f64 = 20.0;

/// A running measurement.
pub struct Bench {
    /// What was asked for.
    pub request: BenchRequest,
    start: Camera,
    began: Option<Instant>,
    /// Time of every frame since the measurement began, in seconds.
    frames: Vec<f64>,
    /// Drawing orders used before the first and the last of these frames.
    orders: (usize, usize),
}

impl Bench {
    /// Prepare a measurement that starts from `start`.
    pub fn new(request: BenchRequest, start: Camera) -> Self {
        Self {
            request,
            start,
            began: None,
            frames: Vec::new(),
            orders: (0, 0),
        }
    }

    /// Record a frame, with the number of drawing orders used so far. Gives
    /// the camera to draw, or `None` at the end.
    pub fn frame(&mut self, now: Instant, orders: usize) -> Option<Camera> {
        let began = *self.began.get_or_insert(now);
        let time = now.duration_since(began).as_secs_f64();
        if time >= WARM_UP {
            if self.frames.is_empty() {
                self.orders.0 = orders;
            }
            self.orders.1 = orders;
            self.frames.push(time);
        }
        (time < WARM_UP + self.request.seconds.max(1.0)).then(|| self.camera(time))
    }

    #[expect(clippy::cast_possible_truncation, reason = "an angle needs no f64")]
    fn camera(&self, time: f64) -> Camera {
        let mut camera = self.start;
        camera.apply(Motion {
            look: Vec2::new((time / TURN * std::f64::consts::TAU) as f32, 0.0),
            ..Motion::default()
        });
        camera
    }

    /// Fill in the measured part of a report.
    pub fn finish(&self, mut report: BenchReport) -> BenchReport {
        let (Some(first), Some(last)) = (self.frames.first(), self.frames.last()) else {
            return report;
        };
        report.seconds = last - first;
        report.frames = self.frames.len() - 1;
        report.fps = rate(report.frames, report.seconds);
        report.orders_per_second = rate(self.orders.1 - self.orders.0, report.seconds);

        let mut gaps: Vec<f64> = self
            .frames
            .iter()
            .zip(self.frames.iter().skip(1))
            .map(|(from, to)| (to - from) * 1000.0)
            .collect();
        gaps.sort_unstable_by(f64::total_cmp);
        report.frame_ms = [50, 95, 99].map(|percent| {
            let index = (gaps.len() * percent / 100).min(gaps.len().saturating_sub(1));
            gaps.get(index).copied().unwrap_or(0.0)
        });

        let mut from = *first;
        while from + 30.0 <= *last {
            let count = self
                .frames
                .iter()
                .filter(|time| (from..from + 30.0).contains(*time))
                .count();
            report.fps_by_half_minute.push(rate(count, 30.0));
            from += 30.0;
        }
        report
    }
}

#[expect(
    clippy::cast_precision_loss,
    reason = "frame counts are far below 2^52"
)]
fn rate(count: usize, seconds: f64) -> f64 {
    if seconds > 0.0 {
        count as f64 / seconds
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use glam::Vec3;

    use super::*;

    fn blank() -> BenchReport {
        BenchReport {
            scan: String::new(),
            splats: 0,
            picture: [0, 0],
            graphics: String::new(),
            start_seconds: 0.0,
            seconds: 0.0,
            frames: 0,
            fps: 0.0,
            frame_ms: [0.0; 3],
            fps_by_half_minute: Vec::new(),
            orders_per_second: 0.0,
        }
    }

    fn bench(seconds: f64) -> Bench {
        let request = BenchRequest {
            scan: "room.ply".into(),
            seconds,
            resolution: None,
            shading: None,
            reach: None,
        };
        Bench::new(
            request,
            Camera::looking_at(Vec3::ZERO, Vec3::Z, Vec3::NEG_Y, 1.0),
        )
    }

    #[test]
    fn measures_steady_frames_and_turns_the_camera() {
        let mut bench = bench(70.0);
        let began = Instant::now();
        let mut frame = 0;
        let mut views = Vec::new();
        // Every second frame has a new order.
        while let Some(camera) =
            bench.frame(began + Duration::from_millis(frame * 20), views.len() / 2)
        {
            views.push(camera.forward());
            frame += 1;
        }
        // A quarter turn after 5 seconds.
        assert!(views[250].dot(views[0]).abs() < 1e-3);
        let report = bench.finish(blank());
        assert!((report.fps - 50.0).abs() < 0.1, "{report:?}");
        assert!((report.seconds - 70.0).abs() < 0.1);
        assert!(report.frame_ms.iter().all(|ms| (ms - 20.0).abs() < 0.01));
        assert!((report.orders_per_second - 25.0).abs() < 0.1);
        assert_eq!(report.fps_by_half_minute.len(), 2);
        assert!((report.fps_by_half_minute[1] - 50.0).abs() < 0.1);
    }

    #[test]
    fn slow_frames_show_in_the_high_percentiles() {
        let mut bench = bench(10.0);
        let began = Instant::now();
        let mut time = 0;
        for frame in 0.. {
            time += if frame % 10 == 0 { 100 } else { 10 };
            if bench
                .frame(began + Duration::from_millis(time), 0)
                .is_none()
            {
                break;
            }
        }
        let report = bench.finish(blank());
        assert!((report.frame_ms[0] - 10.0).abs() < 0.01, "{report:?}");
        assert!((report.frame_ms[1] - 100.0).abs() < 0.01, "{report:?}");
    }

    #[test]
    fn a_measurement_without_frames_stays_blank() {
        assert_eq!(bench(1.0).finish(blank()), blank());
        assert_eq!(rate(3, 0.0), 0.0);
    }
}
