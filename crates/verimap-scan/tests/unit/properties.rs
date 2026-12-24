//! Rules that must hold for any scan, not only for the examples.

use proptest::{
    collection::vec,
    option,
    prelude::*,
    sample::{Index, select, subsequence},
};

use super::*;
use crate::made_up::{part, ply, recording, splat_names, surface};
use crate::{
    Frame, Pose, RecordingKind, RecordingPath, ScaleSource, UpSource, content::check,
    error::Problem, names::is_safe,
};

/// A number that a splat may have at any place.
fn number() -> impl Strategy<Value = f32> {
    prop_oneof![-1e6_f32..=1e6, -1.0_f32..=1.0, Just(-0.0), Just(1e-40)]
}

/// Splat files with every color detail, normals, and any order of values.
fn splat_file(most: usize) -> impl Strategy<Value = Vec<u8>> {
    let shades = prop_oneof![Just(0_usize), Just(9), Just(24), Just(45)];
    let names = (shades, any::<bool>()).prop_flat_map(|(shades, normals)| {
        let mut names = splat_names(shades);
        if normals {
            names.extend(["nx", "ny", "nz"].map(String::from));
        }
        Just(names).prop_shuffle()
    });
    names.prop_flat_map(move |names| {
        let width = names.len();
        let records = vec((vec(number(), width), 0.1_f32..=2.0), 1..=most);
        records.prop_map(move |mut records| {
            for (values, turn) in &mut records {
                for (name, value) in names.iter().zip(values) {
                    match name.as_str() {
                        "rot_0" => *value = *turn,
                        name if name.starts_with("rot_") => *value /= 1e6,
                        name if name.starts_with("scale_") => *value = value.clamp(-1e6, 13.8),
                        _ => {}
                    }
                }
            }
            let records: Vec<_> = records.into_iter().map(|(values, _)| values).collect();
            ply(&names, &records)
        })
    })
}

fn surface_file() -> impl Strategy<Value = Vec<u8>> {
    let corners = vec([number(), number(), number()], 3..20);
    corners.prop_flat_map(|corners| {
        let some = subsequence(
            (0..u32::try_from(corners.len()).unwrap()).collect::<Vec<_>>(),
            3,
        );
        vec(some, 1..20).prop_map(move |triangles| {
            let triangles: Vec<_> = triangles.iter().map(|t| [t[0], t[1], t[2]]).collect();
            surface(&corners, &triangles)
        })
    })
}

fn pose() -> impl Strategy<Value = Pose> {
    let place = -1e6_f64..=1e6;
    let position = [place.clone(), place.clone(), place];
    (
        position,
        [-1.0_f64..=1.0, -1.0..=1.0, -1.0..=1.0, 0.1..=1.0],
    )
        .prop_map(|(position, rotation)| {
            let length = rotation.iter().map(|part| part * part).sum::<f64>().sqrt();
            let rotation = rotation.map(|part| part / length);
            Pose { position, rotation }
        })
}

/// One path through a video or a folder of pictures, with gaps.
fn camera_path() -> impl Strategy<Value = (Recording, CameraPath)> {
    let frames = vec((0.001_f64..=10.0, option::of(pose())), 0..20);
    let kind = select(vec![
        RecordingKind::Video,
        RecordingKind::Pictures,
        RecordingKind::Phone,
    ]);
    (kind, 1..=200_u8, frames, pose()).prop_map(|(kind, number, frames, last)| {
        let recording = recording(kind, number);
        let mut time = 0.0;
        let gaps = frames.into_iter().chain([(1.0, Some(last))]);
        let frames = gaps.map(|(gap, pose)| {
            time += gap;
            let time_s = (kind != RecordingKind::Pictures).then_some(time);
            Frame { time_s, pose }
        });
        let path = RecordingPath {
            recording: recording.sha256,
            frames: frames.collect(),
        };
        (recording, CameraPath { paths: vec![path] })
    })
}

