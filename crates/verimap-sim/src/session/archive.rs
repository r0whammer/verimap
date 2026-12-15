//! Demo v2. One exact manifest and a single uncompressed JSONL asset.
//! Sequence is line order (excluding deliveries), tick is the last clock.
//! The demo has one detector, detector entity classes, and ground-plane
//! markers only. v2 records the class on each Delivery and Fix (v1 assumed
//! vehicle-only, which broke after multi-track crossings landed).
use super::*;
use crate::{DEMO_SEED, SCENE_VERSION, SIMULATOR_VERSION};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use verimap_domain::{
    Confidence, EVENT_SCHEMA_VERSION, EntityClass, EventPayload, ObjectId, ObservationPayload,
    ObservationRef, Placement, Provenance, ScenePoint, TrackFix, Uncertainty,
};

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_RECORD: usize = 512;
/// Track and marker records, including tombstones, that a demo session file
/// can hold. A live session may grow past it; it then cannot be exported.
pub const ARCHIVE_OBJECT_LIMIT: usize = 4096;
const MAX_OBJECTS: usize = ARCHIVE_OBJECT_LIMIT;
const INVALID: ArchiveError = ArchiveError::Invalid;
const LIMIT: ArchiveError = ArchiveError::Limit;
type ResultOf<T> = Result<T, ArchiveError>;

/// Why a demo session was not exported or imported. Nothing changes on failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveError {
    /// Malformed, inconsistent, or not the pinned demo.
    Invalid,
    /// Over the file, record, journal, or object bound.
    Limit,
    /// The manifest is unsupported or the integrity digest does not match.
    Manifest,
    /// The journal holds surface chunk events, which demo files cannot hold.
    SurfaceChunks,
    /// The journal holds a line or polygon. Demo files store one point.
    PathAnnotations,
    /// Demo files regenerate clean inputs and cannot encode injected faults.
    InjectedFaults,
}

impl core::fmt::Display for ArchiveError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InjectedFaults => "Demo session files cannot hold injected sensor faults",
            Self::Invalid => "Invalid or incomplete demo session",
            Self::Limit => "Session exceeds the file, journal or object limit",
            Self::Manifest => "Unsupported session manifest or integrity check failed",
            Self::SurfaceChunks => "Demo session files cannot hold surface chunk edits",
            Self::PathAnnotations => {
                "Demo session files cannot hold line or polygon annotations or surface corrections"
            }
        })
    }
}

impl std::error::Error for ArchiveError {}

