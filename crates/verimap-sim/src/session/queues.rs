//! The clock is pull-driven. At a tick boundary both queues are empty.
//! Keep a deterministic prefix from a push burst, then pause normalization
//! whenever the authority batch fills. Only raw deliveries can be dropped.
use super::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
/// Runtime telemetry since startup or restore. Excluded from scene state.
pub struct QueueStats {
    /// Peak number of admitted deliveries in a tick.
    pub input_peak: u32,
    /// Peak number of results awaiting ordered application.
    pub normalized_peak: u32,
    /// Raw deliveries exceeding the input limit.
    pub dropped: u32,
    /// Input overflows and normalization stalls.
    pub backpressure: u32,
}

enum Ready {
    Observation(
        Result<AcceptedObservation, ObservationError>,
        Option<CameraTrack>,
    ),
    Image(u64, ImageDetection),
}

impl LocalSession {
    /// Per-tick admission limit. Clean demo batches fit without drops.
    pub const INPUT_LIMIT: u32 = 16;
    /// Maximum number of normalized results awaiting ordered application.
    pub const NORMALIZED_LIMIT: u32 = 4;

    /// Queue high-water marks and saturating overload counters.
    pub fn queue_stats(&self) -> QueueStats {
        self.queues
    }

    pub(super) fn retain_image(&mut self, report: Unresolved) {
        const LIMIT: usize = 1024;
        if self.unresolved.len() == LIMIT {
            self.unresolved.remove(0);
        }
        self.unresolved.push(report);
    }

    pub(super) fn drain_deliveries(
        &mut self,
        mut input: Vec<Delivery>,
        changes: &mut Changes,
    ) -> Result<(), CommandError> {
        let excess = input.len().saturating_sub(Self::INPUT_LIMIT as usize);
        if excess > 0 {
            self.queues.backpressure = self.queues.backpressure.saturating_add(1);
            self.queues.dropped = self
                .queues
                .dropped
                .saturating_add(u32::try_from(excess).unwrap_or(u32::MAX));
            input.truncate(Self::INPUT_LIMIT as usize);
        }
        self.queues.input_peak = self
            .queues
            .input_peak
            .max(u32::try_from(input.len()).unwrap_or(Self::INPUT_LIMIT));
        let mut input = input.into_iter();
        let mut ready = Vec::new();
        while input.len() != 0 {
            for delivery in input.by_ref().take(Self::NORMALIZED_LIMIT as usize) {
                ready.push(match delivery {
                    Delivery::Pose(env) => {
                        Ready::Observation(self.normalizer.normalize(&env), None)
                    }
                    Delivery::Frame(frame) => match frame.fix {
                        Some(env) => Ready::Observation(
                            self.normalizer.normalize(&env),
                            Some(frame.image.track),
                        ),
                        None => Ready::Image(frame.acquired_tick, frame.image),
                    },
                });
            }
            if input.len() != 0 {
                self.queues.backpressure = self.queues.backpressure.saturating_add(1);
            }
            self.queues.normalized_peak = self
                .queues
                .normalized_peak
                .max(u32::try_from(ready.len()).unwrap_or(Self::NORMALIZED_LIMIT));
            for item in ready.drain(..) {
                match item {
                    Ready::Observation(result, track) => {
                        let committed = self.apply_observation(result, usize::MAX)?;
                        let mut ids = committed.entities.iter();
                        if let (Some(track), Some(id), None) = (track, ids.next(), ids.next()) {
                            self.remember(track, id.clone());
                        }
                        changes.merge(committed);
                    }
                    Ready::Image(acquired_tick, image) => {
                        self.stats.received += 1;
                        self.stats.unresolved += 1;
                        self.retain_image(Unresolved {
                            acquired_tick,
                            received_tick: self.sim.tick(),
                            entity: self.bound_entity(&image),
                            image,
                        });
                    }
                }
            }
        }
        Ok(())
    }
}
