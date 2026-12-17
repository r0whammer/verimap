//! Following a gateway as a replica: the checkpoint wire format and a
//! JSON-level driver for the shared [`Replica`] (docs/gateway.md).
//!
//! The driver only decodes and validates what the gateway sends and hands
//! domain values to the replica; bootstrap, gap, duplicate, flow-control
//! and reconnect decisions all live in `verimap_domain::Replica`, so a
//! browser worker and a native client make the same ones.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use verimap_domain::{
    Changes, CheckpointError, CommittedEvent, DomainError, EventOutcome, MAX_CHECKPOINT_BYTES,
    Replica, ReplicaAction, ReplicaConfig, SceneStore, SiteFrame,
};

use crate::U64String;
use crate::gateway::{EventsPageDto, GatewayErrorDto, StreamFrameDto, hash_hex};
use crate::journal::{CommittedEventDto, EventDecodeError, MAX_EVENT_BYTES};
use crate::site::SiteDto;

/// Largest accepted checkpoint response: the hex state plus its header.
pub const MAX_CHECKPOINT_JSON_BYTES: usize = 2 * MAX_CHECKPOINT_BYTES + 64 * 1024;
/// Largest accepted stream frame.
pub const MAX_FRAME_JSON_BYTES: usize = MAX_EVENT_BYTES + 4 * 1024;
/// Largest accepted events page. Ask for fewer events per page when
/// events carry surface chunks.
pub const MAX_PAGE_JSON_BYTES: usize = 64 * 1024 * 1024;

/// The complete reducer state at one durable sequence, including
/// tombstones, observation histories and restored deletions, so a replica
/// can continue from it with events after `sequence`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckpointDto {
    /// The site and its anchor.
    pub site: SiteDto,
    /// Scene epoch.
    pub epoch: u32,
    /// Sequence of the last event included.
    pub sequence: U64String,
    /// Scene time.
    pub tick: U64String,
    /// Canonical state hash, 16 hex digits.
    pub state_hash: String,
    /// The canonical state encoding (`SceneStore::canonical_bytes`), as
    /// lowercase hex.
    pub state: String,
}

/// Why a checkpoint response was refused.
#[derive(Debug, Clone, PartialEq)]
pub enum CheckpointDtoError {
    /// The site does not validate.
    Site(DomainError),
    /// `state` is not lowercase hex of whole bytes.
    Encoding,
    /// The state bytes were refused.
    State(CheckpointError),
    /// The epoch, sequence, tick or hash header disagrees with the state or
    /// is not in canonical form.
    Header,
}

impl core::fmt::Display for CheckpointDtoError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Site(e) => write!(f, "checkpoint site: {e}"),
            Self::Encoding => f.write_str("checkpoint state is not lowercase hex"),
            Self::State(e) => write!(f, "{e}"),
            Self::Header => f.write_str("checkpoint header disagrees with its state"),
        }
    }
}

impl std::error::Error for CheckpointDtoError {}

impl CheckpointDto {
    /// The checkpoint of `store`.
    pub fn new(store: &SceneStore) -> Self {
        let bytes = store.canonical_bytes();
        let mut state = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            // Both nibbles are below 16, so `from_digit` always succeeds.
            state.extend(
                [b >> 4, b & 0x0f].map(|n| char::from_digit(u32::from(n), 16).unwrap_or('0')),
            );
        }
        Self {
            site: SiteDto::from(store.site()),
            epoch: store.epoch(),
            sequence: store.last_sequence().into(),
            tick: store.tick().into(),
            state_hash: hash_hex(store.state_hash()),
            state,
        }
    }

    /// Validates the checkpoint and returns its state with the advertised
    /// hash. The replica compares the hash with the state's own.
    pub fn to_store(&self) -> Result<(SceneStore, u64), CheckpointDtoError> {
        let site = SiteFrame::try_from(&self.site).map_err(CheckpointDtoError::Site)?;
        let bytes = from_hex(&self.state).ok_or(CheckpointDtoError::Encoding)?;
        let store =
            SceneStore::from_canonical_bytes(site, &bytes).map_err(CheckpointDtoError::State)?;
        let header = (store.epoch(), store.last_sequence(), store.tick());
        if header != (self.epoch, self.sequence.0, self.tick.0) {
            return Err(CheckpointDtoError::Header);
        }
        let hash = u64::from_str_radix(&self.state_hash, 16)
            .ok()
            .filter(|h| hash_hex(*h) == self.state_hash)
            .ok_or(CheckpointDtoError::Header)?;
        Ok((store, hash))
    }
}

