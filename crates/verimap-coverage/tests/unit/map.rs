//! Whole scans of made-up scenes. Part of the crate's unit tests, so that the
//! map's inner bookkeeping can be checked as well.

use std::collections::BTreeMap;

use proptest::prelude::*;

use super::*;
use crate::scene::{
    self, Noise, Random, Rect, Shot, block, box_on_floor, room, shoot, shoot_sized, turned,
    turned_scene, wall,
};
use crate::settings::UpAxis;
use crate::{CameraPose, DepthImage, Lens};

const EXACT: Noise = Noise {
    pixel: 0.0,
    frame: 0.0,
    seed: 0,
};

fn noisy(seed: u64) -> Noise {
    Noise {
        pixel: 0.01,
        frame: 0.02,
        seed,
    }
}

fn map() -> CoverageMap {
    CoverageMap::new(Settings::default()).unwrap()
}

/// 10 cm patches, for long scans.
fn coarse() -> CoverageMap {
    CoverageMap::new(Settings {
        patch_size_m: 0.1,
        max_patches: 20_000,
        ..Settings::default()
    })
    .unwrap()
}

fn see(map: &mut CoverageMap, shot: &Shot) -> UpdateReport {
    let report = map.update(&shot.view()).unwrap();
    assert!(report.applied);
    report
}

/// Updates from one place, enough to confirm surfaces and open space.
fn stare(map: &mut CoverageMap, scene: &[Rect], from: V3, at: V3) {
    let shot = shoot(scene, from, at, EXACT);
    for _ in 0..6 {
        see(map, &shot);
    }
}

/// Moves the camera in a straight line while it looks at one point.
fn pan(map: &mut CoverageMap, scene: &[Rect], from: V3, to: V3, at: V3, noise: fn(u64) -> Noise) {
    for step in 0..12_u8 {
        let share = f32::from(step) / 11.0;
        let here = scene::add(from, scene::add(to, from, -1.0), share);
        see(map, &shoot(scene, here, at, noise(u64::from(step))));
    }
}

fn exact(_: u64) -> Noise {
    EXACT
}

/// The patch nearest to a point.
fn nearest(map: &CoverageMap, point: V3) -> Patch {
    let far = |patch: &Patch| length(sub(patch.center, point));
    let patch = map
        .patches()
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .unwrap();
    assert!(far(&patch) < 0.1, "nothing near {point:?}");
    patch
}

fn unseen(map: &CoverageMap) -> Vec<Patch> {
    map.patches().filter(|patch| !patch.seen()).collect()
}

fn shown(map: &CoverageMap) -> BTreeMap<PatchId, Patch> {
    map.patches().map(|patch| (patch.id, patch)).collect()
}

/// How many seen patches share a column with another one that faces the same
/// way: one surface shown in several layers.
fn stacked(map: &CoverageMap) -> usize {
    let mut columns = BTreeMap::new();
    for patch in map.patches().filter(Patch::seen) {
        let axis = Axis::dominant(patch.normal);
        let [x, y, z] = cell_of(patch.center, map.rules.cells_per_m);
        let front = axis.of(patch.normal) > 0.0;
        let column = match axis {
            Axis::X => [y, z],
            Axis::Y => [x, z],
            Axis::Z => [x, y],
        };
        *columns
            .entry((format!("{axis:?}"), front, column))
            .or_insert(0) += 1;
    }
    columns.values().filter(|count| **count > 1).count()
}

/// Checks the bookkeeping: every place is in exactly the cell it belongs to,
/// and nothing exceeds its limit.
fn check_consistency(map: &CoverageMap) {
    let most = map.rules.settings.max_patches as usize;
    assert!(map.places.len() <= most);
    assert_eq!(map.places.len(), map.records.len());
    let mut linked = BTreeMap::new();
    for cell in map.cells.keys() {
        for index in map.in_cell(*cell).take(most + 1) {
            assert_eq!(linked.insert(index, *cell), None, "{index} linked twice");
        }
    }
    for (index, place) in (0..).zip(&map.places) {
        let cell = key(cell_of(place.center, map.rules.cells_per_m));
        let expected = !matches!(place.kind, Kind::Empty | Kind::Merged);
        assert_eq!(linked.get(&index).copied(), expected.then_some(cell));
    }
    let empty = map.places.iter().filter(|p| p.kind == Kind::Empty).count();
    assert_eq!(map.free.len(), empty);
}

