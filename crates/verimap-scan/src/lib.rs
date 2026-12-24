//! The saved scan: what a scan folder holds, and the only way into a room.
//!
//! Outside tools make the 3D data. [`RoomScans`] checks every byte of it and
//! then saves the scan completely or not at all. `docs/scan-format.md`
//! describes the folder for people and other programs.
//!
//! ```no_run
//! # fn build() -> verimap_scan::Build { unimplemented!() }
//! use std::path::Path;
//! use verimap_scan::*;
//!
//! // The app chooses a random number for each room and gives it a folder.
//! let room = RoomId::parse("0f1e2d3c4b5a69788796a5b4c3d2e1f0").ok_or("not a room")?;
//! let scans = RoomScans::open(Path::new("rooms/0f1e2d3c4b5a69788796a5b4c3d2e1f0"), room)?;
//!
//! // On the PC: the results of the 3D tools become the next version.
//! let build: Build = build();
//! let scan = scans.add(&build)?;
//! println!("saved version {}", scan.manifest().version);
//!
//! // On the phone, or from a backup: a whole scan folder arrives.
//! match scans.accept(Path::new("arrived")) {
//!     Ok(Saved::New(scan)) => println!("saved {}", scan.id()),
//!     Ok(Saved::Already(scan)) => println!("had {}", scan.id()),
//!     Err(error) => println!("{error}"),
//! }
//!
//! // To show it. An unknown size stays unknown.
//! let newest = scans.versions()?.last().copied().ok_or("no scan yet")?;
//! let scan = scans.load(newest)?;
//! let splats = scan.path(&Kind::Splats).or(scan.path(&Kind::PhoneSplats));
//! println!("{splats:?} {:?}", scan.manifest().scale);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![forbid(unsafe_code)]

mod content;
mod disk;
mod error;
mod hex;
mod manifest;
mod names;
mod path;
mod ply;
mod splats;
mod store;
mod surface;

pub use error::{Refusal, ScanError};
pub use hex::{FileHash, Hex, RoomId};
pub use manifest::{
    Contents, FileEntry, Kind, Manifest, Recording, RecordingKind, Scale, ScaleSource, Tool, Up,
    UpSource,
};
pub use path::{CameraPath, Frame, Pose, RecordingPath};
pub use store::{Build, PartFile, RoomScans, Saved, Scan};

/// What `format` says in every `scan.json`.
pub const FORMAT: &str = "verimap-scan";
/// The major version of the format that this crate reads and writes.
pub const MAJOR: u64 = 1;
/// The newest minor version that this crate knows completely.
pub const MINOR: u64 = 0;

/// The file that describes the scan.
const SCAN_FILE: &str = "scan.json";
/// The file that is written last.
const SEAL_FILE: &str = "seal.txt";

/// The most splats in one file.
pub const MAX_SPLATS: usize = 5_000_000;
/// The most corners of a walking surface.
pub const MAX_CORNERS: usize = 2_000_000;
/// The most triangles of a walking surface.
pub const MAX_TRIANGLES: usize = 4_000_000;
/// The most frames of a camera path.
pub const MAX_FRAMES: usize = 100_000;
/// How far from the origin something can be, in scan units.
pub const MAX_COORDINATE: f32 = 1_000_000.0;
/// The most files listed in `scan.json`.
pub const MAX_FILES: usize = 16;
/// The most source recordings of one scan.
pub const MAX_RECORDINGS: usize = 64;
/// The most tools listed for one scan.
pub const MAX_TOOLS: usize = 32;
/// The largest `scan.json`, in bytes.
pub const MAX_MANIFEST_BYTES: u64 = 256 * 1024;

/// The largest accepted file, in bytes.
fn most_bytes(kind: &Kind) -> u64 {
    match kind {
        // 62 values of 4 bytes for each splat, and the header.
        Kind::Splats | Kind::PhoneSplats => MAX_SPLATS as u64 * 248 + 65_536,
        Kind::WalkingSurface => 80_000_000,
        Kind::CameraPath => 32 << 20,
        Kind::Unknown(_) => 256 << 20,
    }
}

#[cfg(test)]
#[path = "../tests/made_up/mod.rs"]
mod made_up;
