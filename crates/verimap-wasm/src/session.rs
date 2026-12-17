use verimap_domain::{
    ApplyError, Authority, Changes, Command, CommandError, DomainError, EVENT_SCHEMA_VERSION,
    EXPIRE_AFTER_TICKS, ObjectId, STALE_AFTER_TICKS, ScenePoint, SceneStore, Slot, TICK_MS,
};
use verimap_protocol::bridge::{
    CoreEvent, ErrorCode, PlacedPointDto, RequestError, UiRequest, parse_request,
};
use verimap_protocol::scene::{
    AnnotationDto, CaptureDto, ChunkDto, EntityDetailDto, EntityDto, FixDto, IngestStatsDto,
    ProblemDto, SceneUpdateDto, SessionDto, SourceHealthDto, TimelineDto, UnresolvedDto,
    ViewModeDto, chunk_key,
};
use verimap_protocol::site::SiteDto;
use verimap_protocol::{PROTOCOL_VERSION, ProtocolVersion, U64String};
use verimap_sim::{
    DEMO_SEED, IngestStats, LocalSession, SCENE_VERSION, SIMULATOR_VERSION, Unresolved,
};

/// Build identifier baked in at compile time from `VERIMAP_BUILD_ID`
/// (set by the justfile from git), or `dev`.
pub const CORE_BUILD: &str = match option_env!("VERIMAP_BUILD_ID") {
    Some(id) => id,
    None => "dev",
};

/// Sent if an event cannot be serialized, which would be a core bug.
const SERIALIZE_FAILED: &str =
    r#"{"type":"error","code":"internal","message":"failed to serialize core event"}"#;

/// A past state rebuilt from the journal. The live session is untouched.
#[derive(Debug, Clone)]
struct Review {
    store: SceneStore,
}

/// A recorded phone capture replayed into its own authority. It is never
/// written to the demo's durable journal, and closing it discards it.
#[derive(Debug)]
struct Capture {
    positions: std::collections::BTreeMap<u64, ScenePoint>,
    authority: Authority,
    stats: IngestStats,
    /// Always a journal prefix: a capture has no editable live view.
    view: Review,
}

/// Core state for one worker: the negotiated protocol, the live local
/// session, an optional review of its history, and an optional recorded
/// capture shown instead of both. Platform independent, so native tests
/// cover exactly what the WASM build runs.
#[derive(Debug, Default)]
pub struct CoreSession {
    negotiated: Option<ProtocolVersion>,
    live: Option<LocalSession>,
    review: Option<Review>,
    capture: Option<Capture>,
}

impl CoreSession {
    /// A session awaiting `hello`.
    pub fn new() -> Self {
        Self::default()
    }

    /// The protocol agreed with the UI, if the handshake succeeded.
    pub fn negotiated(&self) -> Option<ProtocolVersion> {
        self.negotiated
    }

    /// Handles one JSON request and returns one JSON event. Never panics on
    /// malformed input; rejected requests leave the session unchanged.
    pub fn handle_json(&mut self, request_json: &str) -> String {
        let event = match parse_request(request_json) {
            Ok(request) => self.handle(request),
            Err(e) => e.into(),
        };
        serde_json::to_string(&event).unwrap_or_else(|_| SERIALIZE_FAILED.to_owned())
    }

    /// Handles one validated request.
    pub fn handle(&mut self, request: UiRequest) -> CoreEvent {
        if let UiRequest::Hello { protocol, .. } = request {
            return self.hello(protocol);
        }
        let (Some(_), Some(live)) = (self.negotiated, self.live.as_mut()) else {
            return error(ErrorCode::HandshakeRequired, "send hello first");
        };
        let result = match request {
            UiRequest::OpenCapture { capture } => open_capture(&capture).map(|capture| {
                let update = capture_update(&capture, None);
                self.capture = Some(capture);
                CoreEvent::Scene { update }
            }),
            UiRequest::CloseCapture {} => match self.capture.take() {
                // The demo view comes back exactly as it was left.
                Some(_) => Ok(CoreEvent::Scene {
                    update: full_update(live, self.review.as_ref()),
                }),
                None => Err(RequestError::new(
                    ErrorCode::WrongMode,
                    "no capture is open",
                )),
            },
            request => match self.capture.as_mut() {
                Some(capture) => handle_capture(capture, request),
                None => handle_negotiated(live, &mut self.review, request),
            },
        };
        result.unwrap_or_else(Into::into)
    }

    fn hello(&mut self, ui_protocol: ProtocolVersion) -> CoreEvent {
        if !PROTOCOL_VERSION.serves(ui_protocol) {
            self.negotiated = None;
            return CoreEvent::Incompatible {
                core_protocol: PROTOCOL_VERSION,
                ui_protocol,
            };
        }
        if self.live.is_none() {
            match LocalSession::new(DEMO_SEED) {
                Ok(s) => self.live = Some(s),
                Err(e) => {
                    return error(
                        ErrorCode::Internal,
                        format!("bundled demo session is invalid: {e}"),
                    );
                }
            }
        }
        let Some(live) = self.live.as_ref() else {
            return error(ErrorCode::Internal, "session missing after start");
        };
        self.negotiated = Some(ui_protocol);
        // A repeated hello returns to the live view.
        self.review = None;
        self.capture = None;
        let store = live.authority().store();
        CoreEvent::Ready {
            protocol: PROTOCOL_VERSION,
            core_build: CORE_BUILD.to_owned(),
            site: SiteDto::from(store.site()),
            session: SessionDto {
                seed: live.seed().into(),
                simulator_version: SIMULATOR_VERSION,
                scene_version: SCENE_VERSION,
                event_schema_version: EVENT_SCHEMA_VERSION,
                tick_ms: u32::try_from(TICK_MS).unwrap_or(u32::MAX),
                stale_after_ticks: u32::try_from(STALE_AFTER_TICKS).unwrap_or(u32::MAX),
                expire_after_ticks: u32::try_from(EXPIRE_AFTER_TICKS).unwrap_or(u32::MAX),
            },
            scene: full_update(live, None),
        }
    }
}

fn error(code: ErrorCode, message: impl Into<String>) -> CoreEvent {
    CoreEvent::Error {
        code,
        message: message.into(),
    }
}

fn fault(mode: verimap_protocol::bridge::FaultDto) -> verimap_sim::Fault {
    use verimap_protocol::bridge::FaultDto;
    use verimap_sim::Fault;
    match mode {
        FaultDto::Off => Fault::Off,
        FaultDto::Duplicate => Fault::Duplicate,
        FaultDto::Reorder => Fault::Reorder,
        FaultDto::Delay => Fault::Delay,
        FaultDto::Missing => Fault::Missing,
        FaultDto::Malformed => Fault::Malformed,
        FaultDto::Burst => Fault::Burst,
        FaultDto::MissingTransform => Fault::MissingTransform,
    }
}