#[test]
fn a_skipped_corner_is_missing_until_it_is_seen() {
    // A room corner at x = 0, z = 0. Both walls are scanned, but nobody looks
    // at the first metre next to the corner.
    let scene = room();
    let mut map = map();
    for (from, to, at) in [
        ([1.6, 1.2, 1.6], [2.8, 1.2, 1.6], [2.2, 1.2, 0.0]),
        ([1.6, 1.2, 1.6], [1.6, 1.2, 2.8], [0.0, 1.2, 2.2]),
    ] {
        pan(&mut map, &scene, from, to, at, exact);
    }
    stare(&mut map, &scene, [2.5, 1.2, 1.8], [4.0, 1.2, 3.0]);
    stare(&mut map, &scene, [2.5, 1.2, 1.8], [4.0, 1.2, 3.0]);
    let in_corner = |patch: &Patch| patch.center[0] < 1.3 && patch.center[2] < 1.3;
    let (middle, high) = ([0.4, 1.2, 0.0], 0.2);
    let along = |patch: &Patch| (patch.center[1] - middle[1]).abs() < high;
    let missing: Vec<_> = unseen(&map)
        .into_iter()
        .filter(|patch| in_corner(patch) && along(patch))
        .collect();
    // The edge of what was seen is a strip on each wall.
    assert!(missing.len() >= 14, "{}", missing.len());
    for patch in &missing {
        assert_eq!(patch.level, Level::Missing);
        assert_eq!((patch.score, patch.reason), (0, Some(Reason::NotSeen)));
    }

    pan(
        &mut map,
        &scene,
        [1.9, 1.2, 1.2],
        [1.2, 1.2, 1.9],
        [0.0, 1.2, 0.0],
        exact,
    );
    assert!(!unseen(&map).iter().any(|p| in_corner(p) && along(p)));
    for before in missing {
        // Each strip is now a surface of its own, or was only a guess at how
        // the wall goes on.
        let now = map.patch(before.id);
        assert!(now.is_none_or(|patch| patch.score > 0), "{now:?}");
    }
    assert!(nearest(&map, middle).score >= 40);
    check_consistency(&map);
}

#[test]
fn the_target_points_at_the_skipped_corner() {
    let scene = room();
    let mut map = coarse();
    // Around the room, but never toward the corner at x = 0, z = 0.
    let center = [2.2, 1.3, 1.7];
    for (x, z) in [(4.0, 0.0), (4.0, 1.5), (4.0, 3.0), (2.0, 3.0), (0.0, 3.0)] {
        for y in [0.4, 1.3, 2.2] {
            for (dx, dz) in [(-0.6, 0.5), (0.0, 0.0), (0.6, -0.5)] {
                let from = [center[0] + dx, center[1], center[2] + dz];
                for _ in 0..3 {
                    see(&mut map, &shoot(&scene, from, [x, y, z], EXACT));
                }
            }
        }
    }
    let target = map.target().unwrap();
    assert_eq!(target.reason, Reason::NotSeen);
    let [x, _, z] = target.look_at;
    assert!(x < 2.6 && z < 2.0, "{target:?}");
    assert_eq!(map.patch(target.patch).unwrap().center, target.look_at);
}

#[test]
fn moving_around_improves_a_surface_and_what_is_next_to_it() {
    let scene = box_on_floor();
    let mut map = map();
    let (top, floor) = ([0.0, 0.5, 0.0], [0.55, 0.0, 0.0]);
    stare(&mut map, &scene, [0.0, 1.7, 1.0], top);
    let before = nearest(&map, top);
    assert_eq!(before.level, Level::Partly);
    assert_eq!((before.score, before.reason), (40, Some(Reason::FewAngles)));
    // Staying there does not help.
    for _ in 0..5 {
        stare(&mut map, &scene, [0.0, 1.7, 1.0], top);
    }
    assert_eq!(nearest(&map, top), before);
    let beside = nearest(&map, floor).score;

    pan(
        &mut map,
        &scene,
        [-0.7, 1.5, 1.0],
        [0.7, 1.5, 1.0],
        top,
        exact,
    );
    let after = map.patch(before.id).unwrap();
    assert_eq!((after.level, after.reason), (Level::Good, None));
    assert!(nearest(&map, floor).score > beside);
}

