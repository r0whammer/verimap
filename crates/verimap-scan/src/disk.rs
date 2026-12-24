//! Every change this crate makes on disk goes through [`Disk`], so that tests
//! can stop a save at each step.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::Path,
    thread::sleep,
    time::Duration,
};

/// How often to try a change that Windows refuses while another program, such
/// as a virus scanner, looks at a new file. Other systems have no such rule.
const TRIES: u32 = if cfg!(windows) { 40 } else { 1 };
const PAUSE: Duration = Duration::from_millis(50);

/// The changes a save needs. The methods do them for real.
pub(crate) trait Disk: Send + Sync {
    /// Creates a folder that does not exist yet.
    fn create_folder(&self, path: &Path) -> io::Result<()> {
        fs::create_dir(path)
    }

    /// Creates a file that does not exist yet.
    fn create_file(&self, path: &Path) -> io::Result<File> {
        OpenOptions::new().write(true).create_new(true).open(path)
    }

    /// Adds to the end of a new file.
    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        file.write_all(bytes)
    }

    /// Returns once the content of a file is on the disk itself.
    fn sync_file(&self, path: &Path) -> io::Result<()> {
        // Windows only does this for a file that is open for writing.
        OpenOptions::new().write(true).open(path)?.sync_all()
    }

    /// Returns once the names inside a folder are on the disk itself.
    fn sync_folder(&self, path: &Path) -> io::Result<()> {
        open_folder(path)?.sync_all()
    }

    /// Gives a folder its final name, in one step.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        patiently(TRIES, || fs::rename(from, to))
    }

    /// Removes a folder and what is in it, if it is there.
    fn remove_folder(&self, path: &Path) -> io::Result<()> {
        match patiently(TRIES, || fs::remove_dir_all(path)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }
}

/// The real disk.
pub(crate) struct RealDisk;

impl Disk for RealDisk {}

#[cfg(windows)]
fn open_folder(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    // Needed to open a folder at all. Without write access, Windows refuses
    // to flush it.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    OpenOptions::new()
        .read(true)
        .write(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
}

#[cfg(not(windows))]
fn open_folder(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Tries again while the system says "access denied".
fn patiently(tries: u32, mut change: impl FnMut() -> io::Result<()>) -> io::Result<()> {
    for _ in 1..tries {
        match change() {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => sleep(PAUSE),
            result => return result,
        }
    }
    change()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_only_for_denied_access_and_not_forever() {
        let run = |tries, results: &[Result<(), io::ErrorKind>]| {
            let mut calls = 0;
            let result = patiently(tries, || {
                calls += 1;
                results[calls - 1].map_err(io::Error::from)
            });
            (calls, result.map_err(|error| error.kind()))
        };
        let denied = Err(io::ErrorKind::PermissionDenied);
        let full = Err(io::ErrorKind::StorageFull);
        assert_eq!(run(3, &[denied, Ok(())]), (2, Ok(())));
        assert_eq!(run(3, &[denied, full]), (2, full));
        assert_eq!(run(3, &[denied, denied, denied]), (3, denied));
        assert_eq!(run(1, &[denied]), (1, denied));
    }

    #[test]
    fn removing_nothing_is_fine_and_removing_a_file_is_not() {
        let folder = crate::made_up::Folder::new();
        assert!(RealDisk.remove_folder(&folder.path().join("none")).is_ok());
        let file = folder.path().join("file");
        fs::write(&file, "x").unwrap();
        assert!(RealDisk.remove_folder(&file).is_err());
        assert!(RealDisk.create_file(&file).is_err());
    }
}
