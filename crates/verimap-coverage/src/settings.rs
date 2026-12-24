//! Every threshold, in one place.

use core::fmt;

use crate::numeric::{chord, cos_deg, floor};

/// Which way is up in the world the camera positions use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpAxis {
    /// `y` is up, as in ARCore.
    Y,
    /// `z` is up, as in VeriMap's own scene coordinates.
    Z,
}

/// Everything that can be tuned. [`Settings::default`] is a starting point
/// chosen from geometry and synthetic scenes, not from real phone scans.
///
/// All of these can be changed during a scan with
/// [`CoverageMap::retune`](crate::CoverageMap::retune), except the four
/// marked **fixed for a scan**.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// Edge length of a surface patch in metres. Default 0.05. Halving it
    /// needs four times the memory. **Fixed for a scan.**
    pub patch_size_m: f32,
    /// The most places kept at once: patches, unseen places and open edges.
    /// Default 100 000, about 250 m² of surface. All of the memory is
    /// reserved at the start. **Fixed for a scan.**
    pub max_patches: u32,
    /// The most depth measurements used per update. A larger depth image is
    /// thinned evenly. Default 20 000. **Fixed for a scan.**
    pub max_depth_samples: u32,
    /// Edge length in metres of the areas that [`Target`](crate::Target)s
    /// are chosen from. Default 0.5. **Fixed for a scan.**
    pub target_area_m: f32,

    /// Depth closer than this is ignored, in metres. Default 0.2.
    pub min_depth_m: f32,
    /// Depth farther than this is ignored, in metres. Default 4.
    pub max_depth_m: f32,
    /// Depth with a lower confidence (0 to 255) is ignored. Default 80.
    /// Without a confidence image every measurement counts.
    pub min_confidence: u8,

    /// How far depth may be off and still belong to a known surface, in
    /// metres, before distance is considered. Default 0.04.
    pub match_base_m: f32,
    /// Extra allowance per square metre of distance, because depth from a
    /// phone gets worse quickly with distance. The total is
    /// `match_base_m + match_per_m2 * distance²`: 5 cm at 1 m, 9 cm at 2 m
    /// and 23 cm at 4 m by default (0.012). Larger values merge surfaces that
    /// are close together; smaller values can show one surface twice.
    pub match_per_m2: f32,
    /// Two measurements belong to the same surface when their directions
    /// differ by at most this angle. Default 60 degrees.
    pub same_surface_deg: f32,
    /// How many of the 25 measurements around a point must lie on one flat
    /// piece before it counts as a surface. Default 9.
    pub min_support: u8,
    /// How many updates must see a new surface before it is shown. Default 3.
    pub confirm_updates: u8,
    /// How many updates must look through an unseen place before it counts as
    /// open space. Default 2.
    pub open_updates: u8,
    /// How many updates in a row must look through a known surface before it
    /// is hidden, for example because a door moved. Its score is kept in case
    /// it returns. Default 10.
    pub vanish_updates: u8,
    /// A surface seen fewer than `confirm_updates` times is forgotten after
    /// this many updates without seeing it. Default 10, one or two seconds.
    pub forget_updates: u32,

    /// Sharpness at or below this makes a view useless. Default 0.2.
    ///
    /// Both sharpness limits assume a measure of 0 to 1 and must be set to
    /// match the measure the camera code really uses.
    pub blurry_sharpness: f32,
    /// Sharpness from which a view counts fully. Default 0.5.
    pub sharp_sharpness: f32,
    /// Brightness (0 to 1) at or below this makes a view useless.
    /// Default 0.08.
    pub dark_brightness: f32,
    /// Brightness from which a view counts fully. Default 0.2.
    pub light_brightness: f32,
    /// At or below this distance a view is useless, in metres. Default 0.15.
    pub too_close_m: f32,
    /// Distance from which a view counts fully, in metres. Default 0.35.
    pub close_m: f32,
    /// Distance up to which a view counts fully, in metres. Default 2.
    pub far_m: f32,
    /// At or beyond this distance a view is useless, in metres. Default 4.
    pub too_far_m: f32,
    /// Looking at a surface up to this angle from straight on counts fully.
    /// Default 45 degrees.
    pub facing_deg: f32,
    /// At or beyond this angle a view is useless. Default 75 degrees.
    pub side_deg: f32,

    /// Views closer together than this count as the same view. Default 8
    /// degrees: 28 cm sideways at 2 m.
    pub view_separation_deg: f32,
    /// The widest angle between two views that still helps. Default 25
    /// degrees: 90 cm sideways at 2 m.
    pub wanted_spread_deg: f32,
    /// How many different views are wanted, 1 to 4. Default 3.
    pub wanted_views: u8,
    /// Share of the score for the best single view. Default 0.3.
    pub weight_best: f32,
    /// Share of the score for the number of different views. Default 0.3.
    pub weight_views: f32,
    /// Share of the score for the angle between views. Default 0.4.
    pub weight_spread: f32,
    /// Below this score a seen surface still counts as missing. Default 20.
    pub partly_from: u8,
    /// From this score a surface is good. Default 80. One perfect viewpoint
    /// gives 40, two far enough apart give 90.
    pub good_from: u8,

    /// Which way is up, for the top-down summary. Default [`UpAxis::Y`].
    pub up: UpAxis,
    /// How much one unseen place counts when choosing where to look next,
    /// compared with one seen patch without any score. Default 4: only the
    /// edge of an unseen area is known, so the rest is larger than it looks.
    pub unseen_weight: f32,
    /// The least work, in whole missing patches, worth pointing at.
    /// Default 8.
    pub target_min_patches: f32,
    /// At this distance an area is half as attractive as one right here, in
    /// metres. Default 2.
    pub target_near_m: f32,
    /// Another area must be this many times better before the target
    /// changes. Default 1.5.
    pub target_switch: f32,
    /// After this many updates without progress the target is skipped until
    /// everything else is done: it may be out of reach. Default 150, about
    /// 15 to 30 seconds.
    pub target_patience: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            patch_size_m: 0.05,
            max_patches: 100_000,
            max_depth_samples: 20_000,
            target_area_m: 0.5,
            min_depth_m: 0.2,
            max_depth_m: 4.0,
            min_confidence: 80,
            match_base_m: 0.04,
            match_per_m2: 0.012,
            same_surface_deg: 60.0,
            min_support: 9,
            confirm_updates: 3,
            open_updates: 2,
            vanish_updates: 10,
            forget_updates: 10,
            blurry_sharpness: 0.2,
            sharp_sharpness: 0.5,
            dark_brightness: 0.08,
            light_brightness: 0.2,
            too_close_m: 0.15,
            close_m: 0.35,
            far_m: 2.0,
            too_far_m: 4.0,
            facing_deg: 45.0,
            side_deg: 75.0,
            view_separation_deg: 8.0,
            wanted_spread_deg: 25.0,
            wanted_views: 3,
            weight_best: 0.3,
            weight_views: 0.3,
            weight_spread: 0.4,
            partly_from: 20,
            good_from: 80,
            up: UpAxis::Y,
            unseen_weight: 4.0,
            target_min_patches: 8.0,
            target_near_m: 2.0,
            target_switch: 1.5,
            target_patience: 150,
        }
    }
}

