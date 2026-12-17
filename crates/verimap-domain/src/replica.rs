//! A replica: a read-only copy of an authority's scene that follows its
//! ordered journal (CLAUDE.md §4 connected mode, §7 bounded streaming).
//!
//! The replica is transport-free and clock-free. Its host (the browser
//! worker, or a native client) performs the [`ReplicaAction`]s it asks for,
//! reports what arrives, and passes a monotonic time in milliseconds. The
//! same reducer as the authority applies every event, so a replica never
//! has its own interpretation of the scene.
//!
//! - **Bootstrap.** It starts from a checkpoint at sequence N and then
//!   applies N+1 onward. Events that arrive before the checkpoint are held
//!   in a bounded buffer.
//! - **Gaps.** An event after a missing one is buffered and the missing
//!   range is fetched; a gap too large to fetch, or a full buffer, asks for
//!   a newer checkpoint instead.
//! - **Duplicates.** A repeat of a retained event is ignored when equal and
//!   is a conflict when different. A conflict, or an event the reducer
//!   refuses, means this copy cannot be trusted, so it resnapshots.
//! - **Flow control.** A client too far behind the head, or told by the
//!   authority that it fell behind, takes a newer checkpoint rather than an
//!   unbounded backlog.
//! - **Reconnect.** An unexpected disconnect retries with exponential
//!   backoff from the last applied sequence.
//!
//! [`ReplicaStatus::current`] is true only when the stream is open and the
//! replica has applied everything up to the newest sequence it knows of.

use std::collections::{BTreeMap, VecDeque};

use crate::{ApplyError, Changes, CommittedEvent, SceneStore};

/// Bounds and timing. All bounds are in events, all times in milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaConfig {
    /// Events held ahead of the next expected sequence, during bootstrap or
    /// a gap. A full buffer takes a newer checkpoint instead.
    pub max_buffered: usize,
    /// Largest gap filled by fetching events; a larger one resnapshots.
    pub max_fetch_gap: u64,
    /// Largest backlog accepted when a stream opens; more resnapshots.
    pub max_catch_up: u64,
    /// Applied events kept to compare against repeats.
    pub recent_events: usize,
    /// First reconnect delay.
    pub backoff_initial_ms: u64,
    /// Longest reconnect delay.
    pub backoff_max_ms: u64,
}

impl Default for ReplicaConfig {
    /// Matches the gateway's defaults: its 1,000-event pages, 10,000-event
    /// stream backlog and 1,024-event live window (docs/gateway.md).
    fn default() -> Self {
        Self {
            max_buffered: 1_024,
            max_fetch_gap: 1_000,
            max_catch_up: 10_000,
            recent_events: 1_024,
            backoff_initial_ms: 500,
            backoff_max_ms: 30_000,
        }
    }
}

/// Something the host must do for the replica.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaAction {
    /// Fetch the authority's checkpoint and report it with
    /// [`Replica::on_checkpoint`] or [`Replica::checkpoint_failed`].
    FetchCheckpoint,
    /// Open stream `connection`, continuing after `after`. Report its
    /// frames tagged with `connection`; frames of any other connection are
    /// ignored.
    Subscribe {
        /// Tags this stream's reports.
        connection: u64,
        /// The last applied sequence.
        after: u64,
    },
    /// Close the open stream, if any. It is not reported as a disconnect.
    Disconnect,
    /// Fetch up to `limit` events after `after` and report them with
    /// [`Replica::on_events`] or [`Replica::events_failed`].
    FetchEvents {
        /// The last applied sequence.
        after: u64,
        /// How many are missing.
        limit: u64,
    },
}

/// Why the replica discarded its copy or a frame. Kept for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaFault {
    /// Two different events arrived with the same sequence.
    Conflict {
        /// The sequence.
        sequence: u64,
    },
    /// The shared reducer refused the next event.
    Rejected(ApplyError),
    /// The stream belongs to another scene epoch.
    EpochChanged {
        /// The stream's epoch.
        found: u32,
    },
    /// The authority said this client fell behind.
    FellBehind,
    /// More events were missing or buffered than the configured bounds.
    TooFarBehind {
        /// Missing or buffered events.
        events: u64,
    },
    /// A checkpoint whose state hash differs from the advertised one.
    CheckpointHash,
    /// A frame or response the host could not decode.
    Malformed,
}

impl core::fmt::Display for ReplicaFault {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Conflict { sequence } => {
                write!(f, "two different events claim sequence {sequence}")
            }
            Self::Rejected(e) => write!(f, "the reducer refused an event: {e}"),
            Self::EpochChanged { found } => write!(f, "the scene moved to epoch {found}"),
            Self::FellBehind => f.write_str("the authority dropped this slow client"),
            Self::TooFarBehind { events } => write!(f, "{events} events behind"),
            Self::CheckpointHash => f.write_str("the checkpoint failed its state hash"),
            Self::Malformed => f.write_str("a message could not be decoded"),
        }
    }
}