#[test]
fn turning_on_the_spot_never_makes_anything_good() {
    let scene = room();
    let mut map = map();
    for step in 0..40_u8 {
        let at = [1.0 + f32::from(step) * 0.05, 1.2, 0.0];
        let shot = shoot(&scene, [2.0, 1.2, 0.9], at, noisy(step.into()));
        see(&mut map, &shot);
    }
    let best = map.patches().map(|patch| patch.score).max();
    assert!(best <= Some(40), "{best:?}");
}

#[test]
fn a_blocked_view_does_not_count() {
    let mut scene = wall();
    let mut map = map();
    stare(&mut map, &scene, [0.0, 1.2, 1.5], [0.0, 1.2, 0.0]);
    let before = nearest(&map, [0.0, 1.2, 0.0]);
    scene.extend(block([-0.4, 0.8, 0.5], [0.4, 1.6, 0.7]));
    pan(
        &mut map,
        &scene,
        [-0.3, 1.2, 1.9],
        [0.3, 1.2, 1.9],
        [0.0, 1.2, 0.0],
        exact,
    );
    assert_eq!(map.patch(before.id), Some(before));
    // Beside the block the wall is visible and gains.
    assert!(nearest(&map, [0.75, 1.2, 0.0]).score > before.score);
}

#[test]
fn a_weak_patch_says_what_is_wrong() {
    let scene = wall();
    let at = [0.0, 1.2, 0.0];
    let try_view = |from: V3, sharpness: f32, brightness: f32| {
        let mut map = map();
        let mut shot = shoot(&scene, from, at, EXACT);
        (shot.sharpness, shot.brightness) = (sharpness, brightness);
        for _ in 0..4 {
            see(&mut map, &shot);
        }
        let patch = nearest(&map, at);
        (patch.level, patch.reason.unwrap())
    };
    let front = [0.0, 1.2, 1.0];
    assert_eq!(try_view(front, 0.1, 0.5), (Level::Missing, Reason::Blurry));
    assert_eq!(try_view(front, 0.9, 0.0), (Level::Missing, Reason::TooDark));
    assert_eq!(
        try_view([0.0, 1.2, 3.8], 0.9, 0.5),
        (Level::Missing, Reason::TooFar)
    );
    assert_eq!(
        try_view([0.0, 1.2, 0.22], 0.9, 0.5),
        (Level::Missing, Reason::TooClose)
    );
    assert_eq!(
        try_view([1.4, 1.2, 0.5], 0.9, 0.5),
        (Level::Missing, Reason::FromTheSide)
    );
    assert_eq!(
        try_view(front, 0.9, 0.5),
        (Level::Partly, Reason::FewAngles)
    );
}

#[test]
fn stray_points_never_become_a_surface() {
    let mut map = map();
    let mut random = Random(7);
    for _ in 0..40 {
        let mut shot = shoot(&wall(), [0.0, 1.2, 1.5], [0.0, 1.2, 0.0], EXACT);
        for _ in 0..200 {
            let pixel = usize::try_from(random.next() % 14_400).unwrap();
            shot.depth[pixel] = 0.9 + 0.4 * random.even();
        }
        see(&mut map, &shot);
    }
    assert!(map.patches().count() > 500);
    for patch in map.patches().filter(Patch::seen) {
        assert!(patch.center[2].abs() < 0.02, "{patch:?}");
    }
    check_consistency(&map);
}

#[test]
fn a_blob_seen_only_once_is_forgotten() {
    let mut map = map();
    let mut shot = shoot(&wall(), [0.0, 1.2, 1.5], [0.0, 1.2, 0.0], EXACT);
    shot.depth.fill(0.0);
    let empty = shot.clone();
    for row in 40..50 {
        shot.depth[row * 160 + 70..row * 160 + 80].fill(1.0);
    }
    see(&mut map, &shot);
    assert!(!map.candidates.is_empty());
    for _ in 0..11 {
        see(&mut map, &empty);
    }
    assert!(map.candidates.is_empty() && map.cells.is_empty());
    assert_eq!(map.patches().count(), 0);
    assert_eq!(map.free.len(), map.places.len());
    // The slots are used again.
    let used = map.places.len();
    see(&mut map, &shot);
    assert_eq!(map.places.len(), used);
    check_consistency(&map);
}

