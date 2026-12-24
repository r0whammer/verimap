//! The scans of one room on disk.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};
use verimap_kernel::{Decision, Slot, next_sequence, slot_upsert};

use crate::{
    FORMAT, MAJOR, MAX_MANIFEST_BYTES, MINOR, SCAN_FILE, SEAL_FILE,
    content::{self, Measured, most_bytes},
    disk::{Disk, RealDisk},
    error::{Refusal, ScanError},
    hex::{FileHash, RoomId},
    manifest::{
        self, Checked, Contents, FileEntry, Kind, Manifest, Recording, Scale, Tool, Up, seal,
    },
    names::shown,
    path::CameraPath,
};

/// A save collects its files here. Whatever is in it was never saved.
const UNFINISHED: &str = "unfinished";
/// Held while saving.
const LOCK: &str = "lock";
/// Read and written at a time.
const BUFFER: usize = 1 << 20;

/// The scans of one room: a folder with one folder for each version.
///
/// Reading needs no lock, because a version appears complete and never
/// changes again.
pub struct RoomScans {
    folder: PathBuf,
    room: RoomId,
    disk: Box<dyn Disk>,
}

/// A scan folder whose description was checked.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    folder: PathBuf,
    text: Vec<u8>,
    id: FileHash,
    contents: Contents,
    checked: Checked,
}

/// What a new version will hold, once its files are in place.
struct Draft {
    text: Vec<u8>,
    contents: Contents,
    checked: Checked,
}

/// What became of a scan that was offered.
#[derive(Debug, Clone, PartialEq)]
pub enum Saved {
    /// It is saved now.
    New(Scan),
    /// It was saved before. The saved one was checked again.
    Already(Scan),
}

/// A finished file of a 3D tool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartFile {
    /// Where it is. This is not stored.
    pub path: PathBuf,
    /// Its hash when the tool finished, to notice later changes.
    pub sha256: FileHash,
}

/// What the format needs from a build. Leave out what is not known.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    /// The 3D data.
    pub splats: PartFile,
    /// A smaller version for the phone, in the same axes and units.
    pub phone_splats: Option<PartFile>,
    /// What people walk on and bump into, in the same axes and units.
    pub walking_surface: Option<PartFile>,
    /// Where the camera was, in the same axes and units.
    pub camera_path: Option<CameraPath>,
    /// The true size.
    pub scale: Option<Scale>,
    /// Which way is up.
    pub up: Option<Up>,
    /// What the scan was made from.
    pub recordings: Vec<Recording>,
    /// The programs that made it.
    pub tools: Vec<Tool>,
}

impl Scan {
    /// Reads and checks `scan.json` and `seal.txt`, but no other file.
    fn read(folder: &Path) -> Result<Self, ScanError> {
        let text = match read_small(folder, SCAN_FILE, MAX_MANIFEST_BYTES) {
            Err(ScanError::Refused(Refusal::Missing(_))) => return Err(Refusal::NotAScan.into()),
            text => text?,
        };
        // First, because another major version may be sealed differently.
        let checked = manifest::read(&text);
        if let Err(refusal @ (Refusal::NotAScan | Refusal::UnknownFormat { .. })) = checked {
            return Err(refusal.into());
        }
        let id = FileHash::from_bytes(Sha256::digest(&text).into());
        let found = match read_small(folder, SEAL_FILE, 100) {
            Err(ScanError::Refused(_)) => return Err(Refusal::BrokenSeal.into()),
            found => found?,
        };
        let same = |contents: &Contents| seal(*contents, &id).as_bytes() == found;
        let Some(contents) = [Contents::Full, Contents::Phone].into_iter().find(same) else {
            return Err(Refusal::BrokenSeal.into());
        };
        let checked = checked?;
        if contents == Contents::Phone && checked.manifest.file(&Kind::PhoneSplats).is_none() {
            return Err(Refusal::NoPhoneVersion.into());
        }
        Ok(Self {
            folder: folder.to_owned(),
            text,
            id,
            contents,
            checked,
        })
    }

    /// The hash of `scan.json`. Because that lists the hash of every other
    /// file, it stands for the whole scan. It is the same on every device,
    /// also for a phone copy.
    pub fn id(&self) -> FileHash {
        self.id
    }

    /// What `scan.json` says.
    pub fn manifest(&self) -> &Manifest {
        &self.checked.manifest
    }

