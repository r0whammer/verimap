//! Small vector maths that gives the same bits on every platform.
//!
//! Only `+ - * /`, comparisons and square roots are used. IEEE 754 fixes the
//! result of each of those exactly, and Rust neither reorders them nor joins
//! them into fused operations. Functions such as `cos` come from the
//! platform's maths library and may differ in the last bit, so [`cos_deg`]
//! has its own.

/// A point or direction in metres, `[x, y, z]`.
pub type V3 = [f32; 3];

pub fn sub([ax, ay, az]: V3, [bx, by, bz]: V3) -> V3 {
    [ax - bx, ay - by, az - bz]
}

/// `a + b * k`.
pub fn add_scaled([ax, ay, az]: V3, [bx, by, bz]: V3, k: f32) -> V3 {
    [ax + bx * k, ay + by * k, az + bz * k]
}

pub fn scale([x, y, z]: V3, k: f32) -> V3 {
    [x * k, y * k, z * k]
}

pub fn dot([ax, ay, az]: V3, [bx, by, bz]: V3) -> f32 {
    ax * bx + ay * by + az * bz
}

pub fn length(v: V3) -> f32 {
    dot(v, v).sqrt()
}

/// `v` with length 1. The caller makes sure `v` is not zero.
pub fn unit(v: V3) -> V3 {
    scale(v, 1.0 / length(v))
}

/// 0 at `low` and below, 1 at `high` and above, straight in between.
pub fn ramp(value: f32, low: f32, high: f32) -> f32 {
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

/// The largest whole number not above `v`, limited to the `i32` range.
#[allow(clippy::cast_possible_truncation)] // `as` saturates, which is wanted here.
pub fn floor(v: f32) -> i32 {
    let toward_zero = v as i32;
    toward_zero.saturating_sub(i32::from(toward_zero as f32 > v))
}

/// The nearest whole percentage, limited to 0..=100.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // Clamped first.
pub fn percent(v: f32) -> u8 {
    (v + 0.5).clamp(0.0, 100.0) as u8
}

/// The cosine of an angle of 0 to 180 degrees.
#[allow(clippy::cast_possible_truncation)] // f64 to f32 rounds to nearest.
pub fn cos_deg(degrees: f32) -> f32 {
    let x = f64::from(degrees) * (core::f64::consts::PI / 180.0);
    let mut term = 1.0;
    let mut sum = 1.0;
    let mut k = 0.0;
    for _ in 0..14 {
        term *= -x * x / ((k + 1.0) * (k + 2.0));
        sum += term;
        k += 2.0;
    }
    sum as f32
}

/// The distance between the tips of two unit vectors `degrees` apart. It
/// grows with the angle and needs no inverse trigonometry to compare.
pub fn chord(degrees: f32) -> f32 {
    (2.0 - 2.0 * cos_deg(degrees)).max(0.0).sqrt()
}

/// One of the three axes of the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    X,
    Y,
    Z,
}

impl Axis {
    pub const ALL: [Self; 3] = [Self::X, Self::Y, Self::Z];

    /// The axis `v` points along most. Ties go to the earlier axis.
    pub fn dominant([x, y, z]: V3) -> Self {
        let (x, y, z) = (x.abs(), y.abs(), z.abs());
        if x >= y && x >= z {
            Self::X
        } else if y >= z {
            Self::Y
        } else {
            Self::Z
        }
    }

    pub fn others(self) -> (Self, Self) {
        match self {
            Self::X => (Self::Y, Self::Z),
            Self::Y => (Self::Z, Self::X),
            Self::Z => (Self::X, Self::Y),
        }
    }

    pub fn of(self, [x, y, z]: V3) -> f32 {
        match self {
            Self::X => x,
            Self::Y => y,
            Self::Z => z,
        }
    }

    /// `v` with this one coordinate replaced.
    pub fn with(self, [x, y, z]: V3, value: f32) -> V3 {
        match self {
            Self::X => [value, y, z],
            Self::Y => [x, value, z],
            Self::Z => [x, y, value],
        }
    }

    pub fn step(self, [x, y, z]: [i32; 3], by: i32) -> [i32; 3] {
        match self {
            Self::X => [x + by, y, z],
            Self::Y => [x, y + by, z],
            Self::Z => [x, y, z + by],
        }
    }
}

/// A direction along one axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Heading {
    pub axis: Axis,
    /// 1 or -1.
    pub sign: f32,
}

impl Heading {
    pub fn along(self, v: V3) -> f32 {
        self.axis.of(v) * self.sign
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floor_handles_negative_and_huge_values() {
        assert_eq!(floor(2.0), 2);
        assert_eq!(floor(2.9), 2);
        assert_eq!(floor(-0.1), -1);
        assert_eq!(floor(-3.0), -3);
        assert_eq!(floor(1e30), i32::MAX);
        assert_eq!(floor(-1e30), i32::MIN);
    }

    #[test]
    fn percent_rounds_and_stays_in_range() {
        assert_eq!(percent(-5.0), 0);
        assert_eq!(percent(49.4), 49);
        assert_eq!(percent(49.6), 50);
        assert_eq!(percent(250.0), 100);
    }

    #[test]
    fn cosine_matches_known_angles() {
        for (degrees, expected) in [
            (0.0, 1.0),
            (60.0, 0.5),
            (90.0, 0.0),
            (120.0, -0.5),
            (180.0, -1.0),
        ] {
            assert!((cos_deg(degrees) - expected).abs() < 1e-6, "{degrees}");
        }
        assert!((chord(60.0) - 1.0).abs() < 1e-6);
        assert_eq!(chord(0.0), 0.0);
    }

    #[test]
    fn axes_pick_the_longest_component() {
        assert_eq!(Axis::dominant([-3.0, 1.0, 2.0]), Axis::X);
        assert_eq!(Axis::dominant([1.0, -3.0, 2.0]), Axis::Y);
        assert_eq!(Axis::dominant([1.0, 2.0, -3.0]), Axis::Z);
        assert_eq!(Axis::dominant([1.0, 1.0, 1.0]), Axis::X);
        assert_eq!(Axis::dominant([2.0, 1.0, 3.0]), Axis::Z);
    }

    #[test]
    fn axes_read_replace_and_step_one_coordinate() {
        for (axis, value, replaced, stepped) in [
            (Axis::X, 1.0, [9.0, 2.0, 3.0], [5, 0, 0]),
            (Axis::Y, 2.0, [1.0, 9.0, 3.0], [0, 5, 0]),
            (Axis::Z, 3.0, [1.0, 2.0, 9.0], [0, 0, 5]),
        ] {
            assert_eq!(axis.of([1.0, 2.0, 3.0]), value);
            assert_eq!(axis.with([1.0, 2.0, 3.0], 9.0), replaced);
            assert_eq!(axis.step([0, 0, 0], 5), stepped);
            let (b, c) = axis.others();
            assert!(b != axis && c != axis && b != c);
        }
        let back = Heading {
            axis: Axis::Y,
            sign: -1.0,
        };
        assert_eq!(back.along([1.0, 2.0, 3.0]), -2.0);
    }
}
