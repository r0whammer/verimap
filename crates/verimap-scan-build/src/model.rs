//! Reads what COLMAP wrote: camera positions, the lens, and the points that
//! pictures share. All of it is untrusted: sizes are checked before memory is
//! taken, and numbers must be finite.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};

use crate::problem::{Problem, at};
use crate::space::{Mat3, Vec3, matrix, turn_back, unit};

const TOOL: &str = "COLMAP";
/// Far above what this command asks COLMAP for.
const MOST_FRAMES: u64 = 10_000;
const MOST_POINTS: u64 = 1_000_000;
/// COLMAP numbers a pair as smaller id * this + larger id.
pub const PAIR: i64 = 2_147_483_647;

fn wrong(detail: impl std::fmt::Display) -> Problem {
    Problem::bad(TOOL, detail)
}

/// A picture with a known place.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    /// Its file name.
    pub name: String,
    /// Rotation from the model's frame to the camera's (x right, y down, z
    /// forward) as w, x, y, z.
    pub quaternion: [f64; 4],
    /// The same as a matrix. Its rows are the camera's axes in the model.
    pub turn: Mat3,
    /// Where the camera was.
    pub position: Vec3,
    /// Points of the model that it sees.
    pub points: usize,
}

/// Pinhole lens in pixels, with COLMAP's OPENCV distortion.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Lens {
    /// Picture size.
    pub width: u64,
    /// Picture size.
    pub height: u64,
    /// Focal lengths.
    pub focal: [f64; 2],
    /// Optical center from the outer corner of the first pixel.
    pub center: [f64; 2],
    /// k1, k2, p1, p2. All zero for a straight lens.
    pub bend: [f64; 4],
}

struct Reader(BufReader<File>);

impl Reader {
    fn open(path: &Path) -> Result<Reader, Problem> {
        Ok(Reader(BufReader::new(File::open(path).map_err(at(path))?)))
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], Problem> {
        let mut bytes = [0; N];
        let read = self.0.read_exact(&mut bytes);
        read.map_err(|_| wrong("a model file ends too early"))?;
        Ok(bytes)
    }

    fn u32(&mut self) -> Result<u32, Problem> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }

    fn count(&mut self, most: u64) -> Result<u64, Problem> {
        let count = u64::from_le_bytes(self.bytes()?);
        if count > most {
            return Err(wrong(format!("a model file promises {count} entries")));
        }
        Ok(count)
    }

    fn numbers<const N: usize>(&mut self) -> Result<[f64; N], Problem> {
        let mut numbers = [0.0; N];
        for number in &mut numbers {
            *number = f64::from_le_bytes(self.bytes()?);
        }
        if !numbers.iter().all(|n| n.is_finite()) {
            return Err(wrong("a model file holds a number that is not finite"));
        }
        Ok(numbers)
    }
}

/// The pictures of a model, in the order they were taken.
pub fn read_frames(model: &Path) -> Result<Vec<Placed>, Problem> {
    let mut file = Reader::open(&model.join("images.bin"))?;
    let mut frames = Vec::new();
    for _ in 0..file.count(MOST_FRAMES)? {
        let _id = file.u32()?;
        let quaternion: [f64; 4] = file.numbers()?;
        let length = quaternion.iter().map(|q| q * q).sum::<f64>();
        if (length - 1.0).abs() > 1e-6 {
            return Err(wrong("a camera's rotation is not one"));
        }
        let turn = matrix(quaternion);
        let position = turn_back(&turn, file.numbers()?).map(|x| -x);
        let _camera = file.u32()?;
        let mut name = Vec::new();
        loop {
            match file.bytes()? {
                [0] => break,
                [_] if name.len() > 255 => return Err(wrong("a picture's name is too long")),
                [byte] => name.push(byte),
            }
        }
        let mut points = 0;
        for _ in 0..file.count(MOST_POINTS)? {
            let _where: [u8; 16] = file.bytes()?;
            points += usize::from(file.bytes()? != [0xff; 8]);
        }
        frames.push(Placed {
            name: String::from_utf8_lossy(&name).into_owned(),
            quaternion,
            turn,
            position,
            points,
        });
    }
    frames.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(frames)
}

