//! The coverage map: every patch, and what one update does to them.
//!
//! An update works in four steps:
//!
//! 1. **Observe.** Every known place inside the picture is compared with the
//!    depth measured there. Depth at the same distance means it was seen,
//!    closer depth means something is in front of it, and farther depth means
//!    the camera looked through it.
//! 2. **Discover.** Depth that belongs to no known place starts a new patch,
//!    shown once a few updates agree.
//! 3. **Extend.** The four neighbors of each newly shown patch are checked.
//!    A neighbor without a surface becomes an unseen place, until step 1
//!    finds a surface there or sees through it.
//! 4. **Aim.** Progress is counted and the next target chosen.
//!
//! Every place lies in a column of cells along the main axis of its surface,
//! and only its position along that column is adjusted. So surfaces never
//! drift sideways, and one column cannot fill up with copies of one surface.

use crate::cells::{Cell, CellMap, cell_of, key, middle};
use crate::frame::{Flat, Frame, Sample};
use crate::guide::Guide;
use crate::input::{CameraView, InputError, Tracking};
use crate::numeric::{Axis, Heading, V3, add_scaled, dot, length, scale, sub, unit};
use crate::score::{Evidence, Level, Picture, Reason};
use crate::settings::{Rules, Settings, SettingsError};
use crate::summary::{Progress, Tally, TopDown, level, shortfall};

/// A patch is redrawn when it moved by this share of its size.
const REDRAW_MOVE: f32 = 0.25;
/// A patch is redrawn when it turned by more than about 15 degrees.
const REDRAW_TURN_COS: f32 = 0.966;
/// A position is settled after as much evidence as this many views from 1 m.
const FIRM: f32 = 30.0;
/// The unseen side of an object counts as looked through only when it was
/// looked at within 60 degrees of straight on. From flatter angles the
/// camera could be looking just past it.
const SIDE_FACING_COS: f32 = 0.5;
/// From this share of its normal, a surface is also looked up along an axis.
/// The largest of three shares is never below 0.57.
const SLANTED: f32 = 0.4;
/// This many patches in the 27 cells around an unseen place leave no room for
/// more than a pinhole. The straight edge of a surface has three.
const SURROUNDED: u32 = 6;
/// Unseen places this many patches behind a surface, measured straight through
/// it, are not worth looking for.
const HIDDEN: f32 = 3.0;
/// Closer together than this many patches, two places on a surface are one.
const SAME_SPOT: f32 = 0.75;
/// Slots for remembering which cells an update has dealt with.
const MEMO: usize = 1 << 13;
const NOWHERE: u32 = u32::MAX;

/// Names a place for the whole scan. It is never given to another place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PatchId(pub(crate) u32);

impl PatchId {
    /// The number behind the name, below [`Settings::max_patches`].
    pub fn index(self) -> u32 {
        self.0
    }
}

/// One small piece of surface, or an unseen place next to one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Patch {
    /// Its name.
    pub id: PatchId,
    /// Its middle, in metres.
    pub center: [f32; 3],
    /// Unit vector out of the surface. For an unseen place it is a guess.
    pub normal: [f32; 3],
    /// How well it has been captured.
    pub level: Level,
    /// The number behind the level, 0 to 100. It never falls, except when
    /// [`CoverageMap::retune`] changes what it means.
    pub score: u8,
    /// What keeps it from being good. Nothing for a good patch.
    pub reason: Option<Reason>,
}

impl Patch {
    /// False for an unseen place: something should be here, because the
    /// surface next to it does not end in open space.
    pub fn seen(&self) -> bool {
        self.reason != Some(Reason::NotSeen)
    }
}

/// The next most useful place to look.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    /// A patch that needs more views, in the area that needs them most.
    pub patch: PatchId,
    /// Its middle, in metres.
    pub look_at: [f32; 3],
    /// Unit vector out of its surface: the side to look from.
    pub from: [f32; 3],
    /// What it needs.
    pub reason: Reason,
}

/// What an update did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateReport {
    /// False when tracking was lost and the update was ignored.
    pub applied: bool,
    /// The number of patches in [`CoverageMap::changed`].
    pub changed: u32,
    /// New places that did not fit because the map is full. They stay out of
    /// the map, so its progress no longer covers the whole scan.
    pub not_stored: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// A free slot.
    Empty,
    /// Maybe a surface, not seen often enough yet.
    Candidate,
    /// Unseen, next to a surface in the same plane.
    Gap,
    /// Unseen, around the corner of an edge.
    Fold,
    /// The surface ends here. Remembered so it is not checked again.
    Settled,
    /// A surface.
    Patch,
    /// A surface that is no longer there. Keeps its score.
    Hidden,
    /// Was the same surface as another patch.
    Merged,
}

impl Kind {
    fn shown(self) -> bool {
        matches!(self, Self::Patch | Self::Gap | Self::Fold)
    }

    fn unseen(self) -> bool {
        matches!(self, Self::Gap | Self::Fold)
    }

    /// Whether looking at it can change it.
    fn watched(self) -> bool {
        matches!(
            self,
            Self::Candidate | Self::Gap | Self::Fold | Self::Patch | Self::Hidden
        )
    }
}

