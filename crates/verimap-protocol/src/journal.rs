//! Committed events on the wire and in durable journals.
//!
//! [`CommittedEventDto`] is a lossless, versioned encoding of a domain
//! [`CommittedEvent`]. The gateway stores it in its SQLite journal and
//! streams it to replicas. Decoding is strict: every value is rebuilt
//! through the domain's validating constructors, and the result must
//! encode back to exactly the input, so a recorded event has one accepted
//! spelling. See docs/protocol.md and docs/gateway.md.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use verimap_domain::{
    Annotation, CELL_COUNT, Cell, ChunkId, CommittedEvent, Confidence, DomainError,
    EVENT_SCHEMA_VERSION, EntityClass, EventPayload, ObjectId, ObservationRef, Placement,
    Provenance, ScenePoint, SourceId, SurfaceChunk, TrackFix, Uncertainty,
};

use crate::U64String;
use crate::scene::{CellDto, EntityClassDto, PlacementDto, PointMmDto, SourceRefDto};

/// Largest accepted encoded event, in bytes. A full surface chunk encodes
/// to about 50 KB.
pub const MAX_EVENT_BYTES: usize = 256 * 1024;

/// One committed event: a validated, sequenced state transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommittedEventDto {
    /// Event schema and reducer version (`EVENT_SCHEMA_VERSION`). Another
    /// version is rejected, never reinterpreted.
    pub schema: u16,
    /// Scene epoch.
    pub epoch: u32,
    /// Authority log sequence, from 1.
    pub sequence: U64String,
    /// Logical scene time at which the event took effect, in ticks.
    pub tick: U64String,
    /// What caused the event.
    pub provenance: ProvenanceDto,
    /// The change.
    pub payload: EventPayloadDto,
}

/// Who or what caused an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ProvenanceDto {
    /// The scene clock.
    Clock,
    /// An explicit operator command.
    Operator,
    /// An accepted sensor observation.
    Observation {
        /// The observation.
        source: SourceRefDto,
    },
}

/// One accepted fix of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackFixDto {
    /// Acquisition time in scene ticks.
    pub acquired_tick: U64String,
    /// Measured position.
    pub position: PointMmDto,
    /// Horizontal 1σ uncertainty, millimetres.
    pub sigma_mm: u32,
    /// Detector confidence in basis points.
    pub confidence_bp: u16,
}

/// A complete annotation value. Its revision is the event's sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AnnotationValueDto {
    /// Stable ID, `namespace:local`.
    pub id: String,
    /// Label. Untrusted: render as text only.
    pub label: String,
    /// Every vertex in order; a marker has exactly one.
    pub vertices: Vec<PointMmDto>,
    /// Whether the path is a polygon.
    pub closed: bool,
    /// Where the height came from. `operator_height` is a surface correction.
    pub placement: PlacementDto,
}

/// A complete surface chunk value. Its revision is the event's sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChunkValueDto {
    /// Easting chunk index.
    pub ix: i32,
    /// Northing chunk index.
    pub iy: i32,
    /// Frame of the cells; only `scene` is accepted.
    pub frame: String,
    /// Row-major cells, exactly 32 × 32.
    pub cells: Vec<CellDto>,
}

/// What an event changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
#[allow(missing_docs)]
pub enum EventPayloadDto {
    /// The scene clock moves forward.
    ClockAdvanced { to_tick: U64String },
    /// A track was created or updated.
    EntityObserved {
        id: String,
        class: EntityClassDto,
        fix: TrackFixDto,
    },
    /// A track was deleted; its ID stays tombstoned.
    EntityRemoved { id: String },
    /// An annotation was created or replaced.
    AnnotationPut { annotation: AnnotationValueDto },
    /// An annotation was deleted; its ID stays tombstoned.
    AnnotationDeleted { id: String },
    /// An undo copied a deleted annotation to a fresh ID.
    AnnotationRestored {
        annotation: AnnotationValueDto,
        from: String,
        deletion: U64String,
    },
    /// A surface chunk was replaced in full.
    ChunkReplaced { chunk: ChunkValueDto },
    /// A surface chunk was deleted; its id stays tombstoned.
    ChunkDeleted { ix: i32, iy: i32 },
}

/// Why an encoded event was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventDecodeError {
    /// The text is longer than [`MAX_EVENT_BYTES`].
    TooLarge {
        /// Its length, in bytes.
        bytes: usize,
    },
    /// The text is not a well-formed event.
    Malformed(String),
    /// The event was recorded by another schema or reducer version.
    UnsupportedSchema {
        /// The recorded version.
        found: u16,
    },
    /// A value failed domain validation.
    Invalid(DomainError),
    /// The event is valid but not in its single canonical spelling.
    NotCanonical,
}

