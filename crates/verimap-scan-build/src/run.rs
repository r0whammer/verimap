//! Runs outside programs: with arguments instead of a shell, within limits, and
//! without leaving one behind.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, PipeReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::files;
use crate::problem::{Problem, at};

/// Most bytes kept of what one program writes.
const LOG_LIMIT: usize = 8 << 20;
/// Longest line that is looked at, and lines kept for an error message.
const LINE_LIMIT: usize = 400;
const LINES_KEPT: usize = 6;

/// What a build may use.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// When to stop.
    pub deadline: Instant,
    /// The same in minutes from the start, for the message.
    pub minutes: u64,
    /// Largest size of the watched folder.
    pub most_bytes: u64,
    /// Space that must stay free on its drive.
    pub least_free: u64,
}

/// Keeps an eye on the limits and tells how far things are.
#[derive(Clone, Copy)]
pub struct Watch<'a> {
    /// Tells the user something.
    pub say: &'a dyn Fn(&str),
    /// The folder that grows while tools run.
    pub folder: &'a Path,
    /// The limits.
    pub limits: Limits,
    /// Free bytes on the drive of a folder, if that can be found out.
    pub free_space: fn(&Path) -> io::Result<u64>,
    /// How often to look at a running tool.
    pub tick: Duration,
    /// How often to check the limits while it runs.
    pub check: Duration,
    /// How often to tell the user that it still runs.
    pub news: Duration,
}

/// One start of a program.
pub struct Call<'a> {
    /// Name for messages.
    pub tool: &'a str,
    /// The program file.
    pub program: &'a Path,
    /// Its arguments, passed on as they are.
    pub args: Vec<OsString>,
    /// The folder it runs in.
    pub folder: &'a Path,
    /// Where to keep what it writes.
    pub log: PathBuf,
    /// Folders where it finds more libraries.
    pub libraries: &'a [PathBuf],
}

fn gigabytes(bytes: u64) -> String {
    format!("{}.{} GB", bytes / 1_000_000_000, bytes / 100_000_000 % 10)
}

/// "1 min 5 s".
pub fn duration(time: Duration) -> String {
    match time.as_secs() {
        seconds @ 0..60 => format!("{seconds} s"),
        seconds => format!("{} min {} s", seconds / 60, seconds % 60),
    }
}

impl Watch<'_> {
    /// Fails if a limit is reached.
    pub fn check(&self) -> Result<(), Problem> {
        if Instant::now() >= self.limits.deadline {
            return Err(Problem::TookTooLong(self.limits.minutes));
        }
        let used = files::size(self.folder);
        if used > self.limits.most_bytes {
            return Err(Problem::DiskFull(format!(
                "{} already holds {}, and the limit is {} (--max-gb)",
                self.folder.display(),
                gigabytes(used),
                gigabytes(self.limits.most_bytes)
            )));
        }
        match (self.free_space)(self.folder) {
            Ok(free) if free < self.limits.least_free => Err(Problem::DiskFull(format!(
                "Only {} are free on the drive of {}, and {} must stay free",
                gigabytes(free),
                self.folder.display(),
                gigabytes(self.limits.least_free)
            ))),
            // Not knowing is no reason to stop.
            _ => Ok(()),
        }
    }

    /// Runs a program to its end and keeps what it writes in the log.
    pub fn run(&self, call: &Call<'_>) -> Result<(), Problem> {
        self.run_and_read(call, |output, log| {
            log.copy(output);
            Ok(())
        })
    }

    /// Runs a program to its end while `read` takes its standard output.
    /// Whatever happens, the program has ended when this returns.
    pub fn run_and_read<T: Send>(
        &self,
        call: &Call<'_>,
        read: impl FnOnce(PipeReader, &Log) -> Result<T, Problem> + Send,
    ) -> Result<T, Problem> {
        self.check()?;
        let log = Log::new(File::create(&call.log).map_err(at(&call.log))?);
        let (output, output_end) = io::pipe().map_err(at(call.program))?;
        let (errors, errors_end) = io::pipe().map_err(at(call.program))?;
        let mut command = Command::new(call.program);
        command
            .args(&call.args)
            .current_dir(call.folder)
            .env("PATH", search_path(call.libraries))
            .stdin(Stdio::null())
            .stdout(output_end)
            .stderr(errors_end);
        let started = command.spawn();
        // It holds our ends of the pipes. They must close, or reading never ends.
        drop(command);
        let mut child = Running(started.map_err(|error| Problem::MissingTool {
            name: call.tool.into(),
            detail: format!("{}: {error}", call.program.display()),
        })?);

        let (status, result) = thread::scope(|scope| {
            let result = scope.spawn(|| read(output, &log));
            scope.spawn(|| log.copy(errors));
            let status = self.wait(&mut child.0, &log);
            child.stop();
            (status, result.join())
        });
        let status = status?;
        if !status.success() {
            self.check()?;
            return Err(failure(call, status, &log.last_words()));
        }
        result.unwrap_or_else(|_| Err(Problem::bad(call.tool, "its output is not understood")))
    }

    fn wait(&self, child: &mut Child, log: &Log) -> Result<ExitStatus, Problem> {
        let started = Instant::now();
        let (mut checked, mut told) = (started, started);
        loop {
            if let Some(status) = child.try_wait().map_err(at(self.folder))? {
                return Ok(status);
            }
            if checked.elapsed() >= self.check {
                checked = Instant::now();
                self.check()?;
            }
            if told.elapsed() >= self.news {
                told = Instant::now();
                let count = log.lock().count.clone().unwrap_or_default();
                (self.say)(&format!("      {}{count}", duration(started.elapsed())));
            }
            thread::sleep(self.tick);
        }
    }
}

