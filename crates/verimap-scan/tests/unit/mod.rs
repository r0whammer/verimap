//! Whole saves into a room. Part of the crate's unit tests, so that a save
//! can be stopped at every step.

mod damaged;
mod interrupted;
mod properties;

use std::collections::BTreeMap;

use interrupted::QuickDisk;

use super::*;
use crate::made_up::{Folder, build, hash, room};

/// Everything in a folder, except the lock. Links are not followed.
type Snapshot = BTreeMap<PathBuf, Option<Vec<u8>>>;

fn snapshot(folder: &Path) -> Snapshot {
    let mut found = Snapshot::new();
    let mut open = vec![folder.to_owned()];
    while let Some(next) = open.pop() {
        for entry in fs::read_dir(&next).unwrap() {
            let entry = entry.unwrap();
            let (path, kind) = (entry.path(), entry.file_type().unwrap());
            let name = path.strip_prefix(folder).unwrap().to_owned();
            if name == Path::new(LOCK) {
                continue;
            }
            found.insert(name, kind.is_file().then(|| fs::read(&path).unwrap()));
            if kind.is_dir() {
                open.push(path);
            }
        }
    }
    found
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir(to).unwrap();
    for (name, content) in snapshot(from) {
        match content {
            Some(bytes) => fs::write(to.join(name), bytes).unwrap(),
            None => fs::create_dir(to.join(name)).unwrap(),
        }
    }
}

/// Changes `scan.json` and seals it again, as a wrong tool could.
fn rewrite(folder: &Path, change: impl FnOnce(&mut Manifest)) {
    let mut manifest = Scan::read(folder).unwrap().manifest().clone();
    change(&mut manifest);
    write_text(folder, &manifest.text().unwrap());
}

fn write_text(folder: &Path, text: &[u8]) {
    fs::write(folder.join(SCAN_FILE), text).unwrap();
    let seal = seal(Contents::Full, &hash(text));
    fs::write(folder.join(SEAL_FILE), seal).unwrap();
}

/// Turns a full scan folder into a phone copy.
fn make_phone_copy(folder: &Path) {
    let scan = Scan::read(folder).unwrap();
    fs::remove_file(folder.join("splats.ply")).unwrap();
    let seal = seal(Contents::Phone, &scan.id);
    fs::write(folder.join(SEAL_FILE), seal).unwrap();
}

/// A PC with three versions of a room, and a phone that only has the second.
struct Devices {
    temp: Folder,
    pc: RoomScans,
    phone: RoomScans,
}

impl Devices {
    fn new() -> Self {
        let temp = Folder::new();
        let open = |name| {
            let folder = temp.path().join(name);
            RoomScans::with_disk(&folder, room(), Box::new(QuickDisk)).unwrap()
        };
        let (pc, phone) = (open("pc"), open("phone"));
        for number in 1..=3 {
            pc.add(&build(temp.path(), number)).unwrap();
        }
        phone.accept(&pc.folder.join("v2")).unwrap();
        Self { temp, pc, phone }
    }

    /// A copy of a version of the PC, to be changed by a test.
    fn offer(&self, version: u64) -> PathBuf {
        let offer = self.temp.path().join("offer");
        let _ = fs::remove_dir_all(&offer);
        copy_folder(&self.pc.folder.join(folder_name(version)), &offer);
        offer
    }

    /// A build that no version has yet.
    fn build(&self) -> Build {
        build(self.temp.path(), 5)
    }
}

fn refusal(result: Result<impl std::fmt::Debug, ScanError>) -> Refusal {
    match result {
        Err(ScanError::Refused(refusal)) => refusal,
        other => panic!("not refused: {other:?}"),
    }
}

fn new(saved: Result<Saved, ScanError>) -> Scan {
    match saved {
        Ok(Saved::New(scan)) => scan,
        other => panic!("not new: {other:?}"),
    }
}

