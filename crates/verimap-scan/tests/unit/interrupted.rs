//! Saves that are stopped at every step.

use std::sync::{Arc, Mutex};

use super::*;

/// Changes the disk but does not wait for it, for tests about other things.
pub(super) struct QuickDisk;

impl Disk for QuickDisk {
    fn sync_file(&self, path: &Path) -> io::Result<()> {
        assert!(path.is_file());
        Ok(())
    }

    fn sync_folder(&self, path: &Path) -> io::Result<()> {
        assert!(path.is_dir());
        Ok(())
    }
}

/// What happens at the chosen step.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fault {
    /// It fails, for example because the disk is full. Later steps work.
    Error,
    /// The app is killed. Nothing happens any more.
    Killed,
    /// The PC loses power. Whatever was not confirmed is lost: content
    /// always, and names as described.
    PowerCut(Names),
}

/// Which unconfirmed names a power cut leaves behind.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Names {
    All,
    None,
    /// The new version is in its place, but unconfirmed names in it are gone.
    OnlyRenamed,
}

const FAULTS: [Fault; 5] = [
    Fault::Error,
    Fault::Killed,
    Fault::PowerCut(Names::All),
    Fault::PowerCut(Names::None),
    Fault::PowerCut(Names::OnlyRenamed),
];

/// A disk with one fault.
#[derive(Clone)]
struct FaultyDisk(Arc<Mutex<State>>);

struct State {
    fault: Fault,
    /// Steps until the fault.
    left: usize,
    stopped: bool,
    /// Files whose content is not confirmed.
    content: Vec<PathBuf>,
    /// New files and folders whose names are not confirmed.
    names: Vec<PathBuf>,
    /// The last rename, if it is not confirmed.
    renamed: Option<(PathBuf, PathBuf)>,
}

impl FaultyDisk {
    fn new(fault: Fault, left: usize) -> Self {
        Self(Arc::new(Mutex::new(State {
            fault,
            left,
            stopped: false,
            content: vec![],
            names: vec![],
            renamed: None,
        })))
    }

    /// Does one step, or fails.
    fn step<T>(&self, work: impl FnOnce(&mut State) -> io::Result<T>) -> io::Result<T> {
        let mut state = self.0.lock().unwrap();
        if state.stopped {
            return Err(io::Error::other("stopped"));
        }
        if state.left == 0 {
            // Only once: after a plain error, later steps work.
            state.left = usize::MAX;
            state.stopped = state.fault != Fault::Error;
            return Err(io::ErrorKind::StorageFull.into());
        }
        state.left -= 1;
        work(&mut state)
    }

    /// Loses what a power cut would lose now.
    fn lose_power(&self) {
        let state = self.0.lock().unwrap();
        let Fault::PowerCut(names) = state.fault else {
            return;
        };
        for path in &state.content {
            let bytes = fs::read(path).unwrap();
            fs::write(path, &bytes[..bytes.len() / 2]).unwrap();
        }
        if names != Names::All {
            for path in state.names.iter().rev() {
                let file = fs::remove_file(path);
                file.or_else(|_| fs::remove_dir_all(path)).unwrap();
            }
        }
        if let (Names::None, Some((from, to))) = (names, &state.renamed) {
            fs::rename(to, from).unwrap();
        }
    }
}

impl Disk for FaultyDisk {
    fn create_folder(&self, path: &Path) -> io::Result<()> {
        self.step(|state| {
            state.names.push(path.to_owned());
            RealDisk.create_folder(path)
        })
    }

    fn create_file(&self, path: &Path) -> io::Result<File> {
        self.step(|state| {
            state.names.push(path.to_owned());
            state.content.push(path.to_owned());
            RealDisk.create_file(path)
        })
    }

    fn write(&self, file: &mut File, bytes: &[u8]) -> io::Result<()> {
        let result = self.step(|_| RealDisk.write(file, bytes));
        if result.is_err() {
            // A full disk still takes the first part.
            let half = &bytes[..bytes.len() / 2];
            RealDisk.write(file, half).unwrap();
        }
        result
    }

    fn sync_file(&self, path: &Path) -> io::Result<()> {
        self.step(|state| {
            state.content.retain(|other| other != path);
            Ok(())
        })
    }

    fn sync_folder(&self, path: &Path) -> io::Result<()> {
        self.step(|state| {
            state.names.retain(|other| other.parent() != Some(path));
            state.renamed.take_if(|(_, to)| to.parent() == Some(path));
            Ok(())
        })
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        self.step(|state| {
            RealDisk.rename(from, to)?;
            // From here on, losing the rename stands for losing the name.
            state.names.retain(|path| path != from);
            for path in state.content.iter_mut().chain(&mut state.names) {
                if let Ok(rest) = path.strip_prefix(from) {
                    *path = to.join(rest);
                }
            }
            state.renamed = Some((from.to_owned(), to.to_owned()));
            Ok(())
        })
    }

