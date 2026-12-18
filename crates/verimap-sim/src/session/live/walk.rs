//! A finished live walk as a portable session file for the Map app
//! (docs/live-ingest.md#walk-export). Like the demo session file (#16) it is
//! one exact manifest line and one uncompressed JSONL asset whose length
//! and SHA-256 the manifest records. Unlike the demo file nothing is
//! regenerated on import: a live walk has no pinned simulator, so the file
//! holds the committed journal itself, in the gateway's strict
//! [`CommittedEventDto`] encoding, plus the admitted pose positions, which
//! are not scene events.
//!
//! The body is a `Walk` header (site frame, anchor origin, dropped trail
//! points), then `Pose` lines in admission order, then `Event` lines in
//! sequence. No raw video, depth image, GPS sample or georeference is
//! written; the site anchor is, and in GPS mode it is a real location.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use verimap_domain::{
    Authority, EVENT_SCHEMA_VERSION, EventPayload, Provenance, ScenePoint, SiteFrame,
};
use verimap_protocol::U64String;
use verimap_protocol::journal::{CommittedEventDto, MAX_EVENT_BYTES};
use verimap_protocol::live::LiveAnchorOriginDto;
use verimap_protocol::scene::PointMmDto;
use verimap_protocol::site::SiteDto;

use super::{
    CAMERA_TRANSFORM_VERSION, DEPTH_SOURCE, EPOCH, LIVE_SITE_ID, LiveSession, live_bounds,
};
use crate::ARCHIVE_OBJECT_LIMIT;

/// Largest walk file, the same budget as a demo session file.
pub const WALK_MAX_BYTES: usize = 32 * 1024 * 1024;
/// Pose positions a walk keeps; older ones are dropped and counted.
pub const WALK_TRAIL_LIMIT: usize = 4096;
/// Room for the manifest line within [`WALK_MAX_BYTES`].
const MANIFEST_RESERVE: usize = 512;
/// Longest body line: one encoded event and its record wrapper.
const MAX_LINE: usize = MAX_EVENT_BYTES + 64;

/// Why a walk was not exported or opened. Nothing changes on failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WalkError {
    /// The session has no scene frame yet (GPS mode before the first fix).
    NotAnchored,
    /// Malformed, inconsistent, or not a live walk.
    Invalid,
    /// A recorded pose is unreachable during replay.
    PoseAfterClock,
    /// Over the file, line, trail, object or journal bound.
    Limit,
    /// Unsupported manifest, or the integrity digest does not match.
    Manifest,
}

impl core::fmt::Display for WalkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::NotAnchored => "The walk has no scene frame yet; wait for the anchor",
            Self::Invalid => "Invalid or incomplete live walk",
            Self::PoseAfterClock => "Walk contains a pose beyond the final scene tick",
            Self::Limit => "Walk exceeds the 32 MiB file, trail, object or journal limit",
            Self::Manifest => "Unsupported walk manifest or integrity check failed",
        })
    }
}

impl std::error::Error for WalkError {}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    site: SiteDto,
    origin: LiveAnchorOriginDto,
    trail_dropped: U64String,
}

#[derive(Debug, Serialize, Deserialize)]
enum Line {
    Walk(Header),
    /// Live scene tick and position in scene millimetres.
    Pose(U64String, i64, i64, i64),
    Event(CommittedEventDto),
}

/// A walk opened from a file: its rebuilt authority and pose trail.
#[derive(Debug, Clone)]
pub struct Walk {
    /// Every recorded event re-applied by the shared reducer.
    pub authority: Authority,
    /// Pose positions by live scene tick, in admission order.
    pub trail: Vec<(u64, ScenePoint)>,
    /// How the recorded scene frame got its anchor.
    pub origin: LiveAnchorOriginDto,
    /// Earlier poses the recorder no longer held.
    pub trail_dropped: u64,
}

impl Walk {
    /// Distinct observation sources the journal names, sorted.
    pub fn sources(&self) -> Vec<String> {
        let sources: BTreeSet<&str> = self
            .authority
            .journal()
            .iter()
            .filter_map(|e| match &e.provenance {
                Provenance::Observation(o) => Some(o.source.as_str()),
                _ => None,
            })
            .collect();
        sources.into_iter().map(str::to_owned).collect()
    }
}

fn manifest(body: &str) -> String {
    format!(
        "VeriMap-walk/1 site={LIVE_SITE_ID} schema={EVENT_SCHEMA_VERSION} camera_transform={CAMERA_TRANSFORM_VERSION} asset=walk.jsonl bytes={} sha256={:x}",
        body.len(),
        Sha256::digest(body)
    )
}

