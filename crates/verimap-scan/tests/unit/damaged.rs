//! An example for every refusal. Each must leave the saved scans exactly as
//! they were.

use std::collections::BTreeSet;

use super::*;
use crate::made_up::{part, ply, splat, splat_names};

/// The name of a refusal. A new one does not compile until it is listed here.
/// Then count it in `ALL`, which asks for an example.
fn name(refusal: &Refusal) -> &'static str {
    match refusal {
        Refusal::NotAScan => "NotAScan",
        Refusal::UnknownFormat { .. } => "UnknownFormat",
        Refusal::Unreadable(_) => "Unreadable",
        Refusal::UnknownField(_) => "UnknownField",
        Refusal::BrokenSeal => "BrokenSeal",
        Refusal::BadFact(_) => "BadFact",
        Refusal::UnsafeName(_) => "UnsafeName",
        Refusal::ListedTwice(_) => "ListedTwice",
        Refusal::NoSplats => "NoSplats",
        Refusal::NoPhoneVersion => "NoPhoneVersion",
        Refusal::TooLarge(_) => "TooLarge",
        Refusal::Missing(_) => "Missing",
        Refusal::NotListed(_) => "NotListed",
        Refusal::NotAFile(_) => "NotAFile",
        Refusal::WrongSize(_) => "WrongSize",
        Refusal::WrongHash(_) => "WrongHash",
        Refusal::WrongCount(_) => "WrongCount",
        Refusal::BadContent { .. } => "BadContent",
        Refusal::TooFar => "TooFar",
        Refusal::OtherRoom => "OtherRoom",
        Refusal::OtherVersion { .. } => "OtherVersion",
        Refusal::Older { .. } => "Older",
        Refusal::Conflict { .. } => "Conflict",
        Refusal::OtherCopy { .. } => "OtherCopy",
        Refusal::SavedIsDamaged { .. } => "SavedIsDamaged",
        Refusal::NoSuchVersion { .. } => "NoSuchVersion",
        Refusal::NoVersionLeft => "NoVersionLeft",
    }
}

const ALL: usize = 27;

fn edit(file: &Path, from: &str, to: &str) {
    let text = fs::read_to_string(file).unwrap();
    assert!(text.contains(from), "{from}");
    fs::write(file, text.replacen(from, to, 1)).unwrap();
}

/// Edits `scan.json` and seals it again.
fn edit_scan(folder: &Path, from: &str, to: &str) {
    let file = folder.join(SCAN_FILE);
    edit(&file, from, to);
    write_text(folder, &fs::read(file).unwrap());
}

/// Replaces a file and describes the new one correctly, but not its count.
fn replace(folder: &Path, name: &str, bytes: &[u8]) {
    fs::write(folder.join(name), bytes).unwrap();
    rewrite(folder, |manifest| {
        let mut files = manifest.files.iter_mut();
        let file = files.find(|file| file.name == name).unwrap();
        file.bytes = bytes.len() as u64;
        file.sha256 = hash(bytes);
    });
}

/// Overwrites the end of the 3D data.
fn damage_end(folder: &Path, end: &[u8]) {
    let file = folder.join("splats.ply");
    let mut bytes = fs::read(&file).unwrap();
    let start = bytes.len() - end.len();
    bytes[start..].copy_from_slice(end);
    fs::write(file, bytes).unwrap();
}

fn remove(folder: &Path, name: &str) {
    fs::remove_file(folder.join(name)).unwrap();
}

/// A link to something outside of the scan.
#[cfg(unix)]
fn link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// A link to the folder of the target. On Windows, links to files need extra
/// rights, but junctions do not.
#[cfg(windows)]
fn link(target: &Path, link: &Path) {
    let mut command = std::process::Command::new("cmd");
    let command = command.args(["/C", "mklink", "/J"]);
    let command = command.arg(link).arg(target.parent().unwrap());
    assert!(command.output().unwrap().status.success());
}

/// The refusal, a part of its message, and a change to a scan folder with
/// version 3 that causes it.
type Offer = (&'static str, &'static str, fn(&Path));

