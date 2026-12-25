//! The little geometry that checking a camera path needs. Positions and
//! directions are in the frame that COLMAP chose: its size and orientation
//! are arbitrary.

/// A point or direction.
pub type Vec3 = [f64; 3];
/// Three rows.
pub type Mat3 = [Vec3; 3];

/// Dot product.
pub fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Cross product.
pub fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Length.
pub fn length(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// `a - b`.
pub fn minus(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// `a` times a number.
pub fn times(a: Vec3, by: f64) -> Vec3 {
    a.map(|x| x * by)
}

/// The same direction with length 1. Nothing sensible for a zero vector.
pub fn unit(a: Vec3) -> Vec3 {
    times(a, 1.0 / length(a).max(1e-300))
}

/// Turns a direction by the transposed matrix, which for a rotation is the
/// way back.
pub fn turn_back(turn: &Mat3, a: Vec3) -> Vec3 {
    let part = |axis: fn(&Vec3) -> f64| {
        axis(&turn[0]) * a[0] + axis(&turn[1]) * a[1] + axis(&turn[2]) * a[2]
    };
    [part(|row| row[0]), part(|row| row[1]), part(|row| row[2])]
}

/// Rotation matrix of a unit quaternion given as w, x, y, z.
pub fn matrix([w, x, y, z]: [f64; 4]) -> Mat3 {
    [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ]
}

/// The direction most square to all of these, with length 1.
pub fn square_to(directions: impl Iterator<Item = Vec3>) -> Vec3 {
    // Sum of the outer products. Its smallest axis is the answer.
    let mut sum: Mat3 = [[0.0; 3]; 3];
    for d in directions {
        for (row, x) in sum.iter_mut().zip(d) {
            *row = minus(*row, times(d, -x));
        }
    }
    // Turned around so that the smallest becomes the largest, then squared
    // until only that one is left.
    let trace = |m: &Mat3| m[0][0] + m[1][1] + m[2][2];
    let size = trace(&sum).max(1e-300);
    let mut left: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    for (row, away) in left.iter_mut().zip(sum) {
        *row = minus(*row, times(away, 1.0 / size));
    }
    for _ in 0..50 {
        // The matrix is symmetric, so its rows are its columns.
        let squared = left.map(|row| [dot(row, left[0]), dot(row, left[1]), dot(row, left[2])]);
        let size = trace(&squared);
        left = squared.map(|row| times(row, 1.0 / size));
    }
    let [a, b, c] = left;
    let longest = |a: Vec3, b: Vec3| if length(a) >= length(b) { a } else { b };
    unit(longest(longest(a, b), c))
}

/// The value below which this share of the values lies, between neighbours if
/// needed. 0 for an empty list.
pub fn at_share(values: impl IntoIterator<Item = f64>, share: f64) -> f64 {
    let mut values: Vec<f64> = values.into_iter().collect();
    values.sort_by(f64::total_cmp);
    let place = share * values.len().saturating_sub(1) as f64;
    let mut below = 0.0;
    let mut above = 0.0;
    for (index, value) in values.iter().enumerate() {
        let index = index as f64;
        if index <= place {
            below = *value;
        }
        if index < place + 1.0 {
            above = *value;
        }
    }
    below + (above - below) * place.fract()
}

/// The middle value.
pub fn median(values: impl IntoIterator<Item = f64>) -> f64 {
    at_share(values, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        length(minus(a, b)) < 1e-9
    }

    #[test]
    fn quarter_turns_are_exact() {
        let half = 0.5_f64.sqrt();
        // A quarter turn around z takes x to y.
        let turn = matrix([half, 0.0, 0.0, half]);
        let turned = turn.map(|row| dot(row, [1.0, 0.0, 0.0]));
        assert!(close(turned, [0.0, 1.0, 0.0]));
        assert!(close(turn_back(&turn, turned), [1.0, 0.0, 0.0]));
        assert!(close(
            cross([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
            [0.0, 0.0, 1.0]
        ));
    }

    #[test]
    fn finds_the_direction_that_nothing_points_along() {
        let up = unit([0.3, -0.2, 0.9]);
        let one = unit(cross(up, [1.0, 0.0, 0.0]));
        let two = cross(up, one);
        let around = (0..12).map(|n| {
            let angle = f64::from(n) / 2.0;
            minus(times(one, angle.cos()), times(two, -angle.sin()))
        });
        let found = square_to(around);
        assert!((dot(found, up).abs() - 1.0).abs() < 1e-12, "{found:?}");
        for axis in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
            let others = [cross(axis, [0.6, 0.8, 0.1]), cross(axis, [0.1, 0.6, 0.8])];
            assert!((dot(square_to(others.into_iter()), axis).abs() - 1.0).abs() < 1e-12);
        }
        // Nothing to go by, but still a direction.
        assert!((length(square_to([].into_iter())) - 1.0).abs() < 1e-12);
    }

    #[test]
    fn shares_lie_between_neighbours() {
        assert_eq!(median([3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median([4.0, 1.0, 2.0, 3.0]), 2.5);
        assert_eq!(at_share([10.0, 0.0], 0.9), 9.0);
        assert_eq!(at_share([1.0, 2.0], 1.0), 2.0);
        assert_eq!(median([]), 0.0);
    }
}
