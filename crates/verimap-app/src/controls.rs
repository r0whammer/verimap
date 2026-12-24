//! Turns mouse, keyboard and touch input into camera movement.

use eframe::egui::{InputState, Key, PointerButton, Response, Ui};
use glam::{Vec2, Vec3};

use crate::camera::{Camera, Motion};

/// What dragging with the left button or one finger does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragMode {
    /// Turn in place.
    Look,
    /// Turn around the point in the middle of the view.
    Orbit,
}

/// Fraction of the scan's size covered per second.
const WALK_SPEED: f32 = 0.25;
const RUN_FACTOR: f32 = 4.0;
/// Fraction of the scan's size covered per wheel step of 50 points.
const WHEEL_STEP: f32 = 0.04;

/// Read this frame's input for the 3D view.
pub fn motion(ui: &Ui, view: &Response, camera: &Camera, mode: DragMode, typing: bool) -> Motion {
    let mut motion = Motion::default();
    let height = view.rect.height();
    let step = camera.radians_per_point(height);
    let touch = ui.input(InputState::multi_touch);

    if let Some(touch) = touch {
        if view.rect.contains(touch.center_pos) {
            // Two fingers: drag to move sideways and up, spread to go forward.
            let slide = to_vec(touch.translation_delta) * step * camera.focus;
            motion.travel = Vec3::new(-slide.x, slide.y, touch.zoom_delta.ln() * camera.focus);
        }
    } else {
        // Dragging pulls the scene along, so the view turns the other way.
        let pull = |button| {
            if view.dragged_by(button) {
                to_vec(view.drag_delta()) * Vec2::new(-1.0, 1.0) * step
            } else {
                Vec2::ZERO
            }
        };
        let (main, other) = (pull(PointerButton::Primary), pull(PointerButton::Secondary));
        (motion.look, motion.orbit) = match mode {
            DragMode::Look => (main, other),
            DragMode::Orbit => (other, main),
        };
        let slide = pull(PointerButton::Middle) * camera.focus;
        motion.travel = Vec3::new(slide.x, slide.y, 0.0);
        if view.hovered() {
            let wheel = ui.input(|input| input.smooth_scroll_delta.y) / 50.0;
            motion.travel.z += wheel * WHEEL_STEP * camera.scale();
        }
    }

    if !typing {
        motion.travel += ui.input(keys) * camera.scale();
    }
    motion
}

/// Distance to move for the held keys, as a fraction of the scan's size.
fn keys(input: &InputState) -> Vec3 {
    let axis = |plus, minus| {
        f32::from(u8::from(input.key_down(plus))) - f32::from(u8::from(input.key_down(minus)))
    };
    let direction = Vec3::new(
        axis(Key::D, Key::A),
        axis(Key::E, Key::Q),
        axis(Key::W, Key::S),
    );
    let speed = if input.modifiers.shift {
        WALK_SPEED * RUN_FACTOR
    } else {
        WALK_SPEED
    };
    // Long pauses, such as opening a scan, must not cause a jump.
    direction.normalize_or_zero() * speed * input.stable_dt.min(0.1)
}

fn to_vec(delta: eframe::egui::Vec2) -> Vec2 {
    Vec2::new(delta.x, delta.y)
}