/// What the overlay sees of a place, plus what every update reads. Small, so
/// that going through all of them is quick.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    center: V3,
    /// The normal times 127.
    normal: [i8; 3],
    score: u8,
    area: u16,
    kind: Kind,
    reason: Option<Reason>,
}

impl Place {
    fn normal(&self) -> V3 {
        unit(self.normal.map(f32::from))
    }

    fn agrees(&self, normal: V3, rules: &Rules) -> bool {
        dot(self.normal(), normal) >= rules.same_surface_cos
    }
}

#[allow(clippy::cast_possible_truncation)] // Unit vectors fit; `as` saturates.
fn small(normal: V3) -> [i8; 3] {
    normal.map(|v| (v * 127.0) as i8)
}

/// What is known about a place beyond [`Place`].
#[derive(Debug, Clone, Copy, PartialEq)]
struct Record {
    evidence: Evidence,
    /// The column of cells the place lies in.
    axis: Axis,
    /// Best estimate of the position along that column.
    height: f32,
    normal: V3,
    /// Evidence behind the two estimates, 1 per view from 1 m.
    weight: f32,
    /// How far off the position may be, in metres.
    slack: f32,
    /// For a place next to a patch: the direction away from that patch.
    heading: Option<Heading>,
    /// Updates that saw a surface here, until it is confirmed.
    hits: u8,
    /// Updates in a row that looked through it.
    misses: u8,
    /// Whether anyone may know its name.
    named: bool,
    seen_at: u32,
    changed_at: u32,
    cell: u64,
    /// The next place in the same cell.
    next: u32,
}

/// Where a place would be stored.
#[derive(Debug, Clone, Copy)]
struct Site {
    center: V3,
    normal: V3,
    axis: Axis,
    slack: f32,
}

/// How the camera saw something.
#[derive(Debug, Clone, Copy)]
struct Look {
    picture: Picture,
    /// Unit vector to the camera.
    back: V3,
    distance: f32,
    /// Cosine of the angle from straight on.
    facing: f32,
}

/// A known place inside the picture.
#[derive(Debug, Clone, Copy, PartialEq)]
struct InView {
    index: u32,
    sample: Sample,
    depth: f32,
}

/// Measures how well each surface has been captured.
///
/// See the [crate documentation](crate) for what it can and cannot know.
#[derive(Debug, Clone, PartialEq)]
pub struct CoverageMap {
    rules: Rules,
    frame: Frame,
    /// Number of the current update. Starts at 1.
    now: u32,
    places: Vec<Place>,
    records: Vec<Record>,
    /// The first place in each cell that has one.
    cells: CellMap<u32>,
    free: Vec<u32>,
    /// Freed in this update. Reused from the next one on, so that no list
    /// still names the previous owner.
    freed: Vec<u32>,
    candidates: Vec<u32>,
    in_view: Vec<InView>,
    /// Patches confirmed in this update.
    fresh: Vec<u32>,
    /// Places found to be open space in this update.
    ended: Vec<u32>,
    memo: Vec<u64>,
    changed: Vec<PatchId>,
    not_stored: u32,
    guide: Guide,
    target: Option<u32>,
    progress: Progress,
}

impl CoverageMap {
    /// An empty map. Reserves all the memory it will need for patches.
    pub fn new(settings: Settings) -> Result<Self, SettingsError> {
        let rules = Rules::new(settings)?;
        let most = rules.settings.max_patches as usize;
        let cells = CellMap::with_capacity_and_hasher(table_room(&rules), Default::default());
        Ok(Self {
            frame: Frame::new(&rules),
            now: 0,
            places: Vec::with_capacity(most),
            records: Vec::with_capacity(most),
            cells,
            free: Vec::with_capacity(most),
            freed: Vec::with_capacity(most),
            candidates: Vec::with_capacity(most),
            in_view: Vec::with_capacity(most),
            fresh: Vec::with_capacity(most),
            ended: Vec::with_capacity(most),
            memo: vec![u64::MAX; MEMO],
            changed: Vec::with_capacity(most),
            not_stored: 0,
            guide: Guide::default(),
            target: None,
            progress: Progress::default(),
            rules,
        })
    }

    /// The settings in use.
    pub fn settings(&self) -> &Settings {
        &self.rules.settings
    }

    /// Changes the settings during a scan and applies them at once.
    ///
    /// Scores, levels and targets follow the new settings, so this is the
    /// only way a score can fall. The quality of views that were already
    /// taken is not measured again: new limits for sharpness, light, distance
    /// and angle apply from the next update on.
    pub fn retune(&mut self, settings: Settings) -> Result<(), SettingsError> {
        self.rules = self.rules.retuned(settings)?;
        self.now = self.now.wrapping_add(1);
        self.changed.clear();
        for index in 0..self.places.len() {
            self.show(index);
        }
        self.aim();
        Ok(())
    }