/// The one lens of a model.
pub fn read_lens(model: &Path) -> Result<Lens, Problem> {
    let mut file = Reader::open(&model.join("cameras.bin"))?;
    let count = file.count(MOST_FRAMES)?;
    let _id = file.u32()?;
    let kind = file.u32()?;
    let size = [file.count(1 << 20)?, file.count(1 << 20)?];
    let [fx, fy, cx, cy] = file.numbers()?;
    let bend = match (count, kind) {
        (1, 1) => [0.0; 4],
        (1, 4) => file.numbers()?,
        _ => {
            let text = format!("it used {count} lenses of kind {kind} instead of one");
            return Err(wrong(text));
        }
    };
    if fx <= 0.0 || fy <= 0.0 {
        return Err(wrong("the focal length is not positive"));
    }
    Ok(Lens {
        width: size[0],
        height: size[1],
        focal: [fx, fy],
        center: [cx, cy],
        bend,
    })
}

/// The models in a folder with their pictures, the largest first.
pub fn read_models(folder: &Path) -> Result<Vec<(PathBuf, Vec<Placed>)>, Problem> {
    let mut models = Vec::new();
    for entry in fs::read_dir(folder).map_err(at(folder))? {
        let path = entry.map_err(at(folder))?.path();
        if path.join("images.bin").exists() {
            let frames = read_frames(&path)?;
            models.push((path, frames));
        }
    }
    models.sort_by(|(a, one), (b, two)| two.len().cmp(&one.len()).then(a.cmp(b)));
    Ok(models)
}

impl Lens {
    /// COLMAP's text form, in the order of its OPENCV model.
    pub fn params(&self) -> String {
        let all = [&self.focal[..], &self.center, &self.bend].concat();
        let all: Vec<_> = all.iter().map(|n| format!("{n:.6}")).collect();
        all.join(",")
    }

    /// Whether this can be the lens of a phone or camera. A path that is wrong
    /// often comes with an absurd lens.
    pub fn plausible(&self) -> bool {
        let long = self.width.max(self.height) as f64;
        let focal = self.focal.iter().all(|f| (0.35..2.5).contains(&(f / long)));
        focal && self.bend.iter().all(|b| b.abs() < 0.5)
    }

    /// The direction in which a pixel looks, seen from the camera.
    fn ray(&self, x: f64, y: f64) -> Vec3 {
        let [k1, k2, p1, p2] = self.bend;
        let start_x = (x - self.center[0]) / self.focal[0];
        let start_y = (y - self.center[1]) / self.focal[1];
        let (mut x, mut y) = (start_x, start_y);
        // The bend is known for the straight position only, so approach it.
        for _ in 0..10 {
            let far = x * x + y * y;
            let grow = 1.0 + far * (k1 + far * k2);
            let side_x = 2.0 * p1 * x * y + p2 * (far + 2.0 * x * x);
            let side_y = p1 * (far + 2.0 * y * y) + 2.0 * p2 * x * y;
            (x, y) = ((start_x - side_x) / grow, (start_y - side_y) / grow);
        }
        unit([x, y, 1.0])
    }
}

/// COLMAP's file of points and matches.
pub struct Database(Connection);

fn sql(error: rusqlite::Error) -> Problem {
    wrong(format!("its database cannot be used: {error}"))
}

/// Two pictures and the numbers of the points that they share.
pub struct Pair {
    /// Number of the pair.
    pub id: i64,
    /// The two pictures.
    pub frames: [i64; 2],
    /// Which point of the first is which of the second.
    pub shared: Vec<[usize; 2]>,
}

