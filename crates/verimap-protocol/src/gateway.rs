//! The gateway's HTTP and WebSocket contract (docs/gateway.md).
//!
//! Operator commands are validated here (shape and bounds) and again by the
//! domain authority (meaning) before anything is journaled. Committed events
//! use [`CommittedEventDto`].

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use verimap_domain::{Command, DomainError, ObjectId, Placement, ScenePoint};

use crate::U64String;
use crate::journal::CommittedEventDto;
use crate::scene::{AnnotationDto, ChunkDto, EntityDto, PointMmDto};
use crate::site::SiteDto;

/// Version of this HTTP/WebSocket contract. Any change is incompatible
/// while the gateway is a prototype.
pub const GATEWAY_API_VERSION: u16 = 1;

/// Most vertices accepted in one path command (the domain's own limit).
pub const MAX_PATH_VERTICES: usize = 256;

/// An existing annotation and the revision the operator saw.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RevisionRefDto {
    /// Annotation ID, `namespace:local`.
    pub id: String,
    /// Revision the edit is based on.
    pub base_revision: U64String,
}

/// An operator command submitted to the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum OperatorCommandDto {
    /// Place a marker on the ground plane (z = 0).
    AddMarker {
        /// Display label. Untrusted: render as text only.
        label: String,
        /// Position in scene millimetres; z is set to 0.
        position: PointMmDto,
    },
    /// Rename and/or move a marker.
    EditMarker {
        /// The marker and the revision the operator saw.
        target: RevisionRefDto,
        /// New label, if changing.
        label: Option<String>,
        /// New ground-plane position, if moving.
        position: Option<PointMmDto>,
    },
    /// Create (no target) or replace a line or polygon on the ground plane.
    PutPath {
        /// Existing path and revision, absent for creation.
        target: Option<RevisionRefDto>,
        /// Display label.
        label: String,
        /// Ordered vertices, 2–256 (polygons 3–256).
        vertices: Vec<PointMmDto>,
        /// Polygon if true.
        closed: bool,
    },
    /// Create (no target) or revise a surface correction at an explicit height.
    PutCorrection {
        /// Existing correction and revision, absent for creation.
        target: Option<RevisionRefDto>,
        /// Selected ground cell and height.
        at: PointMmDto,
    },
    /// Delete an annotation.
    DeleteAnnotation {
        /// The annotation and the revision the operator saw.
        target: RevisionRefDto,
    },
    /// Compensate one annotation revision with a new event.
    UndoAnnotation {
        /// The annotation and the revision to compensate.
        target: RevisionRefDto,
    },
    /// Advance the scene clock.
    AdvanceClock {
        /// New scene tick; must be later than the current tick.
        to_tick: U64String,
    },
}

fn point(p: &PointMmDto) -> Result<ScenePoint, DomainError> {
    ScenePoint::new(p.x_mm, p.y_mm, p.z_mm)
}

fn target(t: &RevisionRefDto) -> Result<(ObjectId, u64), DomainError> {
    Ok((ObjectId::parse("target.id", &t.id)?, t.base_revision.0))
}

impl TryFrom<&OperatorCommandDto> for Command {
    type Error = DomainError;

    fn try_from(dto: &OperatorCommandDto) -> Result<Self, DomainError> {
        Ok(match dto {
            OperatorCommandDto::AddMarker { label, position } => Command::AddMarker {
                label: label.clone(),
                position: point(position)?,
                placement: Placement::GroundPlane,
            },
            OperatorCommandDto::EditMarker {
                target: t,
                label,
                position,
            } => {
                let (id, base_revision) = target(t)?;
                Command::EditMarker {
                    id,
                    base_revision,
                    label: label.clone(),
                    position: match position {
                        Some(p) => Some((point(p)?, Placement::GroundPlane)),
                        None => None,
                    },
                }
            }
            OperatorCommandDto::PutPath {
                target: t,
                label,
                vertices,
                closed,
            } => {
                if vertices.len() > MAX_PATH_VERTICES {
                    return Err(DomainError::OutOfRange {
                        field: "vertex count (line 2-256, polygon 3-256)",
                    });
                }
                Command::PutPath {
                    target: t.as_ref().map(target).transpose()?,
                    label: label.clone(),
                    vertices: vertices.iter().map(point).collect::<Result<_, _>>()?,
                    closed: *closed,
                }
            }
            OperatorCommandDto::PutCorrection { target: t, at } => Command::PutCorrection {
                target: t.as_ref().map(target).transpose()?,
                at: point(at)?,
            },
            OperatorCommandDto::DeleteAnnotation { target: t } => {
                let (id, base_revision) = target(t)?;
                Command::DeleteAnnotation { id, base_revision }
            }
            OperatorCommandDto::UndoAnnotation { target: t } => {
                let (id, base_revision) = target(t)?;
                Command::UndoAnnotation { id, base_revision }
            }
            OperatorCommandDto::AdvanceClock { to_tick } => {
                Command::AdvanceClock { to_tick: to_tick.0 }
            }
        })
    }
}

