//! Deterministic synthetic scenes, simulated sensors, and the local session
//! (CI test for #145.)
//! that drives them through VeriMap's normal processing.
//!
//! The simulator owns the hidden ground truth of its scenes (the private
//! `truth` module). Normal processing receives only what a simulated sensor
//! reports and never reads truth.
//!
//! Determinism: a seed and a tick count fully determine every observation.
//! Randomness comes from SplitMix64, truth and noise are integer
//! millimetres, and scene time advances in explicit integer ticks.

#![forbid(unsafe_code)]

pub mod camera;
mod faults;
pub use faults::Fault;
mod pose;
mod rng;
mod sensor;
mod session;
mod truth;
pub use truth::{DebugTruth, debug_truth};

pub use pose::{POSE_SOURCE_ID, PoseEffects};
pub use sensor::{DETECTOR_SOURCE_ID, SCENE_CLOCK_DOMAIN};
pub use session::{
    ARCHIVE_OBJECT_LIMIT, Advanced, ArchiveError, IngestStats, LocalSession, QueueStats, Unresolved,
};
pub use session::{live, phone, recording};
use verimap_domain::{
    DomainError, GeodeticAnchor, ObservationEnvelope, SceneBounds, SensorAdapter, SiteFrame, SiteId,
};

/// Version of the bundled synthetic scene definitions. Bump it whenever a
/// scene changes, so recorded sessions can tell which scene they used.
pub const SCENE_VERSION: u32 = 3;

/// Version of the simulator's behavior (sensors, noise, delivery). Bump it
/// whenever the same seed would produce different observations.
///
/// 2: a pose source reports the known platform path. Pose samples are not
/// journaled as scene state.
/// 3: the detector emits a pinhole image for every visible truth object.
/// Depth resolves to a scene fix; a depth dropout is an unresolved image
/// report and does not update a track.
/// 4: synthetic camera surface products from accepted poses.
pub const SIMULATOR_VERSION: u32 = 4;

/// Seed of the demo session the web client starts.
pub const DEMO_SEED: u64 = 1;

/// The bundled fictional demo site: a 200 m × 200 m outdoor area centred on
/// its anchor, from 20 m below to 80 m above it.
///
/// The anchor is an arbitrary rural point chosen only so that longitude and
/// latitude have distinct signs and magnitudes (a swap fails validation). It
/// has no survey meaning. Its height is 0 m above the WGS84 ellipsoid, so the
/// synthetic ground lies on the renderer's plain ellipsoid surface.
pub fn demo_site() -> Result<SiteFrame, DomainError> {
    SiteFrame::new(
        SiteId::new("demo-site-alpha")?,
        "Synthetic Site Alpha",
        GeodeticAnchor::new(-98.35, 38.75, 0.0)?,
        SceneBounds::new((-100_000, 100_000), (-100_000, 100_000), (-20_000, 80_000))?,
    )
}

/// One item delivered on a simulation tick.
#[derive(Debug, Clone)]
pub(crate) enum Delivery {
    /// Platform pose. It is not a scene event.
    Pose(ObservationEnvelope),
    /// Camera frame. `fix` is set when depth resolves.
    Frame(camera::Frame),
}

/// The demo scenario's truth and sensors, stepped one tick at a time.
#[derive(Debug, Clone)]
pub struct Simulator {
    tick: u64,
    rng: rng::SplitMix64,
    truth: truth::Truth,
    detector: sensor::Detector,
    pose: pose::PoseSource,
    /// Observations taken but not yet delivered, with delivery ticks.
    in_flight: Vec<(u64, Delivery)>,
}

impl Simulator {
    /// The demo scenario at tick 0.
    pub fn new(seed: u64) -> Self {
        Self::with_pose_effects(seed, PoseEffects::DEMO)
    }

    /// Run the same scenario with independently selectable pose effects.
    pub fn with_pose_effects(seed: u64, effects: PoseEffects) -> Self {
        Self {
            tick: 0,
            rng: rng::SplitMix64::new(seed),
            truth: truth::Truth::demo(),
            detector: sensor::Detector::demo(),
            pose: pose::PoseSource::new(seed, effects),
            in_flight: Vec::new(),
        }
    }

    /// Current simulation tick.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Health of the camera detector adapter.
    pub fn detector_health(&self) -> verimap_domain::SourceHealth {
        self.detector.health()
    }