impl Database {
    /// Opens it for reading only.
    pub fn read(path: &Path) -> Result<Database, Problem> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY;
        Connection::open_with_flags(path, flags)
            .map(Database)
            .map_err(sql)
    }

    /// Opens it for changes.
    pub fn change(path: &Path) -> Result<Database, Problem> {
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE;
        Connection::open_with_flags(path, flags)
            .map(Database)
            .map_err(sql)
    }

    /// Picture names by number.
    pub fn names(&self) -> Result<HashMap<i64, String>, Problem> {
        let mut query = self
            .0
            .prepare("SELECT image_id, name FROM images")
            .map_err(sql)?;
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        rows.map_err(sql)?.collect::<Result<_, _>>().map_err(sql)
    }

    /// For each picture the directions of its points, seen from the camera.
    pub fn rays(&self, lens: &Lens) -> Result<HashMap<i64, Vec<Vec3>>, Problem> {
        let text = "SELECT image_id, rows, cols, data FROM keypoints WHERE rows > 0";
        let mut query = self.0.prepare(text).map_err(sql)?;
        let rows = query.query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        });
        let mut rays = HashMap::new();
        for row in rows.map_err(sql)? {
            let (id, rows, cols, data): (i64, u32, u32, Vec<u8>) = row.map_err(sql)?;
            let points = table(rows, cols, &data)?;
            let ray = |point: &[[u8; 4]]| {
                let mut place = point.iter().map(|n| f64::from(f32::from_le_bytes(*n)));
                let ray = lens.ray(place.next()?, place.next()?);
                ray.iter().all(|n| n.is_finite()).then_some(ray)
            };
            let all: Option<_> = points.map(ray).collect();
            rays.insert(id, all.ok_or_else(|| wrong("a point has no place"))?);
        }
        Ok(rays)
    }

    /// The pairs of pictures that share at least so many confirmed points.
    pub fn pairs(&self, least: u32) -> Result<Vec<Pair>, Problem> {
        let text = "SELECT pair_id, rows, cols, data FROM two_view_geometries \
                    WHERE rows >= ? AND rows > 0 ORDER BY pair_id";
        let mut query = self.0.prepare(text).map_err(sql)?;
        let rows = query.query_map([least], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        });
        let mut pairs = Vec::new();
        for row in rows.map_err(sql)? {
            let (id, rows, cols, data): (i64, u32, u32, Vec<u8>) = row.map_err(sql)?;
            let number = |n: &[u8; 4]| usize::try_from(u32::from_le_bytes(*n)).ok();
            let two = |pair: &[[u8; 4]]| Some([number(pair.first()?)?, number(pair.get(1)?)?]);
            let shared: Option<_> = table(rows, cols, &data)?.map(two).collect();
            pairs.push(Pair {
                id,
                frames: [id / PAIR, id % PAIR],
                shared: shared.ok_or_else(|| wrong("a pair has no points"))?,
            });
        }
        Ok(pairs)
    }

    /// Forgets that these pairs share anything.
    pub fn drop_pairs(&mut self, ids: &[i64]) -> Result<(), Problem> {
        let change = self.0.transaction().map_err(sql)?;
        for id in ids {
            for table in ["two_view_geometries", "matches"] {
                let text = format!("DELETE FROM {table} WHERE pair_id = ?");
                change.execute(&text, [id]).map_err(sql)?;
            }
        }
        change.commit().map_err(sql)
    }
}

