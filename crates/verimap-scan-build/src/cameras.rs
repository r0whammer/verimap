//! The second step: where each picture was taken.
//!
//! No single setting worked for every recording in the trial. So this starts
//! with the simple method, which is exact for calm recordings, checks the
//! result, and goes on to the methods for shaky ones only if it failed.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::files;
use crate::model::{Database, Lens};
use crate::path::{Check, check, reasons};
use crate::pictures::Pictures;
use crate::problem::{Problem, at};
use crate::run::{Call, Watch};
use crate::stage::{Done, Place, Stages};
use crate::tools::{Toolbox, library_folders};

/// Focal length to start from, compared with the longer side of a picture.
/// Typical for phones while filming. COLMAP then finds the real one.
const FOCAL: &str = "0.75";
/// The same start gives nearly the same result.
const START: &str = "--default_random_seed 1";
/// From shaky recordings the learned method finds a good path or a wrong one by
/// chance: 4% or 28% of the pictures of the same room leaned sideways. So it
/// gets several starts.
const STARTS: [(&str, &str, &str); 3] = [
    ("learned, start 1", "learned-1-path", START),
    (
        "learned, start 2",
        "learned-2-path",
        "--default_random_seed 2",
    ),
    (
        "learned, start 3",
        "learned-3-path",
        "--default_random_seed 3",
    ),
];

/// One way that was tried.
#[derive(Debug, Clone, Serialize)]
pub struct Tried {
    /// Its name in the report.
    pub method: &'static str,
    /// How it went.
    pub check: Check,
    /// What speaks against it.
    pub doubts: Vec<String>,
}

/// The path that is used.
#[derive(Debug)]
pub struct Path3d {
    /// Everything that was tried, in order.
    pub tried: Vec<Tried>,
    /// Which one of them is used.
    pub best: usize,
    /// Its model, as seen from the folder of all steps.
    pub model: String,
    /// Stands for everything it was made from.
    pub key: String,
}

/// Runs COLMAP.
pub struct Colmap<'a> {
    /// The steps of this build.
    pub stages: &'a Stages<'a>,
    /// Limits. Its folder is the folder of all steps.
    pub watch: Watch<'a>,
    /// The program.
    pub program: PathBuf,
    /// Where the libraries for the learned models are.
    pub libraries: Vec<PathBuf>,
}

/// Settings for finding and matching points.
struct Points<'a> {
    name: &'a str,
    finder: Vec<OsString>,
    matcher: Vec<OsString>,
}

/// Stands for a list of settings. The folders of the tools are not one.
fn settings<'a>(words: impl Iterator<Item = &'a OsString>) -> String {
    let words: Vec<_> = words.map(|word| word.to_string_lossy()).collect();
    let names = words.iter().map(|word| word.rsplit(['/', '\\']).next());
    files::hash_texts(names.flatten())
}

fn words(text: &str) -> Vec<OsString> {
    text.split_whitespace().map(OsString::from).collect()
}

