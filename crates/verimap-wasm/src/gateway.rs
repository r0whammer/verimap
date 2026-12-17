//! Following a gateway from the browser worker (CLAUDE.md §4 connected
//! mode, docs/gateway.md).
//!
//! [`Connected`] wraps the shared replica client. The worker only moves
//! bytes: it performs the [`GatewayActionDto`]s returned here with `fetch`
//! and a WebSocket and reports what arrives. Bootstrap, gaps, duplicates,
//! flow control, reconnects, edit validation and pending-edit bookkeeping
//! are all decided here or in the crates below.
//!
//! The gateway is the only writer. Edits are sent to it and stay pending
//! until the replica shows the event that the gateway committed for them.
//! Nothing is applied locally ahead of the gateway, and while the stream is
//! down edits are refused instead of queued: a disconnected viewer keeps
//! the cached scene for inspection but never becomes a second writer.

use verimap_domain::{
    Command, DomainError, LinkState, ReplicaAction, ReplicaConfig, ReplicaStatus, ScenePoint,
    SceneStore, SiteFrame,
};
use verimap_protocol::U64String;
use verimap_protocol::bridge::{
    ErrorCode, GatewayActionDto, GatewayCountersDto, GatewayLinkDto, GatewayStateDto,
    GatewayStatusDto, PendingEditDto, PendingStateDto, PlacedPointDto, PointMDto, RequestError,
    UiRequest,
};
use verimap_protocol::gateway::{
    CommandAckDto, GatewayErrorDto, OperatorCommandDto, RevisionRefDto,
};
use verimap_protocol::replica::{MAX_FRAME_JSON_BYTES, ReplicaClient, ViewChange};
use verimap_protocol::scene::{PlacementDto, PointMmDto};

/// Most edits kept in the pending list, refused and unconfirmed included.
pub const MAX_PENDING: usize = 16;

/// Largest gateway error body read, in bytes.
const MAX_ERROR_BYTES: usize = 4 * 1024;

