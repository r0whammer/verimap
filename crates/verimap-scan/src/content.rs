//! Which check belongs to which kind of file.

use std::io::BufRead;

use crate::{
    MAX_SPLATS,
    error::Problem,
    manifest::{Kind, Recording},
    path, splats, surface,
};

/// What a file really holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Measured {
    /// Splats, triangles or frames.
    pub count: usize,
    /// The farthest coordinate, in scan units.
    pub reach: f64,
}

/// The largest accepted file, in bytes.
pub(crate) fn most_bytes(kind: &Kind) -> u64 {
    match kind {
        // 62 values of 4 bytes for each splat, and the header.
        Kind::Splats | Kind::PhoneSplats => MAX_SPLATS as u64 * 248 + 65_536,
        Kind::WalkingSurface => 80_000_000,
        Kind::CameraPath => 32 << 20,
        Kind::Unknown(_) => 256 << 20,
    }
}

/// Reads and checks a whole file of `bytes` bytes. `None` for a kind that only
/// newer apps know.
pub(crate) fn check(
    kind: &Kind,
    reader: &mut impl BufRead,
    bytes: u64,
    recordings: &[Recording],
) -> Result<Option<Measured>, Problem> {
    match kind {
        Kind::Splats | Kind::PhoneSplats => splats::check(reader, bytes).map(Some),
        Kind::WalkingSurface => surface::check(reader, bytes).map(Some),
        Kind::CameraPath => path::check(reader, recordings).map(Some),
        Kind::Unknown(_) => Ok(None),
    }
}