impl Colmap<'_> {
    /// Runs one of its commands. `extra` holds arguments that may contain
    /// spaces, such as paths.
    pub fn run(&self, place: &Place, text: &str, extra: Vec<OsString>) -> Result<(), Problem> {
        let mut args = words(text);
        let command = args.first().map(|name| name.to_string_lossy().into_owned());
        let command = command.unwrap_or_default();
        args.extend(words("--log_target stderr --log_color 0"));
        args.extend(extra);
        self.watch.run(&Call {
            tool: "COLMAP",
            program: &self.program,
            args,
            folder: self.watch.folder,
            log: place.folder.join(format!("{command}.log")),
            libraries: &self.libraries,
        })
    }

    /// Finds points in every picture and the same points in others.
    fn points(&self, pictures: &str, points: Points<'_>) -> Result<Done<()>, Problem> {
        let settings = settings(points.finder.iter().chain(&points.matcher));
        self.stages
            .run(points.name, &[pictures, &settings], |place| {
                let text = format!(
                    "feature_extractor --database_path {} --image_path pictures/images \
                     {START} --ImageReader.single_camera 1 \
                     --ImageReader.camera_model OPENCV \
                     --ImageReader.default_focal_length_factor {FOCAL}",
                    place.arg("database.db")
                );
                self.run(place, &text, points.finder)?;
                self.link(place, points.matcher)
            })
    }

    /// Finds the same points in pictures close to each other, and in pictures
    /// of places that the camera came back to.
    fn link(&self, place: &Place, matcher: Vec<OsString>) -> Result<(), Problem> {
        let text = format!(
            "sequential_matcher --database_path {} {START} \
             --SequentialMatching.overlap 10 --SequentialMatching.loop_detection 1",
            place.arg("database.db")
        );
        self.run(place, &text, matcher)
    }

    /// Adds the links that `matcher` finds to a copy of the points.
    fn more_links(&self, points: &Done<()>, matcher: Vec<OsString>) -> Result<Done<()>, Problem> {
        let made_from = [points.key.as_str(), &settings(matcher.iter())];
        self.stages.run("dense-points", &made_from, |place| {
            let base = points.folder.join("database.db");
            files::copy(&base, &place.folder.join("database.db"))?;
            self.link(place, matcher)
        })
    }

    /// Finds the camera positions from matched points. Finding nothing is a
    /// result, not a failure.
    fn map(&self, place: &Place, base: &Path, settings: &str) -> Result<(), Problem> {
        let sparse = place.folder.join("sparse");
        fs::create_dir(&sparse).map_err(at(&sparse))?;
        // The mapper writes to its database, and finished steps never change.
        let own = place.folder.join("mapper");
        fs::create_dir(&own).map_err(at(&own))?;
        files::copy(base, &own.join("database.db"))?;
        let text = format!(
            "mapper --database_path {} --image_path pictures/images --output_path {} {settings}",
            place.arg("mapper/database.db"),
            place.arg("sparse")
        );
        let done = self.run(place, &text, Vec::new());
        files::remove(&own)?;
        match done {
            Err(Problem::ToolFailed { code: Some(1), .. }) if files::size(&sparse) == 0 => Ok(()),
            done => done,
        }
    }

    /// One complete try: positions, and how good they are.
    fn try_out(
        &self,
        name: &str,
        frames: usize,
        points: &Done<()>,
        settings: &str,
    ) -> Result<Done<Check>, Problem> {
        self.stages.run(name, &[&points.key, settings], |place| {
            let base = points.folder.join("database.db");
            self.map(place, &base, settings)?;
            let base = Database::read(&base)?;
            check(frames, &place.folder.join("sparse"), &base)
        })
    }
}

