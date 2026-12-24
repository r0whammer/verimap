//! The walking surface: triangles that people walk on and bump into.

use std::io::BufRead;

use crate::{
    MAX_COORDINATE, MAX_CORNERS, MAX_TRIANGLES,
    content::Measured,
    error::{Problem, bad},
    ply::{Property, float_at, read_header},
};

/// Three 32-bit numbers.
const CORNER: usize = 12;
/// A byte that says 3, and three 32-bit indices.
const TRIANGLE: usize = 13;

/// Reads a whole file of `bytes` bytes.
pub(crate) fn check(reader: &mut impl BufRead, bytes: u64) -> Result<Measured, Problem> {
    let header = read_header(reader)?;
    let [corners, triangles] = header.elements.as_slice() else {
        return bad("it does not hold corners and triangles");
    };
    let position = ["x", "y", "z"].map(|name| Property::Number(name.to_owned()));
    if corners.name != "vertex"
        || corners.properties != position
        || triangles.name != "face"
        || triangles.properties != [Property::Corners]
    {
        return bad("it does not hold just corners (x, y, z) and triangles");
    }
    let (corners, count) = (corners.count, triangles.count);
    if count == 0 {
        return bad("it holds no triangles");
    }
    if corners > MAX_CORNERS || count > MAX_TRIANGLES {
        return bad(format!(
            "it has {corners} corners and {count} triangles, and the limits are {MAX_CORNERS} \
             and {MAX_TRIANGLES}"
        ));
    }
    if header.bytes + (corners * CORNER + count * TRIANGLE) as u64 != bytes {
        return bad("its size does not fit its corners and triangles");
    }
    let mut reach = 0.0_f32;
    let mut corner = [0; CORNER];
    for number in 1..=corners {
        reader.read_exact(&mut corner)?;
        for place in [0, 4, 8] {
            let value = float_at(&corner, place).abs();
            // NaN is not in the range either.
            if !(0.0..=MAX_COORDINATE).contains(&value) {
                return bad(format!("corner {number} is not at a usable place"));
            }
            reach = reach.max(value);
        }
    }
    let mut triangle = [0; TRIANGLE];
    for number in 1..=count {
        reader.read_exact(&mut triangle)?;
        let [sides, a0, a1, a2, a3, b0, b1, b2, b3, c0, c1, c2, c3] = triangle;
        let [a, b, c] = [[a0, a1, a2, a3], [b0, b1, b2, b3], [c0, c1, c2, c3]]
            .map(|index| usize::try_from(u32::from_le_bytes(index)).unwrap_or(usize::MAX));
        if sides != 3 {
            return bad(format!("face {number} is not a triangle"));
        }
        if a.max(b).max(c) >= corners || a == b || b == c || a == c {
            return bad(format!("triangle {number} does not have three corners"));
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
    use crate::made_up::surface;

    const CORNERS: [[f32; 3]; 4] = [[0.0; 3], [2.0, 0.0, 0.0], [2.0, -3.0, 0.0], [0.0, 1.0, 0.5]];

    fn read(bytes: &[u8]) -> Result<Measured, String> {
        match check(&mut &*bytes, bytes.len() as u64) {
            Ok(measured) => Ok(measured),
            Err(Problem::Content(reason)) => Err(reason),
            Err(Problem::Read(error)) => Err(error.to_string()),
        }
    }

    #[test]
    fn reads_triangles() {
        let measured = read(&surface(&CORNERS, &[[0, 1, 2], [0, 2, 3]])).unwrap();
        assert_eq!(
            measured,
            Measured {
                count: 2,
                reach: 3.0
            }
        );
    }

    #[test]
    fn refuses_triangles_without_three_real_corners() {
        for triangle in [[0, 1, 4], [0, 1, u32::MAX], [1, 1, 2], [0, 2, 2], [3, 1, 3]] {
            let error = read(&surface(&CORNERS, &[[0, 1, 2], triangle])).unwrap_err();
            assert_eq!(error, "triangle 2 does not have three corners");
        }
        let mut square = surface(&CORNERS, &[[0, 1, 2]]);
        let sides = square.len() - TRIANGLE;
        square[sides] = 4;
        assert_eq!(read(&square).unwrap_err(), "face 1 is not a triangle");
    }

    #[test]
    fn refuses_corners_that_are_nowhere() {
        for value in [f32::NAN, f32::INFINITY, -1.1e6] {
            for axis in 0..3 {
                let mut corners = CORNERS;
                corners[2][axis] = value;
                let error = read(&surface(&corners, &[[0, 1, 2]])).unwrap_err();
                assert_eq!(error, "corner 3 is not at a usable place");
            }
        }
    }

    #[test]
    fn refuses_other_ply_files_and_sizes() {
        let good = surface(&CORNERS, &[[0, 1, 2]]);
        assert!(
            read(&good[..good.len() - 1])
                .unwrap_err()
                .contains("does not fit")
        );
        assert!(
            read(&surface(&CORNERS, &[]))
                .unwrap_err()
                .contains("no triangles")
        );
        assert!(read(b"ply").is_err());
        let text =
            String::from_utf8_lossy(&good[..good.len() - 4 * CORNER - TRIANGLE]).into_owned();
        for (from, to, reason) in [
            (
                "element face 1\nproperty list uchar int vertex_indices\n",
                "",
                "does not hold corners",
            ),
            ("property float z\n", "", "just corners"),
            ("element vertex", "element face", "just corners"),
            ("element face", "element vertex", "just corners"),
            (
                "property list uchar int vertex_indices",
                "property float x",
                "just corners",
            ),
            (
                "vertex 4",
                "vertex 2000001",
                "2000001 corners and 1 triangles",
            ),
            ("face 1", "face 4000001", "4 corners and 4000001 triangles"),
        ] {
            assert!(text.contains(from), "{from}");
            let error = read(text.replacen(from, to, 1).as_bytes()).unwrap_err();
            assert!(error.contains(reason), "{error}");
        }
    }
}
