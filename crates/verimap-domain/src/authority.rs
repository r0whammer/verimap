//! The authority: turns commands into committed events and keeps the
//! journal. There is exactly one authority per session; in local mode it
//! lives in the browser worker (or the CLI).

use verimap_kernel::{Slot, base_revision_matches, next_sequence};

use crate::{
    Annotation, ApplyError, Changes, ChunkId, CommittedEvent, DomainError, EntityClass,
    EventPayload, ObjectId, ObservationRef, Placement, Provenance, ScenePoint, SceneStore,
    SiteFrame, SurfaceChunk, TrackFix,
};

/// Which track an observation belongs to, as the estimator decided.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackTarget {
    /// Start a new track; the authority allocates its ID.
    New,
    /// Update this existing track.
    Existing(ObjectId),
}

/// A requested change. Commands are proposals: the authority validates each
/// one fully, then either commits exactly one event or changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Advance the scene clock to `to_tick`.
    AdvanceClock {
        /// New scene time, in ticks; must be later than the current tick.
        to_tick: u64,
    },
    /// Record an accepted observation on a track.
    ObserveEntity {
        /// Track to update or create.
        target: TrackTarget,
        /// Observed class.
        class: EntityClass,
        /// The fix.
        fix: TrackFix,
        /// Source observation.
        source: ObservationRef,
    },
    /// Delete a track explicitly, if it is unchanged since `base_revision`.
    RemoveEntity {
        /// Track ID.
        id: ObjectId,
        /// Revision the operator saw.
        base_revision: u64,
    },
    /// Compensate one annotation revision, leaving all other objects intact.
    UndoAnnotation {
        /// Original annotation ID.
        id: ObjectId,
        /// Sequence of the edit to compensate.
        base_revision: u64,
    },
    /// Place a new marker; the authority allocates its ID.
    AddMarker {
        /// Display label.
        label: String,
        /// Position; its height follows `placement`.
        position: ScenePoint,
        /// Where the height came from.
        placement: Placement,
    },
    /// Change a marker's label and/or position, if it is unchanged since
    /// `base_revision`.
    EditMarker {
        /// Annotation ID.
        id: ObjectId,
        /// Revision the operator saw.
        base_revision: u64,
        /// New label, if changing.
        label: Option<String>,
        /// New position and placement, if moving.
        position: Option<(ScenePoint, Placement)>,
    },
    /// Create or revise an operator surface correction.
    PutCorrection {
        /// Existing ID and revision for replacement.
        target: Option<(ObjectId, u64)>,
        /// Selected ground cell and explicitly specified height.
        at: ScenePoint,
    },
    /// Create or replace an operator path on the ground plane.
    PutPath {
        /// Existing ID and revision, absent for creation.
        target: Option<(ObjectId, u64)>,
        /// Display label.
        label: String,
        /// Ordered points.
        vertices: Vec<ScenePoint>,
        /// Polygon if true, line otherwise.
        closed: bool,
    },
    /// Delete an annotation, if it is unchanged since `base_revision`.
    DeleteAnnotation {
        /// Annotation ID.
        id: ObjectId,
        /// Revision the operator saw.
        base_revision: u64,
    },
    /// Replace one surface chunk in full. The chunk is validated before
    /// anything is journaled.
    ReplaceChunk {
        /// Validated chunk. Built with [`SurfaceChunk::from_cells`], which
        /// rejects a bad cell without producing a partial chunk.
        chunk: SurfaceChunk,
    },
    /// Replace a chunk from a sensor-derived surface product.
    ObserveChunk {
        /// Complete validated replacement.
        chunk: SurfaceChunk,
        /// Observation supporting this replacement.
        source: ObservationRef,
    },
    /// Delete a chunk, if it is unchanged since `base_revision`.
    DeleteChunk {
        /// Chunk id.
        id: ChunkId,
        /// Revision the operator saw.
        base_revision: u64,
    },
}

/// Why a command was not committed. Nothing changes when `submit` fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// A value failed validation.
    Invalid(DomainError),
    /// No object with this ID exists in the epoch.
    NotFound {
        /// Object ID.
        id: ObjectId,
    },
    /// The object was deleted.
    Deleted {
        /// Object ID.
        id: ObjectId,
    },
    /// The object changed since the revision the edit was based on.
    PreconditionFailed {
        /// Object ID.
        id: ObjectId,
        /// Revision the edit was based on.
        base_revision: u64,
        /// The object's current revision.
        current: u64,
    },
    /// An edit that changes nothing.
    NothingToChange,
    /// The journal reached its configured limit; no further event can be
    /// recorded in this session.
    JournalFull {
        /// The limit, in events.
        limit: usize,
    },
    /// The authority sequence is exhausted for this epoch.
    SequenceExhausted,
    /// No free ID in the namespace (cannot happen below `usize::MAX` objects).
    IdSpaceExhausted,
    /// The reducer refused the event.
    Rejected(ApplyError),
    /// No chunk with this id exists in the epoch.
    ChunkNotFound {
        /// Chunk id.
        id: ChunkId,
    },
    /// The chunk was deleted.
    ChunkDeleted {
        /// Chunk id.
        id: ChunkId,
    },
    /// The chunk changed since the revision the edit was based on.
    ChunkPreconditionFailed {
        /// Chunk id.
        id: ChunkId,
        /// Revision the edit was based on.
        base_revision: u64,
        /// The chunk's current revision.
        current: u64,
    },
}

