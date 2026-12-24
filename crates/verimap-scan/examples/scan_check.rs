//! How long it takes to check and save a scan.
//!
//! `just scan-check-bench` uses made-up scans of 300 thousand and 2 million
//! splats in a temporary folder, and removes them at the end. The files were
//! just written, so the system still has them in memory: reading them from a
//! slow disk takes longer.
#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use std::{
    fs::File,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

use sha2::{Digest, Sha256};
use verimap_scan::*;

#[path = "../tests/made_up/mod.rs"]
mod made_up;

const RUNS: usize = 5;

/// A file as Spirula writes it, with 62 values for each splat.
fn large_file(folder: &Path, count: usize) -> PathBuf {
    let mut names = made_up::splat_names(45);
    names.extend(["nx", "ny", "nz"].map(String::from));
    let mut splat = made_up::splat(45, 1.0);
    splat.extend([0.0; 3]);
    let one = made_up::ply(&names, &[splat.clone()]);
    let header = String::from_utf8_lossy(&one[..one.len() - splat.len() * 4]);
    let header = header.replace("vertex 1\n", &format!("vertex {count}\n"));
    let path = folder.join("large.ply");
    let mut file = BufWriter::new(File::create(&path).unwrap());
    file.write_all(header.as_bytes()).unwrap();
    for index in 0..count {
        splat[0] = (index % 1000) as f32 * 0.01;
        for value in &splat {
            file.write_all(&value.to_le_bytes()).unwrap();
        }
    }
    file.flush().unwrap();
    path
}

/// Prints the median and the longest time of some runs, in milliseconds.
fn time<T>(what: &str, mut work: impl FnMut(usize) -> T) {
    let mut times: Vec<f64> = (0..RUNS)
        .map(|run| {
            let start = Instant::now();
            work(run);
            start.elapsed().as_secs_f64() * 1000.0
        })
        .collect();
    times.sort_by(f64::total_cmp);
    println!(
        "| {what} | {:.0} | {:.0} |",
        times[RUNS / 2],
        times[RUNS - 1]
    );
}

fn measure(path: PathBuf) {
    let temp = made_up::Folder::new();
    let mut hasher = Sha256::new();
    let bytes = io::copy(&mut File::open(&path).unwrap(), &mut hasher).unwrap();
    let sha256 = FileHash::from_bytes(hasher.finalize().into());
    let build = Build {
        splats: PartFile { path, sha256 },
        ..made_up::build(temp.path(), 1)
    };
    let room = |name: String| RoomScans::open(&temp.path().join(name), made_up::room()).unwrap();
    let scans = room("first".to_owned());
    let scan = scans.add(&build).unwrap();
    let count = scan.manifest().file(&Kind::Splats).unwrap().count;
    println!("\n{count} splats, {} MB\n", bytes / 1_000_000);
    println!("| Step | Median, ms | Longest, ms |\n| --- | --- | --- |");
    time("Open (`load`)", |_| scans.load(1).unwrap());
    time("Check everything (`verify`)", |_| scans.verify(1).unwrap());
    time("Check, copy and save (`accept`)", |run| {
        room(format!("copy-{run}"))
            .accept(&temp.path().join("first").join("v1"))
            .unwrap()
    });
}

fn main() {
    if cfg!(debug_assertions) {
        println!("This is a debug build. Its times mean nothing.");
    }
    let temp = made_up::Folder::new();
    for count in [300_000, 2_000_000] {
        measure(large_file(temp.path(), count));
    }
}
