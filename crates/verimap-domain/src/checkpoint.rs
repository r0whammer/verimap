//! Rebuilding a [`SceneStore`] from its canonical encoding, so a replica can
//! bootstrap from a checkpoint at sequence N instead of replaying from 1.
//!
//! The bytes are untrusted. Every value goes through the same validating
//! constructors that events use, the result must encode back to exactly the
//! same bytes (so tombstones, histories, ordering and the restored set are
//! all accounted for), and no revision may be ahead of the checkpoint's
//! sequence. A checkpoint that passes is a state the reducer can continue
//! from; whether it is the authority's state is checked separately, by its
//! state hash.

use std::collections::{BTreeMap, BTreeSet};

use crate::store::Record;
use crate::{
    Annotation, CELL_COUNT, Cell, ChunkId, Confidence, Entity, EntityClass, ObjectId,
    ObservationRef, Placement, ScenePoint, SceneStore, SiteFrame, SourceId, SurfaceChunk, TrackFix,
    Uncertainty,
};

/// Largest accepted checkpoint encoding, in bytes: about 1,000 tracks with
/// full histories plus a fully observed 200 m site, with headroom.
pub const MAX_CHECKPOINT_BYTES: usize = 8 * 1024 * 1024;

/// Why checkpoint bytes were refused. Nothing is built from refused bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckpointError {
    /// Larger than [`MAX_CHECKPOINT_BYTES`].
    TooLarge,
    /// Truncated, an unknown tag, or a value the domain does not accept.
    Malformed,
    /// Decodes, but is not the canonical encoding of what it decodes to
    /// (another site, unsorted or repeated IDs, a field the state derives).
    NotCanonical,
    /// A record revision of zero or after the checkpoint's sequence.
    RevisionAhead,
}

impl core::fmt::Display for CheckpointError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::TooLarge => "the checkpoint is larger than the limit",
            Self::Malformed => "the checkpoint is truncated or holds an invalid value",
            Self::NotCanonical => "the checkpoint is not in canonical form for this site",
            Self::RevisionAhead => "the checkpoint has a revision outside its sequence",
        })
    }
}

