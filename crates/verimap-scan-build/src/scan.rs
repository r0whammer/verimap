//! The third and fourth step: flat pictures without the misplaced ones, and
//! the 3D scan itself.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::cameras::{Colmap, Path3d};
use crate::files;
use crate::model::{Lens, read_frames, read_lens};
use crate::pictures::{FEWEST, Pictures};
use crate::problem::{Problem, at};
use crate::run::{Call, Watch};
use crate::space::Vec3;
use crate::stage::{Done, Stages};

/// Longest side of the pictures that the scan is built from.
const SIZE: u32 = 1600;

/// The path of the camera, in the frame of the scan.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cameras {
    /// Explains the numbers.
    pub about: String,
    /// The way up, as far as the pictures tell.
    pub up: Vec3,
    /// The straight lens of the pictures without distortion.
    pub lens: Lens,
    /// The pictures in the order they were taken.
    pub frames: Vec<Camera>,
}

/// Where one picture was taken.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Camera {
    /// Number of the picture, from 1, in the order they were taken.
    pub picture: usize,
    /// Seconds from the start of the video.
    pub time_s: Option<f64>,
    /// Where the camera was.
    pub position: Vec3,
    /// How it was turned: x, y, z, w.
    pub rotation: [f64; 4],
}

const ABOUT: &str = "Same frame as scan.ply. The unit of length is unknown: a video alone has no \
    size. Camera axes: x right, y down, z forward. rotation turns camera axes into the frame of \
    the scan (quaternion x, y, z, w). The lens is a pinhole in pixels, measured from the outer \
    corner of the first pixel.";

/// Leaves out misplaced pictures and removes the lens distortion.
pub fn flatten(
    colmap: &Colmap<'_>,
    pictures: &Done<Pictures>,
    path: &Path3d,
) -> Result<Done<Cameras>, Problem> {
    let size = SIZE.to_string();
    let made_from = [pictures.key.as_str(), &path.key, &size];
    colmap.stages.run("flat-pictures", &made_from, |place| {
        let check = &path.tried.get(path.best).map(|tried| &tried.check);
        let misplaced = check
            .map(|check| check.misplaced.join("\n"))
            .unwrap_or_default();
        let list = place.folder.join("misplaced.txt");
        files::write(&list, (misplaced + "\n").as_bytes())?;
        let clean = place.folder.join("clean");
        fs::create_dir(&clean).map_err(at(&clean))?;
        let text = format!(
            "image_deleter --input_path {} --output_path {} --image_names_path {}",
            path.model,
            place.arg("clean"),
            place.arg("misplaced.txt")
        );
        colmap.run(place, &text, Vec::new())?;
        let text = format!(
            "image_undistorter --image_path pictures/images --input_path {} --output_path {} \
             --output_type COLMAP --max_image_size {SIZE}",
            place.arg("clean"),
            place.arg("data")
        );
        colmap.run(place, &text, Vec::new())?;
        files::remove(&clean)?;
        // Spirula looks for sparse/0, and does not need the stereo folder.
        let data = place.folder.join("data");
        files::remove(&data.join("stereo"))?;
        files::rename(&data.join("sparse"), &data.join("0"))?;
        fs::create_dir(data.join("sparse")).map_err(at(&data))?;
        files::rename(&data.join("0"), &data.join("sparse/0"))?;

        let up = check.map(|check| check.up).unwrap_or_default();
        let cameras = cameras(&data, &pictures.result, up)?;
        if cameras.frames.len() < FEWEST {
            let detail = format!("only {} pictures are left", cameras.frames.len());
            return Err(Problem::bad("COLMAP", detail));
        }
        Ok(cameras)
    })
}

fn cameras(data: &Path, pictures: &Pictures, up: Vec3) -> Result<Cameras, Problem> {
    let model = data.join("sparse/0");
    let lens = read_lens(&model)?;
    if lens.bend != [0.0; 4] {
        return Err(Problem::bad("COLMAP", "the pictures are still distorted"));
    }
    let mut frames = Vec::new();
    for frame in read_frames(&model)? {
        let known = pictures
            .chosen
            .iter()
            .position(|one| one.file == frame.name);
        let one = known.and_then(|index| Some((index, pictures.chosen.get(index)?)));
        let (index, one) = one.ok_or_else(|| Problem::bad("COLMAP", "a picture is unknown"))?;
        let [w, x, y, z] = frame.quaternion;
        frames.push(Camera {
            picture: index + 1,
            time_s: one.time_s,
            position: frame.position,
            rotation: [-x, -y, -z, w],
        });
    }
    Ok(Cameras {
        about: ABOUT.into(),
        up,
        lens,
        frames,
    })
}

/// The arguments for Spirula.
///
/// Without `--disable-viewer 1` it shows the scan as a web page to the whole
/// network, and without `--keep-viewer-alive 0` it never ends.
fn train_args(data: &str, output: &str, steps: u32, splats: u32) -> Vec<OsString> {
    let text = format!(
        "train --data {data} --output-dir-prefix {output} --output-dir-name run \
         --num-iterations {steps} --cap-max {splats} --max-resolution {SIZE} \
         --scene-center none --disable-viewer 1 --keep-viewer-alive 0"
    );
    text.split_whitespace().map(OsString::from).collect()
}