const OFFERS: &[Offer] = &[
    ("NotAScan", "not a VeriMap scan", |scan| {
        remove(scan, SCAN_FILE);
    }),
    ("NotAScan", "not a VeriMap scan", |scan| {
        write_text(scan, b"{\"format\": \"photo-album\"}");
    }),
    (
        "UnknownFormat",
        "version 2 of the scan format, and this app only knows version 1. Update",
        |scan| {
            edit(&scan.join(SCAN_FILE), "\"major\": 1", "\"major\": 2");
            remove(scan, SEAL_FILE);
        },
    ),
    ("Unreadable", "cannot be understood", |scan| {
        write_text(scan, b"{\"format\"");
    }),
    ("Unreadable", "duplicate field `version`", |scan| {
        edit_scan(scan, "\"version\": 3", "\"version\": 3, \"version\": 4");
    }),
    ("UnknownField", "unknown entry \"color\"", |scan| {
        edit_scan(scan, "\"room\"", "\"color\": 1, \"room\"");
    }),
    ("BrokenSeal", "do not belong together", |scan| {
        edit(&scan.join(SCAN_FILE), "0.5", "0.6");
    }),
    ("BrokenSeal", "do not belong together", |scan| {
        remove(scan, SEAL_FILE);
    }),
    ("BrokenSeal", "do not belong together", |scan| {
        edit(&scan.join(SEAL_FILE), "full", "some");
    }),
    ("BrokenSeal", "do not belong together", |scan| {
        edit(&scan.join(SEAL_FILE), "full", &"full ".repeat(30));
    }),
    ("BadFact", "size of the scan is not usable", |scan| {
        edit_scan(scan, "0.5", "-0.5");
    }),
    ("BadFact", "not smaller than the full one", |scan| {
        rewrite(scan, |manifest| manifest.files[2].count = 1000);
    }),
    (
        "UnsafeName",
        "\"..\\\\..\\\\splats.ply\" is not allowed",
        |scan| {
            edit_scan(scan, "\"splats.ply\"", "\"..\\\\..\\\\splats.ply\"");
        },
    ),
    ("UnsafeName", "\"Splats.ply\" is not allowed", |scan| {
        fs::rename(scan.join("splats.ply"), scan.join("Splats.ply")).unwrap();
        edit_scan(scan, "\"splats.ply\"", "\"Splats.ply\"");
    }),
    ("ListedTwice", "\"splats.ply\" is listed twice", |scan| {
        edit_scan(scan, "\"splats-phone.ply\"", "\"splats.ply\"");
    }),
    ("NoSplats", "no 3D data", |scan| {
        remove(scan, "splats.ply");
        rewrite(scan, |manifest| drop(manifest.files.remove(1)));
    }),
    ("NoPhoneVersion", "no smaller version for", |scan| {
        remove(scan, "splats-phone.ply");
        rewrite(scan, |manifest| drop(manifest.files.remove(2)));
        make_phone_copy(scan);
    }),
    ("TooLarge", "\"scan.json\" is too large", |scan| {
        let spaces = " ".repeat(256 * 1024 + 1);
        fs::write(scan.join(SCAN_FILE), spaces).unwrap();
    }),
    ("TooLarge", "\"camera-path.json\" is too large", |scan| {
        rewrite(scan, |manifest| manifest.files[0].bytes = 1 << 40);
    }),
    ("Missing", "\"walking-surface.ply\" is missing", |scan| {
        remove(scan, "walking-surface.ply");
    }),
    ("Missing", "\"splats.ply\" is missing", |scan| {
        remove(scan, "splats.ply");
    }),
    ("NotListed", "\"notes.txt\" is in the folder but", |scan| {
        fs::write(scan.join("notes.txt"), "").unwrap();
    }),
    ("NotListed", "\"SPLATS.ply\" is in the folder but", |scan| {
        fs::rename(scan.join("splats.ply"), scan.join("SPLATS.ply")).unwrap();
    }),
    ("NotListed", "\"more\" is in the folder but", |scan| {
        fs::create_dir(scan.join("more")).unwrap();
    }),
    // A phone copy that brings the full data anyway.
    ("NotListed", "\"splats.ply\" is in the folder but", |scan| {
        make_phone_copy(scan);
        fs::write(scan.join("splats.ply"), "").unwrap();
    }),
    ("NotAFile", "\"splats.ply\" is a link or a folder", |scan| {
        remove(scan, "splats.ply");
        link(&scan.with_file_name("a.ply"), &scan.join("splats.ply"));
    }),
    ("NotAFile", "\"splats.ply\" is a link or a folder", |scan| {
        remove(scan, "splats.ply");
        fs::create_dir(scan.join("splats.ply")).unwrap();
    }),
    ("NotAFile", "\"scan.json\" is a link or a folder", |scan| {
        remove(scan, SCAN_FILE);
        fs::create_dir(scan.join(SCAN_FILE)).unwrap();
    }),
    ("WrongSize", "the size of \"splats.ply\" is wrong", |scan| {
        let mut bytes = fs::read(scan.join("splats.ply")).unwrap();
        bytes.push(0);
        fs::write(scan.join("splats.ply"), bytes).unwrap();
    }),
    ("WrongHash", "\"splats.ply\" is damaged or was", |scan| {
        damage_end(scan, &0.5_f32.to_le_bytes());
    }),
    // The damage also makes a number unusable. It is still damage.
    ("WrongHash", "\"splats.ply\" is damaged or was", |scan| {
        damage_end(scan, &f32::NAN.to_le_bytes());
    }),
    (
        "WrongCount",
        "\"splats.ply\" does not hold as much",
        |scan| {
            rewrite(scan, |manifest| manifest.files[1].count = 9);
        },
    ),
    (
        "BadContent",
        "\"splats.ply\": splat 1 has a value that is not a number",
        |scan| {
            let splats = [splat(45, f32::NAN), splat(45, 0.0)];
            replace(scan, "splats.ply", &ply(&splat_names(45), &splats));
        },
    ),
    (
        "BadContent",
        "\"camera-path.json\": it belongs to a recording that",
        |scan| rewrite(scan, |manifest| manifest.recordings.clear()),
    ),
    (
        "BadContent",
        "\"walking-surface.ply\": it is not a binary",
        |scan| replace(scan, "walking-surface.ply", b"solid room\n"),
    ),
    ("TooFar", "farther than 100 km", |scan| {
        edit_scan(scan, "0.5", "500000.0");
    }),
    ("OtherRoom", "belongs to another room", |scan| {
        let other = RoomId::from_bytes([8; 16]);
        rewrite(scan, |manifest| manifest.room = other);
    }),
];

