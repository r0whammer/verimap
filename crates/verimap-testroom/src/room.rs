//! The room itself: solid boxes with exact positions, and the distances
//! between points that a person could also measure.
//!
//! World axes: x east, y north, z up, in metres. The origin is the middle of
//! the floor, and the floor's surface is z = 0.

use serde::Serialize;

use crate::math::{Quat, V3, hash, v3};
use crate::texture;

/// Inside size of the room: east-west, north-south, floor to ceiling.
pub const ROOM_SIZE: V3 = v3(4.6, 3.6, 2.5);
/// Floor area of the corner that the missed-corner option leaves out, metres.
const CORNER_SIZE: f64 = 0.5;
/// Middle of the ceiling lamp.
const LAMP: V3 = v3(0.2, -0.3, 2.3);
/// Share of light that a mirror returns.
const MIRROR_SHARE: f64 = 0.92;

/// How a solid looks.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
    /// A detailed pattern at full contrast.
    Textured,
    /// The same kind of pattern at a third of the contrast.
    Faint,
    /// One color. Only light falls differently across it.
    Plain,
    /// A perfect reflection.
    Mirror,
}

/// A box that stands upright and may be turned about the vertical.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Solid {
    /// Unique name.
    pub name: &'static str,
    /// Middle of the box.
    pub center_m: V3,
    /// Edge lengths before turning.
    pub size_m: V3,
    /// Turn about z, counterclockwise seen from above.
    pub yaw_deg: f64,
    /// Appearance.
    pub surface: Surface,
    #[serde(skip)]
    turn: Quat,
    #[serde(skip)]
    x_axis: V3,
    #[serde(skip)]
    seed: u64,
}

/// The six sides as outward normal, then two edge directions with
/// `u cross v = normal`.
const SIDES: [(V3, V3, V3); 6] = {
    let (x, y, z) = (v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0));
    [
        (x, y, z),
        (v3(-1.0, 0.0, 0.0), z, y),
        (y, z, x),
        (v3(0.0, -1.0, 0.0), x, z),
        (z, x, y),
        (v3(0.0, 0.0, -1.0), y, x),
    ]
};

impl Solid {
    /// World direction to the box's own axes.
    fn local(&self, v: V3) -> V3 {
        let (cos, sin) = (self.x_axis.x, self.x_axis.y);
        v3(cos * v.x + sin * v.y, cos * v.y - sin * v.x, v.z)
    }

    /// Distance along `dir`, in multiples of its length, to where a ray from
    /// outside enters the box.
    fn enter(&self, origin: V3, dir: V3) -> Option<f64> {
        let (near, far) = self.slabs(origin, dir);
        let enter = near.x.max(near.y).max(near.z);
        let leave = far.x.min(far.y).min(far.z);
        (enter > 1e-9 && enter <= leave).then_some(enter)
    }

    /// Where the ray passes the near and far plane of each pair of sides.
    fn slabs(&self, origin: V3, dir: V3) -> (V3, V3) {
        let (o, d) = (self.local(origin - self.center_m), self.local(dir));
        let h = self.size_m * 0.5;
        let near = |o: f64, d: f64, h: f64| (-h * d.signum() - o) / d;
        let far = |o: f64, d: f64, h: f64| (h * d.signum() - o) / d;
        (
            v3(
                near(o.x, d.x, h.x),
                near(o.y, d.y, h.y),
                near(o.z, d.z, h.z),
            ),
            v3(far(o.x, d.x, h.x), far(o.y, d.y, h.y), far(o.z, d.z, h.z)),
        )
    }

    /// The four corners of a side, counterclockwise seen from outside.
    fn corners(&self, (normal, u, v): (V3, V3, V3)) -> [V3; 4] {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(a, b)| {
            let corner = (normal + u * a + v * b).scale(self.size_m * 0.5);
            self.center_m + self.turn.rotate(corner)
        })
    }
}

