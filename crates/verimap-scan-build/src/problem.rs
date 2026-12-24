//! What can go wrong, in words for the person who runs the command.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Why no scan was built.
#[derive(Debug)]
pub enum Problem {
    /// The command line cannot be understood.
    Usage(String),
    /// The video or folder is not something this command accepts.
    Input(String),
    /// The video cannot be decoded.
    UnreadableVideo(String),
    /// A tool is not there and could not be fetched or started.
    MissingTool {
        /// Name and version.
        name: String,
        /// What happened.
        detail: String,
    },
    /// A download is not the file that was reviewed.
    WrongHash {
        /// Name and version.
        name: String,
        /// The pinned SHA-256.
        expected: String,
        /// The SHA-256 of what arrived.
        found: String,
    },
    /// Too little free space, or the build grew too large.
    DiskFull(String),
    /// Too few pictures fit together to build anything.
    TooFewPlaced {
        /// Pictures in the largest connected piece.
        placed: usize,
        /// All pictures.
        frames: usize,
        /// Likely reasons.
        why: String,
    },
    /// Enough pictures were placed, but in the wrong places.
    WrongPath(String),
    /// The time limit, in minutes, has passed.
    TookTooLong(u64),
    /// A tool stopped with an error.
    ToolFailed {
        /// Its name.
        tool: String,
        /// Its exit code, if it has one.
        code: Option<i32>,
        /// The last lines it wrote.
        detail: String,
        /// Where the rest is.
        log: PathBuf,
    },
    /// A tool finished but wrote something that cannot be right.
    BadOutput {
        /// Its name.
        tool: String,
        /// What is wrong.
        detail: String,
    },
    /// Another run uses the same folder.
    Busy(PathBuf),
    /// A file cannot be read or written.
    File {
        /// Which one.
        path: PathBuf,
        /// The system's reason.
        error: io::Error,
    },
}

impl Problem {
    /// Shorthand for [`Problem::BadOutput`].
    pub fn bad(tool: &str, detail: impl fmt::Display) -> Problem {
        Problem::BadOutput {
            tool: tool.into(),
            detail: detail.to_string(),
        }
    }

    /// The same problem, but a failed tool means that the video is unreadable.
    pub fn of_video(self) -> Problem {
        match self {
            Problem::ToolFailed { detail, .. } => Problem::UnreadableVideo(detail),
            other => other,
        }
    }
}

/// For `map_err`: names the file, and recognizes a full disk.
pub fn at(path: &Path) -> impl FnOnce(io::Error) -> Problem {
    let path = path.to_path_buf();
    move |error| match error.kind() {
        io::ErrorKind::StorageFull => {
            Problem::DiskFull(format!("There was no room for {}", path.display()))
        }
        _ => Problem::File { path, error },
    }
}