    /// Whether this is the full scan or a phone copy.
    pub fn contents(&self) -> Contents {
        self.contents
    }

    /// What a newer app added that this one does not understand. Say so when
    /// showing the scan. Nothing of it is lost: the files stay as they are.
    pub fn not_understood(&self) -> &[String] {
        &self.checked.not_understood
    }

    /// Where the file of this kind is, if this folder has it.
    pub fn path(&self, kind: &Kind) -> Option<PathBuf> {
        let file = self.files().find(|file| file.kind == *kind)?;
        Some(self.folder.join(&file.name))
    }

    /// The listed files that this folder must have.
    fn files(&self) -> impl Iterator<Item = &FileEntry> {
        let phone = self.contents == Contents::Phone;
        let files = self.manifest().files.iter();
        files.filter(move |file| !(phone && file.kind == Kind::Splats))
    }

    /// Checks that every file is there with the right size.
    fn check_sizes(&self) -> Result<(), ScanError> {
        for file in self.files() {
            if open(&self.folder, &file.name)?.1 != file.bytes {
                return Err(Refusal::WrongSize(shown(&file.name)).into());
            }
        }
        Ok(())
    }

    /// Checks that nothing else is in the folder.
    fn check_names(&self) -> Result<(), ScanError> {
        for entry in fs::read_dir(&self.folder).map_err(ScanError::Read)? {
            let name = entry.map_err(ScanError::Read)?.file_name();
            let listed = [SCAN_FILE, SEAL_FILE].into_iter();
            if !listed
                .chain(self.files().map(|file| &*file.name))
                .any(|known| name == known)
            {
                return Err(Refusal::NotListed(shown(&name.to_string_lossy())).into());
            }
        }
        Ok(())
    }
}

impl RoomScans {
    /// Opens the folder that holds the scans of this room. Creates it if
    /// needed, but not the folders around it.
    pub fn open(folder: &Path, room: RoomId) -> Result<Self, ScanError> {
        Self::with_disk(folder, room, Box::new(RealDisk))
    }

    fn with_disk(folder: &Path, room: RoomId, disk: Box<dyn Disk>) -> Result<Self, ScanError> {
        let folder = std::path::absolute(folder).map_err(ScanError::Read)?;
        if !folder.is_dir() {
            disk.create_folder(&folder).map_err(ScanError::Write)?;
            let parent = folder.parent().unwrap_or(&folder);
            disk.sync_folder(parent).map_err(ScanError::Write)?;
        }
        Ok(Self { folder, room, disk })
    }

    /// The saved versions, oldest first.
    pub fn versions(&self) -> Result<Vec<u64>, ScanError> {
        let mut versions = Vec::new();
        for entry in fs::read_dir(&self.folder).map_err(ScanError::Read)? {
            let name = entry.map_err(ScanError::Read)?.file_name();
            versions.extend(name.to_str().and_then(version_of));
        }
        versions.sort_unstable();
        Ok(versions)
    }

    /// Opens a saved version. Quick: it checks what `scan.json` says and the
    /// sizes of the files, but does not read them.
    pub fn load(&self, version: u64) -> Result<Scan, ScanError> {
        let folder = self.folder.join(folder_name(version));
        // A link in its place does not count.
        if !fs::symlink_metadata(&folder).is_ok_and(|found| found.is_dir()) {
            return Err(Refusal::NoSuchVersion { version }.into());
        }
        let scan = Scan::read(&folder)?;
        if scan.manifest().room != self.room {
            return Err(Refusal::OtherRoom.into());
        }
        if scan.manifest().version != version {
            return Err(Refusal::OtherVersion {
                found: scan.manifest().version,
            }
            .into());
        }
        scan.check_sizes()?;
        Ok(scan)
    }

    /// Reads every byte of a saved version and checks it like a new one.
    pub fn verify(&self, version: u64) -> Result<Scan, ScanError> {
        let scan = self.load(version)?;
        self.check(&scan, None)?;
        Ok(scan)
    }

    /// Checks a saved version like [`verify`](Self::verify) and makes sure
    /// that it would survive a power cut. For use after
    /// [`ScanError::NotConfirmed`].
    pub fn confirm(&self, version: u64) -> Result<Scan, ScanError> {
        let scan = self.verify(version)?;
        let names = scan.files().map(|file| &*file.name);
        let unconfirmed = |error| ScanError::NotConfirmed { version, error };
        for name in names.chain([SCAN_FILE, SEAL_FILE]) {
            self.disk
                .sync_file(&scan.folder.join(name))
                .map_err(unconfirmed)?;
        }
        self.disk.sync_folder(&scan.folder).map_err(unconfirmed)?;
        self.disk.sync_folder(&self.folder).map_err(unconfirmed)?;
        Ok(scan)
    }