#[test]
fn a_build_becomes_the_next_version_on_the_real_disk() {
    let temp = Folder::new();
    let folder = temp.path().join("room");
    let scans = RoomScans::open(&folder, room()).unwrap();
    assert!(scans.versions().unwrap().is_empty());

    let first = scans.add(&build(temp.path(), 1)).unwrap();
    let before = snapshot(&folder);
    let wanted = build(temp.path(), 2);
    let second = scans.add(&wanted).unwrap();
    assert_eq!(
        (first.manifest().version, second.manifest().version),
        (1, 2)
    );
    assert_ne!(first.id(), second.id());

    // Opened again, as after a restart.
    let scans = RoomScans::open(&folder, room()).unwrap();
    assert_eq!(scans.versions().unwrap(), [1, 2]);
    assert_eq!(scans.load(2).unwrap(), second);
    assert_eq!(scans.verify(1).unwrap(), first);
    assert_eq!(scans.confirm(1).unwrap(), first);
    // The first version is still there, byte for byte.
    let after = snapshot(&folder);
    let kept = |(name, content)| after.get(name) == Some(content);
    assert!(before.iter().all(kept));
    assert!(!folder.join(UNFINISHED).exists());

    let manifest = second.manifest();
    let counts = manifest.files.iter().map(|file| (&*file.name, file.count));
    let expected = [
        ("camera-path.json", 3),
        ("splats.ply", 8),
        ("splats-phone.ply", 3),
        ("walking-surface.ply", 1),
    ];
    assert!(counts.eq(expected));
    assert_eq!((manifest.scale, manifest.up), (wanted.scale, wanted.up));
    assert_eq!(manifest.recordings, wanted.recordings);
    assert_eq!(manifest.tools, wanted.tools);
    let splats = folder.join("v2").join("splats.ply");
    assert_eq!(second.path(&Kind::Splats), Some(splats));
    assert_eq!(second.contents(), Contents::Full);
    assert!(second.not_understood().is_empty());
}

#[test]
fn what_is_not_known_stays_unknown() {
    let temp = Folder::new();
    let scans = RoomScans::open(&temp.path().join("room"), room()).unwrap();
    let bare = Build {
        phone_splats: None,
        walking_surface: None,
        camera_path: None,
        scale: None,
        up: None,
        recordings: vec![],
        tools: vec![],
        ..build(temp.path(), 1)
    };
    let scan = scans.add(&bare).unwrap();
    assert_eq!(scans.verify(1).unwrap(), scan);
    let text = String::from_utf8(scan.text.clone()).unwrap();
    assert!(text.contains("\"scale\": null"), "{text}");
    assert!(text.contains("\"up\": null"), "{text}");
    assert_eq!(scan.manifest().files.len(), 1);
    assert_eq!(scan.path(&Kind::WalkingSurface), None);
}

#[test]
fn a_scan_moves_between_devices_unchanged() {
    let devices = Devices::new();
    let offer = devices.offer(3);
    let scan = new(devices.phone.accept(&offer));
    assert_eq!(devices.phone.versions().unwrap(), [2, 3]);
    assert_eq!(scan, devices.phone.load(3).unwrap());
    assert_eq!(scan.id(), devices.pc.load(3).unwrap().id());
    let saved = snapshot(&devices.phone.folder.join("v3"));
    assert_eq!(snapshot(&offer), saved);

    // Sent again: nothing changes, and the saved one was checked.
    let before = snapshot(&devices.phone.folder);
    let again = devices.phone.accept(&offer).unwrap();
    assert_eq!(again, Saved::Already(scan));
    assert_eq!(snapshot(&devices.phone.folder), before);
}

#[test]
fn a_phone_copy_has_the_same_identity_without_the_full_data() {
    let devices = Devices::new();
    let offer = devices.offer(3);
    make_phone_copy(&offer);
    let scan = new(devices.phone.accept(&offer));
    assert_eq!(scan.contents(), Contents::Phone);
    assert_eq!(scan.id(), devices.pc.load(3).unwrap().id());
    assert_eq!(scan.path(&Kind::Splats), None);
    assert!(scan.path(&Kind::PhoneSplats).unwrap().is_file());
    assert_eq!(devices.phone.verify(3).unwrap(), scan);
    let again = devices.phone.accept(&offer).unwrap();
    assert_eq!(again, Saved::Already(scan));

    // The full scan is not "already saved" when only the copy is there.
    let error = refusal(devices.phone.accept(&devices.offer(3)));
    assert_eq!(error, Refusal::OtherCopy { version: 3 });
    let kept = devices.phone.load(3).unwrap();
    assert_eq!(kept.contents(), Contents::Phone);
}

