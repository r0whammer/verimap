//! Surface patterns that never repeat, so the same spot can be recognized in
//! many frames and no two spots look alike.

use crate::math::{V3, hash, unit, v3};

/// Pattern sizes in metres. Phones see 1 to 3 mm per pixel in a small room.
const CELLS: [f64; 7] = [0.5, 0.25, 0.12, 0.06, 0.03, 0.015, 0.0075];

/// Color (linear, 0 to 1 per channel) at `u`, `v` metres on the surface with
/// this `seed`. Details smaller than about two `pixel` widths (metres on the
/// surface) are left out, because they would flicker between frames.
pub fn color(seed: u64, u: f64, v: f64, pixel: f64) -> V3 {
    let mut mix = 0.5;
    for (i, cell) in (0..).zip(CELLS) {
        let wave = noise(hash(seed, i), u / cell, v / cell) - 0.5;
        mix += 0.55 * wave * visible(cell, pixel);
    }
    let mix = mix.clamp(0.0, 1.0);
    let mut c = random_color(hash(seed, 100)) * (1.0 - mix) + random_color(hash(seed, 101)) * mix;
    for (i, cell) in [(200, 0.31), (201, 0.13), (202, 0.047)] {
        let (cover, spot) = spots(hash(seed, i), u, v, cell, pixel);
        c = c * (1.0 - cover) + spot * cover;
    }
    c
}

/// 1 for a pattern several pixels wide, fading to 0 at two pixels.
fn visible(size: f64, pixel: f64) -> f64 {
    (size / pixel - 2.0).clamp(0.0, 1.0)
}

/// A fairly saturated color between 0.04 and 0.9 per channel.
fn random_color(seed: u64) -> V3 {
    let channel = |i| 0.04 + 0.86 * unit(hash(seed, i));
    v3(channel(1), channel(2), channel(3))
}

/// A whole number held in an `f64`, as hash input. Adding zero turns -0 into 0.
fn key(whole: f64) -> u64 {
    (whole + 0.0).to_bits()
}

fn grid_hash(seed: u64, x: f64, y: f64) -> u64 {
    hash(hash(seed, key(x)), key(y))
}

/// Random values on whole numbers, blended smoothly in between; 0 to 1.
fn noise(seed: u64, x: f64, y: f64) -> f64 {
    let (x0, y0) = (x.floor(), y.floor());
    let ease = |t: f64| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - x0), ease(y - y0));
    let at = |dx, dy| unit(grid_hash(seed, x0 + dx, y0 + dy));
    let low = at(0.0, 0.0) * (1.0 - fx) + at(1.0, 0.0) * fx;
    let high = at(0.0, 1.0) * (1.0 - fx) + at(1.0, 1.0) * fx;
    low * (1.0 - fy) + high * fy
}

/// One randomly placed square spot per grid cell: how much of the pixel it
/// covers, and its color.
fn spots(seed: u64, u: f64, v: f64, cell: f64, pixel: f64) -> (f64, V3) {
    let (x, y) = (u / cell, v / cell);
    let h = grid_hash(seed, x.floor(), y.floor());
    let radius = 0.08 + 0.17 * unit(hash(h, 1));
    let dx = x - x.floor() - (0.27 + 0.46 * unit(hash(h, 2)));
    let dy = y - y.floor() - (0.27 + 0.46 * unit(hash(h, 3)));
    let inside = (radius - dx.abs().max(dy.abs())) * cell / pixel + 0.5;
    let cover = inside.clamp(0.0, 1.0) * visible(2.0 * radius * cell, pixel);
    (cover, random_color(hash(h, 4)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_stay_in_range_and_are_continuous_across_zero() {
        for i in -300..300 {
            let u = f64::from(i) * 0.013;
            let c = color(5, u, -u, 0.002);
            for channel in <[f64; 3]>::from(c) {
                assert!((0.0..=1.0).contains(&channel));
            }
        }
        // Neither side of a grid line may pick a different random value.
        let step = (noise(3, -1e-12, 0.4) - noise(3, 0.0, 0.4)).abs();
        assert!(step < 1e-9, "{step}");
        assert_eq!(noise(3, -0.0, 0.4), noise(3, 0.0, 0.4));
    }

    /// Patches of texture must differ from each other, or features would
    /// match the wrong place.
    #[test]
    fn distant_patches_do_not_look_alike() {
        let patch = |u0: f64, seed| -> Vec<f64> {
            let at = |i: i32| {
                color(
                    seed,
                    u0 + f64::from(i % 16) * 0.01,
                    f64::from(i / 16) * 0.01,
                    0.003,
                )
                .x
            };
            let values: Vec<f64> = (0..256).map(at).collect();
            let mean = values.iter().sum::<f64>() / 256.0;
            values.iter().map(|v| v - mean).collect()
        };
        let dot = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(x, y)| x * y).sum::<f64>();
        let a = patch(0.0, 1);
        assert!(dot(&a, &a) / 256.0 > 0.002, "too little contrast");
        for b in [patch(0.5, 1), patch(1.0, 1), patch(2.0, 1), patch(0.0, 2)] {
            let likeness = dot(&a, &b) / (dot(&a, &a) * dot(&b, &b)).sqrt();
            assert!(likeness < 0.6, "{likeness}");
        }
    }

    #[test]
    fn small_details_fade_out_with_distance() {
        assert_eq!(visible(0.01, 0.002), 1.0);
        assert_eq!(visible(0.01, 0.005), 0.0);
    }
}