impl core::fmt::Display for EventDecodeError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::TooLarge { bytes } => write!(
                f,
                "event is {bytes} bytes; the limit is {MAX_EVENT_BYTES} bytes"
            ),
            Self::Malformed(e) => write!(f, "malformed event: {e}"),
            Self::UnsupportedSchema { found } => write!(
                f,
                "event schema {found} is not supported (expected {EVENT_SCHEMA_VERSION})"
            ),
            Self::Invalid(e) => write!(f, "invalid event: {e}"),
            Self::NotCanonical => write!(f, "event is not in canonical form"),
        }
    }
}

impl std::error::Error for EventDecodeError {}

impl From<DomainError> for EventDecodeError {
    fn from(e: DomainError) -> Self {
        Self::Invalid(e)
    }
}

impl From<&CommittedEvent> for CommittedEventDto {
    fn from(event: &CommittedEvent) -> Self {
        Self {
            schema: EVENT_SCHEMA_VERSION,
            epoch: event.epoch,
            sequence: event.sequence.into(),
            tick: event.tick.into(),
            provenance: match &event.provenance {
                Provenance::Clock => ProvenanceDto::Clock,
                Provenance::Operator => ProvenanceDto::Operator,
                Provenance::Observation(source) => ProvenanceDto::Observation {
                    source: source.into(),
                },
            },
            payload: payload_dto(&event.payload),
        }
    }
}

fn annotation_dto(annotation: &Annotation) -> AnnotationValueDto {
    AnnotationValueDto {
        id: annotation.id().as_str().to_owned(),
        label: annotation.label().to_owned(),
        vertices: annotation.vertices().map(Into::into).collect(),
        closed: annotation.closed(),
        placement: annotation.placement().into(),
    }
}

fn payload_dto(payload: &EventPayload) -> EventPayloadDto {
    match payload {
        EventPayload::ClockAdvanced { to_tick } => EventPayloadDto::ClockAdvanced {
            to_tick: (*to_tick).into(),
        },
        EventPayload::EntityObserved { id, class, fix } => EventPayloadDto::EntityObserved {
            id: id.as_str().to_owned(),
            class: (*class).into(),
            fix: TrackFixDto {
                acquired_tick: fix.acquired_tick.into(),
                position: (&fix.position).into(),
                sigma_mm: fix.uncertainty.sigma_mm(),
                confidence_bp: fix.confidence.basis_points(),
            },
        },
        EventPayload::EntityRemoved { id } => EventPayloadDto::EntityRemoved {
            id: id.as_str().to_owned(),
        },
        EventPayload::AnnotationPut { annotation } => EventPayloadDto::AnnotationPut {
            annotation: annotation_dto(annotation),
        },
        EventPayload::AnnotationDeleted { id } => EventPayloadDto::AnnotationDeleted {
            id: id.as_str().to_owned(),
        },
        EventPayload::AnnotationRestored {
            annotation,
            from,
            deletion,
        } => EventPayloadDto::AnnotationRestored {
            annotation: annotation_dto(annotation),
            from: from.as_str().to_owned(),
            deletion: (*deletion).into(),
        },
        EventPayload::ChunkReplaced { chunk } => EventPayloadDto::ChunkReplaced {
            chunk: ChunkValueDto {
                ix: chunk.id().ix(),
                iy: chunk.id().iy(),
                frame: chunk.frame().to_owned(),
                cells: chunk.cells().iter().copied().map(CellDto::from).collect(),
            },
        },
        EventPayload::ChunkDeleted { id } => EventPayloadDto::ChunkDeleted {
            ix: id.ix(),
            iy: id.iy(),
        },
    }
}

impl CommittedEventDto {
    /// Rebuilds the domain event, validating every value, and requires the
    /// canonical spelling.
    pub fn to_domain(&self) -> Result<CommittedEvent, EventDecodeError> {
        if self.schema != EVENT_SCHEMA_VERSION {
            return Err(EventDecodeError::UnsupportedSchema { found: self.schema });
        }
        let provenance = match &self.provenance {
            ProvenanceDto::Clock => Provenance::Clock,
            ProvenanceDto::Operator => Provenance::Operator,
            ProvenanceDto::Observation { source } => Provenance::Observation(ObservationRef {
                source: SourceId::new("provenance.source_id", &source.source_id)?,
                sequence: source.sequence.0,
            }),
        };
        let event = CommittedEvent {
            epoch: self.epoch,
            sequence: self.sequence.0,
            tick: self.tick.0,
            provenance,
            payload: payload(&self.payload)?,
        };
        if &CommittedEventDto::from(&event) != self {
            return Err(EventDecodeError::NotCanonical);
        }
        Ok(event)
    }
}