fn nibble(c: u8) -> Option<u8> {
    match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    }
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    let (pairs, odd) = s.as_bytes().as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[hi, lo]| Some((nibble(*hi)? << 4) | nibble(*lo)?))
        .collect()
}

/// Why a gateway message could not be used.
#[derive(Debug)]
pub enum MessageError {
    /// Longer than the bound for its kind.
    TooLarge,
    /// Not the expected JSON shape.
    Json(serde_json::Error),
    /// An event that does not validate.
    Event(EventDecodeError),
    /// A checkpoint that does not validate.
    Checkpoint(CheckpointDtoError),
}

impl core::fmt::Display for MessageError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooLarge => f.write_str("the message is larger than the limit"),
            Self::Json(e) => write!(f, "{e}"),
            Self::Event(e) => write!(f, "{e}"),
            Self::Checkpoint(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for MessageError {}

fn parse<T: serde::de::DeserializeOwned>(json: &str, max: usize) -> Result<T, MessageError> {
    if json.len() > max {
        return Err(MessageError::TooLarge);
    }
    serde_json::from_str(json).map_err(MessageError::Json)
}

fn event(dto: &CommittedEventDto) -> Result<CommittedEvent, MessageError> {
    dto.to_domain().map_err(MessageError::Event)
}

/// A replica fed with the gateway's JSON. The host performs the returned
/// [`ReplicaAction`]s: `FetchCheckpoint` is `GET /v1/checkpoint`,
/// `Subscribe` opens `GET /v1/stream?after=N`, `FetchEvents` is
/// `GET /v1/events?after=N&limit=M`, and `Disconnect` closes the stream.
#[derive(Debug, Clone)]
pub struct ReplicaClient {
    replica: Replica,
    last_error: Option<String>,
    max_catch_up: u64,
    changes: Changes,
    replaced: bool,
}

/// What a view of the replicated state must redraw since it last asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewChange {
    /// Nothing changed.
    None,
    /// These objects changed.
    Delta(Changes),
    /// A checkpoint replaced the state: redraw all of it.
    Replace,
}

impl ReplicaClient {
    /// A client with no state yet.
    pub fn new(config: ReplicaConfig) -> Self {
        Self {
            replica: Replica::new(config),
            last_error: None,
            max_catch_up: config.max_catch_up,
            changes: Changes::default(),
            replaced: false,
        }
    }

    /// What changed in the replicated state since the last call. A decoded
    /// checkpoint counts as a replacement even if the replica refused it:
    /// redrawing an unchanged state is harmless.
    pub fn take_view_change(&mut self) -> ViewChange {
        let changes = std::mem::take(&mut self.changes);
        if std::mem::take(&mut self.replaced) {
            ViewChange::Replace
        } else if changes.is_empty() {
            ViewChange::None
        } else {
            ViewChange::Delta(changes)
        }
    }

    fn record(&mut self, outcome: EventOutcome) {
        if let EventOutcome::Applied(changes) = outcome {
            self.changes.merge(changes);
        }
    }

    /// The shared replica, for its state and status.
    pub fn replica(&self) -> &Replica {
        &self.replica
    }

    /// The shared replica, to report transport failures and to poll.
    pub fn replica_mut(&mut self) -> &mut Replica {
        &mut self.replica
    }

