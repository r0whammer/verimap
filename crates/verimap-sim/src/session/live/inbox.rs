//! Bounded inbox between a live data channel and [`LiveSession`]
//! processing. See docs/live-ingest.md#bounded-inbox.
//!
//! The browser worker offers every message as it arrives and drains at most
//! one batch per turn, so a slow turn backs messages up here, where the
//! shedding policy knows what each message means, instead of in an unbounded
//! JavaScript queue. When the inbox is full, room is made in this order:
//!
//! 1. the oldest queued motion sample, else an incoming motion sample
//!    (motion is retained only and never moves the scene);
//! 2. the oldest queued invalid message, else an incoming invalid one (it
//!    would only have been rejected);
//! 3. the oldest queued orientation, if a newer orientation (queued or
//!    incoming) supersedes it;
//! 4. otherwise the incoming message is refused. Queued hello, GPS, visibility and
//!    screen messages are never removed.
//!
//! Each case has its own counter, so nothing leaves the inbox uncounted.
//!
//! Desktop depth frames have a separate keep-only-latest slot. A newer frame
//! replaces a waiting one and the replaced frame is counted as superseded;
//! it committed nothing. A frame is processed only once no sensor message is
//! queued, so depth never delays a sensor batch and is fitted against the
//! newest admitted pose and orientation. Committed events are never shed:
//! only raw input waits or is replaced here.

use std::collections::VecDeque;

use verimap_protocol::U64String;
use verimap_protocol::live::{
    LIVE_MAX_MESSAGE_BYTES, LiveInboxDto, LiveIngestEventDto, LiveMessage, LiveSample,
    parse_live_message,
};
use verimap_protocol::live_depth::{LiveDepthFrame, LiveDepthParseError, parse_live_depth};

use super::{LiveSession, MAX_BATCH};

/// Most messages one session's inbox holds: four full batches, at most
/// 2 MiB of message text.
pub const INBOX_CAPACITY: usize = 4 * MAX_BATCH;

/// What the shedding policy needs to know about a queued message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Class {
    Motion,
    Orientation,
    Invalid,
    /// Hello, GPS, visibility and screen: never shed once queued.
    Kept,
}

