//! Decides whether a camera path can be trusted.
//!
//! COLMAP can place nearly every picture and still put half the room in the
//! wrong spot, and each part looks right on its own. So the share of placed
//! pictures alone says little. docs/scan-tools.md explains the measures and
//! lists their values for good and bad results.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{Database, Lens, Placed, read_lens, read_models};
use crate::pictures::{FEWEST, Pictures};
use crate::problem::Problem;
use crate::space::{
    Vec3, at_share, cross, dot, length, median, minus, square_to, times, turn_back, unit,
};

/// A pair of pictures counts as strongly linked from this many shared points.
/// Weaker pairs are often wrong themselves.
const STRONG: u32 = 50;
/// Largest distance in pixels for the middle one of a pair's points.
const FITS: f64 = 4.0;
/// The same for sorting out pairs with [`contradictions`].
const FITS_TURNS: f64 = 3.0;
/// Sideways tilt in degrees from which a picture counts as leaning.
const LEAN: f64 = 12.0;

/// What the checks found for one try.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Pictures given.
    pub frames: usize,
    /// Pictures in the largest piece. The other values are about that piece.
    pub placed: usize,
    /// Pieces that share nothing with each other.
    pub pieces: usize,
    /// Share of pictures that lean sideways. An upright phone hardly leans, so
    /// many of them mean that a part was joined at a wrong angle.
    pub leaning: f64,
    /// Speed of the fastest stretch compared with the usual speed. A high
    /// number means that a part got the wrong size.
    pub fastest: f64,
    /// Share of the strongly linked pairs that fit the path.
    pub explained: f64,
    /// Number of strongly linked pairs with both pictures placed.
    pub strong_pairs: usize,
    /// Pictures far away from their neighbours, or that see almost nothing.
    pub misplaced: Vec<String>,
    /// Pictures that share nothing with the next one.
    pub breaks: Vec<String>,
    /// The way up, as far as the pictures tell.
    pub up: Vec3,
    /// The lens that was found.
    pub lens: Option<Lens>,
    /// Folder of the largest piece.
    pub model: String,
}

/// Measures the models that COLMAP wrote to `folder`.
pub fn check(frames: usize, folder: &Path, base: &Database) -> Result<Check, Problem> {
    let models = read_models(folder)?;
    let mut check = Check {
        frames,
        placed: 0,
        pieces: models.len(),
        leaning: 0.0,
        fastest: 0.0,
        explained: 0.0,
        strong_pairs: 0,
        misplaced: Vec::new(),
        breaks: breaks(base)?,
        up: [0.0; 3],
        lens: None,
        model: String::new(),
    };
    let Some((path, placed)) = models.into_iter().next() else {
        return Ok(check);
    };
    let lens = read_lens(&path)?;
    let up = up(&placed);
    let leaning = |frame: &&Placed| dot(frame.turn[0], up).abs() > LEAN.to_radians().sin();
    check.placed = placed.len();
    check.leaning = share(placed.iter().filter(leaning).count(), placed.len());
    check.fastest = fastest(&placed);
    (check.strong_pairs, check.explained) = explained(&placed, &lens, base)?;
    check.misplaced = misplaced(&placed);
    check.up = up;
    check.lens = Some(lens);
    let name = path.file_name().unwrap_or_default();
    check.model = name.to_string_lossy().into_owned();
    Ok(check)
}

fn share(part: usize, all: usize) -> f64 {
    part as f64 / all.max(1) as f64
}

/// The way up: square to the sideways axis of most pictures. A few that lean
/// hardly change it. If the phone turned too little to tell, it is where the
/// tops of the pictures point.
fn up(placed: &[Placed]) -> Vec3 {
    let tops = placed.iter().map(|frame| times(frame.turn[1], -1.0));
    let top = unit(tops.fold([0.0; 3], |sum, top| minus(sum, times(top, -1.0))));
    let across = square_to([top].into_iter());
    let level = [across, cross(top, across)];
    let mut weights = vec![1.0; placed.len()];
    let mut up = top;
    for _ in 0..30 {
        let hint = (0.05 * weights.iter().map(|w| w * w).sum::<f64>()).sqrt();
        let sideways = placed.iter().zip(&weights);
        let sideways = sideways.map(|(frame, weight)| times(frame.turn[0], *weight));
        up = square_to(sideways.chain(level.map(|way| times(way, hint))));
        let weight = |frame: &Placed| 1.0 / (dot(frame.turn[0], up).abs() + 0.02).sqrt();
        weights = placed.iter().map(weight).collect();
    }
    times(up, dot(up, top).signum())
}

