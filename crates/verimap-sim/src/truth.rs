//! Hidden scene. Only the debug projection leaves the sensor simulator.
//!
//! Integer millimetres throughout, so truth is bit-identical on every
//! platform.

use verimap_domain::EntityClass;

/// An object following a rectangular loop at constant speed.
#[derive(Debug, Clone)]
pub(crate) struct LoopPath {
    /// Corners, counter-clockwise, in millimetres.
    corners: [(i64, i64); 4],
    speed_mm_per_tick: i64,
}

/// A building footprint that blocks the detector's view.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Occluder {
    x_mm: (i64, i64),
    y_mm: (i64, i64),
}

impl Occluder {
    pub(crate) fn hides(&self, (x, y): (i64, i64)) -> bool {
        self.x_mm.0 <= x && x <= self.x_mm.1 && self.y_mm.0 <= y && y <= self.y_mm.1
    }
}

/// The demo scenario's truth.
#[derive(Debug, Clone)]
pub(crate) struct Truth {
    pub(crate) vehicle: LoopPath,
    others: [(EntityClass, LoopPath); 3],
    pub(crate) occluder: Occluder,
}

impl Truth {
    /// Known platform position at `tick`, millimetres. The demo platform
    /// follows the vehicle path; this is an assumption, not an estimate.
    pub(crate) fn platform_position_mm(&self, tick: u64) -> (i64, i64) {
        self.vehicle.position(tick)
    }

    pub(crate) fn positions(&self, tick: u64) -> impl Iterator<Item = (EntityClass, (i64, i64))> {
        std::iter::once((EntityClass::Vehicle, self.vehicle.position(tick))).chain(
            self.others
                .iter()
                .map(move |(class, path)| (*class, path.position(tick))),
        )
    }

    /// The bundled scenario: a vehicle lapping a 120 m × 80 m loop at
    /// 5 m/s (80 s per lap), passing behind a building on the north side
    /// for 8 s per lap.
    pub(crate) fn demo() -> Self {
        Self {
            vehicle: LoopPath {
                corners: [
                    (-60_000, -40_000),
                    (60_000, -40_000),
                    (60_000, 40_000),
                    (-60_000, 40_000),
                ],
                speed_mm_per_tick: 500,
            },
            // All four paths meet at (0, -40 m) at tick 120.
            others: [
                (
                    EntityClass::Vehicle,
                    LoopPath {
                        corners: [
                            (0, -88_000),
                            (0, 12_000),
                            (-40_000, 12_000),
                            (-40_000, -88_000),
                        ],
                        speed_mm_per_tick: 400,
                    },
                ),
                (
                    EntityClass::Person,
                    LoopPath {
                        corners: [
                            (0, -52_000),
                            (0, -12_000),
                            (-20_000, -12_000),
                            (-20_000, -52_000),
                        ],
                        speed_mm_per_tick: 100,
                    },
                ),
                (
                    EntityClass::Animal,
                    LoopPath {
                        corners: [
                            (0, -16_000),
                            (0, -76_000),
                            (20_000, -76_000),
                            (20_000, -16_000),
                        ],
                        speed_mm_per_tick: 200,
                    },
                ),
            ],
            occluder: Occluder {
                x_mm: (10_000, 50_000),
                y_mm: (30_000, 55_000),
            },
        }
    }
}

impl LoopPath {
    /// Position at `tick`. Every edge is axis-aligned, so positions are
    /// exact integers.
    pub(crate) fn position(&self, tick: u64) -> (i64, i64) {
        let edges: [((i64, i64), (i64, i64)); 4] = [
            (self.corners[0], self.corners[1]),
            (self.corners[1], self.corners[2]),
            (self.corners[2], self.corners[3]),
            (self.corners[3], self.corners[0]),
        ];
        let lengths = edges.map(|(a, b)| (b.0 - a.0).abs() + (b.1 - a.1).abs());
        let perimeter: i64 = lengths.iter().sum();
        let ticks_per_lap = u64::try_from(perimeter / self.speed_mm_per_tick)
            .unwrap_or(1)
            .max(1);
        let in_lap = i64::try_from(tick % ticks_per_lap).unwrap_or(0);
        let mut d = in_lap * self.speed_mm_per_tick;
        for ((a, b), len) in edges.into_iter().zip(lengths) {
            if d < len {
                return (
                    a.0 + (b.0 - a.0).signum() * d,
                    a.1 + (b.1 - a.1).signum() * d,
                );
            }
            d -= len;
        }
        self.corners[0]
    }
}

/// Display-only geometry in scene millimetres, without track identifiers.
pub struct DebugTruth {
    /// Loop corners for each moving object.
    pub paths: Vec<[(i64, i64); 4]>,
    /// Current locations in path order.
    pub positions: Vec<(i64, i64)>,
    /// Footprint of the detector occluder.
    pub building: [(i64, i64); 4],
}

/// Read the bundled scenario at a display tick without accessing a session.
pub fn debug_truth(tick: u64) -> DebugTruth {
    let t = Truth::demo();
    let (x, u) = t.occluder.x_mm;
    let (y, v) = t.occluder.y_mm;
    DebugTruth {
        paths: std::iter::once(t.vehicle.corners)
            .chain(t.others.iter().map(|(_, p)| p.corners))
            .collect(),
        positions: t.positions(tick).map(|(_, p)| p).collect(),
        building: [(x, y), (u, y), (u, v), (x, v)],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_paths_cross() {
        let truth = Truth::demo();
        for tick in [119, 120, 121] {
            let points: std::collections::BTreeSet<_> =
                truth.positions(tick).map(|(_, p)| p).collect();
            assert_eq!(points.len(), if tick == 120 { 1 } else { 4 });
        }
    }

    #[test]
    fn loop_positions() {
        let t = Truth::demo();
        let p = |tick| t.vehicle.position(tick);
        assert_eq!(p(0), (-60_000, -40_000));
        assert_eq!(p(1), (-59_500, -40_000));
        assert_eq!(p(240), (60_000, -40_000));
        assert_eq!(p(400), (60_000, 40_000));
        assert_eq!(p(640), (-60_000, 40_000));
        assert_eq!(p(799), (-60_000, -39_500));
        assert_eq!(p(800), p(0));
        assert_eq!(p(u64::MAX), p(u64::MAX % 800));
    }

    #[test]
    fn a_degenerate_loop_stays_on_the_first_corner() {
        let path = LoopPath {
            corners: [(7, 9), (7, 9), (7, 9), (7, 9)],
            speed_mm_per_tick: 500,
        };
        assert_eq!(path.position(0), (7, 9));
        assert_eq!(path.position(4), (7, 9));
    }

    #[test]
    fn occluded_for_eight_seconds_per_lap() {
        let t = Truth::demo();
        let hidden = (0..800)
            .filter(|&tick| t.occluder.hides(t.vehicle.position(tick)))
            .count();
        assert_eq!(hidden, 81); // 40 m at 0.5 m per tick, both ends inclusive
    }
}
