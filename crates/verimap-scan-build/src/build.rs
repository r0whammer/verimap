//! One build from start to end: its folder, its limits, its steps and what it
//! leaves behind.

use std::cell::RefCell;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::cameras::{self, Colmap, Path3d};
use crate::files;
use crate::path::reasons;
use crate::pictures::{self, Pictures, Source};
use crate::problem::{Problem, at};
use crate::report::{Earlier, Recording, Report, Settings};
use crate::run::{Limits, Watch};
use crate::scan::{Cameras, flatten, train};
use crate::stage::{Done, Stages};
use crate::tools::{Packs, Toolbox, pinned};

/// Free space that always stays on the drive.
const LEAST_FREE: u64 = 5_000_000_000;
/// The tools need less than half of this.
const MOST_TOOL_BYTES: u64 = 12_000_000_000;
const REPORT_LIMIT: u64 = 16 << 20;

/// What the user asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The video or the folder of pictures.
    pub source: PathBuf,
    /// Where to put the build. Named after the recording if not given.
    pub out: Option<PathBuf>,
    /// Where the tools are kept.
    pub tools: PathBuf,
    /// Choices about the result.
    pub settings: Settings,
    /// When to give up.
    pub minutes: u64,
    /// Most space for this build.
    pub gigabytes: u64,
    /// Keep the files of the steps.
    pub keep_work: bool,
}

/// What the build needs from the PC. Tests put stand-ins here.
pub struct Machine {
    /// Makes sure that no tool outlives this program.
    pub hold_children: fn() -> io::Result<()>,
    /// See [`Watch::free_space`].
    pub free_space: fn(&Path) -> io::Result<u64>,
    /// See [`Toolbox::curl`].
    pub curl: PathBuf,
    /// See [`Toolbox::tar`].
    pub tar: PathBuf,
    /// The downloads.
    pub packs: Packs,
    /// See [`Watch::tick`].
    pub tick: Duration,
}

impl Machine {
    /// This PC. Uses the programs that are part of Windows by their full path.
    pub fn here() -> Machine {
        let windows = std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into());
        let system = Path::new(&windows).join("System32");
        Machine {
            hold_children: verimap_windows::end_children_with_this_process,
            free_space: verimap_windows::free_space,
            curl: system.join("curl.exe"),
            tar: system.join("tar.exe"),
            packs: pinned(),
            tick: Duration::from_millis(50),
        }
    }
}

/// The folder that holds the finished steps until the build is complete.
fn work_folder(out: &Path) -> PathBuf {
    out.join("work")
}

/// Builds the scan and returns its folder.
pub fn build(options: &Options, machine: &Machine, say: &dyn Fn(&str)) -> Result<PathBuf, Problem> {
    let deadline = Instant::now() + Duration::from_secs(options.minutes * 60);
    (machine.hold_children)().map_err(|error| match error.kind() {
        io::ErrorKind::Unsupported => {
            Problem::Input("The tools for building a scan run only on Windows.".into())
        }
        _ => at(Path::new("a Windows job object"))(error),
    })?;
    let source = std::path::absolute(&options.source).map_err(at(&options.source))?;
    say("Reading the recording.");
    let opened = Source::open(&source)?;
    let (sha256, bytes) = opened.hash()?;
    let tools = hash_of_tools(&machine.packs);
    let settings = serde_json::to_string(&options.settings).unwrap_or_default();
    let version = env!("CARGO_PKG_VERSION");
    let made_from = files::hash_texts([version, &sha256, &tools, &settings]);

    let usual = usual_folder(&source, &made_from);
    let out = options.out.as_ref().unwrap_or(&usual);
    let out = std::path::absolute(out).map_err(at(out))?;
    if already_built(&out, &made_from)? {
        say("This scan was built before, and its files are unchanged.");
        return Ok(out);
    }
    let work = work_folder(&out);
    let lock = lock(&out, &work)?;

    let limits = Limits {
        deadline,
        minutes: options.minutes,
        most_bytes: options.gigabytes * 1_000_000_000,
        least_free: LEAST_FREE,
    };
    let watch = Watch {
        say,
        folder: &work,
        limits,
        free_space: machine.free_space,
        tick: machine.tick,
        check: Duration::from_secs(2),
        news: Duration::from_secs(30),
    };
    let shelf = std::path::absolute(&options.tools).map_err(at(&options.tools))?;
    fs::create_dir_all(&shelf).map_err(at(&shelf))?;
    let toolbox = Toolbox {
        packs: machine.packs.clone(),
        curl: machine.curl.clone(),
        tar: machine.tar.clone(),
        watch: Watch {
            folder: &shelf,
            limits: Limits {
                most_bytes: MOST_TOOL_BYTES,
                ..limits
            },
            ..watch
        },
        used: RefCell::default(),
    };
    let stages = Stages::new(&work, say, &tools);
    let made = steps(&opened, &sha256, options, &toolbox, &stages, watch)?;
    let recording = recording(opened.kind(), sha256, bytes, &made.pictures.result);
    finish(
        &out, made_from, recording, options, &toolbox, &stages, &made,
    )?;
    tell(&made, say);
    if !options.keep_work {
        drop(lock);
        files::remove(&work)?;
    }
    Ok(out)
}