/// Distances between pictures that follow each other.
fn steps(placed: &[Placed]) -> Vec<f64> {
    let step = |[a, b]: &[Placed; 2]| length(minus(a.position, b.position));
    placed.array_windows().map(step).collect()
}

fn usual_step(placed: &[Placed]) -> f64 {
    median(steps(placed)).max(1e-9)
}

fn fastest(placed: &[Placed]) -> f64 {
    let steps = steps(placed);
    let stretches = steps.windows(steps.len().clamp(1, 12));
    let middles = stretches.map(|stretch| median(stretch.iter().copied()));
    middles.fold(0.0, f64::max) / usual_step(placed)
}

/// Compares each picture with the middle of up to four before and as many after
/// it. So the first and the last one cannot be judged.
fn misplaced(placed: &[Placed]) -> Vec<String> {
    let off: Vec<f64> = placed
        .iter()
        .enumerate()
        .map(|(index, frame)| {
            let side = index.min(placed.len() - 1 - index).min(4);
            let around = placed.iter().skip(index - side).take(2 * side + 1);
            let middle = |axis: fn(&Vec3) -> f64| median(around.clone().map(|f| axis(&f.position)));
            let middle = [middle(|p| p[0]), middle(|p| p[1]), middle(|p| p[2])];
            length(minus(frame.position, middle))
        })
        .collect();
    // On an even path the usual distance is nearly zero.
    let far = (4.0 * at_share(off.iter().copied(), 0.9)).max(usual_step(placed));
    let all = placed.iter().zip(off);
    all.filter(|(frame, off)| *off > far || frame.points < 30)
        .map(|(frame, _)| frame.name.clone())
        .collect()
}

/// Neighbouring pictures without a single confirmed shared point.
fn breaks(base: &Database) -> Result<Vec<String>, Problem> {
    let mut order: Vec<(String, i64)> = base.names()?.into_iter().map(|(id, n)| (n, id)).collect();
    order.sort();
    let linked: HashSet<[i64; 2]> = base.pairs(1)?.into_iter().map(|pair| pair.frames).collect();
    let broken = |[(_, a), (_, b)]: &&[(String, i64); 2]| !linked.contains(&[*a.min(b), *a.max(b)]);
    let steps = order.array_windows().filter(broken);
    Ok(steps.map(|[(name, _), _]| name.clone()).collect())
}

/// Middle value, over a pair's points, of how far each is from where the
/// other picture says it should be. In units of the focal length.
fn error(
    [first, second]: [&[Vec3]; 2],
    shared: &[[usize; 2]],
    off: impl Fn(Vec3, Vec3) -> f64,
) -> Option<f64> {
    let off = |[a, b]: &[usize; 2]| Some(off(*first.get(*a)?, *second.get(*b)?));
    let all: Option<Vec<f64>> = shared.iter().map(off).collect();
    all.map(median)
}

fn no_such_point() -> Problem {
    Problem::bad("COLMAP", "its database links points that do not exist")
}

type Rays<'a> = HashMap<i64, (&'a Placed, Vec<Vec3>)>;

/// The placed pictures by number, with the directions of their points in the
/// frame of the model.
fn turned<'a>(placed: &'a [Placed], lens: &Lens, base: &Database) -> Result<Rays<'a>, Problem> {
    let by_name: HashMap<_, _> = placed.iter().map(|f| (f.name.as_str(), f)).collect();
    let names = base.names()?;
    let mut all = HashMap::new();
    for (id, rays) in base.rays(lens)? {
        let frame = names.get(&id).and_then(|name| by_name.get(name.as_str()));
        if let Some(frame) = frame {
            let rays = rays.into_iter().map(|ray| turn_back(&frame.turn, ray));
            all.insert(id, (*frame, rays.collect()));
        }
    }
    Ok(all)
}

