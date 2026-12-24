//! Puts the splats in drawing order, farthest first.
//!
//! Splats are transparent, so they must be drawn in order, and the order
//! changes with every move of the camera. Sorting runs on a thread of its own.
//! Until a new order arrives the previous one is drawn, which is off by one or
//! two frames and hard to see.

use std::{
    mem::take,
    sync::mpsc::{Receiver, Sender, channel},
    time::{Duration, Instant},
};

use glam::{Vec2, Vec3, Vec4};

use crate::{camera::Camera, pick::Splat};

/// Splats this far outside the view are kept, so that a turn does not show
/// empty edges before the next order arrives. In radians.
const MARGIN: f32 = 0.2;
/// Splats fade out at this many standard deviations.
const REACH: f32 = 3.0;

/// The part of a camera that decides the order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sight {
    eye: Vec3,
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    /// Half the width and height of the view at a distance of one unit.
    half: Vec2,
    near: f32,
}

impl Sight {
    /// What `camera` sees in a picture with this ratio of width to height.
    pub fn new(camera: &Camera, aspect: f32) -> Self {
        let (right, up, forward) = camera.axes();
        let wider = |half: f32| (half.atan() + MARGIN).min(1.4).tan();
        let half = camera.half_view(aspect);
        Self {
            eye: camera.position,
            right,
            up,
            forward,
            half: Vec2::new(wider(half.x), wider(half.y)),
            near: camera.near(),
        }
    }

    /// Distance in front of the camera, or `None` when it is out of view.
    fn depth(&self, sphere: Vec4) -> Option<f32> {
        let offset = sphere.truncate() - self.eye;
        let depth = offset.dot(self.forward);
        let inside = depth > self.near
            && offset.dot(self.right).abs() <= depth * self.half.x + sphere.w
            && offset.dot(self.up).abs() <= depth * self.half.y + sphere.w;
        inside.then_some(depth)
    }
}

/// Numbers of the visible splats, farthest first.
#[derive(Default)]
struct Order {
    sight: Option<Sight>,
    splats: Vec<u32>,
}

/// Sorts in the background.
pub struct Sorter {
    requests: Sender<(Sight, Vec<u32>)>,
    results: Receiver<Order>,
    working: bool,
    current: Order,
    spare: Vec<u32>,
}

impl Sorter {
    /// Start the thread. It calls `wake` when a new order is ready, and ends
    /// when the sorter is dropped.
    pub fn new(splats: &[Splat], wake: impl Fn() + Send + 'static) -> Self {
        let spheres: Vec<Vec4> = splats
            .iter()
            .map(|splat| {
                splat
                    .position
                    .extend(splat.scale.max_element().min(1e6) * REACH)
            })
            .collect();
        let (requests, waiting) = channel::<(Sight, Vec<u32>)>();
        let (done, results) = channel();
        std::thread::spawn(move || {
            let mut keys = Vec::new();
            while let Ok((sight, mut splats)) = waiting.recv() {
                sort(&spheres, &sight, &mut keys, &mut splats);
                let order = Order {
                    sight: Some(sight),
                    splats,
                };
                if done.send(order).is_err() {
                    break;
                }
                wake();
            }
        });
        Self {
            requests,
            results,
            working: false,
            current: Order::default(),
            spare: Vec::new(),
        }
    }

    /// Ask for the order for `sight`, waiting at most `patience` for it. Gives
    /// the newest order when it changed since the last call.
    pub fn update(&mut self, sight: Sight, patience: Duration) -> Option<&[u32]> {
        let deadline = Instant::now() + patience;
        let mut changed = false;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if self.working
                && let Ok(order) = self.results.recv_timeout(left)
            {
                self.spare = std::mem::replace(&mut self.current, order).splats;
                self.working = false;
                changed = true;
            }
            if self.working || self.current.sight == Some(sight) {
                break;
            }
            if self.requests.send((sight, take(&mut self.spare))).is_err() {
                break;
            }
            self.working = true;
        }
        changed.then_some(self.current.splats.as_slice())
    }
}

fn sort(spheres: &[Vec4], sight: &Sight, keys: &mut Vec<u64>, order: &mut Vec<u32>) {
    keys.clear();
    keys.extend(spheres.iter().zip(0_u32..).filter_map(|(sphere, number)| {
        // The bits of positive floats sort like their values. The number makes
        // the order the same every time.
        let depth = sight.depth(*sphere)?;
        Some((u64::from(!depth.to_bits()) << 32) | u64::from(number))
    }));
    keys.sort_unstable();
    order.clear();
    order.extend(keys.iter().map(|key| low_half(*key)));
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "only the low half is wanted"
)]
fn low_half(key: u64) -> u32 {
    key as u32
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use glam::Quat;

    use super::*;

    const LONG: Duration = Duration::from_secs(30);

    fn splats(positions: &[Vec3]) -> Vec<Splat> {
        positions
            .iter()
            .map(|position| Splat {
                position: *position,
                rotation: Quat::IDENTITY,
                scale: Vec3::splat(0.01),
                opacity: 1.0,
            })
            .collect()
    }

    fn sight(target: Vec3) -> Sight {
        Sight::new(
            &Camera::looking_at(Vec3::ZERO, target, Vec3::NEG_Y, 1.0),
            1.0,
        )
    }

    #[test]
    fn orders_what_is_in_view_from_far_to_near() {
        let scan = splats(&[
            Vec3::Z,
            Vec3::Z * 3.0,
            Vec3::NEG_Z,
            Vec3::new(9.0, 0.0, 1.0),
            Vec3::Z * 2.0,
            Vec3::Z * 3.0,
            Vec3::ZERO,
        ]);
        let mut sorter = Sorter::new(&scan, || {});
        assert_eq!(
            sorter.update(sight(Vec3::Z), LONG),
            Some([1, 5, 4, 0].as_slice())
        );
        // Nothing changed, so there is nothing to copy to the graphics chip.
        assert_eq!(sorter.update(sight(Vec3::Z), LONG), None);
        assert_eq!(
            sorter.update(sight(Vec3::NEG_Z), LONG),
            Some([2].as_slice())
        );
        assert_eq!(sorter.update(sight(Vec3::Y), LONG), Some([].as_slice()));
    }

    #[test]
    fn without_patience_the_order_arrives_later_and_wakes_the_interface() {
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let mut sorter = Sorter::new(&splats(&[Vec3::Z]), move || {
            counter.fetch_add(1, Ordering::SeqCst);
        });
        let began = Instant::now();
        let mut updates = 0;
        while updates == 0 && began.elapsed() < LONG {
            updates += usize::from(
                sorter
                    .update(sight(Vec3::Z), Duration::ZERO)
                    .is_some_and(|order| order == [0]),
            );
        }
        assert_eq!(updates, 1);
        while woken.load(Ordering::SeqCst) == 0 && began.elapsed() < LONG {}
        assert_eq!(woken.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn splats_just_outside_the_view_are_kept() {
        let sight = sight(Vec3::Z);
        let at = |degrees: f32| {
            let angle = degrees.to_radians();
            sight.depth(Vec3::new(angle.sin(), 0.0, angle.cos()).extend(0.0))
        };
        // The view ends 30 degrees from the middle.
        assert!(at(25.0).is_some());
        assert!(at(38.0).is_some());
        assert!(at(45.0).is_none());
        assert!(sight.depth(Vec4::new(2.0, 0.0, 1.0, 1.5)).is_some());
    }
}