/// Where a build goes if the user does not say. Other settings give another
/// folder.
fn usual_folder(source: &Path, made_from: &str) -> PathBuf {
    let name = source.file_stem().unwrap_or_default().to_string_lossy();
    let short: String = made_from.chars().take(8).collect();
    Path::new(".cache/scans").join(format!("{name}-{short}"))
}

/// Everything the steps found out.
struct Made {
    pictures: Done<Pictures>,
    path: Path3d,
    flat: Done<Cameras>,
    scan: Done<u64>,
}

fn steps(
    source: &Source,
    sha256: &str,
    options: &Options,
    toolbox: &Toolbox<'_>,
    stages: &Stages<'_>,
    watch: Watch<'_>,
) -> Result<Made, Problem> {
    let say = watch.say;
    let packs = &toolbox.packs;
    // The tools that every build needs come first, so that a missing one does
    // not stop a build that has run for an hour.
    say("Checking the tools.");
    let program = toolbox.get(&packs.colmap)?;
    toolbox.get(&packs.simple_places)?;
    let spirula = toolbox.get(&packs.spirula)?;

    say("1 of 4: choosing sharp pictures.");
    let pictures = match source {
        Source::Video(video) => {
            let ffmpeg = toolbox.get(&packs.ffmpeg)?;
            stages.run("pictures", &[sha256], |place| {
                pictures::from_video(&watch, &ffmpeg, video, place)
            })?
        }
        Source::Pictures(files) => stages.run("pictures", &[sha256], |place| {
            pictures::from_folder(files, place)
        })?,
    };
    say(&format!(
        "      Uses {} of {} pictures.",
        pictures.result.chosen.len(),
        pictures.result.seen
    ));

    say("2 of 4: finding where each picture was taken. This can take a while.");
    let mut colmap = Colmap {
        stages,
        watch,
        program,
        libraries: Vec::new(),
    };
    let simple_only = options.settings.simple_only;
    let path = cameras::find(&mut colmap, toolbox, &pictures, simple_only)?;

    say("3 of 4: removing the lens distortion.");
    let flat = flatten(&colmap, &pictures, &path)?;

    say("4 of 4: building the scan. This takes the longest.");
    let Settings { steps, splats, .. } = options.settings;
    let scan = train(stages, &watch, &spirula, &flat, steps, splats)?;
    Ok(Made {
        pictures,
        path,
        flat,
        scan,
    })
}

/// Stands for the version of every tool.
fn hash_of_tools(packs: &Packs) -> String {
    let fixed = [
        &packs.ffmpeg,
        &packs.colmap,
        &packs.spirula,
        &packs.simple_places,
        &packs.learned_places,
        &packs.learned_points,
        &packs.learned_matcher,
    ];
    let all = fixed.into_iter().chain(&packs.nvidia);
    files::hash_texts(all.map(|pack| pack.sha256))
}

/// True if `out` holds exactly this build. Fails if it holds anything that is
/// not from an unfinished build, so that nothing is ever overwritten.
fn already_built(out: &Path, made_from: &str) -> Result<bool, Problem> {
    let report = files::read_small(&out.join("report.json"), REPORT_LIMIT);
    let earlier = report
        .ok()
        .and_then(|text| serde_json::from_slice::<Earlier>(&text).ok());
    if let Some(earlier) = earlier {
        let same = |file: &files::Listed| {
            files::hash(&out.join(&file.path)).is_ok_and(|hash| hash == file.sha256)
        };
        if earlier.made_from == made_from && earlier.files.iter().all(same) {
            return Ok(true);
        }
    } else if work_folder(out).join("lock").exists() || files::size(out) == 0 {
        return Ok(false);
    }
    Err(Problem::Input(format!(
        "{} already holds something else: other files, or a scan from another recording, other \
         settings or another version. Nothing was changed. Choose another --out folder.",
        out.display()
    )))
}

/// Holds a build folder until it goes away.
struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the file is not enough on Linux while a tool that is just
        // starting still has a copy of it. If this fails, closing does it.
        let _ = self.0.unlock();
    }
}