    /// Health of the pose adapter.
    pub fn pose_health(&self) -> verimap_domain::SourceHealth {
        self.pose.health()
    }

    /// Advances one tick and returns the pose samples and resolved fixes
    /// delivered at the new tick. Delivery order can differ from acquisition
    /// order. Unresolved image reports are omitted; the local session keeps
    /// them through the full delivery path.
    pub fn step(&mut self) -> Vec<ObservationEnvelope> {
        self.deliver()
            .into_iter()
            .filter_map(|delivery| match delivery {
                Delivery::Pose(envelope) => Some(envelope),
                Delivery::Frame(frame) => frame.fix,
            })
            .collect()
    }

    /// Advances one tick and returns poses and camera frames delivered now.
    pub(crate) fn deliver(&mut self) -> Vec<Delivery> {
        self.tick += 1;
        for taken in self.detector.sense(&self.truth, self.tick, &mut self.rng) {
            self.in_flight.push((taken.0, Delivery::Frame(taken.1)));
        }
        if let Some(taken) = self.pose.acquire(&self.truth, self.tick) {
            self.in_flight.push((taken.0, Delivery::Pose(taken.1)));
        }
        let now = self.tick;
        let (mut due, waiting): (Vec<_>, Vec<_>) = self
            .in_flight
            .drain(..)
            .partition(|(deliver, _)| *deliver <= now);
        self.in_flight = waiting;
        due.sort_by(|a, b| delivery_key(a).cmp(&delivery_key(b)));
        due.into_iter().map(|(_, delivery)| delivery).collect()
    }
}

/// Sort by delivery tick, source, then sequence, matching the pose-era
/// envelope order. Unresolved frames have no sequence and sort first within
/// their source; they are not scene events, so they do not reorder fixes.
fn delivery_key(item: &(u64, Delivery)) -> (u64, &str, u64, u64, u32) {
    match &item.1 {
        Delivery::Pose(env) => (
            item.0,
            env.source_id.as_str(),
            env.sequence,
            env.acquired_tick,
            0,
        ),
        Delivery::Frame(frame) => (
            item.0,
            frame.image.track.source.as_str(),
            frame.fix.as_ref().map(|env| env.sequence).unwrap_or(0),
            frame.acquired_tick,
            frame.image.track.local,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_site_is_valid_and_200m_square() {
        let site = demo_site().expect("bundled site must validate");
        let b = site.bounds();
        assert_eq!(b.x().max() - b.x().min(), 200_000);
        assert_eq!(b.y().max() - b.y().min(), 200_000);
        assert_eq!(site.anchor().ellipsoidal_height_m(), 0.0);
    }

    #[test]
    fn clean_poses_arrive_every_tick_without_changing_detections() {
        let mut clean = Simulator::with_pose_effects(1, PoseEffects::default());
        let mut demo = Simulator::new(1);
        for tick in 1..=100 {
            let (poses, detections): (Vec<_>, Vec<_>) = clean
                .step()
                .into_iter()
                .partition(|e| e.source_id == POSE_SOURCE_ID);
            assert_eq!(poses.len(), 1);
            assert_eq!(
                (poses[0].acquired_tick, poses[0].received_tick),
                (tick, tick)
            );
            let verimap_domain::ObservationPayload::Pose { position_m, .. } = poses[0].payload
            else {
                panic!("expected platform pose");
            };
            assert_eq!(position_m[2], 0.0);
            assert_eq!(
                detections,
                demo.step()
                    .into_iter()
                    .filter(|e| e.source_id == DETECTOR_SOURCE_ID)
                    .collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn simulator_is_reproducible_and_delays_some_observations() {
        let run = |seed| {
            let mut s = Simulator::new(seed);
            (0..400).flat_map(|_| s.step()).collect::<Vec<_>>()
        };
        let a = run(1);
        assert_eq!(a, run(1));
        assert_ne!(a, run(2));
        assert!(a.iter().any(|e| e.received_tick > e.acquired_tick));
        assert!(a.iter().all(|e| e.received_tick >= e.acquired_tick));
        // Some deliveries arrive out of acquisition order.
        assert!(
            a.windows(2)
                .any(|w| w[1].acquired_tick < w[0].acquired_tick)
        );
    }
}
