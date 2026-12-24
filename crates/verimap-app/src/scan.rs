//! Reading a scan file.
//!
//! Accepts the common Gaussian splat `.ply` layout: one `vertex` element of
//! 32-bit little-endian floats. The file is read as a stream, and every size
//! is checked before memory is reserved for it.

use std::{
    fs::File,
    io::{self, BufRead, BufReader, Read},
    path::Path,
};

use glam::{Quat, Vec3};
use serde::Deserialize;

use crate::{camera::Camera, pick::Splat};

/// Most splats the app will load.
pub const MAX_SPLATS: usize = 5_000_000;
const MAX_HEADER: u64 = 64 * 1024;
const MAX_PROPERTIES: usize = 256;
const MAX_VIEW_FILE: u64 = 4 * 1024;
/// View-dependent color values per color channel.
const SHADES: usize = 15;

/// Red, green, blue and opacity.
pub type Color = [u8; 4];
/// Direction-dependent color, scaled to -127..127.
pub type Shades = [[i8; 3]; SHADES];

/// From the first color coefficient to a color.
const BASE_COLOR: f32 = 0.282_094_8;

/// A loaded scan.
pub struct Scan {
    /// File name without its extension.
    pub name: String,
    /// Shape of every splat.
    pub splats: Vec<Splat>,
    /// Base color and opacity of every splat.
    pub colors: Vec<Color>,
    /// Direction-dependent color of every splat.
    pub shades: Vec<Shades>,
    /// Splats left out because their numbers were unusable.
    pub left_out: usize,
    /// Where the visit starts.
    pub start: Camera,
}

/// Why a scan could not be opened.
#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    /// Reading failed.
    #[error("The file could not be read: {0}")]
    Io(#[from] io::Error),
    /// The file is not a splat file this app understands.
    #[error("This is not a supported scan file: {0}")]
    Format(&'static str),
    /// The scan is larger than [`MAX_SPLATS`].
    #[error("The scan has {0} splats. The limit is {MAX_SPLATS}.")]
    TooLarge(usize),
    /// No splat had usable numbers.
    #[error("The scan is empty.")]
    Empty,
    /// The graphics card cannot hold the scan.
    #[error("The scan does not fit on this device's graphics chip: {0}")]
    Graphics(String),
}

/// Optional `<scan>.view.json` next to the scan: which way is up, and where to
/// start.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct StartView {
    up: [f32; 3],
    position: [f32; 3],
    target: [f32; 3],
}

impl Scan {
    /// Open a `.ply` scan.
    pub fn open(path: &Path) -> Result<Self, ScanError> {
        let name = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let view = read_view(&path.with_extension("view.json"))?;
        Self::read(
            name,
            BufReader::with_capacity(1 << 20, File::open(path)?),
            view,
        )
    }

    fn read(
        name: String,
        mut reader: impl BufRead,
        view: Option<StartView>,
    ) -> Result<Self, ScanError> {
        let layout = Layout::read(&mut reader)?;
        let mut splats = Vec::with_capacity(layout.count);
        let mut colors = Vec::with_capacity(layout.count);
        let mut shades = Vec::with_capacity(layout.count);
        let mut left_out = 0;
        let mut record = vec![0_u8; layout.stride];
        for _ in 0..layout.count {
            reader.read_exact(&mut record)?;
            // Training tools leave a few broken splats behind. Skip them, and
            // count them for the interface.
            let Some((splat, color, shade)) = layout.splat(&record) else {
                left_out += 1;
                continue;
            };
            splats.push(splat);
            colors.push(color);
            shades.push(shade);
        }
        if splats.is_empty() {
            return Err(ScanError::Empty);
        }
        let start = start_camera(&splats, view);
        Ok(Self {
            name,
            splats,
            colors,
            shades,
            left_out,
            start,
        })
    }

    /// A scan made of single-colored splats, for tests and examples.
    pub fn generated(parts: impl IntoIterator<Item = (Splat, [u8; 3])>) -> Self {
        let (splats, colors): (Vec<Splat>, Vec<Color>) = parts
            .into_iter()
            .map(|(splat, [red, green, blue])| (splat, [red, green, blue, to_byte(splat.opacity)]))
            .unzip();
        Self {
            name: String::new(),
            start: start_camera(&splats, None),
            shades: vec![[[0; 3]; SHADES]; splats.len()],
            splats,
            colors,
            left_out: 0,
        }
    }
}