impl std::error::Error for CheckpointError {}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (head, rest) = self.bytes.split_at_checked(n)?;
        self.bytes = rest;
        Some(head)
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.array()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.array()?))
    }

    /// A count. Each counted item takes at least one byte, so a count
    /// above the remaining length is refused before any loop or allocation.
    fn len(&mut self) -> Option<usize> {
        usize::try_from(self.u64()?)
            .ok()
            .filter(|n| *n <= self.bytes.len())
    }

    fn str(&mut self) -> Option<&'a str> {
        let n = self.len()?;
        core::str::from_utf8(self.take(n)?).ok()
    }

    fn id(&mut self) -> Option<ObjectId> {
        ObjectId::parse("checkpoint.id", self.str()?).ok()
    }

    fn point(&mut self) -> Option<ScenePoint> {
        ScenePoint::new(self.i64()?, self.i64()?, self.i64()?).ok()
    }

    fn fix(&mut self) -> Option<TrackFix> {
        Some(TrackFix {
            acquired_tick: self.u64()?,
            position: self.point()?,
            uncertainty: Uncertainty::new(self.u32()?).ok()?,
            confidence: Confidence::new(self.u16()?).ok()?,
        })
    }

    fn source(&mut self) -> Option<ObservationRef> {
        Some(ObservationRef {
            source: SourceId::new("checkpoint.source", self.str()?).ok()?,
            sequence: self.u64()?,
        })
    }

    fn placement(&mut self) -> Option<Placement> {
        [Placement::GroundPlane, Placement::OperatorHeight]
            .into_iter()
            .find(Some(self.str()?).map(|s| move |p: &Placement| p.as_str() == s)?)
    }

    fn record<T>(&mut self, value: impl FnOnce(&mut Self) -> Option<T>) -> Option<Record<T>> {
        match self.u8()? {
            1 => Some(Record::Live {
                revision: self.u64()?,
                value: value(self)?,
            }),
            2 => Some(Record::Deleted {
                revision: self.u64()?,
            }),
            _ => None,
        }
    }

    fn records<T>(
        &mut self,
        mut value: impl FnMut(&mut Self, &ObjectId) -> Option<T>,
    ) -> Option<BTreeMap<ObjectId, Record<T>>> {
        let mut out = BTreeMap::new();
        for _ in 0..self.len()? {
            let id = self.id()?;
            let record = self.record(|r| value(r, &id))?;
            out.insert(id, record);
        }
        Some(out)
    }

    fn entity(&mut self, id: &ObjectId) -> Option<Entity> {
        let class = self.str()?;
        let class = EntityClass::ALL.into_iter().find(|c| c.as_str() == class)?;
        // The latest fix and source equal the newest history entry; the
        // canonical comparison checks that they were encoded that way.
        self.fix()?;
        self.source()?;
        let count = self.len()?;
        let mut entity: Option<Entity> = None;
        for _ in 0..count.min(Entity::HISTORY_LEN) {
            let (fix, source, revision) = (self.fix()?, self.source()?, self.u64()?);
            match entity.as_mut() {
                Some(e) => e.observe(fix, source, revision),
                None => entity = Some(Entity::new(id.clone(), class, fix, source, revision)),
            }
        }
        entity
    }

    fn annotation(&mut self, id: &ObjectId) -> Option<Annotation> {
        let label = self.str()?;
        let x = self.i64()?;
        if x != i64::MIN {
            let point = ScenePoint::new(x, self.i64()?, self.i64()?).ok()?;
            return Annotation::marker(id.clone(), label, point, self.placement()?).ok();
        }
        let closed = self.u8()? != 0;
        let vertices = (0..self.len()?)
            .map(|_| self.point())
            .collect::<Option<Vec<_>>>()?;
        match self.placement()? {
            Placement::GroundPlane => Annotation::path(id.clone(), label, vertices, closed).ok(),
            Placement::OperatorHeight => {
                Annotation::correction(id.clone(), *vertices.first()?).ok()
            }
        }
    }

    fn chunk(&mut self, id: ChunkId) -> Option<SurfaceChunk> {
        let frame = self.str()?;
        let cells = (0..CELL_COUNT)
            .map(|_| {
                let (height, occupancy, known) = (self.i32()?, self.u16()?, self.u8()?);
                match known {
                    0 => Some(Cell::unknown()),
                    _ => Cell::observed(height, occupancy).ok(),
                }
            })
            .collect::<Option<Vec<_>>>()?;
        SurfaceChunk::from_cells(id, frame, &cells).ok()
    }

    fn store(&mut self, site: SiteFrame) -> Option<SceneStore> {
        self.take(crate::canonical::MAGIC.len())?;
        self.str()?;
        let (epoch, last_sequence, tick) = (self.u32()?, self.u64()?, self.u64()?);
        let entities = self.records(Self::entity)?;
        let annotations = self.records(Self::annotation)?;
        let mut chunks = BTreeMap::new();
        for _ in 0..self.len()? {
            let id = ChunkId::new(self.i32()?, self.i32()?).ok()?;
            let record = self.record(|r| r.chunk(id))?;
            chunks.insert(id, record);
        }
        let restored = (0..self.len()?)
            .map(|_| self.id())
            .collect::<Option<BTreeSet<_>>>()?;
        Some(SceneStore::from_parts(
            site,
            epoch,
            last_sequence,
            tick,
            entities,
            annotations,
            chunks,
            restored,
        ))
    }
}

impl SceneStore {
    /// Rebuilds the state that [`SceneStore::canonical_bytes`] encoded, for
    /// `site`. See the module documentation for what is checked.
    pub fn from_canonical_bytes(site: SiteFrame, bytes: &[u8]) -> Result<Self, CheckpointError> {
        if bytes.len() > MAX_CHECKPOINT_BYTES {
            return Err(CheckpointError::TooLarge);
        }
        let store = Reader { bytes }
            .store(site)
            .ok_or(CheckpointError::Malformed)?;
        if store.canonical_bytes() != bytes {
            return Err(CheckpointError::NotCanonical);
        }
        let last = store.last_sequence();
        if !store.revisions().all(|r| (1..=last).contains(&r)) {
            return Err(CheckpointError::RevisionAhead);
        }
        Ok(store)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Authority, Command, GeodeticAnchor, SceneBounds, SiteId, TrackTarget};