    /// Takes in one view from the camera.
    ///
    /// When it is refused or tracking is lost, the map stays as it was.
    pub fn update(&mut self, view: &CameraView<'_>) -> Result<UpdateReport, InputError> {
        if view.tracking == Tracking::Lost {
            self.changed.clear();
            return Ok(UpdateReport {
                applied: false,
                changed: 0,
                not_stored: 0,
            });
        }
        let camera = view.check()?;
        let picture = Picture::new(view.sharpness, view.brightness, &self.rules);
        self.now = self.now.wrapping_add(1);
        self.changed.clear();
        self.not_stored = 0;
        self.frame.load(view, camera, &self.rules);
        self.observe(picture);
        self.discover(picture);
        self.forget();
        self.extend();
        self.free.append(&mut self.freed);
        self.aim();
        Ok(UpdateReport {
            applied: true,
            changed: u32::try_from(self.changed.len()).unwrap_or(u32::MAX),
            not_stored: self.not_stored,
        })
    }

    /// The patches that the last call of [`update`](Self::update) or
    /// [`retune`](Self::retune) changed, each once. Draw those that
    /// [`patch`](Self::patch) still finds and remove the others. Everything
    /// else is unchanged.
    pub fn changed(&self) -> &[PatchId] {
        &self.changed
    }

    /// One patch, if it is still there.
    pub fn patch(&self, id: PatchId) -> Option<Patch> {
        let place = self.places.get(id.0 as usize)?;
        self.describe(id.0, place)
    }

    /// Every seen patch and unseen place, in the order they were found.
    pub fn patches(&self) -> impl Iterator<Item = Patch> + Clone {
        (0..)
            .zip(&self.places)
            .filter_map(|(index, place)| self.describe(index, place))
    }

    /// How far the scan is.
    pub fn progress(&self) -> Progress {
        self.progress
    }

    /// The next most useful place to look, or nothing when little is missing
    /// among the surfaces found so far.
    pub fn target(&self) -> Option<Target> {
        let patch = self.patch(PatchId(self.target?))?;
        Some(Target {
            patch: patch.id,
            look_at: patch.center,
            from: patch.normal,
            reason: patch.reason?,
        })
    }

    /// The scan seen from above. Goes through all patches, so ask for it
    /// about once a second, not on every frame.
    pub fn top_down(&self) -> TopDown {
        TopDown::of(self.patches(), self.rules.settings.up)
    }

    /// True when there is no room for new surfaces. Known ones still improve.
    pub fn is_full(&self) -> bool {
        self.free.is_empty() && self.places.len() >= self.rules.settings.max_patches as usize
    }

    /// Reserved memory in bytes, without the areas for targets, which stay
    /// below 1 MB.
    pub fn memory_bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        // The table keeps one byte per slot and an eighth of the slots free.
        let slots = (table_room(&self.rules) / 7 * 8).next_power_of_two();
        self.frame.memory_bytes()
            + of(&self.places)
            + of(&self.records)
            + slots * (size_of::<(u64, u32)>() + 1)
            + of(&self.free)
            + of(&self.freed)
            + of(&self.candidates)
            + of(&self.in_view)
            + of(&self.fresh)
            + of(&self.ended)
            + of(&self.memo)
            + of(&self.changed)
    }

    fn describe(&self, index: u32, place: &Place) -> Option<Patch> {
        let s = &self.rules.settings;
        place.kind.shown().then(|| Patch {
            id: PatchId(index),
            center: place.center,
            normal: place.normal(),
            level: level(place.score, s.partly_from, s.good_from),
            score: place.score,
            reason: place.reason,
        })
    }
}

/// Room in the table of cells: twice the entries, so that removing and adding
/// never makes it grow. It cleans itself up in place instead.
fn table_room(rules: &Rules) -> usize {
    2 * rules.settings.max_patches as usize
}

/// Step 1: compare known places with the picture.
impl CoverageMap {
    fn observe(&mut self, picture: Picture) {
        self.in_view.clear();
        let (frame, rules) = (&self.frame, &self.rules);
        self.in_view.extend(
            (0..)
                .zip(&self.places)
                .filter(|(_, place)| place.kind.watched())
                .filter_map(|(index, place)| {
                    let (sample, depth) = frame.project(place.center, rules)?;
                    Some(InView {
                        index,
                        sample,
                        depth,
                    })
                }),
        );
        let list = core::mem::take(&mut self.in_view);
        for view in &list {
            self.observe_one(*view, picture);
        }
        self.in_view = list;
    }

    fn observe_one(&mut self, view: InView, picture: Picture) -> Option<()> {
        let index = view.index as usize;
        let place = *self.places.get(index)?;
        let record = self.records.get(index)?;
        let measured = self.frame.measured(view.sample);
        let normal = place.normal();
        let look = self.look(place.center, normal, picture);
        // It can have been merged since this update began.
        if !place.kind.watched() || measured <= 0.0 || look.facing <= self.rules.side_cos {
            return None;
        }
        // Where the measured ray meets the plane of the place. The facing
        // check keeps the lower product well below zero.
        let away = sub(place.center, self.frame.position());
        let along = dot(normal, self.frame.ray(view.sample)).min(-0.1);
        let expected = dot(normal, away) / along;
        let tolerance = self.rules.tolerance(view.depth).max(record.slack);
        let behind = measured - expected;
        if behind > tolerance {
            let clearly = self.frame.nearest_around(view.sample) > expected + 2.0 * tolerance;
            self.looked_through(index, place.kind, look, clearly)
        } else if behind >= -tolerance {
            self.touched(index, view, look)
        } else if behind * along <= tolerance + HIDDEN * self.rules.settings.patch_size_m {
            // Something stands so close in front of it that nothing of any
            // size can be missing here.
            self.hidden_behind(index, place.kind)
        } else {
            None
        }
    }

