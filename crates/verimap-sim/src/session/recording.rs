//! Native replay of a recorded live phone walk (docs/live-recording.md).
//!
//! The recorded raw messages go, in file order and in batches of at most
//! [`MAX_BATCH`], through the public [`LiveSession`] API, exactly as the
//! desktop worker feeds a live channel. Splitting a stream into batches
//! does not change the resulting state (docs/live-ingest.md), so native
//! replay and the browser's paced replay reach the same final state.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Serialize;
use sha2::{Digest, Sha256};
use verimap_domain::DomainError;
use verimap_protocol::live::{
    LiveAnchorDto, LiveIngestEventDto, LivePoseDto, LiveRejectCode, LiveStatusDto,
};

use super::live::{AnchorPolicy, LiveSession, MAX_BATCH};

/// What one replay produced.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ReplaySummary {
    /// Recorded messages fed to the session.
    pub messages: u64,
    /// Batches submitted.
    pub batches: u64,
    /// Whole batches refused before processing any messages.
    pub batch_errors: u64,
    /// Messages the session processed (all, unless it stopped).
    pub processed: u64,
    /// New valid messages, late ones included.
    pub accepted: u64,
    /// Exact repeats.
    pub duplicates: u64,
    /// Accepted but late samples.
    pub late: u64,
    /// Refused messages.
    pub rejected: u64,
    /// Refused messages by reject code.
    pub reject_codes: BTreeMap<&'static str, u64>,
    /// Poses admitted to the scene.
    pub poses: u64,
    /// Valid fixes whose pose the scene refused.
    pub pose_rejects: u64,
    /// Committed scene events.
    pub events: u64,
    /// Why processing stopped, if it did.
    pub stopped: Option<LiveRejectCode>,
    /// The scene anchor, once chosen.
    pub anchor: Option<LiveAnchorDto>,
    /// Local mode: the recorded GPS georeference, if any.
    pub georeference: Option<LiveAnchorDto>,
    /// The first admitted pose.
    pub first_pose: Option<LivePoseDto>,
    /// The last admitted pose.
    pub last_pose: Option<LivePoseDto>,
    /// Final session status (includes the canonical state hash).
    pub status: LiveStatusDto,
    /// SHA-256 of every batch answer in order, as a determinism witness.
    /// It covers the in-memory answers, not a stable wire encoding, so
    /// compare it only between runs of the same build.
    pub outcomes_sha256: String,
}

impl ReplaySummary {
    fn include(&mut self, event: LiveIngestEventDto) {
        self.batches += 1;
        if let LiveIngestEventDto::Batch(batch) = event {
            self.processed += u64::from(batch.processed);
            self.accepted += u64::from(batch.accepted);
            self.duplicates += u64::from(batch.duplicates);
            self.late += u64::from(batch.late);
            self.rejected += u64::from(batch.rejected);
            self.events += u64::from(batch.events);
            for reject in &batch.rejects {
                *self.reject_codes.entry(reject.code.as_str()).or_default() += 1;
            }
            self.pose_rejects += count(batch.pose_rejects.len());
            self.poses += count(batch.poses.len());
            if self.first_pose.is_none() {
                self.first_pose = batch.poses.first().cloned();
            }
            self.last_pose = batch.poses.last().cloned().or(self.last_pose.take());
            self.stopped = self.stopped.or(batch.stopped);
        } else {
            self.batch_errors += 1;
        }
    }
}

/// Feeds `messages` in order through a new [`LiveSession`] with `policy`.
pub fn replay_recording<S: AsRef<str>>(
    messages: &[S],
    policy: AnchorPolicy,
) -> Result<ReplaySummary, DomainError> {
    let mut session = LiveSession::new(policy)?;
    let mut hasher = HashWriter(Sha256::new());
    let mut summary = ReplaySummary {
        messages: count(messages.len()),
        batches: 0,
        batch_errors: 0,
        processed: 0,
        accepted: 0,
        duplicates: 0,
        late: 0,
        rejected: 0,
        reject_codes: BTreeMap::new(),
        poses: 0,
        pose_rejects: 0,
        events: 0,
        stopped: None,
        anchor: None,
        georeference: None,
        first_pose: None,
        last_pose: None,
        status: session.status(),
        outcomes_sha256: String::new(),
    };
    for chunk in messages.chunks(MAX_BATCH) {
        let event = session.push_batch(chunk);
        // Debug formatting of an in-memory value cannot fail.
        let _ = writeln!(hasher, "{event:?}");
        summary.include(event);
    }
    summary.status = session.status();
    summary.anchor = summary.status.anchor.clone();
    summary.georeference = summary.status.georeference.clone();
    summary.outcomes_sha256 = hasher
        .0
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(summary)
}

/// The summary of one replay and whether a second, independent replay of
/// the same messages produced an identical summary.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckedReplay {
    /// Both runs produced the same summary, outcome hash included.
    pub deterministic: bool,
    /// The first run's summary.
    pub summary: ReplaySummary,
}

/// Replays twice with fresh sessions and compares the results.
pub fn replay_recording_twice<S: AsRef<str>>(
    messages: &[S],
    policy: AnchorPolicy,
) -> Result<CheckedReplay, DomainError> {
    let summary = replay_recording(messages, policy)?;
    let again = replay_recording(messages, policy)?;
    Ok(CheckedReplay {
        deterministic: summary == again,
        summary,
    })
}