/// Makes the work folder and holds it until the result is dropped.
fn lock(out: &Path, work: &Path) -> Result<Lock, Problem> {
    fs::create_dir_all(work).map_err(at(work))?;
    let path = work.join("lock");
    let file = File::create(&path).map_err(at(&path))?;
    let busy = |_| Problem::Busy(out.into());
    file.try_lock().map_err(busy)?;
    Ok(Lock(file))
}

fn recording(kind: &'static str, sha256: String, bytes: u64, pictures: &Pictures) -> Recording {
    Recording {
        kind,
        sha256,
        bytes,
        width: pictures.width,
        height: pictures.height,
        frames: pictures.seen,
        chosen: pictures.chosen.len(),
        other_shape: pictures.other_shape,
        speed: pictures.speed,
        brightness: pictures.brightness,
    }
}

/// Puts the results into the build folder. The report comes last: a folder
/// with a report is complete.
fn finish(
    out: &Path,
    made_from: String,
    recording: Recording,
    options: &Options,
    toolbox: &Toolbox<'_>,
    stages: &Stages<'_>,
    made: &Made,
) -> Result<(), Problem> {
    let scan = out.join("scan.ply");
    files::copy(&made.scan.folder.join("scan.ply"), &scan)?;
    let path = out.join("cameras.json");
    let text = serde_json::to_vec_pretty(&made.flat.result);
    files::write(&path, &text.map_err(|error| at(&path)(error.into()))?)?;

    let used = made.path.tried.get(made.path.best);
    let doubts = used.map(|tried| tried.doubts.clone()).unwrap_or_default();
    let steps = stages.done.borrow().clone();
    let mut listed = Vec::new();
    for name in ["cameras.json", "scan.ply"] {
        let file = out.join(name);
        listed.push(files::Listed {
            path: name.into(),
            bytes: fs::metadata(&file).map_err(at(&file))?.len(),
            sha256: files::hash(&file)?,
        });
    }
    let report = Report {
        made_by: format!("verimap-scan-build {}", env!("CARGO_PKG_VERSION")),
        made_from,
        trustworthy: doubts.is_empty(),
        doubts,
        scale: "unknown",
        splats: made.scan.result,
        cameras: made.flat.result.frames.len(),
        recording,
        settings: options.settings,
        tools: toolbox.used.borrow().clone(),
        method: used.map_or("", |tried| tried.method),
        tried: made.path.tried.clone(),
        seconds: steps.iter().map(|step| step.seconds).sum(),
        steps,
        files: listed,
    };
    let path = out.join("report.json");
    let text = serde_json::to_vec_pretty(&report);
    files::write(&path, &text.map_err(|error| at(&path)(error.into()))?)
}