fn object_id(field: &'static str, s: &str) -> Result<ObjectId, DomainError> {
    ObjectId::parse(field, s)
}

fn point(p: &PointMmDto) -> Result<ScenePoint, DomainError> {
    ScenePoint::new(p.x_mm, p.y_mm, p.z_mm)
}

fn class(c: EntityClassDto) -> EntityClass {
    match c {
        EntityClassDto::Person => EntityClass::Person,
        EntityClassDto::Animal => EntityClass::Animal,
        EntityClassDto::Vehicle => EntityClass::Vehicle,
        EntityClassDto::Building => EntityClass::Building,
        EntityClassDto::Obstacle => EntityClass::Obstacle,
        EntityClassDto::Sensor => EntityClass::Sensor,
        EntityClassDto::Unknown => EntityClass::Unknown,
    }
}

/// Rebuilds an annotation through the constructor that made it: a
/// correction from its first vertex, a marker, or a path.
fn annotation(a: &AnnotationValueDto) -> Result<Annotation, DomainError> {
    let id = object_id("annotation.id", &a.id)?;
    let vertices = a
        .vertices
        .iter()
        .map(point)
        .collect::<Result<Vec<_>, _>>()?;
    let Some(first) = vertices.first().copied() else {
        return Err(DomainError::OutOfRange {
            field: "annotation.vertices",
        });
    };
    match Placement::from(a.placement) {
        Placement::OperatorHeight => Annotation::correction(id, first),
        Placement::GroundPlane if vertices.len() == 1 && !a.closed => {
            Annotation::marker(id, &a.label, first, Placement::GroundPlane)
        }
        Placement::GroundPlane => Annotation::path(id, &a.label, vertices, a.closed),
    }
}

fn cell(c: &CellDto) -> Result<Cell, DomainError> {
    if c.known {
        Cell::observed(c.height_mm, c.occupancy_bp)
    } else if c.height_mm == 0 && c.occupancy_bp == 0 {
        Ok(Cell::unknown())
    } else {
        Err(DomainError::OutOfRange {
            field: "chunk.cell",
        })
    }
}

fn payload(p: &EventPayloadDto) -> Result<EventPayload, DomainError> {
    Ok(match p {
        EventPayloadDto::ClockAdvanced { to_tick } => {
            EventPayload::ClockAdvanced { to_tick: to_tick.0 }
        }
        EventPayloadDto::EntityObserved { id, class: c, fix } => EventPayload::EntityObserved {
            id: object_id("entity.id", id)?,
            class: class(*c),
            fix: TrackFix {
                acquired_tick: fix.acquired_tick.0,
                position: point(&fix.position)?,
                uncertainty: Uncertainty::new(fix.sigma_mm)?,
                confidence: Confidence::new(fix.confidence_bp)?,
            },
        },
        EventPayloadDto::EntityRemoved { id } => EventPayload::EntityRemoved {
            id: object_id("entity.id", id)?,
        },
        EventPayloadDto::AnnotationPut { annotation: a } => EventPayload::AnnotationPut {
            annotation: annotation(a)?,
        },
        EventPayloadDto::AnnotationDeleted { id } => EventPayload::AnnotationDeleted {
            id: object_id("annotation.id", id)?,
        },
        EventPayloadDto::AnnotationRestored {
            annotation: a,
            from,
            deletion,
        } => EventPayload::AnnotationRestored {
            annotation: annotation(a)?,
            from: object_id("annotation.from", from)?,
            deletion: deletion.0,
        },
        EventPayloadDto::ChunkReplaced { chunk } => {
            if chunk.cells.len() != CELL_COUNT {
                return Err(DomainError::OutOfRange {
                    field: "chunk.cells",
                });
            }
            let cells = chunk
                .cells
                .iter()
                .map(cell)
                .collect::<Result<Vec<_>, _>>()?;
            EventPayload::ChunkReplaced {
                chunk: SurfaceChunk::from_cells(
                    ChunkId::new(chunk.ix, chunk.iy)?,
                    &chunk.frame,
                    &cells,
                )?,
            }
        }
        EventPayloadDto::ChunkDeleted { ix, iy } => EventPayload::ChunkDeleted {
            id: ChunkId::new(*ix, *iy)?,
        },
    })
}

/// Encodes an event as compact JSON.
pub fn encode_event(event: &CommittedEvent) -> String {
    // Every field is a string, integer, bool, or a sequence of those, so
    // serialization cannot fail; an empty object would be refused on decode.
    serde_json::to_string(&CommittedEventDto::from(event)).unwrap_or_default()
}

