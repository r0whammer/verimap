//! Writes a generated walk to a folder. The crate's `README.md` describes
//! every file.

use std::fmt::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::{fs, io, thread};

use serde_json::{Value, json};

use crate::math::{V3, hash, unit, v3};
use crate::options::Options;
use crate::render::{Scene, byte};
use crate::room::{Room, Surface};
use crate::walk::{GRAVITY, MOTION_HZ};

/// Marks a folder as made by this tool, so that it may be written again.
const MADE_BY: &str = "verimap-testroom";
/// Points on surfaces that the COLMAP model lists.
const LANDMARKS: u32 = 2000;

/// Generates everything for `options` into `folder`.
///
/// The folder must be new, empty or the result of an earlier run, which is
/// replaced. `transforms.json` is written last: a folder without it is
/// incomplete.
pub fn generate(options: &Options, folder: &Path) -> io::Result<()> {
    let scene = Scene::new(options);
    prepare(folder)?;
    let write = |name: &str, text: String| fs::write(folder.join(name), text);
    write("room.json", pretty(&room_json(&scene)))?;
    write("room.ply", room_ply(&scene.room))?;
    write("motion.csv", motion_csv(&scene))?;
    let (images, points) = landmarks(&scene);
    write("sparse/0/cameras.txt", cameras_txt(&scene))?;
    write("sparse/0/images.txt", images)?;
    write("sparse/0/points3D.txt", points)?;
    write_frames(&scene, folder)?;
    write("transforms.json", pretty(&transforms_json(&scene)))
}

/// Clears an earlier result and creates the folders.
fn prepare(folder: &Path) -> io::Result<()> {
    let known = fs::read_to_string(folder.join("room.json"));
    let ours = known.is_ok_and(|text| text.contains(MADE_BY));
    let used = fs::read_dir(folder).is_ok_and(|mut entries| entries.next().is_some());
    if used && !ours {
        return Err(io::Error::other(
            "the folder holds something else; name a new one",
        ));
    }
    if used {
        for part in ["images", "depth", "sparse"].map(|name| folder.join(name)) {
            if part.exists() {
                fs::remove_dir_all(part)?;
            }
        }
        // Until the new one is written, the folder is incomplete.
        fs::write(folder.join("transforms.json"), "")?;
    }
    for name in ["images", "depth", "sparse/0"] {
        fs::create_dir_all(folder.join(name))?;
    }
    Ok(())
}

fn pretty(value: &Value) -> String {
    format!("{value:#}\n")
}

/// File name shared by a frame's picture and depth.
fn file_name(frame: u32) -> String {
    format!("frame_{frame:05}.png")
}

/// Draws and stores all frames, using every processor core.
fn write_frames(scene: &Scene, folder: &Path) -> io::Result<()> {
    let next = AtomicU32::new(0);
    let work = || -> io::Result<()> {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= scene.options.frames {
                return Ok(());
            }
            let frame = scene.render(i);
            let depth: Vec<u8> = frame
                .depth_mm
                .iter()
                .flat_map(|mm| mm.to_be_bytes())
                .collect();
            let (rgb, gray) = (png::ColorType::Rgb, png::ColorType::Grayscale);
            let picture = png_bytes(scene, rgb, png::BitDepth::Eight, &frame.rgb)?;
            fs::write(folder.join("images").join(file_name(i)), picture)?;
            let depth = png_bytes(scene, gray, png::BitDepth::Sixteen, &depth)?;
            fs::write(folder.join("depth").join(file_name(i)), depth)?;
        }
    };
    let threads = thread::available_parallelism().map_or(1, usize::from);
    thread::scope(|scope| {
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(work)).collect();
        let lost = "a drawing thread stopped";
        let mut results = workers.into_iter().map(|w| w.join().map_err(|_| lost));
        results.try_for_each(|result| result.map_err(io::Error::other)?)
    })
}

fn png_bytes(
    scene: &Scene,
    color: png::ColorType,
    depth: png::BitDepth,
    data: &[u8],
) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, scene.lens.width, scene.lens.height);
    encoder.set_color(color);
    encoder.set_depth(depth);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(data)?;
    writer.finish()?;
    Ok(bytes)
}

