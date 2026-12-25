//! Steps that are either finished or not there.
//!
//! A step works in `<name>.part`. When it is done, a record is added with what
//! it was made from and the hash of every file, and the folder is renamed to
//! `<name>`. A later run uses it again only if all of that still fits.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::files::{self, Listed};
use crate::problem::{Problem, at};
use crate::run::duration;

const RECORD: &str = "made-from.json";
const RECORD_LIMIT: u64 = 64 << 20;
/// Part of every key. Raise it when a step's result changes its meaning.
const FORMAT: &str = "verimap-scan-build 1";

/// The folder that holds the steps.
pub struct Stages<'a> {
    /// Where the step folders are.
    pub folder: &'a Path,
    /// Tells the user something.
    pub say: &'a dyn Fn(&str),
    /// Stands for the versions of the tools. Part of every key.
    pub tools: &'a str,
    /// The steps so far, for the report.
    pub done: RefCell<Vec<Step>>,
}

/// One line of the report.
#[derive(Debug, Clone, Serialize)]
pub struct Step {
    /// Its folder.
    pub name: String,
    /// How long it took, also if that was in an earlier run.
    pub seconds: f64,
    /// Whether an earlier run had finished it.
    pub reused: bool,
}

/// Where a step works.
pub struct Place {
    /// The unfinished folder.
    pub folder: PathBuf,
    name: String,
}

impl Place {
    /// The name of a file in it as seen from the folder of all steps, where
    /// the tools run. It is always plain ASCII.
    pub fn arg(&self, file: &str) -> String {
        format!("{}/{file}", self.name)
    }
}

/// A finished step.
pub struct Done<T> {
    /// Stands for everything the step was made from.
    pub key: String,
    /// What it found out.
    pub result: T,
    /// Its folder.
    pub folder: PathBuf,
    name: String,
}

impl<T> Done<T> {
    /// Like [`Place::arg`].
    pub fn arg(&self, file: &str) -> String {
        format!("{}/{file}", self.name)
    }
}

#[derive(Serialize, Deserialize)]
struct Record<T> {
    key: String,
    seconds: f64,
    files: Vec<Listed>,
    result: T,
}

