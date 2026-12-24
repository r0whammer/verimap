//! How good one view of a patch is, and what several views are worth together.

use crate::numeric::{V3, length, percent, ramp, sub};
use crate::settings::Rules;

/// How well a surface has been captured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Not seen, or seen without a single usable view.
    Missing,
    /// Seen, but not good enough yet.
    Partly,
    /// Good. Nothing more is needed here.
    Good,
}

/// The main thing that keeps a patch from being good.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Reason {
    /// Next to a surface that was seen, but never seen itself.
    NotSeen,
    /// Every view of it was blurry: move more slowly.
    Blurry,
    /// Every view of it was dark: add light.
    TooDark,
    /// It was only seen from far away.
    TooFar,
    /// It was only seen from very close.
    TooClose,
    /// It was only seen at a flat angle.
    FromTheSide,
    /// It needs views from other positions: move around it.
    FewAngles,
}

/// The quality of one view in percent, and what limits it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    pub percent: u8,
    pub limit: Reason,
}

/// The parts of a view's quality that are the same for the whole picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Picture {
    sharp: f32,
    light: f32,
}

impl Picture {
    pub fn new(sharpness: f32, brightness: f32, rules: &Rules) -> Self {
        let s = &rules.settings;
        Self {
            sharp: ramp(sharpness, s.blurry_sharpness, s.sharp_sharpness),
            light: ramp(brightness, s.dark_brightness, s.light_brightness),
        }
    }

    /// The quality of seeing a patch from this distance. `facing` is the
    /// cosine of the angle from straight on. A view is as good as its worst
    /// part. Of equally bad parts, the one that is easiest to fix wins.
    pub fn quality(self, distance: f32, facing: f32, rules: &Rules) -> Quality {
        let s = &rules.settings;
        let (worst, limit) = [
            (self.light, Reason::TooDark),
            (1.0 - ramp(distance, s.far_m, s.too_far_m), Reason::TooFar),
            (ramp(distance, s.too_close_m, s.close_m), Reason::TooClose),
            (
                ramp(facing, rules.side_cos, rules.facing_cos),
                Reason::FromTheSide,
            ),
        ]
        .into_iter()
        .fold((self.sharp, Reason::Blurry), |worst, part| {
            if part.0 < worst.0 { part } else { worst }
        });
        Quality {
            percent: percent(worst * 100.0),
            limit,
        }
    }
}

/// The most views remembered per patch.
const VIEWS: usize = 4;
const UNIT: f32 = 32767.0;

/// One remembered view. Quality 0 marks an empty slot, which adds nothing to
/// any score.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Seen {
    /// Direction from the patch to the camera, times [`UNIT`].
    from: [i16; 3],
    quality: Quality,
}

impl Seen {
    const NOTHING: Self = Self {
        from: [0; 3],
        quality: Quality {
            percent: 0,
            limit: Reason::NotSeen,
        },
    };

    #[allow(clippy::cast_possible_truncation)] // Unit vectors fit; `as` saturates.
    fn new(from: V3, quality: Quality) -> Self {
        Self {
            from: from.map(|v| (v * UNIT) as i16),
            quality,
        }
    }

    fn direction(self) -> V3 {
        self.from.map(|v| f32::from(v) / UNIT)
    }

    fn worth(self) -> f32 {
        f32::from(self.quality.percent)
    }
}

/// The best views of a patch from clearly different directions.
///
/// The score is a sum of three parts: the best view, the best few views, and
/// the angle between the two best placed views. Each part can only grow when
/// a view is added or a remembered view becomes better, and a remembered view
/// is replaced only when that raises the score. So the score never falls.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Evidence {
    views: [Seen; VIEWS],
    /// Why the latest useless view was useless.
    useless: Reason,
}

impl Evidence {
    pub const NONE: Self = Self {
        views: [Seen::NOTHING; VIEWS],
        useless: Reason::NotSeen,
    };

    /// Adds a view from the direction `from`, a unit vector from the patch to
    /// the camera.
    pub fn add(&mut self, from: V3, quality: Quality, rules: &Rules) {
        if quality.percent == 0 {
            self.useless = quality.limit;
            return;
        }
        self.insert(Seen::new(from, quality), rules);
    }

    /// Adds every view another patch has collected.
    pub fn absorb(&mut self, other: &Self, rules: &Rules) {
        for seen in other.views.iter().filter(|v| v.quality.percent > 0) {
            self.insert(*seen, rules);
        }
    }