/// Camera data in Nerfstudio's form.
fn transforms_json(scene: &Scene) -> Value {
    let lens = &scene.lens;
    let (cx, cy) = lens.center();
    let frame = |i: u32| {
        let pose = scene.pose(i);
        let axis = |x, y, z| pose.rotation.rotate(v3(x, y, z));
        let (r, u, b) = (
            axis(1.0, 0.0, 0.0),
            axis(0.0, 1.0, 0.0),
            axis(0.0, 0.0, 1.0),
        );
        let p = pose.position;
        json!({
            "file_path": format!("images/{}", file_name(i)),
            "depth_file_path": format!("depth/{}", file_name(i)),
            "time_s": scene.time(i),
            "transform_matrix": [
                [r.x, u.x, b.x, p.x],
                [r.y, u.y, b.y, p.y],
                [r.z, u.z, b.z, p.z],
                [0.0, 0.0, 0.0, 1.0],
            ],
        })
    };
    json!({
        "camera_model": "OPENCV",
        "w": lens.width,
        "h": lens.height,
        "fl_x": lens.focal,
        "fl_y": lens.focal,
        "cx": cx,
        "cy": cy,
        "k1": lens.k1,
        "k2": lens.k2,
        "p1": 0.0,
        "p2": 0.0,
        "frames": (0..scene.options.frames).map(frame).collect::<Vec<_>>(),
    })
}

/// The lens as a COLMAP camera with number 1.
fn cameras_txt(scene: &Scene) -> String {
    let lens = &scene.lens;
    let (cx, cy) = lens.center();
    let (w, h, f) = (lens.width, lens.height, lens.focal);
    if scene.options.distortion {
        return format!(
            "1 OPENCV {w} {h} {f} {f} {cx} {cy} {} {} 0 0\n",
            lens.k1, lens.k2
        );
    }
    // Some splat trainers accept only this simpler model.
    format!("1 PINHOLE {w} {h} {f} {f} {cx} {cy}\n")
}

/// COLMAP's `images.txt` and `points3D.txt`: camera poses, and points on
/// surfaces with every frame that sees them directly.
fn landmarks(scene: &Scene) -> (String, String) {
    let poses: Vec<_> = (0..scene.options.frames).map(|i| scene.pose(i)).collect();
    // The points in each image, and how many there are so far.
    let mut lists = vec![(String::new(), 0_u32); poses.len()];
    let mut points = String::new();
    let seed = hash(u64::from(scene.options.seed), 0x9011);
    let (width, height) = (f64::from(scene.lens.width), f64::from(scene.lens.height));
    // Pick random pixels, so that every point is on a surface somebody sees.
    for (pose, id) in poses.iter().cycle().zip(1..=LANDMARKS) {
        let random = |i| unit(hash(hash(seed, u64::from(id)), i));
        let ray = scene.lens.ray(random(1) * width, random(2) * height);
        let hit = scene.room.cast(pose.position, pose.look(ray));
        let Some(hit) = hit.filter(|hit| hit.solid.surface != Surface::Mirror) else {
            continue;
        };
        let V3 { x, y, z } = hit.point;
        let [r, g, b] = <[f64; 3]>::from(hit.color(0.005)).map(|c| byte(c.sqrt()));
        let _ = write!(points, "{id} {x} {y} {z} {r} {g} {b} 0");
        for ((pose, (list, count)), image) in poses.iter().zip(&mut lists).zip(1..) {
            if let Some((px, py)) = scene.view(pose, hit.point) {
                let _ = write!(list, "{px} {py} {id} ");
                let _ = write!(points, " {image} {count}");
                *count += 1;
            }
        }
        points.push('\n');
    }
    let mut images = String::new();
    for ((pose, (list, _)), i) in poses.iter().zip(&lists).zip(0..) {
        let rotation = pose.camera_rotation().inverse();
        let (w, v) = (rotation.w, rotation.v);
        let V3 { x, y, z } = rotation.rotate(pose.position * -1.0);
        let (id, name) = (i + 1, file_name(i));
        let _ = writeln!(
            images,
            "{id} {w} {} {} {} {x} {y} {z} 1 {name}",
            v.x, v.y, v.z
        );
        let _ = writeln!(images, "{}", list.trim_end());
    }
    (images, points)
}

/// Motion sensor readings over the whole walk.
fn motion_csv(scene: &Scene) -> String {
    let mut text = String::from("time_s,gyro_x,gyro_y,gyro_z,accel_x,accel_y,accel_z\n");
    let rate = f64::from(MOTION_HZ);
    let times = (0..).map(|i| f64::from(i) / rate);
    for t in times.take_while(|t| *t <= scene.walk.duration_s()) {
        let motion = scene.walk.motion(t);
        let (g, a) = (motion.gyro, motion.accel);
        let _ = writeln!(text, "{t},{},{},{},{},{},{}", g.x, g.y, g.z, a.x, a.y, a.z);
    }
    text
}