    fn hidden_behind(&mut self, index: usize, kind: Kind) -> Option<()> {
        matches!(kind, Kind::Candidate | Kind::Gap | Kind::Fold).then_some(())?;
        self.count_open(index, false)
    }

    fn look(&self, point: V3, normal: V3, picture: Picture) -> Look {
        let away = sub(point, self.frame.position());
        let distance = length(away);
        let back = scale(away, -1.0 / distance);
        Look {
            picture,
            back,
            distance,
            facing: dot(normal, back),
        }
    }

    /// There is a surface at the distance of this place.
    fn touched(&mut self, index: usize, view: InView, look: Look) -> Option<()> {
        let place = *self.places.get(index)?;
        let record = self.records.get_mut(index)?;
        let seen = place.kind == Kind::Patch;
        if seen && place.score == 100 && record.weight >= FIRM {
            // Nothing left to learn, which is the usual case late in a scan.
            record.misses = 0;
            record.seen_at = self.now;
            return Some(());
        }
        let flat = self.frame.flat(view.sample, &self.rules);
        let same = flat.filter(|flat| place.agrees(flat.normal, &self.rules));
        if !seen && same.is_none() {
            // Another surface crosses here, so this one ends.
            flat?;
            return self.count_open(index, false);
        }
        self.credit(index, look);
        self.refine(index, same?, view.depth)
    }

    /// Counts a view of a surface at a place.
    fn credit(&mut self, index: usize, look: Look) -> Option<()> {
        let quality = look
            .picture
            .quality(look.distance, look.facing, &self.rules);
        let kind = self.places.get(index)?.kind;
        let record = self.records.get_mut(index)?;
        record.seen_at = self.now;
        record.misses = 0;
        record.evidence.add(look.back, quality, &self.rules);
        if kind != Kind::Patch {
            record.hits = record.hits.saturating_add(1);
            if record.hits >= self.rules.settings.confirm_updates {
                self.become_kind(index, Kind::Patch);
                self.fresh.extend(u32::try_from(index));
                return self.join_twin(index);
            }
        }
        self.show(index)
    }

    /// Improves the position and direction of a place.
    fn refine(&mut self, index: usize, flat: Flat, depth: f32) -> Option<()> {
        let place = self.places.get_mut(index)?;
        let record = self.records.get_mut(index)?;
        let axis = record.axis;
        let along = axis.of(flat.normal);
        // Not if it was just merged into another place, nor if the surface is
        // almost parallel to the column and does not cross it cleanly.
        if !place.kind.watched() || along.abs() < 0.3 {
            return None;
        }
        let height =
            axis.of(place.center) + dot(flat.normal, sub(flat.point, place.center)) / along;
        let tolerance = self.rules.tolerance(depth);
        let better = self.rules.tolerance(1.0) / tolerance;
        let weight = better * better;
        let share = weight / (record.weight + weight);
        record.height += (height - record.height) * share;
        record.normal = unit(add_scaled(
            scale(record.normal, 1.0 - share),
            flat.normal,
            share,
        ));
        record.weight = (record.weight + weight).min(FIRM);
        // A first look from far away can be off by more than a later look
        // from nearby allows. Until both agree, keep accepting the difference.
        let off = (height - record.height).abs();
        record.slack = record.slack.min(tolerance + off);

        let moved = (record.height - axis.of(place.center)).abs();
        let turned = dot(record.normal, place.normal());
        if moved > REDRAW_MOVE * self.rules.settings.patch_size_m || turned < REDRAW_TURN_COS {
            place.center = axis.with(place.center, record.height);
            place.normal = small(record.normal);
            if place.kind.shown() {
                self.mark_changed(index);
            }
            self.move_cell(index);
        }
        Some(())
    }

    /// The camera saw something farther away in this direction. `clearly`
    /// also covers the measurements next to it.
    fn looked_through(
        &mut self,
        index: usize,
        kind: Kind,
        look: Look,
        clearly: bool,
    ) -> Option<()> {
        let record = self.records.get_mut(index)?;
        match kind {
            Kind::Candidate | Kind::Gap => self.count_open(index, true),
            Kind::Fold if look.facing >= SIDE_FACING_COS => self.count_open(index, false),
            Kind::Patch if clearly => {
                record.misses = record.misses.saturating_add(1);
                if record.misses >= self.rules.settings.vanish_updates {
                    record.misses = 0;
                    record.hits = 0;
                    self.become_kind(index, Kind::Hidden);
                }
                Some(())
            }
            Kind::Hidden => {
                record.hits = 0;
                Some(())
            }
            _ => None,
        }
    }

