//! Made-up scenes for the tests and the benchmark: flat rectangles, and a
//! camera that measures exact depth with optional noise.
//!
//! The parent module must bring this crate's input types into scope. Only
//! basic arithmetic and square roots are used, so a scene is the same on
//! every platform. `y` is up.

#![allow(dead_code)] // Each user needs a different part.

use super::{CameraPose, CameraView, DepthImage, Lens, Tracking};

pub type V3 = [f32; 3];

pub fn add(a: V3, b: V3, k: f32) -> V3 {
    [a[0] + b[0] * k, a[1] + b[1] * k, a[2] + b[2] * k]
}

pub fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn unit(a: V3) -> V3 {
    let k = 1.0 / dot(a, a).sqrt();
    [a[0] * k, a[1] * k, a[2] * k]
}

/// A flat rectangle from one corner along two edges. Visible from both sides.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    pub corner: V3,
    pub u: V3,
    pub v: V3,
}

impl Rect {
    /// The distance along a ray, in lengths of `ray`.
    fn hit(&self, from: V3, ray: V3) -> Option<f32> {
        let normal = cross(self.u, self.v);
        let t = dot(normal, add(self.corner, from, -1.0)) / dot(normal, ray);
        let at = add(add(from, ray, t), self.corner, -1.0);
        let (a, b) = (
            dot(at, self.u) / dot(self.u, self.u),
            dot(at, self.v) / dot(self.v, self.v),
        );
        let inside = (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b);
        (t > 1e-4 && inside).then_some(t)
    }

    /// Distance of a point from the plane of the rectangle.
    pub fn off(&self, point: V3) -> f32 {
        dot(unit(cross(self.u, self.v)), add(point, self.corner, -1.0)).abs()
    }
}

/// A wall 4 m wide and 2.5 m high at z = 0.
pub fn wall() -> Vec<Rect> {
    vec![Rect {
        corner: [-2.0, 0.0, 0.0],
        u: [4.0, 0.0, 0.0],
        v: [0.0, 2.5, 0.0],
    }]
}

/// Two walls that meet in a vertical corner at x = 0, z = 0.
pub fn corner() -> Vec<Rect> {
    vec![
        Rect {
            corner: [0.0, 0.0, 0.0],
            u: [3.0, 0.0, 0.0],
            v: [0.0, 2.5, 0.0],
        },
        Rect {
            corner: [0.0, 0.0, 0.0],
            u: [0.0, 0.0, 3.0],
            v: [0.0, 2.5, 0.0],
        },
    ]
}

/// The six sides of a block.
pub fn block(low: V3, high: V3) -> Vec<Rect> {
    let [x, y, z] = [high[0] - low[0], high[1] - low[1], high[2] - low[2]];
    let (ex, ey, ez) = ([x, 0.0, 0.0], [0.0, y, 0.0], [0.0, 0.0, z]);
    [
        (low, ex, ey),
        (low, ey, ez),
        (low, ez, ex),
        (add(low, ez, 1.0), ex, ey),
        (add(low, ex, 1.0), ey, ez),
        (add(low, ey, 1.0), ez, ex),
    ]
    .map(|(corner, u, v)| Rect { corner, u, v })
    .to_vec()
}

/// A room of 4 by 3 by 2.5 m, seen from inside.
pub fn room() -> Vec<Rect> {
    block([0.0; 3], [4.0, 2.5, 3.0])
}

/// A floor with a block of 60 by 50 by 60 cm in the middle.
pub fn box_on_floor() -> Vec<Rect> {
    let mut scene = block([-0.3, 0.0, -0.3], [0.3, 0.5, 0.3]);
    scene.push(Rect {
        corner: [-3.0, 0.0, -3.0],
        u: [6.0, 0.0, 0.0],
        v: [0.0, 0.0, 6.0],
    });
    scene
}

/// Turned around the up axis by 37 degrees, so that no wall follows an axis.
pub fn turned([x, y, z]: V3) -> V3 {
    [0.8 * x + 0.6 * z, y, 0.8 * z - 0.6 * x]
}

pub fn turned_scene(scene: &[Rect]) -> Vec<Rect> {
    let turn = |r: &Rect| Rect {
        corner: turned(r.corner),
        u: turned(r.u),
        v: turned(r.v),
    };
    scene.iter().map(turn).collect()
}

