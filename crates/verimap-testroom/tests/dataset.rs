//! Reads the written files the way another program would, following only the
//! crate's README, and checks them against each other. None of the crate's
//! own geometry code is used, so a mixed-up axis or transform direction
//! cannot cancel itself out.
#![allow(
    clippy::unwrap_used,
    clippy::indexing_slicing,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde_json::Value;

type P = [f64; 3];

fn sub(a: P, b: P) -> P {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: P, b: P) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn length(a: P) -> f64 {
    dot(a, a).sqrt()
}

fn point(value: &Value) -> P {
    [0, 1, 2].map(|i| value[i].as_f64().unwrap())
}

/// A PNG as numbers, row by row.
struct Image {
    width: usize,
    height: usize,
    channels: usize,
    data: Vec<u16>,
}

impl Image {
    fn read(path: &Path) -> Image {
        let file = std::io::BufReader::new(fs::File::open(path).unwrap());
        let mut reader = png::Decoder::new(file).read_info().unwrap();
        let mut bytes = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut bytes).unwrap();
        let data = match info.bit_depth {
            png::BitDepth::Sixteen => {
                let pairs = bytes.chunks(2);
                pairs.map(|b| u16::from_be_bytes([b[0], b[1]])).collect()
            }
            _ => bytes.iter().map(|b| u16::from(*b)).collect(),
        };
        Image {
            width: info.width as usize,
            height: info.height as usize,
            channels: info.color_type.samples(),
            data,
        }
    }

    fn at(&self, x: usize, y: usize) -> &[u16] {
        &self.data[(y * self.width + x) * self.channels..][..self.channels]
    }
}

/// One frame from `transforms.json`.
struct Frame {
    time: f64,
    /// Right, up and backward in the world, then the camera's position.
    columns: [P; 4],
    image: Image,
    depth: Image,
}

struct Data {
    folder: PathBuf,
    lens: Value,
    room: Value,
    frames: Vec<Frame>,
}

impl Data {
    fn generate(name: &str, options: &str) -> Data {
        let id = std::process::id();
        let folder = std::env::temp_dir().join(format!("verimap-testroom-{id}-{name}"));
        let mut args = vec![OsString::from("small"), folder.clone().into()];
        args.extend(options.split_whitespace().map(OsString::from));
        let code = verimap_testroom::cli::main_with(args);
        assert_eq!(
            format!("{code:?}"),
            format!("{:?}", std::process::ExitCode::SUCCESS)
        );
        let json = |file: &str| -> Value {
            serde_json::from_str(&fs::read_to_string(folder.join(file)).unwrap()).unwrap()
        };
        let lens = json("transforms.json");
        let read = |f: &Value| {
            let image = |key: &str| Image::read(&folder.join(f[key].as_str().unwrap()));
            let m =
                |row: usize, column: usize| f["transform_matrix"][row][column].as_f64().unwrap();
            assert_eq!([m(3, 0), m(3, 1), m(3, 2), m(3, 3)], [0.0, 0.0, 0.0, 1.0]);
            Frame {
                time: f["time_s"].as_f64().unwrap(),
                columns: [0, 1, 2, 3].map(|c| [m(0, c), m(1, c), m(2, c)]),
                image: image("file_path"),
                depth: image("depth_file_path"),
            }
        };
        let frames = lens["frames"]
            .as_array()
            .unwrap()
            .iter()
            .map(read)
            .collect();
        Data {
            room: json("room.json"),
            lens,
            frames,
            folder,
        }
    }

    fn number(&self, key: &str) -> f64 {
        self.lens[key].as_f64().unwrap()
    }