/// What became of one reported event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventOutcome {
    /// Applied, with these changes, followed by any buffered events that
    /// became next in sequence.
    Applied(Changes),
    /// Held until earlier events arrive.
    Buffered,
    /// A repeat of an event already applied or buffered.
    Duplicate,
    /// Neither compared nor applied: it came from a closed stream, or it is
    /// older than both the retained events and the checkpoint.
    Ignored,
    /// The replica discarded its copy and resnapshots.
    Discarded,
}

/// The stream's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// No stream, and none scheduled.
    Idle,
    /// A subscription or checkpoint request is outstanding.
    Connecting,
    /// The stream is open.
    Open,
    /// Waiting to retry after a failure.
    Waiting {
        /// When to retry.
        retry_at_ms: u64,
    },
}

/// Counts since the replica started.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReplicaCounters {
    /// Events applied.
    pub applied: u64,
    /// Matching repeats ignored.
    pub duplicates: u64,
    /// Different events with one sequence.
    pub conflicts: u64,
    /// Gaps detected.
    pub gaps: u64,
    /// Checkpoints requested.
    pub resnapshots: u64,
    /// Unexpected disconnects and failed requests.
    pub disconnects: u64,
}

/// What a UI shows about the replica.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaStatus {
    /// Stream state.
    pub link: LinkState,
    /// Last applied sequence; `None` before the first checkpoint.
    pub sequence: Option<u64>,
    /// Newest sequence the authority is known to have.
    pub head: u64,
    /// Events known to exist but not applied.
    pub behind: u64,
    /// Whether events are missing before buffered ones.
    pub gap: bool,
    /// Whether a checkpoint is being fetched.
    pub resyncing: bool,
    /// Milliseconds since the authority last sent anything.
    pub age_ms: Option<u64>,
    /// The most recent fault.
    pub fault: Option<ReplicaFault>,
    /// Counts since start.
    pub counters: ReplicaCounters,
    /// True only when the stream is open, no checkpoint or fetch is
    /// pending, nothing is buffered, and the replica has applied the head.
    pub current: bool,
}

/// A read-only copy of an authority's scene. See the module documentation.
#[derive(Debug, Clone)]
pub struct Replica {
    config: ReplicaConfig,
    store: Option<SceneStore>,
    /// Sequence of the checkpoint the store started from.
    base: u64,
    buffer: BTreeMap<u64, CommittedEvent>,
    recent: VecDeque<CommittedEvent>,
    link: LinkState,
    connection: u64,
    checkpoint_pending: bool,
    fetch_pending: bool,
    failures: u32,
    head: u64,
    last_contact_ms: Option<u64>,
    fault: Option<ReplicaFault>,
    counters: ReplicaCounters,
}

impl Replica {
    /// A replica with no state yet.
    pub fn new(config: ReplicaConfig) -> Self {
        Self {
            config,
            store: None,
            base: 0,
            buffer: BTreeMap::new(),
            recent: VecDeque::new(),
            link: LinkState::Idle,
            connection: 0,
            checkpoint_pending: false,
            fetch_pending: false,
            failures: 0,
            head: 0,
            last_contact_ms: None,
            fault: None,
            counters: ReplicaCounters::default(),
        }
    }

    /// The replicated state, once a checkpoint has been accepted.
    pub fn store(&self) -> Option<&SceneStore> {
        self.store.as_ref()
    }

    /// Begins: fetches the first checkpoint.
    pub fn start(&mut self) -> Vec<ReplicaAction> {
        let mut actions = Vec::new();
        self.resnapshot(&mut actions);
        actions
    }

    /// Accepts a checkpoint whose advertised state hash is `state_hash`,
    /// applies any buffered events after it, and subscribes after it.
    /// A checkpoint that fails its hash is refused and retried later.
    pub fn on_checkpoint(
        &mut self,
        store: SceneStore,
        state_hash: u64,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        self.last_contact_ms = Some(now_ms);
        if store.state_hash() != state_hash {
            self.fault = Some(ReplicaFault::CheckpointHash);
            return self.fail(now_ms);
        }
        let mut actions = Vec::new();
        self.checkpoint_pending = false;
        self.base = store.last_sequence();
        self.head = self.head.max(self.base);
        self.recent.clear();
        self.store = Some(store);
        self.buffer = self.buffer.split_off(&(self.base + 1));
        self.drain();
        self.fill_gap(&mut actions);
        if !self.checkpoint_pending {
            self.connection += 1;
            self.link = LinkState::Connecting;
            actions.push(ReplicaAction::Subscribe {
                connection: self.connection,
                after: self.base,
            });
        }
        actions
    }

    /// The checkpoint request failed, or its response could not be decoded
    /// (`malformed`); it is retried after a backoff.
    pub fn checkpoint_failed(&mut self, malformed: bool, now_ms: u64) -> Vec<ReplicaAction> {
        self.note_malformed(malformed);
        self.fail(now_ms)
    }

