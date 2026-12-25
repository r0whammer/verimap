//! A stand-in for COLMAP, ffmpeg and the others in tests. The tests compile
//! it with `rustc` and copy it under each tool's name.
//!
//! It does what the file `<its own path>.plan` says. After a line `on WORD`,
//! the lines up to the next `on` count if one of the arguments contains WORD:
//!
//! ```text
//! say TEXT          write a line to standard error
//! print FILE        write FILE to standard output
//! copy FROM TO      copy a file or folder; {--option} is the argument after it
//! wait SECONDS
//! exit CODE
//! ```
//!
//! Relative FROM and FILE start at the plan's folder, TO at the current one.
//! Every start is noted in `calls.txt` next to the plan. A file `.plan` with
//! only `at FOLDER` means that the plan is in that folder instead.
//!
//! With `--copy-me-to FILE` it copies itself and does nothing else.

use std::io::Write;
use std::path::Path;
use std::{env, fs, process, thread, time::Duration};

fn copy(from: &Path, to: &Path) {
    if from.is_dir() {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            copy(&entry.path(), &to.join(entry.file_name()));
        }
    } else {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::copy(from, to).unwrap();
    }
}

fn main() {
    let me = env::current_exe().unwrap();
    let args: Vec<String> = env::args_os()
        .skip(1)
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    if let [first, to] = &args[..]
        && first == "--copy-me-to"
    {
        fs::copy(&me, to).unwrap();
        return;
    }
    let tool = me.file_stem().unwrap().to_string_lossy();
    let plan_name = format!("{tool}.plan");
    let near = fs::read_to_string(me.with_file_name(&plan_name)).unwrap_or_default();
    let home = match near.strip_prefix("at ") {
        Some(other) => Path::new(other),
        None => me.parent().unwrap(),
    };
    let mut calls = fs::File::options()
        .create(true)
        .append(true)
        .open(home.join("calls.txt"))
        .unwrap();
    calls
        .write_all(format!("{tool} {}\n", args.join(" ")).as_bytes())
        .unwrap();
    let fill = |text: &str| {
        let Some((before, rest)) = text.split_once('{') else {
            return text.to_string();
        };
        let (name, after) = rest.split_once('}').unwrap();
        let place = args.iter().position(|arg| arg == name).unwrap();
        format!("{before}{}{after}", args[place + 1])
    };
    let plan = fs::read_to_string(home.join(&plan_name)).unwrap_or_default();
    let mut active = true;
    for line in plan.lines() {
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        if verb == "on" {
            active = args.iter().any(|arg| arg.contains(rest));
        } else if active {
            match verb {
                "say" => eprintln!("{rest}"),
                "print" => {
                    let content = fs::read(home.join(rest)).unwrap();
                    // The reader may stop early.
                    let _ = std::io::stdout().write_all(&content);
                }
                "copy" => {
                    let (from, to) = rest.split_once(' ').unwrap();
                    copy(&home.join(fill(from)), Path::new(&fill(to)));
                }
                "wait" => thread::sleep(Duration::from_secs(rest.parse().unwrap())),
                "exit" => process::exit(rest.parse().unwrap()),
                _ => panic!("unknown step: {line}"),
            }
        }
    }
}
