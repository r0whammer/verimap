//! The first step: sharp, well-spaced pictures from a video or a folder.

use std::cmp::Ordering;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{BufReader, PipeReader, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::files;
use crate::picture::{Gray, LONGEST, read_pgm, size_of};
use crate::problem::{Problem, at};
use crate::run::{Call, Watch};
use crate::stage::Place;

/// Limits on what is accepted.
const MOST_VIDEO_BYTES: u64 = 20_000_000_000;
const MOST_SECONDS: f64 = 30.0 * 60.0;
const MOST_FOLDER_FILES: usize = 5000;
const MOST_PICTURE_BYTES: u64 = 100_000_000;
/// Fewest pictures worth trying, and most that are used. More take much
/// longer without showing more of a room.
pub const FEWEST: usize = 20;
const MOST: usize = 900;
/// Seconds between two pictures of a video, unless there would be too many.
const EVERY: f64 = 0.25;
/// While the phone hardly moves (less than this share of the picture's width),
/// one picture every few seconds is enough.
const STILL: f64 = 0.01;
const STILL_EVERY: f64 = 2.0;

/// What to build from.
#[derive(Debug)]
pub enum Source {
    /// One video file.
    Video(PathBuf),
    /// Pictures in the order they were taken.
    Pictures(Vec<PathBuf>),
}

/// The pictures that the other steps use.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pictures {
    /// Size of all of them.
    pub width: usize,
    /// Size of all of them.
    pub height: usize,
    /// Pictures looked at.
    pub seen: usize,
    /// Pictures left out because they have another shape, as after turning
    /// the phone.
    pub other_shape: usize,
    /// How fast the picture usually moved, in picture widths per second.
    pub speed: Option<f64>,
    /// Mean brightness from 0 to 1, if it was measured.
    pub brightness: Option<f64>,
    /// The chosen ones. The file of number `n` (from 1) is [`file_name`].
    pub chosen: Vec<Chosen>,
}

/// One chosen picture.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chosen {
    /// Its name in the folder `images`.
    pub file: String,
    /// Seconds from the start of the video.
    pub time_s: Option<f64>,
}

fn file_name(number: usize, end: &str) -> String {
    format!("{number:06}.{end}")
}

impl Source {
    /// Looks at what the user named, without decoding anything.
    pub fn open(path: &Path) -> Result<Source, Problem> {
        let data = fs::metadata(path).map_err(at(path))?;
        if !data.is_dir() {
            if data.len() > MOST_VIDEO_BYTES {
                return Err(Problem::Input("The video is larger than 20 GB.".into()));
            }
            return Ok(Source::Video(path.into()));
        }
        let mut found = Vec::new();
        for entry in fs::read_dir(path).map_err(at(path))? {
            let entry = entry.map_err(at(path))?.path();
            if extension(&entry).is_some() {
                found.push(entry);
            }
        }
        if found.len() > MOST_FOLDER_FILES {
            return Err(Problem::Input(format!(
                "The folder holds more than {MOST_FOLDER_FILES} pictures."
            )));
        }
        if found.len() < FEWEST {
            return Err(Problem::Input(format!(
                "The folder holds {} JPEG or PNG pictures, and at least {FEWEST} are needed. \
                 Pictures in folders inside it do not count.",
                found.len()
            )));
        }
        found.sort_by(|a, b| in_order(&a.to_string_lossy(), &b.to_string_lossy()));
        Ok(Source::Pictures(found))
    }

    /// "video" or "pictures".
    pub fn kind(&self) -> &'static str {
        match self {
            Source::Video(_) => "video",
            Source::Pictures(_) => "pictures",
        }
    }

    /// Hash and size of all of its content. File names do not count, but the
    /// order they give does.
    pub fn hash(&self) -> Result<(String, u64), Problem> {
        let files = match self {
            Source::Video(file) => std::slice::from_ref(file),
            Source::Pictures(files) => files,
        };
        let (mut hashes, mut bytes) = (Vec::new(), 0);
        for file in files {
            bytes += fs::metadata(file).map_err(at(file))?.len();
            hashes.push(files::hash(file)?);
        }
        Ok(match (self, hashes.pop()) {
            (Source::Video(_), Some(hash)) => (hash, bytes),
            (_, last) => (files::hash_texts(hashes.into_iter().chain(last)), bytes),
        })
    }
}