fn object_records(store: &verimap_domain::SceneStore) -> usize {
    store.entity_record_count() + store.annotation_record_count()
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
enum Record {
    Clock(u64),
    Depth(u64, i32, i32),
    // Source sequence, acquisition tick, class, exact IEEE metre and sigma bits, confidence.
    Delivery(u64, u64, String, [u64; 3], u64, u16),
    // Track, class, source sequence, acquisition tick, millimetres, sigma, confidence.
    Fix(String, String, u64, u64, [i64; 3], u32, u16),
    Remove(String),
    Marker(String, String, i64, i64),
    Delete(String),
    /// Compensating undo of a deletion: source id and the deletion sequence.
    /// Replay submits [`Command::UndoAnnotation`] so the once-only restore
    /// flag and fresh copy id match a live undo.
    Restore(String, u64),
}

fn class_name(name: &str) -> ResultOf<EntityClass> {
    EntityClass::ALL
        .into_iter()
        .find(|c| c.as_str() == name)
        .ok_or(INVALID)
}

/// The archived form of a detection. Poses are not archived: they never
/// reach the journal and the pinned simulator regenerates them exactly.
fn delivery(e: &ObservationEnvelope) -> Option<Record> {
    let ObservationPayload::Detection {
        class,
        position_m,
        sigma_m,
        confidence_bp,
    } = e.payload
    else {
        return None;
    };
    Some(Record::Delivery(
        e.sequence,
        e.acquired_tick,
        class.as_str().to_owned(),
        position_m.map(f64::to_bits),
        sigma_m.to_bits(),
        confidence_bp,
    ))
}

/// Detection envelopes become archive lines; anything else is corrupt input.
fn must_delivery(e: &ObservationEnvelope) -> ResultOf<Record> {
    delivery(e).ok_or(INVALID)
}

fn record(event: &verimap_domain::CommittedEvent) -> ResultOf<Record> {
    let id = |i: &ObjectId| i.as_str().to_owned();
    Ok(match &event.payload {
        EventPayload::ClockAdvanced { to_tick } => Record::Clock(*to_tick),
        EventPayload::EntityObserved {
            id: track,
            class,
            fix,
        } => {
            let Provenance::Observation(source) = &event.provenance else {
                return Err(INVALID);
            };
            if source.source.as_str() != DETECTOR_SOURCE_ID {
                return Err(INVALID);
            }
            let p = fix.position;
            Record::Fix(
                id(track),
                class.as_str().to_owned(),
                source.sequence,
                fix.acquired_tick,
                [p.x_mm(), p.y_mm(), p.z_mm()],
                fix.uncertainty.sigma_mm(),
                fix.confidence.basis_points(),
            )
        }
        EventPayload::EntityRemoved { id: track } => Record::Remove(id(track)),
        EventPayload::AnnotationPut { annotation: a } => {
            // `position()` is the pin, or the first vertex of a path. A line
            // or polygon must fail here, before any Marker line is written.
            require_point_marker(a)?;
            let p = a.position();
            Record::Marker(id(a.id()), a.label().to_owned(), p.x_mm(), p.y_mm())
        }
        EventPayload::AnnotationDeleted { id: marker } => Record::Delete(id(marker)),
        EventPayload::AnnotationRestored {
            annotation,
            from,
            deletion,
        } => {
            require_point_marker(annotation)?;
            Record::Restore(id(from), *deletion)
        }
        EventPayload::ChunkReplaced { chunk } if matches!(&event.provenance, Provenance::Observation(source) if source.source.as_str() == depth::SOURCE) => {
            Record::Depth(event.tick, chunk.id().ix(), chunk.id().iy())
        }
        EventPayload::ChunkReplaced { .. } | EventPayload::ChunkDeleted { .. } => {
            return Err(ArchiveError::SurfaceChunks);
        }
    })
}

/// A demo file stores one ground-plane point.
///
/// [`Annotation::is_marker`](verimap_domain::Annotation::is_marker) is false
/// when further vertices exist (`remaining` is non-empty). That is the
/// predicate path annotations use. Do not replace this with `position()`:
/// that keeps the first vertex and drops the path.
fn require_point_marker(annotation: &verimap_domain::Annotation) -> ResultOf<()> {
    if annotation.is_marker() {
        Ok(())
    } else {
        Err(ArchiveError::PathAnnotations)
    }
}

fn manifest(body: &str) -> String {
    format!(
        "VeriMap/2 scene={SCENE_VERSION} seed={DEMO_SEED} simulator={SIMULATOR_VERSION} estimator=1 reducer=1 schema={EVENT_SCHEMA_VERSION} config=1 asset=session.jsonl bytes={} sha256={:x}",
        body.len(),
        Sha256::digest(body)
    )
}

fn append(body: &mut String, r: Record) -> ResultOf<()> {
    let line = serde_json::to_string(&r).map_err(|_| INVALID)?;
    if body.len() + line.len() + 1 > MAX_BYTES - MAX_RECORD {
        return Err(LIMIT);
    }
    body.push_str(&line);
    body.push('\n');
    Ok(())
}

// A journal may end partway through a capture. The record comparison
// still checks every committed replacement and rejects extra records.
fn check_capture(result: Result<(), CommandError>) -> ResultOf<()> {
    match result {
        Ok(()) | Err(CommandError::JournalFull { .. }) => Ok(()),
        Err(_) => Err(INVALID),
    }
}

fn parse(line: &str) -> ResultOf<Record> {
    if line.len() > MAX_RECORD {
        return Err(LIMIT);
    }
    serde_json::from_str(line).map_err(|_| INVALID)
}

impl LocalSession {
    /// Track and marker records, including tombstones, counted against
    /// [`ARCHIVE_OBJECT_LIMIT`].
    pub fn archive_objects(&self) -> usize {
        object_records(self.authority.store())
    }

    /// Exports the complete live demo. Regenerate even late deliveries
    /// from the pinned deterministic source, independently of track decisions.
    pub fn export_demo(&self) -> ResultOf<String> {
        if self.fault_counts() != (0, 0) {
            return Err(ArchiveError::InjectedFaults);
        }
        if self.seed != DEMO_SEED {
            return Err(INVALID);
        }
        if self.archive_objects() > MAX_OBJECTS {
            return Err(LIMIT);
        }
        let mut sim = Simulator::new(self.seed);
        let mut body = String::new();
        for event in self.authority.journal() {
            append(&mut body, record(event)?)?;
            if matches!(event.payload, EventPayload::ClockAdvanced { .. }) {
                // Prefer deliver() over step(): unresolved frames are not
                // archived (like poses) but must advance the same RNG and
                // in-flight queue the live session used.
                for item in sim.deliver() {
                    if let crate::Delivery::Frame(frame) = item
                        && let Some(envelope) = &frame.fix
                    {
                        append(&mut body, must_delivery(envelope)?)?;
                    }
                }
            }
        }
        Ok(format!("{}\n{body}", manifest(&body)))
    }

    /// Stage the whole file privately. No file-controlled paths, decompressor,
    /// arrays of records, or queues. Each record is one fixed-size shape.
    pub fn import_demo(file: &str, observations: bool) -> ResultOf<Self> {
        if file.len() > MAX_BYTES {
            return Err(LIMIT);
        }
        let (header, body) = file.split_once('\n').ok_or(INVALID)?;
        if header != manifest(body) || (!body.is_empty() && !body.ends_with('\n')) {
            return Err(ArchiveError::Manifest);
        }
        Self::replay_body(body, observations, Authority::DEFAULT_JOURNAL_LIMIT)
    }

    fn replay_body(body: &str, observations: bool, limit: usize) -> ResultOf<Self> {
        let mut stage = Self::with_journal_limit(DEMO_SEED, limit).map_err(|_| INVALID)?;
        let mut lines = body.lines();
        // Only this tick's simulator-bounded deliveries can back a committed fix.
        let mut pending = Vec::new().into_iter();
        let mut index = 0;
        let mut detections: u64 = 0;
        while let Some(line) = lines.next() {
            if index >= limit {
                return Err(LIMIT);
            }
            let r = parse(line)?;
            match &r {
                Record::Clock(tick) => {
                    if *tick != stage.sim.tick() + 1 {
                        return Err(INVALID);
                    }
                    let clock = Command::AdvanceClock { to_tick: *tick };
                    stage.submit(clock).map_err(|_| INVALID)?;
                    // Regenerate the bounded product from the previous pose log.
                    // Each resulting event must match its following Depth record.
                    let capture = stage.capture_depth(&mut Changes::default());
                    check_capture(capture)?;
                    // Check each archived detection against the pinned source.
                    // deliver() also restores poses, unresolved frames, RNG,
                    // and the in-flight queue for resume.
                    let delivered = stage.sim.deliver();
                    let mut envelopes = Vec::new();
                    for item in delivered {
                        match item {
                            crate::Delivery::Pose(envelope) => {
                                // Poses take the live path in both modes; they
                                // change only counts and the bounded pose log.
                                // Pose ingest returns Ok (accepted or counted
                                // reject); it does not surface CommandError.
                                let _ = stage.ingest_bounded(&envelope, MAX_OBJECTS);
                            }
                            crate::Delivery::Frame(frame) => {
                                if let Some(envelope) = frame.fix {
                                    let expected = must_delivery(&envelope)?;
                                    if parse(lines.next().ok_or(INVALID)?)? != expected {
                                        return Err(INVALID);
                                    }
                                    if observations {
                                        match stage.ingest_bounded(&envelope, MAX_OBJECTS) {
                                            Ok(committed) => {
                                                let mut ids = committed.entities.iter();
                                                if let (Some(id), None) = (ids.next(), ids.next()) {
                                                    stage.remember(
                                                        frame.image.track.clone(),
                                                        id.clone(),
                                                    );
                                                }
                                            }
                                            Err(CommandError::JournalFull { .. }) => {}
                                            Err(_) => return Err(LIMIT),
                                        }
                                    } else {
                                        // Delivery already matched the pinned
                                        // source; count without re-normalizing.
                                        detections += 1;
                                        stage.stats.received += 1;
                                    }
                                    envelopes.push(envelope);
                                } else {
                                    stage.stats.received += 1;
                                    stage.stats.unresolved += 1;
                                    let entity = stage.bound_entity(&frame.image);
                                    stage.retain_image(Unresolved {
                                        acquired_tick: frame.acquired_tick,
                                        received_tick: stage.sim.tick(),
                                        image: frame.image,
                                        entity,
                                    });
                                }
                            }
                        }
                    }
                    pending = envelopes.into_iter();
                }
                Record::Depth(..) => {} // regenerated at the clock boundary
                Record::Fix(..) if observations => {} // already committed by ingest
                Record::Fix(_, _, seq, tick, ..) => {
                    pending
                        .find(|e| (e.sequence, e.acquired_tick) == (*seq, *tick))
                        .ok_or(INVALID)?;
                    stage.restore(&r)?;
                }
                _ => stage.restore(&r)?,
            }
            if record(stage.authority.journal().get(index).ok_or(INVALID)?)? != r {
                return Err(INVALID);
            }
            index += 1;
        }
        if stage.authority.journal().len() != index {
            return Err(INVALID);
        }
        if !observations {
            // The demo detector emits only unique, valid detections.
            stage.stats.late = detections
                .checked_sub(stage.stats.accepted)
                .ok_or(INVALID)?;
        }
        Ok(stage)
    }

    fn restore(&mut self, r: &Record) -> ResultOf<()> {
        let store = self.authority.store();
        let id = |s: &str| ObjectId::parse("id", s).map_err(|_| INVALID);
        let check_capacity = || {
            if object_records(store) >= MAX_OBJECTS {
                Err(LIMIT)
            } else {
                Ok(())
            }
        };
        let placement = Placement::GroundPlane;
        let command = match r {
            Record::Fix(track, class, sequence, acquired_tick, [x, y, z], sigma, confidence) => {
                let id = id(track)?;
                let target = if store.entity(&id).is_some() {
                    TrackTarget::Existing(id)
                } else {
                    check_capacity()?;
                    TrackTarget::New
                };
                self.stats.accepted += 1;
                Command::ObserveEntity {
                    target,
                    class: class_name(class)?,
                    source: ObservationRef {
                        source: SourceId::new("source", DETECTOR_SOURCE_ID).map_err(|_| INVALID)?,
                        sequence: *sequence,
                    },
                    fix: TrackFix {
                        acquired_tick: *acquired_tick,
                        position: ScenePoint::new(*x, *y, *z).map_err(|_| INVALID)?,
                        uncertainty: Uncertainty::new(*sigma).map_err(|_| INVALID)?,
                        confidence: Confidence::new(*confidence).map_err(|_| INVALID)?,
                    },
                }
            }
            Record::Marker(marker, label, x, y) => {
                let id = id(marker)?;
                let position = ScenePoint::new(*x, *y, 0).map_err(|_| INVALID)?;
                if let Some((base_revision, _)) = store.annotation(&id) {
                    Command::EditMarker {
                        id,
                        base_revision,
                        label: Some(label.clone()),
                        position: Some((position, placement)),
                    }
                } else {
                    check_capacity()?;
                    Command::AddMarker {
                        label: label.clone(),
                        position,
                        placement,
                    }
                }
            }
            Record::Remove(track) => {
                let id = id(track)?;
                let (base_revision, _) = store.entity(&id).ok_or(INVALID)?;
                Command::RemoveEntity { id, base_revision }
            }
            Record::Delete(marker) => {
                let id = id(marker)?;
                let (base_revision, _) = store.annotation(&id).ok_or(INVALID)?;
                Command::DeleteAnnotation { id, base_revision }
            }
            Record::Restore(from, deletion) => {
                check_capacity()?;
                Command::UndoAnnotation {
                    id: id(from)?,
                    base_revision: *deletion,
                }
            }
            _ => return Err(INVALID),
        };
        self.submit(command).map_err(|_| INVALID)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn file(body: &str) -> String {
        format!("{}\n{body}", manifest(body))
    }
    fn demo() -> LocalSession {
        LocalSession::new(DEMO_SEED).unwrap()
    }
    fn marker(label: &str) -> Command {
        Command::AddMarker {
            label: label.into(),
            position: ScenePoint::new(1, 2, 0).unwrap(),
            placement: Placement::GroundPlane,
        }
    }

    #[test]
    fn operator_history_and_resume() {
        let mut s = demo();
        s.submit(marker("Gate")).unwrap();
        let id = ObjectId::parse("id", "op:1").unwrap();
        s.submit(Command::EditMarker {
            id: id.clone(),
            base_revision: 1,
            label: Some("renamed".into()),
            position: None,
        })
        .unwrap();
        s.submit(Command::DeleteAnnotation {
            id,
            base_revision: 2,
        })
        .unwrap();
        s.advance(50).ok().unwrap();
        let id = ObjectId::parse("id", "trk:1").unwrap();
        let base_revision = s.authority.store().entity(&id).unwrap().0;
        s.submit(Command::RemoveEntity { id, base_revision })
            .unwrap();
        s.advance(100).ok().unwrap();
        let archive = s.export_demo().unwrap();
        for mode in [true, false] {
            let mut restored = LocalSession::import_demo(&archive, mode).unwrap();
            assert_eq!(restored.stats(), s.stats());
            assert_eq!(restored.poses(), s.poses());
            assert_eq!(restored.authority.journal(), s.authority.journal());
            let mut expected = s.clone();
            expected.advance(200).ok().unwrap();
            restored.advance(200).ok().unwrap();
            assert_eq!(expected.authority.journal(), restored.authority.journal());
        }
    }

    #[test]
    fn rejects_invalid_and_oversized_inputs() {
        let invalid = |s: &str| assert!(LocalSession::import_demo(s, false).is_err());
        invalid(&"a".repeat(MAX_BYTES + 1));
        assert!(LocalSession::import_demo(&file(""), false).is_ok());
        invalid(&file("").replace("session.jsonl", "../evil"));
        invalid(&file("").replace("config=1", "config=2"));
        invalid(&file("bad"));
        invalid(&file(&format!("{}\n", "x".repeat(MAX_RECORD + 1))));
        invalid(&file("{\"Clock\":2}\n"));
        invalid(&file("{\"Delivery\":[1,2,\"vehicle\",[0,0,0],0,1]}\n"));
        invalid(&file("{\"Delivery\":[1,2,[0,0,0],0,1]}\n")); // v1 shape without class
        invalid(&file("{\"Marker\":[\"op:2\",\"X\",1,2]}\n"));
        invalid(&file(&format!(
            "{{\"Marker\":[\"op:1\",\"{}\",1,2]}}\n",
            "x".repeat(129)
        )));
        invalid(&file(
            "{\"Fix\":[\"trk:1\",\"vehicle\",1,0,[0,0,0],10,20]}\n",
        ));
        invalid(&file("{\"Fix\":[\"trk:1\",1,0,[0,0,0],10,20]}\n")); // v1 shape without class
        let mut s = demo();
        s.advance(40).ok().unwrap();
        let export = s.export_demo().unwrap();
        let (_, body) = export.split_once('\n').unwrap();
        invalid(&file(&body.replacen("Delivery", "Fix", 1)));
        let first = body.find("{\"Fix\"").unwrap();
        let prefix = &body[..first];
        let limit = prefix.lines().filter(|l| l.contains("Clock")).count();
        assert!(LocalSession::replay_body(prefix, true, limit).is_ok());
        invalid(&file(&body.replacen("Delivery\":[1,", "Delivery\":[0,", 1)));
        let mut event = s
            .authority
            .journal()
            .iter()
            .find(|e| matches!(e.payload, EventPayload::EntityObserved { .. }))
            .unwrap()
            .clone();
        {
            let Provenance::Observation(source) = &mut event.provenance else {
                panic!()
            };
            source.source = SourceId::new("source", "other").unwrap();
        }
        assert!(record(&event).is_err());
        {
            let Provenance::Observation(source) = &mut event.provenance else {
                panic!()
            };
            source.source = SourceId::new("source", DETECTOR_SOURCE_ID).unwrap();
        }
        let EventPayload::EntityObserved { class, .. } = &mut event.payload else {
            panic!()
        };
        *class = EntityClass::Animal;
        assert!(record(&event).is_ok());
        event.provenance = Provenance::Clock;
        assert!(record(&event).is_err());
        let altered = body
            .lines()
            .filter(|l| !l.contains("Fix"))
            .map(|l| format!("{l}\n"))
            .collect::<String>();
        assert!(LocalSession::import_demo(&file(&altered), true).is_err());
        let last = body.rfind("{\"Fix\"").unwrap();
        assert!(LocalSession::import_demo(&file(&body[..last]), true).is_err());
        assert!(LocalSession::new(9).unwrap().export_demo().is_err());
    }

    #[test]
    fn capture_errors_and_altered_depth_records_are_checked() {
        assert_eq!(
            check_capture(Err(CommandError::JournalFull { limit: 1 })),
            Ok(())
        );
        assert_eq!(
            check_capture(Err(CommandError::SequenceExhausted)),
            Err(INVALID)
        );
        let mut s = demo();
        s.advance(20).ok().unwrap();
        let export = s.export_demo().unwrap();
        let (_, body) = export.split_once('\n').unwrap();
        let altered = body.replacen("Depth\":[10,", "Depth\":[11,", 1);
        assert_ne!(body, altered);
        for observations in [false, true] {
            assert!(matches!(
                LocalSession::import_demo(&file(&altered), observations),
                Err(ArchiveError::Invalid)
            ));
        }
    }

    #[test]
    fn surface_chunks_are_refused_without_a_partial_file() {
        use verimap_domain::{CELL_COUNT, Cell, ChunkId, SCENE_FRAME, SurfaceChunk};
        let mut s = demo();
        s.advance(5).ok().unwrap();
        let id = ChunkId::new(0, 0).unwrap();
        let chunk = SurfaceChunk::from_cells(id, SCENE_FRAME, &[Cell::unknown(); CELL_COUNT]);
        s.submit(Command::ReplaceChunk {
            chunk: chunk.unwrap(),
        })
        .unwrap();
        assert_eq!(s.export_demo(), Err(ArchiveError::SurfaceChunks));
        let mut foreign = s.authority.journal().last().unwrap().clone();
        foreign.provenance = Provenance::Observation(ObservationRef {
            source: SourceId::new("source", "external").unwrap(),
            sequence: 1,
        });
        assert_eq!(record(&foreign), Err(ArchiveError::SurfaceChunks));
        let deleted = Command::DeleteChunk {
            id,
            base_revision: s.authority.store().last_sequence(),
        };
        s.submit(deleted).unwrap();
        let last = s.authority.journal().last().unwrap();
        assert_eq!(record(last), Err(ArchiveError::SurfaceChunks));
        for e in [
            INVALID,
            LIMIT,
            ArchiveError::Manifest,
            ArchiveError::SurfaceChunks,
        ] {
            assert!(!e.to_string().is_empty());
        }
        let message = ArchiveError::SurfaceChunks.to_string();
        assert!(message.contains("surface chunk"), "{message}");
    }

    #[test]
    fn only_detection_envelopes_become_delivery_records() {
        let pose = ObservationEnvelope {
            source_id: DETECTOR_SOURCE_ID.into(),
            source_session: 1,
            sequence: 1,
            acquired_tick: 0,
            clock_domain: SCENE_CLOCK_DOMAIN.into(),
            received_tick: 0,
            frame_id: verimap_domain::SCENE_FRAME_ID.into(),
            transform_version: 1,
            payload: ObservationPayload::Pose {
                position_m: [0.0, 0.0, 0.0],
                sigma_m: 1.0,
            },
        };
        assert_eq!(delivery(&pose), None);
        assert_eq!(must_delivery(&pose), Err(INVALID));
        let detection = ObservationEnvelope {
            payload: ObservationPayload::Detection {
                class: EntityClass::Vehicle,
                position_m: [1.0, 2.0, 0.0],
                sigma_m: 1.5,
                confidence_bp: 8_000,
            },
            ..pose
        };
        assert!(matches!(
            must_delivery(&detection),
            Ok(Record::Delivery(1, 0, ref class, _, _, 8_000)) if class == "vehicle"
        ));
    }

    #[test]
    fn path_annotations_are_refused_before_any_marker_line() {
        use verimap_domain::Annotation;
        let path = Annotation::path(
            ObjectId::parse("id", "op:9").unwrap(),
            "Route",
            vec![
                ScenePoint::new(1_000, 2_000, 0).unwrap(),
                ScenePoint::new(3_000, 4_000, 500).unwrap(),
            ],
            false,
        )
        .unwrap();
        assert!(!path.is_marker());
        assert_eq!(
            require_point_marker(&path),
            Err(ArchiveError::PathAnnotations)
        );
        let event = verimap_domain::CommittedEvent {
            epoch: 1,
            sequence: 1,
            tick: 0,
            provenance: Provenance::Operator,
            payload: EventPayload::AnnotationPut { annotation: path },
        };
        assert_eq!(record(&event), Err(ArchiveError::PathAnnotations));
        let message = ArchiveError::PathAnnotations.to_string();
        assert!(message.contains("line or polygon"), "{message}");

        let mut s = demo();
        s.submit(marker("Gate")).unwrap();
        let archived = record(s.authority.journal().last().unwrap()).unwrap();
        assert!(matches!(archived, Record::Marker(_, _, 1, 2)));
    }

    #[test]
    fn undoing_a_deleted_marker_round_trips() {
        let mut s = demo();
        s.submit(marker("Gate")).unwrap();
        let id = ObjectId::parse("id", "op:1").unwrap();
        s.submit(Command::DeleteAnnotation {
            id: id.clone(),
            base_revision: 1,
        })
        .unwrap();
        s.submit(Command::UndoAnnotation {
            id,
            base_revision: 2,
        })
        .unwrap();
        let last = record(s.authority.journal().last().unwrap()).unwrap();
        assert!(matches!(last, Record::Restore(ref from, 2) if from == "op:1"));
        let archive = s.export_demo().unwrap();
        for mode in [true, false] {
            let restored = LocalSession::import_demo(&archive, mode).unwrap();
            assert_eq!(restored.authority.journal(), s.authority.journal());
            assert_eq!(restored.export_demo().unwrap(), archive);
        }
    }

    #[test]
    fn capacity_includes_tombstones_and_new_tracks() {
        let mut s = demo();
        for _ in 0..MAX_OBJECTS {
            s.submit(marker("A")).unwrap();
        }
        let export = s.export_demo().unwrap();
        let (_, body) = export.split_once('\n').unwrap();
        let too_many = file(&format!("{body}{{\"Marker\":[\"op:4097\",\"X\",0,0]}}\n"));
        assert_eq!(
            LocalSession::import_demo(&too_many, false).unwrap_err(),
            LIMIT
        );
        let mut moving = demo();
        moving.advance(25).ok().unwrap();
        let source = moving.export_demo().unwrap();
        let combined = file(&format!("{body}{}", source.split_once('\n').unwrap().1));
        assert!(LocalSession::import_demo(&combined, true).is_err());
        s.submit(marker("B")).unwrap();
        assert_eq!(s.archive_objects(), ARCHIVE_OBJECT_LIMIT + 1);
        assert_eq!(s.export_demo().unwrap_err(), LIMIT);
        let mut full = "x".repeat(MAX_BYTES);
        assert_eq!(append(&mut full, Record::Clock(1)), Err(LIMIT));
        assert_eq!(
            LocalSession::replay_body(body, false, 2).unwrap_err(),
            LIMIT
        );
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(48))]
        #[test]
        fn bounded_parser_and_roundtrip(ticks in 0u32..400,label in "[a-zA-Z0-9<>]{1,64}",bytes in prop::collection::vec(any::<u8>(),0..1024),cut in any::<usize>()){
            let mut s=demo();
            s.advance(ticks).ok().unwrap();
            s.submit(marker(&label)).unwrap();
            let archive=s.export_demo().unwrap();
            for mode in [true,false] {
                let imported=LocalSession::import_demo(&archive,mode).unwrap();
                prop_assert_eq!(imported.authority.store().state_hash(),s.authority.store().state_hash());
                prop_assert_eq!(imported.export_demo().unwrap(),archive.clone());
                prop_assert!(LocalSession::import_demo(&archive[..cut%archive.len()],mode).is_err());
                let fuzz=file(&format!("{}\n",String::from_utf8_lossy(&bytes)));
                let _=LocalSession::import_demo(&fuzz,mode);
            }
        }
    }
}