/// The reply to an accepted command, sent only after the event is durable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CommandAckDto {
    /// The committed event.
    pub event: CommittedEventDto,
    /// Canonical state hash after the event, 16 hex digits.
    pub state_hash: String,
}

/// A refused request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GatewayErrorDto {
    /// Stable machine-readable code, such as `precondition_failed`.
    pub code: String,
    /// Human-readable explanation. Untrusted when shown.
    pub message: String,
}

/// Service identity and journal position.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HealthDto {
    /// `ok`, or `storage_failed` when commands are refused because the
    /// journal could not be written or recovered.
    pub status: String,
    /// Gateway build version.
    pub version: String,
    /// [`GATEWAY_API_VERSION`].
    pub api: u16,
    /// Committed event schema and reducer version.
    pub event_schema: u16,
    /// Scene epoch.
    pub epoch: u32,
    /// Last durable sequence.
    pub sequence: U64String,
}

/// A page of committed events after a sequence.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EventsPageDto {
    /// Events in sequence order, starting at `after + 1`.
    pub events: Vec<CommittedEventDto>,
    /// Last durable sequence when the page was read. More events follow when
    /// the last event's sequence is below it.
    pub head: U64String,
}

/// The scene at one durable sequence, as a view. It omits tombstones and
/// observation history, so a replica that runs the reducer bootstraps from
/// the events instead (docs/gateway.md).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SnapshotDto {
    /// The site and its anchor.
    pub site: SiteDto,
    /// Scene epoch.
    pub epoch: u32,
    /// Sequence of the last event included.
    pub sequence: U64String,
    /// Scene time.
    pub tick: U64String,
    /// Canonical state hash at `sequence`, 16 hex digits.
    pub state_hash: String,
    /// Live tracks, by ID.
    pub entities: Vec<EntityDto>,
    /// Live annotations, by ID.
    pub annotations: Vec<AnnotationDto>,
    /// Live surface chunks, by id.
    pub chunks: Vec<ChunkDto>,
}

/// A WebSocket message from the gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum StreamFrameDto {
    /// First message: the stream continues after `after`, and `head` was the
    /// durable sequence when it started.
    Hello {
        /// Scene epoch.
        epoch: u32,
        /// The client's last-seen sequence.
        after: U64String,
        /// Durable head at subscription time.
        head: U64String,
    },
    /// The next committed event, in strict sequence order.
    Event {
        /// The event.
        event: CommittedEventDto,
    },
    /// The client fell behind its bounded queue and was dropped. It must
    /// fetch a snapshot or events over HTTP and resubscribe.
    ResnapshotRequired {
        /// Why.
        reason: String,
    },
}

