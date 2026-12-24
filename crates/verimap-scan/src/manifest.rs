//! `scan.json`, which describes a scan, and `seal.txt`, which completes it.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use verimap_kernel::COORD_MAX_MM;

use crate::{
    FORMAT, MAJOR, MAX_FILES, MAX_RECORDINGS, MAX_TOOLS, MINOR,
    content::most_bytes,
    error::Refusal,
    hex::{FileHash, RoomId},
    names::{is_safe, shown},
};

/// Everything `scan.json` says. All places and directions are in the axes and
/// units of the 3D data, which are those of the tool that made it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    /// Always `verimap-scan`.
    pub format: String,
    /// Changes when older apps would misunderstand the scan.
    pub major: u64,
    /// Changes when something is added that older apps can ignore.
    pub minor: u64,
    /// The room this scan shows.
    pub room: RoomId,
    /// 1 for the first scan of the room, and higher for every later one.
    pub version: u64,
    /// Every other file of the scan except `seal.txt`.
    pub files: Vec<FileEntry>,
    /// The true size, or `None` when it is not known.
    #[serde(deserialize_with = "Option::deserialize")]
    pub scale: Option<Scale>,
    /// Which way is up, or `None` when it is not known.
    #[serde(deserialize_with = "Option::deserialize")]
    pub up: Option<Up>,
    /// What the scan was made from. Empty when that is not known.
    pub recordings: Vec<Recording>,
    /// The programs that made it. Empty when they are not known.
    pub tools: Vec<Tool>,
}

/// One file of the scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// What it holds.
    pub kind: Kind,
    /// Its name inside the folder.
    pub name: String,
    /// How many splats, triangles or frames it holds.
    pub count: u64,
    /// Its size.
    pub bytes: u64,
    /// The hash of its content.
    pub sha256: FileHash,
}

/// What a file holds. A scan has at most one file of each kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Kind {
    /// The 3D data. Every scan has it.
    Splats,
    /// A smaller version of the 3D data for the phone.
    PhoneSplats,
    /// Where the camera was.
    CameraPath,
    /// What people walk on and bump into.
    WalkingSurface,
    /// Something that only newer apps know.
    Unknown(String),
}

impl Kind {
    /// The spelling in `scan.json`.
    fn as_str(&self) -> &str {
        match self {
            Self::Splats => "splats",
            Self::PhoneSplats => "phone_splats",
            Self::CameraPath => "camera_path",
            Self::WalkingSurface => "walking_surface",
            Self::Unknown(other) => other,
        }
    }
}

impl From<String> for Kind {
    fn from(text: String) -> Self {
        let known = [
            Self::Splats,
            Self::PhoneSplats,
            Self::CameraPath,
            Self::WalkingSurface,
        ];
        let found = known.into_iter().find(|kind| kind.as_str() == text);
        found.unwrap_or(Self::Unknown(text))
    }
}

impl From<Kind> for String {
    fn from(kind: Kind) -> Self {
        kind.as_str().to_owned()
    }
}

/// The true size of a scan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Scale {
    /// The length of one scan unit, in metres.
    pub metres_per_unit: f64,
    /// Where the size comes from.
    pub source: ScaleSource,
    /// How far off it may be, as a share of the size: 0.02 means 2% more or
    /// less. `None` when nobody estimated it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub uncertainty: Option<f64>,
}

/// Where the size of a scan comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScaleSource {
    /// A person measured a distance in the room.
    MeasuredDistance,
    /// The phone tracked its own movement.
    PhoneTracking,
}

/// Which way is up in a scan. It levels the scan, but says nothing about
/// north.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Up {
    /// A direction of length 1 that points away from the floor.
    pub direction: [f64; 3],
    /// Where the direction comes from.
    pub source: UpSource,
    /// How far the scan may still lean, in degrees. `None` when nobody
    /// estimated it.
    #[serde(deserialize_with = "Option::deserialize")]
    pub uncertainty_deg: Option<f64>,
}

/// Where the direction up comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpSource {
    /// How the camera was held on average. A rough guess.
    Cameras,
    /// The floor found in the scan.
    Floor,
    /// The phone's sense of gravity.
    PhoneGravity,
    /// A person set it.
    Person,
}

/// What a scan was made from. Only its kind and hash are kept, never a path, a
/// name or a device number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recording {
    /// What it is.
    pub kind: RecordingKind,
    /// For one file, the hash of the file. For a folder, the hash of a text
    /// that has `64:` and the hash of the file, in lowercase hexadecimal
    /// digits, for each file. The files are in the order of their names, as
    /// people sort them: `2.jpg` comes before `10.jpg`.
    pub sha256: FileHash,
}