/// Strongly linked pairs, and the share of them that fits the path.
fn explained(placed: &[Placed], lens: &Lens, base: &Database) -> Result<(usize, f64), Problem> {
    let rays = turned(placed, lens, base)?;
    let (mut fit, mut all) = (0, 0);
    for pair in base.pairs(STRONG)? {
        let [Some((one, first)), Some((two, second))] = pair.frames.map(|id| rays.get(&id)) else {
            continue;
        };
        // The two directions and the way between the cameras lie in a plane.
        let way = unit(minus(two.position, one.position));
        let off = |a, b| {
            let across = cross(way, a);
            dot(across, b).abs() / length(across).max(0.05)
        };
        let error = error([first, second], &pair.shared, off).ok_or_else(no_such_point)?;
        all += 1;
        fit += usize::from(error * lens.focal[0] <= FITS);
    }
    Ok((all, share(fit, all)))
}

/// Pairs that contradict the directions of these pictures, or whose pictures
/// were not placed.
///
/// COLMAP's global mapper finds good directions for a shaky walk but bad
/// positions. The incremental one finds good positions, but one false pair
/// makes it join two parts of a room at a wrong angle. Without the pairs that
/// contradict the first, the second starts clean.
pub fn contradictions(
    placed: &[Placed],
    lens: &Lens,
    base: &Database,
) -> Result<Vec<i64>, Problem> {
    let rays = turned(placed, lens, base)?;
    let mut wrong = Vec::new();
    for pair in base.pairs(1)? {
        let [Some((_, first)), Some((_, second))] = pair.frames.map(|id| rays.get(&id)) else {
            wrong.push(pair.id);
            continue;
        };
        // With the right directions, one way of travel is square to all of
        // these.
        let across = pair.shared.iter();
        let across = across.filter_map(|[a, b]| Some(cross(*first.get(*a)?, *second.get(*b)?)));
        let way = square_to(across);
        let off = |a, b| dot(cross(a, b), way).abs() / length(cross(b, way)).max(0.05);
        let error = error([first, second], &pair.shared, off).ok_or_else(no_such_point)?;
        if error * lens.focal[0] > FITS_TURNS {
            wrong.push(pair.id);
        }
    }
    Ok(wrong)
}

fn percent(share: f64) -> String {
    format!("{:.0}%", share * 100.0)
}

impl Check {
    /// Everything that speaks against trusting the path. Nothing if it passed.
    /// The limits come from the trial, where correct results were far inside
    /// and wrong ones outside.
    pub fn doubts(&self) -> Vec<String> {
        let mut doubts = Vec::new();
        if self.pieces > 1 {
            doubts.push(format!(
                "The walk fell into {} pieces that could not be connected. Only the largest is \
                 used.",
                self.pieces
            ));
        }
        if share(self.placed, self.frames) < 0.9 {
            doubts.push(format!(
                "{} of {} pictures could not be placed.",
                self.frames - self.placed,
                self.frames
            ));
        }
        if self.leaning >= 0.05 {
            doubts.push(format!(
                "{} of the pictures lean sideways. A part of the room may be tilted.",
                percent(self.leaning)
            ));
        }
        if self.fastest >= 3.0 {
            doubts.push(format!(
                "One stretch is {:.1} times as fast as usual. A part of the room may have the \
                 wrong size.",
                self.fastest
            ));
        }
        if self.explained < 0.99 {
            doubts.push(format!(
                "{:.1}% of the picture pairs that clearly show the same thing contradict the \
                 path. Parts of the room may be in the wrong place.",
                (1.0 - self.explained) * 100.0
            ));
        }
        doubts
    }

    /// Whether the path is so far off that building from it would mislead.
    pub fn wrong(&self) -> bool {
        self.leaning > 0.1 || self.fastest > 4.0 || self.explained < 0.9
    }

    /// Whether enough pictures were placed to build something.
    pub fn enough(&self) -> bool {
        self.placed >= FEWEST && self.placed * 2 >= self.frames
    }
}