    /// Checks a whole scan folder from outside, such as one from another
    /// device, and saves a copy of it under its own version number. The
    /// folder itself is only read.
    pub fn accept(&self, incoming: &Path) -> Result<Saved, ScanError> {
        let _lock = self.lock()?;
        let scan = Scan::read(incoming)?;
        if scan.manifest().room != self.room {
            return Err(Refusal::OtherRoom.into());
        }
        let version = scan.manifest().version;
        let held = self.versions()?;
        let mut same = false;
        if held.contains(&version) {
            let Ok(saved) = self.load(version) else {
                return Err(Refusal::SavedIsDamaged { version }.into());
            };
            same = saved.id == scan.id;
            if same && saved.contents != scan.contents {
                return Err(Refusal::OtherCopy { version }.into());
            }
        }
        if !is_new(&held, version, same)? {
            return match self.confirm(version) {
                Err(ScanError::Refused(_)) => Err(Refusal::SavedIsDamaged { version }.into()),
                saved => saved.map(Saved::Already),
            };
        }
        let scan = self.save(|unfinished| {
            self.check(&scan, Some(unfinished))?;
            Ok(Draft {
                text: scan.text,
                contents: scan.contents,
                checked: scan.checked,
            })
        })?;
        Ok(Saved::New(scan))
    }

    /// Checks the results of a build and saves them as the next version of
    /// the room. The files are copied, not moved.
    pub fn add(&self, build: &Build) -> Result<Scan, ScanError> {
        let _lock = self.lock()?;
        let newest = self.versions()?.last().copied().unwrap_or(0);
        let version = next_sequence(newest).map_err(|_| Refusal::NoVersionLeft)?;
        self.save(|unfinished| {
            let text = self.build(build, version, unfinished)?.text()?;
            // What is written must be accepted everywhere.
            let checked = manifest::read(&text)?;
            Ok(Draft {
                text,
                contents: Contents::Full,
                checked,
            })
        })
    }

    /// Copies the parts of a build and describes them.
    fn build(&self, build: &Build, version: u64, folder: &Path) -> Result<Manifest, ScanError> {
        let mut manifest = Manifest {
            format: FORMAT.to_owned(),
            major: MAJOR,
            minor: MINOR,
            room: self.room,
            version,
            files: Vec::new(),
            scale: build.scale,
            up: build.up,
            recordings: build.recordings.clone(),
            tools: build.tools.clone(),
        };
        manifest.check_facts()?;
        let mut reach = 0.0_f64;
        let mut list = |kind, name: &str, copied: Copied| {
            let Copied {
                bytes,
                sha256,
                measured,
            } = copied;
            reach = reach.max(measured.reach);
            let (name, count) = (name.to_owned(), measured.count as u64);
            manifest.files.push(FileEntry {
                kind,
                name,
                count,
                bytes,
                sha256,
            });
        };
        if let Some(path) = &build.camera_path {
            let name = "camera-path.json";
            let measured = path
                .check(&build.recordings)
                .map_err(|error| error.in_file(name))?;
            let text = serde_json::to_vec(path).map_err(|error| ScanError::Read(error.into()))?;
            self.write_file(&folder.join(name), &text)?;
            let sha256 = FileHash::from_bytes(Sha256::digest(&text).into());
            list(
                Kind::CameraPath,
                name,
                Copied {
                    bytes: text.len() as u64,
                    sha256,
                    measured,
                },
            );
        }
        for (kind, name, part) in [
            (Kind::Splats, "splats.ply", Some(&build.splats)),
            (
                Kind::PhoneSplats,
                "splats-phone.ply",
                build.phone_splats.as_ref(),
            ),
            (
                Kind::WalkingSurface,
                "walking-surface.ply",
                build.walking_surface.as_ref(),
            ),
        ] {
            let Some(part) = part else { continue };
            let source = open_at(&part.path, name)?;
            let to = folder.join(name);
            let copied = self.read_file(source, name, &kind, part.sha256, &[], Some(&to))?;
            list(kind, name, copied);
        }
        if !manifest.fits(reach) {
            return Err(Refusal::TooFar.into());
        }
        Ok(manifest)
    }