/// Where a ray meets a surface.
#[derive(Debug, Clone, Copy)]
pub struct Hit<'a> {
    /// Distance in multiples of the ray direction's length.
    pub t: f64,
    /// World position.
    pub point: V3,
    /// Outward unit normal.
    pub normal: V3,
    /// The box that was met.
    pub solid: &'a Solid,
    /// Side number and position on that side, for the pattern.
    side: u64,
    uv: (f64, f64),
}

/// Two points on surfaces and how far apart they are.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KnownDistance {
    /// Unique name.
    pub name: &'static str,
    /// One end.
    pub from_m: V3,
    /// The other end.
    pub to_m: V3,
    /// Straight-line distance.
    pub distance_m: f64,
}

/// An upright block of space.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Block {
    /// Lowest x, y and z.
    pub min_m: V3,
    /// Highest x, y and z.
    pub max_m: V3,
}

/// The furnished room.
#[derive(Debug, Clone)]
pub struct Room {
    /// Walls, floor, ceiling and furniture.
    pub solids: Vec<Solid>,
}

impl Room {
    /// Builds the room. `seed` changes only the patterns; shape and size are
    /// always the same.
    pub fn new(seed: u32, mirror: bool) -> Room {
        use Surface::{Faint, Mirror, Plain, Textured};
        // Name, middle of the underside, size, turn and look.
        #[rustfmt::skip]
        let mut parts = vec![
            // The shell. Each slab reaches past the corners, so no ray can
            // slip out between two of them.
            ("floor", v3(0.0, 0.0, -0.1), v3(5.0, 4.0, 0.1), 0.0, Textured),
            ("ceiling", v3(0.0, 0.0, 2.5), v3(5.0, 4.0, 0.1), 0.0, Faint),
            ("west_wall", v3(-2.35, 0.0, -0.1), v3(0.1, 4.0, 2.7), 0.0, Plain),
            ("east_wall", v3(2.35, 0.0, -0.1), v3(0.1, 4.0, 2.7), 0.0, Textured),
            ("south_wall", v3(0.0, -1.85, -0.1), v3(5.0, 0.1, 2.7), 0.0, Textured),
            ("north_wall", v3(0.0, 1.85, -0.1), v3(5.0, 0.1, 2.7), 0.0, Textured),
            // Middle of the room.
            ("rug", v3(0.0, 0.0, 0.0), v3(2.0, 1.4, 0.01), 0.0, Textured),
            ("table_top", v3(0.0, 0.0, 0.4), v3(1.1, 0.6, 0.04), 0.0, Textured),
            ("table_leg_1", v3(-0.5, -0.25, 0.0), v3(0.05, 0.05, 0.4), 0.0, Textured),
            ("table_leg_2", v3(0.5, -0.25, 0.0), v3(0.05, 0.05, 0.4), 0.0, Textured),
            ("table_leg_3", v3(-0.5, 0.25, 0.0), v3(0.05, 0.05, 0.4), 0.0, Textured),
            ("table_leg_4", v3(0.5, 0.25, 0.0), v3(0.05, 0.05, 0.4), 0.0, Textured),
            ("parcel", v3(-0.25, 0.05, 0.44), v3(0.3, 0.22, 0.18), 20.0, Textured),
            ("book_on_table", v3(0.25, -0.08, 0.44), v3(0.24, 0.17, 0.04), -35.0, Textured),
            // North side.
            ("cabinet", v3(-1.1, 1.6, 0.0), v3(1.2, 0.4, 0.8), 0.0, Textured),
            ("vase", v3(-1.4, 1.62, 0.8), v3(0.14, 0.14, 0.35), 15.0, Textured),
            ("speaker", v3(-0.8, 1.62, 0.8), v3(0.2, 0.2, 0.3), -10.0, Textured),
            ("wardrobe", v3(0.6, 1.6, 0.0), v3(0.8, 0.4, 1.9), 0.0, Textured),
            ("north_picture", v3(-1.1, 1.79, 1.35), v3(0.8, 0.02, 0.55), 0.0, Textured),
            // East side.
            ("bench", v3(2.0, -0.5, 0.0), v3(0.6, 1.6, 0.42), 0.0, Textured),
            ("bench_back", v3(2.2, -0.5, 0.42), v3(0.2, 1.6, 0.4), 0.0, Textured),
            ("east_picture", v3(2.29, -0.6, 1.2), v3(0.02, 0.7, 0.5), 0.0, Textured),
            ("shelf", v3(2.19, 0.65, 1.4), v3(0.22, 0.8, 0.03), 0.0, Textured),
            ("book_1", v3(2.2, 0.33, 1.43), v3(0.18, 0.05, 0.25), 0.0, Textured),
            ("book_2", v3(2.21, 0.39, 1.43), v3(0.16, 0.04, 0.21), 0.0, Textured),
            ("book_3", v3(2.2, 0.46, 1.43), v3(0.18, 0.07, 0.28), 0.0, Textured),
            ("shelf_box", v3(2.19, 0.85, 1.43), v3(0.17, 0.24, 0.15), 12.0, Textured),
            // The north-east corner.
            ("lamp_pole", v3(2.0, 1.5, 0.0), v3(0.04, 0.04, 1.4), 0.0, Textured),
            ("lamp_shade", v3(2.0, 1.5, 1.4), v3(0.3, 0.3, 0.3), 30.0, Textured),
            // Beside the plain wall.
            ("chair_seat", v3(-1.9, 0.5, 0.42), v3(0.42, 0.42, 0.05), 30.0, Textured),
            ("chair_leg_1", v3(-2.06, 0.5, 0.0), v3(0.04, 0.04, 0.42), 30.0, Textured),
            ("chair_leg_2", v3(-1.74, 0.5, 0.0), v3(0.04, 0.04, 0.42), 30.0, Textured),
            ("chair_leg_3", v3(-1.9, 0.34, 0.0), v3(0.04, 0.04, 0.42), 30.0, Textured),
            ("chair_leg_4", v3(-1.9, 0.66, 0.0), v3(0.04, 0.04, 0.42), 30.0, Textured),
            // South side.
            ("door", v3(-0.9, -1.78, 0.0), v3(0.9, 0.04, 2.0), 0.0, Textured),
        ];
        if mirror {
            let size = v3(0.8, 0.03, 1.2);
            let frame = v3(0.88, 0.02, 1.28);
            parts.push(("mirror_frame", v3(0.7, -1.79, 0.66), frame, 0.0, Textured));
            parts.push(("mirror", v3(0.7, -1.785, 0.7), size, 0.0, Mirror));
        }
        let solids = parts.into_iter().map(
            |(name, base, size_m, yaw_deg, surface): (_, V3, V3, f64, _)| {
                let turn = Quat::about(v3(0.0, 0.0, 1.0), yaw_deg.to_radians());
                Solid {
                    name,
                    center_m: base + v3(0.0, 0.0, size_m.z * 0.5),
                    size_m,
                    yaw_deg,
                    surface,
                    turn,
                    x_axis: turn.rotate(v3(1.0, 0.0, 0.0)),
                    // From the name, so adding a mirror changes no other pattern.
                    seed: name
                        .bytes()
                        .fold(u64::from(seed), |h, b| hash(h, u64::from(b))),
                }
            },
        );
        Room {
            solids: solids.collect(),
        }
    }