    pub(crate) fn site() -> SiteFrame {
        site_named("s")
    }

    fn site_named(id: &str) -> SiteFrame {
        SiteFrame::new(
            SiteId::new(id).unwrap(),
            "Site",
            GeodeticAnchor::new(1.0, 2.0, 0.0).unwrap(),
            SceneBounds::new((-100_000, 100_000), (-100_000, 100_000), (-20_000, 80_000)).unwrap(),
        )
        .unwrap()
    }

    fn point(x: i64, y: i64) -> ScenePoint {
        ScenePoint::new(x, y, 0).unwrap()
    }

    fn observe(a: &mut Authority, target: TrackTarget, x: i64) {
        let tick = a.store().tick();
        a.submit(Command::ObserveEntity {
            target,
            class: EntityClass::Vehicle,
            fix: TrackFix {
                acquired_tick: tick,
                position: point(x, 0),
                uncertainty: Uncertainty::new(500).unwrap(),
                confidence: Confidence::new(9_000).unwrap(),
            },
            source: ObservationRef {
                source: SourceId::new("source", "cam").unwrap(),
                sequence: tick * 10 + u64::from(x < 0),
            },
        })
        .unwrap();
    }

    fn chunk(ix: i32, known: usize) -> SurfaceChunk {
        let mut cells = vec![Cell::unknown(); CELL_COUNT];
        for (i, cell) in cells.iter_mut().take(known).enumerate() {
            let (height, occupancy) = (i32::try_from(i).unwrap(), u16::try_from(i % 3).unwrap());
            *cell = Cell::observed(height * 10, occupancy * 5_000).unwrap();
        }
        SurfaceChunk::from_cells(ChunkId::new(ix, 0).unwrap(), crate::SCENE_FRAME, &cells).unwrap()
    }

    /// An authority whose state holds every record kind: a live track with
    /// a full history and a deleted one, a marker, a polygon, a correction,
    /// a restored deletion, and live and deleted chunks.
    pub(crate) fn rich_authority() -> Authority {
        let mut a = Authority::new(site(), 3, 10_000);
        a.submit(Command::AdvanceClock { to_tick: 1 }).unwrap();
        observe(&mut a, TrackTarget::New, 0);
        let track = a.store().entities().next().unwrap().1.id().clone();
        for n in 2..=(Entity::HISTORY_LEN as u64 + 3) {
            a.submit(Command::AdvanceClock { to_tick: n }).unwrap();
            observe(
                &mut a,
                TrackTarget::Existing(track.clone()),
                i64::try_from(n).unwrap() * 100,
            );
        }
        observe(&mut a, TrackTarget::New, -5_000);
        let (revision, gone) = a
            .store()
            .entities()
            .find(|(_, e)| e.id() != &track)
            .map(|(r, e)| (r, e.id().clone()))
            .unwrap();
        a.submit(Command::RemoveEntity {
            id: gone,
            base_revision: revision,
        })
        .unwrap();
        a.submit(Command::AddMarker {
            label: "Gate".into(),
            position: point(1_000, 2_000),
            placement: Placement::GroundPlane,
        })
        .unwrap();
        a.submit(Command::PutPath {
            target: None,
            label: "Yard".into(),
            vertices: vec![point(0, 0), point(5_000, 0), point(0, 5_000)],
            closed: true,
        })
        .unwrap();
        a.submit(Command::PutCorrection {
            target: None,
            at: ScenePoint::new(3_500, 4_200, 1_250).unwrap(),
        })
        .unwrap();
        let (revision, marker) = a
            .store()
            .annotations()
            .find(|(_, x)| x.label() == "Gate")
            .map(|(r, x)| (r, x.id().clone()))
            .unwrap();
        a.submit(Command::DeleteAnnotation {
            id: marker.clone(),
            base_revision: revision,
        })
        .unwrap();
        let deleted = a.store().last_sequence();
        a.submit(Command::UndoAnnotation {
            id: marker,
            base_revision: deleted,
        })
        .unwrap();
        a.submit(Command::ReplaceChunk {
            chunk: chunk(0, 40),
        })
        .unwrap();
        a.submit(Command::ReplaceChunk {
            chunk: chunk(-1, 0),
        })
        .unwrap();
        a.submit(Command::DeleteChunk {
            id: ChunkId::new(-1, 0).unwrap(),
            base_revision: a.store().last_sequence(),
        })
        .unwrap();
        a
    }