fn failure(call: &Call<'_>, status: ExitStatus, last_words: &str) -> Problem {
    let lower = last_words.to_lowercase();
    let full = ["no space left", "disk is full", "not enough space"];
    if full.iter().any(|sign| lower.contains(sign)) {
        return Problem::DiskFull(format!("{} could not write its files", call.tool));
    }
    Problem::ToolFailed {
        tool: call.tool.into(),
        code: status.code(),
        detail: last_words.into(),
        log: call.log.clone(),
    }
}

/// The usual search path with more folders in front. A folder whose name
/// cannot be part of a search path is left out; the tool then says what it
/// misses.
fn search_path(first: &[PathBuf]) -> OsString {
    let usual = std::env::var_os("PATH").unwrap_or_default();
    let all = first.iter().cloned().chain(std::env::split_paths(&usual));
    std::env::join_paths(all).unwrap_or(usual)
}

/// A program that is ended when this goes away, also after a panic.
struct Running(Child);

impl Running {
    fn stop(&mut self) {
        // Both fail only if it has already ended.
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Keeps what a program writes, up to a limit, and its last lines.
pub struct Log(Mutex<Kept>);

struct Kept {
    file: File,
    room: usize,
    last: VecDeque<String>,
    count: Option<String>,
}

impl Log {
    fn new(file: File) -> Log {
        Log(Mutex::new(Kept {
            file,
            room: LOG_LIMIT,
            last: VecDeque::new(),
            count: None,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn last_words(&self) -> String {
        let lines: Vec<_> = self.lock().last.iter().cloned().collect();
        lines.join("\n")
    }

    /// Reads to the end, so that the program never waits for a full pipe.
    pub fn copy(&self, mut source: impl Read) {
        let mut buffer = vec![0; 1 << 16];
        let mut line = Vec::new();
        while let Ok(count @ 1..) = source.read(&mut buffer) {
            let fresh = buffer.get(..count).unwrap_or_default();
            self.lock().store(fresh);
            for &byte in fresh {
                if byte == b'\n' || byte == b'\r' {
                    self.lock().line(&line);
                    line.clear();
                } else if line.len() < LINE_LIMIT {
                    line.push(byte);
                }
            }
        }
        self.lock().line(&line);
    }
}

impl Kept {
    fn store(&mut self, fresh: &[u8]) {
        let fits = fresh.get(..self.room).unwrap_or(fresh);
        self.room -= fits.len();
        // If the disk is full, the check of the limits says so.
        let _ = self.file.write_all(fits);
    }

    fn line(&mut self, line: &[u8]) {
        let line = plain(&String::from_utf8_lossy(line));
        if line.is_empty() {
            return;
        }
        self.count = count(&line).or(self.count.take());
        self.last.push_back(line);
        if self.last.len() > LINES_KEPT {
            self.last.pop_front();
        }
    }
}

/// The text without colors and other control characters, so that a tool
/// cannot do anything to the user's terminal.
fn plain(line: &str) -> String {
    let mut parts = line.split("\u{1b}[");
    let first = parts.next().unwrap_or_default();
    // A color ends with the first letter.
    let rest = parts.map(|part| {
        let (_, after) = part.split_once(|c: char| c.is_ascii_alphabetic())?;
        Some(after)
    });
    let text: String = [Some(first)].into_iter().chain(rest).flatten().collect();
    let shown: String = text.chars().filter(|c| !c.is_control()).collect();
    shown.trim().into()
}

/// How far a tool is, from lines like "Processed file [12/259]", "Registering
/// image #7 (num_reg_frames=17)" and "step   8601/30000 ( 28%)".
fn count(line: &str) -> Option<String> {
    let number = |text: &str| text.trim().parse::<u64>().ok();
    if let Some((_, placed)) = line.split_once("num_reg_frames=") {
        let placed = number(placed.trim_end_matches(')'))?;
        return Some(format!(", {placed} pictures placed"));
    }
    let steps = if let Some(step) = line.strip_prefix("step ") {
        step.split_whitespace().next()?
    } else {
        line.rsplit_once('[')?.1.split_once(']')?.0
    };
    let (done, all) = steps.split_once('/')?;
    Some(format!(", {} of {}", number(done)?, number(all)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::support::{Temp, args, watch};
    use std::cell::RefCell;
    use std::fs;

    fn call<'a>(temp: &Temp, program: &'a Path, folder: &'a Path) -> Call<'a> {
        Call {
            tool: "Stand-in",
            program,
            args: args(&["a b", "\"ü\" & echo", "%PATH%"]),
            folder,
            log: temp.path("log.txt"),
            libraries: &[],
        }
    }

    #[test]
    fn arguments_arrive_unchanged_and_output_is_kept() {
        let temp = Temp::new("run");
        temp.write("hello.txt", "on stdout\n");
        let tool = temp.tool("tool", "say first\nprint hello.txt");
        let folder = temp.path("");
        watch(&folder, &|_| {})
            .run(&call(&temp, &tool, &folder))
            .unwrap();
        let calls = fs::read_to_string(temp.path("calls.txt")).unwrap();
        assert_eq!(calls, "tool a b \"ü\" & echo %PATH%\n");
        let log = fs::read_to_string(temp.path("log.txt")).unwrap();
        assert!(log.contains("first") && log.contains("on stdout"), "{log}");
    }

    #[test]
    fn a_failure_reports_the_last_lines_and_the_code() {
        let temp = Temp::new("fail");
        let folder = temp.path("");
        let tool = temp.tool("tool", "say one\nsay \u{1b}[0;93mtwo\u{7}\nexit 3");
        let error = watch(&folder, &|_| {}).run(&call(&temp, &tool, &folder));
        let Err(Problem::ToolFailed { code, detail, .. }) = error else {
            panic!("{error:?}");
        };
        assert_eq!((code, detail.as_str()), (Some(3), "one\ntwo"));

        let tool = temp.tool("full", "say write: No space left on device\nexit 1");
        let error = watch(&folder, &|_| {}).run(&call(&temp, &tool, &folder));
        assert!(matches!(error, Err(Problem::DiskFull(_))), "{error:?}");
    }

    #[test]
    fn a_missing_program_and_a_missing_log_folder_are_reported() {
        let temp = Temp::new("missing");
        let folder = temp.path("");
        let tool = temp.path("nothing.exe");
        let mut call = call(&temp, &tool, &folder);
        let error = watch(&folder, &|_| {}).run(&call);
        assert!(
            matches!(error, Err(Problem::MissingTool { .. })),
            "{error:?}"
        );
        call.log = temp.path("no/log.txt");
        let error = watch(&folder, &|_| {}).run(&call);
        assert!(matches!(error, Err(Problem::File { .. })), "{error:?}");
    }

    #[test]
    fn a_program_over_the_time_limit_is_ended() {
        let temp = Temp::new("slow");
        let folder = temp.path("");
        let tool = temp.tool("tool", "say file [3/9]\nwait 60");
        let said = RefCell::new(Vec::new());
        let say = |text: &str| said.borrow_mut().push(text.to_string());
        let mut watch = watch(&folder, &say);
        watch.limits.deadline = Instant::now() + Duration::from_secs(2);
        watch.news = Duration::from_millis(200);
        let started = Instant::now();
        let error = watch.run(&call(&temp, &tool, &folder));
        assert!(matches!(error, Err(Problem::TookTooLong(2))), "{error:?}");
        assert!(started.elapsed() < Duration::from_secs(30));
        let said = said.borrow().join("\n");
        assert!(said.contains("0 s, 3 of 9"), "{said}");
        // It is not even started once the time is over.
        fs::remove_file(temp.path("calls.txt")).unwrap();
        assert!(watch.run(&call(&temp, &tool, &folder)).is_err());
        assert!(!temp.path("calls.txt").exists());
    }

    #[test]
    fn a_full_disk_stops_a_running_program() {
        let temp = Temp::new("disk");
        let folder = temp.path("");
        let tool = temp.tool("tool", "wait 60");
        let mut small = watch(&folder, &|_| {});
        small.limits.most_bytes = files::size(&folder) + 5;
        let started = Instant::now();
        // The call list and the plan are already there; the log is not.
        let error = small.run_and_read(&call(&temp, &tool, &folder), |mut output, _| {
            fs::write(folder.join("large"), [0; 100]).unwrap();
            output.read_to_end(&mut Vec::new()).unwrap();
            Ok(())
        });
        let Err(Problem::DiskFull(text)) = error else {
            panic!("{error:?}");
        };
        assert!(text.contains("--max-gb"), "{text}");
        assert!(started.elapsed() < Duration::from_secs(30));

        let mut full = watch(&folder, &|_| {});
        full.free_space = |_| Ok(2_345_678_901);
        full.limits.least_free = 5_000_000_000;
        let error = full.check().unwrap_err().to_string();
        assert!(error.contains("Only 2.3 GB are free"), "{error}");
        full.free_space = |_| Err(io::ErrorKind::Unsupported.into());
        full.check().unwrap();
    }

    #[test]
    fn a_reader_that_gives_up_does_not_leave_the_program_behind() {
        let temp = Temp::new("reader");
        let folder = temp.path("");
        temp.write("much.bin", vec![b'x'; 1 << 20]);
        let tool = temp.tool("tool", "print much.bin");
        let watch = watch(&folder, &|_| {});
        let error = watch.run_and_read(&call(&temp, &tool, &folder), |_, _| {
            Err::<(), _>(Problem::bad("Stand-in", "no"))
        });
        assert!(matches!(error, Err(Problem::BadOutput { .. })), "{error:?}");
        let error = watch.run_and_read(&call(&temp, &tool, &folder), |_, _| {
            Err::<(), _>([].into_iter().next().unwrap())
        });
        assert!(matches!(error, Err(Problem::BadOutput { .. })), "{error:?}");
    }

    #[test]
    fn long_output_is_cut_and_drained() {
        let temp = Temp::new("long");
        let log = Log::new(File::create(temp.path("log.txt")).unwrap());
        log.lock().room = 10;
        let mut text = "x".repeat(LINE_LIMIT + 50) + "\r";
        text += &(0..20).map(|n| format!("{n}\n\n")).collect::<String>();
        log.copy(text.as_bytes());
        assert_eq!(files::size(&temp.path("log.txt").with_file_name("")), 10);
        assert_eq!(log.last_words(), "14\n15\n16\n17\n18\n19");
        log.copy(&*vec![b'y'; LINE_LIMIT + 50]);
        assert_eq!(log.lock().last.back().unwrap().len(), LINE_LIMIT);
    }

    #[test]
    fn progress_is_read_from_known_lines_only() {
        for (line, expected) in [
            ("I2026] Processed file [12/259]", Some(", 12 of 259")),
            ("#253 (num_reg_frames=17)", Some(", 17 pictures placed")),
            ("(num_reg_frames=many)", None),
            (
                "step   8601/30000 ( 28%)  splats 300000",
                Some(", 8601 of 30000"),
            ),
            ("step ", None),
            ("[a/b]", None),
            ("[1/b]", None),
            ("[12]", None),
            ("[12/13", None),
            ("nothing", None),
        ] {
            assert_eq!(count(line).as_deref(), expected, "{line}");
        }
        assert_eq!(plain("a\u{1b}[31mb\u{1b}[c\u{1b}["), "ab");
        assert_eq!(duration(Duration::from_secs(59)), "59 s");
        assert_eq!(duration(Duration::from_secs(125)), "2 min 5 s");
        let extra = ["C:/extra".into()];
        let path = search_path(&extra);
        assert!(path.to_string_lossy().starts_with("C:/extra") || cfg!(not(windows)));
        assert!(!search_path(&["a\"b:c;d".into()]).is_empty());
    }
}
