//! Vectors, rotations and repeatable random numbers.
//!
//! Only `+ - * /`, `sqrt`, `floor` and `round` are used here and in the rest
//! of the crate. IEEE 754 fixes their results to the last bit. The standard
//! `sin`, `cos`, `powf` and `exp` come from the operating system and differ
//! between Windows and Linux, so they must not be used.

use std::f64::consts::TAU;
use std::ops::{Add, Mul, Sub};

use serde::Serialize;

/// A point or direction. Lengths are metres.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(into = "[f64; 3]")]
pub struct V3 {
    /// First component.
    pub x: f64,
    /// Second component.
    pub y: f64,
    /// Third component.
    pub z: f64,
}

/// Shorthand for a [`V3`].
pub const fn v3(x: f64, y: f64, z: f64) -> V3 {
    V3 { x, y, z }
}

impl From<V3> for [f64; 3] {
    fn from(v: V3) -> Self {
        [v.x, v.y, v.z]
    }
}

impl Add for V3 {
    type Output = V3;
    fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl Sub for V3 {
    type Output = V3;
    fn sub(self, o: V3) -> V3 {
        self + o * -1.0
    }
}

impl Mul<f64> for V3 {
    type Output = V3;
    fn mul(self, k: f64) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
}

impl V3 {
    /// Dot product.
    pub fn dot(self, o: V3) -> f64 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    /// Right-handed cross product.
    pub fn cross(self, o: V3) -> V3 {
        v3(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }

    /// Multiplies component by component.
    pub fn scale(self, o: V3) -> V3 {
        v3(self.x * o.x, self.y * o.y, self.z * o.z)
    }

    /// Euclidean length.
    pub fn length(self) -> f64 {
        self.dot(self).sqrt()
    }
}

/// A rotation as a unit quaternion: scalar part `w`, vector part `v`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quat {
    /// Scalar part.
    pub w: f64,
    /// Vector part.
    pub v: V3,
}

impl Quat {
    /// Right-handed rotation by `angle` radians about the unit vector `axis`.
    pub fn about(axis: V3, angle: f64) -> Quat {
        let (sin, cos) = sin_cos(angle * 0.5);
        Quat {
            w: cos,
            v: axis * sin,
        }
    }

    /// The opposite rotation.
    pub fn inverse(self) -> Quat {
        Quat {
            w: self.w,
            v: self.v * -1.0,
        }
    }

    /// The rotation that applies `o` first and `self` second.
    pub fn after(self, o: Quat) -> Quat {
        Quat {
            w: self.w * o.w - self.v.dot(o.v),
            v: o.v * self.w + self.v * o.w + self.v.cross(o.v),
        }
    }

    /// Rotates `p`.
    pub fn rotate(self, p: V3) -> V3 {
        let twice = self.v.cross(p) * 2.0;
        p + twice * self.w + self.v.cross(twice)
    }
}

/// Sine and cosine of an angle in radians, the same on every platform.
/// Accurate to about 1e-15 for the small angles used here.
pub fn sin_cos(angle: f64) -> (f64, f64) {
    let r = angle - TAU * (angle / TAU).round();
    let r2 = r * r;
    // Taylor series up to r^31, innermost term first; |r| is at most pi.
    let (mut sin, mut cos) = (1.0, 1.0);
    for k in (1..=15).rev() {
        let n = 2.0 * f64::from(k);
        sin = 1.0 - r2 / (n * (n + 1.0)) * sin;
        cos = 1.0 - r2 / (n * (n - 1.0)) * cos;
    }
    (r * sin, cos)
}

/// A smooth 0 to 1 step: flat below 0 and above 1, with continuous
/// acceleration at both ends.
pub fn smooth_step(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

/// Mixes `value` into `state` (the splitmix64 output step).
pub fn hash(state: u64, value: u64) -> u64 {
    let z = (state ^ value).wrapping_add(0x9E37_79B9_7F4A_7C15);
    let z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Turns a hash into a number from 0 up to but not including 1.
pub fn unit(hash: u64) -> f64 {
    (hash >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_and_cosine_match_the_standard_library() {
        for i in -2000..2000 {
            let a = f64::from(i) * 0.0173;
            let (s, c) = sin_cos(a);
            assert!((s - a.sin()).abs() < 2e-14, "sin {a}");
            assert!((c - a.cos()).abs() < 2e-14, "cos {a}");
        }
    }

    #[test]
    fn rotations_are_right_handed_and_compose() {
        let (x, y, z) = (v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0));
        let quarter = TAU / 4.0;
        let turn = Quat::about(z, quarter);
        assert!((turn.rotate(x) - y).length() < 1e-14);
        let both = Quat::about(x, quarter).after(turn);
        assert!((both.rotate(x) - z).length() < 1e-14);
        assert!((both.inverse().rotate(z) - x).length() < 1e-14);
        assert_eq!(x.cross(y), z);
    }

    #[test]
    fn smooth_step_is_flat_outside_its_range() {
        assert_eq!(
            [-1.0, 0.0, 0.5, 1.0, 9.0].map(smooth_step),
            [0.0, 0.0, 0.5, 1.0, 1.0]
        );
    }

    #[test]
    fn random_numbers_fill_the_unit_range() {
        let mean = (0..10_000).map(|i| unit(hash(7, i))).sum::<f64>() / 10_000.0;
        assert!((mean - 0.5).abs() < 0.01, "{mean}");
        assert!(unit(u64::MAX) < 1.0);
    }
}
