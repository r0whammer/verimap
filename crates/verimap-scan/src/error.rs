//! Why a scan was refused or could not be saved.

use std::{fmt, fs::TryLockError, io};

use crate::{MAJOR, names::shown};

/// Why nothing new was saved.
#[derive(Debug)]
pub enum ScanError {
    /// The scan breaks a rule. Saved scans are as they were.
    Refused(Refusal),
    /// Another save into this room is running. Saved scans are as they were.
    Busy,
    /// A file could not be read. Saved scans are as they were.
    Read(io::Error),
    /// Writing failed, for example because the disk is full. Saved scans are
    /// as they were.
    Write(io::Error),
    /// The new version is complete and in its place, but the system did not
    /// confirm that it would survive a power cut. Try
    /// [`RoomScans::confirm`](crate::RoomScans::confirm) before calling it
    /// saved. Earlier versions are as they were.
    NotConfirmed {
        /// The new version.
        version: u64,
        /// What the system said.
        error: io::Error,
    },
}

/// The rule that a scan breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// There is no `scan.json`, or it belongs to something else.
    NotAScan,
    /// The major version of the format is unknown.
    UnknownFormat {
        /// The major version of the scan.
        major: u64,
    },
    /// `scan.json` cannot be understood.
    Unreadable(String),
    /// `scan.json` has something that its format version does not have.
    UnknownField(String),
    /// `seal.txt` is missing or does not belong to this `scan.json`.
    BrokenSeal,
    /// A value in `scan.json` is not allowed.
    BadFact(&'static str),
    /// A file name could leave the folder or mean something else on another
    /// system.
    UnsafeName(String),
    /// The same file name, or the same kind of file, is listed twice.
    ListedTwice(String),
    /// There is no 3D data in the list of files.
    NoSplats,
    /// The folder says it is a phone copy, but the scan has no smaller
    /// version for the phone.
    NoPhoneVersion,
    /// A file is larger than allowed.
    TooLarge(String),
    /// A listed file is missing.
    Missing(String),
    /// The folder holds something that is not listed.
    NotListed(String),
    /// It is a link or a folder and not a file.
    NotAFile(String),
    /// The size of a file is not the listed one.
    WrongSize(String),
    /// The content of a file does not match its hash.
    WrongHash(String),
    /// The file does not hold the listed number of things.
    WrongCount(String),
    /// The content of a file breaks a rule.
    BadContent {
        /// Name of the file.
        file: String,
        /// What is wrong.
        reason: String,
    },
    /// With its known size, the scan reaches farther than 100 km.
    TooFar,
    /// The scan belongs to another room.
    OtherRoom,
    /// The folder of a saved version holds another version.
    OtherVersion {
        /// The version inside.
        found: u64,
    },
    /// The room already has a newer version.
    Older {
        /// The version offered.
        offered: u64,
        /// The newest saved version.
        newest: u64,
    },
    /// The room already has this version with different content.
    Conflict {
        /// The version both have.
        version: u64,
    },
    /// The room already has this version, but one is the full scan and the
    /// other a phone copy.
    OtherCopy {
        /// The version both have.
        version: u64,
    },
    /// The room already has this version, but it is damaged.
    SavedIsDamaged {
        /// The damaged version.
        version: u64,
    },
    /// The room does not have this version.
    NoSuchVersion {
        /// The version asked for.
        version: u64,
    },
    /// There is no higher version number left.
    NoVersionLeft,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(refusal) => write!(f, "The scan was refused: {refusal}"),
            Self::Busy => write!(f, "Another scan of this room is being saved right now"),
            Self::Read(error) => write!(f, "The scan could not be read: {error}"),
            Self::Write(error) => write!(f, "The scan was not saved: {error}"),
            Self::NotConfirmed { version, error } => write!(
                f,
                "Version {version} is complete, but may not survive a power cut: {error}"
            ),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAScan => write!(f, "this is not a VeriMap scan"),
            Self::UnknownFormat { major } => write!(
                f,
                "it uses version {major} of the scan format, and this app only knows version \
                 {MAJOR}. Update the app"
            ),
            Self::Unreadable(reason) => write!(f, "scan.json cannot be understood: {reason}"),
            Self::UnknownField(what) => write!(f, "scan.json has an unknown entry {what}"),
            Self::BrokenSeal => write!(f, "scan.json and seal.txt do not belong together"),
            Self::BadFact(reason) => write!(f, "{reason}"),
            Self::UnsafeName(name) => write!(f, "the file name {name} is not allowed"),
            Self::ListedTwice(what) => write!(f, "{what} is listed twice"),
            Self::NoSplats => write!(f, "it has no 3D data"),
            Self::NoPhoneVersion => write!(f, "it has no smaller version for the phone"),
            Self::TooLarge(what) => write!(f, "{what} is too large"),
            Self::Missing(name) => write!(f, "the file {name} is missing"),
            Self::NotListed(name) => write!(f, "{name} is in the folder but not in scan.json"),
            Self::NotAFile(name) => write!(f, "{name} is a link or a folder, not a file"),
            Self::WrongSize(name) => write!(f, "the size of {name} is wrong"),
            Self::WrongHash(name) => write!(f, "{name} is damaged or was changed"),
            Self::WrongCount(name) => write!(f, "{name} does not hold as much as scan.json says"),
            Self::BadContent { file, reason } => write!(f, "{file}: {reason}"),
            Self::TooFar => write!(f, "with its known size it would reach farther than 100 km"),
            Self::OtherRoom => write!(f, "it belongs to another room"),
            Self::OtherVersion { found } => {
                write!(f, "the folder holds version {found} and not its own")
            }
            Self::Older { offered, newest } => write!(
                f,
                "it is version {offered}, and the room already has version {newest}"
            ),
            Self::Conflict { version } => write!(
                f,
                "the room already has a different version {version}. Nothing was replaced"
            ),
            Self::OtherCopy { version } => write!(
                f,
                "version {version} is already saved, but one is the full scan and the other a \
                 phone copy"
            ),
            Self::SavedIsDamaged { version } => {
                write!(f, "version {version} is already saved, but damaged")
            }
            Self::NoSuchVersion { version } => write!(f, "the room has no version {version}"),
            Self::NoVersionLeft => write!(f, "there is no higher version number left"),
        }
    }
}

