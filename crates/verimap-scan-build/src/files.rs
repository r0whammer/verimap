//! Hashes, listings and careful deletion.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::problem::{Problem, at};

/// A file, its size and its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listed {
    /// Relative path with forward slashes.
    pub path: String,
    /// Size in bytes.
    pub bytes: u64,
    /// SHA-256 in hexadecimal.
    pub sha256: String,
}

fn hex(hash: Sha256) -> String {
    hash.finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// SHA-256 of a file's content.
pub fn hash(path: &Path) -> Result<String, Problem> {
    let mut hasher = Sha256::new();
    let mut file = File::open(path).map_err(at(path))?;
    io::copy(&mut file, &mut hasher).map_err(at(path))?;
    Ok(hex(hasher))
}

/// SHA-256 of a list of texts. Lists that differ in any way differ here.
pub fn hash_texts<T: AsRef<str>>(texts: impl IntoIterator<Item = T>) -> String {
    let mut hasher = Sha256::new();
    for text in texts {
        let text = text.as_ref();
        hasher.update(format!("{}:", text.len()));
        hasher.update(text);
    }
    hex(hasher)
}

/// Every file below a folder with its size, sorted by path. A folder that is
/// not there has none.
pub fn under(folder: &Path) -> io::Result<Vec<(PathBuf, u64)>> {
    let mut found = Vec::new();
    let mut open = vec![folder.to_path_buf()];
    while let Some(next) = open.pop() {
        let entries = match fs::read_dir(&next) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            entries => entries?,
        };
        for entry in entries {
            let entry = entry?;
            // Does not follow links, so it cannot leave the folder or circle.
            // Windows lists an old size for a file that is still being written.
            let data = fs::symlink_metadata(entry.path())?;
            if data.is_dir() {
                open.push(entry.path());
            } else {
                found.push((entry.path(), data.len()));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Size of everything below a folder. Files may come and go meanwhile, so
/// this is a guide, not an exact number.
pub fn size(folder: &Path) -> u64 {
    let files = under(folder).unwrap_or_default();
    files.iter().map(|(_, bytes)| bytes).sum()
}

/// [`Listed`] for every file below a folder.
pub fn list(folder: &Path) -> Result<Vec<Listed>, Problem> {
    let mut listed = Vec::new();
    for (path, bytes) in under(folder).map_err(at(folder))? {
        let inside = path.strip_prefix(folder).unwrap_or(&path);
        let names: Vec<_> = inside.iter().map(|name| name.to_string_lossy()).collect();
        listed.push(Listed {
            path: names.join("/"),
            bytes,
            sha256: hash(&path)?,
        });
    }
    Ok(listed)
}

/// Deletes a file or folder. It is fine if there is none.
pub fn remove(path: &Path) -> Result<(), Problem> {
    let result = match fs::symlink_metadata(path) {
        Ok(data) if data.is_dir() => patient(|| fs::remove_dir_all(path)),
        Ok(_) => patient(|| fs::remove_file(path)),
        Err(error) => Err(error),
    };
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result.map_err(at(path)),
    }
}

/// Renames, which on one drive happens completely or not at all.
pub fn rename(from: &Path, to: &Path) -> Result<(), Problem> {
    patient(|| fs::rename(from, to)).map_err(at(to))
}

/// Tries for up to two seconds. A virus scanner or the search index may hold a
/// new file open for a moment, and Windows then refuses to move it.
fn patient(action: impl Fn() -> io::Result<()>) -> io::Result<()> {
    let refused = |result: &io::Result<()>| {
        let error = result.as_ref().err().map(io::Error::kind);
        error == Some(io::ErrorKind::PermissionDenied)
    };
    let mut result = action();
    for _ in 0..20 {
        if !refused(&result) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
        result = action();
    }
    result
}

/// Reads a file that must not be larger than `most` bytes.
pub fn read_small(path: &Path, most: u64) -> Result<Vec<u8>, Problem> {
    let bytes = fs::metadata(path).map_err(at(path))?.len();
    if bytes > most {
        let error = format!("{bytes} bytes are more than the limit of {most}");
        return Err(at(path)(io::Error::other(error)));
    }
    fs::read(path).map_err(at(path))
}

/// Writes a file so that it is either complete or not there.
pub fn write(path: &Path, content: &[u8]) -> Result<(), Problem> {
    write_from(path, content)
}

/// Copies a file so that the copy is either complete or not there.
pub fn copy(from: &Path, to: &Path) -> Result<(), Problem> {
    write_from(to, File::open(from).map_err(at(from))?)
}

fn write_from(path: &Path, mut content: impl io::Read) -> Result<(), Problem> {
    let part = path.with_extension("part");
    let mut file = File::create(&part).map_err(at(&part))?;
    io::copy(&mut content, &mut file).map_err(at(&part))?;
    file.sync_all().map_err(at(&part))?;
    drop(file);
    rename(&part, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Temp;
    use std::cell::Cell;

    #[test]
    fn hashes_match_known_values_and_separate_lists() {
        let temp = Temp::new("hash");
        let file = temp.write("abc.txt", "abc");
        assert_eq!(
            hash(&file).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(hash(&temp.path("missing")).is_err());
        assert_ne!(hash_texts(["ab", "c"]), hash_texts(["a", "bc"]));
        assert_ne!(hash_texts(["a"]), hash_texts(["a", ""]));
    }

    #[test]
    fn lists_files_in_order_with_their_sizes() {
        let temp = Temp::new("list");
        temp.write("b/c.txt", "12345");
        temp.write("a.txt", "123");
        let listed = list(&temp.path("")).unwrap();
        let short: Vec<_> = listed.iter().map(|f| (f.path.as_str(), f.bytes)).collect();
        assert_eq!(short, [("a.txt", 3), ("b/c.txt", 5)]);
        assert_eq!(size(&temp.path("")), 8);
        assert_eq!(size(&temp.path("missing")), 0);
        // A file where a folder should be.
        assert!(list(&temp.path("a.txt")).is_err());
    }

    #[test]
    fn removes_files_and_folders_and_does_not_mind_if_there_are_none() {
        let temp = Temp::new("remove");
        let file = temp.write("folder/file.txt", "x");
        remove(&file).unwrap();
        remove(&file).unwrap();
        temp.write("folder/other.txt", "x");
        remove(&temp.path("folder")).unwrap();
        assert!(!temp.path("folder").exists());
        assert!(remove(Path::new("nul\0inside")).is_err());
    }

    #[test]
    fn waits_for_a_file_that_is_briefly_in_use() {
        let tries = Cell::new(0);
        let twice = || {
            tries.set(tries.get() + 1);
            match tries.get() {
                1 | 2 => Err(io::ErrorKind::PermissionDenied.into()),
                _ => Ok(()),
            }
        };
        patient(twice).unwrap();
        assert_eq!(tries.get(), 3);
        // Other errors do not go away by waiting.
        let missing = || {
            tries.set(tries.get() + 1);
            Err(io::ErrorKind::NotFound.into())
        };
        assert!(patient(missing).is_err());
        assert_eq!(tries.get(), 4);
    }

    #[test]
    fn small_files_are_read_and_written_whole() {
        let temp = Temp::new("small");
        let file = temp.path("report.json");
        write(&file, b"12345").unwrap();
        assert_eq!(read_small(&file, 5).unwrap(), b"12345");
        let error = read_small(&file, 4).unwrap_err().to_string();
        assert!(error.contains("limit of 4"), "{error}");
        assert!(!temp.path("report.part").exists());
        copy(&file, &temp.path("copy.json")).unwrap();
        assert_eq!(fs::read(temp.path("copy.json")).unwrap(), b"12345");
        assert!(copy(&temp.path("missing"), &file).is_err());
        assert!(write(&temp.path("missing/report.json"), b"").is_err());
    }
}
