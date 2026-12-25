//! What a picture looks like to this command: its size, how sharp and bright
//! it is, and how far it moved since the one before.

use std::io::{BufRead, Read};

/// Longest side of a decoded video picture.
pub const LONGEST: usize = 1920;
/// Movement is measured on copies whose longest side is about this long.
const SMALL: usize = 480;
/// Side of the squares that are followed, how far they may move, and how much
/// brightness must vary within one, all in the small copy.
const SQUARE: usize = 16;
const REACH: usize = 24;
const CONTRAST: u8 = 24;
/// Fewest squares that give a movement.
const FEWEST: usize = 4;

/// A gray picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gray {
    /// Pixels per row.
    pub width: usize,
    /// Rows.
    pub height: usize,
    /// One byte per pixel, row by row from the top.
    pub pixels: Vec<u8>,
}

/// Reads the next picture of a stream of binary PGM files, the form in which
/// ffmpeg passes decoded frames on. None at the end of the stream.
pub fn read_pgm(source: &mut impl BufRead) -> Result<Option<Gray>, String> {
    let mut head = Vec::new();
    for _ in 0..3 {
        let line = source.by_ref().take(32).read_until(b'\n', &mut head);
        line.map_err(|error| error.to_string())?;
    }
    if head.is_empty() {
        return Ok(None);
    }
    let (width, height) = pgm_size(&head).ok_or("a frame does not start as it should")?;
    let mut pixels = vec![0; width * height];
    let rest = source.read_exact(&mut pixels);
    rest.map_err(|_| "the last frame is cut off".to_string())?;
    Ok(Some(Gray {
        width,
        height,
        pixels,
    }))
}

fn pgm_size(head: &[u8]) -> Option<(usize, usize)> {
    let mut words = str::from_utf8(head).ok()?.split_ascii_whitespace();
    let kind = words.next()?;
    let mut size = || {
        let size: usize = words.next()?.parse().ok()?;
        (1..=LONGEST).contains(&size).then_some(size)
    };
    let (width, height) = (size()?, size()?);
    (kind == "P5" && words.eq(["255"])).then_some((width, height))
}

impl Gray {
    fn rows(&self) -> Vec<&[u8]> {
        self.pixels.chunks_exact(self.width).collect()
    }

    /// Mean brightness from 0 to 1.
    pub fn brightness(&self) -> f64 {
        let sum: u64 = self.pixels.iter().map(|&p| u64::from(p)).sum();
        sum as f64 / self.pixels.len() as f64 / 255.0
    }

    /// Variance of the second derivative after a light smoothing. Only good
    /// for comparing pictures of the same place: a wall is never sharp.
    pub fn sharpness(&self) -> f64 {
        let wide: Vec<Vec<i32>> = self
            .rows()
            .iter()
            .map(|row| row.iter().map(|&p| i32::from(p)).collect())
            .collect();
        // Weights 1 2 1 in both directions, then the difference to the
        // four neighbours.
        let smooth = over_rows(&wide, |up, mid, down| {
            let row = |[a, b, c]: &[i32; 3]| a + 2 * b + c;
            row(up) + 2 * row(mid) + row(down)
        });
        let edges = over_rows(&smooth, |up, mid, down| {
            up[1] + down[1] + mid[0] + mid[2] - 4 * mid[1]
        });
        let values = || edges.iter().flatten().map(|&e| f64::from(e) / 16.0);
        let count = values().count().max(1) as f64;
        let mean = values().sum::<f64>() / count;
        values().map(|e| (e - mean).powi(2)).sum::<f64>() / count
    }

    /// A copy made of averages of whole blocks of pixels.
    pub fn small(&self) -> Gray {
        let factor = self.width.max(self.height).div_ceil(SMALL);
        let (width, height) = (self.width / factor, self.height / factor);
        let mut pixels = Vec::with_capacity(width * height);
        for band in self.rows().chunks_exact(factor) {
            let mut sums = vec![0_usize; width];
            for row in band {
                for (sum, block) in sums.iter_mut().zip(row.chunks_exact(factor)) {
                    *sum += block.iter().map(|&p| usize::from(p)).sum::<usize>();
                }
            }
            let mean = |sum: usize| u8::try_from(sum / (factor * factor)).unwrap_or(u8::MAX);
            pixels.extend(sums.into_iter().map(mean));
        }
        Gray {
            width,
            height,
            pixels,
        }
    }

