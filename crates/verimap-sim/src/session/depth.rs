//! Synthetic downward camera map product. Every ten ticks use the newest
//! already delivered pose (never the hidden trajectory). A scene-aligned
//! 11 m square samples a flat datum and periodic raised strips. These are
//! synthetic range returns, independent of image detections and truth meshes.
use super::*;
use std::collections::BTreeMap;
use verimap_domain::{
    CELL_COUNT, CHUNK_EDGE, Cell, ChunkId, ObservationRef, SCENE_FRAME, ScenePoint, Slot,
    SurfaceChunk,
};

pub(super) const SOURCE: &str = "camera-depth";

impl LocalSession {
    /// Latest depth batch in scene millimetres and its capture tick.
    pub fn depth_preview(&self) -> (u64, &[ScenePoint]) {
        (self.depth_tick, &self.depth_preview)
    }

    pub(super) fn capture_depth(&mut self, changes: &mut Changes) -> Result<(), CommandError> {
        let store = self.authority.store();
        let tick = store.tick();
        if !tick.is_multiple_of(10) {
            return Ok(());
        }
        self.depth_tick = tick;
        self.depth_preview.clear();
        let Some(pose) = self
            .poses
            .iter()
            .max_by_key(|p| p.acquired_tick)
            .filter(|p| tick.saturating_sub(p.acquired_tick) <= 5)
        else {
            return Ok(());
        };
        let cx = pose.position.x_mm().div_euclid(1000);
        let cy = pose.position.y_mm().div_euclid(1000);
        // At most four chunks, in stable key order even across the origin.
        let mut patches = BTreeMap::new();
        for y in cy - 5..=cy + 5 {
            for x in cx - 5..=cx + 5 {
                let raised = (x + y).rem_euclid(24) < 3;
                let (height, occupancy) = if raised { (750, 9000) } else { (0, 0) };
                let p = ScenePoint::new(x * 1000 + 500, y * 1000 + 500, height.into())?;
                if !store.site().bounds().contains(&p) {
                    continue;
                }
                // Four quarter-cell returns on each uniform product tile.
                // Include revisits even when the persistent cell is unchanged.
                for dy in [-250, 250] {
                    for dx in [-250, 250] {
                        self.depth_preview.push(ScenePoint::new(
                            p.x_mm() + dx,
                            p.y_mm() + dy,
                            p.z_mm(),
                        )?);
                    }
                }
                let id = ChunkId::containing(p.x_mm(), p.y_mm())?;
                if matches!(store.chunk_slot(&id), Slot::Deleted { .. }) {
                    continue;
                }
                let cells = patches.entry(id).or_insert_with(|| {
                    store
                        .chunk(&id)
                        .map_or([Cell::unknown(); CELL_COUNT], |(_, c)| *c.cells())
                });
                let east = usize::try_from((p.x_mm() - id.origin_x_mm()) / 1000)
                    .ok()
                    .ok_or(DomainError::OutsideSite { field: "east" })?;
                let north = usize::try_from((p.y_mm() - id.origin_y_mm()) / 1000)
                    .ok()
                    .ok_or(DomainError::OutsideSite { field: "north" })?;
                let cell = cells
                    .get_mut(north * CHUNK_EDGE + east)
                    .ok_or(DomainError::OutsideSite { field: "cell" })?;
                if !cell.is_known() {
                    *cell = Cell::observed(height, occupancy)?;
                }
            }
        }
        for (id, cells) in patches {
            if self
                .authority
                .store()
                .chunk(&id)
                .is_some_and(|(_, c)| c.cells() == &cells)
            {
                continue;
            }
            changes.merge(self.authority.submit(Command::ObserveChunk {
                chunk: SurfaceChunk::from_cells(id, SCENE_FRAME, &cells)?,
                source: ObservationRef {
                    source: SourceId::new("source", SOURCE)?,
                    sequence: tick,
                },
            })?);
        }
        Ok(())
    }
}