    /// The space between floor, ceiling and walls.
    pub fn inside() -> Block {
        let half = ROOM_SIZE.scale(v3(0.5, 0.5, 0.0));
        Block {
            min_m: half * -1.0,
            max_m: half + v3(0.0, 0.0, ROOM_SIZE.z),
        }
    }

    /// The north-east corner from floor to ceiling.
    pub fn corner() -> Block {
        let Block { min_m, max_m } = Room::inside();
        Block {
            min_m: v3(max_m.x - CORNER_SIZE, max_m.y - CORNER_SIZE, min_m.z),
            max_m,
        }
    }

    /// The first surface that a ray from `origin` along `dir` meets.
    pub fn cast(&self, origin: V3, dir: V3) -> Option<Hit<'_>> {
        let (mut t, mut nearest) = (f64::INFINITY, None);
        for solid in &self.solids {
            if let Some(enter) = solid.enter(origin, dir).filter(|enter| *enter < t) {
                (t, nearest) = (enter, Some(solid));
            }
        }
        let solid = nearest?;
        let (near, _) = solid.slabs(origin, dir);
        let point = origin + dir * t;
        let on_box = solid.local(point - solid.center_m);
        let local_dir = solid.local(dir);
        let (side, facing, uv) = if near.x == t {
            (0, v3(-local_dir.x.signum(), 0.0, 0.0), (on_box.y, on_box.z))
        } else if near.y == t {
            (2, v3(0.0, -local_dir.y.signum(), 0.0), (on_box.x, on_box.z))
        } else {
            (4, v3(0.0, 0.0, -local_dir.z.signum()), (on_box.x, on_box.y))
        };
        Some(Hit {
            t,
            point,
            normal: solid.turn.rotate(facing),
            solid,
            side: side + u64::from(facing.x + facing.y + facing.z > 0.0),
            uv,
        })
    }

    /// Light arriving at `origin` from direction `dir` (linear, 1 is white).
    /// `spread` is the width of a pixel at 1 m, in metres.
    pub fn light(&self, origin: V3, dir: V3, spread: f64) -> V3 {
        let Some(hit) = self.cast(origin, dir) else {
            return v3(0.0, 0.0, 0.0);
        };
        if hit.solid.surface != Surface::Mirror {
            return hit.shade(dir, hit.t * dir.length() * spread);
        }
        // The only mirror is flat, so the second ray cannot meet it again.
        let bounced = dir - hit.normal * (2.0 * dir.dot(hit.normal));
        self.cast(hit.point, bounced)
            .map_or(v3(0.0, 0.0, 0.0), |seen| {
                let distance = (hit.t + seen.t) * dir.length();
                seen.shade(bounced, distance * spread) * MIRROR_SHARE
            })
    }

    /// Distances to check a scan against. None of them uses the corner that
    /// the missed-corner option leaves out.
    pub fn distances(&self) -> Vec<KnownDistance> {
        let mut ends = vec![
            // The south-west corner along the ceiling, and down to the floor.
            ("room_length", v3(-2.3, -1.8, 2.5), v3(2.3, -1.8, 2.5)),
            ("room_width", v3(-2.3, -1.8, 2.5), v3(-2.3, 1.8, 2.5)),
            ("room_height", v3(-2.3, -1.8, 0.0), v3(-2.3, -1.8, 2.5)),
            // Visible front edges.
            ("door_width", v3(-1.35, -1.76, 2.0), v3(-0.45, -1.76, 2.0)),
            ("wardrobe_height", v3(0.2, 1.4, 0.0), v3(0.2, 1.4, 1.9)),
            ("table_length", v3(-0.55, -0.3, 0.44), v3(0.55, -0.3, 0.44)),
            (
                "north_picture_width",
                v3(-1.5, 1.78, 1.9),
                v3(-0.7, 1.78, 1.9),
            ),
        ];
        if self.mirror_corners().is_some() {
            ends.push((
                "mirror_frame_width",
                v3(0.26, -1.78, 1.94),
                v3(1.14, -1.78, 1.94),
            ));
        }
        let distance = |(name, from_m, to_m): (_, V3, V3)| KnownDistance {
            name,
            from_m,
            to_m,
            // Without the last digits' rounding error.
            distance_m: ((from_m - to_m).length() * 1e9).round() / 1e9,
        };
        ends.into_iter().map(distance).collect()
    }

    /// The reflecting side of the mirror, counterclockwise seen from the
    /// room. It faces north.
    pub fn mirror_corners(&self) -> Option<[V3; 4]> {
        let mirror = self.solids.iter().find(|s| s.surface == Surface::Mirror)?;
        let [_, _, north, ..] = SIDES;
        Some(mirror.corners(north))
    }

    /// Every side that faces into the room, as four corners counterclockwise
    /// seen from the room. Sides flush against a wall, the floor or the
    /// ceiling are left out, because nobody could ever scan them.
    pub fn visible_sides(&self) -> Vec<(&Solid, [V3; 4])> {
        let Block {
            min_m: lo,
            max_m: hi,
        } = Room::inside();
        let mut sides = Vec::new();
        for solid in &self.solids {
            for side in SIDES {
                let out = solid.turn.rotate(side.0);
                let p = solid.center_m + out * (side.0.scale(solid.size_m).length() * 0.5 + 1e-4);
                let clamp = |c: V3| {
                    v3(
                        c.x.clamp(lo.x, hi.x),
                        c.y.clamp(lo.y, hi.y),
                        c.z.clamp(lo.z, hi.z),
                    )
                };
                if clamp(p) == p {
                    sides.push((solid, solid.corners(side).map(clamp)));
                }
            }
        }
        sides
    }
}

