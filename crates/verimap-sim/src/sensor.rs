//! Simulated sensors. A sensor sees truth and reports observations with
//! noise, dropouts, and delivery delay. Its output enters the same
//! normalization path a physical source would.

use verimap_domain::{EntityClass, ObservationEnvelope, ObservationPayload, SCENE_FRAME_ID};

use crate::camera::{Calibration, CameraTrack, Frame, ImageDetection};
use crate::rng::SplitMix64;
use crate::truth::Truth;
use verimap_geometry::{Quaternion, RigidTransform};

/// The simulated detector's source ID.
pub const DETECTOR_SOURCE_ID: &str = "sim-detector-1";
/// Clock domain of simulated acquisition times: the scene clock itself.
pub const SCENE_CLOCK_DOMAIN: &str = "scene";

/// Fixed nadir camera at 75 m, optical x east and y south.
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
        }
    }

    /// The observation taken at `tick`, if any, and its delivery tick.
    /// Consumes random numbers in a fixed order whatever the outcome.
    pub(crate) fn sense(
        &mut self,
        truth: &Truth,
        tick: u64,
        rng: &mut SplitMix64,
    ) -> Option<(u64, Frame)> {
        if !tick.is_multiple_of(self.period_ticks) {
            return None;
        }
        let (x, y) = truth.vehicle.position(tick);
        let missed = rng.below(100) < self.dropout_percent;
        let dx = rng.symmetric(self.horizontal_half_width_mm);
        let dy = rng.symmetric(self.horizontal_half_width_mm);
        let dz = rng.symmetric(self.vertical_half_width_mm);
        let confidence = 7_000 + rng.below(2_501);
        let delay = rng.below(self.max_delay_ticks + 1);
        if truth.occluder.hides((x, y)) {
            return None;
        }
        let deliver = tick + delay;
        let m = |mm: i64| mm as f64 / 1000.0;
        let calibration = Calibration {
            size: [1024, 1024],
            focal_px: 320.0,
        };
        let depth = 75.0 - m(dz);
        let u = 512.0 + calibration.focal_px * m(x + dx) / depth;
        let v = 512.0 - calibration.focal_px * m(y + dy) / depth;
        let image = ImageDetection {
            track: CameraTrack {
                source: DETECTOR_SOURCE_ID.into(),
                session: 1,
                local: 1,
            },
            class: EntityClass::Vehicle,
            confidence_bp: u16::try_from(confidence).ok()?,
            bounds: [u - 8.0, v - 4.0, u + 8.0, v + 4.0],
            depth_m: (!missed).then_some(depth),
            calibration,
        };
        let pose = Quaternion::from_xyzw(1.0, 0.0, 0.0, 0.0)
            .and_then(|q| RigidTransform::from_parts(q, [0.0, 0.0, 75.0]))
            .ok();
        let fix = image.resolve(pose, None).ok()?.map(|position_m| {
            let sequence = self.next_sequence;
            self.next_sequence += 1;
            ObservationEnvelope {
                source_id: image.track.source.clone(),
                source_session: image.track.session,
                sequence,
                acquired_tick: tick,
                clock_domain: SCENE_CLOCK_DOMAIN.into(),
                received_tick: deliver,
                frame_id: SCENE_FRAME_ID.into(),
                transform_version: 1,
                payload: ObservationPayload::Detection {
                    class: image.class,
                    position_m,
                    sigma_m: self.reported_sigma_m,
                    confidence_bp: image.confidence_bp,
                },
            }
        });
        Some((
            deliver,
            Frame {
                acquired_tick: tick,
                image,
                fix,
            },
        ))
    }
}