    /// Counts a view that found no surface at an unconfirmed place. `edge`
    /// tells whether the surface next to it may turn a corner here.
    fn count_open(&mut self, index: usize, edge: bool) -> Option<()> {
        let record = self.records.get_mut(index)?;
        record.misses = record.misses.saturating_add(1);
        if record.misses < self.rules.settings.open_updates {
            return None;
        }
        if record.heading.is_none() {
            return self.discard(index);
        }
        if edge {
            self.ended.extend(u32::try_from(index));
        }
        self.become_kind(index, Kind::Settled)
    }
}

/// Step 2: find new surfaces.
impl CoverageMap {
    fn discover(&mut self, picture: Picture) {
        self.memo.fill(u64::MAX);
        for sample in self.frame.samples() {
            self.discover_one(sample, picture);
        }
    }

    fn discover_one(&mut self, sample: Sample, picture: Picture) -> Option<()> {
        let depth = self.frame.measured(sample);
        if depth <= 0.0 || depth > self.rules.settings.max_depth_m {
            return None;
        }
        let point = add_scaled(self.frame.position(), self.frame.ray(sample), depth);
        let key = key(cell_of(point, self.rules.cells_per_m));
        // Many measurements share a cell. One of them is enough.
        let slot = usize::try_from(key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 51).ok()?;
        if self.memo.get(slot) == Some(&key) {
            return None;
        }
        if !self.any_seen_now(key) {
            let flat = self.frame.flat(sample, &self.rules)?;
            self.place_flat(flat, depth, picture);
        }
        *self.memo.get_mut(slot)? = key;
        Some(())
    }

    fn any_seen_now(&self, cell: u64) -> bool {
        self.in_cell(cell)
            .filter_map(|index| self.records.get(index as usize))
            .any(|record| record.seen_at == self.now)
    }

    /// Finds or starts the place that a flat piece of surface belongs to.
    fn place_flat(&mut self, flat: Flat, depth: f32, picture: Picture) -> Option<()> {
        let look = self.look(flat.point, flat.normal, picture);
        if look.facing <= self.rules.side_cos {
            return None;
        }
        let slack = self.rules.tolerance(depth);
        let site = self.site(flat.point, flat.normal, slack);
        let index = match self.find(site, every_kind, f32::max) {
            None => self.insert(site, Kind::Candidate, None)?,
            // The surface was thought to end here, but it does not.
            Some(known) if self.kind(known) == Kind::Settled => {
                let record = self.records.get_mut(known as usize)?;
                record.heading = None;
                record.hits = 0;
                record.weight = 0.0;
                record.slack = slack;
                self.become_kind(known as usize, Kind::Candidate);
                known
            }
            Some(_) => return None,
        };
        self.candidates.push(index);
        // Always measure views from the same point of a patch. From close by,
        // its corners would count as different angles.
        let center = self.places.get(index as usize)?.center;
        let look = self.look(center, flat.normal, picture);
        self.credit(index as usize, look);
        self.refine(index as usize, flat, depth)
    }

    /// The place in the grid for a piece of surface through `point`.
    fn site(&self, point: V3, normal: V3, slack: f32) -> Site {
        let axis = Axis::dominant(normal);
        let size = self.rules.settings.patch_size_m;
        let cell = cell_of(point, self.rules.cells_per_m);
        let column = axis.with(cell.map(|c| middle(c, size)), axis.of(point));
        // Follow the surface from the point to the middle of the column.
        let height = axis.of(point) - dot(normal, sub(column, point)) / axis.of(normal);
        Site {
            center: axis.with(column, height),
            normal,
            axis,
            slack,
        }
    }

    /// A known place that this one would only repeat: in the same column,
    /// facing the same way, and no farther off than `allowed` makes of what
    /// is allowed for each of the two.
    fn find(
        &self,
        site: Site,
        wanted: impl Fn(u32, Kind) -> bool,
        allowed: impl Fn(f32, f32) -> f32,
    ) -> Option<u32> {
        let cell = cell_of(site.center, self.rules.cells_per_m);
        let main = Axis::dominant(site.normal);
        let near = SAME_SPOT * self.rules.settings.patch_size_m;
        let matches = |axis: Axis, index: u32| {
            let place = self.places.get(index as usize)?;
            let record = self.records.get(index as usize)?;
            let to = sub(site.center, place.center);
            let off = dot(place.normal(), to).abs();
            let beside = (dot(to, to) - off * off).max(0.0).sqrt();
            Some(
                wanted(index, place.kind)
                    && place.agrees(site.normal, &self.rules)
                    && off <= allowed(site.slack, record.slack)
                    && (axis == main || beside <= near),
            )
        };
        // A slanted surface can have been stored along another axis.
        Axis::ALL
            .into_iter()
            .filter(|axis| axis.of(site.normal).abs() >= SLANTED)
            .flat_map(|axis| {
                let nearest_first = (0..=self.rules.reach).flat_map(|by| [by, -by]);
                nearest_first.map(move |by| (axis, key(axis.step(cell, by))))
            })
            .flat_map(|(axis, key)| self.in_cell(key).map(move |index| (axis, index)))
            .find(|(axis, index)| matches(*axis, *index) == Some(true))
            .map(|(_, index)| index)
    }

    /// Forgets candidates that were not seen again.
    fn forget(&mut self) {
        let mut list = core::mem::take(&mut self.candidates);
        list.retain(|index| self.keep_candidate(*index as usize) == Some(true));
        self.candidates = list;
    }