/// Parses and validates one encoded event, checking its size first.
pub fn decode_event(json: &str) -> Result<CommittedEvent, EventDecodeError> {
    if json.len() > MAX_EVENT_BYTES {
        return Err(EventDecodeError::TooLarge { bytes: json.len() });
    }
    let dto: CommittedEventDto =
        serde_json::from_str(json).map_err(|e| EventDecodeError::Malformed(e.to_string()))?;
    dto.to_domain()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn src() -> ObservationRef {
        ObservationRef {
            source: SourceId::new("s", "cam-1").unwrap(),
            sequence: 9_007_199_254_740_993,
        }
    }

    fn id(s: &str) -> ObjectId {
        ObjectId::parse("id", s).unwrap()
    }

    fn p(x: i64, y: i64, z: i64) -> ScenePoint {
        ScenePoint::new(x, y, z).unwrap()
    }

    fn chunk() -> SurfaceChunk {
        let mut cells = vec![Cell::unknown(); CELL_COUNT];
        cells[5] = Cell::observed(-1200, 2500).unwrap();
        SurfaceChunk::from_cells(ChunkId::new(-1, 2).unwrap(), "scene", &cells).unwrap()
    }

    fn every_kind() -> Vec<CommittedEvent> {
        let marker =
            Annotation::marker(id("op:1"), "Gate <b>", p(1, 2, 0), Placement::GroundPlane).unwrap();
        let path = Annotation::path(
            id("op:2"),
            "Fence",
            vec![p(0, 0, 0), p(1000, 0, 0), p(0, 1000, 0)],
            true,
        )
        .unwrap();
        let line = Annotation::path(id("op:3"), "L", vec![p(0, 0, 0), p(5, 5, 0)], false).unwrap();
        let correction = Annotation::correction(id("op:4"), p(1500, -2500, 300)).unwrap();
        let payloads = [
            (
                Provenance::Clock,
                EventPayload::ClockAdvanced { to_tick: 7 },
            ),
            (
                Provenance::Observation(src()),
                EventPayload::EntityObserved {
                    id: id("trk:1"),
                    class: EntityClass::Vehicle,
                    fix: TrackFix {
                        acquired_tick: 6,
                        position: p(-10, 20, 30),
                        uncertainty: Uncertainty::new(1500).unwrap(),
                        confidence: Confidence::new(9000).unwrap(),
                    },
                },
            ),
            (
                Provenance::Operator,
                EventPayload::EntityRemoved { id: id("trk:1") },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationPut { annotation: marker },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationPut { annotation: path },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationPut { annotation: line },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationPut {
                    annotation: correction.clone(),
                },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationDeleted { id: id("op:4") },
            ),
            (
                Provenance::Operator,
                EventPayload::AnnotationRestored {
                    annotation: Annotation::correction(id("op:5"), p(1500, -2500, 300)).unwrap(),
                    from: id("op:4"),
                    deletion: 11,
                },
            ),
            (
                Provenance::Observation(src()),
                EventPayload::ChunkReplaced { chunk: chunk() },
            ),
            (
                Provenance::Operator,
                EventPayload::ChunkDeleted {
                    id: ChunkId::new(-1, 2).unwrap(),
                },
            ),
        ];
        payloads
            .into_iter()
            .enumerate()
            .map(|(i, (provenance, payload))| CommittedEvent {
                epoch: 4,
                sequence: u64::try_from(i).unwrap() + 1,
                tick: u64::MAX - 1,
                provenance,
                payload,
            })
            .collect()
    }

    #[test]
    fn every_class_round_trips() {
        use EntityClass::*;
        for value in [Person, Animal, Vehicle, Building, Obstacle, Sensor, Unknown] {
            assert_eq!(class(value.into()), value);
        }
    }

    #[test]
    fn every_event_kind_round_trips_losslessly() {
        for event in every_kind() {
            let json = encode_event(&event);
            assert_eq!(decode_event(&json).unwrap(), event, "{json}");
        }
        let json = encode_event(&every_kind()[0]);
        assert_eq!(
            json,
            r#"{"schema":3,"epoch":4,"sequence":"1","tick":"18446744073709551614","provenance":{"kind":"clock"},"payload":{"type":"clock_advanced","to_tick":"7"}}"#
        );
    }

    fn reject(event: &CommittedEvent, edit: impl Fn(&mut serde_json::Value)) -> EventDecodeError {
        let mut value = serde_json::to_value(CommittedEventDto::from(event)).unwrap();
        edit(&mut value);
        decode_event(&value.to_string()).unwrap_err()
    }

    #[test]
    fn rejects_other_schemas_sizes_and_shapes() {
        let events = every_kind();
        let e = reject(&events[0], |v| v["schema"] = 2.into());
        assert_eq!(e, EventDecodeError::UnsupportedSchema { found: 2 });
        assert_eq!(
            e.to_string(),
            "event schema 2 is not supported (expected 3)"
        );
        let big = " ".repeat(MAX_EVENT_BYTES + 1);
        let e = decode_event(&big).unwrap_err();
        assert_eq!(e, EventDecodeError::TooLarge { bytes: big.len() });
        assert!(e.to_string().contains("the limit is 262144 bytes"));
        let e = reject(&events[0], |v| v["extra"] = 1.into());
        assert!(matches!(e, EventDecodeError::Malformed(_)));
        assert!(e.to_string().starts_with("malformed event: unknown field"));
        let e = reject(&events[0], |v| v["sequence"] = 1.into());
        assert!(matches!(e, EventDecodeError::Malformed(_)));
    }

    #[test]
    fn rejects_invalid_values_before_building_an_event() {
        let events = every_kind();
        let bad_source = reject(&events[1], |v| {
            v["provenance"]["source"]["source_id"] = "".into();
        });
        assert!(matches!(bad_source, EventDecodeError::Invalid(_)));
        assert!(bad_source.to_string().starts_with("invalid event: "));
        type Mutation = (usize, fn(&mut serde_json::Value));
        let cases: [Mutation; 13] = [
            (3, |v| v["payload"]["annotation"]["closed"] = true.into()),
            (1, |v| v["payload"]["id"] = "nocolon".into()),
            (1, |v| {
                v["payload"]["fix"]["position"]["x_mm"] = i64::MAX.into()
            }),
            (1, |v| v["payload"]["fix"]["sigma_mm"] = u32::MAX.into()),
            (1, |v| v["payload"]["fix"]["confidence_bp"] = 10_001.into()),
            (2, |v| v["payload"]["id"] = "".into()),
            (3, |v| {
                v["payload"]["annotation"]["vertices"] = serde_json::json!([])
            }),
            (3, |v| v["payload"]["annotation"]["label"] = "".into()),
            (5, |v| v["payload"]["annotation"]["closed"] = true.into()),
            (7, |v| v["payload"]["id"] = "x".into()),
            (8, |v| v["payload"]["from"] = "x".into()),
            (9, |v| v["payload"]["chunk"]["frame"] = "lidar".into()),
            (10, |v| v["payload"]["ix"] = i32::MAX.into()),
        ];
        for (i, edit) in cases {
            let e = reject(&events[i], edit);
            assert!(matches!(e, EventDecodeError::Invalid(_)), "{i}: {e:?}");
        }
        let e = reject(&events[9], |v| {
            v["payload"]["chunk"]["cells"].as_array_mut().unwrap().pop();
        });
        assert!(matches!(e, EventDecodeError::Invalid(_)));
        for cell in [
            serde_json::json!({"height_mm": 5, "occupancy_bp": 0, "known": false}),
            serde_json::json!({"height_mm": 0, "occupancy_bp": 5, "known": false}),
            serde_json::json!({"height_mm": 0, "occupancy_bp": 10_001, "known": true}),
        ] {
            let e = reject(&events[9], |v| {
                v["payload"]["chunk"]["cells"][0] = cell.clone()
            });
            assert!(matches!(e, EventDecodeError::Invalid(_)), "{cell}");
        }
    }

    #[test]
    fn accepts_only_the_canonical_spelling() {
        let events = every_kind();
        // A ground-plane marker stores z = 0.
        let e = reject(&events[3], |v| {
            v["payload"]["annotation"]["vertices"][0]["z_mm"] = 5.into();
        });
        assert_eq!(e, EventDecodeError::NotCanonical);
        assert_eq!(e.to_string(), "event is not in canonical form");
        // A correction's label and footprint follow from its first vertex.
        let e = reject(&events[6], |v| {
            v["payload"]["annotation"]["label"] = "x".into()
        });
        assert_eq!(e, EventDecodeError::NotCanonical);
        let e = reject(&events[6], |v| {
            v["payload"]["annotation"]["vertices"][1]["x_mm"] = 0.into();
        });
        assert_eq!(e, EventDecodeError::NotCanonical);
    }

    #[test]
    fn domain_errors_convert() {
        let e = EventDecodeError::from(DomainError::OutOfRange { field: "f" });
        assert!(matches!(e, EventDecodeError::Invalid(_)));
    }
}