    /// Stream `connection` opened in `epoch` after `after`, when the
    /// authority's head was `head`.
    pub fn on_hello(
        &mut self,
        connection: u64,
        epoch: u32,
        head: u64,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        let mut actions = Vec::new();
        if connection != self.connection || self.link != LinkState::Connecting {
            return actions;
        }
        self.last_contact_ms = Some(now_ms);
        self.link = LinkState::Open;
        self.failures = 0;
        self.head = self.head.max(head);
        let last = self.last_sequence();
        if self.store.as_ref().is_some_and(|s| s.epoch() != epoch) {
            self.fault = Some(ReplicaFault::EpochChanged { found: epoch });
            self.resnapshot(&mut actions);
        } else if head.saturating_sub(last) > self.config.max_catch_up {
            self.fault = Some(ReplicaFault::TooFarBehind {
                events: head - last,
            });
            self.resnapshot(&mut actions);
        }
        actions
    }

    /// An event from stream `connection`.
    pub fn on_stream_event(
        &mut self,
        connection: u64,
        event: CommittedEvent,
        now_ms: u64,
    ) -> (EventOutcome, Vec<ReplicaAction>) {
        if connection != self.connection || self.link != LinkState::Open {
            return (EventOutcome::Ignored, Vec::new());
        }
        self.on_event(event, now_ms)
    }

    /// A page of fetched events, and the authority's head when it was read.
    pub fn on_events(
        &mut self,
        events: Vec<CommittedEvent>,
        head: u64,
        now_ms: u64,
    ) -> (Vec<EventOutcome>, Vec<ReplicaAction>) {
        self.fetch_pending = false;
        self.head = self.head.max(head);
        let mut outcomes = Vec::new();
        let mut actions = Vec::new();
        for event in events {
            let (outcome, more) = self.on_event(event, now_ms);
            outcomes.push(outcome);
            actions.extend(more);
        }
        self.last_contact_ms = Some(now_ms);
        self.fill_gap(&mut actions);
        (outcomes, actions)
    }

    /// The events request failed, or its response could not be decoded
    /// (`malformed`); it is retried after a backoff, from a new
    /// subscription.
    pub fn events_failed(&mut self, malformed: bool, now_ms: u64) -> Vec<ReplicaAction> {
        self.note_malformed(malformed);
        self.fetch_pending = false;
        let mut actions = vec![ReplicaAction::Disconnect];
        actions.extend(self.fail(now_ms));
        actions
    }

    /// The authority dropped stream `connection` because it fell behind,
    /// or refused to open it because the backlog is too long.
    pub fn on_resnapshot_required(&mut self, connection: u64) -> Vec<ReplicaAction> {
        let mut actions = Vec::new();
        let ours = matches!(self.link, LinkState::Open | LinkState::Connecting);
        if connection == self.connection && ours {
            self.fault = Some(ReplicaFault::FellBehind);
            self.resnapshot(&mut actions);
        }
        actions
    }

    /// Stream `connection` closed, failed to open, or sent something that
    /// could not be decoded (`malformed`). Unless the replica closed it on
    /// purpose, it reconnects after a backoff.
    pub fn disconnected(
        &mut self,
        connection: u64,
        malformed: bool,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        let ours = matches!(self.link, LinkState::Open | LinkState::Connecting);
        if connection != self.connection || !ours || self.checkpoint_pending {
            return Vec::new();
        }
        self.note_malformed(malformed);
        let mut actions = vec![ReplicaAction::Disconnect];
        actions.extend(self.fail(now_ms));
        actions
    }

    /// Call periodically; retries when a backoff has elapsed.
    pub fn poll(&mut self, now_ms: u64) -> Vec<ReplicaAction> {
        let mut actions = Vec::new();
        let LinkState::Waiting { retry_at_ms } = self.link else {
            return actions;
        };
        if now_ms < retry_at_ms {
            return actions;
        }
        self.link = LinkState::Connecting;
        if self.checkpoint_pending {
            actions.push(ReplicaAction::FetchCheckpoint);
        } else {
            self.connection += 1;
            actions.push(ReplicaAction::Subscribe {
                connection: self.connection,
                after: self.last_sequence(),
            });
        }
        actions
    }

    /// The state to show.
    pub fn status(&self, now_ms: u64) -> ReplicaStatus {
        let sequence = self.store.as_ref().map(SceneStore::last_sequence);
        let last = self.last_sequence();
        // Non-short-circuit `&`: every condition is evaluated, and any one
        // of them keeps the status from reading as current.
        let gap = !self.buffer.is_empty() & self.store.is_some();
        let behind = self.head.saturating_sub(last);
        ReplicaStatus {
            link: self.link,
            sequence,
            head: self.head,
            behind,
            gap,
            resyncing: self.checkpoint_pending,
            age_ms: self.last_contact_ms.map(|t| now_ms.saturating_sub(t)),
            fault: self.fault.clone(),
            counters: self.counters,
            current: (self.link == LinkState::Open)
                & sequence.is_some()
                & !self.checkpoint_pending
                & !self.fetch_pending
                & self.buffer.is_empty()
                & (behind == 0),
        }
    }

