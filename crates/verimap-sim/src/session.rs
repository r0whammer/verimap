//! A local session: simulator → normalization → tracker → authority, one
//! scene tick at a time. The browser worker and native tests run exactly
//! this code.

mod archive;
mod depth;
pub mod live;
pub mod phone;
mod queues;
pub mod recording;

pub use archive::{ARCHIVE_OBJECT_LIMIT, ArchiveError};
pub use queues::QueueStats;

use verimap_domain::{
    AcceptedObservation, Association, Authority, Changes, Command, CommandError, DomainError,
    Normalizer, ObjectId, ObservationEnvelope, ObservationError, PlatformPose, SCENE_FRAME_ID,
    SourceHealth, SourceId, SourceRegistration, TrackTarget, TrackerConfig, associate,
};

use crate::camera::{CameraTrack, ImageDetection};
use crate::pose::POSE_SOURCE_ID;
use crate::sensor::{DETECTOR_SOURCE_ID, SCENE_CLOCK_DOMAIN};
use crate::{Delivery, Simulator};

/// Image evidence retained without changing track state.
#[derive(Clone, Debug)]
pub struct Unresolved {
    /// Scene tick of exposure.
    pub acquired_tick: u64,
    /// Scene tick of delivery.
    pub received_tick: u64,
    /// Original measurement.
    pub image: ImageDetection,
    /// Last committed association for this camera track, if one existed
    /// at delivery and still has the same class.
    pub entity: Option<ObjectId>,
}

/// What happened to the observations this session received.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IngestStats {
    /// Fully processed observations, resolved or not. Equals
    /// `accepted + rejected + duplicates + late + unresolved + poses`.
    pub received: u64,
    /// Image-only reports without a 3D fix; kept in history, not in state.
    pub unresolved: u64,
    /// Turned into committed track events.
    pub accepted: u64,
    /// Rejected by normalization (invalid, unknown frame, ...).
    pub rejected: u64,
    /// Exact duplicates of accepted observations.
    pub duplicates: u64,
    /// Older than the matched track's latest fix; kept out of state.
    pub late: u64,
    /// Accepted platform poses. They are not scene events.
    pub poses: u64,
}

/// The result of [`LocalSession::advance`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advanced {
    /// Everything that changed, including before a stop.
    pub changes: Changes,
    /// Why the session stopped early, if it did.
    pub stopped: Option<CommandError>,
}

impl Advanced {
    /// The changes, or the error that stopped the advance.
    pub fn ok(self) -> Result<Changes, CommandError> {
        match self.stopped {
            None => Ok(self.changes),
            Some(e) => Err(e),
        }
    }
}

/// One simulated session with its own authority and journal.
#[derive(Debug, Clone)]
pub struct LocalSession {
    seed: u64,
    sim: Simulator,
    faults: crate::faults::Injector,
    normalizer: Normalizer,
    tracker: TrackerConfig,
    authority: Authority,
    stats: IngestStats,
    queues: QueueStats,
    /// Accepted poses, oldest first, capped so a long run stays bounded.
    poses: Vec<PlatformPose>,
    // Latest transient sensor batch. Never part of the authority or journal.
    depth_preview: Vec<verimap_domain::ScenePoint>,
    depth_tick: u64,
    /// Last committed entity for each camera track.
    bindings: Vec<(CameraTrack, ObjectId)>,
    unresolved: Vec<Unresolved>,
}

impl LocalSession {
    /// Scene epoch of a new local session.
    pub const EPOCH: u32 = 1;
    /// Retained accepted poses. Older ones are dropped.
    const POSE_LOG_LIMIT: usize = 128;

    /// A session of the demo scenario with `seed` and the default journal
    /// bound.
    pub fn new(seed: u64) -> Result<Self, DomainError> {
        Self::with_journal_limit(seed, Authority::DEFAULT_JOURNAL_LIMIT)
    }

