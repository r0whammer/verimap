//! One depth image, thinned to a bounded grid, and flat pieces fitted to it.

use crate::input::{Camera, CameraView, Lens};
use crate::numeric::{V3, add_scaled, dot, floor, scale, sub, unit};
use crate::settings::Rules;

/// Empty rows and columns around the grid, so that looking up neighbors needs
/// no bounds arithmetic: the farthest one is [`RINGS`] times [`MAX_SPACING`]
/// away.
const BORDER: usize = 16;
const MAX_SPACING: i32 = 8;
/// Neighbors examined on each side, so 25 measurements in total.
const RINGS: i32 = 2;
/// Radius of the examined piece of surface, in patches.
const FIT_RADIUS: f32 = 1.25;
/// Its least radius compared with how far off depth may be. The direction of
/// a small piece of far away surface would be mostly noise.
const FIT_PER_NOISE: f32 = 0.6;
/// Neighbors may be this much deeper per metre sideways. Steeper jumps are
/// edges between two objects.
const MAX_SLOPE: f32 = 1.5;
/// Below this the used measurements lie almost on one line, which does not
/// give a direction. A 3 by 3 block has 36.
const MIN_SHAPE: f32 = 20.0;

/// Too far to be trusted as a surface, but the space in front of it is open.
const FAR: f32 = f32::INFINITY;

/// A flat piece of surface around one measurement, in the world frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Flat {
    pub point: V3,
    /// Unit vector out of the surface, toward the camera.
    pub normal: V3,
}

/// One measurement of the thinned image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub column: u32,
    pub row: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    camera: Camera,
    /// Every how many pixels one is used.
    step: u32,
    columns: u32,
    rows: u32,
    /// Row length including the border.
    stride: usize,
    /// Depth in metres with its border, 0 where nothing usable was measured,
    /// and [`FAR`] beyond the usable range.
    depth: Vec<f32>,
    /// Fits made so far, without a border. Each names the frame it is from.
    fits: Vec<(u32, Option<Flat>)>,
    serial: u32,
}

/// The largest grid including its border that is ever stored.
fn room(max_samples: u32) -> usize {
    max_samples as usize * 2 + 4096
}

fn with_border(columns: u32, rows: u32) -> usize {
    (columns as usize + 2 * BORDER) * (rows as usize + 2 * BORDER)
}

impl Frame {
    /// An empty frame with room for the most measurements ever used.
    pub fn new(rules: &Rules) -> Self {
        let samples = rules.settings.max_depth_samples;
        Self {
            camera: Camera {
                position: [0.0; 3],
                right: [1.0, 0.0, 0.0],
                down: [0.0, 1.0, 0.0],
                forward: [0.0, 0.0, 1.0],
                lens: Lens {
                    fx: 1.0,
                    fy: 1.0,
                    cx: 0.0,
                    cy: 0.0,
                },
            },
            step: 1,
            columns: 0,
            rows: 0,
            stride: 0,
            depth: Vec::with_capacity(room(samples)),
            fits: vec![(0, None); samples as usize],
            serial: 0,
        }
    }

    pub fn memory_bytes(&self) -> usize {
        self.depth.capacity() * size_of::<f32>()
            + self.fits.capacity() * size_of::<(u32, Option<Flat>)>()
    }

    pub fn position(&self) -> V3 {
        self.camera.position
    }

    /// Takes over a checked view.
    pub fn load(&mut self, view: &CameraView<'_>, camera: Camera, rules: &Rules) {
        let s = &rules.settings;
        let (width, height) = (view.depth.width, view.depth.height);
        let mut step = 1;
        let (columns, rows) = loop {
            let (columns, rows) = (width.div_ceil(step), height.div_ceil(step));
            let few = u64::from(columns) * u64::from(rows) <= u64::from(s.max_depth_samples);
            if few && with_border(columns, rows) <= room(s.max_depth_samples) {
                break (columns, rows);
            }
            step += 1;
        };
        self.camera = camera;
        self.step = step;
        self.columns = columns;
        self.rows = rows;
        self.stride = columns as usize + 2 * BORDER;
        self.serial = self.serial.wrapping_add(1);
        self.depth.clear();
        self.depth.resize(with_border(columns, rows), 0.0);

        let (width, step) = (width as usize, step as usize);
        let lines = self.depth.chunks_exact_mut(self.stride);
        for (row, line) in lines.skip(BORDER).take(rows as usize).enumerate() {
            let start = row * step * width;
            let depths = view.depth.metres.iter().skip(start).take(width);
            for (out, z) in line.iter_mut().skip(BORDER).zip(depths.step_by(step)) {
                if *z > s.max_depth_m {
                    *out = FAR;
                } else if *z >= s.min_depth_m {
                    *out = *z;
                }
            }
            if let Some(confidence) = view.depth.confidence {
                let trust = confidence.iter().skip(start).take(width);
                for (out, c) in line.iter_mut().skip(BORDER).zip(trust.step_by(step)) {
                    if *c < s.min_confidence {
                        *out = 0.0;
                    }
                }
            }
        }
    }