/// Finds the camera path, or explains why there is none to build from.
pub fn find(
    colmap: &mut Colmap<'_>,
    toolbox: &Toolbox<'_>,
    pictures: &Done<Pictures>,
    simple_only: bool,
) -> Result<Path3d, Problem> {
    let say = colmap.watch.say;
    let frames = pictures.result.chosen.len();
    let packs = &toolbox.packs;
    let mut tries = Vec::new();

    say("      Trying the simple method first.");
    let finder = words(
        "--FeatureExtraction.type SIFT --FeatureExtraction.max_image_size 1920 \
         --SiftExtraction.max_num_features 8192",
    );
    let mut matcher = words(
        "--FeatureMatching.type SIFT_BRUTEFORCE --SequentialMatching.loop_detection_period 5 \
         --SequentialMatching.vocab_tree_path",
    );
    matcher.push(toolbox.get(&packs.simple_places)?.into());
    let points = colmap.points(
        &pictures.key,
        Points {
            name: "simple-points",
            finder,
            matcher,
        },
    )?;
    let simple = colmap.try_out("simple-path", frames, &points, START)?;
    let lens = simple.result.lens.filter(Lens::plausible);
    let passed = add(&mut tries, "simple", simple, say);

    if !passed && !simple_only {
        say("      The path is not good enough. Trying the methods for shaky recordings.");
        for pack in &packs.nvidia {
            let folder = toolbox.get(pack)?;
            colmap.libraries.extend(library_folders(&folder));
        }
        let mut finder = words(
            "--FeatureExtraction.type ALIKED_N16ROT --FeatureExtraction.max_image_size 1280 \
             --AlikedExtraction.max_num_features 4096",
        );
        if let Some(lens) = lens {
            finder.extend(["--ImageReader.camera_params".into(), lens.params().into()]);
        }
        finder.push("--AlikedExtraction.n16rot_model_path".into());
        finder.push(toolbox.get(&packs.learned_points)?.into());
        let mut matcher = words("--FeatureMatching.type ALIKED_LIGHTGLUE");
        matcher.push("--SequentialMatching.vocab_tree_path".into());
        matcher.push(toolbox.get(&packs.learned_places)?.into());
        matcher.push("--AlikedMatching.lightglue_model_path".into());
        matcher.push(toolbox.get(&packs.learned_matcher)?.into());
        matcher.push("--SequentialMatching.loop_detection_period".into());
        let every = |pictures: &str| {
            let mut matcher = matcher.clone();
            matcher.push(pictures.into());
            matcher
        };
        let points = colmap.points(
            &pictures.key,
            Points {
                name: "learned-points",
                finder,
                matcher: every("5"),
            },
        )?;
        for (method, name, start) in STARTS {
            let path = colmap.try_out(name, frames, &points, start)?;
            let enough = path.result.enough();
            if add(&mut tries, method, path, say) {
                return choose(tries, &pictures.result);
            }
            // Other starts differ in where the pictures are, not in how many.
            if !enough {
                break;
            }
        }
        // Accepts only pairs that share many points, so it needs more pairs.
        let points = colmap.more_links(&points, every("1"))?;
        let strict = format!("{START} --Mapper.min_num_matches 80");
        let strict = colmap.try_out("strict-path", frames, &points, &strict)?;
        add(&mut tries, "strict", strict, say);
    }
    choose(tries, &pictures.result)
}

type Try = (Tried, String, String);

/// Tells the user how a try went and keeps it. True if it passed every check.
fn add(tries: &mut Vec<Try>, method: &'static str, done: Done<Check>, say: &dyn Fn(&str)) -> bool {
    let model = done.arg(&format!("sparse/{}", done.result.model));
    let check = done.result;
    let doubts = check.doubts();
    say(&format!(
        "      Placed {} of {} pictures; {:.1}% of the strong links fit.",
        check.placed,
        check.frames,
        check.explained * 100.0
    ));
    let passed = doubts.is_empty();
    let tried = Tried {
        method,
        check,
        doubts,
    };
    tries.push((tried, model, done.key));
    passed
}