fn handle_negotiated(
    live: &mut LocalSession,
    review: &mut Option<Review>,
    request: UiRequest,
) -> Result<CoreEvent, RequestError> {
    let scene = |update| CoreEvent::Scene { update };
    match request {
        // Handled before negotiation.
        UiRequest::Hello { .. } | UiRequest::OpenCapture { .. } | UiRequest::CloseCapture {} => {
            Err(RequestError::new(ErrorCode::Internal, "unexpected request"))
        }
        UiRequest::Advance {
            ticks,
            camera_fault,
            pose_fault,
        } => {
            require_live(review)?;
            live.set_faults(fault(camera_fault), fault(pose_fault));
            let previous_depth = live.depth_preview().0;
            let advanced = live.advance(ticks);
            let problem = advanced.stopped.as_ref().map(problem);
            let mut update = delta_update(live, None, &advanced.changes);
            let (tick, points) = live.depth_preview();
            if tick != previous_depth {
                update.depth_preview = Some(points.iter().map(Into::into).collect());
            }
            update.problem = problem;
            Ok(scene(update))
        }
        UiRequest::PutCorrection { target, at } => {
            require_live(review)?;
            let target = target
                .map(|t| object_id(&t.id).map(|id| (id, t.base_revision.0)))
                .transpose()?;
            let at = ScenePoint::from_metres(at.x_m, at.y_m, at.z_m).map_err(invalid)?;
            let changes = live
                .submit(Command::PutCorrection { target, at })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::PutPath {
            target,
            label,
            vertices,
            closed,
            placement,
        } => {
            require_live(review)?;
            if placement != verimap_protocol::scene::PlacementDto::GroundPlane {
                return Err(RequestError::new(
                    ErrorCode::InvalidField,
                    "paths require ground plane",
                ));
            }
            let target = target
                .map(|t| object_id(&t.id).map(|id| (id, t.base_revision.0)))
                .transpose()?;
            let vertices = vertices
                .into_iter()
                .map(|p| ScenePoint::from_metres(p.x_m, p.y_m, p.z_m).map_err(invalid))
                .collect::<Result<Vec<_>, _>>()?;
            let changes = live
                .submit(Command::PutPath {
                    target,
                    label,
                    vertices,
                    closed,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::AddMarker { label, at } => {
            require_live(review)?;
            let (position, placement) = placed(&at)?;
            let changes = live
                .submit(Command::AddMarker {
                    label,
                    position,
                    placement,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::EditMarker {
            id,
            base_revision,
            label,
            at,
        } => {
            require_live(review)?;
            let position = at.as_ref().map(placed).transpose()?;
            let changes = live
                .submit(Command::EditMarker {
                    id: object_id(&id)?,
                    base_revision: base_revision.0,
                    label,
                    position,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::DeleteAnnotation { id, base_revision } => {
            require_live(review)?;
            let changes = live
                .submit(Command::DeleteAnnotation {
                    id: object_id(&id)?,
                    base_revision: base_revision.0,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::UndoAnnotation { id, base_revision } => {
            require_live(review)?;
            let changes = live
                .submit(Command::UndoAnnotation {
                    id: object_id(&id)?,
                    base_revision: base_revision.0,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::RemoveEntity { id, base_revision } => {
            require_live(review)?;
            let changes = live
                .submit(Command::RemoveEntity {
                    id: object_id(&id)?,
                    base_revision: base_revision.0,
                })
                .map_err(command_error)?;
            Ok(scene(delta_update(live, None, &changes)))
        }
        UiRequest::InspectEntity { id } => entity_detail(
            view_store(live, review.as_ref()),
            &object_id(&id)?,
            live.unresolved(),
        ),
        UiRequest::Review { tick } => {
            let r = review.insert(review_at(live.authority(), tick.0)?);
            Ok(scene(full_update(live, Some(r))))
        }
        UiRequest::ReviewStep { ticks } => {
            let Some(r) = review.as_mut() else {
                return Err(RequestError::new(ErrorCode::WrongMode, "not reviewing"));
            };
            let changes = review_step(live.authority(), r, ticks)?;
            Ok(scene(delta_update(live, Some(r), &changes)))
        }
        UiRequest::GoLive {} => {
            *review = None;
            Ok(scene(full_update(live, None)))
        }
        UiRequest::ExportSession {} => Ok(CoreEvent::SessionExport {
            archive: live
                .export_demo()
                .map_err(|e| RequestError::new(ErrorCode::Rejected, e.to_string()))?,
        }),
        UiRequest::ImportSession {
            archive,
            observations,
        } => {
            let staged = LocalSession::import_demo(&archive, observations)
                .map_err(|e| RequestError::new(ErrorCode::Rejected, e.to_string()))?;
            let update = full_update(&staged, None);
            *live = staged;
            *review = None;
            Ok(scene(update))
        }
        UiRequest::StateHash {} => Ok(hash_event(view_store(live, review.as_ref()))),
    }
}

/// Requests while a capture is open. Only views of its journal are allowed:
/// the capture has no simulator, no operator layer and nothing to save.
fn handle_capture(capture: &mut Capture, request: UiRequest) -> Result<CoreEvent, RequestError> {
    let scene = |update| CoreEvent::Scene { update };
    match request {
        UiRequest::Review { tick } => {
            capture.view = review_at(&capture.authority, tick.0)?;
            Ok(scene(capture_update(capture, None)))
        }
        UiRequest::ReviewStep { ticks } => {
            let changes = review_step(&capture.authority, &mut capture.view, ticks)?;
            Ok(scene(capture_update(capture, Some(&changes))))
        }
        // The end of the recording stands in for "live".
        UiRequest::GoLive {} => {
            capture.view = Review {
                store: capture.authority.store().clone(),
            };
            Ok(scene(capture_update(capture, None)))
        }
        // The replay keeps no image-only history to attach.
        UiRequest::InspectEntity { id } => {
            entity_detail(&capture.view.store, &object_id(&id)?, &[])
        }
        UiRequest::StateHash {} => Ok(hash_event(&capture.view.store)),
        _ => Err(RequestError::new(
            ErrorCode::WrongMode,
            "a recorded phone capture is open and read-only; return to the demo session first",
        )),
    }
}

/// Validates and replays a phone-v1 sidecar in Rust; the UI only moves
/// the text. Any failure leaves the demo session and open capture as they were.
fn open_capture(json: &str) -> Result<Capture, RequestError> {
    use verimap_sim::phone::{self, ReplayError};
    let mut positions = std::collections::BTreeMap::new();
    let (authority, stats) = phone::replay_with_positions(json.as_bytes(), |tick, point| {
        positions.insert(tick, point);
    })
    .map_err(|e| match e {
        ReplayError::TooLarge => RequestError::new(
            ErrorCode::RequestTooLarge,
            format!(
                "phone capture exceeds the {} MiB input budget",
                phone::MAX_BYTES / (1024 * 1024)
            ),
        ),
        ReplayError::Header => RequestError::new(
            ErrorCode::Rejected,
            "not a phone-v1 capture of this site: malformed JSON, an unknown field, \
             or an invalid format, site, calibration or frame list",
        ),
        ReplayError::Frame(tick) => RequestError::new(
            ErrorCode::Rejected,
            format!("phone capture frame at tick {tick} has an invalid tick, pose or detection"),
        ),
        ReplayError::Command(e) => {
            RequestError::new(command_code(&e), format!("phone capture rejected: {e}"))
        }
    })?;
    let view = Review {
        store: authority.store().clone(),
    };
    Ok(Capture {
        positions,
        authority,
        stats,
        view,
    })
}

/// The state after every journal event at or before `tick`, clamped to the
/// authority's current tick.
fn review_at(authority: &Authority, tick: u64) -> Result<Review, RequestError> {
    let tick = tick.min(authority.store().tick());
    // The journal is in tick order: include every event at or before `tick`.
    let n = authority.journal().partition_point(|e| e.tick <= tick);
    let sequence = u64::try_from(n).unwrap_or(u64::MAX);
    let store = authority.replay_to(sequence).map_err(replay_error)?;
    Ok(Review { store })
}

/// Applies the journal events within the next `ticks` to the review.
fn review_step(authority: &Authority, r: &mut Review, ticks: u32) -> Result<Changes, RequestError> {
    let mut target = r.store.tick().saturating_add(u64::from(ticks));
    let from = usize::try_from(r.store.last_sequence()).unwrap_or(usize::MAX);
    let mut changes = Changes::default();
    let events = authority.journal().get(from..).unwrap_or(&[]);
    // Phone exposures can be separated by gaps. A positive step must
    // reach at least the next recorded tick or playback would stall.
    if let Some(next) = events.first() {
        target = target.max(next.tick);
    }
    for event in events {
        if event.tick > target {
            break;
        }
        changes.merge(r.store.apply(event).map_err(replay_error)?);
    }
    Ok(changes)
}

fn entity_detail(
    store: &SceneStore,
    id: &ObjectId,
    unresolved: &[Unresolved],
) -> Result<CoreEvent, RequestError> {
    let Some((revision, entity)) = store.entity(id) else {
        let code = match store.entity_slot(id) {
            Slot::Deleted { .. } => ErrorCode::Deleted,
            _ => ErrorCode::NotFound,
        };
        return Err(RequestError::new(code, format!("{id} is not in this view")));
    };
    Ok(CoreEvent::EntityDetail {
        detail: EntityDetailDto {
            entity: EntityDto::new(entity, revision, store.tick()),
            history: entity.history().map(FixDto::from).collect(),
            unresolved: unresolved
                .iter()
                .rev()
                .filter(|o| o.received_tick <= store.tick() && o.entity.as_ref() == Some(id))
                .take(16)
                .map(|o| UnresolvedDto {
                    acquired_tick: o.acquired_tick.into(),
                    received_tick: o.received_tick.into(),
                    source_id: o.image.track.source.clone(),
                    source_session: o.image.track.session,
                    local_track: o.image.track.local,
                    confidence_bp: o.image.confidence_bp,
                })
                .collect(),
        },
    })
}

fn hash_event(store: &SceneStore) -> CoreEvent {
    CoreEvent::StateHash {
        tick: store.tick().into(),
        sequence: store.last_sequence().into(),
        hash: format!("{:016x}", store.state_hash()),
    }
}

fn require_live(review: &Option<Review>) -> Result<(), RequestError> {
    if review.is_some() {
        return Err(RequestError::new(
            ErrorCode::WrongMode,
            "reviewing history is read-only; return to live first",
        ));
    }
    Ok(())
}

fn object_id(id: &str) -> Result<ObjectId, RequestError> {
    ObjectId::parse("id", id).map_err(invalid)
}

fn placed(at: &PlacedPointDto) -> Result<(ScenePoint, verimap_domain::Placement), RequestError> {
    let p = at.position;
    let position = ScenePoint::from_metres(p.x_m, p.y_m, p.z_m).map_err(invalid)?;
    Ok((position, at.placement.into()))
}

fn invalid(e: DomainError) -> RequestError {
    RequestError::new(ErrorCode::InvalidField, e.to_string())
}

fn command_code(e: &CommandError) -> ErrorCode {
    match e {
        CommandError::Invalid(_) => ErrorCode::InvalidField,
        CommandError::NotFound { .. } => ErrorCode::NotFound,
        CommandError::Deleted { .. } => ErrorCode::Deleted,
        CommandError::PreconditionFailed { .. } => ErrorCode::PreconditionFailed,
        CommandError::JournalFull { .. } | CommandError::SequenceExhausted => {
            ErrorCode::JournalFull
        }
        CommandError::NothingToChange
        | CommandError::IdSpaceExhausted
        | CommandError::Rejected(_) => ErrorCode::Rejected,
        CommandError::ChunkNotFound { .. } => ErrorCode::NotFound,
        CommandError::ChunkDeleted { .. } => ErrorCode::Deleted,
        CommandError::ChunkPreconditionFailed { .. } => ErrorCode::PreconditionFailed,
    }
}

fn command_error(e: CommandError) -> RequestError {
    RequestError::new(command_code(&e), e.to_string())
}

fn problem(e: &CommandError) -> ProblemDto {
    ProblemDto {
        code: command_code(e),
        message: e.to_string(),
    }
}

/// A committed journal that does not replay is a core bug.
fn replay_error(e: ApplyError) -> RequestError {
    RequestError::new(ErrorCode::Internal, format!("journal replay failed: {e}"))
}

fn view_store<'a>(live: &'a LocalSession, review: Option<&'a Review>) -> &'a SceneStore {
    review.map_or_else(|| live.authority().store(), |r| &r.store)
}

/// What a scene update describes: the demo session or an open capture.
struct Source<'a> {
    authority: &'a Authority,
    stats: IngestStatsDto,
    archive_objects: usize,
    /// Exposures in the capture, when this is one.
    capture: Option<&'a Capture>,
}

impl<'a> Source<'a> {
    fn demo(live: &'a LocalSession) -> Self {
        Self {
            authority: live.authority(),
            stats: stats(live),
            archive_objects: live.archive_objects(),
            capture: None,
        }
    }

    fn capture(capture: &'a Capture) -> Self {
        let s = capture.stats;
        Self {
            authority: &capture.authority,
            // A recording has no live adapters, queues or injected faults.
            stats: IngestStatsDto {
                queue_input_peak: 0,
                queue_input_limit: 0,
                queue_normalized_peak: 0,
                queue_normalized_limit: 0,
                queue_dropped: 0,
                queue_backpressure: 0,
                freshness_ticks: freshness(capture.authority.store()),
                camera_faults: 0.into(),
                pose_faults: 0.into(),
                pose_health: SourceHealthDto::Missing,
                detector_health: SourceHealthDto::Missing,
                received: s.received.into(),
                unresolved: s.unresolved.into(),
                accepted: s.accepted.into(),
                rejected: s.rejected.into(),
                duplicates: s.duplicates.into(),
                late: s.late.into(),
                poses: s.poses.into(),
            },
            // Captures cannot be exported as demo session files.
            archive_objects: 0,
            capture: Some(capture),
        }
    }
}

fn timeline(source: &Source, view: &SceneStore, reviewing: bool) -> TimelineDto {
    let authority = source.authority;
    let n = |v: usize| U64String(u64::try_from(v).unwrap_or(u64::MAX));
    TimelineDto {
        capture: source.capture.map(|capture| CaptureDto {
            camera: capture
                .positions
                .range(..=view.tick())
                .next_back()
                .map(|(_, point)| point.into()),
            frames: capture.stats.poses.into(),
            known_cells: n(known_cells(view)),
        }),
        mode: if reviewing {
            ViewModeDto::Review
        } else {
            ViewModeDto::Live
        },
        tick: view.tick().into(),
        sequence: view.last_sequence().into(),
        live_tick: authority.store().tick().into(),
        live_sequence: authority.store().last_sequence().into(),
        journal_events: n(authority.journal().len()),
        journal_limit: n(authority.journal_limit()),
        archive_objects: n(source.archive_objects),
        archive_object_limit: n(verimap_sim::ARCHIVE_OBJECT_LIMIT),
    }
}

/// Distinct observed square metres, observed-empty cells included.
fn known_cells(store: &SceneStore) -> usize {
    store
        .chunks()
        .flat_map(|(_, chunk)| chunk.cells())
        .filter(|cell| cell.is_known())
        .count()
}

/// Age of the freshest retained track, if any.
fn freshness(store: &SceneStore) -> Option<u32> {
    store
        .entities()
        .map(|(_, entity)| entity.latest().acquired_tick)
        .max()
        .map(|tick| u32::try_from(store.tick().saturating_sub(tick)).unwrap_or(u32::MAX))
}

fn stats(live: &LocalSession) -> IngestStatsDto {
    let s = live.stats();
    let queues = live.queue_stats();
    IngestStatsDto {
        queue_input_peak: queues.input_peak,
        queue_input_limit: LocalSession::INPUT_LIMIT,
        queue_normalized_peak: queues.normalized_peak,
        queue_normalized_limit: LocalSession::NORMALIZED_LIMIT,
        queue_dropped: queues.dropped,
        queue_backpressure: queues.backpressure,
        freshness_ticks: freshness(live.authority().store()),
        camera_faults: live.fault_counts().0.into(),
        pose_faults: live.fault_counts().1.into(),
        pose_health: live.pose_health().into(),
        detector_health: live.detector_health().into(),
        received: s.received.into(),
        unresolved: s.unresolved.into(),
        accepted: s.accepted.into(),
        rejected: s.rejected.into(),
        duplicates: s.duplicates.into(),
        late: s.late.into(),
        poses: s.poses.into(),
    }
}

/// The complete view of the demo session.
fn full_update(live: &LocalSession, review: Option<&Review>) -> SceneUpdateDto {
    let mut update = scene_update(
        Source::demo(live),
        view_store(live, review),
        review.is_some(),
        None,
    );
    update.depth_preview = review
        .is_none()
        .then(|| live.depth_preview().1.iter().map(Into::into).collect());
    update
}

/// The demo objects in `changes`, as they are now in the view.
fn delta_update(live: &LocalSession, review: Option<&Review>, changes: &Changes) -> SceneUpdateDto {
    scene_update(
        Source::demo(live),
        view_store(live, review),
        review.is_some(),
        Some(changes),
    )
}

/// The capture's view: complete, or only the objects in `changes`.
fn capture_update(capture: &Capture, changes: Option<&Changes>) -> SceneUpdateDto {
    scene_update(Source::capture(capture), &capture.view.store, true, changes)
}

/// The complete `store` without `changes`, otherwise the changed objects.
fn scene_update(
    source: Source,
    store: &SceneStore,
    reviewing: bool,
    changes: Option<&Changes>,
) -> SceneUpdateDto {
    let mut update = SceneUpdateDto {
        replace: changes.is_none(),
        depth_preview: None,
        timeline: timeline(&source, store, reviewing),
        stats: source.stats,
        entities: Vec::new(),
        removed_entities: Vec::new(),
        annotations: Vec::new(),
        removed_annotations: Vec::new(),
        chunks: Vec::new(),
        removed_chunks: Vec::new(),
        problem: None,
    };
    let Some(changes) = changes else {
        update.entities = store
            .entities()
            .map(|(r, e)| EntityDto::new(e, r, store.tick()))
            .collect();
        update.annotations = store
            .annotations()
            .map(|(r, a)| AnnotationDto::new(a, r))
            .collect();
        update.chunks = store.chunks().map(|(r, c)| ChunkDto::new(c, r)).collect();
        return update;
    };
    for id in &changes.chunks {
        match store.chunk(id) {
            Some((r, chunk)) => update.chunks.push(ChunkDto::new(chunk, r)),
            None => update.removed_chunks.push(chunk_key(*id)),
        }
    }
    for id in &changes.entities {
        match store.entity(id) {
            Some((r, e)) => update.entities.push(EntityDto::new(e, r, store.tick())),
            None => update.removed_entities.push(id.as_str().to_owned()),
        }
    }
    for id in &changes.annotations {
        match store.annotation(id) {
            Some((r, a)) => update.annotations.push(AnnotationDto::new(a, r)),
            None => update.removed_annotations.push(id.as_str().to_owned()),
        }
    }
    update
}

impl CoreSession {
    pub(crate) fn journal_since(&self, offset: usize) -> &[verimap_domain::CommittedEvent] {
        self.live
            .as_ref()
            .and_then(|live| live.authority().journal().get(offset..))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use verimap_domain::SiteFrame;
    use verimap_protocol::scene::FreshnessDto;

    fn hello(major: u16, minor: u16) -> String {
        format!(
            r#"{{"type":"hello","protocol":{{"major":{major},"minor":{minor}}},"ui_build":"test"}}"#
        )
    }

    fn event(json: &str) -> CoreEvent {
        serde_json::from_str(json).expect("core always emits a valid CoreEvent")
    }

    fn ready() -> CoreSession {
        let mut s = CoreSession::new();
        let out = s.handle_json(&hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor));
        assert!(matches!(event(&out), CoreEvent::Ready { .. }), "{out}");
        s
    }

    fn send(s: &mut CoreSession, json: &str) -> CoreEvent {
        event(&s.handle_json(json))
    }

    fn update(e: CoreEvent) -> SceneUpdateDto {
        match e {
            CoreEvent::Scene { update } => update,
            other => panic!("expected a scene update, got {other:?}"),
        }
    }

    fn error_code(e: CoreEvent) -> ErrorCode {
        match e {
            CoreEvent::Error { code, .. } => code,
            other => panic!("expected an error, got {other:?}"),
        }
    }

    fn state_hash(s: &mut CoreSession) -> String {
        match send(s, r#"{"type":"state_hash"}"#) {
            CoreEvent::StateHash { hash, .. } => hash,
            other => panic!("expected a hash, got {other:?}"),
        }
    }

    #[test]
    fn sustained_bursts_surface_pressure_drops_and_live_track_age() {
        let mut live = LocalSession::new(DEMO_SEED).unwrap();
        assert_eq!(stats(&live).freshness_ticks, None);
        live.set_faults(verimap_sim::Fault::Burst, verimap_sim::Fault::Burst);
        live.advance(1_200).ok().unwrap();
        let snapshot = stats(&live);
        assert_eq!(snapshot.queue_input_peak, snapshot.queue_input_limit);
        assert_eq!(
            snapshot.queue_normalized_peak,
            snapshot.queue_normalized_limit
        );
        assert!(snapshot.queue_backpressure > 0);
        assert!(snapshot.queue_dropped > 0);
        let age = snapshot.freshness_ticks.unwrap();
        live.advance(1).ok().unwrap();
        assert_eq!(stats(&live).freshness_ticks, Some(age + 1));
    }

    #[test]
    fn every_wire_fault_maps_to_the_corresponding_source_effect() {
        use verimap_sim::Fault;
        for (name, expected) in [
            ("off", Fault::Off),
            ("duplicate", Fault::Duplicate),
            ("reorder", Fault::Reorder),
            ("delay", Fault::Delay),
            ("missing", Fault::Missing),
            ("malformed", Fault::Malformed),
            ("burst", Fault::Burst),
            ("missing_transform", Fault::MissingTransform),
        ] {
            let request = format!(r#"{{"type":"advance","ticks":1,"camera_fault":"{name}"}}"#);
            let UiRequest::Advance {
                camera_fault,
                pose_fault,
                ..
            } = parse_request(&request).unwrap()
            else {
                panic!("expected advance");
            };
            assert_eq!(fault(camera_fault), expected);
            assert_eq!(fault(pose_fault), Fault::Off);
        }
        assert!(parse_request(r#"{"type":"advance","ticks":1,"pose_fault":"unknown"}"#).is_err());
    }

    #[test]
    fn replay_restores_held_reports_and_import_resets_faults() {
        let mut original = ready();
        let mut recovered = ready();
        let CoreEvent::SessionExport { archive } = original.handle(UiRequest::ExportSession {})
        else {
            panic!("expected clean archive");
        };
        let hold = r#"{"type":"advance","ticks":19,"camera_fault":"burst","pose_fault":"burst"}"#;
        let held = update(send(&mut original, hold));
        assert!(held.stats.camera_faults.0 > 0 && held.stats.pose_faults.0 > 0);
        assert_eq!(held.stats.accepted.0 + held.stats.poses.0, 0);

        // Worker recovery reapplies the durable JSON, then repeats hello.
        assert_eq!(update(send(&mut recovered, hold)), held);
        let hello = hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor);
        assert!(matches!(
            send(&mut recovered, &hello),
            CoreEvent::Ready { .. }
        ));
        let step = r#"{"type":"advance","ticks":1}"#;
        let drained = update(send(&mut recovered, step));
        assert_eq!(drained, update(send(&mut original, step)));
        assert!(drained.stats.accepted.0 > 0 && drained.stats.poses.0 > 0);
        assert_eq!(drained.stats.camera_faults, held.stats.camera_faults);
        assert_eq!(drained.stats.pose_faults, held.stats.pose_faults);
        assert_eq!(state_hash(&mut recovered), state_hash(&mut original));
        assert_eq!(
            error_code(recovered.handle(UiRequest::ExportSession {})),
            ErrorCode::Rejected
        );

        update(send(&mut recovered, hold));
        let reset = update(recovered.handle(UiRequest::ImportSession {
            archive,
            observations: true,
        }));
        assert_eq!(reset.stats.camera_faults.0 + reset.stats.pose_faults.0, 0);
        let clean = r#"{"type":"advance","ticks":20}"#;
        assert_eq!(
            update(send(&mut recovered, clean)),
            update(send(&mut ready(), clean))
        );
        assert!(matches!(
            recovered.handle(UiRequest::ExportSession {}),
            CoreEvent::SessionExport { .. }
        ));
    }

    #[test]
    fn depth_coalesces_and_does_not_leak_into_review() {
        let mut s = ready();
        let step = |s: &mut CoreSession, n| {
            update(send(s, &format!(r#"{{"type":"advance","ticks":{n}}}"#)))
        };
        assert!(step(&mut s, 9).depth_preview.is_none());
        let first = step(&mut s, 1).depth_preview.unwrap();
        assert_eq!(first.len(), 484);
        let last = step(&mut s, 30).depth_preview.unwrap();
        assert_eq!(last.len(), 484);
        assert_ne!(last, first);
        let review = update(send(&mut s, r#"{"type":"review","tick":"10"}"#));
        assert!(review.replace && review.depth_preview.is_none());
        let live = update(send(&mut s, r#"{"type":"go_live"}"#));
        assert_eq!(live.depth_preview, Some(last));
    }

    #[test]
    fn matching_hello_is_ready_with_valid_site_and_empty_scene() {
        let mut s = CoreSession::new();
        let out = s.handle_json(&hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor));
        let CoreEvent::Ready {
            protocol,
            site,
            session,
            scene,
            ..
        } = event(&out)
        else {
            panic!("expected ready, got {out}");
        };
        assert_eq!(protocol, PROTOCOL_VERSION);
        assert_eq!(s.negotiated(), Some(PROTOCOL_VERSION));
        // The site survives the wire and revalidates in the domain.
        let back = SiteFrame::try_from(&site).expect("site DTO revalidates");
        assert_eq!(Some(back), verimap_sim::demo_site().ok());
        assert_eq!(session.seed, U64String(DEMO_SEED));
        assert!(scene.replace && scene.entities.is_empty());
        assert_eq!(scene.timeline.mode, ViewModeDto::Live);
        assert_eq!(scene.timeline.tick, U64String(0));
    }

    #[test]
    fn mismatched_hello_is_incompatible_and_clears_negotiation() {
        let mut s = ready();
        let out = s.handle_json(&hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor + 1));
        assert!(
            matches!(event(&out), CoreEvent::Incompatible { .. }),
            "{out}"
        );
        assert_eq!(s.negotiated(), None);
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"advance","ticks":1}"#)),
            ErrorCode::HandshakeRequired
        );
    }

    #[test]
    fn requests_before_hello_are_refused() {
        let mut s = CoreSession::new();
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"advance","ticks":1}"#)),
            ErrorCode::HandshakeRequired
        );
    }

    #[test]
    fn malformed_request_is_an_error_event_and_changes_nothing() {
        let mut s = CoreSession::new();
        for bad in ["", "null", "{\"type\":\"hello\"}", "\u{0}"] {
            let out = s.handle_json(bad);
            assert!(
                matches!(
                    event(&out),
                    CoreEvent::Error {
                        code: ErrorCode::MalformedRequest,
                        ..
                    }
                ),
                "{bad:?} -> {out}"
            );
            assert_eq!(s.negotiated(), None);
        }
    }

    #[test]
    fn site_wire_format_is_stable() {
        let mut s = CoreSession::new();
        let out = s.handle_json(&hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor));
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["type"], "ready");
        assert_eq!(v["site"]["site_id"], "demo-site-alpha");
        assert_eq!(v["site"]["anchor"]["longitude_deg"], -98.35);
        assert_eq!(v["site"]["bounds"]["x"]["min_mm"], -100_000);
        assert_eq!(v["site"]["bounds"]["z"]["max_mm"], 80_000);
        assert_eq!(v["session"]["seed"], "1");
        assert_eq!(v["scene"]["timeline"]["live_sequence"], "0");
    }

    #[test]
    fn advancing_reveals_four_tracks_and_matches_the_native_fixture() {
        let mut s = ready();
        let mut seen = Vec::new();
        for _ in 0..3 {
            let u = update(send(&mut s, r#"{"type":"advance","ticks":100}"#));
            assert!(!u.replace && u.problem.is_none());
            seen.extend(u.entities.into_iter().map(|e| e.id));
        }
        seen.sort();
        seen.dedup();
        assert_eq!(seen, ["trk:1", "trk:2", "trk:3", "trk:4"]);
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../../fixtures/replay/demo-seed-1.json"))
                .unwrap();
        let at_300 = fixture["checkpoints"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["tick"] == 300)
            .unwrap();
        assert_eq!(state_hash(&mut s), at_300["state_hash"].as_str().unwrap());
    }

    #[test]
    fn correction_round_trip_and_kind_guards() {
        let mut s = ready();
        let draw = r#"{"type":"put_correction","at":{"x_m":-0.001,"y_m":1,"z_m":3}}"#;
        let first = update(send(&mut s, draw));
        let original = state_hash(&mut s);
        let patch = &first.annotations[0];
        assert_eq!(patch.position.x_mm, -1000);
        assert_eq!(patch.position.z_mm, 3000);
        let target = r#""target":{"id":"op:1","base_revision":"1"}"#;
        let edit = draw.replace(r#""at""#, &format!(r#"{target},"at""#));
        let path = r#"{"type":"put_path","label":"A","closed":true,"placement":"ground_plane","vertices":[{"x_m":0,"y_m":0,"z_m":0},{"x_m":2,"y_m":3,"z_m":0},{"x_m":3,"y_m":0,"z_m":0}]}"#;
        let marker = r#"{"type":"add_marker","label":"Gate","at":{"position":{"x_m":1,"y_m":2,"z_m":3},"placement":"operator_height"}}"#;
        for bad in [
            edit.clone(),
            edit.replace("op:1", "bad id"),
            draw.replace("-0.001", "200000"),
            path.replace("ground_plane", "operator_height"),
            path.replace(r#""label""#, &format!(r#"{target},"label""#)),
            marker.to_owned(),
        ] {
            assert!(matches!(send(&mut s, &bad), CoreEvent::Error { .. }));
        }
        assert_eq!(
            update(send(&mut s, &edit.replace("0.001", "1.001"))).annotations[0]
                .position
                .x_mm,
            -2000
        );
        assert_eq!(
            error_code(send(&mut s, &edit)),
            ErrorCode::PreconditionFailed
        );
        assert_ne!(original, state_hash(&mut s));
        update(send(&mut s, path));
        assert!(matches!(
            send(
                &mut s,
                &edit.replace("op:1", "op:2").replace(r#""1""#, r#""3""#)
            ),
            CoreEvent::Error { .. }
        ));
    }

    #[test]
    fn path_round_trip() {
        let mut s = ready();
        let draw = r#"{"type":"put_path","label":"A","closed":false,"placement":"ground_plane","vertices":[{"x_m":0,"y_m":0,"z_m":5},{"x_m":2,"y_m":3,"z_m":0}]}"#;
        let first = update(send(&mut s, draw));
        let a = &first.annotations[0];
        assert_eq!(a.vertices[0].z_mm, 0);
        let change = draw.replace(
            r#""label":"A""#,
            &format!(
                r#""label":"B","target":{{"id":"op:1","base_revision":"{}"}}"#,
                a.revision.0
            ),
        );
        for bad in [
            change.replace("op:1", "bad id"),
            draw.replace(r#""x_m":2"#, r#""x_m":200000"#),
        ] {
            assert_eq!(error_code(send(&mut s, &bad)), ErrorCode::InvalidField);
        }
        assert_eq!(update(send(&mut s, &change)).annotations[0].label, "B");
        assert_eq!(
            error_code(send(&mut s, &change)),
            ErrorCode::PreconditionFailed
        );
    }

    #[test]
    fn markers_are_validated_and_edits_need_the_current_revision() {
        let mut s = ready();
        let add = r#"{"type":"add_marker","label":"Gate","at":{"position":{"x_m":10.0004,"y_m":-5,"z_m":3},"placement":"ground_plane"}}"#;
        let u = update(send(&mut s, add));
        let [marker] = u.annotations.as_slice() else {
            panic!("one marker expected: {u:?}");
        };
        assert_eq!(marker.id, "op:1");
        assert_eq!(marker.position.x_mm, 10_000);
        assert_eq!(marker.position.z_mm, 0, "ground plane forces z = 0");
        let rev = marker.revision.0;

        let outside = r#"{"type":"add_marker","label":"Far","at":{"position":{"x_m":150,"y_m":0,"z_m":0},"placement":"ground_plane"}}"#;
        assert_eq!(error_code(send(&mut s, outside)), ErrorCode::Rejected);
        let bad_label = r#"{"type":"add_marker","label":"a\nb","at":{"position":{"x_m":1,"y_m":0,"z_m":0},"placement":"ground_plane"}}"#;
        assert_eq!(error_code(send(&mut s, bad_label)), ErrorCode::InvalidField);

        let edit = |label: &str, base: u64| {
            format!(
                r#"{{"type":"edit_marker","id":"op:1","base_revision":"{base}","label":"{label}"}}"#
            )
        };
        let u = update(send(&mut s, &edit("North gate", rev)));
        assert_eq!(u.annotations[0].label, "North gate");
        assert_eq!(
            error_code(send(&mut s, &edit("Stale", rev))),
            ErrorCode::PreconditionFailed
        );
        let rev = u.annotations[0].revision.0;
        let del = format!(r#"{{"type":"delete_annotation","id":"op:1","base_revision":"{rev}"}}"#);
        let u = update(send(&mut s, &del));
        assert_eq!(u.removed_annotations, ["op:1"]);
        assert_eq!(error_code(send(&mut s, &del)), ErrorCode::Deleted);
        assert_eq!(
            error_code(send(
                &mut s,
                r#"{"type":"delete_annotation","id":"nope","base_revision":"1"}"#
            )),
            ErrorCode::InvalidField
        );
    }

    #[test]
    fn undo_is_live_only_and_replays_the_compensation() {
        let mut s = ready();
        let add = r#"{"type":"add_marker","label":"Gate","at":{"position":{"x_m":1,"y_m":2,"z_m":0},"placement":"ground_plane"}}"#;
        update(send(&mut s, add));
        let undo = r#"{"type":"undo_annotation","id":"op:1","base_revision":"1"}"#;
        let u = update(send(&mut s, undo));
        assert_eq!(u.removed_annotations, ["op:1"]);
        assert_eq!(
            error_code(send(&mut s, undo)),
            ErrorCode::PreconditionFailed
        );
        let hash = state_hash(&mut s);
        update(send(&mut s, r#"{"type":"review","tick":"0"}"#));
        assert_eq!(error_code(send(&mut s, undo)), ErrorCode::WrongMode);
        assert_eq!(state_hash(&mut s), hash);
    }

    #[test]
    fn review_replays_history_without_touching_live_state() {
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":100}"#));
        update(send(&mut s, r#"{"type":"advance","ticks":100}"#));
        let live_hash = state_hash(&mut s);

        let u = update(send(&mut s, r#"{"type":"review","tick":"100"}"#));
        assert!(u.replace);
        assert_eq!(u.timeline.mode, ViewModeDto::Review);
        assert_eq!(u.timeline.tick, U64String(100));
        assert_eq!(u.timeline.live_tick, U64String(200));
        let at_100 = state_hash(&mut s);
        assert_ne!(at_100, live_hash);

        // Read-only while reviewing.
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"advance","ticks":1}"#)),
            ErrorCode::WrongMode
        );
        // Stepping forward through the journal reaches the live state.
        for _ in 0..2 {
            update(send(&mut s, r#"{"type":"review_step","ticks":60}"#));
        }
        let u = update(send(&mut s, r#"{"type":"review_step","ticks":60}"#));
        assert_eq!(u.timeline.tick, U64String(200));
        assert_eq!(state_hash(&mut s), live_hash);
        // Reviewing the same tick twice gives the same state.
        update(send(&mut s, r#"{"type":"review","tick":"100"}"#));
        assert_eq!(state_hash(&mut s), at_100);
        // A tick beyond live is clamped to live.
        let u = update(send(
            &mut s,
            r#"{"type":"review","tick":"18446744073709551615"}"#,
        ));
        assert_eq!(u.timeline.tick, U64String(200));

        let u = update(send(&mut s, r#"{"type":"go_live"}"#));
        assert_eq!(u.timeline.mode, ViewModeDto::Live);
        assert_eq!(state_hash(&mut s), live_hash);
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"review_step","ticks":1}"#)),
            ErrorCode::WrongMode
        );
    }

    #[test]
    fn unresolved_history_respects_delivery_without_changing_the_fix() {
        let mut s = ready();
        let stats = update(send(&mut s, r#"{"type":"advance","ticks":80}"#)).stats;
        // Image-only reports and poses are counted as received, not dropped.
        assert!(stats.unresolved.0 > 0);
        assert!(stats.poses.0 > 0);
        assert_eq!(
            stats.received.0,
            stats.accepted.0
                + stats.duplicates.0
                + stats.late.0
                + stats.rejected.0
                + stats.unresolved.0
                + stats.poses.0
        );
        let mut found = None;
        for id in ["trk:1", "trk:2", "trk:3", "trk:4"] {
            let CoreEvent::EntityDetail { detail } = send(
                &mut s,
                &format!(r#"{{"type":"inspect_entity","id":"{id}"}}"#),
            ) else {
                panic!("missing detail")
            };
            if let Some(report) = detail.unresolved.first() {
                assert_eq!(report.source_id, verimap_sim::DETECTOR_SOURCE_ID);
                assert!(
                    detail
                        .history
                        .iter()
                        .all(|fix| fix.acquired_tick != report.acquired_tick)
                );
                found = Some((
                    id.to_owned(),
                    report.received_tick.0,
                    report.acquired_tick.0,
                ));
                break;
            }
        }
        let (id, received, acquired) = found.expect("a bound unresolved report");
        assert!(received > 0);
        let before = received - 1;
        update(send(
            &mut s,
            &format!(r#"{{"type":"review","tick":"{before}"}}"#),
        ));
        match send(
            &mut s,
            &format!(r#"{{"type":"inspect_entity","id":"{id}"}}"#),
        ) {
            CoreEvent::EntityDetail { detail } => {
                assert!(
                    detail
                        .unresolved
                        .iter()
                        .all(|o| o.received_tick.0 <= before)
                );
                assert!(
                    detail
                        .unresolved
                        .iter()
                        .all(|o| o.acquired_tick.0 != acquired || o.received_tick.0 != received)
                );
            }
            CoreEvent::Error { .. } => {}
            other => panic!("unexpected review inspect: {other:?}"),
        }
    }

    #[test]
    fn inspect_returns_history_and_freshness_follows_the_view_clock() {
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":50}"#));
        let CoreEvent::EntityDetail { detail } =
            send(&mut s, r#"{"type":"inspect_entity","id":"trk:1"}"#)
        else {
            panic!("expected detail");
        };
        assert_eq!(detail.entity.id, "trk:1");
        assert!(!detail.history.is_empty() && detail.history.len() <= 16);
        assert_eq!(detail.entity.freshness, FreshnessDto::Active);
        assert_eq!(detail.entity.sigma_mm, 1_500);
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"inspect_entity","id":"trk:99"}"#)),
            ErrorCode::NotFound
        );
    }

    #[test]
    fn removing_a_track_updates_the_view_and_blocks_inspection() {
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":20}"#));
        let CoreEvent::EntityDetail { detail } =
            send(&mut s, r#"{"type":"inspect_entity","id":"trk:1"}"#)
        else {
            panic!("expected detail");
        };
        let rev = detail.entity.revision.0;
        let del = format!(r#"{{"type":"remove_entity","id":"trk:1","base_revision":"{rev}"}}"#);
        let u = update(send(&mut s, &del));
        assert_eq!(u.removed_entities, ["trk:1"]);
        assert_eq!(error_code(send(&mut s, &del)), ErrorCode::Deleted);
        assert_eq!(
            error_code(send(&mut s, r#"{"type":"inspect_entity","id":"trk:1"}"#)),
            ErrorCode::Deleted
        );
        assert_eq!(
            error_code(send(
                &mut s,
                r#"{"type":"delete_annotation","id":"op:9","base_revision":"1"}"#
            )),
            ErrorCode::NotFound
        );
        // A replacing view includes annotations that were placed first.
        update(send(
            &mut s,
            r#"{"type":"add_marker","label":"Gate","at":{"position":{"x_m":1,"y_m":2,"z_m":0},"placement":"ground_plane"}}"#,
        ));
        let u = update(send(&mut s, r#"{"type":"review","tick":"0"}"#));
        assert!(u.replace);
        assert!(u.annotations.is_empty());
        let u = update(send(&mut s, r#"{"type":"go_live"}"#));
        assert_eq!(u.annotations.len(), 1);
    }

    #[test]
    fn import_replaces_only_after_success() {
        let mut s = ready();
        s.live = Some(LocalSession::new(99).unwrap());
        assert_eq!(
            error_code(s.handle(UiRequest::ExportSession {})),
            ErrorCode::Rejected
        );
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":50}"#));
        let live = state_hash(&mut s);
        let CoreEvent::SessionExport { archive } = s.handle(UiRequest::ExportSession {}) else {
            panic!()
        };
        update(send(&mut s, r#"{"type":"review","tick":"10"}"#));
        let before = state_hash(&mut s);
        for observations in [true, false] {
            let bad = archive.trim_end().to_owned();
            assert_eq!(
                error_code(s.handle(UiRequest::ImportSession {
                    archive: bad,
                    observations
                })),
                ErrorCode::Rejected
            );
            assert_eq!(state_hash(&mut s), before);
            assert_eq!(s.live.as_ref().unwrap().export_demo().unwrap(), archive);
        }
        let u = update(s.handle(UiRequest::ImportSession {
            archive,
            observations: true,
        }));
        assert!(u.replace);
        assert_eq!(u.timeline.mode, ViewModeDto::Live);
        assert_eq!(u.timeline.archive_object_limit.0, 4096);
        let objects = s.live.as_ref().unwrap().archive_objects();
        assert_eq!(
            u.timeline.archive_objects.0,
            u64::try_from(objects).unwrap()
        );
        assert_eq!(state_hash(&mut s), live);
    }

    #[test]
    fn error_mapping_covers_every_command_failure() {
        use verimap_domain::{ApplyError, ChunkId, CommandError, ObjectId};
        let id = ObjectId::parse("id", "op:1").unwrap();
        let chunk = ChunkId::new(0, -1).unwrap();
        let samples = [
            CommandError::Invalid(verimap_domain::DomainError::NonFinite { field: "z" }),
            CommandError::NotFound { id: id.clone() },
            CommandError::Deleted { id: id.clone() },
            CommandError::PreconditionFailed {
                id: id.clone(),
                base_revision: 1,
                current: 2,
            },
            CommandError::NothingToChange,
            CommandError::JournalFull { limit: 4 },
            CommandError::SequenceExhausted,
            CommandError::IdSpaceExhausted,
            CommandError::Rejected(ApplyError::ProvenanceMismatch),
            CommandError::ChunkNotFound { id: chunk },
            CommandError::ChunkDeleted { id: chunk },
            CommandError::ChunkPreconditionFailed {
                id: chunk,
                base_revision: 1,
                current: 2,
            },
        ];
        for e in samples {
            let mapped = command_error(e.clone());
            assert_eq!(mapped.code, command_code(&e));
            assert!(!mapped.message.is_empty());
            let problem = problem(&e);
            assert_eq!(problem.code, mapped.code);
        }
        let mut session = verimap_sim::LocalSession::new(1).unwrap();
        let chunk = verimap_domain::SurfaceChunk::from_cells(
            chunk,
            verimap_domain::SCENE_FRAME,
            &vec![verimap_domain::Cell::unknown(); verimap_domain::CELL_COUNT],
        )
        .unwrap();
        session
            .authority_mut()
            .submit(verimap_domain::Command::ReplaceChunk {
                chunk: chunk.clone(),
            })
            .unwrap();
        let mut changes = Changes::default();
        changes.chunks.insert(chunk.id());
        let update = delta_update(&session, None, &changes);
        assert_eq!(update.chunks.len(), 1);
        assert!(update.removed_chunks.is_empty());
        session
            .authority_mut()
            .submit(verimap_domain::Command::DeleteChunk {
                id: chunk.id(),
                base_revision: 1,
            })
            .unwrap();
        let update = delta_update(&session, None, &changes);
        assert!(update.chunks.is_empty());
        assert_eq!(update.removed_chunks, vec![chunk_key(chunk.id())]);

        let replayed = replay_error(ApplyError::SequenceExhausted);
        assert_eq!(replayed.code, ErrorCode::Internal);
        assert!(replayed.message.contains("replay"));

        let mut live = LocalSession::new(1).unwrap();
        let mut review = None;
        let unexpected = handle_negotiated(
            &mut live,
            &mut review,
            UiRequest::Hello {
                protocol: PROTOCOL_VERSION,
                ui_build: "test".into(),
            },
        )
        .unwrap_err();
        assert_eq!(unexpected.code, ErrorCode::Internal);
    }

    const PHONE: &str = include_str!("../../../fixtures/replay/phone-v1.json");

    fn open(s: &mut CoreSession, capture: &str) -> CoreEvent {
        s.handle(UiRequest::OpenCapture {
            capture: capture.to_owned(),
        })
    }

    fn phone_edited(pointer: &str, value: serde_json::Value) -> String {
        let mut json: serde_json::Value = serde_json::from_str(PHONE).unwrap();
        *json.pointer_mut(pointer).unwrap() = value;
        json.to_string()
    }

    fn capture(cells: u64, east: i64) -> Option<CaptureDto> {
        Some(CaptureDto {
            camera: Some((&ScenePoint::new(east, 1500, 4000).unwrap()).into()),
            frames: 3.into(),
            known_cells: cells.into(),
        })
    }

    #[test]
    fn a_phone_capture_replays_in_isolation_and_returns_to_the_demo() {
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":5}"#));
        let demo_events = s.journal_since(0).to_vec();
        let demo_hash = state_hash(&mut s);

        let opened = update(open(&mut s, PHONE));
        assert!(opened.replace);
        assert_eq!(opened.timeline.mode, ViewModeDto::Review);
        assert_eq!(opened.timeline.capture, capture(3, 1500));
        assert_eq!(opened.timeline.tick.0, 4);
        assert_eq!(opened.timeline.live_tick.0, 4);
        assert_eq!(opened.timeline.journal_events.0, 8);
        assert_eq!(opened.timeline.archive_objects.0, 0);
        assert_eq!((opened.entities.len(), opened.chunks.len()), (2, 2));
        assert_eq!(opened.depth_preview, None);
        assert_eq!(opened.stats.poses.0, 3);
        assert_eq!(opened.stats.unresolved.0, 1);
        assert_eq!(opened.stats.pose_health, SourceHealthDto::Missing);
        assert_eq!(opened.stats.freshness_ticks, Some(2));
        assert_eq!(state_hash(&mut s), "ce8301a71f179380");
        // The demo journal, and therefore its durable prefix, is untouched.
        assert_eq!(s.journal_since(0), demo_events.as_slice());

        for refused in [
            r#"{"type":"advance","ticks":1}"#,
            r#"{"type":"add_marker","label":"M","at":{"position":{"x_m":0,"y_m":0,"z_m":0},"placement":"ground_plane"}}"#,
            r#"{"type":"export_session"}"#,
            r#"{"type":"import_session","archive":"","observations":false}"#,
        ] {
            assert_eq!(error_code(send(&mut s, refused)), ErrorCode::WrongMode);
        }

        // Scrub to the first exposure: the journal prefix through sequence 3.
        let first = update(send(&mut s, r#"{"type":"review","tick":"1"}"#));
        assert!(first.replace);
        assert_eq!(first.timeline.sequence.0, 3);
        assert_eq!(first.timeline.capture, capture(1, -500));
        assert_eq!((first.entities.len(), first.chunks.len()), (1, 1));
        let car = first.entities[0].id.clone();

        let stepped = update(send(&mut s, r#"{"type":"review_step","ticks":100}"#));
        assert!(!stepped.replace);
        assert_eq!(stepped.timeline.tick.0, 4);
        assert_eq!(stepped.timeline.capture, capture(3, 1500));
        assert_eq!(stepped.entities.len(), 2);
        assert_eq!(stepped.chunks.len(), 1);

        let inspect = format!(r#"{{"type":"inspect_entity","id":"{car}"}}"#);
        match send(&mut s, &inspect) {
            CoreEvent::EntityDetail { detail } => {
                assert_eq!(detail.history.len(), 2);
                assert!(detail.unresolved.is_empty());
            }
            other => panic!("expected detail, got {other:?}"),
        }
        let missing = r#"{"type":"inspect_entity","id":"trk:99"}"#;
        assert_eq!(error_code(send(&mut s, missing)), ErrorCode::NotFound);

        update(send(&mut s, r#"{"type":"review","tick":"0"}"#));
        let end = update(send(&mut s, r#"{"type":"go_live"}"#));
        assert_eq!(end.timeline.mode, ViewModeDto::Review);
        assert_eq!(end.timeline.capture, capture(3, 1500));
        assert_eq!(state_hash(&mut s), "ce8301a71f179380");

        let gap = update(send(&mut s, r#"{"type":"review","tick":"3"}"#));
        assert_eq!(gap.timeline.tick.0, 2);
        assert_eq!(gap.timeline.capture, capture(3, 500));
        let next = update(send(&mut s, r#"{"type":"review_step","ticks":1}"#));
        assert_eq!(next.timeline.tick.0, 4);
        let at_end = update(send(&mut s, r#"{"type":"review_step","ticks":1}"#));
        assert_eq!(at_end.timeline, next.timeline);
        let back = update(send(&mut s, r#"{"type":"close_capture"}"#));
        assert!(back.replace);
        assert_eq!(back.timeline.capture, None);
        assert_eq!(back.timeline.mode, ViewModeDto::Live);
        assert_eq!(state_hash(&mut s), demo_hash);
        let again = send(&mut s, r#"{"type":"close_capture"}"#);
        assert_eq!(error_code(again), ErrorCode::WrongMode);
    }

    #[test]
    fn closing_a_capture_restores_the_demo_review_and_hello_discards_it() {
        let mut s = ready();
        update(send(&mut s, r#"{"type":"advance","ticks":3}"#));
        update(send(&mut s, r#"{"type":"review","tick":"1"}"#));
        update(open(&mut s, PHONE));
        let back = update(send(&mut s, r#"{"type":"close_capture"}"#));
        assert_eq!(back.timeline.mode, ViewModeDto::Review);
        assert_eq!(back.timeline.tick.0, 1);

        update(open(&mut s, PHONE));
        let hello = hello(PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor);
        assert!(matches!(send(&mut s, &hello), CoreEvent::Ready { .. }));
        let u = update(send(&mut s, r#"{"type":"go_live"}"#));
        assert_eq!(u.timeline.capture, None);
    }

    #[test]
    fn malformed_and_oversized_captures_are_refused_without_changing_the_view() {
        let mut s = CoreSession::new();
        let refused = open(&mut s, PHONE);
        assert_eq!(error_code(refused), ErrorCode::HandshakeRequired);
        let mut s = ready();
        let demo = state_hash(&mut s);
        let too_large = " ".repeat(verimap_sim::phone::MAX_BYTES + 1);
        for (input, code) in [
            (too_large, ErrorCode::RequestTooLarge),
            ("{".to_owned(), ErrorCode::Rejected),
            (
                phone_edited("/site", "elsewhere".into()),
                ErrorCode::Rejected,
            ),
            (
                phone_edited("/frames/1/tick", 1.into()),
                ErrorCode::Rejected,
            ),
            (
                phone_edited("/frames/1/surface/0/occupancy_bp", 10001.into()),
                ErrorCode::InvalidField,
            ),
        ] {
            match open(&mut s, &input) {
                CoreEvent::Error { code: got, message } => {
                    assert_eq!(got, code);
                    assert!(
                        message.contains("phone") || message.contains("MiB"),
                        "{message}"
                    );
                }
                other => panic!("expected an error, got {other:?}"),
            }
            assert_eq!(state_hash(&mut s), demo);
        }
        // Over the small-request path the same validation applies.
        let small = r#"{"type":"open_capture","capture":"{}"}"#;
        assert_eq!(error_code(send(&mut s, small)), ErrorCode::Rejected);

        // A failed replacement keeps the capture already open.
        update(open(&mut s, PHONE));
        assert_eq!(error_code(open(&mut s, "[]")), ErrorCode::Rejected);
        assert_eq!(state_hash(&mut s), "ce8301a71f179380");

        let live = s.live.as_mut().unwrap();
        let unexpected = handle_negotiated(live, &mut None, UiRequest::CloseCapture {});
        assert_eq!(unexpected.unwrap_err().code, ErrorCode::Internal);
    }
}