fn tell(made: &Made, say: &dyn Fn(&str)) {
    say(&format!(
        "\nThe scan is saved: {} splats, {} camera positions. Its true size is unknown.",
        made.scan.result,
        made.flat.result.frames.len()
    ));
    let used = made.path.tried.get(made.path.best);
    if let Some(tried) = used.filter(|tried| !tried.doubts.is_empty()) {
        say(&format!(
            "\nDO NOT TRUST THIS SCAN. Parts of it may be tilted, missing or in the wrong \
             place:\n{}\n{}",
            tried.doubts.join("\n"),
            reasons(&made.pictures.result, &tried.check)
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Lens;
    use crate::model::tests::{LENS, write_model};
    use crate::path::tests::Walk;
    use crate::scan::tests::ply;
    use crate::support::{PICTURES, Room};
    use serde_json::Value;

    fn options(room: &Room) -> Options {
        Options {
            source: room.recording(),
            out: Some(room.0.path("mein scan")),
            tools: room.0.path("shelf"),
            settings: Settings {
                steps: 1000,
                splats: 2000,
                simple_only: false,
            },
            minutes: 5,
            gigabytes: 1,
            keep_work: false,
        }
    }

    /// Builds and returns what the user was told.
    fn run(room: &Room, options: &Options) -> Result<String, Problem> {
        let said = RefCell::new(String::new());
        let say = |text: &str| *said.borrow_mut() += &format!("{text}\n");
        build(options, &room.machine(), &say)?;
        Ok(said.into_inner())
    }

    fn report(options: &Options) -> Value {
        let path = options.out.as_ref().unwrap().join("report.json");
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn starts(room: &Room, tool: &str) -> usize {
        let calls = room.calls();
        calls.lines().filter(|call| call.starts_with(tool)).count()
    }

    #[test]
    fn a_folder_of_pictures_becomes_a_scan_with_one_call() {
        let room = Room::new("build");
        let options = options(&room);
        let said = run(&room, &options).unwrap();
        assert!(said.contains("1500 splats, 24 camera positions"), "{said}");
        assert!(!said.contains("DO NOT TRUST"), "{said}");

        let out = options.out.as_ref().unwrap();
        let files: Vec<_> = files::list(out).unwrap();
        let names: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(names, ["cameras.json", "report.json", "scan.ply"]);
        assert!(!work_folder(out).exists());
        let report = report(&options);
        assert_eq!(report["trustworthy"], true);
        assert_eq!(report["scale"], "unknown");
        assert_eq!(report["method"], "simple");
        assert_eq!(report["recording"]["chosen"], PICTURES);
        assert_eq!(report["tools"].as_array().unwrap().len(), 3);
        assert_eq!(report["steps"].as_array().unwrap().len(), 5);
        assert_eq!(report["files"][1]["sha256"], files[2].sha256.as_str());
        // The report must not name the recording.
        assert!(!report.to_string().contains("küche"), "{report}");

        let cameras: Value =
            serde_json::from_slice(&fs::read(out.join("cameras.json")).unwrap()).unwrap();
        let walk = Walk::new(PICTURES);
        let first = &cameras["frames"][0];
        assert_eq!(first["picture"], 1);
        let x = first["position"][0].as_f64().unwrap();
        assert!((x - walk.frames[0].position[0]).abs() < 1e-9);
        assert_eq!(first["rotation"][3], walk.frames[0].quaternion[0]);
        assert_eq!(first["rotation"][1], -walk.frames[0].quaternion[2]);

        // A second time there is nothing to do.
        let before = room.calls();
        assert!(run(&room, &options).unwrap().contains("built before"));
        assert_eq!(room.calls(), before);
    }

    #[test]
    fn an_interrupted_build_continues_from_the_last_finished_step() {
        let room = Room::new("continue");
        let mut options = options(&room);
        room.plan("spirula", "say error: device lost\nexit 3");
        let error = run(&room, &options).unwrap_err().to_string();
        assert!(error.contains("device lost"), "{error}");
        let out = options.out.clone().unwrap();
        assert!(!out.join("report.json").exists());
        let colmap = starts(&room, "colmap");
        assert_eq!(colmap, 5);

        room.plan("spirula", "copy run.ply {--output-dir-prefix}/run/run.ply");
        options.keep_work = true;
        let said = run(&room, &options).unwrap();
        assert_eq!(said.matches("Already done").count(), 4, "{said}");
        assert_eq!(starts(&room, "colmap"), colmap);
        assert!(work_folder(&out).join("scan/scan.ply").exists());
        let report = report(&options);
        assert_eq!(report["steps"][0]["reused"], true);
        assert_eq!(report["steps"][4]["reused"], false);
    }

    #[test]
    fn steps_of_another_recording_or_setting_are_not_reused() {
        let room = Room::new("others");
        let mut options = options(&room);
        room.plan("spirula", "exit 3");
        assert!(run(&room, &options).is_err());
        options.settings.steps = 2000;
        assert!(run(&room, &options).is_err());
        assert_eq!((starts(&room, "colmap"), starts(&room, "spirula")), (5, 2));
        room.0.write(
            "küche 1/bild 9.jpg",
            b"\xff\xd8\xff\xc2\0\x11\x08\x02\x80\x01\x68\x03!",
        );
        room.plan("spirula", "copy run.ply {--output-dir-prefix}/run/run.ply");
        run(&room, &options).unwrap();
        assert_eq!(starts(&room, "colmap"), 10);
    }

    #[test]
    fn a_folder_with_anything_else_is_left_alone() {
        let room = Room::new("foreign");
        let mut options = options(&room);
        let notes = room.0.write("mein scan/notes.txt", "mine");
        let error = run(&room, &options).unwrap_err().to_string();
        assert!(error.contains("already holds something else"), "{error}");
        assert_eq!(files::size(&room.0.path("mein scan")), 4);
        fs::remove_file(notes).unwrap();
        run(&room, &options).unwrap();
        // The scan with other settings, and a scan that was changed.
        options.settings.steps = 2000;
        assert!(run(&room, &options).is_err());
        options.settings.steps = 1000;
        room.0.write("mein scan/scan.ply", "changed");
        assert!(run(&room, &options).is_err());
        assert_eq!(
            fs::read(room.0.path("mein scan/scan.ply")).unwrap(),
            b"changed"
        );
    }

    #[test]
    fn two_builds_never_share_a_folder() {
        let room = Room::new("busy");
        let options = options(&room);
        let out = options.out.clone().unwrap();
        let held = lock(&out, &work_folder(&out)).unwrap();
        let error = run(&room, &options).unwrap_err();
        assert!(matches!(error, Problem::Busy(_)), "{error}");
        drop(held);
        run(&room, &options).unwrap();
        // A file where the folder should be.
        assert!(lock(&room.0.path("server/run.ply"), Path::new("x\0")).is_err());
    }

    #[test]
    fn a_doubtful_scan_says_so_loudly() {
        let room = Room::new("doubt");
        let mut walk = Walk::new(PICTURES);
        walk.frames.truncate(20);
        room.finds("simple", &walk);
        let mut options = options(&room);
        options.settings.simple_only = true;
        let said = run(&room, &options).unwrap();
        assert!(said.contains("DO NOT TRUST THIS SCAN"), "{said}");
        assert!(
            said.contains("4 of 24 pictures could not be placed"),
            "{said}"
        );
        let report = report(&options);
        assert_eq!(report["trustworthy"], false);
        assert!(report["doubts"][0].as_str().unwrap().contains("4 of 24"));
    }

    #[test]
    fn failures_are_explained() {
        let room = Room::new("failures");
        let good = options(&room);
        let fails =
            |machine: Machine, options: &Options| build(options, &machine, &|_| {}).unwrap_err();
        // A full disk.
        let mut machine = room.machine();
        machine.free_space = |_| Ok(1_000_000_000);
        let error = fails(machine, &good);
        assert!(matches!(error, Problem::DiskFull(_)), "{error}");
        // No time.
        let hurry = Options {
            minutes: 0,
            ..good.clone()
        };
        let error = fails(room.machine(), &hurry);
        assert!(matches!(error, Problem::TookTooLong(0)), "{error}");
        // A tool with the wrong hash, and one that is not to be had.
        let mut machine = room.machine();
        machine.packs.spirula.sha256 = "0";
        let error = fails(machine, &good);
        assert!(matches!(error, Problem::WrongHash { .. }), "{error}");
        let mut machine = room.machine();
        machine.curl = room.0.path("no curl");
        files::remove(&room.0.path("shelf")).unwrap();
        let error = fails(machine, &good);
        assert!(matches!(error, Problem::MissingTool { .. }), "{error}");
        // Not a video.
        room.plan("ffmpeg", "say moov atom not found\nexit 183");
        let text = room.0.write("text.mp4", "This is not a video.");
        let video = Options {
            source: text,
            ..good.clone()
        };
        let error = fails(room.machine(), &video);
        assert!(matches!(error, Problem::UnreadableVideo(_)), "{error}");
        // Nothing there.
        let nothing = Options {
            source: room.0.path("nothing"),
            ..good.clone()
        };
        let error = fails(room.machine(), &nothing);
        assert!(matches!(error, Problem::File { .. }), "{error}");
        // Another system, and one that refuses.
        let mut machine = room.machine();
        machine.hold_children = || Err(io::ErrorKind::Unsupported.into());
        assert!(
            fails(machine, &good)
                .to_string()
                .contains("only on Windows")
        );
        let mut machine = room.machine();
        machine.hold_children = || Err(io::ErrorKind::PermissionDenied.into());
        assert!(fails(machine, &good).to_string().contains("job object"));
        assert!(!room.0.path("mein scan/report.json").exists());
    }

    #[test]
    fn wrong_results_of_the_last_steps_are_refused() {
        let room = Room::new("last");
        let options = options(&room);
        let refused = |words: &str| {
            let error = run(&room, &options).unwrap_err().to_string();
            assert!(error.contains(words), "{error}");
        };
        let flat = room.0.path("server/flat/sparse");
        let walk = Walk::new(PICTURES);
        write_model(&flat, &walk.frames, &LENS);
        refused("still distorted");
        let straight = Lens {
            bend: [0.0; 4],
            ..LENS
        };
        write_model(&flat, &walk.frames[..5], &straight);
        refused("only 5 pictures are left");
        let mut other = walk.frames.clone();
        other[3].name = "other.jpg".into();
        write_model(&flat, &other, &straight);
        refused("a picture is unknown");
        write_model(&flat, &walk.frames, &straight);
        // More splats than allowed.
        room.0.write("server/run.ply", ply(2001));
        refused("2001 splats");
    }

    #[test]
    fn the_usual_folder_names_the_recording_and_everything_else() {
        let folder = usual_folder(Path::new("/videos/küche 1.mp4"), "0123456789");
        assert_eq!(folder, Path::new(".cache/scans/küche 1-01234567"));
        assert!(Machine::here().curl.ends_with("System32/curl.exe"));
    }
}