/// A transport report from the worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayInput<'a> {
    /// `GET /v1/checkpoint` answered with this status (0: no answer).
    Checkpoint(u16, &'a str),
    /// `GET /v1/events` answered with this status (0: no answer).
    Events(u16, &'a str),
    /// A text frame from a stream.
    Frame(u64, &'a str),
    /// A stream ended; `true` if it had opened.
    Closed(u64, bool),
    /// The probe after a stream that never opened (0: no answer).
    Probe(u64, u16, &'a str),
    /// `POST /v1/commands` for a pending edit answered (0: no answer).
    Ack(u64, u16, &'a str),
}

impl<'a> GatewayInput<'a> {
    /// The worker's report: `kind` names it, `tag` is the stream or pending
    /// edit, `status` the HTTP status (for `closed`, nonzero if the stream
    /// had opened). `None` for an unknown kind.
    pub fn parse(kind: &str, tag: u64, status: u16, body: &'a str) -> Option<Self> {
        Some(match kind {
            "checkpoint" => Self::Checkpoint(status, body),
            "events" => Self::Events(status, body),
            "frame" => Self::Frame(tag, body),
            "closed" => Self::Closed(tag, status != 0),
            "probe" => Self::Probe(tag, status, body),
            "ack" => Self::Ack(tag, status, body),
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
struct Pending {
    id: u64,
    summary: String,
    state: PendingStateDto,
}

/// A replica of the gateway's scene and the edits sent to it.
#[derive(Debug, Clone)]
pub struct Connected {
    client: ReplicaClient,
    site: SiteFrame,
    token: Option<String>,
    pending: Vec<Pending>,
    next_pending: u64,
    actions: Vec<GatewayActionDto>,
    /// The newest stream and its `after`, to probe it if it never opens.
    stream: (u64, u64),
    error: Option<String>,
}

impl Connected {
    /// Starts following the gateway; the first action fetches a checkpoint.
    /// A checkpoint of any other site than `site` is never shown.
    pub fn new(site: SiteFrame, token: Option<String>) -> Self {
        let mut connected = Self {
            client: ReplicaClient::new(ReplicaConfig::default()),
            site,
            token,
            pending: Vec::new(),
            next_pending: 1,
            actions: Vec::new(),
            stream: (0, 0),
            error: None,
        };
        let actions = connected.client.replica_mut().start();
        connected.queue(actions);
        connected
    }

    /// This page's site.
    pub fn site(&self) -> &SiteFrame {
        &self.site
    }

    /// The replicated scene, once a checkpoint of this page's site is in.
    pub fn store(&self) -> Option<&SceneStore> {
        self.client
            .replica()
            .store()
            .filter(|s| *s.site() == self.site)
    }

    fn wrong_site(&self) -> bool {
        self.client.replica().store().is_some() && self.store().is_none()
    }

    /// Reports a transport event.
    pub fn input(&mut self, input: GatewayInput<'_>, now_ms: u64) {
        let actions = match input {
            GatewayInput::Checkpoint(200, body) => self.client.on_checkpoint_json(body, now_ms),
            GatewayInput::Checkpoint(status, body) => {
                self.error = Some(http_error("checkpoint", status, body));
                self.client.replica_mut().checkpoint_failed(false, now_ms)
            }
            GatewayInput::Events(200, body) => self.client.on_events_json(body, now_ms),
            GatewayInput::Events(status, body) => {
                self.error = Some(http_error("events", status, body));
                self.client.replica_mut().events_failed(false, now_ms)
            }
            GatewayInput::Frame(connection, body) => {
                self.client.on_frame_json(connection, body, now_ms)
            }
            GatewayInput::Closed(connection, true) => self
                .client
                .replica_mut()
                .disconnected(connection, false, now_ms),
            // The browser hides why an upgrade failed; ask over HTTP.
            GatewayInput::Closed(connection, false) => {
                if connection == self.stream.0 {
                    self.actions.push(GatewayActionDto::Probe {
                        connection: connection.into(),
                        after: self.stream.1.into(),
                    });
                }
                Vec::new()
            }
            GatewayInput::Probe(connection, status, body) => self
                .client
                .on_stream_probe(connection, status, body, now_ms),
            GatewayInput::Ack(id, status, body) => {
                self.ack(id, status, body);
                Vec::new()
            }
        };
        self.queue(actions);
    }

    /// Retries after a backoff once it has elapsed. Call periodically.
    pub fn tick(&mut self, now_ms: u64) {
        let actions = self.client.replica_mut().poll(now_ms);
        self.queue(actions);
    }

    /// Transport steps queued since the last call.
    pub fn take_actions(&mut self) -> Vec<GatewayActionDto> {
        std::mem::take(&mut self.actions)
    }

    /// What the view must redraw since the last call.
    pub fn take_view_change(&mut self) -> ViewChange {
        self.client.take_view_change()
    }

    fn queue(&mut self, actions: Vec<ReplicaAction>) {
        for action in actions {
            self.actions.push(match action {
                ReplicaAction::FetchCheckpoint => GatewayActionDto::FetchCheckpoint {},
                ReplicaAction::Subscribe { connection, after } => {
                    self.stream = (connection, after);
                    GatewayActionDto::Subscribe {
                        connection: connection.into(),
                        after: after.into(),
                    }
                }
                ReplicaAction::Disconnect => GatewayActionDto::Disconnect {},
                ReplicaAction::FetchEvents { after, limit } => GatewayActionDto::FetchEvents {
                    after: after.into(),
                    limit: limit.into(),
                },
            });
        }
    }

    /// Validates an operator edit, adds it to the pending list and queues
    /// it for the gateway. Refused, with nothing sent, without a token,
    /// while the stream is not open, or when the pending list is full.
    pub fn submit(&mut self, request: UiRequest) -> Result<PendingEditDto, RequestError> {
        let (command, summary) = operator_command(request)?;
        let Some(token) = self.token.clone() else {
            return Err(RequestError::new(
                ErrorCode::WrongMode,
                "this gateway view is read-only: connect with the gateway's session token to edit",
            ));
        };
        // The link does not depend on the time.
        if self.client.replica().status(0).link != LinkState::Open {
            return Err(RequestError::new(
                ErrorCode::WrongMode,
                "not connected to the gateway, so edits are off. Wait for it to reconnect, \
                 or start an independent local session",
            ));
        }
        if self.pending.len() >= MAX_PENDING {
            return Err(RequestError::new(
                ErrorCode::WrongMode,
                format!("{MAX_PENDING} edits are waiting; dismiss refused ones first"),
            ));
        }
        let id = self.next_pending;
        self.next_pending += 1;
        self.actions.push(GatewayActionDto::PostCommand {
            pending: id.into(),
            // Strings, integers and options only: serialization cannot fail.
            body: serde_json::to_string(&command).unwrap_or_default(),
            token,
        });
        let pending = Pending {
            id,
            summary,
            state: PendingStateDto::Sending {},
        };
        let dto = pending_dto(&pending);
        self.pending.push(pending);
        Ok(dto)
    }

    fn ack(&mut self, id: u64, status: u16, body: &str) {
        let Some(pending) = self
            .pending
            .iter_mut()
            .find(|p| p.id == id && p.state == PendingStateDto::Sending {})
        else {
            return;
        };
        pending.state = match status {
            0 => PendingStateDto::Unknown {
                message: "no answer from the gateway; check the scene before repeating the edit"
                    .into(),
            },
            200 => match ack_body(body) {
                Some(ack) => PendingStateDto::Accepted {
                    sequence: ack.event.sequence,
                },
                None => PendingStateDto::Unknown {
                    message: "the gateway's answer could not be read; check the scene before \
                              repeating the edit"
                        .into(),
                },
            },
            _ => match error_body(body) {
                Some(e) => PendingStateDto::Refused {
                    code: e.code,
                    message: e.message,
                },
                None => PendingStateDto::Refused {
                    code: format!("http_{status}"),
                    message: "the gateway refused the edit".into(),
                },
            },
        };
    }

    /// Removes a refused or unconfirmed edit from the list.
    pub fn dismiss(&mut self, id: u64) -> Result<(), RequestError> {
        let finished = |p: &Pending| {
            p.id == id
                && matches!(
                    p.state,
                    PendingStateDto::Refused { .. } | PendingStateDto::Unknown { .. }
                )
        };
        let Some(index) = self.pending.iter().position(finished) else {
            return Err(RequestError::new(
                ErrorCode::NotFound,
                format!("no refused or unconfirmed edit {id}"),
            ));
        };
        self.pending.remove(index);
        Ok(())
    }

    /// Pending edits, oldest first. Accepted ones the replica already shows
    /// are dropped first.
    pub fn pending(&mut self) -> Vec<PendingEditDto> {
        let applied = self.store().map(SceneStore::last_sequence);
        self.pending.retain(|p| match (&p.state, applied) {
            (PendingStateDto::Accepted { sequence }, Some(applied)) => sequence.0 > applied,
            _ => true,
        });
        self.pending.iter().map(pending_dto).collect()
    }

    /// The link and replica state for display.
    pub fn status(&self, now_ms: u64) -> GatewayStatusDto {
        let s: ReplicaStatus = self.client.replica().status(now_ms);
        let wrong_site = self.wrong_site();
        let (link, retry_in_ms) = match s.link {
            LinkState::Idle | LinkState::Connecting => (GatewayLinkDto::Connecting, None),
            LinkState::Open => (GatewayLinkDto::Open, None),
            LinkState::Waiting { retry_at_ms } => (
                GatewayLinkDto::Waiting,
                Some(retry_at_ms.saturating_sub(now_ms).into()),
            ),
        };
        let current = s.current && !wrong_site;
        let state = if wrong_site {
            GatewayStateDto::WrongSite
        } else if current {
            GatewayStateDto::Current
        } else if link == GatewayLinkDto::Waiting {
            GatewayStateDto::Reconnecting
        } else if s.sequence.is_none() {
            GatewayStateDto::Connecting
        } else if s.resyncing {
            GatewayStateDto::Resyncing
        } else if link == GatewayLinkDto::Open {
            GatewayStateDto::CatchingUp
        } else {
            GatewayStateDto::Connecting
        };
        let c = s.counters;
        GatewayStatusDto {
            state,
            link,
            retry_in_ms,
            sequence: s.sequence.map(U64String),
            head: s.head.into(),
            behind: s.behind.into(),
            gap: s.gap,
            resyncing: s.resyncing,
            age_ms: s.age_ms.map(U64String),
            fault: s.fault.map(|f| f.to_string()),
            error: wrong_site
                .then(|| "the gateway serves a different site than this page".to_owned())
                .or_else(|| self.error.clone())
                .or_else(|| self.client.last_error().map(str::to_owned)),
            counters: GatewayCountersDto {
                applied: c.applied.into(),
                duplicates: c.duplicates.into(),
                conflicts: c.conflicts.into(),
                gaps: c.gaps.into(),
                resnapshots: c.resnapshots.into(),
                disconnects: c.disconnects.into(),
            },
            current,
            writer: self.token.is_some(),
            can_edit: self.token.is_some() && link == GatewayLinkDto::Open && !wrong_site,
        }
    }
}

fn pending_dto(p: &Pending) -> PendingEditDto {
    PendingEditDto {
        id: p.id.into(),
        summary: p.summary.clone(),
        state: p.state.clone(),
    }
}

fn ack_body(body: &str) -> Option<CommandAckDto> {
    (body.len() <= MAX_FRAME_JSON_BYTES)
        .then(|| serde_json::from_str(body).ok())
        .flatten()
}

fn error_body(body: &str) -> Option<GatewayErrorDto> {
    (body.len() <= MAX_ERROR_BYTES)
        .then(|| serde_json::from_str(body).ok())
        .flatten()
}

/// A failed request as text for the operator. The gateway's own message is
/// untrusted and shown as text only.
fn http_error(what: &str, status: u16, body: &str) -> String {
    if status == 0 {
        return format!("{what}: no answer from the gateway");
    }
    match error_body(body) {
        Some(e) => format!("{what}: {} ({})", e.message, e.code),
        None => format!("{what}: HTTP {status}"),
    }
}

fn invalid(e: DomainError) -> RequestError {
    RequestError::new(ErrorCode::InvalidField, e.to_string())
}

fn mm(p: &PointMDto) -> Result<PointMmDto, RequestError> {
    let point = ScenePoint::from_metres(p.x_m, p.y_m, p.z_m).map_err(invalid)?;
    Ok(PointMmDto::from(&point))
}

/// The gateway places markers and paths on the ground plane only.
fn ground(placement: PlacementDto) -> Result<(), RequestError> {
    if placement == PlacementDto::GroundPlane {
        return Ok(());
    }
    Err(RequestError::new(
        ErrorCode::InvalidField,
        "the gateway accepts ground-plane markers and paths only",
    ))
}

fn placed(at: &PlacedPointDto) -> Result<PointMmDto, RequestError> {
    ground(at.placement)?;
    mm(&at.position)
}

fn target(id: String, base_revision: U64String) -> RevisionRefDto {
    RevisionRefDto { id, base_revision }
}

/// The gateway command for an operator edit and a summary for the pending
/// list. The command is checked against the domain's rules before it is
/// sent; the gateway checks it again with its current state.
fn operator_command(request: UiRequest) -> Result<(OperatorCommandDto, String), RequestError> {
    let (command, summary) = match request {
        UiRequest::AddMarker { label, at } => {
            let summary = format!("Add marker \u{201c}{label}\u{201d}");
            let position = placed(&at)?;
            (OperatorCommandDto::AddMarker { label, position }, summary)
        }
        UiRequest::EditMarker {
            id,
            base_revision,
            label,
            at,
        } => (
            OperatorCommandDto::EditMarker {
                position: at.as_ref().map(placed).transpose()?,
                label,
                target: target(id.clone(), base_revision),
            },
            format!("Edit marker {id}"),
        ),
        UiRequest::PutPath {
            target: t,
            label,
            vertices,
            closed,
            placement,
        } => {
            ground(placement)?;
            let summary = match (&t, closed) {
                (Some(t), _) => format!("Edit {}", t.id),
                (None, true) => "Draw polygon".to_owned(),
                (None, false) => "Draw line".to_owned(),
            };
            let command = OperatorCommandDto::PutPath {
                target: t.map(|t| target(t.id, t.base_revision)),
                label,
                vertices: vertices.iter().map(mm).collect::<Result<_, _>>()?,
                closed,
            };
            (command, summary)
        }
        UiRequest::PutCorrection { target: t, at } => {
            let summary = t.as_ref().map_or_else(
                || "Correct surface".to_owned(),
                |t| format!("Edit {}", t.id),
            );
            let command = OperatorCommandDto::PutCorrection {
                target: t.map(|t| target(t.id, t.base_revision)),
                at: mm(&at)?,
            };
            (command, summary)
        }
        UiRequest::DeleteAnnotation { id, base_revision } => (
            OperatorCommandDto::DeleteAnnotation {
                target: target(id.clone(), base_revision),
            },
            format!("Delete {id}"),
        ),
        UiRequest::UndoAnnotation { id, base_revision } => (
            OperatorCommandDto::UndoAnnotation {
                target: target(id.clone(), base_revision),
            },
            format!("Undo change to {id}"),
        ),
        _ => {
            return Err(RequestError::new(
                ErrorCode::WrongMode,
                "not available while following the gateway; start an independent local \
                 session to use it",
            ));
        }
    };
    Command::try_from(&command).map_err(invalid)?;
    Ok((command, summary))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use verimap_domain::{Authority, GeodeticAnchor, Placement, SceneBounds, SiteId};
    use verimap_protocol::bridge::PathTargetDto;
    use verimap_protocol::gateway::{EventsPageDto, StreamFrameDto};
    use verimap_protocol::journal::CommittedEventDto;
    use verimap_protocol::replica::CheckpointDto;

    pub(crate) const TOKEN: &str = "secret";

    pub(crate) fn site() -> SiteFrame {
        verimap_sim::demo_site().unwrap()
    }

    /// An in-memory gateway that performs the worker's transport steps.
    pub(crate) struct FakeGateway {
        pub(crate) authority: Authority,
        /// The open stream, if any.
        pub(crate) stream: Option<u64>,
        /// Hold back stream frames (a stalled or lost stream).
        pub(crate) stalled: bool,
    }

    impl FakeGateway {
        pub(crate) fn new(markers: i64) -> Self {
            let mut authority = Authority::new(site(), 1, 1_000);
            for x in 0..markers {
                authority
                    .submit(Command::AddMarker {
                        label: format!("M{x}"),
                        position: ScenePoint::new(x * 1_000, 0, 0).unwrap(),
                        placement: Placement::GroundPlane,
                    })
                    .unwrap();
            }
            Self {
                authority,
                stream: None,
                stalled: false,
            }
        }

        fn head(&self) -> u64 {
            self.authority.store().last_sequence()
        }

        pub(crate) fn checkpoint(&self) -> String {
            serde_json::to_string(&CheckpointDto::new(self.authority.store())).unwrap()
        }

        pub(crate) fn frame(&self, sequence: u64) -> String {
            let event = &self.authority.journal()[usize::try_from(sequence - 1).unwrap()];
            serde_json::to_string(&StreamFrameDto::Event {
                event: CommittedEventDto::from(event),
            })
            .unwrap()
        }

        pub(crate) fn page(&self, after: u64, limit: u64) -> String {
            let events = (after + 1..=self.head())
                .take(usize::try_from(limit).unwrap())
                .map(|s| {
                    CommittedEventDto::from(
                        &self.authority.journal()[usize::try_from(s - 1).unwrap()],
                    )
                })
                .collect();
            serde_json::to_string(&EventsPageDto {
                events,
                head: self.head().into(),
            })
            .unwrap()
        }

        fn post(&mut self, body: &str, token: &str) -> (u16, String) {
            if token != TOKEN {
                let e = GatewayErrorDto {
                    code: "unauthorized".into(),
                    message: "bad token".into(),
                };
                return (401, serde_json::to_string(&e).unwrap());
            }
            let dto: OperatorCommandDto = serde_json::from_str(body).unwrap();
            match self.authority.submit(Command::try_from(&dto).unwrap()) {
                Ok(_) => {
                    let event = self.authority.journal().last().unwrap();
                    let ack = CommandAckDto {
                        event: CommittedEventDto::from(event),
                        state_hash: format!("{:016x}", self.authority.store().state_hash()),
                    };
                    (200, serde_json::to_string(&ack).unwrap())
                }
                Err(e) => {
                    let e = GatewayErrorDto {
                        code: "precondition_failed".into(),
                        message: e.to_string(),
                    };
                    (409, serde_json::to_string(&e).unwrap())
                }
            }
        }

        /// Performs `actions`, reporting into `report`, until none are left.
        pub(crate) fn serve(
            &mut self,
            actions: Vec<GatewayActionDto>,
            report: &mut dyn FnMut(GatewayInput<'_>) -> Vec<GatewayActionDto>,
        ) {
            let mut queue = std::collections::VecDeque::from(actions);
            while let Some(action) = queue.pop_front() {
                let more = match action {
                    GatewayActionDto::FetchCheckpoint {} => {
                        report(GatewayInput::Checkpoint(200, &self.checkpoint()))
                    }
                    GatewayActionDto::Subscribe { connection, after } => {
                        self.stream = Some(connection.0);
                        let hello = serde_json::to_string(&StreamFrameDto::Hello {
                            epoch: 1,
                            after,
                            head: self.head().into(),
                        })
                        .unwrap();
                        let mut more = report(GatewayInput::Frame(connection.0, &hello));
                        for s in after.0 + 1..=self.head() {
                            more.extend(report(GatewayInput::Frame(connection.0, &self.frame(s))));
                        }
                        more
                    }
                    GatewayActionDto::Disconnect {} => {
                        self.stream = None;
                        Vec::new()
                    }
                    GatewayActionDto::FetchEvents { after, limit } => {
                        report(GatewayInput::Events(200, &self.page(after.0, limit.0)))
                    }
                    GatewayActionDto::Probe { connection, after } => report(GatewayInput::Probe(
                        connection.0,
                        200,
                        &self.page(after.0, 1),
                    )),
                    GatewayActionDto::PostCommand {
                        pending,
                        body,
                        token,
                    } => {
                        let (status, answer) = self.post(&body, &token);
                        let mut more = report(GatewayInput::Ack(pending.0, status, &answer));
                        if let (200, Some(connection), false) = (status, self.stream, self.stalled)
                        {
                            more.extend(report(GatewayInput::Frame(
                                connection,
                                &self.frame(self.head()),
                            )));
                        }
                        more
                    }
                };
                queue.extend(more);
            }
        }
    }

    fn drive(c: &mut Connected, gw: &mut FakeGateway, now: u64) {
        let actions = c.take_actions();
        gw.serve(actions, &mut |input| {
            c.input(input, now);
            c.take_actions()
        });
    }

    fn marker(label: &str, x_m: f64) -> UiRequest {
        UiRequest::AddMarker {
            label: label.into(),
            at: PlacedPointDto {
                position: PointMDto {
                    x_m,
                    y_m: 0.0,
                    z_m: 0.0,
                },
                placement: PlacementDto::GroundPlane,
            },
        }
    }

    fn open(markers: i64, token: Option<&str>) -> (Connected, FakeGateway) {
        let mut gw = FakeGateway::new(markers);
        let mut c = Connected::new(site(), token.map(str::to_owned));
        drive(&mut c, &mut gw, 0);
        (c, gw)
    }

    #[test]
    fn inputs_parse_by_kind() {
        assert_eq!(
            GatewayInput::parse("checkpoint", 0, 200, "b"),
            Some(GatewayInput::Checkpoint(200, "b"))
        );
        assert_eq!(
            GatewayInput::parse("events", 0, 0, ""),
            Some(GatewayInput::Events(0, ""))
        );
        assert_eq!(
            GatewayInput::parse("frame", 3, 0, "f"),
            Some(GatewayInput::Frame(3, "f"))
        );
        assert_eq!(
            GatewayInput::parse("closed", 3, 1, ""),
            Some(GatewayInput::Closed(3, true))
        );
        assert_eq!(
            GatewayInput::parse("closed", 3, 0, ""),
            Some(GatewayInput::Closed(3, false))
        );
        assert_eq!(
            GatewayInput::parse("probe", 3, 409, "e"),
            Some(GatewayInput::Probe(3, 409, "e"))
        );
        assert_eq!(
            GatewayInput::parse("ack", 4, 200, "a"),
            Some(GatewayInput::Ack(4, 200, "a"))
        );
        assert_eq!(GatewayInput::parse("telnet", 0, 0, ""), None);
    }

    #[test]
    fn bootstraps_follows_and_confirms_an_edit_only_once_it_is_visible() {
        let mut gw = FakeGateway::new(2);
        let mut c = Connected::new(site(), Some(TOKEN.into()));
        assert_eq!(c.site(), &site());
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::Connecting);
        assert!(!s.current && s.resyncing && s.writer && !s.can_edit);
        assert_eq!(c.take_actions(), [GatewayActionDto::FetchCheckpoint {}]);
        c.input(GatewayInput::Checkpoint(200, &gw.checkpoint()), 5);
        assert_eq!(c.take_view_change(), ViewChange::Replace);
        // A checkpoint is in but the stream is not open yet.
        assert_eq!(c.status(5).state, GatewayStateDto::Connecting);
        let actions = c.take_actions();
        assert_eq!(
            actions,
            [GatewayActionDto::Subscribe {
                connection: 1.into(),
                after: 2.into()
            }]
        );
        gw.serve(actions, &mut |input| {
            c.input(input, 5);
            c.take_actions()
        });
        let s = c.status(9);
        assert_eq!(s.state, GatewayStateDto::Current);
        assert!(s.current && s.can_edit);
        assert_eq!(s.sequence, Some(2.into()));
        assert_eq!(s.age_ms, Some(4.into()));
        assert_eq!(c.store(), Some(gw.authority.store()));

        // An edit: sent, accepted, and confirmed only when the stream shows it.
        gw.stalled = true;
        let pending = c.submit(marker("Gate", 5.0)).unwrap();
        assert_eq!(pending.summary, "Add marker \u{201c}Gate\u{201d}");
        assert_eq!(pending.state, PendingStateDto::Sending {});
        assert_eq!(c.pending(), std::slice::from_ref(&pending));
        drive(&mut c, &mut gw, 10);
        let accepted = PendingStateDto::Accepted { sequence: 3.into() };
        assert_eq!(c.pending()[0].state, accepted);
        assert!(c.store().unwrap().last_sequence() == 2);
        c.input(GatewayInput::Frame(1, &gw.frame(3)), 11);
        assert!(c.pending().is_empty());
        let ViewChange::Delta(changes) = c.take_view_change() else {
            panic!("expected a delta");
        };
        assert_eq!(changes.annotations.len(), 1);
        assert_eq!(c.store(), Some(gw.authority.store()));

        // With the stream live, the ack and the event arrive together.
        gw.stalled = false;
        c.submit(marker("Post", 6.0)).unwrap();
        drive(&mut c, &mut gw, 12);
        assert!(c.pending().is_empty());
        assert_eq!(c.store().unwrap().last_sequence(), 4);
        // Events in the checkpoint are not counted as applied.
        assert_eq!(c.status(12).counters.applied, 2.into());
    }

    #[test]
    fn edits_need_a_token_an_open_stream_and_room() {
        let (mut c, _) = open(0, None);
        let e = c.submit(marker("A", 1.0)).unwrap_err();
        assert_eq!(e.code, ErrorCode::WrongMode);
        assert!(e.message.contains("read-only"));
        // Not an edit the gateway takes.
        let remove = UiRequest::RemoveEntity {
            id: "track:1".into(),
            base_revision: 1.into(),
        };
        let e = c.submit(remove).unwrap_err();
        assert_eq!(e.code, ErrorCode::WrongMode);
        assert!(e.message.contains("independent local session"));
        // Invalid before anything is sent.
        let mut c = Connected::new(site(), Some(TOKEN.into()));
        assert_eq!(
            c.submit(marker("A", f64::NAN)).unwrap_err().code,
            ErrorCode::InvalidField
        );
        let mut raised = marker("A", 1.0);
        if let UiRequest::AddMarker { at, .. } = &mut raised {
            at.placement = PlacementDto::OperatorHeight;
        }
        assert!(
            c.submit(raised)
                .unwrap_err()
                .message
                .contains("ground-plane")
        );
        // The stream is not open yet.
        let e = c.submit(marker("A", 1.0)).unwrap_err();
        assert!(e.message.contains("not connected"));
        let (mut c, _) = open(0, Some(TOKEN));
        c.take_actions();
        for x in 0..MAX_PENDING {
            c.submit(marker("A", x as f64)).unwrap();
        }
        let e = c.submit(marker("A", 1.0)).unwrap_err();
        assert!(e.message.contains("dismiss"));
        assert_eq!(c.take_actions().len(), MAX_PENDING);
    }

    #[test]
    fn answers_become_pending_states_and_finished_ones_can_be_dismissed() {
        let (mut c, mut gw) = open(1, Some(TOKEN));
        let submit = |c: &mut Connected| c.submit(marker("A", 1.0)).unwrap().id.0;
        let lost = submit(&mut c);
        let garbled = submit(&mut c);
        let refused = submit(&mut c);
        let html = submit(&mut c);
        let fine = submit(&mut c);
        c.take_actions();
        c.input(GatewayInput::Ack(lost, 0, ""), 1);
        c.input(GatewayInput::Ack(garbled, 200, "{"), 1);
        let error = r#"{"code":"precondition_failed","message":"changed"}"#;
        c.input(GatewayInput::Ack(refused, 409, error), 1);
        c.input(GatewayInput::Ack(html, 502, "<html>"), 1);
        // Answers to unknown or already answered edits are ignored.
        c.input(GatewayInput::Ack(99, 200, "{}"), 1);
        c.input(GatewayInput::Ack(refused, 0, ""), 1);
        let states: Vec<_> = c.pending().into_iter().map(|p| p.state).collect();
        assert!(
            matches!(&states[0], PendingStateDto::Unknown { message } if message.contains("no answer"))
        );
        assert!(
            matches!(&states[1], PendingStateDto::Unknown { message } if message.contains("could not be read"))
        );
        assert_eq!(
            states[2],
            PendingStateDto::Refused {
                code: "precondition_failed".into(),
                message: "changed".into()
            }
        );
        assert_eq!(
            states[3],
            PendingStateDto::Refused {
                code: "http_502".into(),
                message: "the gateway refused the edit".into()
            }
        );
        assert_eq!(states[4], PendingStateDto::Sending {});
        // Still sending: not dismissable.
        assert_eq!(c.dismiss(fine).unwrap_err().code, ErrorCode::NotFound);
        for id in [lost, garbled, refused, html] {
            c.dismiss(id).unwrap();
        }
        assert_eq!(c.dismiss(lost).unwrap_err().code, ErrorCode::NotFound);
        assert_eq!(c.pending().len(), 1);
        // A wrong token is refused by the gateway.
        let mut c = Connected::new(site(), Some("wrong".into()));
        drive(&mut c, &mut gw, 0);
        c.submit(marker("A", 1.0)).unwrap();
        drive(&mut c, &mut gw, 0);
        assert!(
            matches!(&c.pending()[0].state, PendingStateDto::Refused { code, .. } if code == "unauthorized")
        );
    }

    #[test]
    fn failures_are_reported_retried_and_never_current() {
        let (mut c, mut gw) = open(1, Some(TOKEN));
        // The stream drops: cached state stays, edits stop, a retry is due.
        c.input(GatewayInput::Closed(1, true), 100);
        let s = c.status(100);
        assert_eq!(s.state, GatewayStateDto::Reconnecting);
        assert!(!s.current && !s.can_edit);
        assert_eq!(s.retry_in_ms, Some(500.into()));
        assert_eq!(s.sequence, Some(1.into()));
        assert!(c.store().is_some());
        assert!(c.submit(marker("A", 1.0)).is_err());
        assert_eq!(c.take_actions(), [GatewayActionDto::Disconnect {}]);
        c.tick(599);
        assert!(c.take_actions().is_empty());
        c.tick(600);
        assert_eq!(
            c.take_actions(),
            [GatewayActionDto::Subscribe {
                connection: 2.into(),
                after: 1.into()
            }]
        );
        // The upgrade fails: probe it over HTTP; an old stream is not probed.
        c.input(GatewayInput::Closed(1, false), 601);
        assert!(c.take_actions().is_empty());
        c.input(GatewayInput::Closed(2, false), 601);
        let probe = c.take_actions();
        assert_eq!(
            probe,
            [GatewayActionDto::Probe {
                connection: 2.into(),
                after: 1.into()
            }]
        );
        gw.serve(probe, &mut |input| {
            c.input(input, 601);
            c.take_actions()
        });
        assert_eq!(c.status(601).state, GatewayStateDto::Reconnecting);
        assert_eq!(c.status(601).retry_in_ms, Some(1_000.into()));
        c.tick(1_601);
        drive(&mut c, &mut gw, 1_601);
        assert!(c.status(1_601).current);
        assert_eq!(c.status(1_601).counters.disconnects, 2.into());

        // HTTP failures carry the gateway's message, or the status.
        let mut c = Connected::new(site(), None);
        assert_eq!(c.status(0).link, GatewayLinkDto::Connecting);
        c.input(
            GatewayInput::Checkpoint(503, r#"{"code":"storage_failed","message":"disk"}"#),
            0,
        );
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::Reconnecting);
        assert_eq!(
            s.error.as_deref(),
            Some("checkpoint: disk (storage_failed)")
        );
        c.input(GatewayInput::Checkpoint(0, ""), 0);
        assert_eq!(
            c.status(0).error.as_deref(),
            Some("checkpoint: no answer from the gateway")
        );
        let (mut c, gw) = open(3, None);
        c.input(GatewayInput::Frame(1, &gw.frame(3)), 0);
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::Current);
        // A missing event is fetched; until it arrives the view catches up.
        let mut gw = FakeGateway::new(1);
        let mut c = Connected::new(site(), None);
        drive(&mut c, &mut gw, 0);
        for x in 1..3 {
            gw.authority
                .submit(Command::AddMarker {
                    label: "B".into(),
                    position: ScenePoint::new(x, 0, 0).unwrap(),
                    placement: Placement::GroundPlane,
                })
                .unwrap();
        }
        c.input(GatewayInput::Frame(1, &gw.frame(3)), 0);
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::CatchingUp);
        assert!(s.gap && !s.current);
        assert_eq!(s.counters.gaps, 1.into());
        c.take_actions();
        c.input(GatewayInput::Events(200, &gw.page(1, 1_000)), 0);
        assert_eq!(c.status(0).sequence, Some(3.into()));
        assert!(c.status(0).current);
        c.input(GatewayInput::Events(500, "<html>"), 0);
        assert_eq!(c.status(0).error.as_deref(), Some("events: HTTP 500"));
        assert_eq!(c.status(0).state, GatewayStateDto::Reconnecting);
        // A resnapshot keeps the old scene readable while it loads.
        let (mut c, _) = open(1, None);
        let notice = r#"{"type":"resnapshot_required","reason":"slow"}"#;
        c.input(GatewayInput::Frame(1, notice), 0);
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::Resyncing);
        assert_eq!(
            s.fault.as_deref(),
            Some("the authority dropped this slow client")
        );
        assert!(c.store().is_some());
        // A frame that cannot be decoded is reported.
        let (mut c, _) = open(1, None);
        c.input(GatewayInput::Frame(1, "["), 0);
        assert!(c.status(0).error.is_some());
    }

    #[test]
    fn a_checkpoint_of_another_site_is_never_shown() {
        let other = SiteFrame::new(
            SiteId::new("elsewhere").unwrap(),
            "Elsewhere",
            GeodeticAnchor::new(1.0, 2.0, 0.0).unwrap(),
            SceneBounds::new((-100_000, 100_000), (-100_000, 100_000), (-20_000, 80_000)).unwrap(),
        )
        .unwrap();
        let mut gw = FakeGateway::new(0);
        gw.authority = Authority::new(other, 1, 10);
        let mut c = Connected::new(site(), Some(TOKEN.into()));
        drive(&mut c, &mut gw, 0);
        let s = c.status(0);
        assert_eq!(s.state, GatewayStateDto::WrongSite);
        assert!(!s.current && !s.can_edit);
        assert!(s.error.unwrap().contains("different site"));
        assert!(c.store().is_none());
        assert!(c.pending().is_empty());
    }

    #[test]
    fn each_edit_maps_to_one_gateway_command() {
        let target = || {
            Some(PathTargetDto {
                id: "operator:2".into(),
                base_revision: 4.into(),
            })
        };
        let p = PointMDto {
            x_m: 1.0,
            y_m: 2.0,
            z_m: 0.5,
        };
        let line = |closed, target| UiRequest::PutPath {
            target,
            label: "L".into(),
            vertices: vec![p, PointMDto { x_m: 3.0, ..p }, PointMDto { y_m: 5.0, ..p }],
            closed,
            placement: PlacementDto::GroundPlane,
        };
        let cases = [
            (
                UiRequest::EditMarker {
                    id: "operator:1".into(),
                    base_revision: 2.into(),
                    label: Some("New".into()),
                    at: Some(PlacedPointDto {
                        position: p,
                        placement: PlacementDto::GroundPlane,
                    }),
                },
                "Edit marker operator:1",
            ),
            (line(false, None), "Draw line"),
            (line(true, None), "Draw polygon"),
            (line(true, target()), "Edit operator:2"),
            (
                UiRequest::PutCorrection {
                    target: None,
                    at: p,
                },
                "Correct surface",
            ),
            (
                UiRequest::PutCorrection {
                    target: target(),
                    at: p,
                },
                "Edit operator:2",
            ),
            (
                UiRequest::DeleteAnnotation {
                    id: "operator:3".into(),
                    base_revision: 1.into(),
                },
                "Delete operator:3",
            ),
            (
                UiRequest::UndoAnnotation {
                    id: "operator:3".into(),
                    base_revision: 1.into(),
                },
                "Undo change to operator:3",
            ),
        ];
        for (request, summary) in cases {
            let (command, text) = operator_command(request).unwrap();
            assert_eq!(text, summary);
            Command::try_from(&command).unwrap();
        }
        let (command, _) = operator_command(line(false, target())).unwrap();
        assert_eq!(
            serde_json::to_value(command).unwrap()["vertices"][1],
            serde_json::json!({"x_mm": 3000, "y_mm": 2000, "z_mm": 500})
        );
        let mut raised = line(false, None);
        if let UiRequest::PutPath { placement, .. } = &mut raised {
            *placement = PlacementDto::OperatorHeight;
        }
        assert_eq!(
            operator_command(raised).unwrap_err().code,
            ErrorCode::InvalidField
        );
        let bad = UiRequest::DeleteAnnotation {
            id: "no spaces allowed".into(),
            base_revision: 1.into(),
        };
        assert_eq!(
            operator_command(bad).unwrap_err().code,
            ErrorCode::InvalidField
        );
    }
}
