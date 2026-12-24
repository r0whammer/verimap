//! Overall progress and the small picture from above.

use crate::map::Patch;
use crate::numeric::{V3, floor};
use crate::score::Level;
use crate::settings::UpAxis;

/// How far the scan is, counted over everything found so far.
///
/// This is not the share of the whole room. The map only knows surfaces it
/// has seen and their edges, so finding a new surface can make
/// [`percent`](Self::percent) go down.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    /// Seen patches that are good.
    pub good: u32,
    /// Seen patches that need more views.
    pub partly: u32,
    /// Seen patches without a usable view.
    pub missing: u32,
    /// Places next to seen surfaces that were never seen.
    pub unseen: u32,
    /// Average score of all of these, with 0 for the unseen places. 0 before
    /// anything was found.
    pub percent: u8,
}

/// Adds up scores without losing small ones.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Tally {
    good: u32,
    partly: u32,
    missing: u32,
    unseen: u32,
    scores: u64,
}

impl Tally {
    pub fn add(&mut self, level: Level, score: u8, seen: bool) {
        self.scores += u64::from(score);
        let count = match (seen, level) {
            (false, _) => &mut self.unseen,
            (true, Level::Missing) => &mut self.missing,
            (true, Level::Partly) => &mut self.partly,
            (true, Level::Good) => &mut self.good,
        };
        *count += 1;
    }

    pub fn progress(self) -> Progress {
        let all = self.good + self.partly + self.missing + self.unseen;
        Progress {
            good: self.good,
            partly: self.partly,
            missing: self.missing,
            unseen: self.unseen,
            // Rounded down, so 100 means that everything is at 100.
            percent: u8::try_from(self.scores / u64::from(all.max(1))).unwrap_or(100),
        }
    }
}

/// The most columns and rows of a [`TopDown`] picture.
pub const TOP_DOWN_SIDE: u32 = 64;
/// The smallest square of a [`TopDown`] picture, in metres.
const SMALLEST_SQUARE_M: f32 = 0.25;

/// The scan seen from above, as a small grid of squares.
#[derive(Debug, Clone, PartialEq)]
pub struct TopDown {
    /// Edge length of a square in metres: 0.25, or doubled until the grid is
    /// at most [`TOP_DOWN_SIDE`] squares wide and high.
    pub square_m: f32,
    /// World position of the grid's first corner: x and z when y is up, x
    /// and y when z is up.
    pub origin: [f32; 2],
    /// Squares along x.
    pub columns: u32,
    /// Squares along the other axis.
    pub rows: u32,
    /// Row by row, starting at [`origin`](Self::origin).
    pub squares: Vec<Square>,
}

/// Everything above and below one square, from floor to ceiling.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Square {
    /// Seen patches. With `unseen` also 0, nothing is known here.
    pub seen: u32,
    /// Places next to them that were never seen.
    pub unseen: u32,
    /// Average score, with 0 for the unseen places.
    pub percent: u8,
}

fn on_the_ground([x, y, z]: V3, up: UpAxis) -> [f32; 2] {
    match up {
        UpAxis::Y => [x, z],
        UpAxis::Z => [x, y],
    }
}

impl TopDown {
    pub(crate) fn of(patches: impl Iterator<Item = Patch> + Clone, up: UpAxis) -> Self {
        let mut square_m = SMALLEST_SQUARE_M;
        let place =
            |patch: &Patch, square: f32| on_the_ground(patch.center, up).map(|v| floor(v / square));
        let (low, [columns, rows]) = loop {
            let (low, high) = patches.clone().fold(
                ([i32::MAX; 2], [i32::MIN; 2]),
                |([x0, y0], [x1, y1]), patch| {
                    let [x, y] = place(&patch, square_m);
                    ([x0.min(x), y0.min(y)], [x1.max(x), y1.max(y)])
                },
            );
            let ([x0, y0], [x1, y1]) = (low, high);
            // Without any patch the ranges are backward, and 0 long.
            let sides = [(x0, x1), (y0, y1)]
                .map(|(a, b)| u32::try_from(i64::from(b) - i64::from(a) + 1).unwrap_or(0));
            if sides.iter().all(|side| *side <= TOP_DOWN_SIDE) {
                break (low, sides);
            }
            square_m *= 2.0;
        };
        let mut tallies = vec![Tally::default(); (columns * rows) as usize];
        for patch in patches {
            let [x, y] = place(&patch, square_m);
            let [x0, y0] = low;
            let index = i64::from(y - y0) * i64::from(columns) + i64::from(x - x0);
            let index = usize::try_from(index).unwrap_or(usize::MAX);
            for tally in tallies.iter_mut().skip(index).take(1) {
                tally.add(patch.level, patch.score, patch.seen());
            }
        }
        let squares = tallies.into_iter().map(|tally| {
            let all = tally.progress();
            Square {
                seen: all.good + all.partly + all.missing,
                unseen: all.unseen,
                percent: all.percent,
            }
        });
        Self {
            square_m,
            origin: if columns == 0 {
                [0.0; 2]
            } else {
                low.map(|v| v as f32 * square_m)
            },
            columns,
            rows,
            squares: squares.collect(),
        }
    }
}