    fn last_sequence(&self) -> u64 {
        self.store.as_ref().map_or(0, SceneStore::last_sequence)
    }

    fn on_event(
        &mut self,
        event: CommittedEvent,
        now_ms: u64,
    ) -> (EventOutcome, Vec<ReplicaAction>) {
        let mut actions = Vec::new();
        self.last_contact_ms = Some(now_ms);
        self.head = self.head.max(event.sequence);
        let next = self.last_sequence().saturating_add(1);
        let outcome = match self.store.as_ref() {
            Some(_) if event.sequence < next => self.repeat(event, &mut actions),
            Some(_) if event.sequence == next => self.apply(event, &mut actions),
            _ => self.hold(event, &mut actions),
        };
        self.fill_gap(&mut actions);
        (outcome, actions)
    }

    /// An event at or below the last applied sequence.
    fn repeat(&mut self, event: CommittedEvent, actions: &mut Vec<ReplicaAction>) -> EventOutcome {
        match self.recent.iter().find(|e| e.sequence == event.sequence) {
            Some(seen) if *seen == event => {
                self.counters.duplicates += 1;
                EventOutcome::Duplicate
            }
            Some(_) => self.conflict(event.sequence, actions),
            None => EventOutcome::Ignored,
        }
    }

    /// The next event in sequence, then any buffered successors.
    fn apply(&mut self, event: CommittedEvent, actions: &mut Vec<ReplicaAction>) -> EventOutcome {
        match self.commit(event) {
            Ok(mut changes) => {
                changes.merge(self.drain());
                EventOutcome::Applied(changes)
            }
            Err(error) => {
                self.fault = Some(ReplicaFault::Rejected(error));
                self.resnapshot(actions);
                EventOutcome::Discarded
            }
        }
    }

    /// An event after a missing one, or before any checkpoint.
    fn hold(&mut self, event: CommittedEvent, actions: &mut Vec<ReplicaAction>) -> EventOutcome {
        let sequence = event.sequence;
        match self.buffer.get(&sequence) {
            Some(held) if *held == event => {
                self.counters.duplicates += 1;
                return EventOutcome::Duplicate;
            }
            Some(_) => return self.conflict(sequence, actions),
            None => {}
        }
        if self.buffer.len() >= self.config.max_buffered {
            self.fault = Some(ReplicaFault::TooFarBehind {
                events: self.buffer.len() as u64 + 1,
            });
            self.resnapshot(actions);
            return EventOutcome::Discarded;
        }
        if self.store.is_some() && self.buffer.is_empty() {
            self.counters.gaps += 1;
        }
        self.buffer.insert(sequence, event);
        EventOutcome::Buffered
    }

    fn conflict(&mut self, sequence: u64, actions: &mut Vec<ReplicaAction>) -> EventOutcome {
        self.counters.conflicts += 1;
        self.fault = Some(ReplicaFault::Conflict { sequence });
        self.resnapshot(actions);
        EventOutcome::Discarded
    }

    /// Applies one event in sequence and retains it for repeat checks.
    fn commit(&mut self, event: CommittedEvent) -> Result<Changes, ApplyError> {
        // Callers check that a store exists first.
        let missing = Err(ApplyError::ProvenanceMismatch);
        let changes = self.store.as_mut().map_or(missing, |s| s.apply(&event))?;
        self.counters.applied += 1;
        if self.recent.len() >= self.config.recent_events {
            self.recent.pop_front();
        }
        self.recent.push_back(event);
        Ok(changes)
    }

    /// Applies buffered events that are next in sequence. One that the
    /// reducer refuses is dropped with the rest of the buffer, and the
    /// replica resnapshots on the next gap check.
    fn drain(&mut self) -> Changes {
        let mut changes = Changes::default();
        loop {
            let next = self.last_sequence().saturating_add(1);
            let Some(event) = self.buffer.remove(&next) else {
                break;
            };
            match self.commit(event) {
                Ok(more) => changes.merge(more),
                Err(error) => {
                    self.fault = Some(ReplicaFault::Rejected(error));
                    self.buffer.clear();
                    self.store = None;
                }
            }
        }
        changes
    }

    /// Fetches the events missing before the buffer, or resnapshots when
    /// there are too many or the copy was discarded.
    fn fill_gap(&mut self, actions: &mut Vec<ReplicaAction>) {
        if self.checkpoint_pending || self.fetch_pending {
            return;
        }
        if self.store.is_none() {
            self.resnapshot(actions);
            return;
        }
        let Some(first) = self.buffer.keys().next().copied() else {
            return;
        };
        let after = self.last_sequence();
        let missing = first.saturating_sub(after).saturating_sub(1);
        if missing > self.config.max_fetch_gap {
            self.fault = Some(ReplicaFault::TooFarBehind { events: missing });
            self.resnapshot(actions);
            return;
        }
        self.fetch_pending = true;
        actions.push(ReplicaAction::FetchEvents {
            after,
            limit: missing,
        });
    }