impl core::fmt::Display for CommandError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Invalid(e) => write!(f, "{e}"),
            Self::NotFound { id } => write!(f, "{id} does not exist"),
            Self::Deleted { id } => write!(f, "{id} was deleted"),
            Self::PreconditionFailed {
                id,
                base_revision,
                current,
            } => write!(
                f,
                "{id} changed since revision {base_revision} (now {current}); reload and retry"
            ),
            Self::NothingToChange => write!(f, "the edit changes nothing"),
            Self::JournalFull { limit } => write!(
                f,
                "the session journal is full ({limit} events); start a new session to continue"
            ),
            Self::SequenceExhausted => write!(f, "the event sequence is exhausted"),
            Self::IdSpaceExhausted => write!(f, "no free object ID"),
            Self::Rejected(e) => write!(f, "{e}"),
            Self::ChunkNotFound { id } => write!(f, "chunk {},{} does not exist", id.ix(), id.iy()),
            Self::ChunkDeleted { id } => write!(f, "chunk {},{} was deleted", id.ix(), id.iy()),
            Self::ChunkPreconditionFailed {
                id,
                base_revision,
                current,
            } => write!(
                f,
                "chunk {},{} changed since revision {base_revision} (now {current})",
                id.ix(),
                id.iy()
            ),
        }
    }
}

impl std::error::Error for CommandError {}

/// Why [`Authority::restore`] could not rebuild a journal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// The journal has more events than the configured limit.
    JournalFull {
        /// The limit, in events.
        limit: usize,
    },
    /// The reducer refused a recorded event.
    Rejected {
        /// Sequence of the refused event, as recorded.
        sequence: u64,
        /// Why it was refused.
        error: ApplyError,
    },
    /// The checkpoint sequence is past the recorded journal.
    CheckpointAhead {
        /// Checkpoint sequence.
        sequence: u64,
        /// Last recorded event, or 0 when the journal is empty.
        journal: u64,
    },
}

impl core::fmt::Display for RestoreError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::JournalFull { limit } => {
                write!(f, "the journal is longer than the limit ({limit} events)")
            }
            Self::Rejected { sequence, error } => {
                write!(f, "recorded event {sequence} does not apply: {error}")
            }
            Self::CheckpointAhead { sequence, journal } => write!(
                f,
                "checkpoint sequence {sequence} is ahead of the journal ({journal})"
            ),
        }
    }
}

impl std::error::Error for RestoreError {}

impl From<DomainError> for CommandError {
    fn from(e: DomainError) -> Self {
        Self::Invalid(e)
    }
}

// Private, session-local cache. SceneStore owns epoch, sequence, tick,
// site and every record (including tombstones and observation histories).
// The event schema also versions reducer semantics.
const CHECKPOINT_SCHEMA: u16 = 1;
const MAX_CHECKPOINTS: usize = 16;

#[derive(Debug, Clone)]
struct Checkpoint {
    schema: u16,
    reducer: u16,
    state: SceneStore,
}

/// The single writer of a session: the store and its committed journal.
#[derive(Debug, Clone)]
pub struct Authority {
    store: SceneStore,
    journal: Vec<CommittedEvent>,
    journal_limit: usize,
    checkpoints: Vec<Checkpoint>,
    interval: u64,
}

/// ID namespace of tracks created by the baseline tracker.
pub const TRACK_NAMESPACE: &str = "trk";
/// ID namespace of operator annotations.
pub const OPERATOR_NAMESPACE: &str = "op";

impl Authority {
    /// Default journal bound: about 4 hours of the demo scenario.
    pub const DEFAULT_JOURNAL_LIMIT: usize = 200_000;

    /// A new session at tick 0 with an empty journal.
    pub fn new(site: SiteFrame, epoch: u32, journal_limit: usize) -> Self {
        Self {
            store: SceneStore::new(site, epoch),
            journal: Vec::new(),
            journal_limit,
            checkpoints: Vec::new(),
            interval: 256,
        }
    }

    /// Current live state.
    pub fn store(&self) -> &SceneStore {
        &self.store
    }

    /// Every committed event, in sequence.
    pub fn journal(&self) -> &[CommittedEvent] {
        &self.journal
    }

    /// The configured journal bound, in events.
    pub fn journal_limit(&self) -> usize {
        self.journal_limit
    }

