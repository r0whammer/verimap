//! Replay calibrated phone video sidecars. See docs/phone-replay.md.
use std::collections::BTreeMap;

use serde::Deserialize;
use verimap_domain::{
    Authority, CELL_COUNT, CHUNK_EDGE, Cell, ChunkId, Command, CommandError, EntityClass,
    ObservationEnvelope, ObservationPayload, ObservationRef, SCENE_FRAME, ScenePoint, SourceId,
    SourceRegistration, SurfaceChunk,
};
use verimap_geometry::{Quaternion, RigidTransform};

use super::{IngestStats, LocalSession};
use crate::camera::{Calibration, CameraTrack, ImageDetection};

const POSE: &str = "phone-pose";
const CAMERA: &str = "phone-camera";
/// Maximum size in bytes of one phone-v1 sidecar, before parsing.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
// A depth event can retain a full 32x32 patch in the journal.
const MAX_EVENTS: usize = 4096;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sidecar {
    format: String,
    site: String,
    size_px: [u32; 2],
    focal_px: f64,
    frames: Vec<Exposure>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exposure {
    tick: u32,
    position_m: [f64; 3],
    xyzw: [f64; 4],
    sigma_m: f64,
    detections: Vec<Detection>,
    #[serde(default)]
    surface: Vec<Sample>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Detection {
    class: String,
    bounds: [f64; 4],
    depth_m: Option<f64>,
    confidence_bp: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    camera_m: [f64; 3],
    occupancy_bp: u16,
}

/// Failure discards the private replay, including any earlier frames.
#[derive(Debug, PartialEq, Eq)]
pub enum ReplayError {
    /// The sidecar exceeds the recorded input byte budget.
    TooLarge,
    /// Unsupported format, site, malformed JSON or invalid intrinsics.
    Header,
    /// A bad pose, measurement or timestamp, identified by scene tick.
    Frame(u64),
    /// A domain or journal failure.
    Command(CommandError),
}

/// Replay a phone-v1 JSON sidecar into an isolated, single-writer scene.
/// The returned authority supports ordinary journal playback at any prefix.
/// No simulation tick, demo trajectory or synthetic depth is generated.
pub fn replay(json: &[u8]) -> Result<(Authority, IngestStats), ReplayError> {
    replay_with_positions(json, |_, _| {})
}

/// As in [`replay`], also report each camera centre for presentation.
/// Only publish these positions if the entire replay succeeds.
pub fn replay_with_positions(
    json: &[u8],
    mut position: impl FnMut(u64, ScenePoint),
) -> Result<(Authority, IngestStats), ReplayError> {
    if json.len() > MAX_BYTES {
        return Err(ReplayError::TooLarge);
    }
    let recording: Sidecar = serde_json::from_slice(json).map_err(|_| ReplayError::Header)?;
    let mut session = LocalSession::with_journal_limit(0, MAX_EVENTS)
        .map_err(CommandError::from)
        .map_err(ReplayError::Command)?;
    if recording.format != "phone-v1"
        || recording.site != session.authority.store().site().id().as_str()
        || recording.size_px.contains(&0)
        || recording.focal_px <= 0.
        || recording.frames.is_empty()
    {
        return Err(ReplayError::Header);
    }
    let calibration = Calibration {
        size: recording.size_px,
        focal_px: recording.focal_px,
    };
    for source in [POSE, CAMERA] {
        session.normalizer.register(SourceRegistration {
            id: SourceId::new("source", source)
                .map_err(CommandError::from)
                .map_err(ReplayError::Command)?,
            session: 1,
            clock_domain: crate::SCENE_CLOCK_DOMAIN.into(),
            frame_id: SCENE_FRAME.into(),
            transform_version: 1,
        });
    }
    for frame in recording.frames {
        let tick = u64::from(frame.tick);
        let invalid = ReplayError::Frame(tick);
        if tick <= session.authority.store().tick() {
            return Err(invalid);
        }
        let [x, y, z, w] = frame.xyzw;
        let pose = Quaternion::from_xyzw(x, y, z, w)
            .and_then(|q| RigidTransform::from_parts(q, frame.position_m))
            .ok()
            .ok_or(ReplayError::Frame(tick))?;
        session
            .submit(Command::AdvanceClock { to_tick: tick })
            .map_err(ReplayError::Command)?;
        let envelope = |source: &str, sequence, payload| ObservationEnvelope {
            source_id: source.into(),
            source_session: 1,
            sequence,
            acquired_tick: tick,
            received_tick: tick,
            clock_domain: crate::SCENE_CLOCK_DOMAIN.into(),
            frame_id: SCENE_FRAME.into(),
            transform_version: 1,
            payload,
        };
        let platform = ObservationPayload::Pose {
            position_m: frame.position_m,
            sigma_m: frame.sigma_m,
        };
        session
            .ingest_bounded(&envelope(POSE, tick, platform), crate::ARCHIVE_OBJECT_LIMIT)
            .map_err(ReplayError::Command)?;
        if session.stats.rejected > 0 {
            return Err(invalid);
        }
        let [east, north, up] = frame.position_m;
        position(
            tick,
            ScenePoint::from_metres(east, north, up).map_err(|_| ReplayError::Frame(tick))?,
        );
        for (index, detection) in frame.detections.into_iter().enumerate() {
            let local = u32::try_from(index).ok().ok_or(ReplayError::Frame(tick))?;
            let class = EntityClass::ALL
                .into_iter()
                .find(|c| c.as_str() == detection.class)
                .ok_or(ReplayError::Frame(tick))?;
            let image = ImageDetection {
                track: CameraTrack {
                    source: CAMERA.into(),
                    session: 1,
                    local,
                },
                class,
                bounds: detection.bounds,
                depth_m: detection.depth_m,
                confidence_bp: detection.confidence_bp,
                calibration,
            };
            let Some(position_m) = image
                .resolve(Some(pose), None)
                .ok()
                .ok_or(ReplayError::Frame(tick))?
            else {
                session.stats.received += 1;
                session.stats.unresolved += 1;
                continue;
            };
            let payload = ObservationPayload::Detection {
                class,
                position_m,
                sigma_m: frame.sigma_m,
                confidence_bp: image.confidence_bp,
            };
            let fix = envelope(CAMERA, (tick << 32) | u64::from(local), payload);
            session
                .ingest_bounded(&fix, crate::ARCHIVE_OBJECT_LIMIT)
                .map_err(ReplayError::Command)?;
            if session.stats.rejected > 0 {
                return Err(invalid);
            }
        }
        observe_surface(&mut session.authority, pose, frame.surface)
            .map_err(ReplayError::Command)?;
    }
    Ok((session.authority, session.stats))
}

fn observe_surface(
    authority: &mut Authority,
    pose: RigidTransform,
    samples: Vec<Sample>,
) -> Result<(), CommandError> {
    use verimap_domain::DomainError::OutOfRange;
    let store = authority.store();
    let tick = store.tick();
    let mut patches = BTreeMap::new();
    for sample in samples {
        let [_, _, depth] = sample.camera_m;
        if depth <= 0. {
            return Err(OutOfRange {
                field: "camera.depth",
            }
            .into());
        }
        let [x, y, z] = pose.apply(sample.camera_m).ok().ok_or(OutOfRange {
            field: "camera.point",
        })?;
        let p = ScenePoint::from_metres(x, y, z)?;
        if !store.site().bounds().contains(&p) {
            return Err(verimap_domain::DomainError::OutsideSite {
                field: "camera.point",
            }
            .into());
        }
        let id = ChunkId::containing(p.x_mm(), p.y_mm())?;
        let cells = patches.entry(id).or_insert_with(|| {
            store
                .chunk(&id)
                .map_or([Cell::unknown(); CELL_COUNT], |(_, c)| *c.cells())
        });
        let index = |mm: i64| {
            usize::try_from(mm / 1000)
                .ok()
                .ok_or(OutOfRange { field: "cell" })
        };
        let east = index(p.x_mm() - id.origin_x_mm())?;
        let north = index(p.y_mm() - id.origin_y_mm())?;
        let height = i32::try_from(p.z_mm())
            .ok()
            .ok_or(OutOfRange { field: "height" })?;
        *cells
            .get_mut(north * CHUNK_EDGE + east)
            .ok_or(OutOfRange { field: "cell" })? = Cell::observed(height, sample.occupancy_bp)?;
    }
    for (id, cells) in patches {
        if authority
            .store()
            .chunk(&id)
            .is_some_and(|(_, c)| c.cells() == &cells)
        {
            continue;
        }
        authority.submit(Command::ObserveChunk {
            chunk: SurfaceChunk::from_cells(id, SCENE_FRAME, &cells)?,
            source: ObservationRef {
                source: SourceId::new("source", "phone-depth")?,
                sequence: tick,
            },
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    const FIXTURE: &[u8] = include_bytes!("../../../../fixtures/replay/phone-v1.json");

    fn edited(pointer: &str, replacement: Value) -> Vec<u8> {
        let mut json: Value = serde_json::from_slice(FIXTURE).unwrap();
        *json.pointer_mut(pointer).unwrap() = replacement;
        serde_json::to_vec(&json).unwrap()
    }

    #[test]
    fn sidecar_grows_the_scene_using_only_camera_products() {
        let (authority, stats) = replay(FIXTURE).unwrap();
        assert_eq!(
            stats,
            IngestStats {
                poses: 3,
                accepted: 3,
                received: 7,
                unresolved: 1,
                ..IngestStats::default()
            }
        );
        let first = authority.replay_to(3).unwrap();
        assert_eq!(first.tick(), 1);
        assert_eq!(first.entities().count(), 1);
        assert_eq!(first.chunks().count(), 1);
        let car = first.entities().next().unwrap().1;
        assert_eq!(
            car.latest().position,
            ScenePoint::new(500, 1500, 0).unwrap()
        );
        assert_eq!(car.source().source.as_str(), CAMERA);
        let scene = authority.store();
        assert_eq!(scene.tick(), 4);
        assert_eq!(scene.entities().count(), 2);
        assert_eq!(scene.entity(car.id()).unwrap().0, 5);
        assert_eq!(scene.chunks().count(), 2);
        let (rev, west) = scene.chunk(&ChunkId::new(-1, 0).unwrap()).unwrap();
        assert_eq!(rev, 3);
        assert_eq!(west.cell(31, 1), Some(&Cell::observed(0, 0).unwrap()));
        let (_, east) = scene.chunk(&ChunkId::new(0, 0).unwrap()).unwrap();
        assert_eq!(east.cell(0, 1), Some(&Cell::observed(0, 0).unwrap()));
        assert_eq!(east.cell(1, 2), Some(&Cell::observed(2000, 9500).unwrap()));
        assert_eq!(east.cells().iter().filter(|c| c.is_known()).count(), 2);
        assert_eq!(
            scene.state_hash(),
            authority
                .replay_to(scene.last_sequence())
                .unwrap()
                .state_hash()
        );
        assert_eq!(authority.journal(), replay(FIXTURE).unwrap().0.journal());
    }

    #[test]
    fn surface_commit_refusal_leaves_the_clock_prefix_intact() {
        let mut session = LocalSession::with_journal_limit(0, 1).unwrap();
        session
            .submit(Command::AdvanceClock { to_tick: 1 })
            .unwrap();
        let sample = Sample {
            camera_m: [0., 0., 1.],
            occupancy_bp: 9000,
        };
        assert_eq!(
            observe_surface(
                &mut session.authority,
                RigidTransform::identity(),
                vec![sample]
            ),
            Err(CommandError::JournalFull { limit: 1 })
        );
        assert_eq!(session.authority.store().chunks().count(), 0);
        assert_eq!(session.authority.store().tick(), 1);
    }

    #[test]
    fn changed_depth_updates_one_cell_and_preserves_the_rest() {
        let data = edited(
            "/frames/1/surface",
            json!([
                {"camera_m":[-2.,0.,4.],"occupancy_bp":0},
                {"camera_m":[-1.,0.,3.],"occupancy_bp":10000}
            ]),
        );
        let (authority, _) = replay(&data).unwrap();
        let (rev, west) = authority
            .store()
            .chunk(&ChunkId::new(-1, 0).unwrap())
            .unwrap();
        assert_eq!(rev, 7);
        assert_eq!(west.cell(30, 1), Some(&Cell::observed(0, 0).unwrap()));
        assert_eq!(
            west.cell(31, 1),
            Some(&Cell::observed(1000, 10000).unwrap())
        );
    }

    #[test]
    fn journal_budget_stops_replay_instead_of_dropping_frames() {
        let frames = (1..=MAX_EVENTS + 1)
            .map(|tick| {
                json!({
                    "tick":tick,"position_m":[0,0,0],"xyzw":[0,0,0,1],
                    "sigma_m":1,"detections":[]
                })
            })
            .collect();
        assert_eq!(
            replay(&edited("/frames", Value::Array(frames))).unwrap_err(),
            ReplayError::Command(CommandError::JournalFull { limit: MAX_EVENTS })
        );
    }

    #[test]
    fn validates_header_even_without_detections() {
        assert_eq!(
            replay(&vec![0; MAX_BYTES + 1]).unwrap_err(),
            ReplayError::TooLarge
        );
        assert_eq!(replay(b"{}").unwrap_err(), ReplayError::Header);
        for (field, invalid) in [
            ("/format", json!("phone-v2")),
            ("/site", json!("elsewhere")),
            ("/size_px", json!([0, 480])),
            ("/focal_px", json!(0)),
            ("/frames", json!([])),
        ] {
            assert_eq!(
                replay(&edited(field, invalid)).unwrap_err(),
                ReplayError::Header
            );
        }
    }

    #[test]
    fn invalid_clock_geometry_and_normalization_abort_the_whole_import() {
        for (field, invalid, tick) in [
            ("/frames/1/tick", json!(1), 1),
            ("/frames/1/xyzw", json!([1, 1, 0, 0]), 2),
            ("/frames/1/position_m", json!([101, 0, 0]), 2),
            ("/frames/1/detections/0/class", json!("other"), 2),
            ("/frames/1/detections/0/bounds", json!([1, 2, 4, 1]), 2),
            ("/frames/1/detections/0/depth_m", json!(500), 2),
        ] {
            assert_eq!(
                replay(&edited(field, invalid)).unwrap_err(),
                ReplayError::Frame(tick)
            );
        }
        for bad in [json!([0, 0, 0]), json!([500, 0, 1])] {
            assert!(matches!(
                replay(&edited("/frames/1/surface/0/camera_m", bad)),
                Err(ReplayError::Command(CommandError::Invalid(_)))
            ));
        }
        assert!(matches!(
            replay(&edited("/frames/1/surface/0/occupancy_bp", json!(10001))),
            Err(ReplayError::Command(CommandError::Invalid(_)))
        ));
    }
}
