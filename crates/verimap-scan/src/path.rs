//! Where the camera was: `camera-path.json`.

use std::io::Read;

use serde::{Deserialize, Serialize};
use verimap_geometry::Quaternion;

use crate::{
    MAX_COORDINATE, MAX_FRAMES,
    content::Measured,
    error::{Problem, bad},
    hex::FileHash,
    manifest::{Recording, RecordingKind},
    names::shown,
};

/// Where the camera was while the source recordings were made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraPath {
    /// At most one path for each recording of the scan.
    pub paths: Vec<RecordingPath>,
}

/// The path of one recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecordingPath {
    /// The hash of the recording in `scan.json`.
    pub recording: FileHash,
    /// For a video: frames in the order of their time. For a folder of
    /// pictures: every picture, in the same order as for the hash of the
    /// folder.
    pub frames: Vec<Frame>,
}

/// One frame or picture.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    /// Seconds since the start of the recording. `None` exactly for pictures.
    #[serde(deserialize_with = "Option::deserialize")]
    pub time_s: Option<f64>,
    /// Where the camera was. `None` when that is not known, for example
    /// because tracking was lost.
    #[serde(deserialize_with = "Option::deserialize")]
    pub pose: Option<Pose>,
}

/// `T_scan_from_camera`: turns a point from the camera's axes (x right in the
/// picture, y down, z forward) into those of the scan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pose {
    /// The camera's place in the scan, in scan units.
    pub position: [f64; 3],
    /// A unit quaternion `[x, y, z, w]`.
    pub rotation: [f64; 4],
}

impl CameraPath {
    /// The number of frames and the farthest coordinate.
    pub(crate) fn check(&self, recordings: &[Recording]) -> Result<Measured, Problem> {
        let mut seen = Vec::new();
        let mut reach = 0.0_f64;
        let mut placed = false;
        for path in &self.paths {
            let known = recordings
                .iter()
                .find(|known| known.sha256 == path.recording);
            let Some(recording) = known else {
                return bad("it belongs to a recording that scan.json does not list");
            };
            if seen.contains(&path.recording) {
                return bad("it has two paths for one recording");
            }
            seen.push(path.recording);
            check_times(&path.frames, recording.kind)?;
            for pose in path.frames.iter().filter_map(|frame| frame.pose) {
                reach = pose.check()?.max(reach);
                placed = true;
            }
        }
        if !placed {
            return bad("it has no known camera position");
        }
        let count = self.paths.iter().map(|path| path.frames.len()).sum();
        if count > MAX_FRAMES {
            return bad(format!(
                "it has {count} frames, and the limit is {MAX_FRAMES}"
            ));
        }
        Ok(Measured { count, reach })
    }
}

/// Times must be there for a video, and must go forward.
fn check_times(frames: &[Frame], kind: RecordingKind) -> Result<(), Problem> {
    let mut last = None;
    for time in frames.iter().map(|frame| frame.time_s) {
        let fits = match (time, kind) {
            (None, RecordingKind::Pictures) => true,
            (Some(time), RecordingKind::Video | RecordingKind::Phone) => {
                time.is_finite() && time >= 0.0 && last.is_none_or(|last| time > last)
            }
            _ => false,
        };
        if !fits {
            return bad("its times are missing, not usable or not in order");
        }
        last = time;
    }
    Ok(())
}

impl Pose {
    /// The farthest coordinate.
    fn check(&self) -> Result<f64, Problem> {
        let [x, y, z, w] = self.rotation;
        if Quaternion::from_xyzw(x, y, z, w).is_err() {
            return bad("a camera rotation is not a unit quaternion");
        }
        let mut reach = 0.0_f64;
        for value in self.position.map(f64::abs) {
            // NaN is not in the range either.
            if !(0.0..=f64::from(MAX_COORDINATE)).contains(&value) {
                return bad("a camera position is not at a usable place");
            }
            reach = reach.max(value);
        }
        Ok(reach)
    }
}