    /// Validates `command`, commits one event, and applies it, or changes
    /// nothing and returns why.
    pub fn submit(&mut self, command: Command) -> Result<Changes, CommandError> {
        if self.journal.len() >= self.journal_limit {
            return Err(CommandError::JournalFull {
                limit: self.journal_limit,
            });
        }
        let sequence = next_sequence(self.store.last_sequence())
            .map_err(|_| CommandError::SequenceExhausted)?;
        let store = &self.store;
        let tick = store.tick();
        let (tick, provenance, payload) = match command {
            Command::UndoAnnotation { id, base_revision } => {
                let slot = store.annotation_slot(&id);
                // A deletion is compensated by a copy, because a restored
                // copy cannot change its source tombstone. The store records
                // each restored deletion, so this holds after replay too.
                let deletion = match slot {
                    Slot::Deleted { revision } if revision != base_revision => {
                        return Err(CommandError::PreconditionFailed {
                            id,
                            base_revision,
                            current: revision,
                        });
                    }
                    Slot::Deleted { .. } if store.is_restored(&id) => {
                        return Err(CommandError::NothingToChange);
                    }
                    Slot::Deleted { revision } => Some(revision),
                    _ => {
                        check_base(&id, slot, base_revision)?;
                        None
                    }
                };
                // Every put or restore contains the complete validated
                // annotation. Skip the target revision and unrelated events,
                // including sensors.
                let previous = self
                    .journal
                    .iter()
                    .rev()
                    .filter(|event| event.sequence < base_revision)
                    .find_map(|event| match &event.payload {
                        EventPayload::AnnotationPut { annotation }
                        | EventPayload::AnnotationRestored { annotation, .. }
                            if annotation.id() == &id =>
                        {
                            Some(annotation.clone())
                        }
                        _ => None,
                    });
                // A deleted annotation always has an earlier put, so a
                // deletion never reaches the last arm.
                let payload = match (previous, deletion) {
                    (Some(annotation), Some(deletion)) => {
                        let fresh =
                            allocate(OPERATOR_NAMESPACE, store.annotation_record_count(), |id| {
                                store.annotation_slot(id)
                            })?;
                        EventPayload::AnnotationRestored {
                            annotation: annotation.with_id(fresh),
                            from: id,
                            deletion,
                        }
                    }
                    (Some(annotation), None) => EventPayload::AnnotationPut { annotation },
                    (None, _) => EventPayload::AnnotationDeleted { id },
                };
                (tick, Provenance::Operator, payload)
            }
            Command::AdvanceClock { to_tick } => (
                to_tick,
                Provenance::Clock,
                EventPayload::ClockAdvanced { to_tick },
            ),
            Command::ObserveEntity {
                target,
                class,
                fix,
                source,
            } => {
                let id = match target {
                    TrackTarget::New => {
                        allocate(TRACK_NAMESPACE, store.entity_record_count(), |id| {
                            store.entity_slot(id)
                        })?
                    }
                    TrackTarget::Existing(id) => id,
                };
                (
                    tick,
                    Provenance::Observation(source),
                    EventPayload::EntityObserved { id, class, fix },
                )
            }
            Command::RemoveEntity { id, base_revision } => {
                check_base(&id, store.entity_slot(&id), base_revision)?;
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::EntityRemoved { id },
                )
            }
            Command::PutCorrection { target, at } => {
                let id = if let Some((id, base)) = target {
                    check_base(&id, store.annotation_slot(&id), base)?;
                    id
                } else {
                    allocate(OPERATOR_NAMESPACE, store.annotation_record_count(), |id| {
                        store.annotation_slot(id)
                    })?
                };
                let annotation = Annotation::correction(id, at)?;
                if let Some((_, old)) = store.annotation(annotation.id()) {
                    if old.placement() != Placement::OperatorHeight {
                        return Err(DomainError::OutOfRange {
                            field: "annotation kind",
                        }
                        .into());
                    }
                    if old == &annotation {
                        return Err(CommandError::NothingToChange);
                    }
                }
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::AnnotationPut { annotation },
                )
            }
            Command::PutPath {
                target,
                label,
                vertices,
                closed,
            } => {
                let id = if let Some((id, base)) = target {
                    check_base(&id, store.annotation_slot(&id), base)?;
                    id
                } else {
                    allocate(OPERATOR_NAMESPACE, store.annotation_record_count(), |id| {
                        store.annotation_slot(id)
                    })?
                };
                let annotation = Annotation::path(id, &label, vertices, closed)?;
                if let Some((_, old)) = store.annotation(annotation.id()) {
                    if old.placement() == Placement::OperatorHeight
                        || old.is_marker()
                        || old.closed() != closed
                    {
                        return Err(DomainError::OutOfRange {
                            field: "annotation kind",
                        }
                        .into());
                    }
                    if old == &annotation {
                        return Err(CommandError::NothingToChange);
                    }
                }
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::AnnotationPut { annotation },
                )
            }
            Command::AddMarker {
                label,
                position,
                placement,
            } => {
                let id = allocate(OPERATOR_NAMESPACE, store.annotation_record_count(), |id| {
                    store.annotation_slot(id)
                })?;
                let annotation = Annotation::marker(id, &label, position, placement)?;
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::AnnotationPut { annotation },
                )
            }
            Command::EditMarker {
                id,
                base_revision,
                label,
                position,
            } => {
                check_base(&id, store.annotation_slot(&id), base_revision)?;
                // `check_base` succeeds only for a live slot, and a live slot
                // stores the annotation. A miss is a broken invariant.
                #[allow(clippy::expect_used)]
                let (_, current) = store
                    .annotation(&id)
                    .expect("base revision matched a live annotation");
                if !current.is_marker() {
                    return Err(DomainError::OutOfRange {
                        field: "annotation kind",
                    }
                    .into());
                }
                let label = label.unwrap_or_else(|| current.label().to_owned());
                let (position, placement) =
                    position.unwrap_or((*current.position(), current.placement()));
                let annotation = Annotation::marker(id, &label, position, placement)?;
                if &annotation == current {
                    return Err(CommandError::NothingToChange);
                }
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::AnnotationPut { annotation },
                )
            }
            Command::DeleteAnnotation { id, base_revision } => {
                check_base(&id, store.annotation_slot(&id), base_revision)?;
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::AnnotationDeleted { id },
                )
            }
            Command::ObserveChunk { chunk, source } => {
                if !chunk.id().intersects_xy(store.site().bounds()) {
                    return Err(DomainError::OutsideSite { field: "chunk" }.into());
                }
                (
                    tick,
                    Provenance::Observation(source),
                    EventPayload::ChunkReplaced { chunk },
                )
            }
            Command::ReplaceChunk { chunk } => {
                if !chunk.id().intersects_xy(store.site().bounds()) {
                    return Err(DomainError::OutsideSite { field: "chunk" }.into());
                }
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::ChunkReplaced { chunk },
                )
            }
            Command::DeleteChunk { id, base_revision } => {
                check_chunk_base(&id, store.chunk_slot(&id), base_revision)?;
                (
                    tick,
                    Provenance::Operator,
                    EventPayload::ChunkDeleted { id },
                )
            }
        };
        let event = CommittedEvent {
            epoch: self.store.epoch(),
            sequence,
            tick,
            provenance,
            payload,
        };
        self.commit(event).map_err(CommandError::Rejected)
    }

    /// Rebuilds an authority from a recorded journal, such as a durable
    /// gateway journal, by applying every event with the shared reducer.
    ///
    /// The events must be the complete journal of `epoch` from sequence 1,
    /// in order. The result is the same authority (state, journal, and seek
    /// checkpoints) that submitting the original commands produced.
    pub fn restore(
        site: SiteFrame,
        epoch: u32,
        journal_limit: usize,
        events: impl IntoIterator<Item = CommittedEvent>,
    ) -> Result<Self, RestoreError> {
        let mut authority = Self::new(site, epoch, journal_limit);
        for event in events {
            if authority.journal.len() >= journal_limit {
                return Err(RestoreError::JournalFull {
                    limit: journal_limit,
                });
            }
            let sequence = event.sequence;
            authority
                .commit(event)
                .map_err(|error| RestoreError::Rejected { sequence, error })?;
        }
        Ok(authority)
    }

    /// Rebuilds an authority from a checkpointed store and the complete
    /// journal. Events at or below the checkpoint sequence are kept for
    /// replay and undo; later events are applied with the shared reducer.
    /// Seek snapshots are rebuilt only for events after the checkpoint.
    pub fn restore_from_checkpoint(
        store: SceneStore,
        journal_limit: usize,
        events: impl IntoIterator<Item = CommittedEvent>,
    ) -> Result<Self, RestoreError> {
        let events: Vec<CommittedEvent> = events.into_iter().collect();
        if events.len() > journal_limit {
            return Err(RestoreError::JournalFull {
                limit: journal_limit,
            });
        }
        let journal_end = events.last().map_or(0, |event| event.sequence);
        let start = store.last_sequence();
        if start > journal_end {
            return Err(RestoreError::CheckpointAhead {
                sequence: start,
                journal: journal_end,
            });
        }
        let mut authority = Self {
            store,
            journal: events,
            journal_limit,
            checkpoints: Vec::new(),
            interval: 256,
        };
        let skip = usize::try_from(start).unwrap_or(usize::MAX);
        let tail: Vec<CommittedEvent> = authority.journal.iter().skip(skip).cloned().collect();
        for event in tail {
            let sequence = event.sequence;
            authority
                .store
                .apply(&event)
                .map_err(|error| RestoreError::Rejected { sequence, error })?;
            if sequence.is_multiple_of(authority.interval) {
                authority.checkpoints.push(Checkpoint {
                    schema: CHECKPOINT_SCHEMA,
                    reducer: crate::EVENT_SCHEMA_VERSION,
                    state: authority.store.clone(),
                });
            }
        }
        Ok(authority)
    }

    /// Applies a sequenced event, then journals it and takes a seek
    /// checkpoint when due. A refused event changes nothing.
    fn commit(&mut self, event: CommittedEvent) -> Result<Changes, ApplyError> {
        let changes = self.store.apply(&event)?;
        let sequence = event.sequence;
        self.journal.push(event);
        if sequence.is_multiple_of(self.interval) {
            self.checkpoints.push(Checkpoint {
                schema: CHECKPOINT_SCHEMA,
                reducer: crate::EVENT_SCHEMA_VERSION,
                state: self.store.clone(),
            });
            // Thin evenly across the whole timeline, keeping the newest
            // snapshot. At capacity the sequence is 16 * interval.
            if self.checkpoints.len() == MAX_CHECKPOINTS {
                self.interval *= 2;
                self.checkpoints
                    .retain(|c| c.state.last_sequence().is_multiple_of(self.interval));
            }
        }
        Ok(changes)
    }

    fn checkpoint_at(&self, sequence: u64) -> Option<&SceneStore> {
        self.checkpoints
            .iter()
            .rev()
            .find(|c| {
                c.state.last_sequence() <= sequence
                    && c.schema == CHECKPOINT_SCHEMA
                    && c.reducer == crate::EVENT_SCHEMA_VERSION
                    && c.state.epoch() == self.store.epoch()
            })
            .map(|c| &c.state)
    }

    /// Rebuild the requested prefix (clamped to the journal end) from
    /// the nearest compatible snapshot. Never touches live state.
    pub fn replay_to(&self, sequence: u64) -> Result<SceneStore, ApplyError> {
        let store = self
            .checkpoint_at(sequence)
            .cloned()
            .unwrap_or_else(|| SceneStore::new(self.store.site().clone(), self.store.epoch()));
        // Snapshot sequences are lengths of prefixes of this very Vec.
        let start = usize::try_from(store.last_sequence()).unwrap_or(0);
        let end = usize::try_from(sequence)
            .unwrap_or(usize::MAX)
            .min(self.journal.len());
        apply_tail(store, self.journal.get(start..end).unwrap_or_default())
    }
}