    fn insert(&mut self, new: Seen, rules: &Rules) {
        let direction = new.direction();
        let nearest = self
            .views
            .iter_mut()
            .filter(|v| v.quality.percent > 0)
            .map(|v| (length(sub(v.direction(), direction)), v))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        // From almost the same place: keep the better picture, not both.
        if let Some((chord, view)) = nearest
            && chord < rules.separation_chord
        {
            if new.quality.percent > view.quality.percent {
                view.quality = new.quality;
            }
            return;
        }
        if let Some(empty) = self.views.iter_mut().find(|v| v.quality.percent == 0) {
            *empty = new;
            return;
        }
        let mut best = (worth(&self.views, rules), self.views);
        for slot in 0..VIEWS {
            let mut trial = self.views;
            for old in trial.iter_mut().skip(slot).take(1) {
                *old = new;
            }
            let total = worth(&trial, rules);
            if total > best.0 {
                best = (total, trial);
            }
        }
        self.views = best.1;
    }

    /// The score from 0 to 100.
    pub fn score(&self, rules: &Rules) -> u8 {
        percent(worth(&self.views, rules))
    }

    /// The main reason the score is not higher.
    pub fn reason(&self, rules: &Rules) -> Reason {
        let best = self.views.iter().fold(Seen::NOTHING, |best, v| {
            if v.worth() > best.worth() { *v } else { best }
        });
        // What better pictures could add, and what more angles could add.
        let from_quality = 100.0 - best.worth();
        let from_angles = best.worth() - worth(&self.views, rules);
        if best.quality.percent == 0 {
            self.useless
        } else if from_quality > from_angles {
            best.quality.limit
        } else {
            Reason::FewAngles
        }
    }
}