#[test]
fn noise_does_not_show_a_surface_in_layers() {
    for turn in [false, true] {
        let (scene, place): (_, fn(V3) -> V3) = if turn {
            (turned_scene(&room()), turned)
        } else {
            (room(), |point| point)
        };
        let mut map = map();
        // Walk from the far side up to the wall.
        for step in 0..40_u8 {
            let share = f32::from(step) / 39.0;
            let from = place([3.4 - 2.2 * share, 1.3, 1.0 + share]);
            let shot = shoot(&scene, from, place([0.0, 1.2, 1.5]), noisy(step.into()));
            see(&mut map, &shot);
        }
        let seen = map.patches().filter(Patch::seen).count();
        let layers = stacked(&map);
        assert!(seen > 2_000, "{seen}");
        assert!(layers * 100 < seen, "{layers} of {seen} columns, {turn}");
        for patch in map.patches().filter(|p| p.score >= 80) {
            let off = scene.iter().map(|r| r.off(patch.center));
            assert!(off.fold(f32::MAX, f32::min) < 0.06, "{patch:?}");
        }
        check_consistency(&map);
    }
}

#[test]
fn a_wrong_first_position_is_corrected() {
    // The first pictures show the wall 15 cm too far away.
    let scene = wall();
    let mut map = map();
    let far = Noise {
        frame: 0.0,
        ..EXACT
    };
    let mut shot = shoot(&scene, [0.0, 1.2, 3.0], [0.0, 1.2, 0.0], far);
    for depth in &mut shot.depth {
        *depth *= 1.05;
    }
    for _ in 0..4 {
        see(&mut map, &shot);
    }
    let first = nearest(&map, [0.0, 1.2, -0.12]);
    pan(
        &mut map,
        &scene,
        [-0.5, 1.2, 1.2],
        [0.5, 1.2, 1.2],
        [0.0, 1.2, 0.0],
        noisy,
    );
    let now = nearest(&map, [0.0, 1.2, 0.0]);
    assert!(now.center[2].abs() < 0.03, "{now:?}");
    assert!(now.score > first.score);
    let around = |p: &Patch| (p.center[0]).abs() < 0.5 && (p.center[1] - 1.2).abs() < 0.3;
    let count = map.patches().filter(around).count();
    // 1 m by 60 cm, in one layer.
    assert!((200..=260).contains(&count), "{count}");
    check_consistency(&map);
}

#[test]
fn open_space_next_to_a_surface_is_not_missing() {
    // A shelf board, 2 cm thick, in front of a wall that is far behind.
    let mut scene = block([-0.5, 1.0, 0.0], [0.5, 1.02, 0.4]);
    scene.push(Rect {
        corner: [-4.0, 0.0, -2.0],
        u: [8.0, 0.0, 0.0],
        v: [0.0, 4.0, 0.0],
    });
    scene.push(Rect {
        corner: [-4.0, 0.0, -2.0],
        u: [8.0, 0.0, 0.0],
        v: [0.0, 0.0, 6.0],
    });
    let mut map = map();
    // One look at the top and one at each open edge. A side counts as open
    // only when someone looked at it from less than 60 degrees.
    let cameras = [
        [0.0, 2.2, 1.0],
        [-1.4, 1.4, 0.4],
        [0.0, 1.4, 1.5],
        [1.4, 1.4, 0.4],
    ];
    // Twice, because each look can also find new edges.
    for from in cameras.iter().chain(&cameras) {
        stare(&mut map, &scene, *from, [0.0, 1.0, 0.2]);
    }
    let top = nearest(&map, [0.0, 1.02, 0.2]);
    assert!(top.score >= 40);
    // Its front, left and right edges were seen to be open. The back edge
    // hides a side that could only be seen from behind.
    let board = |p: &Patch| p.center[1] > 0.8 && p.center[1] < 1.2 && p.center[2] > -0.2;
    let missing: Vec<_> = unseen(&map).into_iter().filter(board).collect();
    assert!(!missing.is_empty());
    for patch in missing {
        assert!(
            patch.center[2] < 0.06 && patch.normal[2] < -0.9,
            "{patch:?}"
        );
    }
}