    /// World position of the surface seen in the middle of a pixel.
    fn surface(&self, frame: &Frame, x: usize, y: usize) -> P {
        let bent = [
            (x as f64 + 0.5 - self.number("cx")) / self.number("fl_x"),
            (y as f64 + 0.5 - self.number("cy")) / self.number("fl_y"),
        ];
        let (mut u, mut v) = (bent[0], bent[1]);
        for _ in 0..30 {
            let k = self.stretch(u, v);
            (u, v) = (bent[0] / k, bent[1] / k);
        }
        let depth = f64::from(frame.depth.at(x, y)[0]) / 1000.0;
        // The image's y axis points down and the camera looks along -z.
        let [right, up, back, position] = frame.columns;
        [0, 1, 2].map(|i| position[i] + depth * (u * right[i] - v * up[i] - back[i]))
    }

    fn stretch(&self, u: f64, v: f64) -> f64 {
        let r2 = u * u + v * v;
        1.0 + self.number("k1") * r2 + self.number("k2") * r2 * r2
    }

    /// Pixel position and depth of a world point.
    fn project(&self, frame: &Frame, p: P) -> (f64, f64, f64) {
        let [right, up, back, position] = frame.columns;
        let d = sub(p, position);
        let z = -dot(d, back);
        let (u, v) = (dot(d, right) / z, -dot(d, up) / z);
        let k = self.stretch(u, v);
        (
            self.number("cx") + self.number("fl_x") * k * u,
            self.number("cy") + self.number("fl_y") * k * v,
            z,
        )
    }

    /// The lines of a COLMAP file as words.
    fn colmap(&self, file: &str) -> Vec<Vec<String>> {
        let text = fs::read_to_string(self.folder.join("sparse/0").join(file)).unwrap();
        let words = |line: &str| line.split(' ').map(String::from).collect();
        text.lines().map(words).collect()
    }
}

impl Drop for Data {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.folder).unwrap();
    }
}

/// One lap in larger frames, shared by most tests. Every frame falls on a
/// motion reading: 25 frames in 20 s are 0.8 s apart.
static WALK: LazyLock<Data> = LazyLock::new(|| {
    let data = Data::generate("walk", "--size 135x240 --frames 25 --distortion");
    assert_eq!(data.frames.len(), 25);
    data
});

fn numbers(words: &[String]) -> Vec<f64> {
    words.iter().map(|w| w.parse().unwrap()).collect()
}

#[test]
fn both_camera_formats_describe_the_same_cameras() {
    let camera = WALK.colmap("cameras.txt");
    assert_eq!(camera[0][1], "OPENCV");
    let keys = ["w", "h", "fl_x", "fl_y", "cx", "cy", "k1", "k2", "p1", "p2"];
    assert_eq!(numbers(&camera[0][2..]), keys.map(|key| WALK.number(key)));
    let images = WALK.colmap("images.txt");
    assert_eq!(images.len(), 2 * WALK.frames.len());
    for (line, frame) in images.iter().step_by(2).zip(&WALK.frames) {
        let n = numbers(&line[1..8]);
        let (w, x, y, z) = (n[0], n[1], n[2], n[3]);
        // World to camera, with camera axes right, down and forward.
        let rows = [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ];
        let [right, up, back, position] = frame.columns;
        let flip = |v: P| v.map(|c| -c);
        for (row, axis) in rows.iter().zip([right, flip(up), flip(back)]) {
            assert!(length(sub(*row, axis)) < 1e-12);
        }
        let moved = [0, 1, 2].map(|i| dot(rows[i], position) + n[4 + i]);
        assert!(length(moved) < 1e-12, "{moved:?}");
    }
}