/// The value of a set of views, 0 to 100, before rounding.
fn worth(views: &[Seen; VIEWS], rules: &Rules) -> f32 {
    let s = &rules.settings;
    let mut sorted = views.map(Seen::worth);
    sorted.sort_by(|a, b| b.total_cmp(a));
    let best = sorted.iter().fold(0.0, |a: f32, b| a.max(*b));
    let wanted = usize::from(s.wanted_views);
    let several = sorted.iter().take(wanted).sum::<f32>() / f32::from(s.wanted_views);
    let mut spread = 0.0_f32;
    for (i, a) in views.iter().enumerate() {
        for b in views.iter().skip(i + 1) {
            let apart = length(sub(a.direction(), b.direction())) / rules.spread_chord;
            spread = spread.max(a.worth().min(b.worth()) * apart.min(1.0));
        }
    }
    (s.weight_best * best + s.weight_views * several + s.weight_spread * spread)
        / (s.weight_best + s.weight_views + s.weight_spread)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numeric::{cos_deg, unit};
    use crate::settings::Settings;
    use proptest::prelude::*;

    fn rules() -> Rules {
        Rules::new(Settings::default()).unwrap()
    }

    /// A direction this far from straight on, in the x-z plane.
    fn at(degrees: f32) -> V3 {
        let c = cos_deg(degrees.abs());
        [(1.0 - c * c).max(0.0).sqrt() * degrees.signum(), 0.0, c]
    }

    fn quality(percent: u8) -> Quality {
        Quality {
            percent,
            limit: Reason::TooFar,
        }
    }

    fn after(views: &[(f32, u8)]) -> Evidence {
        let mut evidence = Evidence::NONE;
        for (degrees, percent) in views {
            evidence.add(at(*degrees), quality(*percent), &rules());
        }
        evidence
    }

    #[test]
    fn a_view_is_as_good_as_its_worst_part() {
        let rules = rules();
        let clear = Picture::new(1.0, 0.5, &rules);
        for (picture, distance, facing, percent, limit) in [
            (Picture::new(0.35, 0.5, &rules), 1.0, 1.0, 50, "Blurry"),
            (Picture::new(0.0, 0.0, &rules), 1.0, 1.0, 0, "Blurry"),
            (Picture::new(1.0, 0.14, &rules), 1.0, 1.0, 50, "TooDark"),
            (clear, 3.0, 1.0, 50, "TooFar"),
            (clear, 9.0, 1.0, 0, "TooFar"),
            (clear, 0.25, 1.0, 50, "TooClose"),
            (clear, 1.0, cos_deg(74.9), 0, "FromTheSide"),
        ] {
            let q = picture.quality(distance, facing, &rules);
            assert_eq!(
                (q.percent, format!("{:?}", q.limit)),
                (percent, limit.into())
            );
        }
        assert_eq!(clear.quality(1.0, 1.0, &rules).percent, 100);
    }

    #[test]
    fn staying_in_place_is_not_enough_but_moving_is() {
        let rules = rules();
        let same_spot = after(&[(0.0, 100); 50]);
        assert_eq!(same_spot.score(&rules), 40);
        assert_eq!(same_spot.reason(&rules), Reason::FewAngles);
        // Shaking hands do not count as moving either.
        assert_eq!(
            after(&[(0.0, 100), (5.0, 100), (-5.0, 90)]).score(&rules),
            40
        );
        assert_eq!(after(&[(0.0, 100), (25.5, 100)]).score(&rules), 90);
        assert_eq!(
            after(&[(-13.0, 100), (0.0, 100), (13.0, 100)]).score(&rules),
            100
        );
        // Three views in a narrow fan are not good yet.
        assert!(after(&[(-5.0, 100), (3.5, 100), (12.0, 100)]).score(&rules) < 90);
    }

    #[test]
    fn a_better_picture_replaces_a_worse_one_from_the_same_place() {
        let rules = rules();
        let mut evidence = after(&[(0.0, 30)]);
        assert_eq!(evidence.score(&rules), 12);
        evidence.add(at(3.0), quality(20), &rules);
        assert_eq!(evidence.score(&rules), 12);
        evidence.add(at(3.0), quality(100), &rules);
        assert_eq!(evidence.score(&rules), 40);
    }

    #[test]
    fn full_memory_keeps_the_most_useful_views() {
        let rules = rules();
        let narrow = [(0.0, 50), (9.0, 50), (18.0, 50), (27.0, 50)];
        let mut evidence = after(&narrow);
        assert_eq!(evidence.score(&rules), 50);
        // Another view just like them changes nothing.
        evidence.add(at(36.0), quality(50), &rules);
        assert_eq!(evidence, after(&narrow));
        evidence.add(at(45.0), quality(100), &rules);
        assert!(evidence.score(&rules) > 50);
        evidence.add(at(-45.0), quality(100), &rules);
        assert!(evidence.score(&rules) >= 90);
    }

    #[test]
    fn the_reason_is_what_would_help_most() {
        let rules = rules();
        assert_eq!(Evidence::NONE.reason(&rules), Reason::NotSeen);
        let mut evidence = Evidence::NONE;
        for limit in [Reason::TooDark, Reason::Blurry] {
            evidence.add(at(0.0), Quality { percent: 0, limit }, &rules);
        }
        assert_eq!(evidence.score(&rules), 0);
        assert_eq!(evidence.reason(&rules), Reason::Blurry);
        // One view from far away: coming closer helps more than moving.
        evidence.add(at(0.0), quality(40), &rules);
        assert_eq!(evidence.reason(&rules), Reason::TooFar);
        // One nearly perfect view: moving helps more.
        evidence.add(at(0.0), quality(90), &rules);
        assert_eq!(evidence.reason(&rules), Reason::FewAngles);
    }

    #[test]
    fn joining_two_patches_keeps_both_sets_of_views() {
        let rules = rules();
        let mut left = after(&[(-20.0, 100)]);
        left.absorb(&after(&[(20.0, 100)]), &rules);
        assert_eq!(left.score(&rules), 90);
    }

    fn any_view() -> impl Strategy<Value = (V3, Quality)> {
        let limit = prop_oneof![
            Just(Reason::Blurry),
            Just(Reason::TooFar),
            Just(Reason::FromTheSide)
        ];
        (
            (-1.0_f32..1.0, -1.0_f32..1.0, 0.1_f32..1.0),
            0_u8..=100,
            limit,
        )
            .prop_map(|((x, y, z), percent, limit)| (unit([x, y, z]), Quality { percent, limit }))
    }

    proptest! {
        #[test]
        fn another_view_never_lowers_the_score(
            views in prop::collection::vec(any_view(), 1..40)
        ) {
            let rules = rules();
            let mut evidence = Evidence::NONE;
            let mut before = 0;
            for (from, quality) in views {
                evidence.add(from, quality, &rules);
                let score = evidence.score(&rules);
                prop_assert!(score >= before, "{score} after {before}");
                before = score;
            }
        }

        #[test]
        fn joining_never_lowers_the_better_score(
            a in prop::collection::vec(any_view(), 0..8),
            b in prop::collection::vec(any_view(), 0..8),
        ) {
            let rules = rules();
            let [mut a, b] = [a, b].map(|views| {
                let mut evidence = Evidence::NONE;
                for (from, quality) in views {
                    evidence.add(from, quality, &rules);
                }
                evidence
            });
            let before = a.score(&rules);
            a.absorb(&b, &rules);
            prop_assert!(a.score(&rules) >= before);
        }

        #[test]
        fn one_spot_is_never_good(
            percents in prop::collection::vec(0_u8..=100, 1..60),
            shake in prop::collection::vec(-3.9_f32..3.9, 60),
        ) {
            let rules = rules();
            let mut evidence = Evidence::NONE;
            for (percent, degrees) in percents.into_iter().zip(shake) {
                evidence.add(at(degrees), quality(percent), &rules);
            }
            prop_assert!(evidence.score(&rules) <= 40);
        }
    }
}