/// Every field is a string, integer, float or enum, so serialization cannot
/// fail; an empty line would be refused on import.
fn append(body: &mut String, line: &Line, limit: usize) -> Result<(), WalkError> {
    let text = serde_json::to_string(line).unwrap_or_default();
    if body.len() + text.len() + 1 > limit - MANIFEST_RESERVE {
        return Err(WalkError::Limit);
    }
    body.push_str(&text);
    body.push('\n');
    Ok(())
}

fn parse(line: &str) -> Result<Line, WalkError> {
    if line.len() > MAX_LINE {
        return Err(WalkError::Limit);
    }
    serde_json::from_str(line).map_err(|_| WalkError::Invalid)
}

impl LiveSession {
    /// Keeps the newest [`WALK_TRAIL_LIMIT`] admitted pose positions.
    pub(super) fn record_trail(&mut self, tick: u64, position: PointMmDto) {
        if self.trail.len() == WALK_TRAIL_LIMIT {
            self.trail.pop_front();
            self.trail_dropped += 1;
        }
        self.trail.push_back((tick, position));
    }

    /// The walk as a session file for the Map app. Built from the committed
    /// journal and the admitted poses only.
    pub fn export_walk(&self) -> Result<String, WalkError> {
        self.export_walk_within(WALK_MAX_BYTES)
    }

    fn export_walk_within(&self, limit: usize) -> Result<String, WalkError> {
        let anchored = self.anchored.as_ref().ok_or(WalkError::NotAnchored)?;
        let mut body = String::new();
        let header = Header {
            site: SiteDto::from(anchored.authority.store().site()),
            origin: anchored.dto.origin,
            trail_dropped: self.trail_dropped.into(),
        };
        append(&mut body, &Line::Walk(header), limit)?;
        for (tick, p) in &self.trail {
            let pose = Line::Pose((*tick).into(), p.x_mm, p.y_mm, p.z_mm);
            append(&mut body, &pose, limit)?;
        }
        for event in anchored.authority.journal() {
            append(&mut body, &Line::Event(event.into()), limit)?;
        }
        Ok(format!("{}\n{body}", manifest(&body)))
    }
}

/// Validates a walk file completely before anything is shown: size,
/// manifest digest, line bounds, the site frame, every pose against its
/// bounds, and every event through the strict decoder and the reducer.
pub fn import_walk(file: &str) -> Result<Walk, WalkError> {
    import_walk_within(file, ARCHIVE_OBJECT_LIMIT)
}

fn import_walk_within(file: &str, object_limit: usize) -> Result<Walk, WalkError> {
    if file.len() > WALK_MAX_BYTES {
        return Err(WalkError::Limit);
    }
    let (header, body) = file.split_once('\n').ok_or(WalkError::Invalid)?;
    if header != manifest(body) || !body.ends_with('\n') {
        return Err(WalkError::Manifest);
    }
    let mut lines = body.lines();
    let Line::Walk(walk) = parse(lines.next().unwrap_or_default())? else {
        return Err(WalkError::Invalid);
    };
    let site = SiteFrame::try_from(&walk.site).map_err(|_| WalkError::Invalid)?;
    if site.id().as_str() != LIVE_SITE_ID
        || site.bounds() != &live_bounds().map_err(|_| WalkError::Invalid)?
    {
        return Err(WalkError::Invalid);
    }
    let mut trail: Vec<(u64, ScenePoint)> = Vec::new();
    let mut events = Vec::new();
    let mut chunks = BTreeSet::new();
    for line in lines {
        match parse(line)? {
            Line::Pose(tick, x, y, z) => {
                if trail.len() >= WALK_TRAIL_LIMIT {
                    return Err(WalkError::Limit);
                }
                let point = ScenePoint::new(x, y, z).map_err(|_| WalkError::Invalid)?;
                let ordered = trail.last().is_none_or(|(last, _)| *last <= tick.0);
                if !events.is_empty() || !ordered || !site.bounds().contains(&point) {
                    return Err(WalkError::Invalid);
                }
                trail.push((tick.0, point));
            }
            Line::Event(dto) => {
                if events.len() >= Authority::DEFAULT_JOURNAL_LIMIT {
                    return Err(WalkError::Limit);
                }
                let event = dto.to_domain().map_err(|_| WalkError::Invalid)?;
                // Only depth chunks occupy live scene slots. Bound distinct
                // IDs before restore starts cloning the store for checkpoints.
                match (&event.payload, &event.provenance) {
                    (EventPayload::ClockAdvanced { .. }, Provenance::Clock) => {}
                    (EventPayload::ChunkReplaced { chunk }, Provenance::Observation(source))
                        if source.source.as_str() == DEPTH_SOURCE =>
                    {
                        if !chunk.id().intersects_xy(site.bounds()) {
                            return Err(WalkError::Invalid);
                        }
                        chunks.insert(chunk.id());
                        if chunks.len() > object_limit {
                            return Err(WalkError::Limit);
                        }
                    }
                    _ => return Err(WalkError::Invalid),
                }
                events.push(event);
            }
            Line::Walk(_) => return Err(WalkError::Invalid),
        }
    }
    let limit = Authority::DEFAULT_JOURNAL_LIMIT;
    let authority =
        Authority::restore(site, EPOCH, limit, events).map_err(|_| WalkError::Invalid)?;
    if trail
        .last()
        .is_some_and(|(tick, _)| *tick > authority.store().tick())
    {
        return Err(WalkError::PoseAfterClock);
    }
    Ok(Walk {
        authority,
        trail,
        origin: walk.origin,
        trail_dropped: walk.trail_dropped.0,
    })
}