fn scale() -> impl Strategy<Value = Scale> {
    let source = prop_oneof![
        Just(ScaleSource::MeasuredDistance),
        Just(ScaleSource::PhoneTracking)
    ];
    // At most 0.1, so that a million units stay below 100 km.
    (1e-6_f64..=0.1, source, option::of(0.0_f64..=1.0)).prop_map(
        |(metres_per_unit, source, uncertainty)| Scale {
            metres_per_unit,
            source,
            uncertainty,
        },
    )
}

fn up() -> impl Strategy<Value = Up> {
    let source = select(vec![
        UpSource::Cameras,
        UpSource::Floor,
        UpSource::PhoneGravity,
        UpSource::Person,
    ]);
    let part = -1.0_f64..=1.0;
    let direction = [part.clone(), 0.1..=1.0, part];
    (direction, source, option::of(0.0_f64..=180.0)).prop_map(
        |(direction, source, uncertainty_deg)| {
            let length = direction.iter().map(|part| part * part).sum::<f64>().sqrt();
            Up {
                direction: direction.map(|part| part / length),
                source,
                uncertainty_deg,
            }
        },
    )
}

fn tool() -> impl Strategy<Value = Tool> {
    let text = "[a-zA-Z0-9 .+()_-]{1,64}";
    (text, text, option::of(any::<[u8; 32]>())).prop_map(|(name, version, sha256)| Tool {
        name,
        version,
        sha256: sha256.map(FileHash::from_bytes),
    })
}

/// The files of a build, before they are written.
#[derive(Debug, Clone)]
struct Made {
    splats: Vec<u8>,
    phone_splats: Option<Vec<u8>>,
    surface: Option<Vec<u8>>,
    path: Option<(Recording, CameraPath)>,
    scale: Option<Scale>,
    up: Option<Up>,
    tools: Vec<Tool>,
}

fn made() -> impl Strategy<Value = Made> {
    // The larger file always has more splats and is always longer.
    let large = splat_file(30).prop_filter("long", |file| file.len() > 2000);
    let small = splat_file(1);
    let files = (
        large,
        option::of(small),
        option::of(surface_file()),
        option::of(camera_path()),
    );
    let facts = (option::of(scale()), option::of(up()), vec(tool(), 0..5));
    (files, facts).prop_map(
        |((splats, phone_splats, surface, path), (scale, up, tools))| Made {
            phone_splats: phone_splats.filter(|small| small.len() < splats.len()),
            splats,
            surface,
            path,
            scale,
            up,
            tools,
        },
    )
}

impl Made {
    fn build(&self, folder: &Path) -> Build {
        let part = |name, bytes: &Vec<u8>| part(folder, name, bytes);
        let phone = self.phone_splats.as_ref();
        let surface = self.surface.as_ref();
        Build {
            splats: part("a.ply", &self.splats),
            phone_splats: phone.map(|bytes| part("b.ply", bytes)),
            walking_surface: surface.map(|bytes| part("c.ply", bytes)),
            camera_path: self.path.as_ref().map(|(_, path)| path.clone()),
            scale: self.scale,
            up: self.up,
            recordings: self.path.iter().map(|(recording, _)| *recording).collect(),
            tools: self.tools.clone(),
        }
    }
}

/// Something that happens to a file on the way.
#[derive(Debug, Clone)]
enum Damage {
    Flip(Index, u8),
    CutOff(Index),
    Insert(Index, u8),
    Remove,
    Rename(String),
    Duplicate(String),
    SwapWith(Index),
}

fn damage() -> impl Strategy<Value = Damage> {
    let name = "[a-zA-Z0-9]{1,8}\\.ply";
    prop_oneof![
        4 => (any::<Index>(), 0..8_u8).prop_map(|(at, bit)| Damage::Flip(at, bit)),
        1 => any::<Index>().prop_map(Damage::CutOff),
        1 => (any::<Index>(), any::<u8>()).prop_map(|(at, byte)| Damage::Insert(at, byte)),
        1 => Just(Damage::Remove),
        1 => name.prop_map(Damage::Rename),
        1 => name.prop_map(Damage::Duplicate),
        1 => any::<Index>().prop_map(Damage::SwapWith),
    ]
}