#[test]
fn sides_of_an_object_are_missing_until_someone_walks_around_it() {
    let scene = box_on_floor();
    let mut map = map();
    let at = [0.0, 0.3, 0.0];
    for x in [-0.15, 0.0, 0.15] {
        stare(&mut map, &scene, [x, 1.2, 1.4], at);
    }
    let above_floor = |p: &Patch| p.center[1] > 0.2 && length(sub(p.center, at)) < 0.6;
    let missing = unseen(&map);
    for (side, name) in [(0, "left or right"), (2, "back")] {
        let found = missing
            .iter()
            .filter(|p| above_floor(p) && p.normal[side].abs() > 0.9)
            .count();
        assert!(found >= 5, "{found} on the {name}");
    }
    let round = [
        (1.4, 0.0),
        (1.0, -1.0),
        (0.0, -1.4),
        (-1.0, -1.0),
        (-1.4, 0.0),
    ];
    for (x, z) in round {
        stare(&mut map, &scene, [x, 1.2, z], at);
    }
    let left: Vec<_> = unseen(&map).into_iter().filter(above_floor).collect();
    assert!(left.len() <= 3, "{left:?}");
    assert!(nearest(&map, [0.0, 0.25, -0.3]).seen());
    check_consistency(&map);
}

#[test]
fn a_surface_that_goes_away_is_hidden_and_keeps_its_score() {
    let empty = room();
    let mut with_door = empty.clone();
    with_door.extend(block([1.5, 0.0, 1.0], [2.5, 2.0, 1.05]));
    let mut map = map();
    let (left, right, at) = ([1.4, 1.2, 2.7], [2.6, 1.2, 2.7], [2.0, 1.2, 1.0]);
    pan(&mut map, &with_door, left, right, at, exact);
    let door = nearest(&map, [2.0, 1.2, 1.05]);
    assert!(door.score >= 80);
    pan(&mut map, &empty, left, right, at, exact);
    assert_eq!(map.patch(door.id), None);
    stare(&mut map, &with_door, [2.0, 1.2, 2.7], at);
    assert_eq!(map.patch(door.id), Some(door));
    check_consistency(&map);
}

#[test]
fn lost_tracking_and_bad_input_change_nothing() {
    let scene = wall();
    let mut map = map();
    pan(
        &mut map,
        &scene,
        [-0.4, 1.2, 1.5],
        [0.4, 1.2, 1.5],
        [0.0, 1.2, 0.0],
        exact,
    );
    let shot = shoot(&scene, [1.0, 1.2, 1.0], [1.0, 1.2, 0.0], EXACT);
    let before = map.clone();

    let mut bad = shot.clone();
    bad.depth[77] = f32::NAN;
    assert_eq!(
        map.update(&bad.view()),
        Err(InputError::BadDepth { index: 77 })
    );
    let mut view = shot.view();
    view.lens.fx = -1.0;
    assert!(map.update(&view).is_err());
    assert_eq!(map, before);

    let mut lost = shot.view();
    lost.tracking = Tracking::Lost;
    lost.pose.position = [f32::NAN; 3];
    let report = map.update(&lost).unwrap();
    assert!(!report.applied && report.changed == 0 && map.changed().is_empty());
    map.changed = before.changed.clone();
    assert_eq!(map, before);
}

#[test]
fn only_changed_patches_are_reported() {
    let scene = box_on_floor();
    let mut map = map();
    let mut before = shown(&map);
    let (mut reported, mut all) = (0, 0);
    for step in 0..40_u8 {
        let x = f32::from(step) / 20.0 - 1.0;
        let shot = shoot(&scene, [x, 1.3, 1.3], [0.0, 0.3, 0.0], noisy(step.into()));
        let report = see(&mut map, &shot);
        let after = shown(&map);
        let mut listed = map.changed().to_vec();
        listed.sort_unstable();
        listed.dedup();
        assert_eq!(listed.len(), map.changed().len(), "listed twice");
        assert_eq!(report.changed as usize, listed.len());
        for id in before.keys().chain(after.keys()) {
            if before.get(id) != after.get(id) {
                assert!(listed.binary_search(id).is_ok(), "{id:?} not reported");
            }
        }
        reported += listed.len();
        all += after.len();
        before = after;
    }
    // Most patches stay as they are from one update to the next.
    assert!(reported * 4 < all, "{reported} of {all}");
}