/// Replays committed events in order into an empty store for `site` and
/// `epoch`. Stops at the first event that does not apply.
pub fn replay(
    site: SiteFrame,
    epoch: u32,
    events: &[CommittedEvent],
) -> Result<SceneStore, ApplyError> {
    apply_tail(SceneStore::new(site, epoch), events)
}

fn apply_tail(mut store: SceneStore, events: &[CommittedEvent]) -> Result<SceneStore, ApplyError> {
    for event in events {
        store.apply(event)?;
    }
    Ok(store)
}

/// Checks an edit's base revision with the kernel's precondition guard,
/// and says precisely why it failed.
fn check_chunk_base(id: &ChunkId, slot: Slot, base_revision: u64) -> Result<(), CommandError> {
    if base_revision_matches(slot, base_revision) {
        return Ok(());
    }
    Err(match slot {
        Slot::Vacant => CommandError::ChunkNotFound { id: *id },
        Slot::Deleted { .. } => CommandError::ChunkDeleted { id: *id },
        Slot::Live { revision } => CommandError::ChunkPreconditionFailed {
            id: *id,
            base_revision,
            current: revision,
        },
    })
}

fn check_base(id: &ObjectId, slot: Slot, base_revision: u64) -> Result<(), CommandError> {
    if base_revision_matches(slot, base_revision) {
        return Ok(());
    }
    Err(match slot {
        Slot::Vacant => CommandError::NotFound { id: id.clone() },
        Slot::Deleted { .. } => CommandError::Deleted { id: id.clone() },
        Slot::Live { revision } => CommandError::PreconditionFailed {
            id: id.clone(),
            base_revision,
            current: revision,
        },
    })
}