/// Lowercase 16-digit hex of a state hash.
pub fn hash_hex(hash: u64) -> String {
    format!("{hash:016x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Command, String> {
        let dto: OperatorCommandDto = serde_json::from_str(json).map_err(|e| e.to_string())?;
        Command::try_from(&dto).map_err(|e| e.to_string())
    }

    fn id(s: &str) -> ObjectId {
        ObjectId::parse("id", s).unwrap()
    }

    #[test]
    fn operator_commands_convert_to_domain_commands() {
        let p = |x, y, z| ScenePoint::new(x, y, z).unwrap();
        assert_eq!(
            parse(
                r#"{"type":"add_marker","label":"Gate","position":{"x_mm":1,"y_mm":2,"z_mm":3}}"#
            )
            .unwrap(),
            Command::AddMarker {
                label: "Gate".into(),
                position: p(1, 2, 3),
                placement: Placement::GroundPlane
            }
        );
        assert_eq!(
            parse(
                r#"{"type":"edit_marker","target":{"id":"op:1","base_revision":"4"},"label":null,"position":{"x_mm":5,"y_mm":6,"z_mm":0}}"#
            )
            .unwrap(),
            Command::EditMarker {
                id: id("op:1"),
                base_revision: 4,
                label: None,
                position: Some((p(5, 6, 0), Placement::GroundPlane))
            }
        );
        assert_eq!(
            parse(
                r#"{"type":"edit_marker","target":{"id":"op:1","base_revision":"4"},"label":"B","position":null}"#
            )
            .unwrap(),
            Command::EditMarker {
                id: id("op:1"),
                base_revision: 4,
                label: Some("B".into()),
                position: None
            }
        );
        assert_eq!(
            parse(
                r#"{"type":"put_path","target":null,"label":"L","vertices":[{"x_mm":0,"y_mm":0,"z_mm":0},{"x_mm":1,"y_mm":0,"z_mm":0}],"closed":false}"#
            )
            .unwrap(),
            Command::PutPath {
                target: None,
                label: "L".into(),
                vertices: vec![p(0, 0, 0), p(1, 0, 0)],
                closed: false
            }
        );
        assert_eq!(
            parse(
                r#"{"type":"put_correction","target":{"id":"op:2","base_revision":"9"},"at":{"x_mm":0,"y_mm":0,"z_mm":250}}"#
            )
            .unwrap(),
            Command::PutCorrection {
                target: Some((id("op:2"), 9)),
                at: p(0, 0, 250)
            }
        );
        assert_eq!(
            parse(r#"{"type":"delete_annotation","target":{"id":"op:2","base_revision":"9"}}"#)
                .unwrap(),
            Command::DeleteAnnotation {
                id: id("op:2"),
                base_revision: 9
            }
        );
        assert_eq!(
            parse(r#"{"type":"undo_annotation","target":{"id":"op:2","base_revision":"9"}}"#)
                .unwrap(),
            Command::UndoAnnotation {
                id: id("op:2"),
                base_revision: 9
            }
        );
        assert_eq!(
            parse(r#"{"type":"advance_clock","to_tick":"18446744073709551615"}"#).unwrap(),
            Command::AdvanceClock { to_tick: u64::MAX }
        );
    }

    #[test]
    fn malformed_or_out_of_bounds_commands_are_refused() {
        for bad in [
            r#"{"type":"add_marker","label":"x","position":{"x_mm":1,"y_mm":2,"z_mm":3},"extra":1}"#,
            r#"{"type":"launch"}"#,
            r#"{"type":"advance_clock","to_tick":5}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let far =
            r#"{"type":"add_marker","label":"x","position":{"x_mm":900000000,"y_mm":0,"z_mm":0}}"#;
        assert!(parse(far).unwrap_err().contains("position"));
        let bad_id =
            r#"{"type":"delete_annotation","target":{"id":"nocolon","base_revision":"1"}}"#;
        assert!(parse(bad_id).unwrap_err().contains("target.id"));
        let vertex = r#"{"x_mm":0,"y_mm":0,"z_mm":0}"#;
        let many = vec![vertex; MAX_PATH_VERTICES + 1].join(",");
        let long = format!(
            r#"{{"type":"put_path","target":null,"label":"L","vertices":[{many}],"closed":false}}"#
        );
        assert!(parse(&long).unwrap_err().contains("vertex count"));
    }

    #[test]
    fn frames_and_hashes_have_stable_spellings() {
        assert_eq!(hash_hex(0xab), "00000000000000ab");
        let hello = StreamFrameDto::Hello {
            epoch: 1,
            after: U64String(2),
            head: U64String(3),
        };
        assert_eq!(
            serde_json::to_string(&hello).unwrap(),
            r#"{"type":"hello","epoch":1,"after":"2","head":"3"}"#
        );
        let lag = StreamFrameDto::ResnapshotRequired {
            reason: "slow".into(),
        };
        assert_eq!(
            serde_json::to_string(&lag).unwrap(),
            r#"{"type":"resnapshot_required","reason":"slow"}"#
        );
    }
}
