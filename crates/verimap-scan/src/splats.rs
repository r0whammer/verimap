//! The 3D data: a Gaussian splat `.ply`, as Spirula and Brush write it.

use std::{collections::BTreeMap, io::BufRead};

use crate::{
    MAX_COORDINATE, MAX_SPLATS,
    content::Measured,
    error::{Problem, bad},
    names::shown,
    ply::{Property, float_at, read_header},
};

/// Values that every splat has.
const NEEDED: [&str; 14] = [
    "x", "y", "z", "f_dc_0", "f_dc_1", "f_dc_2", "opacity", "scale_0", "scale_1", "scale_2",
    "rot_0", "rot_1", "rot_2", "rot_3",
];
/// Values that some tools add and nobody uses.
const UNUSED: [&str; 3] = ["nx", "ny", "nz"];
/// How many values can describe a color that depends on the direction: none,
/// or 3, 8 or 15 for each of three color channels.
const SHADES: [usize; 4] = [0, 9, 24, 45];
/// Sizes are stored as natural logarithms. This is the one of
/// [`MAX_COORDINATE`], so that no splat is larger than the largest scan.
const MAX_LOG_SCALE: f32 = 13.815_511;
/// Splats read at a time.
const BLOCK: usize = 1024;

/// Where the values are inside one record.
struct Layout {
    stride: usize,
    position: [usize; 3],
    scale: [usize; 3],
    rotation: [usize; 4],
}

impl Layout {
    fn new(properties: &[Property]) -> Result<Self, Problem> {
        let mut places = BTreeMap::new();
        for (index, property) in properties.iter().enumerate() {
            let Property::Number(name) = property else {
                return bad("its splats have a list");
            };
            if places
                .insert(name.as_str(), index * size_of::<f32>())
                .is_some()
            {
                return bad(format!("its splats have the value {} twice", shown(name)));
            }
        }
        let shades = places
            .keys()
            .filter(|name| name.starts_with("f_rest_"))
            .count();
        if !SHADES.contains(&shades) {
            return bad("its color values are incomplete");
        }
        let shade_names: Vec<String> = (0..shades).map(|index| format!("f_rest_{index}")).collect();
        let known = |name: &str| {
            NEEDED.contains(&name)
                || UNUSED.contains(&name)
                || shade_names.iter().any(|shade| shade == name)
        };
        if let Some(name) = places.keys().find(|name| !known(name)) {
            return bad(format!("its splats have an unknown value {}", shown(name)));
        }
        let at = |name: &str| match places.get(name) {
            Some(place) => Ok(*place),
            None => bad(format!("its splats have no value \"{name}\"")),
        };
        for name in NEEDED {
            at(name)?;
        }
        Ok(Self {
            stride: properties.len() * size_of::<f32>(),
            position: [at("x")?, at("y")?, at("z")?],
            scale: [at("scale_0")?, at("scale_1")?, at("scale_2")?],
            rotation: [at("rot_0")?, at("rot_1")?, at("rot_2")?, at("rot_3")?],
        })
    }

    /// The farthest coordinate of one splat, or what is wrong with it.
    fn reach(&self, record: &[u8]) -> Result<f32, &'static str> {
        let (values, _) = record.as_chunks();
        // Without an early exit, the compiler checks several at once.
        let finite = values.iter().fold(true, |finite, value| {
            finite & f32::from_le_bytes(*value).is_finite()
        });
        if !finite {
            return Err("has a value that is not a number");
        }
        let largest = |places: &[usize]| {
            let values = places.iter().map(|place| float_at(record, *place));
            values.fold(f32::NEG_INFINITY, f32::max)
        };
        let far = self.position.map(|place| float_at(record, place).abs());
        let reach = far.into_iter().fold(0.0, f32::max);
        if reach > MAX_COORDINATE {
            return Err("is too far away");
        }
        if largest(&self.scale) > MAX_LOG_SCALE {
            return Err("is too large");
        }
        let turn = self
            .rotation
            .map(|place| f64::from(float_at(record, place)));
        let length = turn.iter().map(|part| part * part).sum::<f64>().sqrt();
        if !(1e-6..=1e6).contains(&length) {
            return Err("has no usable rotation");
        }
        Ok(reach)
    }
}

