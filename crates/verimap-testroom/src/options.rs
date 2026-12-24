//! What to generate, and the command-line form of it.

use std::ffi::OsString;
use std::path::PathBuf;

use serde::Serialize;

/// Command-line help.
pub const USAGE: &str = "\
Usage: verimap-testroom <small|full> <output-folder> [options]

Renders a phone-like walk through a computer-generated room and writes the
frames together with the exact answers (crates/verimap-testroom/README.md).

  small  60 frames of 360 x 640, one lap; about 20 MB
  full   270 frames of 720 x 1280, three laps; about 260 MB

Options:
  --seed N           patterns and hand shake (default 1)
  --size WxH         image size in pixels, 32 to 4096 per side
  --frames N         2 to 2000, spread evenly over the walk
  --laps N           1 to 3; each has another height and takes 20 s
  --blur             motion blur of a 1/30 s exposure
  --dark             a dim room: dark, noisy frames
  --missed-corner    never look at the north-east corner
  --mirror           a mirror on the south wall
  --distortion       bend the image slightly, like an uncorrected phone lens
  --help             show this text";

/// Everything that determines the output. The same options always give the
/// same files.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Options {
    /// Chooses patterns and hand shake. The room's shape does not depend on it.
    pub seed: u32,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// Number of frames, spread evenly over the walk.
    pub frames: u32,
    /// Times around the room, each at another height.
    pub laps: u32,
    /// Motion blur.
    pub blur: bool,
    /// Little light and sensor noise.
    pub dark: bool,
    /// Leave the north-east corner out of every frame.
    pub missed_corner: bool,
    /// Hang a mirror on the south wall.
    pub mirror: bool,
    /// Radial lens distortion.
    pub distortion: bool,
}

impl Options {
    /// One quick lap, for automatic checks.
    pub fn small() -> Options {
        Options {
            seed: 1,
            width: 360,
            height: 640,
            frames: 60,
            laps: 1,
            blur: false,
            dark: false,
            missed_corner: false,
            mirror: false,
            distortion: false,
        }
    }

    /// Three laps with enough detail for a real reconstruction.
    pub fn full() -> Options {
        Options {
            width: 720,
            height: 1280,
            frames: 270,
            laps: 3,
            ..Options::small()
        }
    }

    /// Reads the arguments after the program name. The error is a message
    /// for the user.
    pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<(Options, PathBuf), String> {
        let mut args = args.into_iter();
        let preset = args.next().unwrap_or_default();
        let mut options = match preset.to_str() {
            Some("small") => Options::small(),
            Some("full") => Options::full(),
            _ => return Err("the first argument must be small or full".into()),
        };
        let folder = args.next().ok_or("name an output folder")?;
        if folder.to_string_lossy().starts_with('-') {
            return Err("name the output folder before the options".into());
        }
        while let Some(arg) = args.next() {
            let name = arg.to_string_lossy();
            let mut number = |low: u32, high: u32| {
                let value = args.next().unwrap_or_default();
                in_range(&name, &value.to_string_lossy(), low, high)
            };
            match &*name {
                "--seed" => options.seed = number(0, u32::MAX)?,
                "--frames" => options.frames = number(2, 2000)?,
                "--laps" => options.laps = number(1, 3)?,
                "--size" => {
                    let size = args.next().unwrap_or_default();
                    let size = size.to_string_lossy();
                    let (w, h) = size
                        .split_once('x')
                        .ok_or("--size needs a value like 360x640")?;
                    options.width = in_range("--size", w, 32, 4096)?;
                    options.height = in_range("--size", h, 32, 4096)?;
                }
                "--blur" => options.blur = true,
                "--dark" => options.dark = true,
                "--missed-corner" => options.missed_corner = true,
                "--mirror" => options.mirror = true,
                "--distortion" => options.distortion = true,
                _ => return Err(format!("unknown option {name}")),
            }
        }
        Ok((options, folder.into()))
    }
}

fn in_range(name: &str, value: &str, low: u32, high: u32) -> Result<u32, String> {
    let number = value.parse().ok().filter(|n| (low..=high).contains(n));
    number.ok_or(format!("{name} needs a whole number from {low} to {high}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<(Options, PathBuf), String> {
        Options::parse(line.split_whitespace().map(OsString::from))
    }

    #[test]
    fn presets_and_options_are_read() {
        assert_eq!(
            parse("small out").unwrap(),
            (Options::small(), "out".into())
        );
        let line = "full out --seed 9 --size 64x48 --frames 5 --laps 2 --blur --dark \
                    --missed-corner --mirror --distortion";
        let expected = Options {
            seed: 9,
            width: 64,
            height: 48,
            frames: 5,
            laps: 2,
            blur: true,
            dark: true,
            missed_corner: true,
            mirror: true,
            distortion: true,
        };
        assert_eq!(parse(line).unwrap().0, expected);
    }

    #[test]
    fn mistakes_are_explained() {
        for (line, message) in [
            ("", "must be small or full"),
            ("huge out", "must be small or full"),
            ("small", "output folder"),
            ("small --blur", "before the options"),
            ("small out --shiny", "unknown option --shiny"),
            (
                "small out --laps",
                "--laps needs a whole number from 1 to 3",
            ),
            ("small out --laps 4", "from 1 to 3"),
            ("small out --frames 1", "from 2 to 2000"),
            ("small out --frames x", "from 2 to 2000"),
            ("small out --seed -1", "whole number"),
            ("small out --size 360", "360x640"),
            ("small out --size 31x64", "from 32 to 4096"),
            ("small out --size 64x4097", "from 32 to 4096"),
        ] {
            let error = parse(line).unwrap_err();
            assert!(error.contains(message), "{line}: {error}");
        }
    }
}