#[cfg(test)]
mod tests {
    use super::super::AnchorPolicy;
    use super::*;
    use serde_json::json;
    use verimap_domain::{
        CELL_COUNT, Cell, ChunkId, Command, ObservationRef, SCENE_FRAME, SourceId, SurfaceChunk,
    };

    const T0: u64 = 5_000_000;

    fn hello() -> String {
        json!({"v":1,"kind":"hello","source":"a1b2c3d4e5f60718293a4b5c6d7e8f90",
            "clock":"phone-perf","wall_unix_ms":"1765800000000","t_us":T0.to_string(),"ua":"test"})
        .to_string()
    }

    fn fix(seq: u64, dt_us: u64, lat: f64) -> String {
        json!({"v":1,"kind":"gps","seq":seq.to_string(),"t_us":(T0 + dt_us).to_string(),
            "fix_unix_ms":"1765800000500","lat_deg":lat,"lon_deg":-98.35,
            "alt_ellipsoid_m":0.0,"h_acc_m":4.0,"v_acc_m":3.0,
            "heading_deg":null,"speed_mps":null})
        .to_string()
    }

    fn orientation(seq: u64, dt_us: u64) -> String {
        json!({"v":1,"kind":"orientation","seq":seq.to_string(),"t_us":(T0 + dt_us).to_string(),
            "absolute":false,"quat_xyzw":[0.0,0.0,0.0,1.0]})
        .to_string()
    }

    /// A GPS walk north with one mapped chunk in the middle of it.
    fn walk() -> LiveSession {
        let mut s = LiveSession::new(AnchorPolicy::default()).unwrap();
        s.push_batch(&[hello(), fix(0, 100_000, 38.75), fix(1, 600_000, 38.750_01)]);
        observe_chunk(&mut s, 0, 1, -1400);
        s.push_batch(&[fix(2, 1_100_000, 38.750_02)]);
        s
    }

    fn observe_chunk(s: &mut LiveSession, ix: i32, sequence: u64, height: i32) {
        let mut cells = [Cell::unknown(); CELL_COUNT];
        cells[33] = Cell::observed(height, 0).unwrap();
        let chunk = SurfaceChunk::from_cells(ChunkId::new(ix, 0).unwrap(), SCENE_FRAME, &cells);
        let authority = &mut s.anchored.as_mut().unwrap().authority;
        authority
            .submit(Command::ObserveChunk {
                chunk: chunk.unwrap(),
                source: ObservationRef {
                    source: SourceId::new("source", DEPTH_SOURCE).unwrap(),
                    sequence,
                },
            })
            .unwrap();
    }

    fn file(body: &str) -> String {
        format!("{}\n{body}", manifest(body))
    }

    fn body(archive: &str) -> String {
        archive.split_once('\n').unwrap().1.to_owned()
    }