    /// Every measurement, row by row.
    pub fn samples(&self) -> impl Iterator<Item = Sample> + use<> {
        let columns = self.columns;
        (0..self.rows).flat_map(move |row| (0..columns).map(move |column| Sample { column, row }))
    }

    /// Where a world point appears, with its distance along the viewing
    /// direction. Nothing if it is outside the picture or the usable range.
    pub fn project(&self, point: V3, rules: &Rules) -> Option<(Sample, f32)> {
        let away = sub(point, self.camera.position);
        let depth = dot(self.camera.forward, away);
        if depth < rules.settings.min_depth_m || depth > rules.settings.max_depth_m {
            return None;
        }
        let lens = self.camera.lens;
        let step = self.step as f32;
        let u = lens.fx * dot(self.camera.right, away) / depth + lens.cx;
        let v = lens.fy * dot(self.camera.down, away) / depth + lens.cy;
        let column = u32::try_from(floor(u / step + 0.5)).ok()?;
        let row = u32::try_from(floor(v / step + 0.5)).ok()?;
        (column < self.columns && row < self.rows).then_some((Sample { column, row }, depth))
    }

    /// The measured depth, 0 if there is none, infinite if it is too far.
    pub fn measured(&self, sample: Sample) -> f32 {
        self.near(sample, 0, 0)
    }

    /// The least depth at a measurement and its four neighbors, 0 if any of
    /// them is missing.
    pub fn nearest_around(&self, sample: Sample) -> f32 {
        [(0, 0), (-1, 0), (1, 0), (0, -1), (0, 1)]
            .into_iter()
            .map(|(x, y)| self.near(sample, x, y))
            .fold(f32::MAX, f32::min)
    }

    /// The measurement `x` columns and `y` rows away, at most [`BORDER`].
    fn near(&self, sample: Sample, x: i32, y: i32) -> f32 {
        let start = (sample.row as usize + BORDER) * self.stride + sample.column as usize + BORDER;
        let down = y as isize * self.stride.cast_signed();
        let index = start.wrapping_add_signed(down + x as isize);
        self.depth.get(index).copied().unwrap_or(0.0)
    }

    /// Slopes of the ray through a measurement: how far right and down it
    /// goes per metre forward.
    fn slopes(&self, sample: Sample) -> (f32, f32) {
        let lens = self.camera.lens;
        let step = self.step as f32;
        (
            (sample.column as f32 * step - lens.cx) / lens.fx,
            (sample.row as f32 * step - lens.cy) / lens.fy,
        )
    }

    fn to_world(&self, right: f32, down: f32, forward: f32) -> V3 {
        let sideways = add_scaled(scale(self.camera.right, right), self.camera.down, down);
        add_scaled(sideways, self.camera.forward, forward)
    }

    /// The ray through a measurement, scaled to 1 m along the viewing
    /// direction.
    pub fn ray(&self, sample: Sample) -> V3 {
        let (right, down) = self.slopes(sample);
        self.to_world(right, down, 1.0)
    }

    /// The flat piece of surface around a measurement, if there is one. Work
    /// is remembered until the next frame.
    pub fn flat(&mut self, sample: Sample, rules: &Rules) -> Option<Flat> {
        let index = sample.row as usize * self.columns as usize + sample.column as usize;
        let (serial, known) = self.fits.get(index).copied()?;
        if serial == self.serial {
            return known;
        }
        let fit = self.fit(sample, rules);
        for slot in self.fits.iter_mut().skip(index).take(1) {
            *slot = (self.serial, fit);
        }
        fit
    }