impl Damage {
    fn apply(&self, folder: &Path, file: Index) {
        let names: Vec<_> = snapshot(folder).into_keys().collect();
        let path = folder.join(file.get(&names));
        let mut bytes = fs::read(&path).unwrap();
        match self {
            Self::Flip(at, bit) => {
                let at = at.index(bytes.len());
                bytes[at] ^= 1 << bit;
                fs::write(path, bytes).unwrap();
            }
            Self::CutOff(at) => {
                bytes.truncate(at.index(bytes.len()));
                fs::write(path, bytes).unwrap();
            }
            Self::Insert(at, byte) => {
                bytes.insert(at.index(bytes.len() + 1), *byte);
                fs::write(path, bytes).unwrap();
            }
            Self::Remove => fs::remove_file(path).unwrap(),
            Self::Rename(name) => fs::rename(path, folder.join(name)).unwrap(),
            Self::Duplicate(name) => fs::write(folder.join(name), bytes).unwrap(),
            Self::SwapWith(other) => {
                let other = folder.join(other.get(&names));
                let others = fs::read(&other).unwrap();
                fs::write(path, others).unwrap();
                fs::write(other, bytes).unwrap();
            }
        }
    }
}

/// Two rooms with one identity, and a build for them.
fn rooms(made: &Made) -> (Folder, RoomScans, RoomScans, Build) {
    let temp = Folder::new();
    let open = |name| {
        let folder = temp.path().join(name);
        RoomScans::with_disk(&folder, room(), Box::new(QuickDisk)).unwrap()
    };
    let (pc, phone, build) = (open("pc"), open("phone"), made.build(temp.path()));
    (temp, pc, phone, build)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_valid_build_is_saved_and_read_back_as_it_was(made in made()) {
        let (_temp, pc, phone, build) = rooms(&made);
        let scan = pc.add(&build).unwrap();
        prop_assert_eq!(&pc.verify(1).unwrap(), &scan);
        let manifest = scan.manifest();
        // Reading a decimal number may change its last bit.
        let near = |a: f64, b: f64| (a - b).abs() <= a.abs() * 1e-15;
        prop_assert_eq!(manifest.scale.is_some(), build.scale.is_some());
        if let (Some(saved), Some(wanted)) = (manifest.scale, build.scale) {
            prop_assert!(near(saved.metres_per_unit, wanted.metres_per_unit));
            prop_assert_eq!(saved.source, wanted.source);
            prop_assert_eq!(saved.uncertainty.is_some(), wanted.uncertainty.is_some());
        }
        prop_assert_eq!(manifest.up.map(|up| up.source), build.up.map(|up| up.source));
        prop_assert_eq!(&manifest.recordings, &build.recordings);
        prop_assert_eq!(&manifest.tools, &build.tools);
        let kept = |kind, bytes: Option<&Vec<u8>>| {
            scan.path(&kind).map(|path| fs::read(path).unwrap()).as_ref() == bytes
        };
        prop_assert!(kept(Kind::Splats, Some(&made.splats)));
        prop_assert!(kept(Kind::PhoneSplats, made.phone_splats.as_ref()));
        prop_assert!(kept(Kind::WalkingSurface, made.surface.as_ref()));
        prop_assert_eq!(scan.path(&Kind::CameraPath).is_some(), made.path.is_some());

        // Another device takes it as it is, also as a phone copy.
        let offer = pc.folder.join("v1");
        if made.phone_splats.is_some() {
            make_phone_copy(&offer);
        }
        let there = new(phone.accept(&offer));
        prop_assert_eq!(there.id(), scan.id());
        prop_assert_eq!(snapshot(&offer), snapshot(&phone.folder.join("v1")));
        prop_assert!(matches!(phone.accept(&offer), Ok(Saved::Already(_))));
    }

    #[test]
    fn any_damage_is_refused_and_changes_nothing(
        made in made(),
        damages in vec((any::<Index>(), damage()), 1..20),
    ) {
        let (temp, pc, phone, build) = rooms(&made);
        pc.add(&build).unwrap();
        phone.accept(&pc.folder.join("v1")).unwrap();
        pc.add(&build).unwrap();
        let before = snapshot(&phone.folder);
        let good = snapshot(&pc.folder.join("v2"));
        let offer = temp.path().join("offer");
        for (file, damage) in damages {
            let _ = fs::remove_dir_all(&offer);
            copy_folder(&pc.folder.join("v2"), &offer);
            damage.apply(&offer, file);
            if snapshot(&offer) == good {
                continue; // A file swapped with itself.
            }
            let result = phone.accept(&offer);
            prop_assert!(matches!(result, Err(ScanError::Refused(_))), "{damage:?}: {result:?}");
            prop_assert!(snapshot(&phone.folder) == before, "{damage:?}");
        }
        prop_assert!(phone.accept(&pc.folder.join("v2")).is_ok());
    }

    /// The rules for versions, against a plain model of them. `None` is a new
    /// build. Otherwise a scan arrives with a version and one of 3 contents.
    #[test]
    fn versions_only_grow_and_never_change(
        offers in vec(option::weighted(0.8, (1..7_u64, 1..=3_u64)), 1..20),
    ) {
        let devices = Devices::new();
        let scans = &devices.phone;
        let mut model = BTreeMap::from([(2, scans.load(2).unwrap().id())]);
        for offer in offers {
            let before = snapshot(&scans.folder);
            let newest = *model.keys().last().unwrap();
            if let Some((version, content)) = offer {
                let folder = devices.offer(content);
                rewrite(&folder, |manifest| manifest.version = version);
                let id = Scan::read(&folder).unwrap().id();
                let expected = match model.get(&version) {
                    Some(held) if *held == id => Ok(false),
                    Some(_) => Err(Refusal::Conflict { version }),
                    None if version > newest => Ok(true),
                    None => Err(Refusal::Older { offered: version, newest }),
                };
                match scans.accept(&folder) {
                    Ok(saved) => prop_assert_eq!(expected, Ok(matches!(saved, Saved::New(_)))),
                    Err(ScanError::Refused(refusal)) => prop_assert_eq!(expected, Err(refusal)),
                    Err(error) => prop_assert!(false, "{error}"),
                }
                if version > newest {
                    model.insert(version, id);
                }
            } else {
                let scan = scans.add(&devices.build()).unwrap();
                prop_assert_eq!(scan.manifest().version, newest + 1);
                model.insert(newest + 1, scan.id());
            }
            let after = snapshot(&scans.folder);
            prop_assert!(before.iter().all(|(name, content)| after.get(name) == Some(content)));
            let held = scans.versions().unwrap();
            let held = held.iter().map(|version| (*version, scans.load(*version).unwrap().id()));
            prop_assert_eq!(held.collect::<BTreeMap<_, _>>(), model.clone());
        }
    }

    #[test]
    fn no_content_makes_the_checks_panic(
        file in prop_oneof![splat_file(4), surface_file(), vec(any::<u8>(), 0..300)],
        changes in vec((any::<Index>(), any::<u8>()), 0..4),
    ) {
        let mut file = file;
        for (at, byte) in changes {
            if !file.is_empty() {
                let at = at.index(file.len());
                file[at] = byte;
            }
        }
        for kind in [Kind::Splats, Kind::WalkingSurface, Kind::CameraPath] {
            let length = file.len() as u64;
            match check(&kind, &mut &*file, length, &[]) {
                Ok(measured) => {
                    let measured = measured.unwrap();
                    prop_assert!(measured.count > 0 && measured.reach <= 1e6);
                }
                Err(Problem::Content(reason)) => prop_assert!(!reason.is_empty()),
                Err(Problem::Read(error)) => prop_assert!(false, "{error}"),
            }
        }
        let _ = manifest::read(&file);
    }

    #[test]
    fn a_safe_name_stays_in_the_folder(name in "[a-zA-Z0-9./\\\\: _-]{0,12}") {
        if is_safe(&name) {
            let path = Path::new("room").join(&name);
            prop_assert_eq!(path.components().count(), 2);
            prop_assert_eq!(path.file_name().unwrap().to_str(), Some(&*name));
            prop_assert_eq!(name.to_lowercase(), name);
        }
    }
}
