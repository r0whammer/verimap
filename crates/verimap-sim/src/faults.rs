//! Faults operate on delivered observation envelopes, before normalization.
//! The selector never consumes simulator randomness or changes another source.
use crate::{Delivery, rng::SplitMix64};
use verimap_domain::ObservationEnvelope;

/// One optional perturbation of a simulated observation stream.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fault {
    /// Preserve normal delivery.
    #[default]
    Off,
    /// Send an exact copy immediately after the original.
    Duplicate,
    /// Hold selected observations so subsequent ones can overtake them.
    Reorder,
    /// Shift all delivery times by three ticks.
    Delay,
    /// Omit selected reports.
    Missing,
    /// Invalidate the source ID.
    Malformed,
    /// Group reports at twenty-tick boundaries.
    Burst,
    /// Replace the frame with one that has no registered transform.
    MissingTransform,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct Injector {
    pub camera: Fault,
    pub pose: Fault,
    pub camera_count: u64,
    pub pose_count: u64,
    // Each original is held at most once, for at most 19 ticks.
    held: Vec<(u64, Delivery)>,
}

fn envelope(item: &mut Delivery) -> Option<&mut ObservationEnvelope> {
    match item {
        Delivery::Pose(e) => Some(e),
        Delivery::Frame(frame) => frame.fix.as_mut(),
    }
}