    /// Least squares over up to 25 neighbors. On a plane, one divided by the
    /// depth is a linear function of the pixel position, so three numbers
    /// describe the plane in front of a camera exactly.
    fn fit(&self, sample: Sample, rules: &Rules) -> Option<Flat> {
        let lens = self.camera.lens;
        let z0 = self.measured(sample);
        if z0 <= 0.0 || z0 == FAR {
            return None;
        }
        let step = self.step as f32;
        // Metres between two measurements at this depth.
        let apart = step * z0 / lens.fx.min(lens.fy);
        let radius =
            (FIT_RADIUS * rules.settings.patch_size_m).max(FIT_PER_NOISE * rules.tolerance(z0));
        let spacing = floor(radius / (apart * RINGS as f32) + 0.5).clamp(1, MAX_SPACING);
        let noise = 0.5 * rules.tolerance(z0);
        let slope = MAX_SLOPE * apart * spacing as f32;
        let w0 = 1.0 / z0;

        let mut n = 0.0_f32;
        let (mut sx, mut sy, mut sw) = (0.0_f32, 0.0_f32, 0.0_f32);
        let (mut sxx, mut sxy, mut syy) = (0.0_f32, 0.0_f32, 0.0_f32);
        let (mut sxw, mut syw, mut sww) = (0.0_f32, 0.0_f32, 0.0_f32);
        for y in -RINGS..=RINGS {
            for x in -RINGS..=RINGS {
                let z = self.near(sample, x * spacing, y * spacing);
                let (x, y) = (x as f32, y as f32);
                let allowed = noise + slope * (x * x + y * y).sqrt();
                if z > 0.0 && (z - z0).abs() <= allowed {
                    let w = 1.0 / z - w0;
                    n += 1.0;
                    sx += x;
                    sy += y;
                    sw += w;
                    sxx += x * x;
                    sxy += x * y;
                    syy += y * y;
                    sxw += x * w;
                    syw += y * w;
                    sww += w * w;
                }
            }
        }
        if n < f32::from(rules.settings.min_support) {
            return None;
        }
        let (xx, xy, yy) = (sxx - sx * sx / n, sxy - sx * sy / n, syy - sy * sy / n);
        let (xw, yw, ww) = (sxw - sx * sw / n, syw - sy * sw / n, sww - sw * sw / n);
        let shape = xx * yy - xy * xy;
        if shape < MIN_SHAPE {
            return None;
        }
        let a = (xw * yy - yw * xy) / shape;
        let b = (yw * xx - xw * xy) / shape;
        // Mean squared distance from the fit, turned from 1/m into metres.
        let off = (ww - a * xw - b * yw) / n * (z0 * z0) * (z0 * z0);
        if off > noise * noise {
            return None;
        }
        let w = (w0 + (sw - a * sx - b * sy) / n).max(0.25 * w0);
        // Plane `p · normal = 1` in camera axes.
        let (right, down) = self.slopes(sample);
        let per_pixel = 1.0 / (step * spacing as f32);
        let (px, py) = (a * lens.fx * per_pixel, b * lens.fy * per_pixel);
        let away = self.to_world(px, py, w - px * right - py * down);
        Some(Flat {
            point: add_scaled(self.position(), self.ray(sample), 1.0 / w),
            normal: scale(unit(away), -1.0),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{CameraPose, DepthImage, Tracking};
    use crate::numeric::length;
    use crate::settings::Settings;

    fn rules() -> Rules {
        Rules::new(Settings::default()).unwrap()
    }

    fn load(rules: &Rules, width: u32, metres: &[f32], confidence: Option<&[u8]>) -> Frame {
        let height = u32::try_from(metres.len()).unwrap() / width;
        let view = CameraView {
            tracking: Tracking::Good,
            pose: CameraPose {
                position: [0.0; 3],
                orientation: [0.0, 0.0, 0.0, 1.0],
            },
            lens: Lens {
                fx: width as f32,
                fy: width as f32,
                cx: (width as f32 - 1.0) / 2.0,
                cy: (height as f32 - 1.0) / 2.0,
            },
            depth: DepthImage {
                width,
                height,
                metres,
                confidence,
            },
            sharpness: 1.0,
            brightness: 0.5,
        };
        let mut frame = Frame::new(rules);
        frame.load(&view, view.check().unwrap(), rules);
        frame
    }

    /// Depth of the plane `p · normal = distance` seen from the origin.
    fn plane(width: u32, height: u32, normal: V3, distance: f32) -> Vec<f32> {
        let f = width as f32;
        let mut depth = Vec::new();
        for row in 0..height {
            for column in 0..width {
                let x = (column as f32 - (width as f32 - 1.0) / 2.0) / f;
                let y = (row as f32 - (height as f32 - 1.0) / 2.0) / f;
                depth.push(distance / dot(normal, [x, y, 1.0]));
            }
        }
        depth
    }

    #[test]
    fn a_flat_piece_has_the_right_place_and_direction() {
        let rules = rules();
        for away in [[0.0, 0.0, 1.0], [0.6, 0.0, 0.8], [0.3, -0.5, 0.81]] {
            let away = unit(away);
            let mut frame = load(&rules, 160, &plane(160, 90, away, 1.5), None);
            let mut found = 0;
            for sample in frame.samples() {
                let Some(flat) = frame.flat(sample, &rules) else {
                    continue;
                };
                found += 1;
                assert!((dot(flat.point, away) - 1.5).abs() < 2e-3, "{flat:?}");
                assert!(
                    length(add_scaled(flat.normal, away, 1.0)) < 0.02,
                    "{flat:?}"
                );
            }
            assert!(found > 9_000, "{found} for {away:?}");
        }
    }

    #[test]
    fn a_single_stray_point_is_not_a_surface() {
        let rules = rules();
        let mut depth = vec![0.0; 160 * 90];
        depth[45 * 160 + 80] = 1.0;
        let mut frame = load(&rules, 160, &depth, None);
        assert!(frame.samples().all(|s| frame.flat(s, &rules).is_none()));
        // Nor is a line of points, which could lie on any plane through it.
        depth[45 * 160..46 * 160].fill(1.0);
        let mut rules = rules;
        rules.settings.min_support = 5;
        let mut frame = load(&rules, 160, &depth, None);
        assert!(frame.samples().all(|s| frame.flat(s, &rules).is_none()));
    }

    #[test]
    fn a_stray_point_in_front_of_a_wall_is_ignored() {
        let rules = rules();
        let mut depth = vec![2.0; 160 * 90];
        depth[45 * 160 + 80] = 1.0;
        let mut frame = load(&rules, 160, &depth, None);
        let stray = Sample {
            column: 80,
            row: 45,
        };
        assert_eq!(frame.flat(stray, &rules), None);
        let beside = Sample {
            column: 79,
            row: 45,
        };
        let flat = frame.flat(beside, &rules).unwrap();
        assert!((flat.point[2] - 2.0).abs() < 1e-4);
        assert_eq!(frame.nearest_around(beside), 1.0);
        assert_eq!(frame.measured(beside), 2.0);
    }

    #[test]
    fn rough_depth_has_no_direction() {
        let rules = rules();
        // Blocks of 8 by 8 pixels, alternately 2.5 cm closer. One neighbor
        // could be that far off, but not half of them.
        let depth: Vec<f32> = (0..160 * 90)
            .map(|i| (i % 160 / 8 + i / 160 / 8) % 2)
            .map(|block| if block == 0 { 0.3 } else { 0.325 })
            .collect();
        let mut strict = rules;
        strict.settings.match_base_m = 0.02;
        strict.settings.match_per_m2 = 0.0;
        let mut frame = load(&strict, 160, &depth, None);
        let middle = Sample {
            column: 80,
            row: 45,
        };
        assert_eq!(frame.flat(middle, &strict), None);
    }

    #[test]
    fn unusable_depth_is_left_out() {
        let rules = rules();
        let depth = [0.0, 0.1, 1.0, 3.9, 4.1, 2.0];
        let frame = load(&rules, 3, &depth, None);
        let read =
            |frame: &Frame| -> Vec<f32> { frame.samples().map(|s| frame.measured(s)).collect() };
        assert_eq!(read(&frame), [0.0, 0.0, 1.0, 3.9, FAR, 2.0]);
        let confidence = [255, 255, 79, 80, 255, 0];
        let frame = load(&rules, 3, &depth, Some(&confidence));
        assert_eq!(read(&frame), [0.0, 0.0, 0.0, 3.9, FAR, 0.0]);
        // Open space is not a surface, however even it is.
        let mut frame = load(&rules, 160, &vec![9.0; 160 * 90], None);
        assert!(frame.samples().all(|s| frame.measured(s) == FAR));
        assert!(frame.samples().all(|s| frame.flat(s, &rules).is_none()));
    }

    #[test]
    fn large_images_are_thinned_to_the_limit() {
        let rules = rules();
        for (width, height, step) in [(160, 90, 1), (320, 240, 2), (640, 480, 4)] {
            let depth = plane(width, height, [0.0, 0.0, 1.0], 1.0);
            let mut frame = load(&rules, width, &depth, None);
            assert_eq!(frame.step, step);
            assert!(frame.samples().count() <= 20_000);
            let middle = Sample {
                column: width / step / 2,
                row: height / step / 2,
            };
            let flat = frame.flat(middle, &rules).unwrap();
            assert!(length(add_scaled(flat.normal, [0.0, 0.0, 1.0], 1.0)) < 1e-3);
            let (back, distance) = frame.project(flat.point, &rules).unwrap();
            assert_eq!(back, middle);
            assert!((distance - 1.0).abs() < 1e-4);
        }
        // A very long image must not need a huge border.
        let frame = load(&rules, 15_000, &vec![1.0; 15_000], None);
        assert!(frame.step > 1);
        assert!(frame.depth.len() <= room(20_000));
    }

    #[test]
    fn points_outside_the_picture_are_not_projected() {
        let rules = rules();
        let frame = load(&rules, 160, &vec![1.0; 160 * 90], None);
        for hidden in [
            [0.0, 0.0, -1.0],
            [0.0, 0.0, 0.1],
            [0.0, 0.0, 4.5],
            [-1.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, -1.0, 1.0],
            [0.0, 1.0, 1.0],
        ] {
            assert_eq!(frame.project(hidden, &rules), None, "{hidden:?}");
        }
        assert!(frame.project([0.0, 0.0, 1.0], &rules).is_some());
    }
}
