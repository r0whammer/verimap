//! How long one update takes, for depth images of the sizes phones produce.
//!
//! Run it with `just surface-coverage-bench`. Every scan is repeated, and the
//! table shows the fastest time of each update as well as the time in the
//! first run, because other programs on the computer slow single runs down.

#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::time::Instant;

use verimap_coverage::{CameraPose, CameraView, CoverageMap, DepthImage, Lens, Settings, Tracking};

#[path = "../tests/scene/mod.rs"]
mod scene;

use scene::{Noise, Rect, Shot, block, shoot_sized, turned, turned_scene};

const RUNS: usize = 5;

/// A room with a few pieces of furniture, not lined up with the axes.
fn furnished(size: [f32; 3]) -> Vec<Rect> {
    let mut scene = block([0.0; 3], size);
    scene.extend(block([0.0, 0.0, 0.8], [0.6, 1.9, 1.8]));
    scene.extend(block([1.5, 0.0, 0.0], [3.0, 0.75, 0.7]));
    scene.extend(block([size[0] - 1.0, 0.0, 1.0], [size[0], 0.45, 3.0]));
    turned_scene(&scene)
}

/// A walk around the room at three heights of view, with typical noise.
fn walk(scene: &[Rect], size: [f32; 3], shots: u16, width: u32, height: u32) -> Vec<Shot> {
    let corners = [(0.25, 0.3), (0.75, 0.3), (0.75, 0.75), (0.25, 0.75)];
    (0..shots)
        .map(|index| {
            let share = f32::from(index) / f32::from(shots) * 12.0;
            let lap = share / 4.0;
            let side = share as usize % 4;
            let part = share - share.floor();
            let ((x0, z0), (x1, z1)) = (corners[side], corners[(side + 1) % 4]);
            let (x, z) = (x0 + (x1 - x0) * part, z0 + (z1 - z0) * part);
            // Look outward, a little ahead: level, down and up.
            let (dx, dz) = (x - 0.5 + (x1 - x0) * 0.4, z - 0.5 + (z1 - z0) * 0.4);
            let tilt = [0.0, -0.45, 0.35][(lap as usize).min(2)];
            let from = [x * size[0], 1.4, z * size[2]];
            let at = [from[0] + dx, 1.4 + tilt, from[2] + dz];
            let noise = Noise {
                pixel: 0.01,
                frame: 0.015,
                seed: index.into(),
            };
            shoot_sized(scene, turned(from), turned(at), noise, width, height)
        })
        .collect()
}

/// Sorted milliseconds: median, 95 of 100, and slowest.
fn summary(mut times: Vec<f64>) -> String {
    times.sort_by(f64::total_cmp);
    let at = |percent: usize| times[(times.len() - 1) * percent / 100];
    format!("{:>7.2} {:>7.2} {:>7.2}", at(50), at(95), at(100))
}

fn measure(name: &str, shots: &[Shot], skip: usize) {
    let mut fastest = vec![f64::MAX; shots.len()];
    let mut first = Vec::new();
    let mut end = String::new();
    for run in 0..RUNS {
        let mut map = CoverageMap::new(Settings::default()).unwrap();
        for (index, shot) in shots.iter().enumerate() {
            let start = Instant::now();
            map.update(&shot.view()).unwrap();
            let time = start.elapsed().as_secs_f64() * 1e3;
            fastest[index] = fastest[index].min(time);
            if run == 0 {
                first.push(time);
            }
        }
        let start = Instant::now();
        let picture = map.top_down();
        end = format!(
            "{:>7} places{}, {}x{} picture from above in {:.1} ms",
            map.patches().count(),
            if map.is_full() { " (full)" } else { "" },
            picture.columns,
            picture.rows,
            start.elapsed().as_secs_f64() * 1e3,
        );
    }
    println!(
        "{name:<22} {} | {} | {end}",
        summary(fastest.split_off(skip)),
        summary(first.split_off(skip)),
    );
}

fn main() {
    let memory = CoverageMap::new(Settings::default())
        .unwrap()
        .memory_bytes();
    println!("Reserved memory: {:.1} MB", memory as f64 / 1e6);
    println!("Milliseconds per update: median, 95 of 100, slowest");
    println!("{:<22} {:<23} | first run", "", "fastest of 5 runs");
    let room = [5.0, 2.5, 4.0];
    let scene = furnished(room);
    for (width, height) in [(160, 90), (160, 120), (320, 240), (640, 480)] {
        let shots = walk(&scene, room, 240, width, height);
        measure(&format!("room, {width}x{height}"), &shots, 0);
    }
    // More surface than fits: the last updates search a full map.
    let hall = [14.0, 3.0, 9.0];
    let shots = walk(&furnished(hall), hall, 900, 160, 90);
    measure("full map, 160x90", &shots, 800);
}
