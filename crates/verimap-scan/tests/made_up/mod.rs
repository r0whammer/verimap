//! Made-up scans for tests and examples. Nothing here comes from a real room.
//!
//! The parent module has the types of the crate in scope.
#![allow(dead_code, reason = "not every user needs everything")]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
    sync::atomic::{AtomicU32, Ordering},
};

use sha2::{Digest, Sha256};

use super::*;

/// A new empty folder that is removed at the end.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!("verimap-scan-{}-{number}", process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The values of a splat with this many for direction-dependent color.
pub fn splat_names(shades: usize) -> Vec<String> {
    let mut names: Vec<String> = ["x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2"]
        .map(String::from)
        .into();
    names.extend((0..shades).map(|index| format!("f_rest_{index}")));
    let shape = "opacity scale_0 scale_1 scale_2 rot_0 rot_1 rot_2 rot_3";
    names.extend(shape.split(' ').map(String::from));
    names
}

/// A small ball at this place on the x axis.
pub fn splat(shades: usize, x: f32) -> Vec<f32> {
    let mut values = vec![x, 0.0, 0.0, 0.1, 0.2, 0.3];
    values.extend((0..shades).map(|index| index as f32 * 0.01));
    values.extend([2.0, -3.0, -3.0, -3.0, 1.0, 0.0, 0.0, 0.0]);
    values
}

/// A splat file.
pub fn ply(names: &[String], records: &[Vec<f32>]) -> Vec<u8> {
    let mut text = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\n",
        records.len()
    );
    for name in names {
        text += &format!("property float {name}\n");
    }
    let mut bytes = (text + "end_header\n").into_bytes();
    let values = records.iter().flatten();
    bytes.extend(values.flat_map(|value| value.to_le_bytes()));
    bytes
}

/// A walking surface.
pub fn surface(corners: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<u8> {
    let mut bytes = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty float x\n\
         property float y\nproperty float z\nelement face {}\n\
         property list uchar int vertex_indices\nend_header\n",
        corners.len(),
        triangles.len()
    )
    .into_bytes();
    let values = corners.iter().flatten();
    bytes.extend(values.flat_map(|value| value.to_le_bytes()));
    for triangle in triangles {
        bytes.push(3);
        bytes.extend(triangle.iter().flat_map(|index| index.to_le_bytes()));
    }
    bytes
}

/// A frame at this time, 2 units from the origin.
pub fn frame(time_s: f64) -> Frame {
    Frame {
        time_s: Some(time_s),
        pose: Some(Pose {
            position: [0.0, -2.0, 0.5],
            rotation: [0.0, 0.0, 0.0, 1.0],
        }),
    }
}

/// A recording that does not exist.
pub fn recording(kind: RecordingKind, number: u8) -> Recording {
    let sha256 = FileHash::from_bytes([number; 32]);
    Recording { kind, sha256 }
}

/// The room of all made-up scans.
pub fn room() -> RoomId {
    RoomId::from_bytes([7; 16])
}

/// The hash of these bytes.
pub fn hash(bytes: &[u8]) -> FileHash {
    FileHash::from_bytes(Sha256::digest(bytes).into())
}

/// Puts a file into a folder, ready for a build.
pub fn part(folder: &Path, name: &str, bytes: &[u8]) -> PartFile {
    let path = folder.join(name);
    fs::write(&path, bytes).unwrap();
    let sha256 = hash(bytes);
    PartFile { path, sha256 }
}

/// A build with every part. Its 3D data depends on `number`.
pub fn build(folder: &Path, number: u8) -> Build {
    let splats = |count: u8| {
        let places = (0..count).map(|x| f32::from(x) + f32::from(number));
        ply(
            &splat_names(9),
            &places.map(|x| splat(9, x)).collect::<Vec<_>>(),
        )
    };
    let floor = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]];
    let lost = Frame {
        time_s: Some(0.5),
        pose: None,
    };
    Build {
        splats: part(folder, "a.ply", &splats(8)),
        phone_splats: Some(part(folder, "b.ply", &splats(3))),
        walking_surface: Some(part(folder, "c.ply", &surface(&floor, &[[0, 1, 2]]))),
        camera_path: Some(CameraPath {
            paths: vec![RecordingPath {
                recording: recording(RecordingKind::Video, 1).sha256,
                frames: vec![frame(0.25), lost, frame(0.75)],
            }],
        }),
        scale: Some(Scale {
            metres_per_unit: 0.5,
            source: ScaleSource::MeasuredDistance,
            uncertainty: Some(0.02),
        }),
        up: Some(Up {
            direction: [0.0, -1.0, 0.0],
            source: UpSource::Cameras,
            uncertainty_deg: None,
        }),
        recordings: vec![recording(RecordingKind::Video, 1)],
        tools: vec![Tool {
            name: "COLMAP".into(),
            version: "4.2.1".into(),
            sha256: Some(FileHash::from_bytes([0xc0; 32])),
        }],
    }
}

/// A valid description of files that do not exist.
pub fn manifest() -> Manifest {
    let file = |kind, name: &str, count| FileEntry {
        kind,
        name: name.into(),
        count,
        bytes: count * 100,
        sha256: FileHash::from_bytes([0xf0; 32]),
    };
    let folder = Folder::new();
    let build = build(folder.path(), 0);
    Manifest {
        format: FORMAT.into(),
        major: MAJOR,
        minor: MINOR,
        room: room(),
        version: 1,
        files: vec![
            file(Kind::Splats, "splats.ply", 8),
            file(Kind::PhoneSplats, "splats-phone.ply", 3),
            file(Kind::CameraPath, "camera-path.json", 3),
            file(Kind::WalkingSurface, "walking-surface.ply", 1),
        ],
        scale: build.scale,
        up: build.up,
        recordings: build.recordings,
        tools: build.tools,
    }
}