    fn remove_folder(&self, path: &Path) -> io::Result<()> {
        self.step(|state| {
            state.content.retain(|other| !other.starts_with(path));
            state.names.retain(|other| !other.starts_with(path));
            RealDisk.remove_folder(path)
        })
    }
}

/// Remove the leftovers, create the folder; create, write and confirm six
/// files; confirm the folder, rename it and confirm that. A file may need
/// more than one write.
const STEPS: usize = 2 + 6 * 3 + 3;

/// Runs `save` with every fault at every step, until a run gets through
/// without meeting its fault. `save` gives the version it saved.
fn stop_everywhere(save: impl Fn(&Devices, &RoomScans) -> Result<u64, ScanError>) {
    let devices = Devices::new();
    for fault in FAULTS {
        let mut steps = 0..100;
        let through = steps.find(|step| stop_at(&devices, &save, fault, *step));
        assert!(through >= Some(STEPS), "{fault:?}: {through:?}");
    }
}

/// Runs `save` with one fault and checks the room afterwards. Returns whether
/// `save` was through before it met the fault.
fn stop_at(
    devices: &Devices,
    save: &impl Fn(&Devices, &RoomScans) -> Result<u64, ScanError>,
    fault: Fault,
    step: usize,
) -> bool {
    let case = format!("{fault:?} at step {step}");
    let clean = snapshot(&devices.phone.folder);
    let folder = devices.temp.path().join("copy");
    let _ = fs::remove_dir_all(&folder);
    copy_folder(&devices.phone.folder, &folder);
    // Something from an earlier interrupted save is in the way.
    fs::create_dir(folder.join(UNFINISHED)).unwrap();
    fs::write(folder.join(UNFINISHED).join("splats.ply"), "half").unwrap();

    let disk = FaultyDisk::new(fault, step);
    let scans = RoomScans::with_disk(&folder, room(), Box::new(disk.clone())).unwrap();
    let result = save(devices, &scans);
    drop(scans);
    disk.lose_power();

    // The next start, with a healthy disk.
    let scans = RoomScans::with_disk(&folder, room(), Box::new(QuickDisk)).unwrap();
    let after = snapshot(&folder);
    for (name, content) in &clean {
        assert!(after.get(name) == Some(content), "{case}: {name:?}");
    }
    let versions = scans.versions().unwrap();
    let there = versions == [2, 3];
    assert!(there || versions == [2], "{case}: {versions:?}");
    if there {
        scans.verify(3).expect(&case);
    }
    match result {
        // It said "saved", so it is, even if the power fails right after.
        Ok(version) => {
            assert!(version == 3 && there, "{case}");
            return true;
        }
        Err(ScanError::NotConfirmed { version, .. }) => {
            assert_eq!(version, 3, "{case}");
            let undone = fault == Fault::PowerCut(Names::None);
            assert!(there || undone, "{case}");
        }
        Err(ScanError::Write(_)) => {
            assert!(!there, "{case}");
            // After a plain error, everything is cleaned up at once. The
            // first step is about what was there before.
            if fault == Fault::Error && step > 0 {
                assert!(after == clean, "{case}");
            }
        }
        Err(error) => panic!("{case}: {error}"),
    }
    // Trying again works, and leaves nothing behind.
    let again = if there {
        scans.confirm(3).map(|scan| scan.manifest().version)
    } else {
        save(devices, &scans)
    };
    assert_eq!(again.unwrap(), 3, "{case}");
    assert_eq!(scans.versions().unwrap(), [2, 3], "{case}");
    assert!(!folder.join(UNFINISHED).exists(), "{case}");
    false
}

#[test]
fn a_scan_from_outside_is_saved_completely_or_not_at_all() {
    stop_everywhere(|devices, scans| {
        let saved = scans.accept(&devices.offer(3))?;
        assert!(matches!(saved, Saved::New(_)));
        Ok(3)
    });
}

#[test]
fn a_build_is_saved_completely_or_not_at_all() {
    stop_everywhere(|devices, scans| {
        let scan = scans.add(&devices.build())?;
        Ok(scan.manifest().version)
    });
}

#[test]
fn already_saved_also_means_safely_saved() {
    let devices = Devices::new();
    let offer = devices.offer(2);
    let accept = |step| {
        let disk = Box::new(FaultyDisk::new(Fault::Error, step));
        let scans = RoomScans::with_disk(&devices.phone.folder, room(), disk);
        scans.unwrap().accept(&offer)
    };
    // Six files and two folders.
    for step in 0..8 {
        let error = accept(step).unwrap_err();
        assert!(matches!(error, ScanError::NotConfirmed { version: 2, .. }));
    }
    assert!(matches!(accept(8), Ok(Saved::Already(_))));
}

#[test]
fn a_new_room_needs_a_working_disk() {
    let temp = Folder::new();
    for step in 0..2 {
        let folder = temp.path().join(format!("room-{step}"));
        let disk = Box::new(FaultyDisk::new(Fault::Error, step));
        let result = RoomScans::with_disk(&folder, room(), disk);
        assert!(matches!(result, Err(ScanError::Write(_))));
    }
}