    fn keep_candidate(&mut self, index: usize) -> Option<bool> {
        let kind = self.places.get(index)?.kind;
        let record = self.records.get(index)?;
        let age = self.now.wrapping_sub(record.seen_at);
        if kind != Kind::Candidate || age <= self.rules.settings.forget_updates {
            return Some(kind == Kind::Candidate);
        }
        if record.heading.is_some() {
            // It is next to a known surface, so something is still unseen.
            self.become_kind(index, Kind::Gap);
        } else {
            self.discard(index);
        }
        Some(false)
    }
}

/// The edge of what has been seen, at one unseen place.
#[derive(Debug, Clone, Copy)]
struct Edge {
    at: V3,
    /// Away from the patch that led here.
    heading: Heading,
    /// The axis along the edge. None for the unseen side of an object.
    along: Option<Axis>,
}

impl Edge {
    fn new(at: V3, axis: Axis, heading: Heading) -> Self {
        let (b, c) = axis.others();
        let along = [(b, c), (c, b)]
            .into_iter()
            .find(|(ahead, _)| *ahead == heading.axis)
            .map(|(_, along)| along);
        Self { at, heading, along }
    }

    /// Whether a patch near the unseen place shows that nothing is missing.
    fn closed_by(&self, place: &Place, size: f32) -> bool {
        let to = sub(place.center, self.at);
        let ahead = self.heading.along(to) / size;
        let turn = self.heading.along(place.normal());
        match self.along {
            // The surface goes on here, or it meets another one.
            Some(axis) => axis.of(to).abs() <= 0.6 * size && (ahead >= -0.5 || turn <= -0.5),
            // The side itself was seen, or something stands against it.
            None => ahead >= 0.3 || turn.abs() >= 0.5,
        }
    }
}

/// Step 3: find what is missing next to what was seen.
impl CoverageMap {
    fn extend(&mut self) {
        // A patch that was merged in the same update may still be in this
        // list. Its surface is there all the same.
        let mut fresh = core::mem::take(&mut self.fresh);
        for index in &fresh {
            self.close_edges(*index);
            self.follow(*index);
        }
        fresh.clear();
        self.fresh = fresh;
        let mut ended = core::mem::take(&mut self.ended);
        for index in &ended {
            self.turn_corner(*index);
        }
        ended.clear();
        self.ended = ended;
    }

    /// Settles the unseen places that a new patch explains.
    fn close_edges(&mut self, index: u32) -> Option<()> {
        let center = self.places.get(index as usize)?.center;
        for cell in around(cell_of(center, self.rules.cells_per_m)) {
            // Settling keeps a place in its cell, so the chain stays intact.
            let mut next = self.cells.get(&cell).copied().unwrap_or(NOWHERE);
            while let Some(record) = self.records.get(next as usize) {
                let other = next;
                next = record.next;
                if self.kind(other).unseen() && self.closed(self.edge(other)?) {
                    self.become_kind(other as usize, Kind::Settled);
                }
            }
        }
        Some(())
    }

    fn edge(&self, index: u32) -> Option<Edge> {
        let place = self.places.get(index as usize)?;
        let record = self.records.get(index as usize)?;
        Some(Edge::new(place.center, record.axis, record.heading?))
    }

    /// Looks at the four neighbors of a new patch.
    fn follow(&mut self, index: u32) -> Option<()> {
        let place = *self.places.get(index as usize)?;
        let Record { axis, slack, .. } = *self.records.get(index as usize)?;
        let size = self.rules.settings.patch_size_m;
        let (b, c) = axis.others();
        for (side, sign) in [(b, 1.0), (b, -1.0), (c, 1.0), (c, -1.0)] {
            let heading = Heading { axis: side, sign };
            let center = add_scaled(place.center, stride(place.normal(), axis, heading), size);
            let site = Site {
                center,
                normal: place.normal(),
                axis,
                slack,
            };
            match self.find(site, every_kind, f32::max) {
                None => {
                    if !self.closed(Edge::new(center, axis, heading)) {
                        self.insert(site, Kind::Gap, Some(heading));
                    }
                }
                // Remember that it matters if this one is never confirmed.
                Some(known) if self.kind(known) == Kind::Candidate => {
                    self.records.get_mut(known as usize)?.heading = Some(heading);
                }
                Some(_) => {}
            }
        }
        Some(())
    }

    /// A surface ended in open space. Objects have sides, so if the one that
    /// turns away here was not seen either, it is missing.
    fn turn_corner(&mut self, index: u32) -> Option<()> {
        let place = *self.places.get(index as usize)?;
        let Record {
            axis,
            slack,
            heading,
            ..
        } = *self.records.get(index as usize)?;
        let size = self.rules.settings.patch_size_m;
        let outward = unit(stride(place.normal(), axis, heading?));
        // Halfway back to the last patch and one patch below the surface, so
        // that the edge of a thin board is seen to be open.
        let back = add_scaled(place.center, outward, -0.5 * size);
        let side = add_scaled(back, place.normal(), -size);
        let site = self.site(side, outward, slack);
        let heading = Heading {
            axis: site.axis,
            sign: site.axis.of(outward).signum(),
        };
        if self.find(site, every_kind, f32::max).is_none()
            && !self.closed(Edge::new(site.center, site.axis, heading))
        {
            self.insert(site, Kind::Fold, Some(heading));
        }
        Some(())
    }