/// The listed points lie where the poses, the lens and the depth say, and the
/// pictures show their color there. Flipped or turned pictures would not.
#[test]
fn known_points_appear_at_their_pixels() {
    let images = WALK.colmap("images.txt");
    let points = WALK.colmap("points3D.txt");
    let (mut same_depth, mut views) = (0, 0);
    let mut color_error = [0.0; 4];
    for line in &points {
        let n = numbers(line);
        let position = [n[1], n[2], n[3]];
        for view in n[8..].chunks(2) {
            let (image, index) = (view[0] as usize - 1, view[1] as usize);
            let listed = numbers(&images[2 * image + 1][3 * index..][..3]);
            assert_eq!(listed[2], n[0]);
            let frame = &WALK.frames[image];
            let (x, y, z) = WALK.project(frame, position);
            assert!((x - listed[0]).abs() + (y - listed[1]).abs() < 1e-6);
            let (x, y) = (x as usize, y as usize);
            let depth = f64::from(frame.depth.at(x, y)[0]) / 1000.0;
            same_depth += usize::from((depth - z).abs() < 0.03 * z);
            views += 1;
            let (w, h) = (frame.image.width - 1, frame.image.height - 1);
            let turned = [(x, y), (w - x, y), (x, h - y), (w - x, h - y)];
            // Compare hues, because brightness also depends on the lamp.
            let hue = |c: [f64; 3]| c.map(|v| v / (c[0] + c[1] + c[2]).max(1.0));
            let expected = hue([n[4], n[5], n[6]]);
            for (error, (x, y)) in color_error.iter_mut().zip(turned) {
                let c = frame.image.at(x, y);
                let seen = hue([0, 1, 2].map(|i| f64::from(c[i])));
                *error += length(sub(seen, expected));
            }
        }
    }
    assert!(views > 4000, "{views}");
    assert!(same_depth * 100 > views * 95, "{same_depth} of {views}");
    let [upright, flipped @ ..] = color_error;
    for other in flipped {
        assert!(upright < 0.5 * other, "{color_error:?}");
    }
}

/// How far a point is from the surface of a box in `room.json`; negative
/// inside.
fn gap(solid: &Value, p: P) -> f64 {
    let d = sub(p, point(&solid["center_m"]));
    let (sin, cos) = solid["yaw_deg"].as_f64().unwrap().to_radians().sin_cos();
    let on_box = [cos * d[0] + sin * d[1], cos * d[1] - sin * d[0], d[2]];
    let size = point(&solid["size_m"]);
    let beyond = [0, 1, 2].map(|i| on_box[i].abs() - size[i] / 2.0);
    let outside = length(beyond.map(|b| b.max(0.0)));
    outside + beyond[0].max(beyond[1]).max(beyond[2]).min(0.0)
}

#[test]
fn depth_lies_on_the_rooms_surfaces() {
    let solids = WALK.room["solids"].as_array().unwrap();
    for frame in &WALK.frames {
        for (x, y) in (0..135 * 240).step_by(223).map(|i| (i % 135, i / 135)) {
            let p = WALK.surface(frame, x, y);
            let nearest = solids
                .iter()
                .map(|s| gap(s, p))
                .fold(f64::INFINITY, f64::min);
            // Depth is stored in whole millimeters.
            assert!(nearest.abs() < 1e-3, "{p:?} is {nearest} m off");
        }
    }
}

/// Measures the known distances as a scan would: find each end in the
/// frames, take the depth there and compute the position.
#[test]
fn known_distances_follow_from_poses_and_depth() {
    let measure = |end: P| -> P {
        let mut found = Vec::new();
        for frame in &WALK.frames {
            let (px, py, z) = WALK.project(frame, end);
            if z < 0.0 || !(1.0..134.0).contains(&px) || !(1.0..239.0).contains(&py) {
                continue;
            }
            // An edge may fall beside the pixel, so look at its neighbors.
            let (x, y) = (px as usize, py as usize);
            let near = (0..9).map(|i| WALK.surface(frame, x + i % 3 - 1, y + i / 3 - 1));
            let off = |p: &P| length(sub(*p, end));
            let best = near.min_by(|a, b| off(a).total_cmp(&off(b))).unwrap();
            // Otherwise something stands in front.
            if off(&best) < 0.05 {
                found.push(best);
            }
        }
        assert!(found.len() >= 2, "{end:?} is hidden");
        [0, 1, 2].map(|i| found.iter().map(|p| p[i]).sum::<f64>() / found.len() as f64)
    };
    let distances = WALK.room["known_distances"].as_array().unwrap();
    assert_eq!(distances.len(), 7);
    for d in distances {
        let measured = length(sub(
            measure(point(&d["from_m"])),
            measure(point(&d["to_m"])),
        ));
        let truth = d["distance_m"].as_f64().unwrap();
        // One pixel covers about 1 cm here, and there are two ends.
        assert!((measured - truth).abs() < 0.025, "{} {measured}", d["name"]);
    }
}

