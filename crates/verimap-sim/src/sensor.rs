//! Simulated sensors. A sensor sees truth and reports observations with
//! noise, dropouts, and delivery delay. Its output enters the same
//! normalization path a physical source would.

use verimap_domain::{
    AdapterPhase, ObservationEnvelope, ObservationPayload, SCENE_FRAME_ID, SensorAdapter,
    SourceCapabilities, SourceHealth,
};
use verimap_geometry::{Quaternion, RigidTransform};

use crate::camera::{Calibration, CameraTrack, Frame, ImageDetection};
use crate::rng::SplitMix64;
use crate::truth::Truth;

/// The simulated detector's source ID.
pub const DETECTOR_SOURCE_ID: &str = "sim-detector-1";
/// Clock domain of simulated acquisition times: the scene clock itself.
pub const SCENE_CLOCK_DOMAIN: &str = "scene";

/// Fixed nadir camera. It reports an image-space detection for every truth
/// object that is not behind the occluder. Optional axial depth resolves to
/// a scene fix; a depth dropout stays image-only.
#[derive(Debug, Clone)]
pub(crate) struct Detector {
    /// Ticks between frames.
    pub(crate) period_ticks: u64,
    /// Probability of missing depth for a visible object, in percent.
    pub(crate) dropout_percent: u64,
    /// Horizontal noise is uniform in ±this, millimetres (1.5 m σ × √3).
    pub(crate) horizontal_half_width_mm: u32,
    /// Vertical noise is uniform in ±this, millimetres.
    pub(crate) vertical_half_width_mm: u32,
    /// Reported 1σ, metres.
    pub(crate) reported_sigma_m: f64,
    /// Delivery delay is uniform in `0..=max_delay_ticks`.
    pub(crate) max_delay_ticks: u64,
    next_sequence: u64,
    phase: AdapterPhase,
}

impl Detector {
    pub(crate) fn demo() -> Self {
        Self {
            period_ticks: 2,
            dropout_percent: 8,
            horizontal_half_width_mm: 2_598,
            vertical_half_width_mm: 300,
            reported_sigma_m: 1.5,
            max_delay_ticks: 3,
            next_sequence: 1,
            phase: AdapterPhase::Running,
        }
    }
}

impl SensorAdapter for Detector {
    fn capabilities(&self) -> SourceCapabilities {
        SourceCapabilities {
            reports_pose: false,
            reports_detections: true,
            reports_ranges: false,
        }
    }

    fn phase(&self) -> AdapterPhase {
        self.phase
    }

    fn health(&self) -> SourceHealth {
        match self.phase {
            AdapterPhase::Running => SourceHealth::Healthy,
            AdapterPhase::Stopped => SourceHealth::Unavailable,
        }
    }

    fn start(&mut self) {
        self.phase = AdapterPhase::Running;
    }

    fn stop(&mut self) {
        self.phase = AdapterPhase::Stopped;
    }
}