    fn rich_store() -> SceneStore {
        rich_authority().store().clone()
    }

    #[test]
    fn every_record_kind_round_trips() {
        let store = rich_store();
        let bytes = store.canonical_bytes();
        let decoded = SceneStore::from_canonical_bytes(site(), &bytes).unwrap();
        assert_eq!(decoded, store);
        let empty = SceneStore::new(site(), 7);
        let decoded = SceneStore::from_canonical_bytes(site(), &empty.canonical_bytes());
        assert_eq!(decoded.unwrap(), empty);
    }

    #[test]
    fn a_decoded_checkpoint_continues_like_the_original() {
        let mut authority = rich_authority();
        let checkpoint =
            SceneStore::from_canonical_bytes(site(), &authority.store().canonical_bytes()).unwrap();
        authority
            .submit(Command::AdvanceClock {
                to_tick: authority.store().tick() + 500,
            })
            .unwrap();
        let mut replica = checkpoint;
        for event in authority
            .journal()
            .iter()
            .skip(usize::try_from(replica.last_sequence()).unwrap())
        {
            replica.apply(event).unwrap();
        }
        assert_eq!(&replica, authority.store());
    }

    #[test]
    fn every_truncation_and_extension_is_refused() {
        let bytes = rich_store().canonical_bytes();
        for n in 0..bytes.len() {
            let err = SceneStore::from_canonical_bytes(site(), &bytes[..n]).unwrap_err();
            assert!(matches!(
                err,
                CheckpointError::Malformed | CheckpointError::NotCanonical
            ));
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert_eq!(
            SceneStore::from_canonical_bytes(site(), &longer).unwrap_err(),
            CheckpointError::NotCanonical
        );
    }

    #[test]
    fn single_byte_corruption_never_builds_a_different_state() {
        let store = rich_store();
        let bytes = store.canonical_bytes();
        for i in 0..bytes.len() {
            for flip in [0x01u8, 0x80] {
                let mut corrupt = bytes.clone();
                corrupt[i] ^= flip;
                if let Ok(decoded) = SceneStore::from_canonical_bytes(site(), &corrupt) {
                    // Only a byte the canonical form permits can change, so
                    // the decoded state re-encodes to the corrupt bytes.
                    assert_eq!(decoded.canonical_bytes(), corrupt);
                }
            }
        }
    }

    #[test]
    fn oversized_or_foreign_or_ahead_checkpoints_are_refused() {
        let big = vec![0u8; MAX_CHECKPOINT_BYTES + 1];
        let err = SceneStore::from_canonical_bytes(site(), &big).unwrap_err();
        assert_eq!(err, CheckpointError::TooLarge);
        assert!(err.to_string().contains("larger"));
        let store = rich_store();
        let mut bytes = store.canonical_bytes();
        // Lower the sequence (after the magic, the site ID and the epoch)
        // below the records' revisions.
        let at = crate::canonical::MAGIC.len() + 8 + store.site().id().as_str().len() + 4;
        bytes[at..at + 8].copy_from_slice(&1u64.to_le_bytes());
        let err = SceneStore::from_canonical_bytes(site(), &bytes).unwrap_err();
        assert_eq!(err, CheckpointError::RevisionAhead);
        assert!(err.to_string().contains("revision"));
        let other = site_named("t");
        let err = SceneStore::from_canonical_bytes(other, &store.canonical_bytes()).unwrap_err();
        assert_eq!(err, CheckpointError::NotCanonical);
        assert!(err.to_string().contains("canonical"));
        assert!(CheckpointError::Malformed.to_string().contains("truncated"));
    }

    #[test]
    fn unknown_tags_and_names_are_malformed() {
        let mut r = Reader { bytes: &[3] };
        assert!(r.record(|_| Some(())).is_none());
        let mut bytes = 4u64.to_le_bytes().to_vec();
        bytes.extend_from_slice(b"none");
        assert!(Reader { bytes: &bytes }.placement().is_none());
        assert!(
            Reader {
                bytes: &u64::MAX.to_le_bytes()
            }
            .len()
            .is_none()
        );
    }
}