/// A direction in phone axes as a world direction.
fn in_world([right, up, back]: [P; 3], v: P) -> P {
    [0, 1, 2].map(|i| v[0] * right[i] + v[1] * up[i] + v[2] * back[i])
}

/// Turns `v` right-handed about `turn`, by the length of `turn` in radians.
fn rotate(v: P, turn: P) -> P {
    let angle = length(turn);
    let k = turn.map(|c| c / angle);
    let cross = [
        k[1] * v[2] - k[2] * v[1],
        k[2] * v[0] - k[0] * v[2],
        k[0] * v[1] - k[1] * v[0],
    ];
    let along = dot(k, v) * (1.0 - angle.cos());
    [0, 1, 2].map(|i| v[i] * angle.cos() + cross[i] * angle.sin() + k[i] * along)
}

/// Adds up the motion readings from the first pose and compares the result
/// with the pose of every later frame.
#[test]
fn motion_readings_lead_from_frame_to_frame() {
    let text = fs::read_to_string(WALK.folder.join("motion.csv")).unwrap();
    let mut lines = text.lines();
    let header = "time_s,gyro_x,gyro_y,gyro_z,accel_x,accel_y,accel_z";
    assert_eq!(lines.next(), Some(header));
    let rows: Vec<Vec<f64>> = lines
        .map(|line| line.split(',').map(|n| n.parse().unwrap()).collect())
        .collect();
    let gravity = WALK.room["walk"]["gravity_mps2"].as_f64().unwrap();
    let mut velocity = point(&WALK.room["walk"]["start_velocity_mps"]);
    let [right, up, back, mut position] = WALK.frames[0].columns;
    let mut axes = [right, up, back];
    let mut frames = WALK.frames.iter().skip(1).peekable();
    let mut checked = 0;
    for pair in rows.windows(2) {
        let dt = pair[1][0] - pair[0][0];
        let mean = |i: usize| (pair[0][i] + pair[1][i]) / 2.0;
        // Half of the turn, the acceleration in between, then the other half.
        let half = |axes: [P; 3]| {
            let turn = in_world(axes, [1, 2, 3].map(|i| mean(i) * dt / 2.0));
            axes.map(|axis| rotate(axis, turn))
        };
        axes = half(axes);
        let mut accel = in_world(axes, [4, 5, 6].map(mean));
        accel[2] -= gravity;
        for i in 0..3 {
            position[i] += velocity[i] * dt + accel[i] * dt * dt / 2.0;
            velocity[i] += accel[i] * dt;
        }
        axes = half(axes);
        if let Some(frame) = frames.next_if(|f| (f.time - pair[1][0]).abs() < 1e-6) {
            let off = length(sub(position, frame.columns[3]));
            assert!(off < 0.01, "{}: {off} m", frame.time);
            for (axis, truth) in axes.iter().zip(frame.columns) {
                assert!(length(sub(*axis, truth)) < 1e-4, "{}", frame.time);
            }
            checked += 1;
        }
    }
    assert_eq!(checked, WALK.frames.len() - 1);
}

