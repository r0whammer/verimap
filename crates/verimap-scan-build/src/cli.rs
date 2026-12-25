//! The `verimap-scan-build` command.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::str::FromStr;

use crate::pipeline::{Machine, Options, build};
use crate::problem::Problem;
use crate::report::Settings;

const USAGE: &str = "\
Builds a 3D scan from a phone video or a folder of pictures.

Usage: verimap-scan-build VIDEO-OR-FOLDER [options]

  --out FOLDER       where to put the scan
                     (default: .cache/scans/<name>-<number>)
  --tools FOLDER     where the tools are kept after they are fetched once
                     (default: .cache/scan-build-tools)
  --steps N          training steps, 100 to 200000 (default: 30000)
  --splats N         most splats, 1000 to 5000000 (default: 300000)
  --max-minutes N    give up after this time, up to 1440 (default: 180)
  --max-gb N         most disk space for this build, up to 500 (default: 20)
  --simple-only      never use the methods for shaky recordings, which fetch
                     1.5 GB of libraries under NVIDIA's own licence
  --keep-work        keep the files of the steps
  --help             show this text

Run the same command again to continue after an interruption.
Nothing is uploaded. The only downloads are the tools.";

fn number<T: FromStr + PartialOrd>(
    name: &str,
    value: Option<OsString>,
    least: T,
    most: T,
) -> Result<T, Problem> {
    let number = value.and_then(|value| value.to_str()?.parse().ok());
    let number = number.filter(|number| (least..=most).contains(number));
    number.ok_or_else(|| Problem::Usage(format!("{name} needs a number within its limits.")))
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, Problem> {
    let mut source = None;
    let mut options = Options {
        source: PathBuf::new(),
        out: None,
        tools: Path::new(".cache").join("scan-build-tools"),
        settings: Settings {
            steps: 30_000,
            splats: 300_000,
            simple_only: false,
        },
        minutes: 180,
        gigabytes: 20,
        keep_work: false,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let mut folder = |name: &str| {
            let given = args.next().filter(|value| !value.is_empty());
            let missing = || Problem::Usage(format!("{name} needs a folder."));
            given.map(PathBuf::from).ok_or_else(missing)
        };
        match arg.to_str().unwrap_or_default() {
            "--out" => options.out = Some(folder("--out")?),
            "--tools" => options.tools = folder("--tools")?,
            "--steps" => {
                options.settings.steps = number("--steps", args.next(), 100, 200_000)?;
            }
            "--splats" => {
                options.settings.splats = number("--splats", args.next(), 1000, 5_000_000)?;
            }
            "--max-minutes" => options.minutes = number("--max-minutes", args.next(), 1, 1440)?,
            "--max-gb" => options.gigabytes = number("--max-gb", args.next(), 1, 500)?,
            "--simple-only" => options.settings.simple_only = true,
            "--keep-work" => options.keep_work = true,
            option if option.starts_with("--") => {
                return Err(Problem::Usage(format!("There is no option {option}.")));
            }
            _ if source.is_some() => {
                let text = "Name only one video or folder. Put quotes around a name with spaces.";
                return Err(Problem::Usage(text.into()));
            }
            _ => source = Some(PathBuf::from(arg)),
        }
    }
    options.source = source
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| Problem::Usage("Name a video or a folder of pictures.".into()))?;
    Ok(options)
}

/// Runs the command. Exit codes: 0 if there is a scan or for `--help`, 2 for
/// bad arguments, 1 if no scan was built.
pub fn main_with(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    run(args, &Machine::here())
}

fn run(args: impl IntoIterator<Item = OsString>, machine: &Machine) -> ExitCode {
    let args: Vec<_> = args.into_iter().collect();
    if args.iter().any(|arg| arg == "--help") {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    let say = |text: &str| println!("{text}");
    match parse(args).and_then(|options| build(&options, machine, &say)) {
        Ok(folder) => {
            println!("\nThe files are in {}", folder.display());
            ExitCode::SUCCESS
        }
        Err(problem @ Problem::Usage(_)) => {
            eprintln!("{problem}\n\n{USAGE}");
            ExitCode::from(2)
        }
        Err(problem) => {
            eprintln!("\n{problem}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{Room, args};

    #[test]
    fn options_are_read() {
        let options = parse(args(&["mein video.mp4"])).unwrap();
        assert_eq!(options.source, Path::new("mein video.mp4"));
        assert_eq!((options.out, options.keep_work), (None, false));
        assert_eq!((options.minutes, options.gigabytes), (180, 20));
        let all = [
            "--out",
            "a b",
            "--tools",
            "t",
            "--steps",
            "100",
            "--splats",
            "5000000",
            "video",
            "--max-minutes",
            "1",
            "--max-gb",
            "500",
            "--simple-only",
            "--keep-work",
        ];
        let options = parse(args(&all)).unwrap();
        assert_eq!(options.out, Some(PathBuf::from("a b")));
        assert_eq!(options.tools, Path::new("t"));
        let settings = Settings {
            steps: 100,
            splats: 5_000_000,
            simple_only: true,
        };
        assert_eq!(options.settings, settings);
        assert_eq!(
            (options.minutes, options.gigabytes, options.keep_work),
            (1, 500, true)
        );
    }

    #[test]
    fn mistakes_are_explained() {
        for (given, words) in [
            (&[][..], "Name a video"),
            (&[""], "Name a video"),
            (&["a", "b"], "only one"),
            (&["a", "--fast"], "no option --fast"),
            (&["a", "--out"], "--out needs a folder"),
            (&["a", "--tools", ""], "--tools needs a folder"),
            (&["a", "--steps", "99"], "--steps needs a number"),
            (&["a", "--splats", "many"], "--splats needs a number"),
            (
                &["a", "--max-minutes", "-1"],
                "--max-minutes needs a number",
            ),
            (&["a", "--max-gb"], "--max-gb needs a number"),
        ] {
            let error = parse(args(given)).unwrap_err();
            assert!(matches!(error, Problem::Usage(_)));
            assert!(error.to_string().contains(words), "{error}");
        }
    }

    #[test]
    fn exit_codes_tell_a_scan_from_mistakes_and_failures() {
        let room = Room::new("cli");
        let code = |list: &[&str]| format!("{:?}", run(args(list), &room.machine()));
        let expect = |code: ExitCode| format!("{code:?}");
        assert_eq!(code(&["--help"]), expect(ExitCode::SUCCESS));
        assert_eq!(code(&["--fast"]), expect(ExitCode::from(2)));
        let recording = room.recording();
        let (out, tools) = (room.0.path("out"), room.0.path("shelf"));
        let whole = [
            recording.to_str().unwrap(),
            "--out",
            out.to_str().unwrap(),
            "--tools",
            tools.to_str().unwrap(),
        ];
        room.plan("spirula", "exit 1");
        assert_eq!(code(&whole), expect(ExitCode::FAILURE));
        room.plan("spirula", "copy run.ply {--output-dir-prefix}/run/run.ply");
        assert_eq!(code(&whole), expect(ExitCode::SUCCESS));
        assert!(out.join("scan.ply").exists());
    }
}