/// Byte positions of the values inside one record.
struct Layout {
    count: usize,
    stride: usize,
    position: [usize; 3],
    base: [usize; 3],
    /// View-dependent color, by coefficient and then color channel.
    shades: Vec<[usize; 3]>,
    opacity: usize,
    scale: [usize; 3],
    rotation: [usize; 4],
}

impl Layout {
    fn read(reader: &mut impl BufRead) -> Result<Self, ScanError> {
        let mut header = reader.take(MAX_HEADER);
        let mut line = String::new();
        let mut next = |line: &mut String| -> Result<(), ScanError> {
            line.clear();
            if header.read_line(line)? == 0 || !line.ends_with('\n') {
                return Err(ScanError::Format("the header does not end"));
            }
            line.truncate(line.trim_end().len());
            Ok(())
        };

        next(&mut line)?;
        if line != "ply" {
            return Err(ScanError::Format("it does not start with \"ply\""));
        }
        let mut count = None;
        let mut properties: Vec<String> = Vec::new();
        let mut binary = false;
        loop {
            next(&mut line)?;
            let words: Vec<&str> = line.split_ascii_whitespace().collect();
            match words.as_slice() {
                ["end_header"] => break,
                ["format", "binary_little_endian", "1.0"] => binary = true,
                ["comment" | "obj_info", ..] | [] => {}
                ["element", "vertex", number] if count.is_none() => {
                    let number = number
                        .parse()
                        .map_err(|_| ScanError::Format("the number of splats is unreadable"))?;
                    if number > MAX_SPLATS {
                        return Err(ScanError::TooLarge(number));
                    }
                    count = Some(number);
                }
                ["property", "float" | "float32", name]
                    if count.is_some() && properties.len() < MAX_PROPERTIES =>
                {
                    properties.push((*name).to_owned());
                }
                _ => return Err(ScanError::Format("the header has an unsupported line")),
            }
        }
        if !binary {
            return Err(ScanError::Format("only binary little-endian files work"));
        }
        let count = count.ok_or(ScanError::Format("it has no splats"))?;
        Self::new(count, &properties)
    }

    fn new(count: usize, properties: &[String]) -> Result<Self, ScanError> {
        let find = |name: &str| {
            properties
                .iter()
                .position(|property| property == name)
                .map(|index| index * size_of::<f32>())
                .ok_or(ScanError::Format("a splat value is missing"))
        };
        // Color values are stored channel by channel.
        let rest = properties
            .iter()
            .filter(|property| property.starts_with("f_rest_"))
            .count();
        let per_channel = rest / 3;
        if rest % 3 != 0 || ![0, 3, 8, SHADES].contains(&per_channel) {
            return Err(ScanError::Format("the color values are incomplete"));
        }
        let shades = (0..per_channel)
            .map(|index| {
                let at =
                    |channel: usize| find(&format!("f_rest_{}", channel * per_channel + index));
                Ok([at(0)?, at(1)?, at(2)?])
            })
            .collect::<Result<_, ScanError>>()?;
        Ok(Self {
            count,
            stride: properties.len() * size_of::<f32>(),
            position: [find("x")?, find("y")?, find("z")?],
            base: [find("f_dc_0")?, find("f_dc_1")?, find("f_dc_2")?],
            shades,
            opacity: find("opacity")?,
            scale: [find("scale_0")?, find("scale_1")?, find("scale_2")?],
            rotation: [
                find("rot_0")?,
                find("rot_1")?,
                find("rot_2")?,
                find("rot_3")?,
            ],
        })
    }

    /// Decode one record. `None` when a value is not a usable number.
    fn splat(&self, record: &[u8]) -> Option<(Splat, Color, Shades)> {
        let value = |offset: usize| {
            let bytes = record.get(offset..)?.first_chunk::<4>()?;
            let value = f32::from_le_bytes(*bytes);
            value.is_finite().then_some(value)
        };
        let vector = |offsets: [usize; 3]| {
            let [x, y, z] = offsets;
            Some(Vec3::new(value(x)?, value(y)?, value(z)?))
        };

        let [w, x, y, z] = self.rotation;
        let rotation = Quat::from_xyzw(value(x)?, value(y)?, value(z)?, value(w)?);
        let scale = vector(self.scale)?.exp();
        if rotation.length_squared() < 1e-12 || !scale.is_finite() {
            return None;
        }
        let opacity = 1.0 / (1.0 + (-value(self.opacity)?).exp());
        let base = vector(self.base)? * BASE_COLOR + 0.5;

        let mut shades = [[0; 3]; SHADES];
        for (shade, offsets) in shades.iter_mut().zip(&self.shades) {
            *shade = vector(*offsets)?.to_array().map(to_signed_byte);
        }
        let splat = Splat {
            position: vector(self.position)?,
            rotation: rotation.normalize(),
            scale,
            opacity,
        };
        let color = base.extend(opacity).to_array().map(to_byte);
        Some((splat, color, shades))
    }
}

