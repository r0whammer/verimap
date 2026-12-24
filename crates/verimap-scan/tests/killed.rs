//! Kills a program again and again while it saves scans.
//!
//! The unit tests stop a save at every step on a pretended disk. This one
//! uses real processes and the real disk, but cannot choose the step.
#![allow(clippy::unwrap_used)]

use std::{
    env,
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::Duration,
};

use verimap_scan::*;

#[path = "made_up/mod.rs"]
mod made_up;

const FOLDER: &str = "VERIMAP_SCAN_KILLED_FOLDER";

/// About 2 MB, so that most of the time goes into writing it.
fn large_build(folder: &Path) -> Build {
    let splats: Vec<_> = (0..8_000_u16)
        .map(|x| made_up::splat(45, f32::from(x)))
        .collect();
    let bytes = made_up::ply(&made_up::splat_names(45), &splats);
    Build {
        splats: made_up::part(folder, "large.ply", &bytes),
        ..made_up::build(folder, 1)
    }
}

#[test]
fn a_killed_save_leaves_only_complete_scans() {
    if let Some(folder) = env::var_os(FOLDER) {
        // The program to be killed.
        let folder = Path::new(&folder);
        let scans = RoomScans::open(&folder.join("room"), made_up::room()).unwrap();
        // In the folder of the parent: this process cannot tidy up.
        let build = large_build(folder);
        loop {
            scans.add(&build).unwrap();
        }
    }
    let temp = made_up::Folder::new();
    let scans = RoomScans::open(&temp.path().join("room"), made_up::room()).unwrap();
    let mut left_behind = 0;
    for round in 0..15 {
        let before = scans.versions().unwrap().len();
        let mut child = Command::new(env::current_exe().unwrap())
            .args(["--exact", "a_killed_save_leaves_only_complete_scans"])
            .env(FOLDER, temp.path())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        // Wait until it saves, and then a little longer each time.
        while scans.versions().unwrap().len() == before {
            assert!(child.try_wait().unwrap().is_none(), "it stopped by itself");
            sleep(Duration::from_millis(1));
        }
        sleep(Duration::from_millis(round * 3));
        child.kill().unwrap();
        child.wait().unwrap();

        left_behind += u32::from(temp.path().join("room").join("unfinished").exists());
        let versions = scans.versions().unwrap();
        let expected: Vec<u64> = (1..=versions.len() as u64).collect();
        assert_eq!(versions, expected);
        for version in versions.into_iter().skip(before) {
            scans.verify(version).unwrap();
        }
    }
    // Otherwise the test missed every save.
    assert!(left_behind > 0);
    let next = scans.versions().unwrap().len() as u64 + 1;
    let scan = scans.add(&made_up::build(temp.path(), 1)).unwrap();
    assert_eq!(scan.manifest().version, next);
    assert!(!temp.path().join("room").join("unfinished").exists());
}
