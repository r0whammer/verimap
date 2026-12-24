//! Chooses the area that is most useful to look at next.

use crate::cells::{CellMap, cell_of, key, middle};
use crate::numeric::{V3, length, sub};
use crate::settings::Rules;

/// The most areas. With the default size of half a metre that is far more
/// than the default number of patches can fill.
const MAX_AREAS: usize = 16_384;

#[derive(Debug, Clone, PartialEq)]
struct Area {
    middle: V3,
    /// Missing work in whole patches, counted again in every update.
    need: f32,
    /// The work that was left when this area was given up, 0 if it was not.
    given_up: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Current {
    area: u16,
    least_need: f32,
    updates_without_progress: u32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Guide {
    areas: Vec<Area>,
    known: CellMap<u16>,
    current: Option<Current>,
}

impl Guide {
    /// The area a point belongs to. Nothing when there are too many areas.
    pub fn area_at(&mut self, point: V3, rules: &Rules) -> Option<u16> {
        let size = rules.settings.target_area_m;
        let cell = cell_of(point, 1.0 / size);
        let key = key(cell);
        if let Some(known) = self.known.get(&key) {
            return Some(*known);
        }
        let index = u16::try_from(self.areas.len()).ok()?;
        if self.areas.len() >= MAX_AREAS {
            return None;
        }
        self.known.insert(key, index);
        self.areas.push(Area {
            middle: cell.map(|c| middle(c, size)),
            need: 0.0,
            given_up: 0.0,
        });
        Some(index)
    }

    pub fn middle(&self, area: u16) -> Option<V3> {
        self.areas.get(usize::from(area)).map(|a| a.middle)
    }

    /// Starts counting the missing work again.
    pub fn clear_needs(&mut self) {
        for area in &mut self.areas {
            area.need = 0.0;
        }
    }

    pub fn add_need(&mut self, area: u16, need: f32) {
        for area in self.areas.iter_mut().skip(usize::from(area)).take(1) {
            area.need += need;
        }
    }

    /// The area to look at. It stays the same until it is done, until another
    /// one is clearly better, or until nothing has improved for a long time.
    pub fn choose(&mut self, camera: V3, rules: &Rules) -> Option<u16> {
        self.give_up_if_stuck(rules);
        let mut best = self.best(camera, rules);
        if best.is_none() {
            // Only given-up areas are left. Try them once more.
            for area in &mut self.areas {
                area.given_up = 0.0;
            }
            best = self.best(camera, rules);
        }
        let (best, best_value) = best?;
        let kept = self
            .current
            .and_then(|c| Some((c, self.value(self.area(c.area)?, camera, rules)?)))
            .filter(|(_, value)| best_value <= value * rules.settings.target_switch);
        let next = kept.map_or(
            Current {
                area: best,
                least_need: f32::MAX,
                updates_without_progress: 0,
            },
            |(current, _)| current,
        );
        self.current = Some(next);
        Some(next.area)
    }

    fn area(&self, index: u16) -> Option<&Area> {
        self.areas.get(usize::from(index))
    }

    /// How useful an area is from here. Nothing if it is done or given up.
    fn value(&self, area: &Area, camera: V3, rules: &Rules) -> Option<f32> {
        let s = &rules.settings;
        // A given-up area is worth another try once someone improved it.
        let skipped = area.given_up > 0.0 && area.need > 0.8 * area.given_up;
        let near = s.target_near_m;
        let value = area.need * near / (near + length(sub(area.middle, camera)));
        (area.need >= s.target_min_patches && !skipped).then_some(value)
    }

    fn best(&self, camera: V3, rules: &Rules) -> Option<(u16, f32)> {
        (0..)
            .zip(&self.areas)
            .filter_map(|(index, area)| Some((index, self.value(area, camera, rules)?)))
            // The first of equally good areas, whatever the order of events.
            .reduce(|best, next| if next.1 > best.1 { next } else { best })
    }

    fn give_up_if_stuck(&mut self, rules: &Rules) {
        let Some(mut current) = self.current.take() else {
            return;
        };
        let need = self.area(current.area).map_or(0.0, |a| a.need);
        current.updates_without_progress += 1;
        if need < 0.95 * current.least_need {
            current.least_need = need;
            current.updates_without_progress = 0;
        }
        if current.updates_without_progress < rules.settings.target_patience {
            self.current = Some(current);
            return;
        }
        for area in self
            .areas
            .iter_mut()
            .skip(usize::from(current.area))
            .take(1)
        {
            area.given_up = need;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;

    const HERE: V3 = [0.25, 0.25, 0.25];

    fn guide(needs: &[f32], rules: &Rules) -> Guide {
        let mut guide = Guide::default();
        for x in 0..needs.len() {
            let area = guide.area_at([x as f32 * 0.5 + 0.1, 0.1, 0.1], rules);
            assert_eq!(area, u16::try_from(x).ok());
        }
        set(&mut guide, needs);
        guide
    }

    fn set(guide: &mut Guide, needs: &[f32]) {
        guide.clear_needs();
        for (area, need) in (0..).zip(needs) {
            guide.add_need(area, *need);
        }
    }

    fn rules() -> Rules {
        Rules::new(Settings {
            target_patience: 5,
            ..Settings::default()
        })
        .unwrap()
    }

    #[test]
    fn points_in_one_cube_share_an_area() {
        let rules = rules();
        let mut guide = guide(&[1.0], &rules);
        assert_eq!(guide.area_at([0.4, 0.4, 0.4], &rules), Some(0));
        assert_eq!(guide.area_at([-0.1, 0.4, 0.4], &rules), Some(1));
        assert_eq!(guide.middle(1), Some([-0.25, 0.25, 0.25]));
        assert_eq!(guide.middle(2), None);
    }

    #[test]
    fn the_number_of_areas_is_limited() {
        let rules = rules();
        let mut guide = Guide::default();
        for x in 0..20_000 {
            let _ = guide.area_at([x as f32 * 0.5 + 0.1 - 1000.0, 0.0, 0.0], &rules);
        }
        assert_eq!(guide.areas.len(), MAX_AREAS);
        assert_eq!(guide.area_at([900.0, 9.0, 9.0], &rules), None);
        assert_eq!(guide.area_at([-999.9, 0.0, 0.0], &rules), Some(0));
    }

    #[test]
    fn nothing_is_suggested_when_little_is_missing() {
        let rules = rules();
        let mut guide = guide(&[7.9, 0.0], &rules);
        assert_eq!(guide.choose(HERE, &rules), None);
        set(&mut guide, &[8.0, 0.0]);
        assert_eq!(guide.choose(HERE, &rules), Some(0));
        set(&mut guide, &[0.0, 0.0]);
        assert_eq!(guide.choose(HERE, &rules), None);
    }

    #[test]
    fn near_areas_win_over_equal_far_ones() {
        let rules = rules();
        let mut guide = guide(&[20.0, 0.0, 0.0, 0.0, 0.0, 0.0, 22.0], &rules);
        assert_eq!(guide.choose(HERE, &rules), Some(0));
    }

    #[test]
    fn the_target_does_not_jump_between_two_similar_areas() {
        let rules = rules();
        let mut guide = guide(&[20.0, 20.0], &rules);
        assert_eq!(guide.choose(HERE, &rules), Some(0));
        for (left, right) in [(18.0, 21.0), (17.0, 22.0), (16.0, 17.0)] {
            set(&mut guide, &[left, right]);
            assert_eq!(guide.choose(HERE, &rules), Some(0));
        }
        set(&mut guide, &[10.0, 30.0]);
        assert_eq!(guide.choose(HERE, &rules), Some(1));
        set(&mut guide, &[30.0, 30.0]);
        assert_eq!(guide.choose(HERE, &rules), Some(1));
    }

    #[test]
    fn an_area_out_of_reach_is_skipped_until_the_rest_is_done() {
        let rules = rules();
        let mut guide = guide(&[50.0, 20.0], &rules);
        let chosen: Vec<_> = (0..8).map(|_| guide.choose(HERE, &rules)).collect();
        assert_eq!(chosen.first(), Some(&Some(0)));
        assert_eq!(chosen.last(), Some(&Some(1)));
        // Progress there makes it worth another look.
        set(&mut guide, &[39.0, 9.0]);
        assert_eq!(guide.choose(HERE, &rules), Some(0));
        // With nothing else left, it is suggested again.
        set(&mut guide, &[39.0, 0.0]);
        for _ in 0..20 {
            assert_eq!(guide.choose(HERE, &rules), Some(0));
        }
    }
}