#[derive(Debug, Clone)]
struct Queued {
    text: String,
    class: Class,
    t_us: Option<u64>,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Inbox {
    queue: VecDeque<Queued>,
    peak: usize,
    offered: u64,
    drained: u64,
    shed_motion: u64,
    coalesced_orientation: u64,
    shed_invalid: u64,
    refused: u64,
    oversized: u64,
    /// Newest `t_us` of any sample offered.
    newest_us: Option<u64>,
    /// The latest depth frame not yet processed, parsed (and so bounded)
    /// when offered.
    depth: Option<Result<LiveDepthFrame, LiveDepthParseError>>,
    depth_offered: u64,
    depth_drained: u64,
    depth_superseded: u64,
}

fn classify(text: &str) -> (Class, Option<u64>) {
    match parse_live_message(text) {
        Ok(LiveMessage::Sample { t_us, sample, .. }) => {
            let class = match sample {
                LiveSample::Motion(_) => Class::Motion,
                LiveSample::Orientation(_) => Class::Orientation,
                LiveSample::Gps(_) | LiveSample::Screen(_) | LiveSample::Visibility(_) => {
                    Class::Kept
                }
            };
            (class, Some(t_us))
        }
        Ok(LiveMessage::Hello(_)) => (Class::Kept, None),
        Ok(LiveMessage::RelativePose(r)) => (Class::Kept, Some(r.t_us)),
        Err(_) => (Class::Invalid, None),
    }
}

fn small(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Inbox {
    fn offer(&mut self, text: &str) -> bool {
        self.offered += 1;
        if text.len() > LIVE_MAX_MESSAGE_BYTES {
            self.oversized += 1;
            return false;
        }
        let (class, t_us) = classify(text);
        self.newest_us = self.newest_us.max(t_us);
        if self.queue.len() >= INBOX_CAPACITY && !self.make_room(class) {
            return false;
        }
        self.queue.push_back(Queued {
            text: text.to_owned(),
            class,
            t_us,
        });
        self.peak = self.peak.max(self.queue.len());
        true
    }

    /// Frees one slot and returns true, or counts `incoming` as shed or
    /// refused and returns false.
    fn make_room(&mut self, incoming: Class) -> bool {
        if self.take(Class::Motion) {
            self.shed_motion += 1;
            true
        } else if incoming == Class::Motion {
            self.shed_motion += 1;
            false
        } else if self.take(Class::Invalid) {
            self.shed_invalid += 1;
            true
        } else if incoming == Class::Invalid {
            self.shed_invalid += 1;
            false
        } else if self.superseded(incoming) {
            // Superseded implies at least one queued orientation.
            self.take(Class::Orientation);
            self.coalesced_orientation += 1;
            true
        } else {
            self.refused += 1;
            false
        }
    }

    /// Whether the oldest queued orientation has a newer one behind it.
    fn superseded(&self, incoming: Class) -> bool {
        let queued = self.count(Class::Orientation);
        queued + usize::from(incoming == Class::Orientation) > 1
    }

    fn count(&self, class: Class) -> usize {
        self.queue.iter().filter(|q| q.class == class).count()
    }

    /// Removes the oldest queued message of `class`, if there is one.
    fn take(&mut self, class: Class) -> bool {
        let found = self.queue.iter().position(|q| q.class == class);
        found.and_then(|i| self.queue.remove(i)).is_some()
    }

    fn take_batch(&mut self) -> Vec<String> {
        let n = self.queue.len().min(MAX_BATCH);
        self.drained += u64::try_from(n).unwrap_or(u64::MAX);
        self.queue.drain(..n).map(|q| q.text).collect()
    }

    fn dto(&self) -> LiveInboxDto {
        let oldest = self.queue.iter().filter_map(|q| q.t_us).min();
        let backlog = oldest
            .zip(self.newest_us)
            .map_or(0, |(old, new)| new.saturating_sub(old));
        LiveInboxDto {
            capacity: small(INBOX_CAPACITY),
            queued: small(self.queue.len()),
            peak: small(self.peak),
            offered: U64String(self.offered),
            drained: U64String(self.drained),
            shed_motion: U64String(self.shed_motion),
            coalesced_orientation: U64String(self.coalesced_orientation),
            shed_invalid: U64String(self.shed_invalid),
            refused: U64String(self.refused),
            oversized: U64String(self.oversized),
            backlog_us: U64String(backlog),
            depth_offered: U64String(self.depth_offered),
            depth_drained: U64String(self.depth_drained),
            depth_superseded: U64String(self.depth_superseded),
            depth_pending: self.depth.is_some(),
        }
    }

    fn offer_depth(&mut self, text: &str) {
        self.depth_offered += 1;
        let replaced = self.depth.replace(parse_live_depth(text));
        self.depth_superseded += u64::from(replaced.is_some());
    }

    /// The waiting depth frame, once no sensor message is queued.
    fn take_depth(&mut self) -> Option<Result<LiveDepthFrame, LiveDepthParseError>> {
        let frame = self.depth.take_if(|_| self.queue.is_empty())?;
        self.depth_drained += 1;
        Some(frame)
    }
}

impl LiveSession {
    /// Offers one raw data-channel message to the session's bounded inbox
    /// ([`INBOX_CAPACITY`]). A full inbox makes room by the shedding order
    /// in this module's documentation. Returns whether `text` was queued;
    /// either way it is counted in [`LiveSession::inbox`].
    pub fn offer(&mut self, text: &str) -> bool {
        self.inbox.offer(text)
    }

    /// Messages waiting in the inbox.
    pub fn queued(&self) -> usize {
        self.inbox.queue.len()
    }

    /// Offers one desktop depth frame (`LiveDepthFrameDto` JSON) to the
    /// keep-only-latest depth slot. It is parsed now, so the slot holds at
    /// most one bounded frame; a frame already waiting is superseded.
    pub fn offer_depth(&mut self, text: &str) {
        self.inbox.offer_depth(text);
    }

    /// Whether [`LiveSession::drain`] has anything to process: queued
    /// messages or a waiting depth frame.
    pub fn has_pending(&self) -> bool {
        !self.inbox.queue.is_empty() || self.inbox.depth.is_some()
    }

    /// The inbox counters and backlog now.
    pub fn inbox(&self) -> LiveInboxDto {
        self.inbox.dto()
    }

    /// Processes up to [`MAX_BATCH`] queued messages in arrival order, as
    /// [`LiveSession::push_batch`] does, and attaches the inbox state. Once
    /// no message is queued, processes the waiting depth frame instead, as
    /// [`LiveSession::push_depth`] does.
    pub fn drain(&mut self) -> LiveIngestEventDto {
        if let Some(frame) = self.inbox.take_depth() {
            let mut result = self.depth_result(frame);
            result.inbox = Some(self.inbox.dto());
            return LiveIngestEventDto::Depth(Box::new(result));
        }
        let texts = self.inbox.take_batch();
        let mut batch = self.process(&texts);
        batch.inbox = Some(self.inbox.dto());
        LiveIngestEventDto::Batch(Box::new(batch))
    }
}

#[cfg(test)]
mod tests {
    use super::super::AnchorPolicy;
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;

    const SOURCE: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90";
    const T0: u64 = 5_000_000;

    fn hello() -> String {
        json!({"v":1,"kind":"hello","source":SOURCE,"clock":"phone-perf",
           "wall_unix_ms":"1765800000000","t_us":T0.to_string(),"ua":"test"})
        .to_string()
    }

    fn gps(seq: u64) -> String {
        json!({"v":1,"kind":"gps","seq":seq.to_string(),"t_us":(T0 + seq * 1000).to_string(),
           "fix_unix_ms":"1765800000500","lat_deg":38.75,"lon_deg":-98.35,
           "alt_ellipsoid_m":0.0,"h_acc_m":4.0,"v_acc_m":3.92,
           "heading_deg":null,"speed_mps":null})
        .to_string()
    }

    fn orientation(seq: u64) -> String {
        json!({"v":1,"kind":"orientation","seq":seq.to_string(),
           "t_us":(T0 + seq * 1000).to_string(),"absolute":true,"quat_xyzw":[0.0,0.0,0.0,1.0]})
        .to_string()
    }

    fn motion(seq: u64) -> String {
        json!({"v":1,"kind":"motion","seq":seq.to_string(),"t_us":(T0 + seq * 1000).to_string(),
           "accel_mps2":null,"accel_incl_gravity_mps2":null,"gyro_rps":null,"interval_ms":16.0})
        .to_string()
    }

    fn session() -> LiveSession {
        LiveSession::new(AnchorPolicy::default()).unwrap()
    }

    /// Every offered message is in exactly one place.
    fn balanced(inbox: &LiveInboxDto) {
        let accounted = u64::from(inbox.queued)
            + inbox.drained.0
            + inbox.shed_motion.0
            + inbox.coalesced_orientation.0
            + inbox.shed_invalid.0
            + inbox.refused.0
            + inbox.oversized.0;
        assert_eq!(inbox.offered.0, accounted, "{inbox:?}");
        assert!(inbox.queued <= inbox.capacity && inbox.peak <= inbox.capacity);
    }

    #[test]
    fn drains_in_order_and_at_most_one_batch_at_a_time() {
        let mut live = session();
        assert!(live.offer(&hello()));
        for seq in 0..300 {
            assert!(live.offer(&motion(seq)));
        }
        assert!(live.offer(&gps(300)));
        assert_eq!(live.queued(), 302);
        assert!(live.has_pending());
        let LiveIngestEventDto::Batch(first) = live.drain() else {
            panic!("batch expected");
        };
        assert_eq!(first.processed, 256);
        let inbox = first.inbox.unwrap();
        assert_eq!((inbox.queued, inbox.peak, inbox.drained.0), (46, 302, 256));
        // Oldest queued is motion 255 (t_us T0 + 255 ms); newest is the fix.
        assert_eq!(inbox.backlog_us.0, 45_000);
        balanced(&inbox);
        let LiveIngestEventDto::Batch(second) = live.drain() else {
            panic!("batch expected");
        };
        assert_eq!((second.processed, second.poses.len()), (46, 1));
        let inbox = second.inbox.unwrap();
        assert_eq!((inbox.queued, inbox.backlog_us.0), (0, 0));
        assert_eq!(live.inbox(), inbox);
        assert_eq!(second.status.counts.received.0, 302);
        // An empty drain is a no-op batch; push_batch never carries inbox state.
        let LiveIngestEventDto::Batch(empty) = live.drain() else {
            panic!("batch expected");
        };
        assert_eq!(empty.processed, 0);
        assert!(!live.has_pending());
        let LiveIngestEventDto::Batch(direct) = live.push_batch(&[gps(301)]) else {
            panic!("batch expected");
        };
        assert!(direct.inbox.is_none());
    }

    #[test]
    fn sheds_motion_then_invalid_then_superseded_orientation_and_never_fixes() {
        let mut live = session();
        assert!(live.offer(&hello()));
        assert!(live.offer("{}"));
        assert!(live.offer(&orientation(0)));
        assert!(live.offer(&motion(1)));
        let mut seq = 2;
        while live.queued() < INBOX_CAPACITY {
            assert!(live.offer(&gps(seq)));
            seq += 1;
        }
        let mut next = || {
            seq += 1;
            seq
        };
        // A fix replaces the queued motion; then incoming motion is shed.
        assert!(live.offer(&gps(next())));
        assert!(!live.offer(&motion(next())));
        // A fix replaces the queued invalid message; incoming invalid is shed.
        assert!(live.offer(&gps(next())));
        assert!(!live.offer("[]"));
        // One orientation is queued and nothing supersedes it: refuse the fix.
        assert!(!live.offer(&gps(next())));
        // A newer orientation supersedes the queued one.
        assert!(live.offer(&orientation(next())));
        assert!(live.offer(&orientation(next())));
        assert!(!live.offer(&"x".repeat(LIVE_MAX_MESSAGE_BYTES + 1)));
        let inbox = live.inbox();
        let counts = (
            inbox.shed_motion.0,
            inbox.shed_invalid.0,
            inbox.coalesced_orientation.0,
            inbox.refused.0,
            inbox.oversized.0,
        );
        assert_eq!(counts, (2, 2, 2, 1, 1));
        assert_eq!(inbox.queued, inbox.capacity);
        balanced(&inbox);
        // The hello and every queued fix survive, in order.
        let LiveIngestEventDto::Batch(batch) = live.drain() else {
            panic!("batch expected");
        };
        assert_eq!((batch.accepted, batch.rejected), (256, 0));
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(8))]
        #[test]
        fn every_offer_is_accounted_for(kinds in proptest::collection::vec(0u8..6, 0..1400)) {
            let mut live = session();
            for (seq, kind) in (0u64..).zip(kinds) {
                let text = match kind {
                    0 => motion(seq),
                    1 => orientation(seq),
                    2 => gps(seq),
                    3 => "{}".to_owned(),
                    4 => hello(),
                    _ => {
                        let _ = live.drain();
                        continue;
                    }
                };
                live.offer(&text);
                balanced(&live.inbox());
            }
        }
    }

    #[test]
    fn relative_poses_queue_as_kept_messages_with_their_capture_time() {
        let mut live = session();
        assert!(live.offer(&hello()));
        let pose = json!({"v":1,"kind":"relative_pose","source":"desktop-vio:test","seq":"0",
            "t_us":(T0 + 400_000).to_string(),"tracking":"tracking","reset":false,
            "position_m":[0.0,0.0,0.0],"quat_xyzw":[0.0,0.0,0.0,1.0],"sigma_m":0.1})
        .to_string();
        assert!(live.offer(&motion(0)));
        assert!(live.offer(&pose));
        assert_eq!(live.inbox().backlog_us.0, 400_000);
        let LiveIngestEventDto::Batch(b) = live.drain() else {
            panic!("batch expected");
        };
        assert_eq!((b.accepted, b.rejected), (3, 0));
        balanced(&b.inbox.unwrap());
    }
}