    /// Whether known patches show that nothing is missing at this edge.
    fn closed(&self, edge: Edge) -> bool {
        let size = self.rules.settings.patch_size_m;
        let mut patches = 0;
        around(cell_of(edge.at, self.rules.cells_per_m))
            .flat_map(|cell| self.in_cell(cell))
            .filter_map(|index| self.places.get(index as usize))
            .filter(|place| place.kind == Kind::Patch)
            .any(|place| {
                patches += 1;
                (edge.along.is_some() && patches >= SURROUNDED) || edge.closed_by(place, size)
            })
    }
}

/// One patch further along a surface: exactly one unit along `heading`, and
/// along `axis` as much as the surface rises. Surfaces steeper than that
/// belong to another axis, so the rise is limited.
fn stride(normal: V3, axis: Axis, heading: Heading) -> V3 {
    let up = axis.of(normal);
    let rise = -heading.along(normal) / up.abs().max(0.3).copysign(up);
    let ahead = heading.axis.with([0.0; 3], heading.sign);
    axis.with(ahead, rise.clamp(-1.5, 1.5))
}

/// Accepts every known place.
fn every_kind(_: u32, _: Kind) -> bool {
    true
}

/// The 27 cells around and including one.
fn around(cell: Cell) -> impl Iterator<Item = u64> {
    let [x, y, z] = cell;
    (-1..=1).flat_map(move |i| {
        (-1..=1).flat_map(move |j| (-1..=1).map(move |k| key([x + i, y + j, z + k])))
    })
}

/// Step 4: count, and choose where to look next.
impl CoverageMap {
    fn aim(&mut self) {
        let s = &self.rules.settings;
        let mut tally = Tally::default();
        self.guide.clear_needs();
        for place in self.places.iter().filter(|place| place.kind.shown()) {
            let level = level(place.score, s.partly_from, s.good_from);
            tally.add(level, place.score, !place.kind.unseen());
            self.guide.add_need(place.area, self.need(place));
        }
        self.progress = tally.progress();
        let area = self.guide.choose(self.frame.position(), &self.rules);
        self.target = area.and_then(|area| self.pick(area));
    }

    /// Missing work at one place, in whole patches.
    fn need(&self, place: &Place) -> f32 {
        let s = &self.rules.settings;
        if place.kind.unseen() {
            s.unseen_weight
        } else {
            shortfall(place.score, s.good_from)
        }
    }

    /// The patch to point at within an area. It stays the same while it needs
    /// more views, and then moves on to the nearest one that does.
    fn pick(&self, area: u16) -> Option<u32> {
        let good = self.rules.settings.good_from;
        let weak = |place: &Place| place.kind.shown() && place.area == area && place.score < good;
        let held = self
            .target
            .and_then(|index| Some((index, self.places.get(index as usize)?)));
        if let Some((index, place)) = held
            && weak(place)
        {
            return Some(index);
        }
        let from = held
            .filter(|(_, place)| place.area == area)
            .map(|(_, place)| place.center)
            .or_else(|| self.guide.middle(area))?;
        (0..)
            .zip(&self.places)
            .filter(|(_, place)| weak(place))
            .map(|(index, place)| (index, length(sub(place.center, from))))
            .reduce(|best, next| if next.1 < best.1 { next } else { best })
            .map(|(index, _)| index)
    }
}

/// Storage.
impl CoverageMap {
    fn kind(&self, index: u32) -> Kind {
        self.places
            .get(index as usize)
            .map_or(Kind::Empty, |place| place.kind)
    }