    /// Reads every file of a scan and compares it with `scan.json`. With `to`,
    /// it also copies exactly the bytes it checked.
    fn check(&self, scan: &Scan, to: Option<&Path>) -> Result<(), ScanError> {
        scan.check_names()?;
        scan.check_sizes()?;
        let mut reach = 0.0_f64;
        for file in scan.files() {
            let source = open(&scan.folder, &file.name)?;
            let to = to.map(|folder| folder.join(&file.name));
            let recordings = &scan.manifest().recordings;
            let (name, kind, hash) = (&file.name, &file.kind, file.sha256);
            let copied = self.read_file(source, name, kind, hash, recordings, to.as_deref())?;
            let known = !matches!(file.kind, Kind::Unknown(_));
            if known && copied.measured.count as u64 != file.count {
                return Err(Refusal::WrongCount(shown(&file.name)).into());
            }
            reach = reach.max(copied.measured.reach);
        }
        if !scan.manifest().fits(reach) {
            return Err(Refusal::TooFar.into());
        }
        Ok(())
    }

    /// Checks the content of one file while copying and hashing it.
    fn read_file(
        &self,
        (source, bytes): (File, u64),
        name: &str,
        kind: &Kind,
        sha256: FileHash,
        recordings: &[Recording],
        to: Option<&Path>,
    ) -> Result<Copied, ScanError> {
        if bytes > most_bytes(kind) {
            return Err(Refusal::TooLarge(shown(name)).into());
        }
        let out = to.map(|path| self.disk.create_file(path)).transpose();
        let copier = Copier {
            source: source.take(bytes),
            hasher: Sha256::new(),
            out: out.map_err(ScanError::Write)?,
            disk: &*self.disk,
            failed: None,
        };
        let mut reader = BufReader::with_capacity(BUFFER, copier);
        let result = content::check(kind, &mut reader, bytes, recordings);
        // Read on after bad content: damage explains it better.
        let rest = io::copy(&mut reader, &mut io::sink());
        let copier = reader.into_inner();
        if let Some(error) = copier.failed {
            return Err(ScanError::Write(error));
        }
        rest.map_err(ScanError::Read)?;
        if FileHash::from_bytes(copier.hasher.finalize().into()) != sha256 {
            return Err(Refusal::WrongHash(shown(name)).into());
        }
        let measured = result.map_err(|problem| problem.in_file(name))?;
        if let Some(path) = to {
            drop(copier.out);
            self.disk.sync_file(path).map_err(ScanError::Write)?;
        }
        let measured = measured.unwrap_or(Measured {
            count: 0,
            reach: 0.0,
        });
        Ok(Copied {
            bytes,
            sha256,
            measured,
        })
    }

    fn write_file(&self, path: &Path, text: &[u8]) -> Result<(), ScanError> {
        let write = || {
            let mut file = self.disk.create_file(path)?;
            self.disk.write(&mut file, text)?;
            drop(file);
            self.disk.sync_file(path)
        };
        write().map_err(ScanError::Write)
    }

    /// Lets `fill` put files into a new folder, completes it and moves it into
    /// place in one step. When anything fails before that step, the room is as
    /// it was.
    fn save(
        &self,
        fill: impl FnOnce(&Path) -> Result<Draft, ScanError>,
    ) -> Result<Scan, ScanError> {
        let unfinished = self.folder.join(UNFINISHED);
        // Left behind when the app or the PC stopped during a save.
        self.disk
            .remove_folder(&unfinished)
            .map_err(ScanError::Write)?;
        let place = || -> Result<Scan, ScanError> {
            self.disk
                .create_folder(&unfinished)
                .map_err(ScanError::Write)?;
            let Draft {
                text,
                contents,
                checked,
            } = fill(&unfinished)?;
            self.write_file(&unfinished.join(SCAN_FILE), &text)?;
            let id = FileHash::from_bytes(Sha256::digest(&text).into());
            self.write_file(&unfinished.join(SEAL_FILE), seal(contents, &id).as_bytes())?;
            self.disk
                .sync_folder(&unfinished)
                .map_err(ScanError::Write)?;
            let folder = self.folder.join(folder_name(checked.manifest.version));
            self.disk
                .rename(&unfinished, &folder)
                .map_err(ScanError::Write)?;
            Ok(Scan {
                folder,
                text,
                id,
                contents,
                checked,
            })
        };
        let scan = place().inspect_err(|_| {
            // If this fails too, the next save tries again.
            let _ = self.disk.remove_folder(&unfinished);
        })?;
        let version = scan.manifest().version;
        let confirmed = self.disk.sync_folder(&self.folder);
        confirmed.map_err(|error| ScanError::NotConfirmed { version, error })?;
        Ok(scan)
    }