/// "jpg" or "png" for a file that ends like one.
fn extension(path: &Path) -> Option<&'static str> {
    let end = path.extension()?.to_str()?.to_ascii_lowercase();
    match end.as_str() {
        "jpg" | "jpeg" => Some("jpg"),
        "png" => Some("png"),
        _ => None,
    }
}

/// Orders names as people do: "2.jpg" comes before "10.jpg".
fn in_order(a: &str, b: &str) -> Ordering {
    let parts = |name: &str| {
        let mut parts: Vec<(String, bool)> = Vec::new();
        for letter in name.chars() {
            let digit = letter.is_ascii_digit();
            match parts.last_mut() {
                Some((part, same)) if *same == digit => part.push(letter),
                _ => parts.push((letter.into(), digit)),
            }
        }
        let key = |(part, digits): (String, bool)| {
            let value = part.trim_start_matches('0').to_string();
            // Numbers come first, the shorter one before the longer one.
            if digits {
                (0, value.len(), value)
            } else {
                (1, 0, part)
            }
        };
        parts.into_iter().map(key).collect::<Vec<_>>()
    };
    parts(a).cmp(&parts(b)).then_with(|| a.cmp(b))
}

/// Copies the pictures of a folder under simple names.
pub fn from_folder(files: &[PathBuf], place: &Place) -> Result<Pictures, Problem> {
    let images = place.folder.join("images");
    fs::create_dir(&images).map_err(at(&images))?;
    let mut chosen: Vec<Chosen> = Vec::new();
    let mut common = None;
    for file in files.iter().step_by(files.len().div_ceil(MOST)) {
        let mut head = Vec::new();
        let start = File::open(file).map_err(at(file))?;
        let start = start.take(1 << 20).read_to_end(&mut head);
        start.map_err(at(file))?;
        let size = size_of(&head).ok_or_else(|| {
            Problem::Input(format!("{} is not a readable picture.", file.display()))
        })?;
        if size != *common.get_or_insert(size) {
            return Err(Problem::Input(format!(
                "{} is {} x {} pixels and the first picture is not. All pictures must come \
                 from one camera at one size.",
                file.display(),
                size.0,
                size.1
            )));
        }
        let bytes = fs::metadata(file).map_err(at(file))?.len();
        if bytes > MOST_PICTURE_BYTES {
            let text = format!("{} is larger than 100 MB.", file.display());
            return Err(Problem::Input(text));
        }
        let name = file_name(chosen.len() + 1, extension(file).unwrap_or("jpg"));
        let copy = images.join(&name);
        fs::copy(file, &copy).map_err(at(&copy))?;
        chosen.push(Chosen {
            file: name,
            time_s: None,
        });
    }
    let (width, height) = common.unwrap_or_default();
    let side = |side: u32| usize::try_from(side).unwrap_or(usize::MAX);
    Ok(Pictures {
        width: side(width),
        height: side(height),
        seen: files.len(),
        other_shape: 0,
        speed: None,
        brightness: None,
        chosen,
    })
}

/// What is remembered of each frame of a video.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    time: f64,
    width: usize,
    height: usize,
    sharpness: f64,
    brightness: f64,
    /// Since the frame before, as a share of the width.
    moved: Option<f64>,
    /// Exactly the same picture as the frame before.
    repeated: bool,
}