/// The first vacant `namespace:n` with `n > records`. IDs are never reused
/// within an epoch, because tombstoned IDs stay in the record count.
fn allocate(
    namespace: &str,
    records: usize,
    slot: impl Fn(&ObjectId) -> Slot,
) -> Result<ObjectId, CommandError> {
    let mut n = records;
    // At most `records` IDs can be taken, so this finds one within
    // `records + 1` tries.
    for _ in 0..=records {
        n = n.checked_add(1).ok_or(CommandError::IdSpaceExhausted)?;
        let id = ObjectId::from_parts("id", namespace, &n.to_string())?;
        if matches!(slot(&id), Slot::Vacant) {
            return Ok(id);
        }
    }
    Err(CommandError::IdSpaceExhausted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DomainError, GeodeticAnchor, ObjectId, SceneBounds, SiteFrame, SiteId};

    fn site() -> SiteFrame {
        SiteFrame::new(
            SiteId::new("s").unwrap(),
            "Site",
            GeodeticAnchor::new(1.0, 2.0, 0.0).unwrap(),
            SceneBounds::new((-1_000, 1_000), (-1_000, 1_000), (-1_000, 1_000)).unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn restore_rebuilds_the_same_authority_or_refuses() {
        let mut live = Authority::new(site(), 3, 600);
        for to_tick in 1..=300 {
            live.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        live.submit(Command::AddMarker {
            label: "Gate".into(),
            position: ScenePoint::new(10, 20, 0).unwrap(),
            placement: Placement::GroundPlane,
        })
        .unwrap();
        let events = live.journal().to_vec();
        let mut restored = Authority::restore(site(), 3, 600, events.clone()).unwrap();
        assert_eq!(restored.store(), live.store());
        assert_eq!(restored.journal(), live.journal());
        assert_eq!(restored.interval, live.interval);
        let prefix = live.replay_to(256).unwrap();
        let from_checkpoint =
            Authority::restore_from_checkpoint(prefix, 600, events.clone()).unwrap();
        assert_eq!(from_checkpoint.store(), live.store());
        assert_eq!(from_checkpoint.journal(), live.journal());
        // A tail that crosses a snapshot interval takes the same snapshot.
        assert!(from_checkpoint.checkpoints.is_empty());
        let early = live.replay_to(100).unwrap();
        let crossed = Authority::restore_from_checkpoint(early, 600, events.clone()).unwrap();
        assert_eq!(crossed.store(), live.store());
        assert_eq!(crossed.checkpoints.len(), live.checkpoints.len());
        assert_eq!(crossed.checkpoint_at(300), live.checkpoint_at(300));
        assert_eq!(
            Authority::restore_from_checkpoint(live.store().clone(), 600, events[..10].to_vec())
                .unwrap_err(),
            RestoreError::CheckpointAhead {
                sequence: live.store().last_sequence(),
                journal: 10,
            }
        );
        assert_eq!(restored.checkpoints.len(), live.checkpoints.len());
        // The restored authority keeps sequencing where the journal ended.
        restored
            .submit(Command::AdvanceClock { to_tick: 301 })
            .unwrap();
        assert_eq!(restored.store().last_sequence(), 302);

        let full = Authority::restore(site(), 3, 300, events.clone()).unwrap_err();
        assert_eq!(full, RestoreError::JournalFull { limit: 300 });
        assert_eq!(
            full.to_string(),
            "the journal is longer than the limit (300 events)"
        );
        let gap = Authority::restore(site(), 3, 600, events.into_iter().skip(1)).unwrap_err();
        assert_eq!(
            gap,
            RestoreError::Rejected {
                sequence: 2,
                error: ApplyError::SequenceGap {
                    expected: 1,
                    found: 2
                }
            }
        );
        let prefix = restored.replay_to(256).unwrap();
        assert_eq!(
            Authority::restore_from_checkpoint(prefix.clone(), 300, restored.journal().to_vec())
                .unwrap_err(),
            RestoreError::JournalFull { limit: 300 }
        );
        let mut broken = restored.journal().to_vec();
        broken[256].sequence = 999;
        assert!(matches!(
            Authority::restore_from_checkpoint(prefix, 600, broken).unwrap_err(),
            RestoreError::Rejected { sequence: 999, .. }
        ));
        assert_eq!(
            RestoreError::CheckpointAhead {
                sequence: 4,
                journal: 2,
            }
            .to_string(),
            "checkpoint sequence 4 is ahead of the journal (2)"
        );
        assert_eq!(
            gap.to_string(),
            "recorded event 2 does not apply: expected event 1, got 2"
        );
    }

    #[test]
    fn nearest_compatible_checkpoint_survives_thinning() {
        let mut a = Authority::new(site(), 7, 9000);
        for to_tick in 1..=9000 {
            a.submit(Command::AdvanceClock { to_tick }).unwrap();
        }
        assert_eq!(a.interval, 1024);
        assert!(a.checkpoint_at(1023).is_none());
        assert_eq!(a.checkpoint_at(2047).unwrap().last_sequence(), 1024);
        assert_eq!(a.checkpoint_at(2048).unwrap().last_sequence(), 2048);
        a.checkpoints.last_mut().unwrap().schema += 1;
        assert_eq!(a.checkpoint_at(9000).unwrap().last_sequence(), 7168);
        a.checkpoints.last_mut().unwrap().schema = CHECKPOINT_SCHEMA;
        a.checkpoints.last_mut().unwrap().state = SceneStore::new(site(), 8);
        assert_eq!(a.checkpoint_at(9000).unwrap().last_sequence(), 7168);
        for c in &mut a.checkpoints {
            c.reducer += 1;
        }
        assert!(a.checkpoint_at(9000).is_none());
        assert_eq!(&a.replay_to(u64::MAX).unwrap(), a.store());
    }

    #[test]
    fn checkpoints_carry_chunks_and_tombstones_into_seek() {
        use crate::{CELL_COUNT, Cell, SCENE_FRAME};
        let chunk = |id, height| {
            let mut cells = vec![Cell::unknown(); CELL_COUNT];
            cells[0] = Cell::observed(height, 2_500).unwrap();
            SurfaceChunk::from_cells(id, SCENE_FRAME, &cells).unwrap()
        };
        let gone = ChunkId::new(0, 0).unwrap();
        let kept = ChunkId::new(-1, -1).unwrap();
        let mut a = Authority::new(site(), 1, 700);
        a.submit(Command::ReplaceChunk {
            chunk: chunk(gone, 1),
        })
        .unwrap();
        a.submit(Command::DeleteChunk {
            id: gone,
            base_revision: 1,
        })
        .unwrap();
        for height in 0..698 {
            let command = if height % 2 == 0 {
                Command::ReplaceChunk {
                    chunk: chunk(kept, height),
                }
            } else {
                Command::AdvanceClock {
                    to_tick: u64::try_from(height).unwrap(),
                }
            };
            a.submit(command).unwrap();
        }
        let snapshot = a.checkpoint_at(700).unwrap();
        assert_eq!(snapshot.last_sequence(), 512);
        assert!(matches!(snapshot.chunk_slot(&gone), Slot::Deleted { .. }));
        assert_eq!(snapshot.chunk(&kept).unwrap().0, 511);
        for n in [0, 1, 2, 255, 256, 257, 511, 512, 513, 700] {
            let full = replay(site(), 1, &a.journal()[..n]).unwrap();
            let seek = a.replay_to(u64::try_from(n).unwrap()).unwrap();
            assert_eq!(seek.canonical_bytes(), full.canonical_bytes(), "prefix {n}");
        }
        assert_eq!(
            replay(site(), 1, a.journal()).unwrap().canonical_bytes(),
            a.store().canonical_bytes()
        );
        // Full replay stops at the first event that does not apply.
        assert!(replay(site(), 2, a.journal()).is_err());
    }

    #[test]
    fn path_edits_preserve_kind_and_reject_noops() {
        let mut a = Authority::new(site(), 1, 4);
        let id = ObjectId::parse("id", "op:1").unwrap();
        let put = |target, closed| Command::PutPath {
            target,
            label: "Path".into(),
            vertices: vec![
                ScenePoint::new(0, 0, 0).unwrap(),
                ScenePoint::new(1, 0, 0).unwrap(),
                ScenePoint::new(0, 1, 0).unwrap(),
            ],
            closed,
        };
        a.submit(put(None, true)).unwrap();
        let target = Some((id.clone(), 1));
        assert_eq!(
            a.submit(put(target.clone(), true)),
            Err(CommandError::NothingToChange)
        );
        assert!(a.submit(put(target, false)).is_err());
        assert!(
            a.submit(Command::EditMarker {
                id,
                base_revision: 1,
                label: None,
                position: None
            })
            .is_err()
        );
        a.submit(Command::AddMarker {
            label: "Pin".into(),
            position: ScenePoint::new(0, 0, 0).unwrap(),
            placement: Placement::GroundPlane,
        })
        .unwrap();
        assert!(
            a.submit(put(Some((ObjectId::parse("id", "op:2").unwrap(), 2)), true))
                .is_err()
        );
        assert_ne!(a.store().state_hash(), 0);
    }

    #[test]
    fn chunk_edits_preserve_canonical_replay_and_reject_invalid_bases() {
        use crate::{CELL_COUNT, Cell, SCENE_FRAME};
        let mut a = Authority::new(site(), 1, 8);
        let id = ChunkId::new(-1, 0).unwrap();
        let mut cells = vec![Cell::unknown(); CELL_COUNT];
        cells[0] = Cell::observed(-10, 500).unwrap();
        let replace = |key| Command::ReplaceChunk {
            chunk: SurfaceChunk::from_cells(key, SCENE_FRAME, &cells).unwrap(),
        };
        let outside =
            SurfaceChunk::from_cells(ChunkId::new(2, 0).unwrap(), SCENE_FRAME, &cells).unwrap();
        assert_eq!(
            a.submit(Command::ObserveChunk {
                chunk: outside,
                source: ObservationRef {
                    source: crate::SourceId::new("source", "depth").unwrap(),
                    sequence: 1
                },
            }),
            Err(CommandError::Invalid(DomainError::OutsideSite {
                field: "chunk"
            }))
        );
        let delete = |base_revision| Command::DeleteChunk { id, base_revision };
        assert_eq!(a.submit(delete(1)), Err(CommandError::ChunkNotFound { id }));
        assert_eq!(
            a.submit(replace(ChunkId::new(2, 0).unwrap())),
            Err(CommandError::Invalid(DomainError::OutsideSite {
                field: "chunk"
            }))
        );
        assert!(a.journal().is_empty());

        a.submit(replace(id)).unwrap();
        let live = a.store().canonical_bytes();
        assert_eq!(
            a.submit(delete(2)),
            Err(CommandError::ChunkPreconditionFailed {
                id,
                base_revision: 2,
                current: 1
            })
        );
        assert_eq!(a.store().canonical_bytes(), live);
        a.submit(delete(1)).unwrap();
        let deleted = a.store().canonical_bytes();
        assert_ne!(live, deleted);
        assert_eq!(a.submit(delete(2)), Err(CommandError::ChunkDeleted { id }));
        assert_eq!(
            a.submit(replace(id)),
            Err(CommandError::Rejected(ApplyError::ChunkRefused {
                id,
                refusal: crate::Refusal::Tombstoned
            }))
        );
        assert_eq!(a.journal().len(), 2);
        assert_eq!(a.replay_to(1).unwrap().canonical_bytes(), live);
        assert_eq!(a.replay_to(2).unwrap().canonical_bytes(), deleted);
    }

    fn op(n: u32) -> ObjectId {
        ObjectId::parse("id", &format!("op:{n}")).unwrap()
    }

    fn at(x_mm: i64) -> ScenePoint {
        ScenePoint::new(x_mm, 0, 0).unwrap()
    }

    fn add(a: &mut Authority, label: &str) {
        a.submit(Command::AddMarker {
            label: label.into(),
            position: at(1_000),
            placement: Placement::GroundPlane,
        })
        .unwrap();
    }

    fn undo(a: &mut Authority, n: u32, base_revision: u64) -> Result<Changes, CommandError> {
        a.submit(Command::UndoAnnotation {
            id: op(n),
            base_revision,
        })
    }

    fn sensor_and_clock(a: &mut Authority) {
        let tick = a.store().tick() + 1;
        a.submit(Command::AdvanceClock { to_tick: tick }).unwrap();
        a.submit(Command::ObserveEntity {
            target: TrackTarget::New,
            class: EntityClass::Person,
            fix: TrackFix {
                acquired_tick: tick,
                position: at(500),
                uncertainty: crate::Uncertainty::new(500).unwrap(),
                confidence: crate::Confidence::new(9_000).unwrap(),
            },
            source: ObservationRef {
                source: crate::SourceId::new("source", "cam").unwrap(),
                sequence: tick,
            },
        })
        .unwrap();
    }

    #[test]
    fn undo_checks_the_base_revision_before_compensating() {
        let mut a = Authority::new(site(), 1, 64);
        assert_eq!(
            undo(&mut a, 1, 1),
            Err(CommandError::NotFound { id: op(1) })
        );
        add(&mut a, "Gate");
        a.submit(Command::EditMarker {
            id: op(1),
            base_revision: 1,
            label: Some("Moved".into()),
            position: None,
        })
        .unwrap();
        // A stale base revision changes nothing.
        let before = a.store().clone();
        assert_eq!(
            undo(&mut a, 1, 1),
            Err(CommandError::PreconditionFailed {
                id: op(1),
                base_revision: 1,
                current: 2
            })
        );
        assert_eq!(a.store(), &before);
        assert_eq!(a.journal().len(), 2);

        // Sensor and clock events between the edit and the undo are skipped
        // when finding the previous value, and survive the undo.
        sensor_and_clock(&mut a);
        let track = a.store().entities().next().map(|(r, e)| (r, e.clone()));
        undo(&mut a, 1, 2).unwrap();
        let (revision, restored) = a.store().annotation(&op(1)).unwrap();
        assert_eq!((revision, restored.label()), (5, "Gate"));
        assert_eq!(
            a.store().entities().next().map(|(r, e)| (r, e.clone())),
            track
        );
        // Repeating the same undo is stale: the annotation moved on.
        assert!(matches!(
            undo(&mut a, 1, 2),
            Err(CommandError::PreconditionFailed { current: 5, .. })
        ));
        // Undoing the undo re-applies the edit, a new compensating put.
        undo(&mut a, 1, 5).unwrap();
        assert_eq!(a.store().annotation(&op(1)).unwrap().1.label(), "Moved");
        assert_eq!(&a.replay_to(6).unwrap(), a.store());
    }

    #[test]
    fn undo_of_creation_deletes_and_undo_of_deletion_restores_a_copy_once() {
        let mut a = Authority::new(site(), 1, 64);
        add(&mut a, "Gate");
        undo(&mut a, 1, 1).unwrap();
        assert!(matches!(
            a.store().annotation_slot(&op(1)),
            Slot::Deleted { revision: 2 }
        ));
        assert_eq!(
            undo(&mut a, 1, 1),
            Err(CommandError::PreconditionFailed {
                id: op(1),
                base_revision: 1,
                current: 2
            })
        );
        sensor_and_clock(&mut a);
        let changes = undo(&mut a, 1, 2).unwrap();
        assert_eq!(changes.annotations, [op(2)].into());
        let copy = a.store().annotation(&op(2)).unwrap().1;
        assert_eq!((copy.label(), copy.position()), ("Gate", &at(1_000)));
        assert_eq!(
            a.journal().last().map(|e| &e.payload),
            Some(&EventPayload::AnnotationRestored {
                annotation: copy.clone(),
                from: op(1),
                deletion: 2,
            })
        );
        assert!(a.store().is_restored(&op(1)));
        let len = a.journal().len();
        assert_eq!(undo(&mut a, 1, 2), Err(CommandError::NothingToChange));
        assert_eq!(a.journal().len(), len);

        // A copy is an annotation like any other: undoing its edit returns
        // the copied value, and deleting and restoring it copies it again.
        a.submit(Command::EditMarker {
            id: op(2),
            base_revision: 5,
            label: Some("Copy".into()),
            position: None,
        })
        .unwrap();
        undo(&mut a, 2, 6).unwrap();
        assert_eq!(a.store().annotation(&op(2)).unwrap().1.label(), "Gate");
        a.submit(Command::DeleteAnnotation {
            id: op(2),
            base_revision: 7,
        })
        .unwrap();
        undo(&mut a, 2, 8).unwrap();
        assert_eq!(a.store().annotation(&op(3)).unwrap().1.label(), "Gate");
        // Undoing the restore itself deletes the copy.
        undo(&mut a, 3, 9).unwrap();
        assert!(a.store().annotation(&op(3)).is_none());
    }

    #[test]
    fn a_rebuilt_authority_still_refuses_a_second_restore() {
        let mut a = Authority::new(site(), 1, 64);
        add(&mut a, "Gate");
        a.submit(Command::DeleteAnnotation {
            id: op(1),
            base_revision: 1,
        })
        .unwrap();
        undo(&mut a, 1, 2).unwrap();
        // Rebuild from the committed journal alone, as replay, import, or
        // recovery would.
        let mut rebuilt = Authority {
            store: replay(site(), 1, a.journal()).unwrap(),
            journal: a.journal().to_vec(),
            journal_limit: 64,
            checkpoints: Vec::new(),
            interval: 256,
        };
        assert_eq!(rebuilt.store(), a.store());
        assert!(rebuilt.store().is_restored(&op(1)));
        assert_eq!(undo(&mut rebuilt, 1, 2), Err(CommandError::NothingToChange));
        assert_eq!(rebuilt.journal().len(), 3);
        // The reducer refuses a duplicate restore event too.
        let mut again = a.journal()[2].clone();
        again.sequence = 4;
        assert_eq!(
            rebuilt.store.apply(&again),
            Err(ApplyError::NotRestorable { id: op(1) })
        );
    }

    #[test]
    fn exhausted_sequence_commits_nothing() {
        let mut a = Authority::new(site(), 1, 4);
        crate::store::tests::exhaust_sequence(&mut a.store);
        let before = a.store.clone();
        assert_eq!(
            a.submit(Command::AdvanceClock { to_tick: 1 }),
            Err(CommandError::SequenceExhausted)
        );
        assert!(a.journal().is_empty());
        assert_eq!(a.store, before);
    }

    #[test]
    fn id_space_reports_exhaustion_without_allocating() {
        assert_eq!(
            allocate("trk", usize::MAX, |_| Slot::Vacant).unwrap_err(),
            CommandError::IdSpaceExhausted
        );
        // Every candidate in the search window is taken.
        assert_eq!(
            allocate("trk", 2, |_| Slot::Deleted { revision: 1 }).unwrap_err(),
            CommandError::IdSpaceExhausted
        );
    }

    #[test]
    fn errors_explain_themselves() {
        let id = ObjectId::parse("id", "op:1").unwrap();
        let samples = [
            CommandError::from(DomainError::NonFinite { field: "z" }),
            CommandError::NotFound { id: id.clone() },
            CommandError::Deleted { id: id.clone() },
            CommandError::PreconditionFailed {
                id: id.clone(),
                base_revision: 1,
                current: 4,
            },
            CommandError::NothingToChange,
            CommandError::JournalFull { limit: 3 },
            CommandError::SequenceExhausted,
            CommandError::IdSpaceExhausted,
            CommandError::Rejected(ApplyError::SequenceExhausted),
        ];
        for e in samples {
            assert!(!e.to_string().is_empty(), "{e:?}");
        }
    }
}