/// Reads a whole file of `bytes` bytes.
pub(crate) fn check(reader: &mut impl BufRead, bytes: u64) -> Result<Measured, Problem> {
    let header = read_header(reader)?;
    let [splats] = header.elements.as_slice() else {
        return bad("it does not hold splats");
    };
    let layout = Layout::new(&splats.properties)?;
    let count = splats.count;
    if count == 0 {
        return bad("it holds no splats");
    }
    if count > MAX_SPLATS {
        return bad(format!(
            "it has {count} splats, and the limit is {MAX_SPLATS}"
        ));
    }
    if header.bytes + (count * layout.stride) as u64 != bytes {
        return bad(format!("its size does not fit {count} splats"));
    }
    let mut reach = 0.0_f32;
    let mut block = Vec::new();
    for start in (0..count).step_by(BLOCK) {
        block.resize(BLOCK.min(count - start) * layout.stride, 0);
        reader.read_exact(&mut block)?;
        for (index, record) in block.chunks_exact(layout.stride).enumerate() {
            match layout.reach(record) {
                Ok(far) => reach = reach.max(far),
                Err(reason) => return bad(format!("splat {} {reason}", start + index + 1)),
            }
        }
    }
    Ok(Measured {
        count,
        reach: reach.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::made_up::{ply, splat, splat_names};

    fn read(bytes: &[u8]) -> Result<Measured, String> {
        match check(&mut &*bytes, bytes.len() as u64) {
            Ok(measured) => Ok(measured),
            Err(Problem::Content(reason)) => Err(reason),
            Err(Problem::Read(error)) => Err(error.to_string()),
        }
    }

    fn one(at: usize, value: f32) -> Result<Measured, String> {
        let mut record = splat(0, 0.0);
        record[at] = value;
        read(&ply(&splat_names(0), &[splat(0, 1.0), record]))
    }

    #[test]
    fn reads_every_supported_color_detail() {
        for shades in SHADES {
            let records: Vec<_> = (0..3).map(|x| splat(shades, x as f32)).collect();
            let measured = read(&ply(&splat_names(shades), &records)).unwrap();
            assert_eq!(
                measured,
                Measured {
                    count: 3,
                    reach: 2.0
                }
            );
        }
        let error = read(&ply(&splat_names(12), &[splat(12, 0.0)])).unwrap_err();
        assert!(error.contains("incomplete"), "{error}");
    }

    #[test]
    fn reads_more_than_one_block() {
        let count = BLOCK + 1;
        let mut records = vec![splat(0, 0.5); count];
        assert_eq!(read(&ply(&splat_names(0), &records)).unwrap().count, count);
        records[BLOCK][0] = f32::NAN;
        let error = read(&ply(&splat_names(0), &records)).unwrap_err();
        assert_eq!(error, "splat 1025 has a value that is not a number");
    }

    #[test]
    fn checks_every_number() {
        let names = splat_names(0);
        for at in 0..names.len() {
            for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
                let error = one(at, value).unwrap_err();
                assert_eq!(error, "splat 2 has a value that is not a number");
            }
        }
        let place = |name: &str| names.iter().position(|known| known == name).unwrap();
        assert_eq!(one(place("y"), -MAX_COORDINATE).unwrap().reach, 1e6);
        assert!(one(place("z"), -1.1e6).unwrap_err().contains("too far"));
        // Real scans have splats as thin as e^-42.
        assert!(one(place("scale_2"), -500.0).is_ok());
        assert!(one(place("scale_1"), MAX_LOG_SCALE).is_ok());
        assert!(
            one(place("scale_1"), 13.9)
                .unwrap_err()
                .contains("too large")
        );
        // The other three parts are 0. Tools do not always write length 1.
        assert!(one(place("rot_0"), -3.0).is_ok());
        assert!(one(place("rot_0"), 0.0).unwrap_err().contains("rotation"));
        assert!(one(place("rot_0"), 1e30).unwrap_err().contains("rotation"));
    }

    #[test]
    fn refuses_other_values_and_sizes() {
        let good = ply(&splat_names(0), &[splat(0, 0.0)]);
        assert!(read(&good).is_ok());
        assert!(
            read(&good[..good.len() - 1])
                .unwrap_err()
                .contains("does not fit")
        );
        assert!(
            read(&[good.as_slice(), &[0]].concat())
                .unwrap_err()
                .contains("does not fit")
        );
        assert!(read(b"ply").unwrap_err().contains("does not end"));

        let named = |change: fn(&mut Vec<String>)| {
            let mut names = splat_names(9);
            change(&mut names);
            let records = [vec![1.0; names.len()]];
            read(&ply(&names, &records)).unwrap_err()
        };
        assert!(named(|names| names.push("x".into())).contains("\"x\" twice"));
        assert!(named(|names| names.push("red".into())).contains("unknown value \"red\""));
        assert!(named(|names| names.retain(|n| n != "rot_3")).contains("no value \"rot_3\""));
        let gap = named(|names| {
            names.retain(|n| n != "f_rest_0");
            names.push("f_rest_9".into());
        });
        assert!(gap.contains("unknown value \"f_rest_9\""), "{gap}");
    }

    #[test]
    fn refuses_other_ply_files_and_impossible_counts() {
        let start = "ply\nformat binary_little_endian 1.0\n";
        let values: String = splat_names(0)
            .iter()
            .map(|name| format!("property float {name}\n"))
            .collect();
        for (text, reason) in [
            (format!("{start}end_header\n"), "does not hold splats"),
            (
                format!(
                    "{start}element vertex 1\nproperty list uchar int vertex_index\nend_header\n"
                ),
                "have a list",
            ),
            (
                format!("{start}element vertex 0\n{values}end_header\n"),
                "no splats",
            ),
            (
                format!("{start}element vertex 5000001\n{values}end_header\n"),
                "it has 5000001 splats, and the limit is 5000000",
            ),
            (
                format!("{start}element vertex {}\n{values}end_header\n", usize::MAX),
                "the limit is",
            ),
        ] {
            let error = read(text.as_bytes()).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }
}