/// The kind of a recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingKind {
    /// One video file.
    Video,
    /// A folder of pictures without times.
    Pictures,
    /// A recording by VeriMap's phone app.
    Phone,
}

/// A program that helped to make the scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    /// Its name.
    pub name: String,
    /// Its exact version.
    pub version: String,
    /// The hash of the program or of its download. `None` when not known.
    #[serde(deserialize_with = "Option::deserialize")]
    pub sha256: Option<FileHash>,
}

/// Which files of the scan a folder holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Contents {
    /// All of them.
    Full,
    /// All but the full 3D data. The smaller version is there instead.
    Phone,
}

/// The whole text of `seal.txt`. There is no other valid spelling.
pub(crate) fn seal(contents: Contents, scan: &FileHash) -> String {
    let word = match contents {
        Contents::Full => "full",
        Contents::Phone => "phone",
    };
    format!("{word} {scan}\n")
}

/// `scan.json` after every check that needs no other file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Checked {
    pub manifest: Manifest,
    /// What a newer minor version added.
    pub not_understood: Vec<String>,
}

/// Reads and checks the text of `scan.json`.
pub(crate) fn read(text: &[u8]) -> Result<Checked, Refusal> {
    let unreadable = |error: serde_json::Error| Refusal::Unreadable(shown(&error.to_string()));
    let whole: Value = serde_json::from_slice(text).map_err(unreadable)?;
    if whole.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(Refusal::NotAScan);
    }
    match whole.get("major").and_then(Value::as_u64) {
        Some(major) if major != MAJOR => return Err(Refusal::UnknownFormat { major }),
        _ => {}
    }
    // Not from `whole`: only this way are repeated entries noticed.
    let manifest: Manifest = serde_json::from_slice(text).map_err(unreadable)?;
    let mut not_understood = Vec::new();
    let understood = serde_json::to_value(&manifest).map_err(unreadable)?;
    compare(&whole, &understood, "", &mut not_understood);
    for file in &manifest.files {
        if let Kind::Unknown(kind) = &file.kind {
            not_understood.push(shown(kind));
        }
    }
    let newer = manifest.minor > MINOR;
    if let (false, Some(first)) = (newer, not_understood.first()) {
        return Err(Refusal::UnknownField(first.clone()));
    }
    manifest.check_facts()?;
    manifest.check_files()?;
    Ok(Checked {
        manifest,
        not_understood,
    })
}

/// Collects the names of entries that are in `whole` but were not understood.
fn compare(whole: &Value, understood: &Value, name: &str, extra: &mut Vec<String>) {
    match (whole, understood) {
        (Value::Object(whole), Value::Object(understood)) => {
            for (key, value) in whole {
                let name = format!("{name}{}{key}", if name.is_empty() { "" } else { "." });
                match understood.get(key) {
                    Some(understood) => compare(value, understood, &name, extra),
                    None => extra.push(shown(&name)),
                }
            }
        }
        (Value::Array(whole), Value::Array(understood)) => {
            for (value, understood) in whole.iter().zip(understood) {
                compare(value, understood, name, extra);
            }
        }
        _ => {}
    }
}

impl Manifest {
    /// The text of `scan.json`.
    pub(crate) fn text(&self) -> Result<Vec<u8>, Refusal> {
        let text = serde_json::to_vec_pretty(self);
        let mut text = text.map_err(|error| Refusal::Unreadable(shown(&error.to_string())))?;
        text.push(b'\n');
        Ok(text)
    }

    /// The file of this kind, if the scan has one.
    pub fn file(&self, kind: &Kind) -> Option<&FileEntry> {
        self.files.iter().find(|file| file.kind == *kind)
    }

    /// Checks everything but the list of files.
    pub(crate) fn check_facts(&self) -> Result<(), Refusal> {
        if self.version == 0 {
            return Err(Refusal::BadFact("the version of a scan starts at 1"));
        }
        if self.scale.is_some_and(|scale| !scale.is_usable()) {
            return Err(Refusal::BadFact("the size of the scan is not usable"));
        }
        if self.up.is_some_and(|up| !up.is_usable()) {
            return Err(Refusal::BadFact("the direction up is not usable"));
        }
        if self.recordings.len() > MAX_RECORDINGS || self.tools.len() > MAX_TOOLS {
            return Err(Refusal::BadFact("it lists too many recordings or tools"));
        }
        let different: BTreeSet<_> = self.recordings.iter().map(|one| one.sha256).collect();
        if different.len() != self.recordings.len() {
            return Err(Refusal::ListedTwice("a recording".to_owned()));
        }
        if !self
            .tools
            .iter()
            .all(|tool| is_label(&tool.name) && is_label(&tool.version))
        {
            return Err(Refusal::BadFact(
                "the name or version of a tool is not usable",
            ));
        }
        Ok(())
    }