impl Hit<'_> {
    /// Color of the surface itself. `pixel` is the width of a pixel here.
    pub fn color(&self, pixel: f64) -> V3 {
        let (seed, (u, v)) = (hash(self.solid.seed, self.side), self.uv);
        let paint = v3(0.72, 0.7, 0.66);
        match self.solid.surface {
            Surface::Textured => texture::color(seed, u, v, pixel),
            Surface::Faint => paint * 0.67 + texture::color(seed, u, v, pixel) * 0.33,
            Surface::Plain | Surface::Mirror => paint,
        }
    }

    /// Color under the ceiling lamp. There are no cast shadows.
    fn shade(&self, dir: V3, pixel: f64) -> V3 {
        let slant = (dir.dot(self.normal) / dir.length()).abs().max(0.1);
        let to_lamp = LAMP - self.point;
        let d = to_lamp.length();
        let facing = (to_lamp.dot(self.normal) / d).max(0.0);
        self.color(pixel / slant) * (0.4 + 1.5 * facing / (2.0 + d * d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Room {
        Room::new(1, true)
    }

    fn close(a: V3, b: V3) -> bool {
        (a - b).length() < 1e-9
    }

    #[test]
    fn rays_meet_the_walls_at_the_stated_size() {
        let room = room();
        let from = v3(-0.1, 0.7, 2.2);
        let reach = |d: V3| {
            let hit = room.cast(from, d).unwrap();
            assert!(close(hit.normal, d * -1.0), "{}", hit.solid.name);
            (hit.solid.name, hit.t)
        };
        let (x, y, z) = (v3(1.0, 0.0, 0.0), v3(0.0, 1.0, 0.0), v3(0.0, 0.0, 1.0));
        let named = [
            (reach(x), "east_wall", 2.4),
            (reach(x * -1.0), "west_wall", 2.2),
            (reach(y), "north_wall", 1.1),
            (reach(y * -1.0), "south_wall", 2.5),
            (reach(z), "ceiling", 0.3),
            (reach(z * -1.0), "rug", 2.19),
        ];
        for ((name, t), expected, distance) in named {
            assert_eq!(name, expected);
            assert!((t - distance).abs() < 1e-12, "{name} {t}");
        }
    }

    #[test]
    fn rays_that_miss_everything_are_dark() {
        let (out, up) = (v3(0.0, 0.0, 9.0), v3(0.0, 0.0, 1.0));
        assert!(room().cast(out, up).is_none());
        assert_eq!(room().light(out, up, 0.001), v3(0.0, 0.0, 0.0));
    }

    /// The first surface behind the mirror is what a camera at the mirrored
    /// position would see directly.
    #[test]
    fn the_mirror_shows_the_room_the_other_way_round() {
        let room = room();
        let plane = -1.77;
        let from = v3(0.2, 0.5, 1.4);
        let target = v3(1.8, 0.6, 1.0);
        let image = v3(target.x, 2.0 * plane - target.y, target.z);
        let dir = image - from;
        let hit = room.cast(from, dir).unwrap();
        assert_eq!(hit.solid.name, "mirror");
        assert!((hit.point.y - plane).abs() < 1e-12);
        let twin = v3(from.x, 2.0 * plane - from.y, from.z);
        let straight = room.cast(hit.point, target - twin).unwrap();
        let seen = room.light(from, dir, 0.001);
        let direct = straight.shade(target - twin, (hit.t + straight.t) * dir.length() * 0.001);
        assert!(close(seen, direct * MIRROR_SHARE));
        assert!(seen.length() > 0.0);
        // Without the option there is a wall instead.
        let bare = Room::new(1, false);
        assert_eq!(bare.cast(from, dir).unwrap().solid.name, "south_wall");
        assert!(bare.mirror_corners().is_none());
        assert_eq!(bare.distances().len() + 1, room.distances().len());
    }

    #[test]
    fn mirror_corners_run_counterclockwise_seen_from_the_room() {
        let [a, b, c, d] = room().mirror_corners().unwrap();
        assert!(close((b - a).cross(c - b), v3(0.0, 0.8 * 1.2, 0.0)));
        assert!(close(a + c, b + d));
    }

    #[test]
    fn known_distances_end_on_surfaces_away_from_the_missed_corner() {
        let room = room();
        let corner = Room::corner();
        for d in room.distances() {
            for end in [d.from_m, d.to_m] {
                let on_a_solid = room.solids.iter().any(|s| {
                    let p = s.local(end - s.center_m);
                    let beyond = |p: f64, size: f64| p.abs() - size * 0.5;
                    let gap = beyond(p.x, s.size_m.x)
                        .max(beyond(p.y, s.size_m.y))
                        .max(beyond(p.z, s.size_m.z));
                    gap.abs() < 1e-12
                });
                assert!(on_a_solid, "{} {end:?}", d.name);
                assert!(
                    end.x < corner.min_m.x || end.y < corner.min_m.y,
                    "{}",
                    d.name
                );
            }
        }
    }

    #[test]
    fn only_the_west_wall_is_plain() {
        let plain = |s: &&Solid| s.surface == Surface::Plain;
        let room = room();
        let names: Vec<_> = room.solids.iter().filter(plain).map(|s| s.name).collect();
        assert_eq!(names, ["west_wall"]);
        let (from, west) = (v3(0.0, -1.0, 1.0), v3(-1.0, 0.0, 0.0));
        let up = v3(-1.0, 0.0, 0.3);
        let color = |d| room.cast(from, d).unwrap().color(0.001);
        assert_eq!(color(west), color(up));
        assert_ne!(room.light(from, west, 0.001), room.light(from, up, 0.001));
    }

    #[test]
    fn the_seed_changes_patterns_but_not_shapes() {
        let (a, b) = (Room::new(1, false), Room::new(2, false));
        for (a, b) in a.solids.iter().zip(&b.solids) {
            assert_eq!(
                (a.name, a.center_m, a.size_m),
                (b.name, b.center_m, b.size_m)
            );
        }
        let floor = |r: &Room| {
            r.cast(v3(1.2, 0.9, 1.0), v3(0.0, 0.0, -1.0))
                .unwrap()
                .color(0.001)
        };
        assert_ne!(floor(&a), floor(&b));
    }

    #[test]
    fn names_are_unique() {
        let room = room();
        let mut names: Vec<_> = room.solids.iter().map(|s| s.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), room.solids.len());
    }

    #[test]
    fn visible_sides_face_the_room_and_stay_in_it() {
        let room = room();
        let sides = room.visible_sides();
        let area = |name: &str| {
            let on = sides.iter().filter(|(s, _)| s.name == name);
            on.map(|(_, [a, b, c, _])| (*b - *a).cross(*c - *b).length())
                .sum::<f64>()
        };
        assert!((area("floor") - 4.6 * 3.6).abs() < 1e-9);
        assert!((area("west_wall") - 3.6 * 2.5).abs() < 1e-9);
        // Front, top and two ends; not the back or the underside.
        let cabinet = 1.2 * 0.8 + 1.2 * 0.4 + 2.0 * 0.4 * 0.8;
        assert!((area("cabinet") - cabinet).abs() < 1e-9);
        for (solid, [a, b, c, _]) in &sides {
            let normal = (*b - *a).cross(*c - *b);
            let front = *a * 0.5 + *c * 0.5 + normal * (1e-3 / normal.length());
            let hit = room.cast(front, normal * -1.0).unwrap();
            assert!(hit.t * normal.length() < 2e-3, "{}", solid.name);
        }
    }
}