/// Splits a stored table of 4-byte numbers into its rows.
fn table(rows: u32, cols: u32, data: &[u8]) -> Result<impl Iterator<Item = &[[u8; 4]]>, Problem> {
    let (cells, rest) = data.as_chunks::<4>();
    let fits = usize::try_from(u64::from(rows) * u64::from(cols)) == Ok(cells.len());
    match usize::try_from(cols) {
        Ok(cols @ 2..) if fits && rest.is_empty() => Ok(cells.chunks_exact(cols)),
        _ => Err(wrong("a table in its database has the wrong size")),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::space::{dot, minus};
    use crate::support::Temp;
    use std::io::Write as _;

    /// The lens of the made-up room.
    pub const LENS: Lens = Lens {
        width: 360,
        height: 640,
        focal: [450.0, 455.0],
        center: [180.0, 320.0],
        bend: [0.04, -0.02, 0.001, 0.002],
    };

    /// Writes `images.bin` and `cameras.bin` as COLMAP does.
    pub fn write_model(folder: &Path, frames: &[Placed], lens: &Lens) {
        fs::create_dir_all(folder).unwrap();
        let mut images = Vec::new();
        images.extend(u64::try_from(frames.len()).unwrap().to_le_bytes());
        for frame in frames {
            images.extend(7_u32.to_le_bytes());
            let back = frame.turn.map(|row| -dot(row, frame.position));
            for number in frame.quaternion.into_iter().chain(back) {
                images.extend(number.to_le_bytes());
            }
            images.extend(1_u32.to_le_bytes());
            images.extend(frame.name.as_bytes());
            images.push(0);
            images.extend(u64::try_from(frame.points + 1).unwrap().to_le_bytes());
            for point in 0..=frame.points {
                images.extend([0; 16]);
                let id = if point == 0 { u64::MAX } else { 5 };
                images.extend(id.to_le_bytes());
            }
        }
        fs::write(folder.join("images.bin"), images).unwrap();
        let straight = lens.bend == [0.0; 4];
        let mut cameras = Vec::new();
        cameras.extend(1_u64.to_le_bytes());
        cameras.extend(1_u32.to_le_bytes());
        cameras.extend(if straight { 1_u32 } else { 4 }.to_le_bytes());
        cameras.extend(lens.width.to_le_bytes());
        cameras.extend(lens.height.to_le_bytes());
        let bend = if straight { &[][..] } else { &lens.bend };
        for number in [&lens.focal[..], &lens.center, bend].concat() {
            cameras.extend(number.to_le_bytes());
        }
        fs::write(folder.join("cameras.bin"), cameras).unwrap();
    }

    fn frame(name: &str, quaternion: [f64; 4], position: Vec3) -> Placed {
        Placed {
            name: name.into(),
            quaternion,
            turn: matrix(quaternion),
            position,
            points: 3,
        }
    }

    #[test]
    fn models_are_read_back_in_order() {
        let temp = Temp::new("model");
        let half = 0.5_f64.sqrt();
        let two = frame("000002.jpg", [half, 0.0, half, 0.0], [1.0, 2.0, 3.0]);
        let one = frame("000001.jpg", [1.0, 0.0, 0.0, 0.0], [-1.0, 0.0, 0.5]);
        write_model(&temp.path("sparse/0"), std::slice::from_ref(&one), &LENS);
        write_model(&temp.path("sparse/1"), &[two.clone(), one.clone()], &LENS);
        temp.write("sparse/log.txt", "");
        let models = read_models(&temp.path("sparse")).unwrap();
        assert_eq!(models.len(), 2);
        let (path, frames) = &models[0];
        assert!(path.ends_with("1"));
        assert_eq!(frames[0], one);
        assert_eq!(frames[1].name, two.name);
        assert!(
            minus(frames[1].position, two.position)
                .iter()
                .all(|x| x.abs() < 1e-12)
        );
        assert_eq!(read_lens(path).unwrap(), LENS);
        let straight = Lens {
            bend: [0.0; 4],
            ..LENS
        };
        write_model(&temp.path("sparse/2"), &[], &straight);
        assert_eq!(read_lens(&temp.path("sparse/2")).unwrap(), straight);
        assert!(read_models(&temp.path("nothing")).is_err());
    }

    #[test]
    fn damaged_models_are_refused() {
        let temp = Temp::new("damaged");
        let folder = temp.path("0");
        let good = frame("1.jpg", [1.0, 0.0, 0.0, 0.0], [0.0; 3]);
        let refused = |frames: &[Placed], lens: &Lens| {
            write_model(&folder, frames, lens);
            let error = read_frames(&folder)
                .map(|_| ())
                .and(read_lens(&folder).map(|_| ()));
            error.unwrap_err().to_string()
        };
        let mut bad = good.clone();
        bad.position[1] = f64::NAN;
        assert!(refused(&[bad], &LENS).contains("not finite"));
        let mut bad = good.clone();
        bad.quaternion[0] = 1.1;
        assert!(refused(&[bad], &LENS).contains("rotation"));
        let mut bad = good.clone();
        bad.name = "x".repeat(300);
        assert!(refused(&[bad], &LENS).contains("too long"));
        for focal in [[0.0, 1.0], [1.0, -1.0]] {
            let lens = Lens { focal, ..LENS };
            assert!(refused(std::slice::from_ref(&good), &lens).contains("not positive"));
        }
        write_model(&folder, &[good], &LENS);
        let images = fs::read(folder.join("images.bin")).unwrap();
        fs::write(folder.join("images.bin"), &images[..images.len() - 1]).unwrap();
        assert!(
            read_frames(&folder)
                .unwrap_err()
                .to_string()
                .contains("too early")
        );
        fs::write(folder.join("images.bin"), u64::MAX.to_le_bytes()).unwrap();
        assert!(
            read_frames(&folder)
                .unwrap_err()
                .to_string()
                .contains("promises")
        );
        let mut cameras = fs::read(folder.join("cameras.bin")).unwrap();
        cameras[12] = 2;
        fs::write(folder.join("cameras.bin"), cameras).unwrap();
        assert!(
            read_lens(&folder)
                .unwrap_err()
                .to_string()
                .contains("of kind 2")
        );
        assert!(read_lens(&temp.path("none")).is_err());
    }

    #[test]
    fn only_plausible_lenses_are_passed_on() {
        assert!(LENS.plausible());
        assert_eq!(
            LENS.params(),
            "450.000000,455.000000,180.000000,320.000000,0.040000,-0.020000,0.001000,0.002000"
        );
        for (focal, bend) in [
            ([100.0, 455.0], LENS.bend),
            ([450.0, 9000.0], LENS.bend),
            (LENS.focal, [0.0, 7.0, 0.0, 0.0]),
        ] {
            let lens = Lens {
                focal,
                bend,
                ..LENS
            };
            assert!(!lens.plausible());
        }
    }

    /// A database with these pictures, points and pairs.
    pub fn write_database(
        path: &Path,
        names: &[String],
        points: &[Vec<[f32; 2]>],
        pairs: &[(usize, usize, Vec<[u32; 2]>)],
    ) {
        let _ = fs::remove_file(path);
        let base = Connection::open(path).unwrap();
        base.execute_batch(
            "BEGIN; CREATE TABLE images (image_id INTEGER, name TEXT);
             CREATE TABLE keypoints (image_id INTEGER, rows INTEGER, cols INTEGER, data BLOB);
             CREATE TABLE matches (pair_id INTEGER, rows INTEGER);
             CREATE TABLE two_view_geometries
                 (pair_id INTEGER, rows INTEGER, cols INTEGER, data BLOB);",
        )
        .unwrap();
        let count = |n: usize| i64::try_from(n).unwrap();
        for (id, (name, points)) in names.iter().zip(points).enumerate() {
            let id = count(id + 1);
            base.execute("INSERT INTO images VALUES (?, ?)", (id, name))
                .unwrap();
            // COLMAP adds two more columns to SIFT points.
            let mut data = Vec::new();
            for [x, y] in points {
                for number in [*x, *y, 1.0, 0.0] {
                    data.write_all(&number.to_le_bytes()).unwrap();
                }
            }
            let row = (id, count(points.len()), 4, data);
            base.execute("INSERT INTO keypoints VALUES (?, ?, ?, ?)", row)
                .unwrap();
        }
        for (one, two, shared) in pairs {
            let id = PAIR * count(one + 1) + count(two + 1);
            let data: Vec<u8> = shared
                .iter()
                .flatten()
                .flat_map(|n| n.to_le_bytes())
                .collect();
            let rows = count(shared.len());
            let row = (id, rows, 2, data);
            base.execute("INSERT INTO two_view_geometries VALUES (?, ?, ?, ?)", row)
                .unwrap();
            base.execute("INSERT INTO matches VALUES (?, ?)", (id, rows))
                .unwrap();
        }
        base.execute_batch("COMMIT").unwrap();
    }

    #[test]
    fn points_and_pairs_are_read_and_dropped() {
        let temp = Temp::new("database");
        let path = temp.path("database.db");
        let names = ["1.jpg".to_string(), "2.jpg".to_string()];
        let points = [vec![[180.0, 320.0], [0.0, 0.0]], vec![[180.0, 320.0]]];
        write_database(&path, &names, &points, &[(0, 1, vec![[1, 0]])]);
        let mut base = Database::change(&path).unwrap();
        assert_eq!(base.names().unwrap()[&2], "2.jpg");
        let rays = base.rays(&LENS).unwrap();
        assert_eq!(rays[&1][0], [0.0, 0.0, 1.0]);
        let corner = rays[&1][1];
        assert!(corner[0] < -0.3 && corner[1] < -0.5, "{corner:?}");
        let pairs = base.pairs(1).unwrap();
        assert_eq!(
            (pairs[0].frames, &pairs[0].shared[..]),
            ([1, 2], &[[1, 0]][..])
        );
        assert!(base.pairs(2).unwrap().is_empty());
        base.drop_pairs(&[pairs[0].id]).unwrap();
        assert!(Database::read(&path).unwrap().pairs(0).unwrap().is_empty());
    }

    #[test]
    fn damaged_databases_are_refused() {
        let temp = Temp::new("bad database");
        assert!(Database::read(&temp.path("none.db")).is_err());
        assert!(Database::change(&temp.path("none.db")).is_err());
        let path = temp.write("text.db", "this is not a database, only a longer text");
        assert!(Database::read(&path).unwrap().names().is_err());
        assert!(Database::read(&path).unwrap().rays(&LENS).is_err());
        assert!(Database::read(&path).unwrap().pairs(0).is_err());
        assert!(Database::change(&path).unwrap().drop_pairs(&[1]).is_err());
        let path = temp.path("database.db");
        write_database(&path, &["1.jpg".into()], &[vec![[f32::NAN, 0.0]]], &[]);
        let error = Database::read(&path).unwrap().rays(&LENS).unwrap_err();
        assert!(error.to_string().contains("no place"), "{error}");
        assert!(table(1, 2, &[0; 8]).is_ok());
        for (rows, cols, bytes) in [
            (1, 2, 7),
            (1, 2, 9),
            (2, 2, 8),
            (2, 1, 8),
            (u32::MAX, u32::MAX, 8),
        ] {
            assert!(table(rows, cols, &vec![0; bytes]).is_err());
        }
    }
}