#[test]
fn a_full_map_says_so_and_still_improves() {
    let scene = wall();
    let mut map = CoverageMap::new(Settings {
        max_patches: 300,
        ..Settings::default()
    })
    .unwrap();
    let reserved = map.memory_bytes();
    let table = map.cells.capacity();
    assert!(!map.is_full());
    let shot = shoot(&scene, [-0.5, 1.2, 1.5], [0.0, 1.2, 0.0], EXACT);
    let report = see(&mut map, &shot);
    assert!(map.is_full() && report.not_stored > 0);
    for step in 0..60_u8 {
        let x = f32::from(step) / 60.0 - 0.5;
        let shot = shoot(&scene, [x, 1.2, 1.5], [x, 1.2, 0.0], noisy(step.into()));
        see(&mut map, &shot);
        check_consistency(&map);
    }
    assert!(map.is_full() && map.progress().good > 100);
    assert_eq!(map.memory_bytes(), reserved);
    assert!(map.cells.capacity() <= table);
    assert_eq!(map.patch(PatchId(300)), None);
}

#[test]
fn the_default_memory_is_what_the_documentation_says() {
    let bytes = map().memory_bytes();
    assert!((18_000_000..24_000_000).contains(&bytes), "{bytes}");
    assert_eq!(size_of::<Place>(), 20);
}

#[test]
fn the_target_stays_put_while_someone_walks() {
    let scene = room();
    let mut map = coarse();
    let mut areas = Vec::new();
    for step in 0..90_u8 {
        let share = f32::from(step) / 90.0;
        // Up and down with the hand, and once along the room.
        let bob = f32::from(step % 6) * 0.03;
        let from = [1.0 + 2.0 * share, 1.3 + bob, 1.5];
        let at = [1.0 + 2.0 * share, 1.2, 0.0];
        see(&mut map, &shoot(&scene, from, at, noisy(step.into())));
        if let Some(target) = map.target() {
            let area = cell_of(target.look_at, 2.0);
            if areas.last() != Some(&area) {
                areas.push(area);
            }
        }
    }
    assert!(!areas.is_empty() && areas.len() <= 5, "{areas:?}");
    let mut returns = areas.clone();
    returns.sort_unstable();
    returns.dedup();
    assert_eq!(returns.len(), areas.len(), "went back and forth: {areas:?}");
}

#[test]
fn an_empty_or_finished_map_has_no_target() {
    let mut map = map();
    assert_eq!(map.target(), None);
    assert_eq!(map.progress(), Progress::default());
    let settings = Settings {
        target_min_patches: 1e6,
        ..Settings::default()
    };
    stare(&mut map, &wall(), [0.0, 1.2, 1.5], [0.0, 1.2, 0.0]);
    assert!(map.target().is_some());
    map.retune(settings).unwrap();
    assert_eq!(map.target(), None);
}

#[test]
fn settings_can_change_during_a_scan() {
    let mut map = map();
    pan(
        &mut map,
        &wall(),
        [-0.5, 1.2, 1.5],
        [0.5, 1.2, 1.5],
        [0.0, 1.2, 0.0],
        exact,
    );
    let good = map.progress().good;
    assert!(good > 0);
    let before = shown(&map);
    let strict = Settings {
        good_from: 100,
        weight_best: 0.0,
        wanted_spread_deg: 90.0,
        ..Settings::default()
    };
    map.retune(strict.clone()).unwrap();
    assert_eq!(map.settings(), &strict);
    assert_eq!(map.progress().good, 0);
    for (id, patch) in shown(&map) {
        assert!(map.changed().contains(&id) || before.get(&id) == Some(&patch));
    }
    let wrong = Settings {
        patch_size_m: 0.1,
        ..strict.clone()
    };
    let error = SettingsError::FixedForScan {
        field: "patch_size_m",
    };
    assert_eq!(map.retune(wrong), Err(error));
    assert_eq!(map.settings(), &strict);
    map.retune(Settings::default()).unwrap();
    assert_eq!(shown(&map), before);
}