#[test]
fn the_mesh_has_the_size_of_the_room() {
    let text = fs::read_to_string(WALK.folder.join("room.ply")).unwrap();
    let (header, body) = text.split_once("end_header\n").unwrap();
    let count = |name: &str| -> usize {
        let line = header.lines().find_map(|l| l.strip_prefix(name)).unwrap();
        line.trim().parse().unwrap()
    };
    let (vertices, faces) = (count("element vertex"), count("element face"));
    let rows: Vec<Vec<f64>> = body
        .lines()
        .map(|line| line.split(' ').map(|n| n.parse().unwrap()).collect())
        .collect();
    assert_eq!(rows.len(), vertices + faces);
    let (points, triangles) = rows.split_at(vertices);
    for i in 0..3 {
        let column = || points.iter().map(|p| p[i]);
        let low = column().fold(f64::INFINITY, f64::min);
        let high = column().fold(f64::NEG_INFINITY, f64::max);
        assert_eq!(low, WALK.room["inside"]["min_m"][i].as_f64().unwrap());
        assert_eq!(high, WALK.room["inside"]["max_m"][i].as_f64().unwrap());
    }
    // Triangles on the floor plane face up.
    let mut floor = 0.0;
    for t in triangles {
        assert_eq!(t[0], 3.0);
        let [a, b, c] = [1, 2, 3].map(|i| &points[t[i] as usize]);
        if [a, b, c].iter().all(|p| p[2] == 0.0) {
            floor += ((b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])) / 2.0;
        }
    }
    assert!((floor - 4.6 * 3.6).abs() < 1e-9, "{floor}");
}

#[test]
fn a_missed_corner_is_in_no_frame() {
    let sees_corner = |data: &Data, corner: &Value| {
        let (low, high) = (point(&corner["min_m"]), point(&corner["max_m"]));
        let inside = |p: P| (0..3).all(|i| p[i] > low[i] - 1e-3 && p[i] < high[i] + 1e-3);
        let pixels = |f: &Frame| (0..f.depth.width * f.depth.height).step_by(7);
        let hit = |f: &Frame, i| inside(data.surface(f, i % f.depth.width, i / f.depth.width));
        data.frames.iter().any(|f| pixels(f).any(|i| hit(f, i)))
    };
    let missed = Data::generate("missed", "--size 68x120 --frames 30 --missed-corner");
    let corner = &missed.room["missed_corner"];
    assert!(!sees_corner(&missed, corner));
    assert!(sees_corner(&WALK, corner));
    assert!(WALK.room["missed_corner"].is_null());
}

/// The glass has depth like any surface, but the picture on it continues
/// behind the wall.
#[test]
fn a_mirror_changes_the_picture_only_where_it_hangs() {
    let size = "--size 68x120 --frames 10";
    let plain = Data::generate("plain", size);
    let mirror = Data::generate("mirror", &format!("{size} --mirror"));
    let corners = mirror.room["mirror_corners_m"].as_array().unwrap();
    let corners: Vec<P> = corners.iter().map(point).collect();
    assert!(plain.room["mirror_corners_m"].is_null());
    let (mut on_glass, mut changed) = (0, 0);
    for (a, b) in plain.frames.iter().zip(&mirror.frames) {
        assert_eq!(a.columns, b.columns);
        for (x, y) in (0..68 * 120).map(|i| (i % 68, i / 68)) {
            let p = mirror.surface(b, x, y);
            let (low, high) = (corners[0], corners[2]);
            let within = |i: usize| p[i] > low[i].min(high[i]) && p[i] < low[i].max(high[i]);
            if (p[1] - low[1]).abs() < 2e-3 && within(0) && within(2) {
                on_glass += 1;
                changed += usize::from(a.image.at(x, y) != b.image.at(x, y));
            } else if p[1] > -1.7 {
                assert_eq!(a.image.at(x, y), b.image.at(x, y), "{p:?}");
            }
        }
    }
    assert!(on_glass > 300, "{on_glass}");
    assert!(changed * 100 > on_glass * 95, "{changed} of {on_glass}");
}