    /// Why the most recent message was refused, for diagnostics.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// A `GET /v1/checkpoint` response body.
    pub fn on_checkpoint_json(&mut self, json: &str, now_ms: u64) -> Vec<ReplicaAction> {
        let decoded = parse::<CheckpointDto>(json, MAX_CHECKPOINT_JSON_BYTES)
            .and_then(|dto| dto.to_store().map_err(MessageError::Checkpoint));
        match self.note(decoded) {
            Some((store, hash)) => {
                self.replaced = true;
                self.replica.on_checkpoint(store, hash, now_ms)
            }
            None => self.replica.checkpoint_failed(true, now_ms),
        }
    }

    /// A `GET /v1/events` response body.
    pub fn on_events_json(&mut self, json: &str, now_ms: u64) -> Vec<ReplicaAction> {
        let decoded = parse::<EventsPageDto>(json, MAX_PAGE_JSON_BYTES).and_then(|page| {
            let events = page.events.iter().map(event).collect::<Result<_, _>>()?;
            Ok((events, page.head.0))
        });
        match self.note(decoded) {
            Some((events, head)) => {
                let (outcomes, actions) = self.replica.on_events(events, head, now_ms);
                outcomes.into_iter().for_each(|o| self.record(o));
                actions
            }
            None => self.replica.events_failed(true, now_ms),
        }
    }

    /// One text frame from stream `connection`.
    pub fn on_frame_json(
        &mut self,
        connection: u64,
        json: &str,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        let decoded = parse::<StreamFrameDto>(json, MAX_FRAME_JSON_BYTES).and_then(|frame| {
            Ok(match frame {
                StreamFrameDto::Hello { epoch, head, .. } => Frame::Hello(epoch, head.0),
                StreamFrameDto::Event { event: e } => Frame::Event(event(&e)?),
                StreamFrameDto::ResnapshotRequired { .. } => Frame::Resnapshot,
            })
        });
        match self.note(decoded) {
            Some(Frame::Hello(epoch, head)) => {
                self.replica.on_hello(connection, epoch, head, now_ms)
            }
            Some(Frame::Event(e)) => {
                let (outcome, actions) = self.replica.on_stream_event(connection, e, now_ms);
                self.record(outcome);
                actions
            }
            Some(Frame::Resnapshot) => self.replica.on_resnapshot_required(connection),
            None => self.replica.disconnected(connection, true, now_ms),
        }
    }

    /// The gateway refused to open stream `connection` with this error
    /// body. A backlog too long to stream, or a sequence the gateway does not
    /// have, takes a newer checkpoint; anything else retries later.
    pub fn on_stream_refused(
        &mut self,
        connection: u64,
        error_json: &str,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        let code = parse::<GatewayErrorDto>(error_json, MAX_FRAME_JSON_BYTES)
            .map(|e| e.code)
            .unwrap_or_default();
        match code.as_str() {
            "backlog_too_large" | "ahead_of_head" => {
                self.replica.on_resnapshot_required(connection)
            }
            _ => self.replica.disconnected(connection, false, now_ms),
        }
    }

    /// A browser cannot read why a WebSocket upgrade was refused. After
    /// stream `connection` closed without opening, the host asks
    /// `GET /v1/events?after=N&limit=1` with the same `after` and reports
    /// the HTTP `status` (0 when the request itself failed) and body here.
    /// A 409 carries the stream's refusal code (`ahead_of_head`). A page
    /// whose head is further ahead than a stream may catch up stands for
    /// `backlog_too_large`. Both take a newer checkpoint; anything else
    /// retries later.
    pub fn on_stream_probe(
        &mut self,
        connection: u64,
        status: u16,
        body: &str,
        now_ms: u64,
    ) -> Vec<ReplicaAction> {
        if status == 409 {
            return self.on_stream_refused(connection, body, now_ms);
        }
        let last = self.replica.store().map_or(0, SceneStore::last_sequence);
        let far = (status == 200)
            && parse::<EventsPageDto>(body, MAX_PAGE_JSON_BYTES)
                .is_ok_and(|page| page.head.0.saturating_sub(last) > self.max_catch_up);
        if far {
            self.replica.on_resnapshot_required(connection)
        } else {
            self.replica.disconnected(connection, false, now_ms)
        }
    }