#[test]
fn seen_from_above() {
    let mut map = map();
    assert_eq!(map.top_down().squares, []);
    let scene = room();
    stare(&mut map, &scene, [2.0, 1.2, 1.6], [2.0, 1.2, 0.0]);
    let picture = map.top_down();
    let progress = map.progress();
    assert_eq!(
        picture.squares.len(),
        (picture.columns * picture.rows) as usize
    );
    let seen: u32 = picture.squares.iter().map(|s| s.seen).sum();
    let unseen: u32 = picture.squares.iter().map(|s| s.unseen).sum();
    assert_eq!(seen, progress.good + progress.partly + progress.missing);
    assert_eq!(unseen, progress.unseen);
    // A wall seen from above is a line.
    assert!(picture.columns >= 6 && picture.rows <= 3, "{picture:?}");
    assert!((picture.origin[1]).abs() <= 0.25);

    let z_up = Settings {
        up: UpAxis::Z,
        ..Settings::default()
    };
    map.retune(z_up).unwrap();
    assert!(map.top_down().rows >= 4);
}

/// A number that stands for everything the overlay can see.
fn fingerprint(map: &CoverageMap) -> u64 {
    let mut hash = 0xCBF2_9CE4_8422_2325_u64;
    let mut add = |value: u32| {
        hash = (hash ^ u64::from(value)).wrapping_mul(0x0000_0100_0000_01B3);
    };
    for patch in map.patches() {
        add(patch.id.index());
        for v in patch.center.iter().chain(&patch.normal) {
            add(v.to_bits());
        }
        add(u32::from(patch.score));
        add(patch.reason.map_or(99, |reason| reason as u32));
    }
    add(map.target().map_or(0, |target| target.patch.index()));
    hash
}

/// A longer scan with every kind of event in it.
fn long_scan() -> CoverageMap {
    let mut scene = turned_scene(&room());
    scene.extend(turned_scene(&block([1.6, 0.0, 1.0], [2.4, 0.7, 1.5])));
    let mut map = coarse();
    for step in 0..60_u8 {
        let share = f32::from(step) / 20.0;
        let from = turned([0.8 + 0.9 * share, 1.3 + 0.2 * share, 2.6 - 0.5 * share]);
        let at = turned([1.0 + 0.8 * share, 0.8, 0.8]);
        let mut shot = shoot(&scene, from, at, noisy(step.into()));
        shot.sharpness = f32::from(step % 10) / 10.0;
        see(&mut map, &shot);
    }
    map
}

#[test]
fn every_platform_gives_the_same_map() {
    let map = long_scan();
    check_consistency(&map);
    assert_eq!(map, long_scan());
    // Measured once. A different value on another computer means that the
    // result depends on the platform. After a change to the rules, the new
    // value from the failure message belongs here.
    assert_eq!(fingerprint(&map), 8_752_139_771_494_911_982);
}

/// Camera positions inside the room, and something to look at.
fn any_camera() -> impl Strategy<Value = (V3, V3, u64, f32)> {
    let inside = (0.5_f32..3.5, 0.6_f32..2.0, 0.5_f32..2.5).prop_map(|(x, y, z)| [x, y, z]);
    let at = (0.0_f32..4.0, 0.0_f32..2.5, 0.0_f32..3.0).prop_map(|(x, y, z)| [x, y, z]);
    (inside, at, any::<u64>(), 0.0_f32..1.0)
}

fn small_shot(scene: &[Rect], camera: (V3, V3, u64, f32), noise: f32) -> Shot {
    let (from, at, seed, sharpness) = camera;
    // Looking straight up or down leaves the camera's turn undefined.
    let at = scene::add(at, [0.013, 0.0, 0.017], 1.0);
    let noise = Noise {
        pixel: noise,
        frame: noise,
        seed,
    };
    let mut shot = shoot_sized(scene, from, at, noise, 48, 27);
    shot.sharpness = sharpness;
    shot
}