    /// How far the picture moved since `before`, as a share of its width.
    /// Follows squares with some contrast and takes the middle one. None if
    /// too few can be followed, or if the size changed.
    pub fn moved_since(&self, before: &Gray) -> Option<f64> {
        if (self.width, self.height) != (before.width, before.height) {
            return None;
        }
        let (old, new) = (before.rows(), self.rows());
        let mut steps = Vec::new();
        let last = |side: usize| side.saturating_sub(REACH + SQUARE);
        for top in (REACH..last(self.height)).step_by(3 * SQUARE) {
            for left in (REACH..last(self.width)).step_by(3 * SQUARE) {
                steps.extend(follow(&old, &new, top, left));
            }
        }
        steps.sort_unstable();
        let middle = steps.get(steps.len() / 2)?;
        (steps.len() >= FEWEST).then_some((*middle as f64).sqrt() / self.width as f64)
    }
}

/// Applies `value` to every 3 by 3 neighbourhood.
fn over_rows(
    rows: &[Vec<i32>],
    value: impl Fn(&[i32; 3], &[i32; 3], &[i32; 3]) -> i32,
) -> Vec<Vec<i32>> {
    let one = |[up, mid, down]: &[Vec<i32>; 3]| {
        let sides = up.array_windows().zip(down.array_windows());
        let all = mid.array_windows().zip(sides);
        all.map(|(mid, (up, down))| value(up, mid, down)).collect()
    };
    rows.array_windows().map(one).collect()
}

/// Squared distance in pixels that one square moved. None if it is too plain.
fn follow(old: &[&[u8]], new: &[&[u8]], top: usize, left: usize) -> Option<usize> {
    let part = |row: &&[u8]| row.get(left..)?.first_chunk::<SQUARE>().copied();
    let rows = old.get(top..top + SQUARE)?.iter();
    let wanted: Vec<[u8; SQUARE]> = rows.map(part).collect::<Option<_>>()?;
    let brightest = wanted.iter().flatten().max()?;
    let darkest = wanted.iter().flatten().min()?;
    if brightest - darkest < CONTRAST {
        return None;
    }
    let mut best = (u32::MAX, 0);
    for y in 0..=2 * REACH {
        let rows = new.get(top + y - REACH..)?;
        for x in 0..=2 * REACH {
            let mut off = 0;
            for (row, wanted) in rows.iter().zip(&wanted) {
                let there = row.get(left + x - REACH..)?.first_chunk::<SQUARE>()?;
                let pairs = there.iter().zip(wanted);
                off += pairs.map(|(a, b)| u32::from(a.abs_diff(*b))).sum::<u32>();
            }
            let far = y.abs_diff(REACH).pow(2) + x.abs_diff(REACH).pow(2);
            // Of equally good places, the nearest.
            best = best.min((off, far));
        }
    }
    Some(best.1)
}