impl<'a> Stages<'a> {
    /// Steps in `folder`, which must exist.
    pub fn new(folder: &'a Path, say: &'a dyn Fn(&str), tools: &'a str) -> Stages<'a> {
        Stages {
            folder,
            say,
            tools,
            done: RefCell::default(),
        }
    }

    /// Returns the finished step, or makes it. `made_from` lists everything
    /// that decides the result: inputs, settings and tools.
    pub fn run<T: Serialize + DeserializeOwned>(
        &self,
        name: &str,
        made_from: &[&str],
        make: impl FnOnce(&Place) -> Result<T, Problem>,
    ) -> Result<Done<T>, Problem> {
        let key = files::hash_texts([FORMAT, name, self.tools].iter().chain(made_from));
        let folder = self.folder.join(name);
        let found = finished(&folder, &key);
        let reused = found.is_some();
        let record = match found {
            Some(record) => record,
            None => self.make(name, &folder, key, make)?,
        };
        if reused {
            (self.say)("      Already done.");
        }
        self.done.borrow_mut().push(Step {
            name: name.into(),
            seconds: record.seconds,
            reused,
        });
        Ok(Done {
            key: record.key,
            result: record.result,
            folder,
            name: name.into(),
        })
    }

    fn make<T: Serialize>(
        &self,
        name: &str,
        folder: &Path,
        key: String,
        make: impl FnOnce(&Place) -> Result<T, Problem>,
    ) -> Result<Record<T>, Problem> {
        let started = Instant::now();
        let place = Place {
            name: format!("{name}.part"),
            folder: folder.with_file_name(format!("{name}.part")),
        };
        files::remove(folder)?;
        files::remove(&place.folder)?;
        fs::create_dir_all(&place.folder).map_err(at(&place.folder))?;
        let result = make(&place)?;
        let record = Record {
            key,
            files: files::list(&place.folder)?,
            seconds: started.elapsed().as_secs_f64(),
            result,
        };
        let path = place.folder.join(RECORD);
        let text = serde_json::to_vec(&record).map_err(|e| at(&path)(e.into()))?;
        files::write(&path, &text)?;
        files::rename(&place.folder, folder)?;
        (self.say)(&format!("      Done in {}.", duration(started.elapsed())));
        Ok(record)
    }
}

/// The record of a step, if it is complete, unchanged and made from the same.
fn finished<T: DeserializeOwned>(folder: &Path, key: &str) -> Option<Record<T>> {
    let text = files::read_small(&folder.join(RECORD), RECORD_LIMIT).ok()?;
    let record: Record<T> = serde_json::from_slice(&text).ok()?;
    let same = |file: &Listed| {
        let path = folder.join(&file.path);
        fs::metadata(&path).is_ok_and(|data| data.len() == file.bytes)
            && files::hash(&path).is_ok_and(|hash| hash == file.sha256)
    };
    (record.key == key && record.files.iter().all(same)).then_some(record)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::Temp;
    use std::cell::Cell;

    #[test]
    fn a_finished_step_is_reused_only_while_everything_fits() {
        let temp = Temp::new("stage");
        let folder = temp.path("");
        let said = RefCell::new(String::new());
        let say = |text: &str| said.borrow_mut().push_str(text);
        let stages = Stages::new(&folder, &say, "");
        let made = Cell::new(0);
        let run = |video: &str, setting: &str| {
            let done = stages.run("frames", &[video, setting], |place| {
                assert_eq!(place.arg("a.txt"), "frames.part/a.txt");
                fs::write(place.folder.join("a.txt"), video).unwrap();
                made.set(made.get() + 1);
                Ok(made.get())
            });
            let done = done.unwrap();
            assert_eq!(done.arg("a.txt"), "frames/a.txt");
            assert_eq!(
                fs::read_to_string(done.folder.join("a.txt")).unwrap(),
                video
            );
            done.result
        };
        assert_eq!(run("video 1", "fast"), 1);
        assert_eq!(run("video 1", "fast"), 1);
        assert!(said.borrow().contains("Already done"));
        // Another setting, another video, and the first ones again.
        assert_eq!(run("video 1", "slow"), 2);
        assert_eq!(run("video 2", "slow"), 3);
        assert_eq!(run("video 1", "fast"), 4);
        // A changed file of the same size, a shorter one, and a lost one.
        fs::write(temp.path("frames/a.txt"), "VIDEO 1").unwrap();
        assert_eq!(run("video 1", "fast"), 5);
        fs::write(temp.path("frames/a.txt"), "video").unwrap();
        assert_eq!(run("video 1", "fast"), 6);
        fs::remove_file(temp.path("frames/a.txt")).unwrap();
        assert_eq!(run("video 1", "fast"), 7);
        // A damaged record.
        fs::write(temp.path("frames").join(RECORD), "{").unwrap();
        assert_eq!(run("video 1", "fast"), 8);
        let done = stages.done.borrow();
        assert_eq!(done.iter().filter(|step| step.reused).count(), 1);
    }

    #[test]
    fn an_interrupted_step_starts_again_from_nothing() {
        let temp = Temp::new("interrupted");
        let folder = temp.path("");
        let stages = Stages::new(&folder, &|_| {}, "");
        let stopped = stages.run::<()>("scan", &[], |place| {
            fs::write(place.folder.join("half.ply"), "ply").unwrap();
            Err(Problem::TookTooLong(1))
        });
        assert!(stopped.is_err());
        assert!(temp.path("scan.part/half.ply").exists());
        assert!(!temp.path("scan").exists());
        stages
            .run("scan", &[], |place| {
                assert!(!place.folder.join("half.ply").exists());
                Ok(())
            })
            .unwrap();
        assert!(!temp.path("scan.part").exists());
    }
}