impl Detector {
    /// Frames taken at `tick`, each with its delivery tick.
    ///
    /// One frame per visible [`Truth::positions`] object. Random draws are
    /// consumed in a fixed order for every object, including hidden ones, so
    /// a dropout or occlusion does not shift later noise.
    pub(crate) fn sense(
        &mut self,
        truth: &Truth,
        tick: u64,
        rng: &mut SplitMix64,
    ) -> Vec<(u64, Frame)> {
        if self.phase != AdapterPhase::Running || !tick.is_multiple_of(self.period_ticks) {
            return Vec::new();
        }
        let calibration = Calibration {
            size: [1024, 1024],
            focal_px: 320.0,
        };
        // Optical +X is east and +Z is down: 180° about X from the scene frame.
        let pose = Quaternion::from_xyzw(1.0, 0.0, 0.0, 0.0)
            .and_then(|q| RigidTransform::from_parts(q, [0.0, 0.0, 75.0]))
            .ok();
        truth
            .positions(tick)
            .enumerate()
            .filter_map(|(index, (class, (x, y)))| {
                let missed = rng.below(100) < self.dropout_percent;
                let dx = rng.symmetric(self.horizontal_half_width_mm);
                let dy = rng.symmetric(self.horizontal_half_width_mm);
                let dz = rng.symmetric(self.vertical_half_width_mm);
                let confidence = 7_000 + rng.below(2_501);
                let delay = rng.below(self.max_delay_ticks + 1);
                if truth.occluder.hides((x, y)) {
                    return None;
                }
                // Demo truth has a handful of objects; confidence is 7000..=9500.
                // Overflow arms are allowlisted: neither bound is reachable here.
                let Ok(local) = u32::try_from(index + 1) else {
                    return None;
                };
                let Ok(confidence_bp) = u16::try_from(confidence) else {
                    return None;
                };
                let m = |mm: i64| mm as f64 / 1000.0;
                let depth = 75.0 - m(dz);
                let u = 512.0 + calibration.focal_px * m(x + dx) / depth;
                let v = 512.0 - calibration.focal_px * m(y + dy) / depth;
                let image = ImageDetection {
                    track: CameraTrack {
                        source: DETECTOR_SOURCE_ID.into(),
                        session: 1,
                        local,
                    },
                    class,
                    confidence_bp,
                    bounds: [u - 8.0, v - 4.0, u + 8.0, v + 4.0],
                    depth_m: (!missed).then_some(depth),
                    calibration,
                };
                // Invalid image geometry stays an unresolved report, same as a
                // depth dropout: never drop the frame from received history.
                let fix = match image.resolve(pose, None) {
                    Ok(Some(position_m)) => {
                        let sequence = self.next_sequence;
                        self.next_sequence += 1;
                        Some(ObservationEnvelope {
                            source_id: image.track.source.clone(),
                            source_session: image.track.session,
                            sequence,
                            acquired_tick: tick,
                            clock_domain: SCENE_CLOCK_DOMAIN.into(),
                            received_tick: tick + delay,
                            frame_id: SCENE_FRAME_ID.into(),
                            transform_version: 1,
                            payload: ObservationPayload::Detection {
                                class: image.class,
                                position_m,
                                sigma_m: self.reported_sigma_m,
                                confidence_bp: image.confidence_bp,
                            },
                        })
                    }
                    Ok(None) | Err(_) => None,
                };
                Some((
                    tick + delay,
                    Frame {
                        acquired_tick: tick,
                        image,
                        fix,
                    },
                ))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_domain::EntityClass;

    #[test]
    fn without_dropout_only_visible_objects_are_reported() {
        let truth = Truth::demo();
        let mut detector = Detector::demo();
        detector.dropout_percent = 0;
        let mut rng = SplitMix64::new(1);
        let mut saw_occlusion = false;
        for tick in (0..800).step_by(2) {
            let visible = truth
                .positions(tick)
                .filter(|(_, p)| !truth.occluder.hides(*p))
                .count();
            saw_occlusion |= visible < 4;
            let reported = detector.sense(&truth, tick, &mut rng);
            assert_eq!(reported.len(), visible);
            assert!(reported.iter().all(|(_, frame)| frame.fix.is_some()));
        }
        assert!(saw_occlusion);
    }

    #[test]
    fn every_visible_object_projects_near_its_truth_position() {
        let truth = Truth::demo();
        let mut detector = Detector::demo();
        detector.dropout_percent = 0;
        let mut rng = SplitMix64::new(1);
        let frames = detector.sense(&truth, 2, &mut rng);
        assert_eq!(frames.len(), 4);
        for (index, (class, (x, y))) in truth.positions(2).enumerate() {
            let local = u32::try_from(index).unwrap() + 1;
            let (_, frame) = frames
                .iter()
                .find(|(_, frame)| frame.image.track.local == local)
                .unwrap();
            assert_eq!(frame.image.class, class);
            assert_eq!(frame.image.track.session, 1);
            let ObservationPayload::Detection { position_m, .. } =
                frame.fix.as_ref().unwrap().payload
            else {
                panic!("expected a detection");
            };
            assert!((position_m[0] - x as f64 / 1000.0).abs() < 3.0);
            assert!((position_m[1] - y as f64 / 1000.0).abs() < 3.0);
            assert!(position_m[2].abs() < 1.0);
        }
    }

    #[test]
    fn missing_depth_stays_an_image_without_a_fix() {
        let truth = Truth::demo();
        let mut detector = Detector::demo();
        detector.dropout_percent = 100;
        let mut rng = SplitMix64::new(1);
        let frames = detector.sense(&truth, 2, &mut rng);
        assert_eq!(frames.len(), 4);
        assert!(frames.iter().all(|(_, frame)| {
            frame.image.depth_m.is_none()
                && frame.fix.is_none()
                && frame.image.class != EntityClass::Obstacle
        }));
        let classes: Vec<_> = frames.iter().map(|(_, frame)| frame.image.class).collect();
        assert_eq!(
            classes,
            [
                EntityClass::Vehicle,
                EntityClass::Vehicle,
                EntityClass::Person,
                EntityClass::Animal
            ]
        );
    }

    #[test]
    fn an_out_of_frame_projection_stays_unresolved() {
        let truth = Truth::demo();
        let mut detector = Detector::demo();
        detector.dropout_percent = 0;
        // Noise large enough that the 16×8 px box leaves the 1024² image.
        detector.horizontal_half_width_mm = 500_000;
        let mut rng = SplitMix64::new(1);
        let frames = detector.sense(&truth, 2, &mut rng);
        assert!(!frames.is_empty());
        assert!(
            frames.iter().any(|(_, frame)| frame.fix.is_none()),
            "at least one projection must miss the image and stay unresolved"
        );
        assert_eq!(
            frames.len(),
            truth
                .positions(2)
                .filter(|(_, p)| !truth.occluder.hides(*p))
                .count(),
            "invalid geometry must not drop the delivered frame"
        );
    }

    #[test]
    fn stopping_suppresses_the_next_frame() {
        let mut detector = Detector::demo();
        assert!(detector.capabilities().reports_detections);
        assert!(!detector.capabilities().reports_pose);
        assert_eq!(detector.health(), SourceHealth::Healthy);
        detector.stop();
        assert_eq!(detector.phase(), AdapterPhase::Stopped);
        assert_eq!(detector.health(), SourceHealth::Unavailable);
        let mut rng = SplitMix64::new(1);
        assert!(detector.sense(&Truth::demo(), 2, &mut rng).is_empty());
        detector.start();
        assert_eq!(detector.phase(), AdapterPhase::Running);
        assert!(!detector.sense(&Truth::demo(), 2, &mut rng).is_empty());
    }
}