impl std::error::Error for ScanError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Read(error) | Self::Write(error) | Self::NotConfirmed { error, .. } => {
                Some(error)
            }
            Self::Refused(_) | Self::Busy => None,
        }
    }
}

impl From<Refusal> for ScanError {
    fn from(refusal: Refusal) -> Self {
        Self::Refused(refusal)
    }
}

/// For the lock that a save holds.
impl From<TryLockError> for ScanError {
    fn from(error: TryLockError) -> Self {
        match error {
            TryLockError::WouldBlock => Self::Busy,
            TryLockError::Error(error) => Self::Write(error),
        }
    }
}

/// What went wrong while reading the content of one file.
#[derive(Debug)]
pub(crate) enum Problem {
    /// The file could not be read.
    Read(io::Error),
    /// The content breaks a rule.
    Content(String),
}

impl Problem {
    /// Names the file.
    pub(crate) fn in_file(self, name: &str) -> ScanError {
        match self {
            Self::Read(error) => ScanError::Read(error),
            Self::Content(reason) => ScanError::Refused(Refusal::BadContent {
                file: shown(name),
                reason,
            }),
        }
    }
}

impl From<io::Error> for Problem {
    fn from(error: io::Error) -> Self {
        Self::Read(error)
    }
}

/// The content breaks this rule.
pub(crate) fn bad<T>(reason: impl Into<String>) -> Result<T, Problem> {
    Err(Problem::Content(reason.into()))
}

#[cfg(test)]
mod tests {
    use std::error::Error;

    use super::*;

    // tests/unit/damaged.rs reads the message of every refusal.
    #[test]
    fn says_what_happened_to_the_scan() {
        let full = || io::Error::from(io::ErrorKind::StorageFull);
        for (error, text, cause) in [
            (
                Refusal::OtherRoom.into(),
                "The scan was refused: it belongs",
                false,
            ),
            (ScanError::Busy, "being saved right now", false),
            (ScanError::Read(full()), "could not be read: ", true),
            (ScanError::Write(full()), "was not saved: ", true),
            (
                ScanError::NotConfirmed {
                    version: 4,
                    error: full(),
                },
                "Version 4 is complete, but may not survive a power cut: ",
                true,
            ),
        ] {
            assert!(error.to_string().contains(text), "{error}");
            assert_eq!(error.source().is_some(), cause);
        }
    }

    #[test]
    fn a_lock_that_fails_is_not_a_busy_room() {
        let busy = ScanError::from(TryLockError::WouldBlock);
        assert!(matches!(busy, ScanError::Busy));
        let broken = TryLockError::Error(io::ErrorKind::Unsupported.into());
        assert!(matches!(broken.into(), ScanError::Write(_)));
    }

    #[test]
    fn a_problem_gets_the_name_of_its_file() {
        let read = Problem::from(io::Error::from(io::ErrorKind::NotFound)).in_file("a");
        assert!(matches!(read, ScanError::Read(_)));
        let content = bad::<()>("no").unwrap_err().in_file("a.ply");
        assert_eq!(content.to_string(), "The scan was refused: \"a.ply\": no");
    }
}