    fn check_files(&self) -> Result<(), Refusal> {
        if self.files.len() > MAX_FILES {
            return Err(Refusal::BadFact("it lists too many files"));
        }
        let mut seen = BTreeSet::new();
        for file in &self.files {
            let name = shown(&file.name);
            if !is_safe(&file.name) || [crate::SCAN_FILE, crate::SEAL_FILE].contains(&&*file.name) {
                return Err(Refusal::UnsafeName(name));
            }
            if file.bytes > most_bytes(&file.kind) {
                return Err(Refusal::TooLarge(name));
            }
            let kind = format!("the kind {}", shown(file.kind.as_str()));
            if !seen.insert(name.clone()) {
                return Err(Refusal::ListedTwice(name));
            }
            if !seen.insert(kind.clone()) {
                return Err(Refusal::ListedTwice(kind));
            }
        }
        let Some(full) = self.file(&Kind::Splats) else {
            return Err(Refusal::NoSplats);
        };
        match self.file(&Kind::PhoneSplats) {
            Some(phone) if phone.bytes >= full.bytes || phone.count > full.count => Err(
                Refusal::BadFact("the version for the phone is not smaller than the full one"),
            ),
            _ => Ok(()),
        }
    }

    /// Whether a scan that reaches this far, in scan units, stays within the
    /// 100 km that the rest of the app can handle. Always true without a size.
    pub(crate) fn fits(&self, reach: f64) -> bool {
        let limit_m = COORD_MAX_MM as f64 / 1000.0;
        self.scale
            .is_none_or(|scale| reach * scale.metres_per_unit <= limit_m)
    }
}

impl Scale {
    fn is_usable(&self) -> bool {
        (1e-6..=1e6).contains(&self.metres_per_unit)
            && self
                .uncertainty
                .is_none_or(|share| (0.0..=1.0).contains(&share))
    }
}

impl Up {
    fn is_usable(&self) -> bool {
        let length = self
            .direction
            .iter()
            .map(|part| part * part)
            .sum::<f64>()
            .sqrt();
        (length - 1.0).abs() <= 1e-6
            && self
                .uncertainty_deg
                .is_none_or(|angle| (0.0..=180.0).contains(&angle))
    }
}