/// The room's exact shape and what to expect from a scan of it.
fn room_json(scene: &Scene) -> Value {
    let mirror = scene.room.mirror_corners();
    json!({
        "made_by": MADE_BY,
        "format": 1,
        "options": scene.options,
        "inside": Room::inside(),
        "solids": scene.room.solids,
        "mirror_corners_m": mirror,
        "missed_corner": scene.options.missed_corner.then(Room::corner),
        "known_distances": scene.room.distances(),
        "walk": {
            "duration_s": scene.walk.duration_s(),
            "start_velocity_mps": scene.walk.velocity(0.0),
            "motion_hz": MOTION_HZ,
            "gravity_mps2": GRAVITY,
        },
    })
}

/// The room's visible sides as a triangle mesh.
fn room_ply(room: &Room) -> String {
    let sides = room.visible_sides();
    let mut text = format!(
        "ply\nformat ascii 1.0\ncomment meters, z up\nelement vertex {}\n\
         property double x\nproperty double y\nproperty double z\n\
         element face {}\nproperty list uchar int vertex_indices\nend_header\n",
        sides.len() * 4,
        sides.len() * 2
    );
    for V3 { x, y, z } in sides.iter().flat_map(|(_, corners)| corners) {
        let _ = writeln!(text, "{x} {y} {z}");
    }
    for i in (0..sides.len()).map(|side| side * 4) {
        let (b, c, d) = (i + 1, i + 2, i + 3);
        let _ = writeln!(text, "3 {i} {b} {c}\n3 {i} {c} {d}");
    }
    text
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use super::*;

    pub(crate) fn tiny() -> Options {
        Options {
            width: 36,
            height: 64,
            frames: 6,
            ..Options::small()
        }
    }

    pub(crate) fn temp(name: &str) -> PathBuf {
        let id = std::process::id();
        let folder = std::env::temp_dir().join(format!("verimap-testroom-{id}-{name}"));
        let _ = fs::remove_dir_all(&folder);
        folder
    }

    /// A short fingerprint (64-bit FNV-1a).
    fn fingerprint<'a>(parts: impl IntoIterator<Item = &'a [u8]>) -> u64 {
        let bytes = parts.into_iter().flatten();
        bytes.fold(0xCBF2_9CE4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01B3)
        })
    }

    /// Windows, Linux, debug and release builds must all produce these
    /// values. After a deliberate change to the room, the walk or the
    /// patterns, replace them with the new ones from the failure message.
    #[test]
    fn output_is_the_same_on_every_computer() {
        let everything = Options {
            seed: 4_000_000_000,
            blur: true,
            dark: true,
            missed_corner: true,
            mirror: true,
            distortion: true,
            ..tiny()
        };
        let prints = [tiny(), everything].map(|options| {
            let scene = Scene::new(&options);
            let (images, points) = landmarks(&scene);
            let texts = [
                pretty(&room_json(&scene)),
                room_ply(&scene.room),
                motion_csv(&scene),
                cameras_txt(&scene),
                images,
                points,
                pretty(&transforms_json(&scene)),
            ];
            let frame = scene.render(1);
            let depth: Vec<_> = frame
                .depth_mm
                .iter()
                .flat_map(|mm| mm.to_le_bytes())
                .collect();
            (
                fingerprint(texts.iter().map(String::as_bytes)),
                fingerprint([&*frame.rgb, &*depth]),
            )
        });
        let expected = [
            (0x5e68_9ba8_2ebf_6d4b, 0xee44_557c_f815_5361),
            (0x863d_c119_dd91_e00c, 0x702b_3aef_c406_7c41),
        ];
        assert_eq!(prints, expected, "new values: {prints:#x?}");
    }

    #[test]
    fn a_folder_is_reused_only_if_this_tool_made_it() {
        let folder = temp("reuse");
        generate(&tiny(), &folder).unwrap();
        let count = |name: &str| fs::read_dir(folder.join(name)).unwrap().count();
        assert_eq!((count("images"), count("depth")), (6, 6));
        // Fewer frames next time must leave none of the old ones behind, and
        // a half-deleted result is no obstacle.
        fs::remove_dir_all(folder.join("depth")).unwrap();
        let fewer = Options {
            frames: 2,
            ..tiny()
        };
        generate(&fewer, &folder).unwrap();
        assert_eq!((count("images"), count("depth")), (2, 2));

        fs::write(folder.join("room.json"), "{}").unwrap();
        let error = generate(&tiny(), &folder).unwrap_err();
        assert!(error.to_string().contains("something else"), "{error}");
        assert_eq!(count("images"), 2);
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn frames_that_cannot_be_written_are_an_error() {
        let scene = Scene::new(&tiny());
        assert!(write_frames(&scene, &temp("missing")).is_err());
    }
}
