//! The grid of small cubes that patches are looked up in.

use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};

use crate::numeric::{V3, floor};

/// Whole-number coordinates of a cube.
pub type Cell = [i32; 3];

pub fn cell_of(point: V3, cells_per_m: f32) -> Cell {
    point.map(|v| floor(v * cells_per_m))
}

/// The world coordinate of the middle of a cell.
pub fn middle(cell: i32, cell_size: f32) -> f32 {
    (cell as f32 + 0.5) * cell_size
}

/// Packs a cell into one number, 21 bits per axis. That covers more than the
/// largest accepted position divided by the smallest patch.
pub fn key([x, y, z]: Cell) -> u64 {
    let bits = |v: i32| u64::from(v.cast_unsigned() & 0x1F_FFFF);
    bits(x) << 42 | bits(y) << 21 | bits(z)
}

/// A fixed hash. The standard one starts from a random number, which would
/// make the time per update differ between runs.
#[derive(Debug, Default, Clone, Copy)]
pub struct CellHasher(u64);

impl Hasher for CellHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u64(u64::from(*byte));
        }
    }

    fn write_u64(&mut self, value: u64) {
        let mixed = (self.0 ^ value).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        self.0 = mixed ^ (mixed >> 32);
    }
}

/// A table from [`key`]s to numbers. It is never iterated, so its internal
/// order cannot influence a result.
pub type CellMap<T> = HashMap<u64, T, BuildHasherDefault<CellHasher>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_cover_negative_coordinates_without_overlap() {
        assert_eq!(cell_of([0.0, 0.049, 0.051], 20.0), [0, 0, 1]);
        assert_eq!(cell_of([-0.001, -0.05, -0.051], 20.0), [-1, -1, -2]);
        assert!((middle(-1, 0.05) + 0.025).abs() < 1e-7);
        for cell in [-50_000, -1, 0, 1, 50_000] {
            let point = [middle(cell, 0.02); 3];
            assert_eq!(cell_of(point, 1.0 / 0.02), [cell; 3]);
        }
    }

    #[test]
    fn every_reachable_cell_has_its_own_key() {
        let far = 50_500;
        let mut keys = std::collections::BTreeSet::new();
        for x in [-far, -1, 0, 1, far] {
            for y in [-far, -1, 0, 1, far] {
                for z in [-far, -1, 0, 1, far] {
                    keys.insert(key([x, y, z]));
                }
            }
        }
        assert_eq!(keys.len(), 125);
    }

    #[test]
    fn the_hash_is_fixed() {
        let mut a = CellHasher::default();
        a.write(&[1, 2]);
        let mut b = CellHasher::default();
        b.write_u64(1);
        b.write_u64(2);
        assert_eq!(a.finish(), b.finish());
        let mut c = CellHasher::default();
        c.write_u64(1);
        assert_eq!(c.finish(), 0x9E37_79B9_7F4A_7C15 ^ 0x9E37_79B9);
    }
}