impl Injector {
    pub fn inject(&mut self, items: Vec<Delivery>, tick: u64, seed: u64) -> Vec<Delivery> {
        if self.held.is_empty() && self.camera == Fault::Off && self.pose == Fault::Off {
            return items;
        }
        let mut out = Vec::new();
        let (due, pending): (Vec<_>, _) = self.held.drain(..).partition(|(at, _)| *at <= tick);
        self.held = pending;
        out.extend(due.into_iter().map(|(_, item)| item));
        for mut item in items {
            let (mode, count, salt) = match item {
                Delivery::Pose(_) => (self.pose, &mut self.pose_count, 0x85eb_ca6b),
                Delivery::Frame(_) => (self.camera, &mut self.camera_count, 0xc2b2_ae35),
            };
            let Some(e) = envelope(&mut item) else {
                // Unresolved images have no observation envelope.
                out.push(item);
                continue;
            };
            let selected = SplitMix64::new(seed ^ salt ^ e.sequence.rotate_left(23)).below(4) == 0;
            let effect = if selected || matches!(mode, Fault::Delay | Fault::Burst) {
                mode
            } else {
                Fault::Off
            };
            *count += u64::from(effect != Fault::Off);
            match effect {
                Fault::Off => out.push(item),
                Fault::Duplicate => {
                    out.push(item.clone());
                    out.push(item);
                }
                Fault::Missing => {}
                Fault::Malformed => {
                    e.source_id.clear();
                    out.push(item);
                }
                Fault::MissingTransform => {
                    e.frame_id = "unregistered".into();
                    out.push(item);
                }
                Fault::Reorder | Fault::Delay | Fault::Burst => {
                    let wait = match mode {
                        Fault::Reorder => 12,
                        Fault::Delay => 3,
                        _ => (20 - tick % 20) % 20,
                    };
                    if wait > 0 {
                        e.received_tick = tick + wait;
                        self.held.push((tick + wait, item));
                    } else {
                        out.push(item);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArchiveError, LocalSession, Simulator};
    use verimap_domain::{Normalizer, ObservationError, SourceId, SourceRegistration};

    fn run(camera: Fault, pose: Fault, ticks: u32) -> LocalSession {
        let mut session = LocalSession::new(1).unwrap();
        session.set_faults(camera, pose);
        session.advance(ticks).ok().unwrap();
        session
    }

    #[test]
    fn duplicates_do_not_change_the_journal_or_poses() {
        let clean = run(Fault::Off, Fault::Off, 300);
        let session = run(Fault::Duplicate, Fault::Duplicate, 300);
        let (camera, pose) = session.fault_counts();
        assert!(camera > 0 && pose > 0);
        assert_eq!(session.stats().duplicates, camera + pose);
        assert_eq!(session.poses(), clean.poses());
        assert_eq!(session.authority().journal(), clean.authority().journal());
        let error = session.export_demo().unwrap_err();
        assert_eq!(error, ArchiveError::InjectedFaults);
        assert!(error.to_string().contains("injected sensor faults"));
    }

    #[test]
    fn invalid_reports_have_the_same_state_as_missing_reports() {
        let clean = run(Fault::Off, Fault::Off, 300);
        let missing = run(Fault::Missing, Fault::Off, 300);
        let (count, pose) = missing.fault_counts();
        assert!(count > 0);
        assert_eq!(pose, 0);
        assert_eq!(missing.poses(), clean.poses());
        assert_eq!(missing.stats().received + count, clean.stats().received);
        for mode in [Fault::Malformed, Fault::MissingTransform] {
            let session = run(mode, Fault::Off, 300);
            assert_eq!(session.stats().rejected, count);
            assert_eq!(session.authority().journal(), missing.authority().journal());
        }
    }

    #[test]
    fn invalid_envelopes_do_not_consume_a_sequence() {
        let mut sim = Simulator::new(1);
        let pose = (0..100)
            .flat_map(|_| sim.deliver())
            .find_map(|d| match d {
                Delivery::Pose(e)
                    if SplitMix64::new(1 ^ 0x85eb_ca6b ^ e.sequence.rotate_left(23)).below(4)
                        == 0 =>
                {
                    Some(e)
                }
                _ => None,
            })
            .unwrap();
        for mode in [Fault::Malformed, Fault::MissingTransform] {
            let mut injector = Injector {
                pose: mode,
                ..Default::default()
            };
            let mut normalizer = Normalizer::new(*crate::demo_site().unwrap().bounds());
            normalizer.register(SourceRegistration {
                id: SourceId::new("source_id", &pose.source_id).unwrap(),
                session: pose.source_session,
                clock_domain: pose.clock_domain.clone(),
                frame_id: pose.frame_id.clone(),
                transform_version: pose.transform_version,
            });
            let mut batch =
                injector.inject(vec![Delivery::Pose(pose.clone())], pose.received_tick, 1);
            let bad = envelope(batch.first_mut().unwrap()).unwrap();
            let error = normalizer.normalize(bad).unwrap_err();
            match mode {
                Fault::Malformed => assert!(matches!(error, ObservationError::Invalid(_))),
                _ => assert_eq!(error, ObservationError::UnknownFrame),
            }
            assert!(normalizer.normalize(&pose).is_ok());
        }
    }

    #[test]
    fn reordering_is_reproducible_and_late_fixes_are_excluded() {
        let clean = run(Fault::Off, Fault::Off, 500);
        let reordered = run(Fault::Reorder, Fault::Off, 500);
        assert!(reordered.stats().late > clean.stats().late);
        let mut stepped = run(Fault::Reorder, Fault::Off, 0);
        for _ in 0..500 {
            stepped.advance(1).ok().unwrap();
        }
        assert_eq!(
            reordered.authority().journal(),
            stepped.authority().journal()
        );
        assert_eq!(reordered.stats(), stepped.stats());
        assert_eq!(reordered.fault_counts(), stepped.fault_counts());
        assert_eq!(reordered.poses(), clean.poses());
    }

    #[test]
    fn delay_preserves_acquisition_and_burst_releases_at_the_boundary() {
        let clean = run(Fault::Off, Fault::Off, 50);
        let delayed = run(Fault::Off, Fault::Delay, 53);
        assert_eq!(clean.poses(), delayed.poses());
        let mut burst = run(Fault::Burst, Fault::Burst, 19);
        assert_eq!(burst.stats().poses, 0);
        assert_eq!(burst.stats().accepted, 0);
        burst.set_faults(Fault::Off, Fault::Off);
        burst.advance(1).ok().unwrap();
        assert!(burst.stats().poses > 0);
        assert!(burst.stats().accepted > 0);
        assert!(burst.queue_stats().dropped > 0);
    }
}