    /// Drops the stream and buffered events and fetches a newer checkpoint.
    /// The current store stays readable until the checkpoint replaces it.
    fn resnapshot(&mut self, actions: &mut Vec<ReplicaAction>) {
        if self.checkpoint_pending {
            return;
        }
        if matches!(self.link, LinkState::Open | LinkState::Connecting) {
            actions.push(ReplicaAction::Disconnect);
        }
        self.counters.resnapshots += 1;
        self.checkpoint_pending = true;
        self.fetch_pending = false;
        self.buffer.clear();
        self.link = LinkState::Connecting;
        actions.push(ReplicaAction::FetchCheckpoint);
    }

    fn note_malformed(&mut self, malformed: bool) {
        if malformed {
            self.fault = Some(ReplicaFault::Malformed);
        }
    }

    /// Schedules a retry with exponential backoff.
    fn fail(&mut self, now_ms: u64) -> Vec<ReplicaAction> {
        self.counters.disconnects += 1;
        let shift = self.failures.min(16);
        let delay = self
            .config
            .backoff_initial_ms
            .saturating_mul(1 << shift)
            .min(self.config.backoff_max_ms);
        self.failures = self.failures.saturating_add(1);
        self.link = LinkState::Waiting {
            retry_at_ms: now_ms.saturating_add(delay),
        };
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checkpoint::tests::rich_authority;
    use crate::{Authority, Command, EventPayload, Provenance};

    use ReplicaAction::{Disconnect, FetchCheckpoint, FetchEvents, Subscribe};

    /// The rich fixture plus `extra` clock events.
    fn authority(extra: u64) -> Authority {
        let mut a = rich_authority();
        for _ in 0..extra {
            let to_tick = a.store().tick() + 1;
            a.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        a
    }

    fn event(a: &Authority, sequence: u64) -> CommittedEvent {
        a.journal()[usize::try_from(sequence - 1).unwrap()].clone()
    }

    fn checkpoint(a: &Authority, sequence: u64) -> (SceneStore, u64) {
        let store = a.replay_to(sequence).unwrap();
        let hash = store.state_hash();
        (store, hash)
    }

    /// A clock event at `sequence` that differs from the authority's.
    fn forged(a: &Authority, sequence: u64) -> CommittedEvent {
        let mut e = event(a, sequence);
        e.provenance = Provenance::Clock;
        e.payload = EventPayload::ClockAdvanced { to_tick: 999_999 };
        e
    }

    fn config() -> ReplicaConfig {
        ReplicaConfig {
            max_buffered: 4,
            max_fetch_gap: 2,
            max_catch_up: 20,
            recent_events: 3,
            ..ReplicaConfig::default()
        }
    }

    /// A replica open on connection 1, bootstrapped at `base`.
    fn live(a: &Authority, base: u64) -> Replica {
        let mut r = Replica::new(config());
        assert_eq!(r.start(), [FetchCheckpoint]);
        let (store, hash) = checkpoint(a, base);
        let actions = r.on_checkpoint(store, hash, 0);
        assert_eq!(
            actions,
            [Subscribe {
                connection: 1,
                after: base
            }]
        );
        assert!(r.on_hello(1, 3, a.store().last_sequence(), 0).is_empty());
        r
    }

    fn stream(r: &mut Replica, e: CommittedEvent) -> (EventOutcome, Vec<ReplicaAction>) {
        r.on_stream_event(1, e, 10)
    }

    #[test]
    fn bootstraps_at_n_then_applies_the_rest_and_becomes_current() {
        let a = authority(5);
        let head = a.store().last_sequence();
        let base = head - 5;
        let mut r = live(&a, base);
        let status = r.status(10);
        assert_eq!(status.link, LinkState::Open);
        assert_eq!(
            (status.sequence, status.head, status.behind),
            (Some(base), head, 5)
        );
        assert!(!status.current, "never current while behind the head");
        for n in base + 1..=head {
            let (outcome, actions) = stream(&mut r, event(&a, n));
            assert!(matches!(outcome, EventOutcome::Applied(c) if c.clock));
            assert!(actions.is_empty());
        }
        assert_eq!(r.store(), Some(a.store()));
        let status = r.status(110);
        assert!(status.current);
        assert_eq!(status.age_ms, Some(100));
        assert_eq!(status.counters.applied, 5);
    }

    #[test]
    fn events_before_the_checkpoint_are_bounded_then_trimmed_and_applied() {
        let a = authority(6);
        let head = a.store().last_sequence();
        let mut r = Replica::new(config());
        r.start();
        assert_eq!(r.status(0).sequence, None);
        let early: Vec<_> = (head - 4..=head).map(|n| event(&a, n)).collect();
        let (outcomes, actions) = r.on_events(early, head, 0);
        // Four fit; the fifth is dropped, and the request already pending
        // stands.
        assert_eq!(outcomes[..4], [const { EventOutcome::Buffered }; 4]);
        assert_eq!(outcomes[4], EventOutcome::Discarded);
        assert!(actions.is_empty());
        assert!(!r.status(0).gap, "no gap before a checkpoint exists");
        // A checkpoint at head - 3 drops the buffered head - 4 and head - 3,
        // applies head - 2 and head - 1, and fetches the dropped head.
        let (store, hash) = checkpoint(&a, head - 3);
        let actions = r.on_checkpoint(store, hash, 5);
        assert_eq!(
            actions,
            [Subscribe {
                connection: 1,
                after: head - 3
            }]
        );
        assert_eq!(r.store().unwrap().last_sequence(), head - 1);
        assert_eq!(r.status(5).counters.applied, 2);
    }

    #[test]
    fn a_gap_is_fetched_and_never_reads_as_current() {
        let a = authority(8);
        let head = a.store().last_sequence();
        let base = head - 8;
        let mut r = live(&a, base);
        stream(&mut r, event(&a, base + 1));
        let (outcome, actions) = stream(&mut r, event(&a, base + 3));
        assert_eq!(outcome, EventOutcome::Buffered);
        assert_eq!(
            actions,
            [FetchEvents {
                after: base + 1,
                limit: 1
            }]
        );
        let (outcome, actions) = stream(&mut r, event(&a, base + 4));
        assert_eq!((outcome, actions), (EventOutcome::Buffered, vec![]));
        let status = r.status(10);
        assert!(status.gap && !status.current);
        assert_eq!(status.counters.gaps, 1);
        // The fetched page fills the gap and drains the buffer.
        let (outcomes, actions) = r.on_events(vec![event(&a, base + 2)], head, 20);
        assert!(matches!(&outcomes[..], [EventOutcome::Applied(_)]));
        assert!(actions.is_empty());
        assert_eq!(r.store().unwrap().last_sequence(), base + 4);
        assert!(!r.status(20).gap);
        // A gap wider than the fetch bound resnapshots instead.
        let (outcome, actions) = stream(&mut r, event(&a, base + 8));
        assert_eq!(outcome, EventOutcome::Buffered);
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        let status = r.status(20);
        assert!(status.resyncing && !status.current);
        assert_eq!(status.fault, Some(ReplicaFault::TooFarBehind { events: 3 }));
        assert_eq!(status.sequence, Some(base + 4), "still readable");
        // The newer checkpoint replaces it.
        let (store, hash) = checkpoint(&a, head);
        let actions = r.on_checkpoint(store, hash, 30);
        assert_eq!(
            actions,
            [Subscribe {
                connection: 2,
                after: head
            }]
        );
        assert!(r.on_hello(2, 3, head, 30).is_empty());
        assert!(r.status(30).current);
    }

    #[test]
    fn a_page_that_leaves_a_gap_asks_for_the_rest() {
        let a = authority(8);
        let base = a.store().last_sequence() - 8;
        let mut r = live(&a, base);
        stream(&mut r, event(&a, base + 3));
        let (_, actions) = r.on_events(vec![event(&a, base + 1)], base + 3, 10);
        assert_eq!(
            actions,
            [FetchEvents {
                after: base + 1,
                limit: 1
            }]
        );
    }

    #[test]
    fn matching_repeats_are_ignored_and_conflicting_ones_resnapshot() {
        let a = authority(8);
        let head = a.store().last_sequence();
        let base = head - 8;
        let mut r = live(&a, base);
        for n in base + 1..=base + 4 {
            stream(&mut r, event(&a, n));
        }
        // Retained (the last three): compared.
        let (outcome, actions) = stream(&mut r, event(&a, base + 4));
        assert_eq!((outcome, actions), (EventOutcome::Duplicate, vec![]));
        // Older than the retained window and the checkpoint: ignored.
        let (outcome, _) = stream(&mut r, event(&a, base + 1));
        assert_eq!(outcome, EventOutcome::Ignored);
        // Buffered repeats are compared too.
        stream(&mut r, event(&a, base + 6));
        let (outcome, _) = stream(&mut r, event(&a, base + 6));
        assert_eq!(outcome, EventOutcome::Duplicate);
        assert_eq!(r.status(10).counters.duplicates, 2);
        let (outcome, actions) = stream(&mut r, forged(&a, base + 6));
        assert_eq!(outcome, EventOutcome::Discarded);
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        assert_eq!(
            r.status(10).fault,
            Some(ReplicaFault::Conflict { sequence: base + 6 })
        );
        // A conflict with an applied event.
        let mut r = live(&a, base);
        stream(&mut r, event(&a, base + 1));
        let (outcome, actions) = stream(&mut r, forged(&a, base + 1));
        assert_eq!(outcome, EventOutcome::Discarded);
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        let status = r.status(10);
        assert_eq!(status.counters.conflicts, 1);
        assert!(!status.current);
    }

    #[test]
    fn an_event_the_reducer_refuses_resnapshots() {
        let a = authority(2);
        let base = a.store().last_sequence() - 2;
        let mut r = live(&a, base);
        let mut wrong = event(&a, base + 1);
        wrong.epoch = 9;
        let (outcome, actions) = stream(&mut r, wrong.clone());
        assert_eq!(outcome, EventOutcome::Discarded);
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        assert!(matches!(
            r.status(0).fault,
            Some(ReplicaFault::Rejected(ApplyError::EpochMismatch { .. }))
        ));
        // A refused event found in the buffer after a checkpoint discards
        // that checkpoint and asks for another without subscribing.
        let mut r = Replica::new(config());
        r.start();
        r.on_events(vec![wrong.clone()], base + 1, 0);
        let (store, hash) = checkpoint(&a, base);
        assert_eq!(
            r.on_checkpoint(store, hash, 0),
            [Disconnect, FetchCheckpoint]
        );
        assert_eq!(r.store(), None);
        // The same through a gap fill while live.
        let mut r = live(&a, base);
        stream(&mut r, event(&a, base + 2));
        let (_, actions) = r.on_events(vec![wrong], base + 2, 0);
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        let mut r = live(&a, base);
        let mut bad_next = event(&a, base + 2);
        bad_next.epoch = 9;
        stream(&mut r, bad_next);
        let (outcomes, actions) = r.on_events(vec![event(&a, base + 1)], base + 2, 0);
        assert!(matches!(&outcomes[..], [EventOutcome::Applied(_)]));
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        assert_eq!(r.store(), None);
    }

    #[test]
    fn a_slow_client_takes_a_newer_checkpoint_instead_of_a_backlog() {
        let a = authority(30);
        let head = a.store().last_sequence();
        // Too far behind when the stream opens.
        let mut r = Replica::new(config());
        r.start();
        let (store, hash) = checkpoint(&a, head - 25);
        r.on_checkpoint(store, hash, 0);
        assert_eq!(r.on_hello(1, 3, head, 0), [Disconnect, FetchCheckpoint]);
        assert_eq!(
            r.status(0).fault,
            Some(ReplicaFault::TooFarBehind { events: 25 })
        );
        // Told by the authority that it fell behind its queue.
        let mut r = live(&a, head - 10);
        assert!(r.on_resnapshot_required(7).is_empty(), "another stream");
        assert_eq!(r.on_resnapshot_required(1), [Disconnect, FetchCheckpoint]);
        assert_eq!(r.status(0).fault, Some(ReplicaFault::FellBehind));
        assert!(r.on_resnapshot_required(1).is_empty(), "already resyncing");
        // The close that follows is expected, not a failure.
        assert!(r.disconnected(1, false, 0).is_empty());
        let (store, hash) = checkpoint(&a, head);
        let actions = r.on_checkpoint(store, hash, 0);
        assert_eq!(
            actions,
            [Subscribe {
                connection: 2,
                after: head
            }]
        );
        // Too many events held across a gap.
        let mut r = live(&a, head - 10);
        let mut actions = Vec::new();
        for n in head - 8..=head - 4 {
            actions = stream(&mut r, event(&a, n)).1;
        }
        assert_eq!(actions, [Disconnect, FetchCheckpoint]);
        assert_eq!(
            r.status(0).fault,
            Some(ReplicaFault::TooFarBehind { events: 5 })
        );
        assert_eq!(r.status(0).counters.resnapshots, 2);
    }

    #[test]
    fn a_dropped_stream_reconnects_with_backoff_from_the_last_sequence() {
        let a = authority(6);
        let head = a.store().last_sequence();
        let base = head - 6;
        let mut r = live(&a, base);
        stream(&mut r, event(&a, base + 1));
        assert!(r.disconnected(5, false, 100).is_empty(), "another stream");
        assert_eq!(r.disconnected(1, false, 100), [Disconnect]);
        let status = r.status(400);
        assert_eq!(status.link, LinkState::Waiting { retry_at_ms: 600 });
        assert!(!status.current);
        assert_eq!(status.age_ms, Some(390), "since the last event");
        assert!(r.disconnected(1, false, 100).is_empty(), "already waiting");
        assert!(r.on_resnapshot_required(1).is_empty(), "no stream");
        // Frames from the closed stream are ignored.
        let (outcome, _) = r.on_stream_event(1, event(&a, base + 2), 150);
        assert_eq!(outcome, EventOutcome::Ignored);
        assert!(r.poll(599).is_empty());
        assert_eq!(
            r.poll(600),
            [Subscribe {
                connection: 2,
                after: base + 1
            }]
        );
        assert!(r.poll(601).is_empty(), "not waiting");
        let (outcome, _) = r.on_stream_event(1, event(&a, base + 2), 605);
        assert_eq!(outcome, EventOutcome::Ignored, "the old stream");
        // Before the hello, events on the new stream are not yet accepted.
        let (outcome, _) = r.on_stream_event(2, event(&a, base + 2), 610);
        assert_eq!(outcome, EventOutcome::Ignored);
        // Failing again doubles the delay, up to the maximum.
        assert_eq!(r.disconnected(2, true, 700), [Disconnect]);
        assert_eq!(r.status(700).fault, Some(ReplicaFault::Malformed));
        assert_eq!(
            r.status(700).link,
            LinkState::Waiting { retry_at_ms: 1_700 }
        );
        for _ in 0..20 {
            let now = match r.status(0).link {
                LinkState::Waiting { retry_at_ms } => retry_at_ms,
                other => panic!("{other:?}"),
            };
            let Subscribe { connection, .. } = r.poll(now)[0] else {
                panic!("expected a subscription");
            };
            r.disconnected(connection, false, now);
        }
        let LinkState::Waiting { retry_at_ms } = r.status(0).link else {
            panic!("waiting");
        };
        let now = retry_at_ms;
        let Subscribe { connection, after } = r.poll(now)[0] else {
            panic!("expected a subscription");
        };
        assert_eq!(after, base + 1);
        assert_eq!(r.status(now).counters.disconnects, 22);
        r.disconnected(connection, false, now);
        assert_eq!(
            r.status(0).link,
            LinkState::Waiting {
                retry_at_ms: now + 30_000
            }
        );
        // A successful hello resets the backoff and resumes the stream.
        let now = now + 30_000;
        let Subscribe { connection, .. } = r.poll(now)[0] else {
            panic!("expected a subscription");
        };
        assert!(r.on_hello(connection, 3, head, now).is_empty());
        assert!(
            r.on_hello(connection, 3, head, now).is_empty(),
            "repeated hello"
        );
        assert!(
            r.on_hello(connection + 1, 3, head, now).is_empty(),
            "other stream"
        );
        for n in base + 2..=head {
            r.on_stream_event(connection, event(&a, n), now);
        }
        assert!(r.status(now).current);
        assert_eq!(r.store(), Some(a.store()));
        r.disconnected(connection, false, now);
        assert_eq!(
            r.status(0).link,
            LinkState::Waiting {
                retry_at_ms: now + 500
            }
        );
    }

    #[test]
    fn an_epoch_change_resnapshots() {
        let a = authority(1);
        let head = a.store().last_sequence();
        let mut r = Replica::new(config());
        r.start();
        let (store, hash) = checkpoint(&a, head);
        r.on_checkpoint(store, hash, 0);
        assert_eq!(r.on_hello(1, 4, head, 0), [Disconnect, FetchCheckpoint]);
        assert_eq!(
            r.status(0).fault,
            Some(ReplicaFault::EpochChanged { found: 4 })
        );
    }

    #[test]
    fn failed_requests_retry_after_a_backoff() {
        let a = authority(3);
        let head = a.store().last_sequence();
        let mut r = Replica::new(config());
        r.start();
        let (store, _) = checkpoint(&a, head);
        assert!(r.on_checkpoint(store, 1, 0).is_empty());
        let status = r.status(0);
        assert_eq!(status.fault, Some(ReplicaFault::CheckpointHash));
        assert_eq!(status.link, LinkState::Waiting { retry_at_ms: 500 });
        assert_eq!(r.poll(500), [FetchCheckpoint]);
        assert!(r.checkpoint_failed(false, 600).is_empty());
        assert_eq!(r.poll(1_600), [FetchCheckpoint]);
        // A failed page closes the stream and resubscribes later.
        let mut r = live(&a, head - 3);
        stream(&mut r, event(&a, head - 1));
        assert_eq!(r.events_failed(true, 50), [Disconnect]);
        assert_eq!(
            r.poll(550),
            [Subscribe {
                connection: 2,
                after: head - 3
            }]
        );
    }

    #[test]
    fn faults_explain_themselves() {
        let cases = [
            (ReplicaFault::Conflict { sequence: 4 }, "sequence 4"),
            (
                ReplicaFault::Rejected(ApplyError::ProvenanceMismatch),
                "refused",
            ),
            (ReplicaFault::EpochChanged { found: 2 }, "epoch 2"),
            (ReplicaFault::FellBehind, "slow"),
            (ReplicaFault::TooFarBehind { events: 9 }, "9 events"),
            (ReplicaFault::CheckpointHash, "hash"),
            (ReplicaFault::Malformed, "decoded"),
        ];
        for (fault, text) in cases {
            assert!(fault.to_string().contains(text), "{fault}");
        }
    }
}