/// Builds the scan. Returns the number of splats.
pub fn train(
    stages: &Stages<'_>,
    watch: &Watch<'_>,
    spirula: &Path,
    flat: &Done<Cameras>,
    steps: u32,
    splats: u32,
) -> Result<Done<u64>, Problem> {
    let args = |output: &str| train_args(&flat.arg("data"), output, steps, splats);
    let settings: Vec<_> = args("")
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let made_from = [flat.key.as_str(), &files::hash_texts(settings)];
    stages.run("scan", &made_from, |place| {
        watch.run(&Call {
            tool: "Spirula",
            program: spirula,
            args: args(&place.arg("training")),
            folder: watch.folder,
            log: place.folder.join("train.log"),
            libraries: &[],
        })?;
        let made = place.folder.join("training/run/run.ply");
        let scan = place.folder.join("scan.ply");
        files::rename(&made, &scan)?;
        files::remove(&place.folder.join("training"))?;
        check_splats(&scan, u64::from(splats))
    })
}

/// Reads a whole scan and returns its number of splats. Every value must be a
/// finite 4-byte number, and the file must be exactly as long as it says.
pub fn check_splats(path: &Path, most: u64) -> Result<u64, Problem> {
    let wrong = |detail: String| Problem::bad("Spirula", detail);
    let mut file = BufReader::with_capacity(1 << 20, File::open(path).map_err(at(path))?);
    let (mut splats, mut values) = (0, 0);
    for number in 0.. {
        let mut line = Vec::new();
        let read = file.by_ref().take(256).read_until(b'\n', &mut line);
        read.map_err(at(path))?;
        let line = String::from_utf8_lossy(&line);
        let words: Vec<&str> = line.split_whitespace().collect();
        match (number, &words[..]) {
            (0, ["ply"]) | (1.., ["comment", ..]) => {}
            (1.., ["format", "binary_little_endian", "1.0"]) => {}
            (1.., ["element", "vertex", count]) => splats = count.parse().unwrap_or(0),
            (1.., ["property", "float", _]) if values < 1000 => values += 1,
            (1.., ["end_header"]) => break,
            _ => return Err(wrong(format!("its header holds {:?}", line.trim()))),
        }
    }
    if !(1..=most).contains(&splats) || values == 0 {
        return Err(wrong(format!(
            "it holds {splats} splats of {values} values"
        )));
    }
    let mut left = splats * values;
    let mut chunk = vec![[0_u8; 4]; 1 << 16];
    while left > 0 {
        let count = usize::try_from(left).unwrap_or(usize::MAX).min(chunk.len());
        let part = chunk.get_mut(..count).unwrap_or_default();
        let read = file.read_exact(part.as_flattened_mut());
        read.map_err(|_| wrong("the file ends too early".into()))?;
        if !part
            .iter()
            .all(|value| f32::from_le_bytes(*value).is_finite())
        {
            return Err(wrong("a splat has a value that is not a number".into()));
        }
        left -= count as u64;
    }
    if file.read(&mut [0]).map_err(at(path))? > 0 {
        return Err(wrong("the file is longer than it says".into()));
    }
    Ok(splats)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::support::Temp;

    /// A scan of `splats` splats with three values each.
    pub fn ply(splats: usize) -> Vec<u8> {
        let mut file = format!(
            "ply\nformat binary_little_endian 1.0\ncomment made up\nelement vertex {splats}\n\
             property float x\nproperty float y\nproperty float z\nend_header\n"
        )
        .into_bytes();
        for value in 0..splats * 3 {
            file.extend((value as f32).to_le_bytes());
        }
        file
    }

    #[test]
    fn spirula_never_opens_its_viewer() {
        let args = train_args("flat-pictures/data", "scan.part/training", 30_000, 300_000);
        let args: Vec<_> = args.iter().map(|arg| arg.to_str().unwrap()).collect();
        for pair in [
            ["--disable-viewer", "1"],
            ["--keep-viewer-alive", "0"],
            ["--data", "flat-pictures/data"],
            ["--cap-max", "300000"],
        ] {
            let place = args.iter().position(|arg| *arg == pair[0]).unwrap();
            assert_eq!(args[place + 1], pair[1]);
            assert_eq!(args.iter().filter(|arg| **arg == pair[0]).count(), 1);
        }
    }

    #[test]
    fn whole_scans_are_counted() {
        let temp = Temp::new("ply");
        // More than one chunk.
        let path = temp.write("scan.ply", ply(30_000));
        assert_eq!(check_splats(&path, 30_000).unwrap(), 30_000);
        assert!(check_splats(&path, 29_999).is_err());
        assert!(check_splats(&temp.path("none.ply"), 5).is_err());
    }

    #[test]
    fn damaged_scans_are_refused() {
        let temp = Temp::new("bad ply");
        let refused = |content: &[u8], words: &str| {
            let path = temp.write("scan.ply", content);
            let error = check_splats(&path, 100).unwrap_err().to_string();
            assert!(error.contains(words), "{error}");
        };
        let good = ply(5);
        refused(&good[..good.len() - 1], "too early");
        refused(&[&good[..], b"x"].concat(), "longer");
        let mut bad = good.clone();
        let end = bad.len();
        bad[end - 4..].copy_from_slice(&f32::INFINITY.to_le_bytes());
        refused(&bad, "not a number");
        refused(b"", "header");
        refused(b"solid", "header");
        refused(b"ply\nformat ascii 1.0\n", "format ascii");
        refused(b"ply\nproperty list uchar int x\n", "property list");
        refused(
            b"ply\nelement vertex -5\nproperty float x\nend_header\n",
            "0 splats",
        );
        refused(b"ply\nelement vertex 5\nend_header\n", "of 0 values");
        refused(
            format!("ply\n{}", "property float x\n".repeat(1001)).as_bytes(),
            "header",
        );
        refused(&[b"ply\ncomment ", &[b'x'; 5000][..]].concat(), "header");
    }
}