/// Why settings were refused. The previous settings stay in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsError {
    /// A value is not a number or outside its range.
    OutOfRange {
        /// The setting.
        field: &'static str,
    },
    /// Two settings must be in increasing order and are not.
    WrongOrder {
        /// The setting that must be smaller.
        lower: &'static str,
        /// The setting that must be larger.
        upper: &'static str,
    },
    /// This setting cannot change during a scan. Start a new map instead.
    FixedForScan {
        /// The setting.
        field: &'static str,
    },
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRange { field } => write!(f, "{field}: out of range"),
            Self::WrongOrder { lower, upper } => write!(f, "{lower} must be below {upper}"),
            Self::FixedForScan { field } => write!(f, "{field}: cannot change during a scan"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// The farthest a surface may be moved to match a measurement, in patches.
/// Bounds the search along a surface's direction.
const MAX_REACH: f32 = 24.0;

/// Validated settings with the values derived from them.
#[derive(Debug, Clone, PartialEq)]
pub struct Rules {
    pub settings: Settings,
    pub cells_per_m: f32,
    /// How many cells to search on each side for an existing surface.
    pub reach: i32,
    pub same_surface_cos: f32,
    pub facing_cos: f32,
    pub side_cos: f32,
    pub separation_chord: f32,
    pub spread_chord: f32,
}

impl Rules {
    pub fn new(settings: Settings) -> Result<Self, SettingsError> {
        let s = &settings;
        check(s)?;
        let reach = tolerance(s, s.max_depth_m) / s.patch_size_m;
        if reach > MAX_REACH {
            return Err(SettingsError::OutOfRange {
                field: "match_per_m2",
            });
        }
        Ok(Self {
            cells_per_m: 1.0 / s.patch_size_m,
            reach: floor(reach) + 1,
            same_surface_cos: cos_deg(s.same_surface_deg),
            facing_cos: cos_deg(s.facing_deg),
            side_cos: cos_deg(s.side_deg),
            separation_chord: chord(s.view_separation_deg),
            spread_chord: chord(s.wanted_spread_deg),
            settings,
        })
    }

    /// New rules for a map that already exists.
    pub fn retuned(&self, settings: Settings) -> Result<Self, SettingsError> {
        let old = &self.settings;
        for (field, same) in [
            ("patch_size_m", old.patch_size_m == settings.patch_size_m),
            ("max_patches", old.max_patches == settings.max_patches),
            (
                "max_depth_samples",
                old.max_depth_samples == settings.max_depth_samples,
            ),
            ("target_area_m", old.target_area_m == settings.target_area_m),
        ] {
            if !same {
                return Err(SettingsError::FixedForScan { field });
            }
        }
        Self::new(settings)
    }

    /// How far off a depth at this distance may be, in metres.
    pub fn tolerance(&self, distance_m: f32) -> f32 {
        tolerance(&self.settings, distance_m)
    }
}

fn tolerance(s: &Settings, distance_m: f32) -> f32 {
    s.match_base_m + s.match_per_m2 * distance_m * distance_m
}

fn check(s: &Settings) -> Result<(), SettingsError> {
    let count = |v: u8| f32::from(v);
    // Whole numbers first: their limits are exact.
    for (field, value, high) in [
        ("max_patches", s.max_patches, 1_000_000),
        ("max_depth_samples", s.max_depth_samples, 100_000),
        ("forget_updates", s.forget_updates, 1_000_000),
        ("target_patience", s.target_patience, 1_000_000),
    ] {
        if !(1..=high).contains(&value) {
            return Err(SettingsError::OutOfRange { field });
        }
    }
    // Closed ranges. NaN is inside none of them.
    let weights = s.weight_best + s.weight_views + s.weight_spread;
    for (field, value, low, high) in [
        ("patch_size_m", s.patch_size_m, 0.02, 0.5),
        ("target_area_m", s.target_area_m, 0.1, 10.0),
        ("min_depth_m", s.min_depth_m, 0.01, 100.0),
        ("max_depth_m", s.max_depth_m, 0.01, 100.0),
        ("match_base_m", s.match_base_m, 0.001, 1.0),
        ("match_per_m2", s.match_per_m2, 0.0, 1.0),
        ("same_surface_deg", s.same_surface_deg, 10.0, 80.0),
        ("min_support", count(s.min_support), 5.0, 25.0),
        ("confirm_updates", count(s.confirm_updates), 1.0, 100.0),
        ("open_updates", count(s.open_updates), 1.0, 100.0),
        ("vanish_updates", count(s.vanish_updates), 1.0, 255.0),
        ("blurry_sharpness", s.blurry_sharpness, 0.0, 1e9),
        ("sharp_sharpness", s.sharp_sharpness, 0.0, 1e9),
        ("dark_brightness", s.dark_brightness, 0.0, 1.0),
        ("light_brightness", s.light_brightness, 0.0, 1.0),
        ("too_close_m", s.too_close_m, 0.0, 100.0),
        ("close_m", s.close_m, 0.0, 100.0),
        ("far_m", s.far_m, 0.0, 100.0),
        ("too_far_m", s.too_far_m, 0.0, 100.0),
        ("facing_deg", s.facing_deg, 0.0, 85.0),
        ("side_deg", s.side_deg, 0.0, 85.0),
        ("view_separation_deg", s.view_separation_deg, 1.0, 90.0),
        ("wanted_spread_deg", s.wanted_spread_deg, 1.0, 120.0),
        ("wanted_views", count(s.wanted_views), 1.0, 4.0),
        ("weight_best", s.weight_best, 0.0, 1.0),
        ("weight_views", s.weight_views, 0.0, 1.0),
        ("weight_spread", s.weight_spread, 0.0, 1.0),
        ("sum of the three weights", weights, 0.1, 3.0),
        ("partly_from", count(s.partly_from), 1.0, 100.0),
        ("good_from", count(s.good_from), 1.0, 100.0),
        ("unseen_weight", s.unseen_weight, 0.0, 1000.0),
        ("target_min_patches", s.target_min_patches, 0.1, 1e6),
        ("target_near_m", s.target_near_m, 0.01, 1000.0),
        ("target_switch", s.target_switch, 1.0, 1000.0),
    ] {
        if !(low..=high).contains(&value) {
            return Err(SettingsError::OutOfRange { field });
        }
    }
    let (partly, good) = (count(s.partly_from), count(s.good_from));
    for ((lower, low), (upper, high)) in [
        (
            ("min_depth_m", s.min_depth_m),
            ("max_depth_m", s.max_depth_m),
        ),
        (
            ("blurry_sharpness", s.blurry_sharpness),
            ("sharp_sharpness", s.sharp_sharpness),
        ),
        (
            ("dark_brightness", s.dark_brightness),
            ("light_brightness", s.light_brightness),
        ),
        (("too_close_m", s.too_close_m), ("close_m", s.close_m)),
        (("close_m", s.close_m), ("far_m", s.far_m)),
        (("far_m", s.far_m), ("too_far_m", s.too_far_m)),
        (("facing_deg", s.facing_deg), ("side_deg", s.side_deg)),
        (
            ("view_separation_deg", s.view_separation_deg),
            ("wanted_spread_deg", s.wanted_spread_deg),
        ),
        (("partly_from", partly), ("good_from", good)),
    ] {
        if low >= high {
            return Err(SettingsError::WrongOrder { lower, upper });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(change: impl FnOnce(&mut Settings)) -> Settings {
        let mut settings = Settings::default();
        change(&mut settings);
        settings
    }

    #[test]
    fn defaults_are_valid_and_match_their_documentation() {
        let rules = Rules::new(Settings::default()).unwrap();
        for (distance, expected) in [(1.0, 0.052), (2.0, 0.088), (4.0, 0.232)] {
            assert!((rules.tolerance(distance) - expected).abs() < 1e-6);
        }
        assert_eq!(rules.reach, 5);
    }

    #[test]
    fn values_outside_their_range_are_named() {
        for (settings, field) in [
            (with(|s| s.patch_size_m = f32::NAN), "patch_size_m"),
            (with(|s| s.patch_size_m = 0.0), "patch_size_m"),
            (with(|s| s.max_patches = 0), "max_patches"),
            (with(|s| s.target_patience = 2_000_000), "target_patience"),
            (with(|s| s.max_depth_m = f32::INFINITY), "max_depth_m"),
            (with(|s| s.wanted_views = 5), "wanted_views"),
            // Each value is allowed, but the search would be too long.
            (with(|s| s.match_per_m2 = 0.5), "match_per_m2"),
            (
                with(|s| {
                    s.weight_best = 0.0;
                    s.weight_views = 0.0;
                    s.weight_spread = 0.0;
                }),
                "sum of the three weights",
            ),
        ] {
            let error = Rules::new(settings).unwrap_err();
            assert_eq!(error, SettingsError::OutOfRange { field });
            assert_eq!(error.to_string(), format!("{field}: out of range"));
        }
    }

    #[test]
    fn pairs_must_be_in_order() {
        let error = Rules::new(with(|s| s.good_from = 10)).unwrap_err();
        assert_eq!(
            error,
            SettingsError::WrongOrder {
                lower: "partly_from",
                upper: "good_from"
            }
        );
        assert_eq!(error.to_string(), "partly_from must be below good_from");
    }

    #[test]
    fn a_running_scan_keeps_its_patch_size_and_limits() {
        let rules = Rules::new(Settings::default()).unwrap();
        for (settings, field) in [
            (with(|s| s.patch_size_m = 0.1), "patch_size_m"),
            (with(|s| s.max_patches = 5), "max_patches"),
            (with(|s| s.max_depth_samples = 5), "max_depth_samples"),
            (with(|s| s.target_area_m = 1.0), "target_area_m"),
        ] {
            let error = rules.retuned(settings).unwrap_err();
            assert_eq!(error, SettingsError::FixedForScan { field });
            assert!(error.to_string().ends_with("cannot change during a scan"));
        }
        let stricter = rules.retuned(with(|s| s.good_from = 90)).unwrap();
        assert_eq!(stricter.settings.good_from, 90);
    }
}