    #[test]
    fn a_walk_round_trips_its_journal_state_and_trail() {
        let s = walk();
        let archive = s.export_walk().unwrap();
        assert!(archive.starts_with("VeriMap-walk/1 site=live-phone "));
        let opened = import_walk(&archive).unwrap();
        let authority = s.authority().unwrap();
        assert_eq!(opened.authority.journal(), authority.journal());
        assert_eq!(
            opened.authority.store().state_hash(),
            authority.store().state_hash()
        );
        assert_eq!(opened.authority.store().chunks().count(), 1);
        assert_eq!(opened.trail.len(), 3);
        assert!(opened.trail[2].1.y_mm() > opened.trail[0].1.y_mm());
        assert_eq!(opened.origin, LiveAnchorOriginDto::FirstFix);
        assert_eq!(opened.trail_dropped, 0);
        assert_eq!(opened.sources(), ["phone-live-depth"]);
        assert!(
            !archive.contains("38.750"),
            "no GPS samples, only the anchor"
        );
    }

    #[test]
    fn a_local_walk_records_its_nominal_frame() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        s.push_batch(&[hello(), orientation(0, 100_000)]);
        let opened = import_walk(&s.export_walk().unwrap()).unwrap();
        assert_eq!(opened.origin, LiveAnchorOriginDto::LocalNominal);
        assert_eq!(opened.trail.len(), 1);
    }

    #[test]
    fn exports_need_an_anchor_and_stay_within_the_budget() {
        let waiting = LiveSession::new(AnchorPolicy::default()).unwrap();
        assert_eq!(waiting.export_walk(), Err(WalkError::NotAnchored));
        let s = walk();
        let size = s.export_walk().unwrap().len();
        for cut in [MANIFEST_RESERVE + 10, size - 100, size - 1_000] {
            assert_eq!(s.export_walk_within(cut), Err(WalkError::Limit));
        }
        assert_eq!(
            s.export_walk_within(size + MANIFEST_RESERVE).unwrap(),
            s.export_walk().unwrap()
        );
        for e in [
            WalkError::NotAnchored,
            WalkError::Invalid,
            WalkError::PoseAfterClock,
            WalkError::Limit,
            WalkError::Manifest,
        ] {
            assert!(!e.to_string().is_empty());
        }
    }

    #[test]
    fn the_trail_keeps_the_newest_poses_and_counts_the_rest() {
        let mut s = walk();
        let origin = PointMmDto {
            x_mm: 0,
            y_mm: 0,
            z_mm: 0,
        };
        let tick = s.authority().unwrap().store().tick();
        for _ in 0..WALK_TRAIL_LIMIT {
            s.record_trail(tick, origin);
        }
        assert_eq!(s.trail.len(), WALK_TRAIL_LIMIT);
        assert_eq!(s.trail_dropped, 3);
        let opened = import_walk(&s.export_walk().unwrap()).unwrap();
        assert_eq!(opened.trail_dropped, 3);
        let b = body(&s.export_walk().unwrap());
        let (head, rest) = b.split_once('\n').unwrap();
        let extra = file(&format!("{head}\n{{\"Pose\":[\"0\",0,0,0]}}\n{rest}"));
        assert_eq!(import_walk(&extra).unwrap_err(), WalkError::Limit);
    }

    #[test]
    fn poses_must_be_reachable_even_without_clock_events() {
        let archive = body(&walk().export_walk().unwrap());
        let head = archive.lines().next().unwrap();
        let at = |tick| file(&format!("{head}\n{{\"Pose\":[\"{tick}\",0,0,0]}}\n"));
        assert_eq!(import_walk(&at(0)).unwrap().trail.len(), 1);
        assert_eq!(
            import_walk(&at(100)).unwrap_err(),
            WalkError::PoseAfterClock
        );
    }

    #[test]
    fn operator_events_are_refused_even_in_a_validly_hashed_archive() {
        let mut s = LiveSession::new(AnchorPolicy::local()).unwrap();
        for i in 0..=ARCHIVE_OBJECT_LIMIT {
            s.anchored
                .as_mut()
                .unwrap()
                .authority
                .submit(Command::AddMarker {
                    label: "marker".into(),
                    position: ScenePoint::new(1, 2, 0).unwrap(),
                    placement: verimap_domain::Placement::GroundPlane,
                })
                .unwrap();
            if i == 0 || i == ARCHIVE_OBJECT_LIMIT {
                let archive = s.export_walk().unwrap();
                assert_eq!(import_walk(&archive).unwrap_err(), WalkError::Invalid);
            }
        }
    }

    #[test]
    fn only_live_depth_geometry_within_the_object_budget_is_restored() {
        let archive = walk().export_walk().unwrap();
        let b = body(&archive);
        for changed in [
            b.replace(DEPTH_SOURCE, "another-camera"),
            b.replace("\"ix\":0", "\"ix\":100"),
            b.replace("\"min_mm\":-1000000", "\"min_mm\":-2000000"),
        ] {
            assert_ne!(changed, b);
            assert_eq!(
                import_walk(&file(&changed)).unwrap_err(),
                WalkError::Invalid
            );
        }
        // A full file hits the byte limit first, so exercise the distinct
        // chunk budget with one slot and two valid observations.
        let mut s = walk();
        observe_chunk(&mut s, 0, 2, 100);
        observe_chunk(&mut s, 1, 2, 100);
        let archive = s.export_walk().unwrap();
        let opened = import_walk_within(&archive, 2).unwrap();
        assert_eq!(opened.authority.store().chunks().count(), 2);
        assert_eq!(
            import_walk_within(&archive, 1).unwrap_err(),
            WalkError::Limit
        );
    }

    #[test]
    fn files_are_checked_before_anything_is_rebuilt() {
        let archive = walk().export_walk().unwrap();
        let b = body(&archive);
        let refused = |text: &str| import_walk(text).unwrap_err();
        assert_eq!(refused(&"x".repeat(WALK_MAX_BYTES + 1)), WalkError::Limit);
        assert_eq!(refused("no newline"), WalkError::Invalid);
        assert_eq!(
            refused(&archive.replace("sha256=", "sha256=0")),
            WalkError::Manifest
        );
        assert_eq!(refused(&file(b.trim_end())), WalkError::Manifest);
        assert_eq!(refused(&file("")), WalkError::Manifest);
        assert_eq!(refused(&file("\n")), WalkError::Invalid);
        let long = format!("{}\n", "x".repeat(MAX_LINE + 1));
        assert_eq!(refused(&file(&long)), WalkError::Limit);
        let (head, rest) = b.split_once('\n').unwrap();
        let (pose, events) = rest.split_once('\n').unwrap();
        // The header must come first, once.
        assert_eq!(refused(&file(rest)), WalkError::Invalid);
        assert_eq!(
            refused(&file(&format!("{head}\n{head}\n{rest}"))),
            WalkError::Invalid
        );
        // Another site, or a site frame that does not validate.
        let other = head.replace("live-phone", "demo-site");
        assert_eq!(
            refused(&file(&format!("{other}\n{rest}"))),
            WalkError::Invalid
        );
        let bad = head.replace("\"min_mm\":-1000000", "\"min_mm\":2000000");
        assert_ne!(bad, head);
        assert_eq!(
            refused(&file(&format!("{bad}\n{rest}"))),
            WalkError::Invalid
        );
        // Poses: in tick order, before the events, inside the scene bounds.
        let late = format!("{head}\n{events}{pose}\n");
        assert_eq!(refused(&file(&late)), WalkError::Invalid);
        let back = format!("{head}\n{rest}").replacen(
            pose,
            &format!("{{\"Pose\":[\"99\",0,0,0]}}\n{pose}"),
            1,
        );
        assert_eq!(refused(&file(&back)), WalkError::Invalid);
        let outside = format!("{head}\n{{\"Pose\":[\"0\",0,0,400000]}}\n{rest}");
        assert_eq!(refused(&file(&outside)), WalkError::Invalid);
        let huge = format!("{head}\n{{\"Pose\":[\"0\",0,0,1000000000000]}}\n{rest}");
        assert_eq!(refused(&file(&huge)), WalkError::Invalid);
        // Events: strict decoding, then the reducer in sequence.
        let current = format!("\"schema\":{EVENT_SCHEMA_VERSION}");
        let wrong = format!("{head}\n{rest}").replacen(&current, "\"schema\":99", 1);
        assert_eq!(refused(&file(&wrong)), WalkError::Invalid);
        let mut lines: Vec<&str> = b.lines().collect();
        let n = lines.len();
        lines.swap(n - 1, n - 2);
        let swapped = lines.iter().map(|l| format!("{l}\n")).collect::<String>();
        assert_eq!(refused(&file(&swapped)), WalkError::Invalid);
    }

    #[test]
    fn the_journal_bound_applies_before_rebuilding() {
        let s = walk();
        let b = body(&s.export_walk().unwrap());
        let event = b.lines().last().unwrap();
        let mut many = b.clone();
        let line = format!("{event}\n");
        many.reserve(line.len() * Authority::DEFAULT_JOURNAL_LIMIT);
        for _ in 0..Authority::DEFAULT_JOURNAL_LIMIT {
            many.push_str(&line);
        }
        assert!(many.len() <= WALK_MAX_BYTES);
        assert_eq!(import_walk(&file(&many)).unwrap_err(), WalkError::Limit);
    }
}
