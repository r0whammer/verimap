//! Measures how well each surface has been captured during a scan.
//!
//! A phone gives its position, a depth image, and how sharp and bright its
//! picture is, about 5 to 10 times a second. [`CoverageMap`] turns that into
//! small patches of surface with a score from 0 to 100, the main reason why a
//! patch is not good yet, places that were never seen, and the next most
//! useful place to look.
//!
//! ```
//! use verimap_coverage::*;
//!
//! let mut map = CoverageMap::new(Settings::default())?;
//! // A flat wall, 1 m in front of the camera.
//! let metres = vec![1.0; 160 * 90];
//! let view = CameraView {
//!     tracking: Tracking::Good,
//!     // As ARCore reports it: y is up, and the camera looks along -z.
//!     pose: CameraPose::from_arcore([0.0, 1.4, 0.0], [0.0, 0.0, 0.0, 1.0]),
//!     lens: Lens { fx: 120.0, fy: 120.0, cx: 79.5, cy: 44.5 },
//!     depth: DepthImage { width: 160, height: 90, metres: &metres, confidence: None },
//!     sharpness: 0.9,
//!     brightness: 0.5,
//! };
//! for _ in 0..3 {
//!     map.update(&view)?;
//! }
//! // Redraw what changed.
//! for id in map.changed() {
//!     match map.patch(*id) {
//!         Some(patch) => println!("draw {:?} at {:?}", patch.level, patch.center),
//!         None => println!("remove {id:?}"),
//!     }
//! }
//! // One picture is not enough: every patch needs more viewing angles.
//! let seen = map.patches().find(|patch| patch.seen()).unwrap();
//! assert_eq!((seen.level, seen.reason), (Level::Partly, Some(Reason::FewAngles)));
//! // The wall goes on where the picture ended.
//! assert!(map.progress().unseen > 0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! # The score
//!
//! Each view of a patch has a quality: the worst of sharpness, light,
//! distance and viewing angle. A patch remembers its best four views from
//! clearly different directions. The score combines the best view, the number
//! of different views and the widest angle between them. One perfect
//! viewpoint gives 40, however long the camera stays there. Two that are 25
//! degrees apart give 90.
//!
//! Another view never lowers the score of a patch. Only
//! [`CoverageMap::retune`] can. When two patches turn out to be the same
//! surface, the better one stays and takes over the views of the other.
//!
//! # What it can and cannot know
//!
//! Something counts as **not seen** when a known surface stops there and the
//! camera neither saw it end nor looked through the place where it would go
//! on. An object seen from one side also has an unseen back.
//!
//! - Only the edge of an unseen area is known, not its size.
//! - A room, cupboard or corner that was never near a seen surface is
//!   unknown and not reported. 100 % means that everything *found so far* is
//!   captured.
//! - Glass, mirrors, and dark or shiny surfaces often give no depth or wrong
//!   depth. Without depth they stay unseen, however often one looks at them.
//!   The target moves on after [`Settings::target_patience`].
//! - The side of an object only counts as open after a look from less than
//!   60 degrees from straight on.
//! - Surfaces closer together than the noise of the depth, such as both
//!   sides of a thin board, are told apart by the direction they face.
//!   Facing the same way, they become one.
//! - An object that moves leaves its old surface behind until the camera has
//!   looked through it [`Settings::vanish_updates`] times.
//! - A few unseen specks can remain next to edges and corners. Late in a scan
//!   they can become the target; raise [`Settings::target_min_patches`] if
//!   that happens too often.
//!
//! It judges views, not the finished 3D model, and it relies on the position
//! it is given. If tracking jumps, surfaces appear twice.
//!
//! # Limits
//!
//! Memory is reserved at the start, about 21 MB with default settings. Work
//! per update is limited by [`Settings::max_depth_samples`] and
//! [`Settings::max_patches`]. When there is no more room,
//! [`CoverageMap::is_full`] is true and [`UpdateReport::not_stored`] counts
//! what was left out. Known patches still improve.
//!
//! # The same input gives the same result
//!
//! The calculations only use `f32` addition, subtraction, multiplication,
//! division and square roots, which every processor that follows IEEE 754
//! rounds the same way, and nothing depends on time, threads or
//! random numbers. A test compares a whole scan with a fixed number, on
//! every computer that runs the tests. The promise ends where the input
//! differs, when settings differ, or between versions of this crate.
#![forbid(unsafe_code)]

mod cells;
mod frame;
mod guide;
mod input;
mod map;
mod numeric;
mod score;
mod settings;
mod summary;

pub use input::{
    CameraPose, CameraView, DepthImage, InputError, Lens, MAX_DEPTH_M, MAX_DEPTH_PIXELS,
    MAX_POSITION_M, Tracking,
};
pub use map::{CoverageMap, Patch, PatchId, Target, UpdateReport};
pub use score::{Level, Reason};
pub use settings::{Settings, SettingsError, UpAxis};
pub use summary::{Progress, Square, TOP_DOWN_SIDE, TopDown};

#[cfg(test)]
#[path = "../tests/scene/mod.rs"]
mod scene;