/// Decodes a video twice: once to look at every frame, once to keep the
/// chosen ones.
pub fn from_video(
    watch: &Watch<'_>,
    ffmpeg: &Path,
    video: &Path,
    place: &Place,
) -> Result<Pictures, Problem> {
    let images = place.folder.join("images");
    fs::create_dir(&images).map_err(at(&images))?;
    let run = |log: &str, args: &[&str]| Call {
        tool: "ffmpeg",
        program: ffmpeg,
        args: ffmpeg_args(video, args),
        folder: watch.folder,
        log: place.folder.join(log),
        libraries: &[],
    };
    let limit = format!(
        "scale=w='if(gt(iw,ih),min(iw,{LONGEST}),-2)':h='if(gt(iw,ih),-2,min(ih,{LONGEST}))',\
         format=gray"
    );
    let times = place.arg("times.txt");
    let look = [
        "-vf",
        &limit,
        "-fps_mode",
        "passthrough",
        "-stats_enc_pre",
        &times,
        "-stats_enc_pre_fmt",
        "{ptsi} {tbi}",
        "-c:v",
        "pgm",
        "-f",
        "image2pipe",
        "pipe:1",
    ];
    let looked = watch.run_and_read(&run("look.log", &look), |output, _| look_at(output));
    let mut seen = looked.map_err(Problem::of_video)?;
    let times = files::read_small(&place.folder.join("times.txt"), 64 << 20)?;
    put_times(&mut seen, &String::from_utf8_lossy(&times))
        .ok_or_else(|| Problem::bad("ffmpeg", "it did not give the time of every frame"))?;

    let (width, height, picked) = choose(&seen);
    if picked.len() < FEWEST {
        return Err(Problem::Input(format!(
            "The video holds only {} different pictures at a useful distance, and at least \
             {FEWEST} are needed. Record for longer while walking slowly.",
            picked.len()
        )));
    }
    let filter = place.folder.join("choose.txt");
    let times: Vec<f64> = picked.iter().map(|frame| frame.time).collect();
    let text = format!(
        "select='{}',scale={width}:{height}:flags=area",
        any_of(&times)
    );
    files::write(&filter, text.as_bytes())?;
    let keep = [
        "-/filter:v",
        &place.arg("choose.txt"),
        "-fps_mode",
        "passthrough",
        "-qmin",
        "1",
        "-q:v",
        "1",
        "-f",
        "image2",
        &place.arg("images/%06d.jpg"),
    ];
    watch
        .run(&run("keep.log", &keep))
        .map_err(Problem::of_video)?;
    let kept = files::under(&images).map_err(at(&images))?.len();
    if kept != picked.len() {
        let detail = format!("it wrote {kept} pictures instead of {}", picked.len());
        return Err(Problem::bad("ffmpeg", detail));
    }
    let chosen = times.iter().enumerate().map(|(index, time)| Chosen {
        file: file_name(index + 1, "jpg"),
        time_s: Some(*time),
    });
    let brightness = seen.iter().map(|frame| frame.brightness).sum::<f64>();
    let same_shape = |frame: &&Seen| similar(frame, width, height);
    Ok(Pictures {
        width,
        height,
        seen: seen.len(),
        other_shape: seen.len() - seen.iter().filter(same_shape).count(),
        speed: speed(&seen),
        brightness: Some(brightness / seen.len() as f64),
        chosen: chosen.collect(),
    })
}

/// The arguments for ffmpeg. It may read this one file and nothing else, also
/// if the file is a playlist that names others. It turns pictures upright by
/// itself if the video says how the phone was held.
fn ffmpeg_args(video: &Path, rest: &[&str]) -> Vec<OsString> {
    let start = [
        "-hide_banner",
        "-nostdin",
        "-nostats",
        "-loglevel",
        "warning",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
    ];
    let mut args: Vec<OsString> = start.map(OsString::from).into();
    let mut file = OsString::from("file:");
    file.push(video);
    args.push(file);
    args.extend(["-map", "0:v:0"].map(OsString::from));
    args.extend(rest.iter().map(OsString::from));
    args
}