fn small_map(max_patches: u32) -> CoverageMap {
    CoverageMap::new(Settings {
        patch_size_m: 0.15,
        max_patches,
        confirm_updates: 2,
        vanish_updates: 3,
        forget_updates: 4,
        ..Settings::default()
    })
    .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Any walk through a room, with noise up to nonsense: scores never fall,
    /// limits hold, and the same input gives the same map.
    #[test]
    fn scores_never_fall_and_limits_hold(
        cameras in prop::collection::vec(any_camera(), 1..12),
        noise in prop_oneof![Just(0.0_f32), Just(0.02), Just(0.2)],
        max_patches in prop_oneof![Just(40_u32), Just(5_000)],
    ) {
        let mut scene = room();
        scene.extend(block([1.7, 0.0, 1.2], [2.3, 0.6, 1.8]));
        let mut map = small_map(max_patches);
        let mut again = small_map(max_patches);
        let (reserved, table) = (map.memory_bytes(), map.cells.capacity());
        let mut best: BTreeMap<PatchId, u8> = BTreeMap::new();
        for camera in cameras {
            let shot = small_shot(&scene, camera, noise);
            for _ in 0..3 {
                see(&mut map, &shot);
                see(&mut again, &shot);
                check_consistency(&map);
                for patch in map.patches() {
                    let best = best.entry(patch.id).or_insert(0);
                    prop_assert!(patch.score >= *best, "{patch:?} had {best}");
                    *best = patch.score;
                    prop_assert!(patch.center.iter().all(|v| v.is_finite()));
                    prop_assert!((length(patch.normal) - 1.0).abs() < 1e-3);
                    prop_assert_eq!(patch.reason.is_none(), patch.level == Level::Good);
                }
                let shown = u32::try_from(map.patches().count()).unwrap();
                prop_assert!(shown <= max_patches);
                prop_assert!(map.changed().len() <= max_patches as usize);
                prop_assert_eq!(map.memory_bytes(), reserved);
                prop_assert!(map.cells.capacity() <= table);
            }
        }
        prop_assert_eq!(&map, &again);
    }

    /// Pictures that no camera could take do not break the bookkeeping.
    #[test]
    fn nonsense_depth_is_survived(
        depths in prop::collection::vec(
            prop::collection::vec(prop_oneof![Just(0.0_f32), 0.2_f32..4.5], 16 * 9),
            1..8
        ),
        turn in (-1.0_f32..1.0, -1.0_f32..1.0, -1.0_f32..1.0, 0.1_f32..1.0),
    ) {
        let (x, y, z, w) = turn;
        let k = 1.0 / (x * x + y * y + z * z + w * w).sqrt();
        let mut map = small_map(5_000);
        for depth in &depths {
            let view = CameraView {
                tracking: Tracking::Good,
                pose: CameraPose {
                    position: [0.0; 3],
                    orientation: [x * k, y * k, z * k, w * k],
                },
                lens: Lens { fx: 12.0, fy: 12.0, cx: 7.5, cy: 4.0 },
                depth: DepthImage {
                    width: 16,
                    height: 9,
                    metres: depth,
                    confidence: None,
                },
                sharpness: 1.0,
                brightness: 1.0,
            };
            for _ in 0..4 {
                map.update(&view).unwrap();
                check_consistency(&map);
            }
        }
    }

    /// One wrong number anywhere leaves the whole map as it was.
    #[test]
    fn one_wrong_number_changes_nothing(
        camera in any_camera(),
        field in 0_usize..14,
        wrong in prop_oneof![
            Just(f32::NAN), Just(f32::INFINITY), Just(f32::NEG_INFINITY), Just(-5e3_f32)
        ],
        pixel in 0_usize..48 * 27,
    ) {
        let scene = room();
        let mut map = small_map(5_000);
        let mut shot = small_shot(&scene, camera, 0.0);
        see(&mut map, &shot);
        let before = map.clone();
        shot.depth[pixel] = if field == 0 { wrong } else { shot.depth[pixel] };
        let mut view = shot.view();
        match field {
            0 => {}
            1..=3 => view.pose.position[field - 1] = wrong,
            4..=7 => view.pose.orientation[field - 4] = wrong,
            8 => view.lens.fx = wrong,
            9 => view.lens.fy = wrong,
            10 => view.lens.cx = wrong,
            11 => view.lens.cy = wrong,
            12 => view.sharpness = wrong,
            _ => view.brightness = wrong,
        }
        prop_assert!(map.update(&view).is_err());
        prop_assert_eq!(map, before);
    }
}