/// Width and height of a JPEG or PNG file, from its first bytes.
pub fn size_of(file: &[u8]) -> Option<(u32, u32)> {
    if let Some(png) = file.strip_prefix(b"\x89PNG\r\n\x1a\n") {
        let head = png.get(4..)?.strip_prefix(b"IHDR")?;
        let (width, rest) = head.split_first_chunk()?;
        let (height, _) = rest.split_first_chunk()?;
        return Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)));
    }
    let mut rest = file.strip_prefix(b"\xff\xd8")?;
    loop {
        let ([0xff, kind, long @ ..], after) = rest.split_first_chunk::<4>()? else {
            return None;
        };
        // A size: any "start of frame", which shares its range with three others.
        if matches!(kind, 0xc0..=0xcf) && !matches!(kind, 0xc4 | 0xc8 | 0xcc) {
            let [_, h1, h2, w1, w2] = after.first_chunk()?;
            let pair = |a, b| u32::from(u16::from_be_bytes([a, b]));
            return Some((pair(*w1, *w2), pair(*h1, *h2)));
        }
        let long = usize::from(u16::from_be_bytes(*long)).checked_sub(2)?;
        rest = after.get(long..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture with a pattern that does not repeat, shifted by a few pixels.
    fn pattern(width: usize, height: usize, right: usize, down: usize) -> Gray {
        let spot = |x: usize, y: usize| {
            let mix = (x / 3 * 7919 + y / 3 * 104_729) ^ (x / 5 * 31 + y / 7 * 17);
            u8::try_from(mix % 200).unwrap() + 20
        };
        let pixels = (0..width * height)
            .map(|i| spot(i % width + 90 - right, i / width + 90 - down))
            .collect();
        Gray {
            width,
            height,
            pixels,
        }
    }

    #[test]
    fn frames_are_read_until_the_stream_ends() {
        let mut stream = &b"P5\n2 3\n255\nabcdefP5\n1 1\n255\nz"[..];
        let first = read_pgm(&mut stream).unwrap().unwrap();
        assert_eq!((first.width, first.height), (2, 3));
        assert_eq!(first.pixels, b"abcdef");
        assert_eq!(read_pgm(&mut stream).unwrap().unwrap().pixels, b"z");
        assert_eq!(read_pgm(&mut stream).unwrap(), None);
    }

    #[test]
    fn broken_streams_are_refused_before_memory_is_taken() {
        for stream in [
            "P5\n2 3\n255\nabc",
            "P6\n2 3\n255\nabcdef",
            "P5\n2 3\n65535\nabcdef",
            "P5\n0 3\n255\n",
            "P5\n2 99999999999\n255\n",
            "P5\n2 -3\n255\n",
            "P5\n2\n",
            "P5\n",
            "\n",
            "ü\n",
            "a line that is much longer than any header of a picture",
        ] {
            assert!(read_pgm(&mut stream.as_bytes()).is_err(), "{stream}");
        }
        assert!(read_pgm(&mut &b"\xff\n"[..]).is_err());
    }

    #[test]
    fn sharp_pictures_score_higher_than_smooth_ones() {
        let sharp = pattern(64, 48, 0, 0);
        let smooth = Gray {
            pixels: (0..64 * 48)
                .map(|i| u8::try_from(i % 64 * 3).unwrap())
                .collect(),
            ..sharp
        };
        assert!(sharp.sharpness() > 10.0 * smooth.sharpness().max(0.1));
        let tiny = Gray {
            width: 1,
            height: 1,
            pixels: vec![255],
        };
        assert_eq!((tiny.sharpness(), tiny.brightness()), (0.0, 1.0));
    }

    #[test]
    fn movement_is_found_in_large_and_small_pictures() {
        let still = pattern(200, 160, 0, 0);
        assert_eq!(still.moved_since(&still), Some(0.0));
        let moved = pattern(200, 160, 6, 8);
        assert_eq!(moved.moved_since(&still), Some(10.0 / 200.0));
        // Too plain, and too small to follow anything.
        let plain = Gray {
            pixels: vec![100; 200 * 160],
            ..still.clone()
        };
        assert_eq!(still.moved_since(&plain), None);
        let tiny = pattern(20, 20, 0, 0);
        assert_eq!(tiny.moved_since(&tiny), None);
        assert_eq!(tiny.moved_since(&still), None);
        // A few squares are not enough.
        let narrow = pattern(66, 160, 0, 0);
        assert_eq!(narrow.moved_since(&narrow), None);
    }

    #[test]
    fn small_copies_are_averages() {
        let large = Gray {
            width: 962,
            height: 4,
            pixels: [[0, 30, 90], [0, 30, 90], [60, 0, 0], [9, 9, 9]]
                .iter()
                .flat_map(|row| row.iter().cycle().take(962).copied())
                .collect(),
        };
        let small = large.small();
        assert_eq!((small.width, small.height), (320, 1));
        assert!(small.pixels.iter().all(|&p| p == 33));
        let same = pattern(100, 50, 0, 0);
        assert_eq!(same.small(), same);
    }

    #[test]
    fn sizes_of_picture_files_are_read_from_their_heads() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x02\xd0\0\0\x05\0\x08\x02";
        assert_eq!(size_of(png), Some((720, 1280)));
        assert_eq!(size_of(&png[..20]), None);
        assert_eq!(size_of(b"\x89PNG\r\n\x1a\n\0\0\0\rIDAT"), None);
        let jpeg = b"\xff\xd8\xff\xe0\0\x04ab\xff\xc4\0\x02\xff\xc2\0\x11\x08\x05\0\x02\xd0\x03";
        assert_eq!(size_of(jpeg), Some((720, 1280)));
        for cut in 0..jpeg.len() - 1 {
            assert_eq!(size_of(&jpeg[..cut]), None);
        }
        assert_eq!(size_of(b"\xff\xd8ab\0\x02\0\0"), None);
        assert_eq!(size_of(b"\xff\xd8\xff\xe0\0\x01\0\0"), None);
        assert_eq!(size_of(b"GIF89a"), None);
    }
}