    /// A session with an explicit journal bound, in events.
    pub fn with_journal_limit(seed: u64, journal_limit: usize) -> Result<Self, DomainError> {
        let site = crate::demo_site()?;
        let mut normalizer = Normalizer::new(*site.bounds());
        normalizer.register(SourceRegistration {
            id: SourceId::new("source_id", DETECTOR_SOURCE_ID)?,
            session: 1,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            frame_id: SCENE_FRAME_ID.into(),
            transform_version: 1,
        });
        normalizer.register(SourceRegistration {
            id: SourceId::new("source_id", POSE_SOURCE_ID)?,
            session: 1,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            frame_id: SCENE_FRAME_ID.into(),
            transform_version: 1,
        });
        Ok(Self {
            seed,
            sim: Simulator::new(seed),
            faults: crate::faults::Injector::default(),
            normalizer,
            // Two opposite noise samples can differ by up to
            // 2 * sqrt(2) * 2598 mm before accounting for motion.
            tracker: TrackerConfig {
                gate_base_mm: 7_500,
                ..TrackerConfig::default()
            },
            authority: Authority::new(site, Self::EPOCH, journal_limit),
            stats: IngestStats::default(),
            queues: QueueStats::default(),
            poses: Vec::new(),
            depth_preview: Vec::new(),
            depth_tick: 0,
            bindings: Vec::new(),
            unresolved: Vec::new(),
        })
    }

    /// The seed this session was started with.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// The authority: live state and journal.
    pub fn authority(&self) -> &Authority {
        &self.authority
    }

    /// The writer. The UI does not call this; the wasm tests commit a chunk
    /// the bridge does not expose yet, so the view's chunk delta is covered.
    #[doc(hidden)]
    pub fn authority_mut(&mut self) -> &mut Authority {
        &mut self.authority
    }

    /// Apply one fault per source to future observations. Held items still drain.
    pub fn set_faults(&mut self, camera: crate::Fault, pose: crate::Fault) {
        self.faults.camera = camera;
        self.faults.pose = pose;
    }

    /// Counts of affected camera fixes and poses since session start.
    pub fn fault_counts(&self) -> (u64, u64) {
        (self.faults.camera_count, self.faults.pose_count)
    }

    /// Observation counts so far.
    pub fn stats(&self) -> IngestStats {
        self.stats
    }

    /// Accepted platform poses still retained, oldest first.
    pub fn poses(&self) -> &[PlatformPose] {
        &self.poses
    }

    /// Latest 1024 image-only reports in delivery order, including unassociated ones.
    pub fn unresolved(&self) -> &[Unresolved] {
        &self.unresolved
    }

    /// Health of the camera detector adapter.
    pub fn detector_health(&self) -> verimap_domain::SourceHealth {
        self.sim.detector_health()
    }

    /// Health of the simulated pose adapter.
    pub fn pose_health(&self) -> SourceHealth {
        self.sim.pose_health()
    }

    /// Advances the simulation by `ticks` scene ticks. Each tick commits a
    /// clock event, then the events for the observations delivered at that
    /// tick, so the journal does not depend on how ticks are batched.
    ///
    /// Stops at the first error and reports it with the changes made
    /// before it. A full journal stops before the simulator moves, so no
    /// observation is silently lost.
    pub fn advance(&mut self, ticks: u32) -> Advanced {
        let mut changes = Changes::default();
        for _ in 0..ticks {
            if let Err(e) = self.advance_one(&mut changes) {
                return Advanced {
                    changes,
                    stopped: Some(e),
                };
            }
        }
        Advanced {
            changes,
            stopped: None,
        }
    }

    fn advance_one(&mut self, changes: &mut Changes) -> Result<(), CommandError> {
        let limit = self.authority.journal_limit();
        if self.authority.journal().len() >= limit {
            return Err(CommandError::JournalFull { limit });
        }
        let delivered = self
            .faults
            .inject(self.sim.deliver(), self.sim.tick(), self.seed);
        changes.merge(self.authority.submit(Command::AdvanceClock {
            to_tick: self.sim.tick(),
        })?);
        self.capture_depth(changes)?;
        self.drain_deliveries(delivered, changes)
    }

    fn remember(&mut self, track: CameraTrack, id: ObjectId) {
        if let Some(slot) = self.bindings.iter_mut().find(|(key, _)| *key == track) {
            slot.1 = id;
        } else {
            self.bindings.push((track, id));
        }
    }

    /// The track last committed for `image`'s camera track, if it is still
    /// in the store with the same class.
    fn bound_entity(&self, image: &ImageDetection) -> Option<ObjectId> {
        self.bindings.iter().find_map(|(key, id)| {
            (*key == image.track
                && self
                    .authority
                    .store()
                    .entity(id)
                    .is_some_and(|(_, entity)| entity.class() == image.class))
            .then(|| id.clone())
        })
    }

    /// Submits an operator command.
    pub fn submit(&mut self, command: Command) -> Result<Changes, CommandError> {
        self.authority.submit(command)
    }

    fn ingest_bounded(
        &mut self,
        envelope: &ObservationEnvelope,
        object_limit: usize,
    ) -> Result<Changes, CommandError> {
        let result = self.normalizer.normalize(envelope);
        self.apply_observation(result, object_limit)
    }