/// How far depth is off, as shares of the depth itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct Noise {
    /// Different for every pixel.
    pub pixel: f32,
    /// The same for a whole picture.
    pub frame: f32,
    pub seed: u64,
}

/// A small repeatable random number generator (SplitMix64).
#[derive(Clone, Debug)]
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// From -1 to 1, evenly spread.
    pub fn even(&mut self) -> f32 {
        (self.next() >> 40) as f32 / 8_388_608.0 - 1.0
    }

    /// About normally distributed, standard deviation 1, never above 3.5.
    pub fn bell(&mut self) -> f32 {
        (self.even() + self.even() + self.even() + self.even()) * 0.866
    }
}

/// One picture of a scene.
#[derive(Clone, Debug)]
pub struct Shot {
    pub pose: CameraPose,
    pub lens: Lens,
    pub width: u32,
    pub height: u32,
    pub depth: Vec<f32>,
    pub sharpness: f32,
    pub brightness: f32,
}

impl Shot {
    pub fn view(&self) -> CameraView<'_> {
        CameraView {
            tracking: Tracking::Good,
            pose: self.pose,
            lens: self.lens,
            depth: DepthImage {
                width: self.width,
                height: self.height,
                metres: &self.depth,
                confidence: None,
            },
            sharpness: self.sharpness,
            brightness: self.brightness,
        }
    }
}

/// A quaternion `[x, y, z, w]` for a camera that looks along `forward` with
/// the picture's top toward `y`.
fn looking(right: V3, down: V3, forward: V3) -> [f32; 4] {
    let (r, d, f) = (right, down, forward);
    // Four times the square of each component. The largest is safe to divide by.
    let squares = [
        1.0 + r[0] - d[1] - f[2],
        1.0 - r[0] + d[1] - f[2],
        1.0 - r[0] - d[1] + f[2],
        1.0 + r[0] + d[1] + f[2],
    ];
    let mut largest = 0;
    for i in 1..4 {
        if squares[i] > squares[largest] {
            largest = i;
        }
    }
    let q = match largest {
        0 => [squares[0], d[0] + r[1], f[0] + r[2], d[2] - f[1]],
        1 => [d[0] + r[1], squares[1], f[1] + d[2], f[0] - r[2]],
        2 => [f[0] + r[2], f[1] + d[2], squares[2], r[1] - d[0]],
        _ => [d[2] - f[1], f[0] - r[2], r[1] - d[0], squares[3]],
    };
    let k = 1.0 / (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    q.map(|v| v * k)
}

/// A picture of 160 by 90 depth pixels, 65 degrees wide.
pub fn shoot(scene: &[Rect], from: V3, at: V3, noise: Noise) -> Shot {
    shoot_sized(scene, from, at, noise, 160, 90)
}

pub fn shoot_sized(
    scene: &[Rect],
    from: V3,
    at: V3,
    noise: Noise,
    width: u32,
    height: u32,
) -> Shot {
    let forward = unit(add(at, from, -1.0));
    let right = unit(cross(forward, [0.0, 1.0, 0.0]));
    let down = cross(forward, right);
    let focal = width as f32 * 0.78;
    let lens = Lens {
        fx: focal,
        fy: focal,
        cx: (width as f32 - 1.0) / 2.0,
        cy: (height as f32 - 1.0) / 2.0,
    };
    let mut random = Random(noise.seed);
    let scale = 1.0 + noise.frame * random.bell();
    let mut depth = Vec::with_capacity((width * height) as usize);
    for row in 0..height {
        for column in 0..width {
            let x = (column as f32 - lens.cx) / lens.fx;
            let y = (row as f32 - lens.cy) / lens.fy;
            let ray = add(add(forward, right, x), down, y);
            let z = scene
                .iter()
                .filter_map(|rect| rect.hit(from, ray))
                .fold(f32::MAX, f32::min);
            let noisy = z * scale * (1.0 + noise.pixel * random.bell());
            depth.push(if z < 60.0 { noisy } else { 0.0 });
        }
    }
    Shot {
        pose: CameraPose {
            position: from,
            orientation: looking(right, down, forward),
        },
        lens,
        width,
        height,
        depth,
        sharpness: 1.0,
        brightness: 0.5,
    }
}