fn count(n: usize) -> u64 {
    u64::try_from(n).unwrap_or(u64::MAX)
}

struct HashWriter(Sha256);

impl std::fmt::Write for HashWriter {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0.update(s.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_protocol::live::{LiveAnchorOriginDto, LivePhaseDto};
    use verimap_protocol::recording::parse_recording;

    const VALID: &str = include_str!("../../../../fixtures/live-sensors-v1/valid.jsonl");
    const INVALID: &str = include_str!("../../../../fixtures/live-sensors-v1/invalid.jsonl");
    const WALK: &str = include_str!("../../../../fixtures/live-recording-v1/walk.jsonl");

    fn direct(text: &str, policy: AnchorPolicy) -> LiveStatusDto {
        let lines: Vec<&str> = text.lines().collect();
        let mut session = LiveSession::new(policy).unwrap();
        session.push_batch(&lines);
        session.status()
    }

    #[test]
    fn fixture_recording_replays_like_the_sensor_fixture() {
        let recording = parse_recording(WALK.as_bytes()).unwrap();
        let valid: Vec<&str> = VALID.lines().collect();
        assert_eq!(recording.data(), valid);
        for policy in [AnchorPolicy::default(), AnchorPolicy::local()] {
            let checked = replay_recording_twice(&recording.data(), policy).unwrap();
            assert!(checked.deterministic);
            let s = &checked.summary;
            assert_eq!(s.status, direct(VALID, policy));
            assert_eq!(s.messages, u64::try_from(valid.len()).unwrap());
            assert_eq!(s.batches, 1);
            assert_eq!(s.processed, s.messages);
            assert_eq!(s.accepted + s.duplicates + s.rejected, s.processed);
            assert_eq!(s.stopped, None);
            assert_eq!(s.outcomes_sha256.len(), 64);
            assert_eq!(s.anchor, s.status.anchor);
        }
        let first_fix = replay_recording(&recording.data(), AnchorPolicy::default()).unwrap();
        let anchor = first_fix.anchor.unwrap();
        assert_eq!(anchor.origin, LiveAnchorOriginDto::FirstFix);
        assert_eq!(first_fix.poses, 3);
        assert_eq!(first_fix.pose_rejects, 1);
        assert!(first_fix.georeference.is_none());
        assert_ne!(first_fix.first_pose, first_fix.last_pose);
        let local = replay_recording(&recording.data(), AnchorPolicy::local()).unwrap();
        assert_eq!(
            local.anchor.unwrap().origin,
            LiveAnchorOriginDto::LocalNominal
        );
        assert_eq!(
            local.georeference.unwrap().origin,
            LiveAnchorOriginDto::FirstFix
        );
        assert_eq!(local.poses, 1);
        assert_eq!(local.first_pose, local.last_pose);
        assert_ne!(local.outcomes_sha256, first_fix.outcomes_sha256);
    }

    #[test]
    fn reports_whole_batch_refusals_separately() {
        let policy = AnchorPolicy::default();
        let mut session = LiveSession::new(policy).unwrap();
        let mut summary = replay_recording::<&str>(&[], policy).unwrap();
        summary.include(session.push_batch(&[""; MAX_BATCH + 1]));
        assert_eq!(summary.batch_errors, 1);
        assert_eq!(summary.processed, 0);
        assert_eq!(summary.rejected, 0);
    }

    #[test]
    fn batching_follows_the_session_limit() {
        // The stream repeated over 600 messages: after the first copy every
        // message is an exact duplicate, spread over three batches, so
        // the scene state equals one copy's.
        let lines: Vec<&str> = VALID.lines().cycle().take(600).collect();
        let s = replay_recording(&lines, AnchorPolicy::default()).unwrap();
        assert_eq!(s.batches, 3);
        assert_eq!(s.processed, 600);
        assert_eq!(s.duplicates, 600 - s.accepted - s.rejected);
        assert_eq!(
            s.status.state_hash,
            direct(VALID, AnchorPolicy::default()).state_hash
        );
    }

    #[test]
    fn counts_reject_codes() {
        let lines: Vec<&str> = INVALID.lines().collect();
        let s = replay_recording(&lines, AnchorPolicy::default()).unwrap();
        assert_eq!(s.reject_codes.values().sum::<u64>(), s.rejected);
        assert!(s.reject_codes.contains_key("no_hello"));
        assert!(s.reject_codes.contains_key("too_large"));
        assert_eq!(s.poses, 0);
        assert!(s.first_pose.is_none() && s.last_pose.is_none());
    }

    #[test]
    fn empty_recording_reports_the_initial_status() {
        let s = replay_recording::<&str>(&[], AnchorPolicy::default()).unwrap();
        assert_eq!(s.batches, 0);
        assert_eq!(s.status.phase, LivePhaseDto::AwaitingHello);
        assert_eq!(s.anchor, None);
    }

    #[test]
    fn refuses_an_invalid_policy() {
        let bad = AnchorPolicy::FirstFix { max_h_acc_m: -1.0 };
        assert!(replay_recording(&["x"], bad).is_err());
        assert!(replay_recording_twice(&["x"], bad).is_err());
    }
}