    fn apply_observation(
        &mut self,
        result: Result<AcceptedObservation, ObservationError>,
        object_limit: usize,
    ) -> Result<Changes, CommandError> {
        self.stats.received += 1;
        let accepted = match result {
            Ok(AcceptedObservation::Pose(pose)) => {
                // A pose is not scene state. Keep a bounded log for inspection.
                self.stats.poses += 1;
                self.poses.push(pose);
                let overflow = self.poses.len().saturating_sub(Self::POSE_LOG_LIMIT);
                self.poses.drain(..overflow);
                return Ok(Changes::default());
            }
            Ok(AcceptedObservation::Detection(d)) => d,
            Err(ObservationError::Duplicate) => {
                self.stats.duplicates += 1;
                return Ok(Changes::default());
            }
            Err(_) => {
                self.stats.rejected += 1;
                return Ok(Changes::default());
            }
        };
        let detection = accepted;
        let target = match associate(&self.tracker, self.authority.store(), &detection) {
            Association::Late(_) => {
                self.stats.late += 1;
                return Ok(Changes::default());
            }
            Association::New => {
                let store = self.authority.store();
                if store.entity_record_count() + store.annotation_record_count() >= object_limit {
                    self.stats.received -= 1;
                    return Err(CommandError::IdSpaceExhausted);
                }
                TrackTarget::New
            }
            Association::Existing(id) => TrackTarget::Existing(id),
        };
        match self.authority.submit(Command::ObserveEntity {
            target,
            class: detection.class,
            fix: detection.fix,
            source: detection.source,
        }) {
            Ok(changes) => {
                self.stats.accepted += 1;
                Ok(changes)
            }
            // The reducer refused this observation (for example a late fix
            // the tracker did not catch); state is unchanged.
            Err(CommandError::Rejected(_)) => {
                self.stats.rejected += 1;
                Ok(Changes::default())
            }
            Err(e) => {
                // A stopped item has no ingestion outcome.
                self.stats.received -= 1;
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_domain::{EntityClass, ObservationPayload};

    impl LocalSession {
        fn ingest(&mut self, envelope: &ObservationEnvelope) -> Result<Changes, CommandError> {
            self.ingest_bounded(envelope, usize::MAX)
        }
    }

    fn envelope(sequence: u64, acquired: u64, class: EntityClass) -> ObservationEnvelope {
        ObservationEnvelope {
            source_id: DETECTOR_SOURCE_ID.into(),
            source_session: 1,
            sequence,
            acquired_tick: acquired,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            received_tick: acquired,
            frame_id: SCENE_FRAME_ID.into(),
            transform_version: 1,
            payload: ObservationPayload::Detection {
                class,
                position_m: [0.0, 0.0, 0.0],
                sigma_m: 1.5,
                confidence_bp: 8_000,
            },
        }
    }

    fn detection_batch(count: u64) -> Vec<Delivery> {
        let mut sim = Simulator::new(1);
        let frame = (0..100)
            .flat_map(|_| sim.deliver())
            .find_map(|item| match item {
                Delivery::Frame(frame) if frame.fix.is_some() => Some(frame),
                _ => None,
            })
            .unwrap();
        (1..=count)
            .map(|seq| {
                let mut sample = frame.clone();
                sample.fix = Some(envelope(seq, 0, EntityClass::Vehicle));
                Delivery::Frame(sample)
            })
            .collect()
    }

    #[test]
    fn overflow_keeps_the_prefix_and_drains_in_order_across_stalls() {
        let mut session = LocalSession::new(1).unwrap();
        let mut expected = session.clone();
        for sequence in 1..=u64::from(LocalSession::INPUT_LIMIT) {
            expected
                .ingest(&envelope(sequence, 0, EntityClass::Vehicle))
                .unwrap();
        }
        let mut changes = Changes::default();
        session
            .drain_deliveries(detection_batch(40), &mut changes)
            .unwrap();
        assert_eq!(
            session.queue_stats(),
            QueueStats {
                input_peak: 16,
                normalized_peak: 4,
                dropped: 24,
                backpressure: 4,
            }
        );
        assert_eq!(session.authority.journal(), expected.authority.journal());
        assert_eq!(session.stats(), expected.stats());
        assert_eq!(changes.entities.len(), 16);
        // The first dropped sequence is still admissible.
        session
            .ingest(&envelope(17, 0, EntityClass::Vehicle))
            .unwrap();
        assert_eq!(session.stats.duplicates, 0);
        counters_balance(session.stats());
    }

    #[test]
    fn authority_stop_preserves_committed_prefix_and_reports_error() {
        let mut session = LocalSession::with_journal_limit(1, 2).unwrap();
        let burst = detection_batch(9);
        let mut changes = Changes::default();
        assert_eq!(
            session.drain_deliveries(burst, &mut changes),
            Err(CommandError::JournalFull { limit: 2 })
        );
        assert_eq!(session.authority.journal().len(), 2);
        assert_eq!(session.stats.accepted, 2);
        assert_eq!(changes.entities.len(), 2);
        counters_balance(session.stats());
    }

    #[test]
    fn long_clean_run_bounds_retained_image_history_without_queue_loss() {
        let mut session = LocalSession::new(1).unwrap();
        session.advance(12_000).ok().unwrap();
        assert!(session.stats.unresolved > 1024);
        assert_eq!(session.unresolved().len(), 1024);
        assert_eq!(session.queue_stats().dropped, 0);
        assert!(session.queue_stats().input_peak <= LocalSession::INPUT_LIMIT);
        assert!(session.queue_stats().normalized_peak <= LocalSession::NORMALIZED_LIMIT);
        counters_balance(session.stats());
    }

    fn counters_balance(stats: IngestStats) {
        assert_eq!(
            stats.received,
            stats.accepted
                + stats.rejected
                + stats.duplicates
                + stats.late
                + stats.unresolved
                + stats.poses
        );
    }

    #[test]
    fn ingest_counts_duplicates_rejections_and_reducer_refusals() {
        let mut s = LocalSession::new(1).unwrap();
        let first = envelope(1, 0, EntityClass::Vehicle);
        assert!(s.ingest(&first).unwrap().entities.len() == 1);
        assert_eq!(s.stats().accepted, 1);
        assert!(s.ingest(&first).unwrap().is_empty());
        assert_eq!(s.stats().duplicates, 1);

        let mut bad = envelope(2, 0, EntityClass::Vehicle);
        bad.frame_id = "nowhere".into();
        assert!(s.ingest(&bad).unwrap().is_empty());
        assert_eq!(s.stats().rejected, 1);

        // Acquired after the scene clock: the tracker would start a track,
        // and the reducer refuses it. State does not change.
        let future = envelope(3, 5, EntityClass::Person);
        assert!(s.ingest(&future).unwrap().is_empty());
        assert_eq!(s.stats().rejected, 2);
        assert_eq!(s.authority().store().entity_record_count(), 1);
        counters_balance(s.stats());
    }

    #[test]
    fn full_journal_propagates_during_same_frame_ingest() {
        let mut session = LocalSession::with_journal_limit(1, 1).unwrap();
        session
            .ingest(&envelope(1, 0, EntityClass::Vehicle))
            .unwrap();

        let second = envelope(2, 0, EntityClass::Vehicle);
        assert_eq!(
            session.ingest(&second),
            Err(CommandError::JournalFull { limit: 1 })
        );
        assert_eq!(session.authority().journal().len(), 1);
        assert_eq!(session.authority().store().entity_record_count(), 1);
        assert_eq!(session.stats().accepted, 1);
        assert_eq!(session.stats().rejected, 0);
    }

    #[test]
    fn depth_requires_recent_pose_clips_to_site_and_skips_tombstones() {
        let mut s = LocalSession::new(1).unwrap();
        s.advance(9).ok().unwrap();
        s.submit(Command::AdvanceClock { to_tick: 10 }).unwrap();
        let limit = s.authority.journal().len();
        let mut bounded = LocalSession::with_journal_limit(1, limit).unwrap();
        assert_eq!(
            bounded.advance(10).stopped,
            Some(CommandError::JournalFull { limit })
        );
        assert!(bounded.authority.store().chunks().next().is_none());
        let mut pose = s.poses.pop().unwrap();
        s.poses.clear();
        let mut changes = Changes::default();
        s.capture_depth(&mut changes).unwrap();
        assert!(changes.chunks.is_empty());
        pose.acquired_tick = 1;
        pose.position = verimap_domain::ScenePoint::new(100_000, 100_000, 0).unwrap();
        s.poses.push(pose);
        s.capture_depth(&mut changes).unwrap();
        assert!(changes.chunks.is_empty());
        s.poses.last_mut().unwrap().acquired_tick = 9;
        s.capture_depth(&mut changes).unwrap();
        assert_eq!(changes.chunks.len(), 4);
        assert_eq!(
            s.authority
                .store()
                .chunks()
                .map(|(_, c)| c.cells().iter().filter(|c| c.is_known()).count())
                .sum::<usize>(),
            25
        );
        let (base_revision, c) = s.authority.store().chunks().next().unwrap();
        let id = c.id();
        s.submit(Command::DeleteChunk { id, base_revision })
            .unwrap();
        s.capture_depth(&mut changes).unwrap();
        assert!(s.authority.store().chunk(&id).is_none());
    }

    #[test]
    fn poses_have_gaps_and_do_not_enter_the_journal() {
        let mut batched = LocalSession::new(1).unwrap();
        batched.advance(200);
        let mut stepped = LocalSession::new(1).unwrap();
        for _ in 0..200 {
            stepped.advance(1);
        }
        assert_eq!(batched.authority().journal(), stepped.authority().journal());
        assert_eq!(batched.poses(), stepped.poses());
        assert_eq!(batched.poses().len(), LocalSession::POSE_LOG_LIMIT);
        let acquired: Vec<u64> = batched.poses().iter().map(|p| p.acquired_tick).collect();
        // A later acquisition overtakes an earlier one. Both survive
        // normalization and are retained in delivery order.
        assert!(acquired.windows(2).any(|pair| pair[0] > pair[1]));
        assert!(
            batched
                .poses()
                .windows(2)
                .any(|pair| { pair[0].source.sequence > pair[1].source.sequence })
        );
        assert!(acquired.iter().all(|tick| !tick.is_multiple_of(5)));
        assert!(batched.authority().journal().iter().all(|event| {
            matches!(
                event.payload,
                verimap_domain::EventPayload::ClockAdvanced { .. }
                    | verimap_domain::EventPayload::EntityObserved { .. }
                    | verimap_domain::EventPayload::ChunkReplaced { .. }
            )
        }));
        assert_eq!(
            batched.pose_health(),
            verimap_domain::SourceHealth::Degraded
        );
        counters_balance(batched.stats());
    }

    #[test]
    fn a_lap_counts_unresolved_reports_as_received() {
        // One lap at seed 1 has depth dropouts, delayed (late) fixes that
        // commit nothing, frames hidden by the building, and pose samples.
        let mut s = LocalSession::new(1).unwrap();
        s.advance(800).ok().unwrap();
        let stats = s.stats();
        assert!(stats.unresolved > 0);
        assert!(stats.poses > 0);
        assert!(stats.late > 0);
        assert_eq!(stats.unresolved, s.unresolved().len() as u64);
        counters_balance(stats);
        assert!(s.unresolved().iter().any(|report| report.entity.is_some()));
        assert!(s.unresolved().iter().all(|report| {
            report.entity.as_ref().is_none_or(|id| {
                s.authority()
                    .store()
                    .entity(id)
                    .is_some_and(|(_, entity)| entity.class() == report.image.class)
            })
        }));
    }

    #[test]
    fn unresolved_reports_bind_only_to_the_same_camera_track_and_class() {
        let mut s = LocalSession::new(1).unwrap();
        s.advance(40).ok().unwrap();
        let image = s
            .unresolved()
            .iter()
            .find(|report| report.entity.is_some())
            .expect("a depth dropout after a fix")
            .image
            .clone();
        let bound = s.bound_entity(&image);
        assert!(bound.is_some());

        // Another source session reusing the local number is unrelated.
        let mut other = image.clone();
        other.track.session = 2;
        assert_eq!(s.bound_entity(&other), None);
        // A different class from the same camera track is not attached.
        let mut other_class = image.clone();
        other_class.class = if image.class == EntityClass::Person {
            EntityClass::Animal
        } else {
            EntityClass::Person
        };
        assert_eq!(s.bound_entity(&other_class), None);
        // Nor is a binding to a track the store does not hold.
        let track = image.track.clone();
        s.bindings.retain(|(key, _)| *key != track);
        s.bindings
            .push((track, ObjectId::parse("id", "trk:99").unwrap()));
        assert_eq!(s.bound_entity(&image), None);
        s.bindings.clear();
        assert_eq!(s.bound_entity(&image), None);
    }

    #[test]
    fn stopped_advance_is_an_error() {
        let stopped = Advanced {
            changes: Changes::default(),
            stopped: Some(CommandError::JournalFull { limit: 1 }),
        };
        assert!(matches!(
            stopped.ok(),
            Err(CommandError::JournalFull { limit: 1 })
        ));
        let done = Advanced {
            changes: Changes::default(),
            stopped: None,
        };
        assert!(done.ok().unwrap().is_empty());
    }
}