/// How much is missing in one patch, from 0 to 1.
pub fn shortfall(score: u8, good_from: u8) -> f32 {
    f32::from(good_from.saturating_sub(score)) / f32::from(good_from)
}

/// The level that belongs to a score.
pub fn level(score: u8, partly_from: u8, good_from: u8) -> Level {
    if score >= good_from {
        Level::Good
    } else if score >= partly_from {
        Level::Partly
    } else {
        Level::Missing
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::PatchId;

    fn patch(center: V3, score: u8, seen: bool) -> Patch {
        Patch {
            id: PatchId(0),
            center,
            normal: [0.0, 1.0, 0.0],
            level: level(score, 20, 80),
            score,
            reason: (!seen).then_some(crate::Reason::NotSeen),
        }
    }

    #[test]
    fn levels_start_at_their_thresholds() {
        let levels = [0, 19, 20, 79, 80, 100].map(|score| level(score, 20, 80));
        let expected = [
            Level::Missing,
            Level::Missing,
            Level::Partly,
            Level::Partly,
            Level::Good,
            Level::Good,
        ];
        assert_eq!(levels, expected);
        assert_eq!(
            [0, 40, 80, 100].map(|score| shortfall(score, 80)),
            [1.0, 0.5, 0.0, 0.0]
        );
    }

    #[test]
    fn progress_counts_unseen_places_as_zero() {
        let mut tally = Tally::default();
        assert_eq!(tally.progress(), Progress::default());
        for (score, seen) in [(100, true), (50, true), (10, true), (0, false)] {
            tally.add(level(score, 20, 80), score, seen);
        }
        let expected = Progress {
            good: 1,
            partly: 1,
            missing: 1,
            unseen: 1,
            percent: 40,
        };
        assert_eq!(tally.progress(), expected);
    }

    #[test]
    fn squares_grow_with_the_scan() {
        let empty = TopDown::of([].into_iter(), UpAxis::Y);
        assert_eq!((empty.columns, empty.rows), (0, 0));
        assert_eq!(empty.origin, [0.0; 2]);

        let near = patch([-0.1, 5.0, 0.1], 60, true);
        let above = patch([-0.2, 9.0, 0.2], 0, false);
        let small = TopDown::of([near, above].into_iter(), UpAxis::Y);
        assert_eq!((small.square_m, small.origin), (0.25, [-0.25, 0.0]));
        let both = Square {
            seen: 1,
            unseen: 1,
            percent: 30,
        };
        assert_eq!(small.squares, [both]);

        // 40 m along x needs squares of 1 m, and the last one is the far end.
        let far = patch([39.95, 0.0, 1.5], 80, true);
        let large = TopDown::of([near, far].into_iter(), UpAxis::Y);
        assert_eq!((large.square_m, large.columns, large.rows), (1.0, 41, 2));
        assert_eq!(large.squares.first().map(|s| s.percent), Some(60));
        assert_eq!(large.squares.last().map(|s| s.percent), Some(80));
        assert_eq!(large.squares.iter().map(|s| s.seen).sum::<u32>(), 2);

        let upright = TopDown::of([near, far].into_iter(), UpAxis::Z);
        assert_eq!((upright.columns, upright.rows), (41, 6));
    }
}