/// Names and versions of tools. There is no way to write a path.
fn is_label(text: &str) -> bool {
    (1..=64).contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b" .-_+()".contains(&byte))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::made_up::{manifest, recording};

    fn with(change: impl FnOnce(&mut Manifest)) -> Result<Checked, Refusal> {
        let mut manifest = manifest();
        change(&mut manifest);
        read(&manifest.text().unwrap())
    }

    /// The text of a good manifest with one part replaced.
    fn edited(from: &str, to: &str) -> Result<Checked, Refusal> {
        let text = String::from_utf8(manifest().text().unwrap()).unwrap();
        assert!(text.contains(from), "{from} is not in {text}");
        read(text.replacen(from, to, 1).as_bytes())
    }

    #[test]
    fn what_is_written_is_read_back() {
        let checked = with(|_| ()).unwrap();
        assert_eq!(
            checked,
            Checked {
                manifest: manifest(),
                not_understood: vec![]
            }
        );
        let bare = |manifest: &mut Manifest| {
            manifest.files.truncate(1);
            (manifest.scale, manifest.up) = (None, None);
            manifest.recordings.clear();
            manifest.tools.clear();
        };
        let checked = with(bare).unwrap();
        assert_eq!((checked.manifest.scale, checked.manifest.up), (None, None));
    }

    #[test]
    fn the_examples_in_the_document_are_right() {
        let document = include_str!("../../../docs/scan-format.md");
        let blocks = document.split("```json").skip(1);
        let examples: Vec<&str> = blocks.filter_map(|rest| rest.split("```").next()).collect();
        let [scan, path] = examples.as_slice() else {
            panic!("{} examples", examples.len());
        };
        let checked = read(scan.as_bytes()).unwrap();
        assert!(checked.not_understood.is_empty());
        let recordings = &checked.manifest.recordings;
        let measured = crate::path::check(&mut path.as_bytes(), recordings).unwrap();
        assert_eq!(measured.count, 2);
    }

    #[test]
    fn other_formats_are_recognized_first() {
        assert_eq!(read(b"{}"), Err(Refusal::NotAScan));
        assert_eq!(read(b"[1]"), Err(Refusal::NotAScan));
        assert_eq!(
            edited("\"verimap-scan\"", "\"other\""),
            Err(Refusal::NotAScan)
        );
        // Even if nothing else can be understood.
        let future = br#"{"format": "verimap-scan", "major": 2, "parts": []}"#;
        assert_eq!(read(future), Err(Refusal::UnknownFormat { major: 2 }));
        assert_eq!(
            edited("\"major\": 1", "\"major\": 0"),
            Err(Refusal::UnknownFormat { major: 0 })
        );
        for broken in ["", "{", "{\"format\": \"verimap-scan\", \"major\": 1}"] {
            assert!(matches!(
                read(broken.as_bytes()),
                Err(Refusal::Unreadable(_))
            ));
        }
    }

    #[test]
    fn a_newer_minor_version_may_add_things() {
        let extras = [
            ("\"room\"", "\"score\": 1, \"room\"", "\"score\""),
            ("\"count\"", "\"color\": {}, \"count\"", "\"files.color\""),
            ("\"camera_path\"", "\"hidden_parts\"", "\"hidden_parts\""),
        ];
        for (from, to, name) in extras {
            assert_eq!(
                edited(from, to),
                Err(Refusal::UnknownField(name.to_owned()))
            );
            let text = String::from_utf8(manifest().text().unwrap()).unwrap();
            let text = text
                .replacen("\"minor\": 0", "\"minor\": 7", 1)
                .replacen(from, to, 1);
            let checked = read(text.as_bytes()).unwrap();
            assert_eq!(checked.not_understood, [name]);
        }
        // But it cannot leave anything out or break a rule.
        assert!(edited("\"minor\": 0,", "\"minor\": 7, \"minor\": 7,").is_err());
        assert!(with(|m| (m.minor, m.version) = (7, 0)).is_err());
    }

    #[test]
    fn missing_facts_must_be_written_as_null() {
        assert!(edited("\"uncertainty\": 0.02", "\"uncertainty\": null").is_ok());
        for (from, to) in [
            (",\n    \"uncertainty\": 0.02", ""),
            (",\n    \"uncertainty_deg\": null", ""),
            ("\"scale\"", "\"size\""),
            ("\"up\"", "\"down\""),
            ("\"version\": 1,", ""),
            ("\"version\": 1,", "\"version\": 1.0,"),
            ("\"version\": 1,", "\"version\": -1,"),
            ("\"version\": 1,", "\"version\": 18446744073709551616,"),
            ("\"version\": 1,", "\"version\": 1, \"version\": 2,"),
            ("\"measured_distance\"", "\"guess\""),
            ("0.02", "1e999"),
            ("0.02", "NaN"),
        ] {
            assert!(
                matches!(edited(from, to), Err(Refusal::Unreadable(_))),
                "{to}"
            );
        }
    }

    #[test]
    fn numbers_must_make_sense() {
        let refused = |change: fn(&mut Manifest)| match with(change) {
            Err(Refusal::BadFact(reason)) => reason,
            other => panic!("{other:?}"),
        };
        assert!(refused(|m| m.version = 0).contains("starts at 1"));
        let scale = |metres_per_unit, uncertainty| {
            let source = ScaleSource::PhoneTracking;
            Scale {
                metres_per_unit,
                source,
                uncertainty,
            }
            .is_usable()
        };
        assert!(scale(1e-6, None) && scale(1e6, Some(0.0)) && scale(1.0, Some(1.0)));
        for (size, share) in [(0.0, None), (-1.0, None), (2e6, None), (f64::NAN, None)] {
            assert!(!scale(size, share));
        }
        assert!(!scale(1.0, Some(-0.1)) && !scale(1.0, Some(1.1)) && !scale(1.0, Some(f64::NAN)));
        assert!(refused(|m| m.scale.as_mut().unwrap().metres_per_unit = 0.0).contains("size"));

        let up = |direction, uncertainty_deg| {
            Up {
                direction,
                source: UpSource::Person,
                uncertainty_deg,
            }
            .is_usable()
        };
        assert!(up([0.0, -1.0, 0.0], None) && up([0.6, 0.0, 0.8], Some(180.0)));
        assert!(!up([0.0; 3], None) && !up([1.0, 1.0, 0.0], None));
        assert!(!up([f64::NAN, 1.0, 0.0], None));
        assert!(!up([0.0, 1.0, 0.0], Some(-1.0)) && !up([0.0, 1.0, 0.0], Some(181.0)));
        assert!(refused(|m| m.up.as_mut().unwrap().direction[0] = 1.0).contains("up"));

        assert!(manifest().fits(1e5 / 0.5) && !manifest().fits(1.01e5 / 0.5));
        assert!(
            Manifest {
                scale: None,
                ..manifest()
            }
            .fits(f64::MAX)
        );
    }

    #[test]
    fn lists_are_short_and_without_repeats() {
        let too_many = "it lists too many recordings or tools";
        let tools = |count| with(|m| m.tools = vec![m.tools[0].clone(); count]);
        assert!(tools(MAX_TOOLS).is_ok());
        assert_eq!(tools(MAX_TOOLS + 1), Err(Refusal::BadFact(too_many)));
        let recordings = |count: u8| {
            with(|m| {
                m.recordings = (0..count)
                    .map(|n| recording(RecordingKind::Video, n))
                    .collect()
            })
        };
        assert!(recordings(64).is_ok());
        assert_eq!(recordings(65), Err(Refusal::BadFact(too_many)));
        let twice = with(|m| m.recordings.push(m.recordings[0]));
        assert_eq!(twice, Err(Refusal::ListedTwice("a recording".into())));
        let files = with(|m| m.files = vec![m.files[0].clone(); MAX_FILES + 1]);
        assert_eq!(files, Err(Refusal::BadFact("it lists too many files")));
    }

    #[test]
    fn a_tool_is_a_name_and_not_a_path() {
        for name in [
            "COLMAP",
            "v0.3.0",
            "Spirula Studio (Vulkan)",
            "1.0+cuda_12-1",
        ] {
            assert!(is_label(name), "{name}");
        }
        for name in [
            "",
            "C:\\tools\\colmap.exe",
            "/usr/bin/colmap",
            "a\n",
            "é",
            &"a".repeat(65),
        ] {
            assert!(!is_label(name), "{name}");
        }
        let error = with(|m| m.tools[0].version = "../4".into()).unwrap_err();
        assert!(matches!(error, Refusal::BadFact(_)));
        assert!(with(|m| m.tools[0].name = String::new()).is_err());
    }

    #[test]
    fn files_have_safe_and_different_names() {
        for name in ["../a.ply", "Splats.ply", "scan.json", "seal.txt", "nul"] {
            let error = with(|m| m.files[1].name = name.into()).unwrap_err();
            assert_eq!(error, Refusal::UnsafeName(format!("\"{name}\"")));
        }
        let error = with(|m| m.files[1].name = m.files[0].name.clone()).unwrap_err();
        assert_eq!(error, Refusal::ListedTwice("\"splats.ply\"".into()));
        let error = with(|m| m.files[1].kind = Kind::Splats).unwrap_err();
        assert_eq!(error, Refusal::ListedTwice("the kind \"splats\"".into()));
        assert_eq!(with(|m| drop(m.files.remove(0))), Err(Refusal::NoSplats));
    }

    #[test]
    fn files_have_a_largest_size() {
        for index in 0..4 {
            let limit = most_bytes(&manifest().files[index].kind);
            let error = with(|m| m.files[index].bytes = limit + 1).unwrap_err();
            assert!(matches!(error, Refusal::TooLarge(_)), "{error}");
        }
        assert!(with(|m| m.files[0].bytes = most_bytes(&Kind::Splats)).is_ok());
    }

    #[test]
    fn the_version_for_the_phone_is_smaller() {
        assert_eq!(manifest().files[1].kind, Kind::PhoneSplats);
        for change in [
            (|m| m.files[1].bytes = m.files[0].bytes) as fn(&mut Manifest),
            |m| m.files[1].count = m.files[0].count + 1,
        ] {
            assert!(matches!(with(change), Err(Refusal::BadFact(_))));
        }
    }

    #[test]
    fn the_seal_names_the_scan_and_what_is_there() {
        let hash = FileHash::from_bytes([0xab; 32]);
        assert_eq!(
            seal(Contents::Full, &hash),
            format!("full {}\n", "ab".repeat(32))
        );
        assert_eq!(
            seal(Contents::Phone, &hash),
            format!("phone {}\n", "ab".repeat(32))
        );
    }
}