#[test]
fn additions_of_a_newer_minor_version_are_kept() {
    let devices = Devices::new();
    let offer = devices.offer(3);
    fs::write(offer.join("hidden.bin"), "later").unwrap();
    rewrite(&offer, |manifest| {
        manifest.minor = 4;
        manifest.files.push(FileEntry {
            kind: Kind::Unknown("hidden_parts".into()),
            name: "hidden.bin".into(),
            count: 99,
            bytes: 5,
            sha256: hash(b"later"),
        });
    });
    let text = fs::read_to_string(offer.join(SCAN_FILE)).unwrap();
    let text = text.replace("\"room\"", "\"score\": 0.5, \"room\"");
    write_text(&offer, text.as_bytes());

    let scan = new(devices.phone.accept(&offer));
    assert_eq!(scan.not_understood(), ["\"score\"", "\"hidden_parts\""]);
    let saved = snapshot(&devices.phone.folder.join("v3"));
    assert_eq!(snapshot(&offer), saved);

    // It is still checked.
    fs::write(offer.join("hidden.bin"), "loter").unwrap();
    rewrite(&offer, |manifest| manifest.version = 4);
    let error = refusal(devices.phone.accept(&offer));
    assert_eq!(error, Refusal::WrongHash("\"hidden.bin\"".into()));
}

#[test]
fn only_one_save_runs_at_a_time() {
    let devices = Devices::new();
    let before = snapshot(&devices.phone.folder);
    let lock = devices.phone.lock().unwrap();
    let other = RoomScans::open(&devices.phone.folder, room()).unwrap();
    let offer = devices.offer(3);
    assert!(matches!(other.accept(&offer), Err(ScanError::Busy)));
    let build = devices.build();
    assert!(matches!(other.add(&build), Err(ScanError::Busy)));
    // Reading does not have to wait.
    assert!(other.verify(2).is_ok());
    assert_eq!(snapshot(&devices.phone.folder), before);
    drop(lock);
    new(other.accept(&offer));
}

#[test]
fn a_lock_that_cannot_be_made_is_not_a_busy_room() {
    let devices = Devices::new();
    let lock = devices.phone.folder.join(LOCK);
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    let result = devices.phone.accept(&devices.offer(3));
    assert!(matches!(result, Err(ScanError::Write(_))));
}

#[test]
fn a_part_that_cannot_be_read_is_not_called_missing() {
    let devices = Devices::new();
    let mut build = devices.build();
    build.splats.path = PathBuf::from("no\0path");
    let before = snapshot(&devices.phone.folder);
    let result = devices.phone.add(&build);
    assert!(matches!(result, Err(ScanError::Read(_))));
    assert_eq!(snapshot(&devices.phone.folder), before);
}

#[test]
fn a_room_needs_a_place() {
    let temp = Folder::new();
    let nowhere = temp.path().join("none").join("room");
    let result = RoomScans::open(&nowhere, room());
    assert!(matches!(result, Err(ScanError::Write(_))));
    let result = RoomScans::open(Path::new(""), room());
    assert!(matches!(result, Err(ScanError::Read(_))));
    let gone = temp.path().join("room");
    let scans = RoomScans::open(&gone, room()).unwrap();
    fs::remove_dir(&gone).unwrap();
    assert!(matches!(scans.versions(), Err(ScanError::Read(_))));
}

#[test]
fn only_exact_folder_names_are_versions() {
    for (name, version) in [("v1", 1), ("v18446744073709551615", u64::MAX)] {
        assert_eq!(version_of(name), Some(version));
    }
    for name in [
        "v0",
        "v01",
        "v+1",
        "v-1",
        "v1 ",
        "V1",
        "1",
        "v",
        "v18446744073709551616",
        UNFINISHED,
        LOCK,
    ] {
        assert_eq!(version_of(name), None, "{name}");
    }
}
