//! Compare journal prefixes in native Rust and Node-hosted WASM via just test.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use verimap_domain::{
    Authority, CELL_COUNT, Cell, ChunkId, Command, SCENE_FRAME, SurfaceChunk, replay,
};
use verimap_sim::demo_site;

/// Hash each prefix so deletion cannot hide a mismatch in live cells.
#[cfg_attr(target_arch = "wasm32", wasm_bindgen::prelude::wasm_bindgen)]
pub fn chunk_hashes() -> String {
    let mut authority = Authority::new(demo_site().unwrap(), 1, 3);
    let id = ChunkId::containing(-1, -1).unwrap();
    let mut cells = vec![Cell::unknown(); CELL_COUNT];
    for cell in [
        Cell::observed(0, 0).unwrap(),
        Cell::observed(-200, 8000).unwrap(),
    ] {
        cells[CELL_COUNT - 1] = cell;
        let chunk = SurfaceChunk::from_cells(id, SCENE_FRAME, &cells).unwrap();
        authority.submit(Command::ReplaceChunk { chunk }).unwrap();
    }
    authority
        .submit(Command::DeleteChunk {
            id,
            base_revision: 2,
        })
        .unwrap();
    let journal = authority.journal();
    (1..=journal.len())
        .map(|end| {
            let store = replay(demo_site().unwrap(), 1, &journal[..end]).unwrap();
            format!("{:016x}", store.state_hash())
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    println!("{}", chunk_hashes());
}