/// Everything else that is refused, on a phone that only has version 2.
type Attempt = (&'static str, &'static str, fn(&Devices) -> Refusal);

/// A change to a build that makes it unusable.
fn add(devices: &Devices, change: impl FnOnce(&mut Build)) -> Refusal {
    let mut build = devices.build();
    change(&mut build);
    refusal(devices.phone.add(&build))
}

const ATTEMPTS: &[Attempt] = &[
    (
        "Older",
        "it is version 1, and the room already has version 2",
        |devices| refusal(devices.phone.accept(&devices.offer(1))),
    ),
    (
        "Conflict",
        "a different version 2. Nothing was replaced",
        |devices| {
            let offer = devices.offer(3);
            rewrite(&offer, |manifest| manifest.version = 2);
            refusal(devices.phone.accept(&offer))
        },
    ),
    ("OtherCopy", "and the other a phone copy", |devices| {
        let offer = devices.offer(2);
        make_phone_copy(&offer);
        refusal(devices.phone.accept(&offer))
    }),
    ("NoSuchVersion", "the room has no version 7", |devices| {
        refusal(devices.phone.load(7))
    }),
    // The file changed after the tool finished.
    ("WrongHash", "\"splats.ply\" is damaged or was", |devices| {
        add(devices, |build| build.splats.sha256 = hash(b"before"))
    }),
    ("Missing", "\"splats-phone.ply\" is missing", |devices| {
        add(devices, |build| {
            remove(devices.temp.path(), "b.ply");
            assert!(build.phone_splats.is_some());
        })
    }),
    (
        "TooLarge",
        "\"walking-surface.ply\" is too large",
        |devices| {
            add(devices, |build| {
                let surface = &build.walking_surface.as_ref().unwrap().path;
                let file = fs::OpenOptions::new().write(true).open(surface).unwrap();
                file.set_len(80_000_001).unwrap();
            })
        },
    ),
    ("BadFact", "direction up is not usable", |devices| {
        add(devices, |build| {
            build.up.as_mut().unwrap().direction = [f64::NAN; 3];
        })
    }),
    ("BadFact", "not smaller than the full one", |devices| {
        add(devices, |build| {
            build.phone_splats = Some(build.splats.clone());
        })
    }),
    (
        "BadContent",
        "\"camera-path.json\": it has no known camera",
        |devices| {
            add(devices, |build| {
                build.camera_path.as_mut().unwrap().paths.clear();
            })
        },
    ),
    ("BadContent", "\"splats.ply\": it is not a", |devices| {
        add(devices, |build| {
            build.splats = part(devices.temp.path(), "d.ply", b"no scan\n");
        })
    }),
    ("TooFar", "farther than 100 km", |devices| {
        add(devices, |build| {
            build.scale.as_mut().unwrap().metres_per_unit = 1e5;
        })
    }),
];