fn look_at(output: PipeReader) -> Result<Vec<Seen>, Problem> {
    let mut output = BufReader::with_capacity(1 << 20, output);
    let mut seen: Vec<Seen> = Vec::new();
    let mut last: Option<(Gray, Gray)> = None;
    while let Some(full) = read_pgm(&mut output).map_err(|e| Problem::bad("ffmpeg", e))? {
        let small = full.small();
        let before = last.as_ref();
        seen.push(Seen {
            time: 0.0,
            width: full.width,
            height: full.height,
            sharpness: full.sharpness(),
            brightness: full.brightness(),
            moved: before.and_then(|(_, before)| small.moved_since(before)),
            repeated: before.is_some_and(|(before, _)| *before == full),
        });
        last = Some((full, small));
    }
    Ok(seen)
}

/// Reads one "count 1/90000" per frame. None if that does not fit.
fn put_times(seen: &mut [Seen], times: &str) -> Option<()> {
    let mut lines = times.lines();
    let mut last = f64::NEG_INFINITY;
    for frame in seen {
        let (count, unit) = lines.next()?.split_once(' ')?;
        let (over, under) = unit.split_once('/')?;
        let number = |text: &str| text.trim().parse::<u32>().ok().filter(|&n| n > 0);
        let unit = f64::from(number(over)?) / f64::from(number(under)?);
        // The first frame may start a little before zero.
        let time = count.parse::<i64>().ok()? as f64 * unit;
        if !(-1.0..MOST_SECONDS).contains(&time) || time < last {
            return None;
        }
        (frame.time, last) = (time, time);
    }
    lines.next().is_none().then_some(())
}

/// Whether a frame has the shape of a picture of this size.
fn similar(frame: &Seen, width: usize, height: usize) -> bool {
    let (one, two) = (frame.width * height, width * frame.height);
    one.abs_diff(two) * 50 <= one
}

/// The most common picture size, and the sharpest frame of each quarter
/// second that has its shape.
fn choose(seen: &[Seen]) -> (usize, usize, Vec<&Seen>) {
    let mut sizes: Vec<_> = seen.iter().map(|f| (f.width, f.height)).collect();
    sizes.sort_unstable();
    let runs = sizes.chunk_by(|a, b| a == b);
    let common = runs.max_by_key(|run| run.len()).and_then(|run| run.first());
    let (width, height) = common.copied().unwrap_or((1, 1));

    let span = |frame: Option<&Seen>| frame.map_or(0.0, |frame| frame.time);
    let length = span(seen.last()) - span(seen.first());
    let every = EVERY.max(length / MOST as f64);
    let mut picked: Vec<&Seen> = Vec::new();
    let mut way = f64::INFINITY;
    for step in seen.chunk_by(|a, b| (a.time / every).floor() == (b.time / every).floor()) {
        way += step.iter().map(|f| f.moved.unwrap_or(STILL)).sum::<f64>();
        let usable = step
            .iter()
            .filter(|f| !f.repeated && similar(f, width, height));
        let Some(best) = usable.max_by(|a, b| a.sharpness.total_cmp(&b.sharpness)) else {
            continue;
        };
        let since = picked
            .last()
            .map_or(f64::INFINITY, |last| best.time - last.time);
        if way >= STILL || since >= STILL_EVERY {
            picked.push(best);
            way = 0.0;
        }
    }
    (width, height, picked)
}

/// The usual speed in picture widths per second: the mean of the middle half.
fn speed(seen: &[Seen]) -> Option<f64> {
    let mut speeds: Vec<f64> = seen
        .array_windows()
        .filter(|[one, two]| two.time > one.time)
        .filter_map(|[one, two]| Some(two.moved? / (two.time - one.time)))
        .collect();
    speeds.sort_by(f64::total_cmp);
    let quarter = speeds.len() / 4;
    let middle = speeds.get(quarter..speeds.len() - quarter)?;
    let sum: f64 = middle.iter().sum();
    (!middle.is_empty()).then(|| sum / middle.len() as f64)
}