/// Reads and checks a whole file.
pub(crate) fn check(reader: &mut impl Read, recordings: &[Recording]) -> Result<Measured, Problem> {
    let mut text = Vec::new();
    reader.read_to_end(&mut text)?;
    match serde_json::from_slice::<CameraPath>(&text) {
        Ok(path) => path.check(recordings),
        Err(error) => bad(shown(&error.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::made_up::{frame, recording};

    fn path(kind: RecordingKind, frames: Vec<Frame>) -> Result<Measured, String> {
        let recordings = [recording(kind, 1)];
        let recording = recordings[0].sha256;
        let path = CameraPath {
            paths: vec![RecordingPath { recording, frames }],
        };
        read(&serde_json::to_string(&path).unwrap(), &recordings)
    }

    fn read(text: &str, recordings: &[Recording]) -> Result<Measured, String> {
        match check(&mut text.as_bytes(), recordings) {
            Ok(measured) => Ok(measured),
            Err(Problem::Content(reason)) => Err(reason),
            Err(Problem::Read(error)) => Err(error.to_string()),
        }
    }

    const LOST: Frame = Frame {
        time_s: Some(0.5),
        pose: None,
    };

    #[test]
    fn lost_tracking_stays_a_gap() {
        for kind in [RecordingKind::Video, RecordingKind::Phone] {
            let measured = path(kind, vec![frame(0.0), LOST, frame(1.0)]).unwrap();
            assert_eq!(
                measured,
                Measured {
                    count: 3,
                    reach: 2.0
                }
            );
        }
        let error = path(RecordingKind::Video, vec![LOST]).unwrap_err();
        assert!(error.contains("no known camera position"), "{error}");
    }

    #[test]
    fn times_belong_to_videos_and_go_forward() {
        let picture = Frame {
            time_s: None,
            ..frame(0.0)
        };
        assert!(path(RecordingKind::Pictures, vec![picture, picture]).is_ok());
        for (kind, frames) in [
            (RecordingKind::Pictures, vec![frame(0.0)]),
            (RecordingKind::Video, vec![picture]),
            (RecordingKind::Video, vec![frame(1.0), frame(1.0)]),
            (RecordingKind::Video, vec![frame(1.0), LOST]),
            (RecordingKind::Phone, vec![frame(-1.0)]),
        ] {
            assert!(path(kind, frames).unwrap_err().contains("times"));
        }
    }

    #[test]
    fn numbers_that_json_cannot_hold_are_refused_before_writing() {
        let recordings = [recording(RecordingKind::Video, 1)];
        let recording = recordings[0].sha256;
        let nowhere = Pose {
            position: [0.0, f64::NAN, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
        };
        for frame in [
            Frame {
                time_s: Some(f64::NAN),
                pose: None,
            },
            Frame {
                time_s: Some(0.0),
                pose: Some(nowhere),
            },
        ] {
            let path = CameraPath {
                paths: vec![RecordingPath {
                    recording,
                    frames: vec![frame],
                }],
            };
            assert!(path.check(&recordings).is_err());
        }
    }

    #[test]
    fn a_pose_needs_a_place_and_a_direction() {
        let with = |position, rotation| {
            let pose = Some(Pose { position, rotation });
            path(
                RecordingKind::Video,
                vec![Frame {
                    time_s: Some(0.0),
                    pose,
                }],
            )
        };
        assert!(with([0.0; 3], [0.0, 0.0, 0.0, 1.0]).is_ok());
        assert!(
            with([0.0; 3], [0.0, 0.0, 0.0, 1.1])
                .unwrap_err()
                .contains("unit quaternion")
        );
        let far = with([0.0, 1.1e6, 0.0], [0.0, 0.0, 0.0, 1.0]).unwrap_err();
        assert!(far.contains("usable place"), "{far}");
    }

    #[test]
    fn each_path_belongs_to_its_own_listed_recording() {
        let recordings = [
            recording(RecordingKind::Video, 1),
            recording(RecordingKind::Video, 2),
        ];
        let of = |tags: &[usize]| {
            let paths = tags.iter().map(|tag| RecordingPath {
                recording: recordings[*tag].sha256,
                frames: vec![frame(0.0)],
            });
            CameraPath {
                paths: paths.collect(),
            }
        };
        assert_eq!(of(&[0, 1]).check(&recordings).unwrap().count, 2);
        let reason = |path: CameraPath, recordings| match path.check(recordings) {
            Err(Problem::Content(reason)) => reason,
            other => panic!("{other:?}"),
        };
        assert!(reason(of(&[1]), &recordings[..1]).contains("does not list"));
        assert!(reason(of(&[1, 1]), &recordings).contains("two paths"));
    }

    #[test]
    fn missing_facts_must_be_written_as_null() {
        let recordings = [recording(RecordingKind::Video, 1)];
        let good = r#"{"paths":[{"recording":"HASH","frames":[{"time_s":0,"pose":{"position":
            [0,0,0],"rotation":[0,0,0,1]}},{"time_s":1,"pose":null}]}]}"#
            .replace("HASH", &recordings[0].sha256.to_string());
        assert_eq!(read(&good, &recordings).unwrap().count, 2);
        for (from, to) in [
            (",\"pose\":null", ""),
            ("\"time_s\":0,", ""),
            ("\"pose\":null", "\"pose\":null,\"lens\":1"),
            ("[0,0,0]", "[0,0]"),
            ("[0,0,0]", "[0,1e999,0]"),
            ("[0,0,0]", "[0,NaN,0]"),
        ] {
            assert!(
                read(&good.replacen(from, to, 1), &recordings).is_err(),
                "{to}"
            );
        }
    }

    #[test]
    fn too_many_frames_are_refused() {
        let frames = vec![
            Frame {
                time_s: None,
                ..frame(0.0)
            };
            MAX_FRAMES + 1
        ];
        let recordings = [recording(RecordingKind::Pictures, 1)];
        let recording = recordings[0].sha256;
        let path = CameraPath {
            paths: vec![RecordingPath { recording, frames }],
        };
        let Err(Problem::Content(reason)) = path.check(&recordings) else {
            panic!("accepted");
        };
        assert!(reason.contains("100001 frames"), "{reason}");
    }
}