    /// Every place in a cell.
    fn in_cell(&self, cell: u64) -> impl Iterator<Item = u32> + use<'_> {
        let first = self.cells.get(&cell).copied();
        core::iter::successors(first, |index| Some(self.records.get(*index as usize)?.next))
            .take_while(|index| *index != NOWHERE)
    }

    fn insert(&mut self, site: Site, kind: Kind, heading: Option<Heading>) -> Option<u32> {
        let area = self.guide.area_at(site.center, &self.rules);
        let (Some(area), false) = (area, self.is_full()) else {
            self.not_stored = self.not_stored.saturating_add(1);
            return None;
        };
        let place = Place {
            center: site.center,
            normal: small(site.normal),
            score: 0,
            area,
            kind: Kind::Empty,
            reason: None,
        };
        let record = Record {
            evidence: Evidence::NONE,
            axis: site.axis,
            height: site.axis.of(site.center),
            normal: site.normal,
            weight: 0.0,
            slack: site.slack,
            heading,
            hits: 0,
            misses: 0,
            named: false,
            seen_at: 0,
            changed_at: 0,
            cell: 0,
            next: NOWHERE,
        };
        let index = self.free.pop().map_or(self.places.len(), |i| i as usize);
        if index == self.places.len() {
            self.places.push(place);
            self.records.push(record);
        } else {
            *self.places.get_mut(index)? = place;
            *self.records.get_mut(index)? = record;
        }
        self.link(index);
        self.become_kind(index, kind);
        u32::try_from(index).ok()
    }

    /// Changes what a place is, and tells the overlay when that is visible.
    fn become_kind(&mut self, index: usize, kind: Kind) -> Option<()> {
        let place = self.places.get_mut(index)?;
        let visible = place.kind.shown() || kind.shown();
        place.kind = kind;
        if visible {
            self.mark_changed(index);
        }
        self.show(index)
    }

    /// Works out score and reason again.
    fn show(&mut self, index: usize) -> Option<()> {
        let place = self.places.get_mut(index)?;
        let evidence = &self.records.get(index)?.evidence;
        let (score, reason) = match place.kind {
            Kind::Patch => {
                let score = evidence.score(&self.rules);
                let good = score >= self.rules.settings.good_from;
                (score, (!good).then(|| evidence.reason(&self.rules)))
            }
            Kind::Gap | Kind::Fold => (0, Some(Reason::NotSeen)),
            _ => (0, None),
        };
        if (score, reason) != (place.score, place.reason) {
            (place.score, place.reason) = (score, reason);
            self.mark_changed(index);
        }
        Some(())
    }

    fn mark_changed(&mut self, index: usize) -> Option<()> {
        let record = self.records.get_mut(index)?;
        if record.changed_at != self.now {
            record.changed_at = self.now;
            record.named = true;
            self.changed.extend(u32::try_from(index).map(PatchId));
        }
        Some(())
    }

    /// Removes a place that turned out to be nothing. Its slot is reused only
    /// if nobody knows its name.
    fn discard(&mut self, index: usize) -> Option<()> {
        if self.records.get(index)?.named {
            return self.become_kind(index, Kind::Settled);
        }
        self.unlink(index);
        self.freed.extend(u32::try_from(index));
        self.become_kind(index, Kind::Empty)
    }

    fn link(&mut self, index: usize) -> Option<()> {
        let cell = key(cell_of(
            self.places.get(index)?.center,
            self.rules.cells_per_m,
        ));
        let first = self.cells.insert(cell, u32::try_from(index).ok()?);
        let record = self.records.get_mut(index)?;
        record.cell = cell;
        record.next = first.unwrap_or(NOWHERE);
        Some(())
    }

    fn unlink(&mut self, index: usize) -> Option<()> {
        let Record { cell, next, .. } = *self.records.get(index)?;
        let index = u32::try_from(index).ok()?;
        let before = self
            .in_cell(cell)
            .find(|other| self.records.get(*other as usize).map(|r| r.next) == Some(index));
        if let Some(before) = before {
            self.records.get_mut(before as usize)?.next = next;
        } else if next == NOWHERE {
            self.cells.remove(&cell);
        } else {
            self.cells.insert(cell, next);
        }
        Some(())
    }

    /// Puts a moved place into its new cell.
    fn move_cell(&mut self, index: usize) -> Option<()> {
        let center = self.places.get(index)?.center;
        let cell = key(cell_of(center, self.rules.cells_per_m));
        if cell != self.records.get(index)?.cell {
            self.unlink(index);
            self.link(index);
        }
        self.join_twin(index)
    }

    /// Looks for a patch on the same surface. Depth that is off can start a
    /// second one in front of or behind the first, until better views bring
    /// them together.
    fn join_twin(&mut self, index: usize) -> Option<()> {
        let place = self.places.get(index)?;
        let record = self.records.get(index)?;
        let site = Site {
            center: place.center,
            normal: place.normal(),
            axis: record.axis,
            slack: record.slack,
        };
        // Both positions can be off, so their allowances add up.
        let other_patch = |other, kind| other as usize != index && kind == Kind::Patch;
        let twin = self.find(site, other_patch, |a, b| a + b)?;
        self.merge(index, twin as usize)
    }

    /// Joins two places on the same surface. The one with the better score
    /// stays, takes over the views of the other, and moves to where the
    /// surface is known best.
    fn merge(&mut self, a: usize, b: usize) -> Option<()> {
        let rank = |index: usize| {
            let place = self.places.get(index)?;
            Some((place.kind == Kind::Patch, place.score))
        };
        let (keep, lose) = if rank(b)? > rank(a)? { (b, a) } else { (a, b) };
        self.unlink(lose);
        let lost = *self.records.get(lose)?;
        let record = self.records.get_mut(keep)?;
        record.evidence.absorb(&lost.evidence, &self.rules);
        if lost.slack < record.slack {
            self.unlink(keep);
            let Place { center, normal, .. } = *self.places.get(lose)?;
            let place = self.places.get_mut(keep)?;
            (place.center, place.normal) = (center, normal);
            let record = self.records.get_mut(keep)?;
            record.axis = lost.axis;
            record.height = lost.height;
            record.normal = lost.normal;
            record.weight = lost.weight;
            record.slack = lost.slack;
            self.link(keep);
            self.mark_changed(keep);
        }
        self.show(keep);
        if lost.named {
            return self.become_kind(lose, Kind::Merged);
        }
        self.freed.extend(u32::try_from(lose));
        self.become_kind(lose, Kind::Empty)
    }
}

#[cfg(test)]
#[path = "../tests/unit/map.rs"]
mod tests;