#[test]
fn every_refusal_leaves_the_saved_scans_unchanged() {
    let devices = Devices::new();
    let room = &devices.phone.folder;
    let before = snapshot(room);
    let mut seen = BTreeSet::new();
    let mut check = |expected: &'static str, text: &str, refusal: Refusal| {
        assert_eq!(name(&refusal), expected, "{refusal}");
        assert!(refusal.to_string().contains(text), "{refusal}");
        assert!(snapshot(room) == before, "{refusal} changed the room");
        seen.insert(expected);
    };
    for (expected, text, damage) in OFFERS {
        let offer = devices.offer(3);
        damage(&offer);
        let offered = snapshot(&offer);
        check(expected, text, refusal(devices.phone.accept(&offer)));
        assert!(snapshot(&offer) == offered, "{expected} changed the offer");
    }
    for (expected, text, attempt) in ATTEMPTS {
        check(expected, text, attempt(&devices));
    }
    assert!(devices.phone.verify(2).is_ok());
    // The tests below have these. Their rooms are damaged or full before.
    let elsewhere = ["NoVersionLeft", "OtherVersion", "SavedIsDamaged"];
    assert!(elsewhere.iter().all(|name| !seen.contains(name)));
    assert_eq!(seen.len(), ALL - elsewhere.len(), "{seen:?}");
}

#[test]
fn a_damaged_saved_scan_is_reported_and_never_replaced() {
    let devices = Devices::new();
    let phone = &devices.phone;
    let v2 = phone.folder.join("v2");
    let offer = devices.offer(2);
    let is_damaged = Refusal::SavedIsDamaged { version: 2 };
    let text = "version 2 is already saved, but damaged";
    assert_eq!(is_damaged.to_string(), text);

    // Damage that only reading everything finds.
    damage_end(&v2, &[1]);
    let before = snapshot(&phone.folder);
    assert!(phone.load(2).is_ok());
    assert_eq!(name(&refusal(phone.verify(2))), "WrongHash");
    assert_eq!(refusal(phone.accept(&offer)), is_damaged);
    assert!(snapshot(&phone.folder) == before);

    // Damage that is visible at once.
    fs::write(v2.join("splats.ply"), "").unwrap();
    let before = snapshot(&phone.folder);
    assert_eq!(name(&refusal(phone.load(2))), "WrongSize");
    assert_eq!(refusal(phone.accept(&offer)), is_damaged);
    assert!(snapshot(&phone.folder) == before);

    // A later version can still be saved.
    new(phone.accept(&devices.offer(3)));
}

#[test]
fn a_version_must_be_in_its_own_folder_and_room() {
    let devices = Devices::new();
    let phone = &devices.phone;
    fs::rename(phone.folder.join("v2"), phone.folder.join("v5")).unwrap();
    let error = refusal(phone.load(5));
    assert_eq!(name(&error), "OtherVersion");
    let text = "the folder holds version 2 and not its own";
    assert_eq!(error.to_string(), text);
    let other = RoomId::from_bytes([8; 16]);
    let other = RoomScans::open(&devices.pc.folder, other).unwrap();
    assert_eq!(refusal(other.load(1)), Refusal::OtherRoom);

    // A link is not a version, but its number is taken.
    let target = devices.pc.folder.join("v1").join(SCAN_FILE);
    link(&target, &phone.folder.join("v6"));
    let error = refusal(phone.load(6));
    assert_eq!(error, Refusal::NoSuchVersion { version: 6 });
    assert_eq!(phone.versions().unwrap(), [5, 6]);
}

#[test]
fn version_numbers_never_start_again() {
    let devices = Devices::new();
    let phone = &devices.phone;
    let offer = devices.offer(3);
    rewrite(&offer, |manifest| manifest.version = u64::MAX);
    new(phone.accept(&offer));
    let before = snapshot(&phone.folder);
    let error = refusal(phone.add(&devices.build()));
    assert_eq!(name(&error), "NoVersionLeft");
    assert_eq!(error.to_string(), "there is no higher version number left");
    let error = refusal(phone.accept(&devices.offer(3)));
    let (offered, newest) = (3, u64::MAX);
    assert_eq!(error, Refusal::Older { offered, newest });
    assert!(snapshot(&phone.folder) == before);
}