/// 0..1 to a byte.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the range of a byte first"
)]
fn to_byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

/// -1..1 to a signed byte.
#[expect(
    clippy::cast_possible_truncation,
    reason = "clamped to the range of a signed byte first"
)]
fn to_signed_byte(value: f32) -> i8 {
    (value * 127.0).round().clamp(-127.0, 127.0) as i8
}

fn read_view(path: &Path) -> Result<Option<StartView>, ScanError> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    serde_json::from_reader(file.take(MAX_VIEW_FILE))
        .map(Some)
        .map_err(|_| ScanError::Format("the .view.json file next to it is broken"))
}

/// Start from the saved view, or outside the scan looking at its middle.
fn start_camera(splats: &[Splat], view: Option<StartView>) -> Camera {
    let (low, high) = extent(splats);
    let size = (high - low).max_element().max(1e-3);
    match view {
        Some(view) => Camera::looking_at(
            view.position.into(),
            view.target.into(),
            view.up.into(),
            size,
        ),
        // Common tools write scans with y pointing down.
        None => {
            let middle = (low + high) * 0.5;
            let from = middle + Vec3::new(0.0, -0.3, -1.2) * size;
            Camera::looking_at(from, middle, Vec3::NEG_Y, size)
        }
    }
}

/// The box around the scan, without the 10% of splats at each end. Scans of a
/// room have many stray splats far behind windows, and walking speed follows
/// this size.
fn extent(splats: &[Splat]) -> (Vec3, Vec3) {
    // A sample is enough and keeps large scans fast to open.
    let step = (splats.len() / 20_000).max(1);
    let axis = |pick: fn(Vec3) -> f32| {
        let mut values: Vec<f32> = splats
            .iter()
            .step_by(step)
            .map(|splat| pick(splat.position))
            .collect();
        values.sort_unstable_by(f32::total_cmp);
        let stray = values.len() / 10;
        let low = values.get(stray).copied().unwrap_or(0.0);
        let high = values
            .get(values.len().saturating_sub(stray + 1))
            .copied()
            .unwrap_or(0.0);
        (low, high)
    };
    let (x, y, z) = (axis(|p| p.x), axis(|p| p.y), axis(|p| p.z));
    (Vec3::new(x.0, y.0, z.0), Vec3::new(x.1, y.1, z.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(count: usize, properties: &[String]) -> Vec<u8> {
        let mut text =
            format!("ply\nformat binary_little_endian 1.0\ncomment test\nelement vertex {count}\n");
        for property in properties {
            text += &format!("property float {property}\n");
        }
        (text + "end_header\n").into_bytes()
    }

    fn names(shades: usize) -> Vec<String> {
        let mut names: Vec<String> = ["x", "y", "z", "nx", "f_dc_0", "f_dc_1", "f_dc_2"]
            .map(str::to_owned)
            .to_vec();
        names.extend((0..shades).map(|i| format!("f_rest_{i}")));
        names.extend(
            [
                "opacity", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3",
            ]
            .map(str::to_owned),
        );
        names
    }

    fn file(shades: usize, records: &[Vec<f32>]) -> Vec<u8> {
        let mut bytes = header(records.len(), &names(shades));
        for record in records {
            assert_eq!(record.len(), names(shades).len());
            bytes.extend(record.iter().flat_map(|v| v.to_le_bytes()));
        }
        bytes
    }

    fn record(x: f32, shades: &[f32]) -> Vec<f32> {
        let mut values = vec![x, 2.0, 3.0, 9.0, 0.0, 10.0, -10.0];
        values.extend(shades);
        // Opacity 0 means one half. Scale is a logarithm. w comes first.
        values.extend([0.0, 0.0, 1.0_f32.ln(), 2.0_f32.ln(), 2.0, 0.0, 0.0, 0.0]);
        values
    }

    fn read(bytes: &[u8]) -> Result<Scan, ScanError> {
        Scan::read("test".into(), bytes, None)
    }

    fn message(bytes: &[u8]) -> String {
        read(bytes).err().map(|e| e.to_string()).unwrap_or_default()
    }

    #[test]
    fn decodes_values_and_skips_broken_splats() {
        let shades: Vec<f32> = (0..9).map(|i| i as f32 * 0.1).collect();
        let bytes = file(
            9,
            &[
                record(1.0, &shades),
                record(f32::NAN, &shades),
                record(4.0, &shades),
            ],
        );
        let scan = read(&bytes).unwrap();
        assert_eq!((scan.splats.len(), scan.left_out), (2, 1));
        let splat = scan.splats[0];
        assert_eq!(splat.position, Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(splat.rotation, Quat::IDENTITY);
        assert!(splat.scale.abs_diff_eq(Vec3::new(1.0, 1.0, 2.0), 1e-5));
        assert!((splat.opacity - 0.5).abs() < 1e-6);
        assert_eq!(scan.colors[0], [128, 255, 0, 128]);
        // Stored red, red, red, green, ...; used as (red, green, blue).
        assert_eq!(scan.shades[0][1], [13, 51, 89]);
        assert_eq!(scan.shades[0][3], [0; 3]);
    }

    #[test]
    fn reads_every_supported_color_detail() {
        for count in [0, 9, 24, 45] {
            assert!(read(&file(count, &[record(0.0, &vec![0.0; count])])).is_ok());
        }
        assert!(message(&file(12, &[record(0.0, &[0.0; 12])])).contains("incomplete"));
    }

    #[test]
    fn refuses_broken_files_with_a_reason() {
        let good = file(0, &[record(1.0, &[])]);
        assert!(matches!(
            read(&good[..good.len() - 1]),
            Err(ScanError::Io(_))
        ));
        assert!(message(b"plywood\n").contains("start with"));
        assert!(message(b"ply\nformat ascii 1.0\nend_header\n").contains("unsupported line"));
        assert!(message(b"ply\nelement vertex 1\nend_header\n").contains("little-endian"));
        assert!(
            message(b"ply\nformat binary_little_endian 1.0\nend_header\n").contains("no splats")
        );
        assert!(message(b"ply\nelement vertex many\n").contains("unreadable"));
        assert!(message(b"ply\nformat").contains("does not end"));
        assert!(message(&header(1, &["x".into()])).contains("missing"));
        assert!(message(&header(1, &vec!["x".into(); 300])).contains("unsupported line"));
        assert!(matches!(read(&file(0, &[])), Err(ScanError::Empty)));
        let endless = [b"ply\n".to_vec(), vec![b'a'; 100_000]].concat();
        assert!(message(&endless).contains("does not end"));
    }

    #[test]
    fn refuses_huge_counts_before_reserving_memory() {
        let result = read(&header(usize::MAX, &names(0)));
        assert!(matches!(result, Err(ScanError::TooLarge(usize::MAX))));
    }

    #[test]
    fn starts_from_the_saved_view_or_outside_the_scan() {
        let folder = std::env::temp_dir().join(format!("verimap-scan-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("room.ply");
        std::fs::write(&path, file(0, &[record(1.0, &[]), record(2.0, &[])])).unwrap();

        let scan = Scan::open(&path).unwrap();
        assert_eq!(scan.name, "room");
        let outside = scan.start.position.distance(Vec3::new(1.5, 2.0, 3.0));
        assert!(outside > 0.9, "{outside}");

        let view = path.with_extension("view.json");
        std::fs::write(
            &view,
            r#"{"up":[0,0,1],"position":[0,0,0],"target":[0,5,0]}"#,
        )
        .unwrap();
        let start = Scan::open(&path).unwrap().start;
        assert_eq!(start.position, Vec3::ZERO);
        assert!(start.forward().abs_diff_eq(Vec3::Y, 1e-5));

        std::fs::write(&view, "{").unwrap();
        assert!(matches!(Scan::open(&path), Err(ScanError::Format(_))));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(Scan::open(&path), Err(ScanError::Format(_))));
        std::fs::remove_file(&view).unwrap();
        assert!(matches!(Scan::open(&path), Err(ScanError::Io(_))));
        std::fs::remove_dir(&folder).unwrap();
    }
}