/// Takes the try that passed every check, or else the one that placed the most
/// pictures and is not plainly wrong.
fn choose(tries: Vec<Try>, pictures: &Pictures) -> Result<Path3d, Problem> {
    let most = |wrong: bool| {
        let same = tries.iter().enumerate();
        let same = same.filter(|(_, (tried, ..))| tried.check.wrong() == wrong);
        // Of equally good ones, the first and simplest.
        let same = same.map(|(index, (tried, ..))| (index, tried));
        same.rev()
            .max_by_key(|(_, tried)| (tried.doubts.is_empty(), tried.check.placed))
    };
    let best = match (most(false), most(true)) {
        (Some((index, tried)), _) if tried.check.enough() => index,
        (None, Some((_, tried))) if tried.check.enough() => {
            let why = reasons(pictures, &tried.check);
            let doubts = tried.doubts.join("\n");
            return Err(Problem::WrongPath(format!("{doubts}\n{why}")));
        }
        (honest, wrong) => {
            let check = honest.or(wrong).map(|(_, tried)| &tried.check);
            return Err(Problem::TooFewPlaced {
                placed: check.map_or(0, |check| check.placed),
                frames: pictures.chosen.len(),
                why: check.map_or(String::new(), |check| reasons(pictures, check)),
            });
        }
    };
    let mut tried = Vec::new();
    let mut used = (String::new(), String::new());
    for (index, (one, model, key)) in tries.into_iter().enumerate() {
        tried.push(one);
        if index == best {
            used = (model, key);
        }
    }
    Ok(Path3d {
        tried,
        best,
        model: used.0,
        key: used.1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::path::tests::Walk;
    use crate::pictures::Chosen;
    use crate::support::{PICTURES, Room, watch};
    use std::cell::RefCell;

    fn search(room: &Room, simple_only: bool) -> Result<Path3d, Problem> {
        let work = room.0.path("work");
        let shelf = room.0.path("shelf");
        for folder in [&work, &shelf] {
            fs::create_dir_all(folder).unwrap();
        }
        let stages = Stages::new(&work, &|_| {}, "");
        let chosen = |n: usize| Chosen {
            file: format!("{:06}.jpg", n + 1),
            time_s: None,
        };
        let pictures = stages.run("pictures", &[], |_| {
            Ok(Pictures {
                width: 360,
                height: 640,
                seen: PICTURES,
                other_shape: 0,
                speed: None,
                brightness: None,
                chosen: (0..PICTURES).map(chosen).collect(),
            })
        })?;
        let machine = room.machine();
        let toolbox = Toolbox {
            packs: machine.packs,
            curl: machine.curl,
            tar: machine.tar,
            watch: watch(&shelf, &|_| {}),
            used: RefCell::default(),
        };
        let mut colmap = Colmap {
            stages: &stages,
            watch: watch(&work, &|_| {}),
            program: toolbox.get(&toolbox.packs.colmap)?,
            libraries: Vec::new(),
        };
        find(&mut colmap, &toolbox, &pictures, simple_only)
    }

    fn methods(path: &Path3d) -> Vec<&str> {
        path.tried.iter().map(|tried| tried.method).collect()
    }

    /// A path that places nearly everything and is wrong.
    fn tilted() -> Walk {
        let mut walk = Walk::new(PICTURES);
        walk.tilt(14, 0.6);
        walk
    }

    /// A path that is right as far as it goes.
    fn part(count: usize) -> Walk {
        let mut walk = Walk::new(PICTURES);
        walk.frames.truncate(count);
        walk
    }

    #[test]
    fn a_calm_recording_needs_only_the_simple_method() {
        let room = Room::new("calm");
        let path = search(&room, false).unwrap();
        assert_eq!((methods(&path), path.best), (vec!["simple"], 0));
        assert_eq!(path.model, "simple-path/sparse/0");
        let calls = room.calls();
        assert!(calls.contains("SIFT_BRUTEFORCE") && !calls.contains("ALIKED"));
        assert!(!calls.contains("nvidia"), "{calls}");
        for call in calls.lines().filter(|call| call.starts_with("colmap")) {
            assert!(call.contains("--default_random_seed 1"), "{call}");
        }
    }

    #[test]
    fn a_shaky_recording_gets_the_learned_methods() {
        let room = Room::new("shaky");
        room.finds("simple", &tilted());
        let path = search(&room, false).unwrap();
        let two = vec!["simple", "learned, start 1"];
        assert_eq!((methods(&path), path.best), (two, 1));
        assert_eq!(path.model, "learned-1-path/sparse/0");
        let calls = room.calls();
        // The lens comes from the simple method.
        assert!(
            calls.contains("--ImageReader.camera_params 450.000000,"),
            "{calls}"
        );
        assert!(!calls.contains("loop_detection_period 1"), "{calls}");
        assert!(calls.contains("nvidia-cublas-12.9.2.10.part"), "{calls}");
    }

    #[test]
    fn the_learned_method_gets_more_starts() {
        let room = Room::new("starts");
        room.finds_nothing("simple");
        room.finds("learned-1", &tilted());
        let path = search(&room, false).unwrap();
        let all = vec!["simple", "learned, start 1", "learned, start 2"];
        assert_eq!((methods(&path), path.best), (all, 2));
        let calls = room.calls();
        assert!(!calls.contains("camera_params"));
        assert!(calls.contains("--default_random_seed 2"), "{calls}");
    }

    #[test]
    fn the_strict_method_comes_last_with_more_links() {
        let room = Room::new("strict");
        room.finds_nothing("simple");
        for start in ["learned-1", "learned-2", "learned-3"] {
            room.finds(start, &tilted());
        }
        let path = search(&room, false).unwrap();
        assert_eq!((path.tried.len(), path.best), (5, 4));
        assert_eq!(path.model, "strict-path/sparse/0");
        let calls = room.calls();
        let more = "sequential_matcher --database_path dense-points.part/database.db";
        assert!(calls.contains(more), "{calls}");
        assert!(calls.contains("loop_detection_period 1\n"), "{calls}");
        assert!(calls.contains("--Mapper.min_num_matches 80 "), "{calls}");
    }

    #[test]
    fn the_best_honest_path_is_used_with_its_doubts() {
        let room = Room::new("best");
        room.finds("simple", &part(20));
        for method in ["learned-1", "learned-3", "strict"] {
            room.finds(method, &tilted());
        }
        room.finds("learned-2", &part(21));
        let path = search(&room, false).unwrap();
        // The tilted ones have more pictures but are wrong.
        assert_eq!((path.tried.len(), path.best), (5, 2));
        assert!(path.tried[2].doubts[0].contains("3 of 24"));
        // Of equally good ones, the first.
        room.finds("learned-2", &part(20));
        fs::remove_dir_all(room.0.path("work")).unwrap();
        assert_eq!(search(&room, false).unwrap().best, 0);
    }

    #[test]
    fn a_path_without_doubts_wins_over_one_with_more_pictures() {
        let room = Room::new("doubts");
        // Every picture, but one of them in the wrong place.
        let mut walk = Walk::new(PICTURES);
        walk.frames[8].position[1] += 3.0;
        room.finds("simple", &walk);
        room.finds("learned-1", &part(22));
        let path = search(&room, false).unwrap();
        assert!(!path.tried[0].check.wrong() && !path.tried[0].doubts.is_empty());
        assert_eq!((path.tried.len(), path.best), (2, 1));
    }

    #[test]
    fn a_wrong_path_is_never_used() {
        let room = Room::new("wrong path");
        room.finds("simple", &tilted());
        let error = search(&room, true).unwrap_err();
        assert!(matches!(error, Problem::WrongPath(_)), "{error}");
        assert!(error.to_string().contains("lean sideways"), "{error}");
        assert!(!room.calls().contains("ALIKED"));
    }

    #[test]
    fn too_few_placed_pictures_are_explained() {
        let room = Room::new("few");
        room.finds("simple", &part(10));
        let error = search(&room, true).unwrap_err().to_string();
        assert!(error.starts_with("Only 10 of 24 pictures"), "{error}");
        assert!(error.contains("Walk slowly"), "{error}");
        for method in ["learned-1", "strict"] {
            room.finds(method, &part(3));
        }
        fs::remove_dir_all(room.0.path("work")).unwrap();
        let error = search(&room, false).unwrap_err().to_string();
        assert!(error.starts_with("Only 10 of 24 pictures"), "{error}");
        assert!(!room.0.path("work/learned-2-path").exists());
        let pictures = Pictures {
            width: 1,
            height: 1,
            seen: 30,
            other_shape: 0,
            speed: None,
            brightness: None,
            chosen: Vec::new(),
        };
        assert!(choose(Vec::new(), &pictures).is_err());
    }

    #[test]
    fn finding_nothing_is_no_crash_but_a_crash_is_reported() {
        let room = Room::new("nothing found");
        let nothing = "on feature_extractor\ncopy database.db {--database_path}\n\
                       on mapper\nsay failed to create sparse model\nexit ";
        room.plan("colmap", &format!("{nothing}1"));
        let error = search(&room, true).unwrap_err().to_string();
        assert!(error.starts_with("Only 0 of 24"), "{error}");
        fs::remove_dir_all(room.0.path("work")).unwrap();
        room.plan("colmap", &format!("{nothing}5"));
        let error = search(&room, true).unwrap_err().to_string();
        assert!(error.contains("COLMAP stopped with an error"), "{error}");
        // An error after it wrote something.
        room.plan(
            "colmap",
            "on feature_extractor\ncopy database.db {--database_path}\n\
             on simple-path.part/sparse\ncopy simple {--output_path}\nexit 1",
        );
        let error = search(&room, true).unwrap_err();
        assert!(matches!(error, Problem::ToolFailed { .. }), "{error}");
    }
}