/// An ffmpeg condition that is true at these times. Nested, because ffmpeg
/// refuses a sum with more than about a hundred parts.
fn any_of(times: &[f64]) -> String {
    match times {
        [] => "0".into(),
        [time] => format!("between(t,{:.4},{:.4})", time - 0.0006, time + 0.0006),
        _ => {
            let (one, two) = times.split_at(times.len() / 2);
            format!("({}+{})", any_of(one), any_of(two))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::{Done, Stages};
    use crate::support::{Temp, watch};

    fn frame(time: f64, sharpness: f64) -> Seen {
        Seen {
            time,
            width: 1080,
            height: 1920,
            sharpness,
            brightness: 0.5,
            moved: Some(0.05),
            repeated: false,
        }
    }

    fn times(picked: &[&Seen]) -> Vec<f64> {
        picked.iter().map(|frame| frame.time).collect()
    }

    #[test]
    fn the_sharpest_frame_of_each_quarter_second_is_taken() {
        let seen = [
            frame(0.0, 1.0),
            frame(0.1, 3.0),
            frame(0.2, 2.0),
            frame(0.3, 5.0),
            frame(0.4, 4.0),
            frame(1.0, 1.0),
        ];
        let (width, height, picked) = choose(&seen);
        assert_eq!((width, height), (1080, 1920));
        assert_eq!(times(&picked), [0.1, 0.3, 1.0]);
        assert_eq!(choose(&[]).2, Vec::<&Seen>::new());
    }

    #[test]
    fn repeated_still_and_turned_frames_are_left_out() {
        let mut seen: Vec<Seen> = (0..40).map(|n| frame(f64::from(n) / 4.0, 1.0)).collect();
        for frame in &mut seen[8..24] {
            frame.moved = Some(0.0001);
        }
        seen[2].repeated = true;
        (seen[30].width, seen[30].height) = (1920, 1080);
        // The same shape at a lower resolution is fine.
        (seen[31].width, seen[31].height) = (540, 960);
        // What cannot be followed counts as moving.
        seen[32].moved = None;
        let picked = times(&choose(&seen).2);
        let still: Vec<_> = picked.iter().filter(|t| (2.0..6.0).contains(*t)).collect();
        assert_eq!(still, [&3.75, &5.75]);
        assert!(!picked.contains(&0.5) && !picked.contains(&7.5));
        assert!(picked.contains(&7.75) && picked.contains(&8.0));
    }

    #[test]
    fn long_videos_get_fewer_pictures_per_second() {
        let seen: Vec<Seen> = (0..6000).map(|n| frame(f64::from(n) / 10.0, 1.0)).collect();
        let picked = choose(&seen).2.len();
        assert!((MOST - 5..=MOST + 1).contains(&picked), "{picked}");
    }

    #[test]
    fn speed_is_that_of_the_middle_half() {
        let mut seen: Vec<Seen> = (0..41).map(|n| frame(f64::from(n) / 10.0, 1.0)).collect();
        for frame in &mut seen[..8] {
            frame.moved = Some(0.9);
        }
        seen[20].moved = None;
        seen[21].time = seen[20].time;
        assert!((speed(&seen).unwrap() - 0.5).abs() < 1e-9);
        assert_eq!(speed(&[]), None);
        assert_eq!(speed(&seen[..1]), None);
    }

    #[test]
    fn times_must_fit_the_frames() {
        let mut seen = [frame(0.0, 1.0), frame(0.0, 1.0)];
        put_times(&mut seen, "-900 1/90000\n180000 1/90000\n").unwrap();
        assert_eq!((seen[0].time, seen[1].time), (-0.01, 2.0));
        for bad in [
            "0 1/10\n",
            "0 1/10\n1 1/10\n2 1/10\n",
            "5 1/10\n1 1/10\n",
            "0 1/10\nx 1/10\n",
            "0 1/10\n1 1/0\n",
            "0 1/10\n1 x/10\n",
            "0 1/10\n1 10\n",
            "0 1/10\n1\n",
            "0 1/10\n99999 1/10\n",
            "0 1/10\n9223372036854775807 1/10\n",
        ] {
            assert_eq!(put_times(&mut seen, bad), None, "{bad}");
        }
    }

    #[test]
    fn conditions_for_ffmpeg_stay_shallow() {
        assert_eq!(any_of(&[]), "0");
        assert_eq!(any_of(&[1.0]), "between(t,0.9994,1.0006)");
        let text = any_of(&vec![1.0; 900]);
        let mut open = 0_usize;
        let mut deepest = 0;
        for letter in text.chars() {
            open = match letter {
                '(' => open + 1,
                ')' => open - 1,
                _ => open,
            };
            deepest = deepest.max(open);
        }
        assert!(deepest < 15, "{deepest}");
        assert_eq!(text.matches("between").count(), 900);
    }

    #[test]
    fn names_are_ordered_as_people_do() {
        let mut names = ["b10", "b9", "a", "b", "b09", "b9a", "10", "9"];
        names.sort_by(|a, b| in_order(a, b));
        assert_eq!(names, ["9", "10", "a", "b", "b09", "b9", "b9a", "b10"]);
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\xd0\0\0\x05\0\x08\x02";

    fn copy_folder(temp: &Temp) -> Result<Done<Pictures>, Problem> {
        let Source::Pictures(files) = Source::open(&temp.path("in"))? else {
            panic!("not a folder");
        };
        fs::create_dir_all(temp.path("work")).unwrap();
        let folder = temp.path("work");
        Stages::new(&folder, &|_| {}, "").run("frames", &[], |place| from_folder(&files, place))
    }

    #[test]
    fn a_folder_of_pictures_is_copied_in_order() {
        let temp = Temp::new("folder");
        for n in 1..=25 {
            temp.write(&format!("in/bild {n}.PNG"), PNG);
        }
        temp.write("in/bild 3.PNG", [PNG, b"third"].concat());
        temp.write("in/notes.txt", "not a picture");
        let done = copy_folder(&temp).unwrap();
        let pictures = &done.result;
        assert_eq!((pictures.width, pictures.height), (720, 1280));
        assert_eq!((pictures.seen, pictures.chosen.len()), (25, 25));
        assert_eq!(pictures.chosen[2].file, "000003.png");
        assert!(
            fs::read(temp.path("work/frames/images/000003.png"))
                .unwrap()
                .ends_with(b"third")
        );

        let source = Source::open(&temp.path("in")).unwrap();
        assert_eq!(source.kind(), "pictures");
        let (hash, bytes) = source.hash().unwrap();
        assert_eq!(bytes, 25 * u64::try_from(PNG.len()).unwrap() + 5);
        fs::rename(temp.path("in/bild 3.PNG"), temp.path("in/bild 30.PNG")).unwrap();
        let moved = Source::open(&temp.path("in")).unwrap().hash().unwrap();
        assert_ne!(moved.0, hash);
        assert_eq!(moved.1, bytes);
    }

    #[test]
    fn unsuitable_folders_and_files_are_refused() {
        let temp = Temp::new("unsuitable");
        let refused = |words: &str| {
            let error = copy_folder(&temp).map(|_| ()).unwrap_err().to_string();
            assert!(error.contains(words), "{error}");
        };
        refused("in: ");
        for n in 0..19 {
            temp.write(&format!("in/{n}.png"), PNG);
        }
        refused("holds 19 JPEG or PNG");
        temp.write("in/19.jpg", b"\xff\xd8\xff\xc0\0\x11\x08\0\x05\0\x05");
        refused("19.jpg is 5 x 5 pixels");
        temp.write("in/19.jpg", "text");
        refused("19.jpg is not a readable picture");
        File::create(temp.path("in/19.jpg")).unwrap();
        temp.write("in/19.jpg", PNG);
        let large = File::options().write(true).open(temp.path("in/19.jpg"));
        large.unwrap().set_len(MOST_PICTURE_BYTES + 1).unwrap();
        refused("19.jpg is larger than 100 MB");
        for n in 20..=MOST_FOLDER_FILES {
            File::create(temp.path(&format!("in/{n}.jpeg"))).unwrap();
        }
        refused("more than 5000");
    }

    #[test]
    fn very_large_videos_are_refused_without_reading_them() {
        let temp = Temp::new("large");
        let file = temp.write("video.mp4", "x");
        assert!(matches!(Source::open(&file), Ok(Source::Video(_))));
        // Takes no space: the file has a hole.
        let sparse = File::options().write(true).open(&file).unwrap();
        if cfg!(not(windows)) {
            sparse.set_len(MOST_VIDEO_BYTES + 1).unwrap();
            let error = Source::open(&file).unwrap_err().to_string();
            assert!(error.contains("20 GB"), "{error}");
        }
    }

    /// A stand-in for ffmpeg that plays `count` frames of 32 x 48 pixels.
    fn player(temp: &Temp, count: usize) -> PathBuf {
        let mut stream = Vec::new();
        let mut times = String::new();
        for n in 0..count {
            stream.extend(b"P5\n32 48\n255\n");
            stream.extend((0..32 * 48).map(|i| u8::try_from((i * 7 + n) % 251).unwrap()));
            times += &format!("{} 1/8\n", n);
        }
        temp.write("stream", stream);
        temp.write("times", times);
        for n in 0..count.div_ceil(2) {
            temp.write(&format!("kept/{n}.jpg"), "jpeg");
        }
        let plan = "on pipe:1\nprint stream\ncopy times {-stats_enc_pre}\n\
                    on choose.txt\ncopy kept frames.part/images";
        temp.tool("ffmpeg", plan)
    }

    fn read_video(temp: &Temp, ffmpeg: &Path) -> Result<Done<Pictures>, Problem> {
        fs::create_dir_all(temp.path("work")).unwrap();
        let folder = temp.path("work");
        let watch = watch(&folder, &|_| {});
        let video = temp.path("mein video.mp4");
        let stages = Stages::new(&folder, &|_| {}, "");
        stages.run("frames", &[], |place| {
            from_video(&watch, ffmpeg, &video, place)
        })
    }

    #[test]
    fn a_video_becomes_numbered_pictures_with_their_times() {
        let temp = Temp::new("video");
        let ffmpeg = player(&temp, 60);
        let pictures = read_video(&temp, &ffmpeg).unwrap().result;
        assert_eq!((pictures.width, pictures.height), (32, 48));
        assert_eq!((pictures.seen, pictures.other_shape), (60, 0));
        assert_eq!(pictures.chosen.len(), 30);
        assert_eq!(pictures.chosen[29].file, "000030.jpg");
        assert_eq!(pictures.chosen[29].time_s.unwrap().floor(), 7.0);
        assert!((0.4..0.6).contains(&pictures.brightness.unwrap()));
        let calls = fs::read_to_string(temp.path("calls.txt")).unwrap();
        assert!(
            calls.contains("-protocol_whitelist file,pipe -i file:"),
            "{calls}"
        );
        assert!(calls.contains("mein video.mp4"), "{calls}");
    }

    #[test]
    fn unreadable_videos_are_explained() {
        let temp = Temp::new("unreadable");
        let broken = temp.tool("ffmpeg", "say moov atom not found\nexit 183");
        let error = read_video(&temp, &broken).map(|_| ()).unwrap_err();
        assert!(matches!(error, Problem::UnreadableVideo(_)), "{error}");
        assert!(error.to_string().contains("moov atom not found"));

        let few = player(&temp, 30);
        let error = read_video(&temp, &few).map(|_| ()).unwrap_err().to_string();
        assert!(error.contains("only 15 different pictures"), "{error}");

        let lossy = player(&temp, 60);
        fs::remove_file(temp.path("kept/3.jpg")).unwrap();
        let error = read_video(&temp, &lossy)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(error.contains("29 pictures instead of 30"), "{error}");

        temp.write("times", "0 1/8\n");
        let error = read_video(&temp, &lossy)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(error.contains("the time of every frame"), "{error}");

        temp.write("stream", "P5\n32 48\n255\ncut");
        let error = read_video(&temp, &lossy)
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(error.contains("cut off"), "{error}");
    }
}