/// Likely reasons for a bad path, from the pictures and the breaks in it.
pub fn reasons(pictures: &Pictures, check: &Check) -> String {
    let mut text = Vec::new();
    match pictures.speed {
        Some(speed) if speed > 0.35 => text.push(format!(
            "The phone moved fast: the picture usually shifted by {speed:.1} times its width \
             every second. In a good recording that is 0.15 or less."
        )),
        _ => {}
    }
    match pictures.brightness {
        Some(light) if light < 0.2 => {
            text.push("The video is dark. Switch on every light.".into());
        }
        _ => {}
    }
    let time = |name: &String| {
        let picture = pictures
            .chosen
            .iter()
            .find(|picture| picture.file == *name)?;
        let seconds = picture.time_s?.max(0.0);
        Some(format!(
            "{:.0}:{:02.0}",
            (seconds / 60.0).floor(),
            (seconds % 60.0).floor()
        ))
    };
    let mut times: Vec<String> = check.breaks.iter().filter_map(time).collect();
    times.dedup();
    if !times.is_empty() {
        let more = if times.len() > 8 { " and later" } else { "" };
        times.truncate(8);
        text.push(format!(
            "Pictures that follow each other show nothing in common at {}{more} (minutes:seconds).",
            times.join(", ")
        ));
    }
    text.push(
        "Walk slowly, about one small step per second, keep furniture or edges in view, and see \
         \"How to record\" in docs/scan-tools.md."
            .into(),
    );
    text.join("\n")
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::PAIR;
    use crate::model::tests::{LENS, write_database, write_model};
    use crate::pictures::Chosen;
    use crate::space::matrix;
    use crate::support::Temp;

    /// A walk along a curve through a cloud of points, with a picture every
    /// few centimeters. `turn` and `shift` change a camera after the pictures
    /// were taken, as a wrong result would.
    pub struct Walk {
        pub frames: Vec<Placed>,
        pub names: Vec<String>,
        points: Vec<Vec<[f32; 2]>>,
        pairs: Vec<(usize, usize, Vec<[u32; 2]>)>,
    }

    fn quaternion(around_y: f64, around_z: f64) -> [f64; 4] {
        let ((sy, cy), (sz, cz)) = ((around_y / 2.0).sin_cos(), (around_z / 2.0).sin_cos());
        // First around y (down), then around the viewing axis.
        [cz * cy, -sz * sy, cz * sy, sz * cy]
    }

    fn placed(name: &str, quaternion: [f64; 4], position: Vec3) -> Placed {
        Placed {
            name: name.into(),
            quaternion,
            turn: matrix(quaternion),
            position,
            points: 100,
        }
    }

    impl Walk {
        pub fn new(count: usize) -> Walk {
            let cloud: Vec<Vec3> = (0..700_u32)
                .map(|n| {
                    let part = |by: u32| f64::from(n * by % 997) / 997.0 - 0.5;
                    [8.0 * part(409), 4.0 * part(733), 6.0 + 4.0 * part(131)]
                })
                .collect();
            let mut walk = Walk {
                frames: Vec::new(),
                names: Vec::new(),
                points: Vec::new(),
                pairs: Vec::new(),
            };
            let mut seen: Vec<HashMap<usize, u32>> = Vec::new();
            for index in 0..count {
                let along = index as f64 / count as f64;
                let place = [2.0 * along - 1.0, 0.1 * (along * 9.0).sin(), along.sin()];
                let turn = quaternion(0.3 * (along * 5.0).sin(), 0.02 * (along * 40.0).sin());
                let name = format!("{:06}.jpg", index + 1);
                let frame = placed(&name, turn, place);
                let (mut points, mut numbers) = (Vec::new(), HashMap::new());
                for (number, point) in cloud.iter().enumerate() {
                    let Some(pixel) = pixel(&frame, *point) else {
                        continue;
                    };
                    numbers.insert(number, u32::try_from(points.len()).unwrap());
                    points.push(pixel);
                }
                for (before, other) in seen.iter().enumerate().rev().take(4) {
                    let mut shared: Vec<[u32; 2]> = other
                        .iter()
                        .filter_map(|(number, a)| Some([*a, *numbers.get(number)?]))
                        .collect();
                    shared.sort_unstable();
                    walk.pairs.push((before, index, shared));
                }
                seen.push(numbers);
                walk.points.push(points);
                walk.names.push(name);
                walk.frames.push(frame);
            }
            walk
        }

        /// Writes the database and one model with these pictures.
        pub fn write(&self, folder: &Path) {
            let path = folder.join("database.db");
            write_database(&path, &self.names, &self.points, &self.pairs);
            write_model(&folder.join("sparse/0"), &self.frames, &LENS);
        }

        fn check(&self, name: &str) -> Check {
            let temp = Temp::new(name);
            self.write(&temp.path(""));
            let base = Database::read(&temp.path("database.db")).unwrap();
            check(self.names.len(), &temp.path("sparse"), &base).unwrap()
        }

        /// Turns the pictures from `start` on around the viewing axis of the
        /// first camera, together with the way they went.
        pub fn tilt(&mut self, start: usize, angle: f64) {
            let from = self.frames[start].position;
            let all = matrix(quaternion(0.0, -angle));
            for frame in &mut self.frames[start..] {
                let away = minus(frame.position, from);
                let away = turn_back(&all, away);
                frame.position = minus(from, times(away, -1.0));
                let [w, x, y, z] = frame.quaternion;
                let [a, _, _, d] = quaternion(0.0, -angle);
                // The old rotation after turning the world.
                frame.quaternion = [w * a - z * d, x * a + y * d, y * a - x * d, w * d + z * a];
                frame.turn = matrix(frame.quaternion);
            }
        }
    }

    /// Where the made-up lens shows a point.
    fn pixel(frame: &Placed, point: Vec3) -> Option<[f32; 2]> {
        let away = minus(point, frame.position);
        let [x, y, z] = frame.turn.map(|row| dot(row, away));
        let (x, y) = (x / z, y / z);
        let [k1, k2, p1, p2] = LENS.bend;
        let far = x * x + y * y;
        let grow = 1.0 + far * (k1 + far * k2);
        let u = x * grow + 2.0 * p1 * x * y + p2 * (far + 2.0 * x * x);
        let v = y * grow + p1 * (far + 2.0 * y * y) + 2.0 * p2 * x * y;
        let u = LENS.focal[0] * u + LENS.center[0];
        let v = LENS.focal[1] * v + LENS.center[1];
        let inside = (0.0..360.0).contains(&u) && (0.0..640.0).contains(&v) && z > 0.5;
        #[allow(clippy::cast_possible_truncation)]
        inside.then_some([u as f32, v as f32])
    }

    #[test]
    fn a_correct_path_passes_every_check() {
        let check = Walk::new(60).check("correct");
        assert_eq!((check.frames, check.placed, check.pieces), (60, 60, 1));
        assert_eq!(check.leaning, 0.0);
        assert!((1.0..2.0).contains(&check.fastest), "{}", check.fastest);
        assert!(check.strong_pairs > 200, "{}", check.strong_pairs);
        assert_eq!(check.explained, 1.0);
        assert!(check.misplaced.is_empty() && check.breaks.is_empty());
        assert!(dot(check.up, [0.0, -1.0, 0.0]) > 0.999, "{:?}", check.up);
        assert_eq!(check.lens, Some(LENS));
        assert_eq!(check.model, "0");
        assert!(check.doubts().is_empty() && !check.wrong() && check.enough());
    }

    #[test]
    fn a_tilted_part_is_noticed() {
        let mut walk = Walk::new(60);
        walk.tilt(40, 0.5);
        let check = walk.check("tilted");
        assert!((0.3..0.35).contains(&check.leaning), "{}", check.leaning);
        assert!(check.explained < 0.99, "{}", check.explained);
        assert!(check.wrong());
        assert!(dot(check.up, [0.0, -1.0, 0.0]) > 0.97, "{:?}", check.up);
        assert!(check.doubts().join(" ").contains("lean sideways"));
    }

    #[test]
    fn a_part_of_the_wrong_size_and_a_lost_picture_are_noticed() {
        let mut walk = Walk::new(60);
        let from = walk.frames[40].position;
        for frame in &mut walk.frames[40..] {
            frame.position = minus(from, times(minus(frame.position, from), -6.0));
        }
        let check = walk.check("size");
        assert!((5.0..8.0).contains(&check.fastest), "{}", check.fastest);
        assert!(check.wrong());
        assert!(check.doubts().join(" ").contains("times as fast"));

        let mut walk = Walk::new(60);
        walk.frames[20].position[1] += 3.0;
        walk.frames[30].points = 10;
        let check = walk.check("lost");
        assert_eq!(check.misplaced, ["000021.jpg", "000031.jpg"]);
        assert!(
            (0.9..0.99).contains(&check.explained),
            "{}",
            check.explained
        );
        assert!(!check.wrong());
        assert!(check.doubts().join(" ").contains("contradict the path"));
    }

    #[test]
    fn the_ends_of_an_even_path_are_not_misplaced() {
        let mut walk = Walk::new(40);
        for (index, frame) in walk.frames.iter_mut().enumerate() {
            frame.position = [index as f64 * 0.1, 0.0, 0.0];
        }
        assert!(misplaced(&walk.frames).is_empty());
        walk.frames[1].position[1] = 0.5;
        assert_eq!(misplaced(&walk.frames), ["000002.jpg"]);
    }

    #[test]
    fn missing_pictures_and_breaks_are_counted() {
        let mut walk = Walk::new(60);
        walk.pairs.retain(|(one, two, _)| *one >= 25 || *two < 25);
        walk.frames.drain(..35);
        let check = walk.check("few");
        assert_eq!((check.frames, check.placed), (60, 25));
        assert_eq!(check.breaks, ["000025.jpg"]);
        assert!(!check.enough());
        let doubts = check.doubts().join(" ");
        assert!(doubts.contains("35 of 60 pictures could not be placed"));
        let two = Check { pieces: 2, ..check };
        assert!(two.doubts().join(" ").contains("fell into 2 pieces"));
        // Too few in number, even though it is most of them.
        let tiny = Check {
            frames: 12,
            placed: 11,
            ..two
        };
        assert!(!tiny.enough());
    }

    #[test]
    fn nothing_placed_is_a_result_too() {
        let temp = Temp::new("nothing");
        let walk = Walk::new(3);
        walk.write(&temp.path(""));
        let empty = temp.path("empty");
        std::fs::create_dir(&empty).unwrap();
        let base = Database::read(&temp.path("database.db")).unwrap();
        let check = check(3, &empty, &base).unwrap();
        assert_eq!((check.placed, check.pieces), (0, 0));
        assert!(check.wrong() && !check.enough());
    }

    #[test]
    fn false_pairs_are_sorted_out() {
        let mut walk = Walk::new(30);
        // Two pictures that do not show the same, with random links.
        let false_links = (0..60).map(|n| [n, n * 7 % 60]).collect();
        walk.pairs.push((0, 29, false_links));
        // And one picture that was not placed.
        walk.frames.remove(10);
        let temp = Temp::new("false");
        walk.write(&temp.path(""));
        let base = Database::read(&temp.path("database.db")).unwrap();
        let wrong = contradictions(&walk.frames, &LENS, &base).unwrap();
        let wrong: Vec<_> = wrong.iter().map(|id| (id / PAIR, id % PAIR)).collect();
        assert_eq!(wrong.len(), 9, "{wrong:?}");
        assert!(wrong.contains(&(1, 30)));
        let others = wrong.iter().filter(|pair| **pair != (1, 30));
        assert!(
            others
                .into_iter()
                .all(|(one, two)| *one == 11 || *two == 11)
        );
    }

    #[test]
    fn links_to_points_that_do_not_exist_are_refused() {
        let mut walk = Walk::new(30);
        walk.pairs.push((0, 29, vec![[0, 99_999]; 60]));
        let temp = Temp::new("no point");
        walk.write(&temp.path(""));
        let base = Database::read(&temp.path("database.db")).unwrap();
        assert!(contradictions(&walk.frames, &LENS, &base).is_err());
        assert!(check(30, &temp.path("sparse"), &base).is_err());
    }

    #[test]
    fn reasons_name_speed_light_and_the_moments_of_breaks() {
        let chosen = |n: u32| Chosen {
            file: format!("{n}.jpg"),
            time_s: Some(f64::from(n) * 5.0),
        };
        let mut pictures = Pictures {
            width: 1080,
            height: 1920,
            seen: 100,
            other_shape: 0,
            speed: Some(1.04),
            brightness: Some(0.1),
            chosen: (0..20).map(chosen).collect(),
        };
        let mut check = Walk::new(3).check("reasons");
        check.breaks = vec!["13.jpg".into(), "14.jpg".into(), "none.jpg".into()];
        let text = reasons(&pictures, &check);
        assert!(text.contains("1.0 times its width"), "{text}");
        assert!(text.contains("dark"), "{text}");
        assert!(text.contains("at 1:05, 1:10 (minutes"), "{text}");
        check.breaks = (0..20).map(|n| format!("{n}.jpg")).collect();
        assert!(reasons(&pictures, &check).contains("0:35 and later"));
        (pictures.speed, pictures.brightness) = (Some(0.1), Some(0.5));
        pictures.chosen.clear();
        assert!(reasons(&pictures, &check).starts_with("Walk slowly"));
        (pictures.speed, pictures.brightness) = (None, None);
        assert!(reasons(&pictures, &check).starts_with("Walk slowly"));
    }
}