/// What a failed tool's last words mean, if they are well known.
fn hint(detail: &str) -> &'static str {
    let detail = detail.to_lowercase();
    if ["out of memory", "out_of_memory", "memory allocation"]
        .iter()
        .any(|sign| detail.contains(sign))
    {
        "\nThe graphics card or the PC ran out of memory. Close other programs and run the same \
         command again."
    } else {
        ""
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::Usage(text) | Problem::Input(text) => write!(f, "{text}"),
            Problem::UnreadableVideo(detail) => write!(
                f,
                "The video could not be read. It may be damaged, incomplete or not a video.\n\
                 The video reader said: {detail}"
            ),
            Problem::MissingTool { name, detail } => write!(
                f,
                "{name} is missing and could not be fetched or started.\n{detail}\n\
                 Check the internet connection and run the same command again."
            ),
            Problem::WrongHash {
                name,
                expected,
                found,
            } => write!(
                f,
                "The download of {name} is not the file that was checked for this command, so it \
                 was deleted and nothing was started.\n  expected SHA-256 {expected}\n  \
                 received SHA-256 {found}\n\
                 Try again. If it happens again, the file was changed at its source: do not use it."
            ),
            Problem::DiskFull(detail) => write!(
                f,
                "The disk is too full. {detail}.\n\
                 Make room and run the same command again: finished steps are kept."
            ),
            Problem::TooFewPlaced {
                placed,
                frames,
                why,
            } => write!(
                f,
                "Only {placed} of {frames} pictures could be put together in one connected walk, \
                 so no scan was built.\n{why}"
            ),
            Problem::WrongPath(why) => write!(
                f,
                "The camera path that was found is wrong, so no scan was built.\n{why}"
            ),
            Problem::TookTooLong(minutes) => write!(
                f,
                "This took longer than the limit of {minutes} minutes and was stopped.\n\
                 Run the same command again to continue from the last finished step, with a \
                 higher --max-minutes if a single step needs longer."
            ),
            Problem::ToolFailed {
                tool,
                code,
                detail,
                log,
            } => {
                let code = code.map_or("no exit code".into(), |code| format!("{code:#x}"));
                write!(
                    f,
                    "{tool} stopped with an error ({code}). Its last words:\n{detail}\n\
                     Everything it wrote is in {}{}",
                    log.display(),
                    hint(detail)
                )
            }
            Problem::BadOutput { tool, detail } => write!(
                f,
                "{tool} finished, but its result cannot be used: {detail}"
            ),
            Problem::Busy(path) => write!(
                f,
                "{} is locked, most likely by another run that is still building. Wait for it, or \
                 choose another --out folder.",
                path.display()
            ),
            Problem::File { path, error } => write!(f, "{}: {error}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_problem_is_explained() {
        let tool = |detail: &str| Problem::ToolFailed {
            tool: "COLMAP".into(),
            code: Some(-1_073_740_791),
            detail: detail.into(),
            log: "log.txt".into(),
        };
        let full = io::Error::from(io::ErrorKind::StorageFull);
        let gone = io::Error::from(io::ErrorKind::NotFound);
        for (problem, words) in [
            (Problem::Usage("name a video".into()), "name a video"),
            (Problem::Input("too long".into()), "too long"),
            (Problem::UnreadableVideo("no moov".into()), "said: no moov"),
            (
                Problem::MissingTool {
                    name: "COLMAP 4.2.1".into(),
                    detail: "no network".into(),
                },
                "COLMAP 4.2.1 is missing",
            ),
            (
                Problem::WrongHash {
                    name: "COLMAP 4.2.1".into(),
                    expected: "aa".into(),
                    found: "bb".into(),
                },
                "expected SHA-256 aa\n  received SHA-256 bb",
            ),
            (at(Path::new("a.db"))(full), "no room for a.db"),
            (
                Problem::TooFewPlaced {
                    placed: 72,
                    frames: 180,
                    why: "Too fast.".into(),
                },
                "Only 72 of 180 pictures",
            ),
            (Problem::WrongPath("Tilted.".into()), "wrong"),
            (Problem::TookTooLong(5), "limit of 5 minutes"),
            (tool("bang"), "error (0xc0000409). Its last words:\nbang"),
            (tool("CUDA out of memory"), "Close other programs"),
            (Problem::bad("Spirula", "no splats"), "cannot be used: no"),
            (Problem::Busy("out".into()), "out is locked"),
            (at(Path::new("a.db"))(gone), "a.db: "),
        ] {
            let text = problem.to_string();
            assert!(text.contains(words), "{text}");
        }
        assert!(!tool("bang").to_string().contains("memory"));
    }

    #[test]
    fn only_a_failed_tool_makes_a_video_unreadable() {
        let failed = Problem::ToolFailed {
            tool: "ffmpeg".into(),
            code: None,
            detail: "Invalid data".into(),
            log: "log.txt".into(),
        };
        assert!(failed.to_string().contains("no exit code"));
        assert!(matches!(failed.of_video(), Problem::UnreadableVideo(_)));
        let late = Problem::TookTooLong(1).of_video();
        assert!(matches!(late, Problem::TookTooLong(1)));
    }
}