    /// Only one save at a time. The system releases the lock even when the
    /// app is stopped.
    fn lock(&self) -> Result<File, ScanError> {
        let mut options = OpenOptions::new();
        let options = options.write(true).create(true).truncate(false);
        let file = options
            .open(self.folder.join(LOCK))
            .map_err(ScanError::Write)?;
        match file.try_lock().map_err(io::Error::from) {
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Err(ScanError::Busy),
            result => result.map(|()| file).map_err(ScanError::Write),
        }
    }
}

/// One checked file.
struct Copied {
    bytes: u64,
    sha256: FileHash,
    measured: Measured,
}

/// Hashes and copies what is read through it.
struct Copier<'a> {
    source: io::Take<File>,
    hasher: Sha256,
    out: Option<File>,
    disk: &'a dyn Disk,
    /// Why writing failed. Reading stops then.
    failed: Option<io::Error>,
}

impl Read for Copier<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.failed.is_some() {
            return Ok(0);
        }
        let length = self.source.read(buffer)?;
        let bytes = buffer.get(..length).unwrap_or_default();
        self.hasher.update(bytes);
        if let Some(out) = &mut self.out
            && length > 0
        {
            self.failed = self.disk.write(out, bytes).err();
        }
        Ok(length)
    }
}

/// Whether to save a version (`true`) or keep the one that is there
/// (`false`). `held` is sorted. `same` says whether the room has this very
/// version with this very content.
///
/// The decision itself is the kernel's proved rule for one object. Here the
/// object is the version that was offered, if the room has it, and otherwise
/// the newest one.
fn is_new(held: &[u64], offered: u64, same: bool) -> Result<bool, Refusal> {
    let newest = held.last().copied();
    let compared = if held.contains(&offered) {
        Some(offered)
    } else {
        newest
    };
    let slot = compared.map_or(Slot::Vacant, |revision| Slot::Live { revision });
    match slot_upsert(slot, offered, same).decision {
        Decision::Apply => Ok(true),
        Decision::Duplicate => Ok(false),
        Decision::Stale => Err(Refusal::Older {
            offered,
            newest: newest.unwrap_or(offered),
        }),
        // Scans have no tombstones, so the last two do not happen.
        Decision::Conflict | Decision::Tombstoned | Decision::Missing => {
            Err(Refusal::Conflict { version: offered })
        }
    }
}

fn folder_name(version: u64) -> String {
    format!("v{version}")
}

/// The version of a folder, if it is spelled as [`folder_name`] does.
fn version_of(name: &str) -> Option<u64> {
    let version = name.strip_prefix('v')?.parse().ok()?;
    (version > 0 && folder_name(version) == name).then_some(version)
}

/// Opens a file of a scan folder and gives its size.
fn open(folder: &Path, name: &str) -> Result<(File, u64), ScanError> {
    open_at(&folder.join(name), name)
}

/// Opens a file, but no link, folder or device.
fn open_at(path: &Path, name: &str) -> Result<(File, u64), ScanError> {
    let kind = match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(Refusal::Missing(shown(name)).into());
        }
        found => found.map_err(ScanError::Read)?.file_type(),
    };
    if !kind.is_file() {
        return Err(Refusal::NotAFile(shown(name)).into());
    }
    let file = File::open(path).map_err(ScanError::Read)?;
    let bytes = file.metadata().map_err(ScanError::Read)?.len();
    Ok((file, bytes))
}

/// Reads a whole small file.
fn read_small(folder: &Path, name: &str, limit: u64) -> Result<Vec<u8>, ScanError> {
    let (file, bytes) = open(folder, name)?;
    if bytes > limit {
        return Err(Refusal::TooLarge(shown(name)).into());
    }
    let mut text = Vec::new();
    file.take(limit)
        .read_to_end(&mut text)
        .map_err(ScanError::Read)?;
    Ok(text)
}

#[cfg(test)]
#[path = "../tests/unit/mod.rs"]
mod tests;