    fn note<T>(&mut self, decoded: Result<T, MessageError>) -> Option<T> {
        decoded
            .map_err(|e| self.last_error = Some(e.to_string()))
            .ok()
    }
}

enum Frame {
    Hello(u32, u64),
    Event(CommittedEvent),
    Resnapshot,
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_domain::{
        Authority, Command, GeodeticAnchor, LinkState, Placement, ReplicaFault, SceneBounds,
        ScenePoint, SiteId,
    };

    use ReplicaAction::{Disconnect, FetchCheckpoint, FetchEvents, Subscribe};

    fn site() -> SiteFrame {
        SiteFrame::new(
            SiteId::new("s").unwrap(),
            "Site",
            GeodeticAnchor::new(1.0, 2.0, 0.0).unwrap(),
            SceneBounds::new((-100_000, 100_000), (-100_000, 100_000), (-20_000, 80_000)).unwrap(),
        )
        .unwrap()
    }

    fn authority(markers: i64) -> Authority {
        let mut a = Authority::new(site(), 1, 1_000);
        for x in 0..markers {
            a.submit(Command::AddMarker {
                label: format!("M{x}"),
                position: ScenePoint::new(x * 1_000, 0, 0).unwrap(),
                placement: Placement::GroundPlane,
            })
            .unwrap();
        }
        a
    }

    fn checkpoint_json(store: &SceneStore) -> String {
        serde_json::to_string(&CheckpointDto::new(store)).unwrap()
    }

    fn frame(a: &Authority, sequence: u64) -> String {
        let event = CommittedEventDto::from(&a.journal()[usize::try_from(sequence - 1).unwrap()]);
        serde_json::to_string(&StreamFrameDto::Event { event }).unwrap()
    }

    fn hello(head: u64) -> String {
        serde_json::to_string(&StreamFrameDto::Hello {
            epoch: 1,
            after: 0.into(),
            head: head.into(),
        })
        .unwrap()
    }

    #[test]
    fn a_checkpoint_round_trips_through_json() {
        let a = authority(3);
        let json = checkpoint_json(a.store());
        let dto: CheckpointDto = serde_json::from_str(&json).unwrap();
        assert_eq!(dto.sequence.0, 3);
        let (store, hash) = dto.to_store().unwrap();
        assert_eq!(&store, a.store());
        assert_eq!(hash, a.store().state_hash());
    }

    #[test]
    fn invalid_checkpoints_are_refused() {
        let good = CheckpointDto::new(authority(2).store());
        let refuse = |edit: &dyn Fn(&mut CheckpointDto)| {
            let mut dto = good.clone();
            edit(&mut dto);
            dto.to_store().unwrap_err()
        };
        let site = refuse(&|d| d.site.site_id = "Not A Slug".into());
        assert!(matches!(site, CheckpointDtoError::Site(_)));
        assert!(site.to_string().starts_with("checkpoint site"));
        for state in ["0", "zz", "0G", "0A", "a\u{e9}"] {
            let e = refuse(&|d| d.state = state.into());
            assert_eq!(e, CheckpointDtoError::Encoding, "{state}");
            assert!(e.to_string().contains("hex"));
        }
        let e = refuse(&|d| d.state.truncate(d.state.len() - 2));
        assert!(matches!(e, CheckpointDtoError::State(_)));
        assert!(e.to_string().contains("truncated"));
        let e = refuse(&|d| d.epoch = 2);
        assert_eq!(e, CheckpointDtoError::Header);
        assert!(e.to_string().contains("header"));
        refuse(&|d| d.sequence = 9.into());
        refuse(&|d| d.tick = 9.into());
        refuse(&|d| d.state_hash = d.state_hash.to_uppercase());
        refuse(&|d| d.state_hash = "1".into());
        refuse(&|d| d.state_hash = "not hex".into());
        // A wrong but well-formed hash passes here; the replica refuses it.
        let mut dto = good.clone();
        dto.state_hash = hash_hex(1);
        assert_eq!(dto.to_store().unwrap().1, 1);
    }

