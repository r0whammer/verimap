//! `report.json`: what was built, from what, how, and how far to trust it.

use serde::{Deserialize, Serialize};

use crate::cameras::Tried;
use crate::files::Listed;
use crate::stage::Step;
use crate::tools::Pack;

/// Everything about a build. It never names the recording or its folder.
#[derive(Debug, Serialize)]
pub struct Report {
    /// Name and version of this command.
    pub made_by: String,
    /// Stands for the recording, the settings and the tools.
    pub made_from: String,
    /// Whether the camera path passed every check. Without it, parts of the
    /// scan may be tilted or in the wrong place.
    pub trustworthy: bool,
    /// Why not, in words.
    pub doubts: Vec<String>,
    /// What the unit of length is.
    pub scale: &'static str,
    /// Splats in the scan.
    pub splats: u64,
    /// Pictures in the camera path.
    pub cameras: usize,
    /// The recording.
    pub recording: Recording,
    /// The settings.
    pub settings: Settings,
    /// The tools that made it.
    pub tools: Vec<Pack>,
    /// Which try at the camera path was used.
    pub method: &'static str,
    /// Every try.
    pub tried: Vec<Tried>,
    /// Each step and its time.
    pub steps: Vec<Step>,
    /// Sum of these times.
    pub seconds: f64,
    /// The other files of the build.
    pub files: Vec<Listed>,
}

/// What the scan was built from.
#[derive(Debug, Clone, Serialize)]
pub struct Recording {
    /// "video" or "pictures".
    pub kind: &'static str,
    /// Hash of the video, or of the hashes of all pictures in order.
    pub sha256: String,
    /// Total size.
    pub bytes: u64,
    /// Size of the pictures that were used.
    pub width: usize,
    /// Size of the pictures that were used.
    pub height: usize,
    /// Frames of the video, or pictures in the folder.
    pub frames: usize,
    /// How many were used.
    pub chosen: usize,
    /// How many had another shape and were left out.
    pub other_shape: usize,
    /// Usual movement in picture widths per second.
    pub speed: Option<f64>,
    /// Mean brightness from 0 to 1.
    pub brightness: Option<f64>,
}

/// What the user can choose about the result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Training steps.
    pub steps: u32,
    /// Most splats.
    pub splats: u32,
    /// Only the simple method for the camera path.
    pub simple_only: bool,
}

/// The parts of an older report that decide whether it still fits.
#[derive(Debug, Deserialize)]
pub struct Earlier {
    /// See [`Report::made_from`].
    pub made_from: String,
    /// See [`Report::files`].
    pub files: Vec<Listed>,
}