    #[test]
    fn the_client_bootstraps_streams_and_fills_gaps_from_json() {
        let a = authority(6);
        let mut c = ReplicaClient::new(ReplicaConfig::default());
        assert_eq!(c.replica_mut().start(), [FetchCheckpoint]);
        let checkpoint = a.replay_to(2).unwrap();
        assert_eq!(
            c.on_checkpoint_json(&checkpoint_json(&checkpoint), 0),
            [Subscribe {
                connection: 1,
                after: 2
            }]
        );
        assert!(c.on_frame_json(1, &hello(6), 0).is_empty());
        assert!(c.on_frame_json(1, &frame(&a, 3), 0).is_empty());
        assert_eq!(
            c.on_frame_json(1, &frame(&a, 5), 0),
            [FetchEvents { after: 3, limit: 1 }]
        );
        let page = EventsPageDto {
            events: vec![CommittedEventDto::from(&a.journal()[3])],
            head: 6.into(),
        };
        assert!(
            c.on_events_json(&serde_json::to_string(&page).unwrap(), 1)
                .is_empty()
        );
        assert!(c.on_frame_json(1, &frame(&a, 6), 2).is_empty());
        assert!(c.replica().status(2).current);
        assert_eq!(c.replica().store(), Some(a.store()));
        assert_eq!(c.last_error(), None);
        // The authority's resnapshot notice.
        let notice = serde_json::to_string(&StreamFrameDto::ResnapshotRequired {
            reason: "slow".into(),
        })
        .unwrap();
        assert_eq!(
            c.on_frame_json(1, &notice, 3),
            [Disconnect, FetchCheckpoint]
        );
        assert_eq!(c.replica().status(3).fault, Some(ReplicaFault::FellBehind));
    }

    #[test]
    fn undecodable_messages_are_reported_and_retried() {
        let a = authority(2);
        let mut c = ReplicaClient::new(ReplicaConfig::default());
        c.replica_mut().start();
        assert!(c.on_checkpoint_json("{}", 0).is_empty());
        assert!(c.last_error().unwrap().contains("missing field"));
        assert_eq!(
            c.replica().status(0).link,
            LinkState::Waiting { retry_at_ms: 500 }
        );
        let mut bad = CheckpointDto::new(a.store());
        bad.epoch = 5;
        c.on_checkpoint_json(&serde_json::to_string(&bad).unwrap(), 0);
        assert!(c.last_error().unwrap().contains("header"));
        let huge = " ".repeat(MAX_CHECKPOINT_JSON_BYTES + 1);
        c.on_checkpoint_json(&huge, 0);
        assert!(c.last_error().unwrap().contains("larger"));
        assert_eq!(c.replica_mut().poll(10_000), [FetchCheckpoint]);
        let base = a.replay_to(0).unwrap();
        c.on_checkpoint_json(&checkpoint_json(&base), 10_000);
        c.on_frame_json(1, &hello(2), 10_000);
        // A frame that does not decode drops the stream.
        assert_eq!(c.on_frame_json(1, "[", 10_000), [Disconnect]);
        assert_eq!(c.replica().status(0).fault, Some(ReplicaFault::Malformed));
        let mut c = ReplicaClient::new(ReplicaConfig::default());
        c.replica_mut().start();
        c.on_checkpoint_json(&checkpoint_json(&base), 0);
        c.on_frame_json(1, &hello(2), 0);
        let mut event = CommittedEventDto::from(&a.journal()[0]);
        event.schema = 99;
        let page = serde_json::to_string(&EventsPageDto {
            events: vec![event],
            head: 2.into(),
        })
        .unwrap();
        assert_eq!(c.on_events_json(&page, 0), [Disconnect]);
        assert!(c.last_error().unwrap().contains("99"));
    }

    #[test]
    fn a_refused_stream_resnapshots_or_retries() {
        let a = authority(1);
        let base = a.replay_to(0).unwrap();
        let open = |c: &mut ReplicaClient| {
            c.replica_mut().start();
            c.on_checkpoint_json(&checkpoint_json(&base), 0);
        };
        let error = |code: &str| {
            serde_json::to_string(&GatewayErrorDto {
                code: code.into(),
                message: String::new(),
            })
            .unwrap()
        };
        for code in ["backlog_too_large", "ahead_of_head"] {
            let mut c = ReplicaClient::new(ReplicaConfig::default());
            open(&mut c);
            assert_eq!(
                c.on_stream_refused(1, &error(code), 0),
                [Disconnect, FetchCheckpoint]
            );
        }
        for body in [error("too_many_clients"), "<html>".to_owned()] {
            let mut c = ReplicaClient::new(ReplicaConfig::default());
            open(&mut c);
            assert_eq!(c.on_stream_refused(1, &body, 0), [Disconnect]);
            assert_eq!(
                c.replica().status(0).link,
                LinkState::Waiting { retry_at_ms: 500 }
            );
        }
    }

    #[test]
    fn view_changes_report_applied_events_and_checkpoints() {
        let a = authority(4);
        let mut c = ReplicaClient::new(ReplicaConfig::default());
        assert_eq!(c.take_view_change(), ViewChange::None);
        c.replica_mut().start();
        c.on_checkpoint_json(&checkpoint_json(&a.replay_to(1).unwrap()), 0);
        assert_eq!(c.take_view_change(), ViewChange::Replace);
        c.on_frame_json(1, &hello(4), 0);
        c.on_frame_json(1, &frame(&a, 2), 0);
        let ViewChange::Delta(changes) = c.take_view_change() else {
            panic!("expected a delta");
        };
        assert_eq!(changes.annotations.len(), 1);
        // A buffered event changes nothing until the gap is filled.
        c.on_frame_json(1, &frame(&a, 4), 0);
        assert_eq!(c.take_view_change(), ViewChange::None);
        let page = EventsPageDto {
            events: vec![CommittedEventDto::from(&a.journal()[2])],
            head: 4.into(),
        };
        c.on_events_json(&serde_json::to_string(&page).unwrap(), 0);
        let ViewChange::Delta(changes) = c.take_view_change() else {
            panic!("expected a delta");
        };
        assert_eq!(changes.annotations.len(), 2);
        assert_eq!(c.replica().store(), Some(a.store()));
    }

    #[test]
    fn a_stream_that_never_opened_is_probed_over_http() {
        let a = authority(1);
        let base = a.replay_to(0).unwrap();
        let open = || {
            let mut c = ReplicaClient::new(ReplicaConfig {
                max_catch_up: 5,
                ..ReplicaConfig::default()
            });
            c.replica_mut().start();
            c.on_checkpoint_json(&checkpoint_json(&base), 0);
            c
        };
        let page = |head: u64| {
            serde_json::to_string(&EventsPageDto {
                events: Vec::new(),
                head: head.into(),
            })
            .unwrap()
        };
        let ahead = serde_json::to_string(&GatewayErrorDto {
            code: "ahead_of_head".into(),
            message: String::new(),
        })
        .unwrap();
        assert_eq!(
            open().on_stream_probe(1, 409, &ahead, 0),
            [Disconnect, FetchCheckpoint]
        );
        assert_eq!(
            open().on_stream_probe(1, 200, &page(6), 0),
            [Disconnect, FetchCheckpoint]
        );
        for (status, body) in [
            (200, page(5)),
            (200, "[".into()),
            (503, page(9)),
            (0, "".into()),
        ] {
            let mut c = open();
            assert_eq!(
                c.on_stream_probe(1, status, &body, 7),
                [Disconnect],
                "{status}"
            );
            assert_eq!(
                c.replica().status(7).link,
                LinkState::Waiting { retry_at_ms: 507 }
            );
        }
        // Before any checkpoint the head is compared with zero.
        let mut c = ReplicaClient::new(ReplicaConfig::default());
        c.replica_mut().start();
        assert!(c.on_stream_probe(1, 200, &page(1), 0).is_empty());
    }
}
