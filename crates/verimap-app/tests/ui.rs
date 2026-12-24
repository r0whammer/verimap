//! Drives the whole app without a window: clicks, drags and typing, checked
//! against the app's state and against pictures in `tests/snapshots`.
//!
//! Software drawing is preferred, so no graphics card is needed.
//! `VERIMAP_TEST_ADAPTER=nvidia` (any part of an adapter's name) picks one.
//! Run with `UPDATE_SNAPSHOTS=1` to accept new pictures.

use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use eframe::egui::{
    Event, Key, Modifiers, PointerButton, Pos2, TouchDeviceId, TouchId, TouchPhase, pos2, vec2,
};
use egui_kittest::{Harness, SnapshotOptions, kittest::Queryable as _, wgpu::default_wgpu_setup};
use glam::{Quat, Vec3};
use verimap_app::{
    app::{App, Launch},
    camera::Camera,
    keyboard::KeyboardBridge,
    pick::Splat,
    scan::Scan,
    viewport,
};

/// A 4 x 3 x 2.5 room made of flat splats, y pointing down, without a ceiling.
fn room() -> Scan {
    const STEP: f32 = 0.1;
    let mut splats = Vec::new();
    let mut wall = |corner: Vec3, (along, columns): (Vec3, u8), (down, rows): (Vec3, u8), tint| {
        let rotation = Quat::from_rotation_arc(Vec3::Z, along.cross(down));
        for (column, row) in (0..columns).flat_map(|c| (0..rows).map(move |r| (c, r))) {
            let splat = Splat {
                position: corner
                    + along * (f32::from(column) + 0.5) * STEP
                    + down * (f32::from(row) + 0.5) * STEP,
                rotation,
                scale: Vec3::new(0.05, 0.05, 0.002),
                opacity: 0.94,
            };
            // A pattern of light and dark squares.
            let shade = if (column / 5 + row / 5) % 2 == 0 {
                5
            } else {
                3
            };
            splats.push((splat, <[u8; 3]>::map(tint, |value| value / 5 * shade)));
        }
    };
    let (x, y, z) = ((Vec3::X, 40), (Vec3::Y, 25), (Vec3::Z, 30));
    wall(Vec3::ZERO, x, y, [90, 140, 220]);
    wall(Vec3::Z * 3.0, x, y, [220, 150, 80]);
    wall(Vec3::ZERO, z, y, [110, 200, 120]);
    wall(Vec3::X * 4.0, z, y, [200, 110, 170]);
    wall(Vec3::Y * 2.5, x, z, [180, 180, 180]);
    let mut scan = Scan::generated(splats);
    scan.start = Camera::looking_at(
        Vec3::new(1.8, 1.0, 0.4),
        Vec3::new(2.13, 1.3, 3.0),
        Vec3::NEG_Y,
        4.0,
    );
    scan
}

/// Windows' software driver now and then crashes when tests draw side by side.
fn take_turns() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn harness(size: [f32; 2]) -> Harness<'static, App> {
    let mut setup = default_wgpu_setup();
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(setup) = &mut setup {
        setup.device_descriptor = std::sync::Arc::new(viewport::device_descriptor);
        if let Ok(wanted) = std::env::var("VERIMAP_TEST_ADAPTER") {
            setup.native_adapter_selector = Some(std::sync::Arc::new(move |adapters, _| {
                adapters
                    .iter()
                    .find(|adapter| {
                        let name = adapter.get_info().name.to_lowercase();
                        name.contains(&wanted.to_lowercase())
                    })
                    .cloned()
                    .ok_or_else(|| format!("no graphics adapter is named {wanted}"))
            }));
        }
    }
    Harness::builder()
        .with_size(vec2(size[0], size[1]))
        .with_options(
            // Graphics drivers round differently: an NVIDIA card and Mesa's
            // software driver disagree by more than this in about 15 pixels.
            // A missing pin or dialog changes more than a thousand.
            SnapshotOptions::new()
                .threshold(10.0)
                .max_failed_pixels(100),
        )
        .wgpu_setup(setup)
        .build_eframe(|context| {
            let launch = Launch {
                folder: PathBuf::from("no such folder"),
                scan: None,
                bench: None,
                keyboard: KeyboardBridge::default(),
                started: Instant::now(),
                patience: Duration::from_secs(60),
            };
            let mut app = App::new(context, launch);
            app.show_scan(room(), &context.egui_ctx);
            app
        })
}

fn click(harness: &mut Harness<'_, App>, at: Pos2) {
    for pressed in [true, false] {
        harness.event(Event::PointerMoved(at));
        harness.event(Event::PointerButton {
            pos: at,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        });
        // Several steps would make it a long press.
        harness.step();
    }
    harness.run();
}

fn camera(harness: &Harness<'_, App>) -> Camera {
    *harness.state().camera().expect("a scan is open")
}

#[test]
fn places_a_named_pin_on_a_wall() {
    let _turn = take_turns();
    let mut harness = harness([900.0, 600.0]);
    harness.run();
    harness.snapshot("room");

    harness.get_by_label("Add pin").click();
    harness.run();
    harness.get_by_label("Choose a point on a surface.");
    click(&mut harness, pos2(450.0, 330.0));
    harness.get_by_label("Name this pin");

    // An empty name is refused and the dialog stays open.
    harness.get_by_label("Save").click();
    harness.run();
    harness.get_by_label("Give the pin a name.");

    harness.event(Event::Text("Fenêtre".into()));
    harness.run();
    harness.snapshot("name_dialog");
    harness.key_press(Key::Enter);
    harness.run();

    assert!(harness.query_by_label("Name this pin").is_none());
    let pin = harness.state().pins().unwrap().as_slice()[0].clone();
    assert_eq!(pin.name, "Fenêtre");
    // The far wall is at z = 3.
    assert!((pin.position.z - 3.0).abs() < 0.02, "{:?}", pin.position);
    // The click was in the middle column, where the camera points at x = 2.13.
    assert!((pin.position.x - 2.13).abs() < 0.02, "{:?}", pin.position);
    harness.snapshot("pin");
}

#[test]
fn refuses_a_pin_in_empty_space() {
    let _turn = take_turns();
    let mut harness = harness([900.0, 600.0]);
    harness.run();
    // The room has no ceiling, so looking up shows nothing.
    harness.drag_at(pos2(450.0, 200.0));
    for step in 1..=20_u8 {
        harness.hover_at(pos2(450.0, 200.0 + f32::from(step) * 19.0));
        harness.step();
    }
    harness.drop_at(pos2(450.0, 580.0));
    harness.run();
    harness.get_by_label("Add pin").click();
    harness.run();
    click(&mut harness, pos2(450.0, 100.0));
    harness.get_by_label("There is no surface there.");
    assert!(harness.query_by_label("Name this pin").is_none());
    assert!(harness.state().pins().unwrap().as_slice().is_empty());
}

#[test]
fn keyboard_and_mouse_move_the_camera_and_home_returns() {
    let _turn = take_turns();
    let mut harness = harness([900.0, 600.0]);
    harness.run();
    let start = camera(&harness);

    harness.key_down(Key::W);
    harness.run_steps(10);
    harness.key_up(Key::W);
    harness.run();
    let walked = camera(&harness);
    let forward = (walked.position - start.position).dot(start.forward());
    assert!(forward > 0.05, "{forward}");

    harness.drag_at(pos2(450.0, 300.0));
    harness.run_steps(2);
    harness.hover_at(pos2(350.0, 300.0));
    harness.run_steps(2);
    harness.drop_at(pos2(350.0, 300.0));
    harness.run();
    let turned = camera(&harness);
    // Pulling the scene to the left turns the view to the right.
    assert!(turned.forward().dot(start.right()) > 0.05);
    assert_eq!(turned.position, walked.position);

    harness.get_by_label("Home").click();
    harness.run();
    assert_eq!(camera(&harness), start);
}

fn touch(harness: &mut Harness<'_, App>, finger: u64, phase: TouchPhase, at: Pos2) {
    // What egui-winit sends: every finger as a touch, and the first one also
    // as a pointer.
    harness.event(Event::Touch {
        device_id: TouchDeviceId(0),
        id: TouchId(finger),
        phase,
        pos: at,
        force: None,
    });
    if finger == 0 {
        match phase {
            TouchPhase::Start | TouchPhase::End => {
                harness.event(Event::PointerMoved(at));
                harness.event(Event::PointerButton {
                    pos: at,
                    button: PointerButton::Primary,
                    pressed: phase == TouchPhase::Start,
                    modifiers: Modifiers::NONE,
                });
            }
            _ => harness.event(Event::PointerMoved(at)),
        }
        if phase == TouchPhase::End {
            harness.event(Event::PointerGone);
        }
    }
}

#[test]
fn one_finger_looks_and_two_fingers_move() {
    let _turn = take_turns();
    let mut harness = harness([393.0, 800.0]);
    harness.run();
    harness.snapshot("phone");
    let start = camera(&harness);

    touch(&mut harness, 0, TouchPhase::Start, pos2(200.0, 400.0));
    harness.step();
    for step in 1..=5_u8 {
        let at = pos2(200.0 - f32::from(step) * 20.0, 400.0);
        touch(&mut harness, 0, TouchPhase::Move, at);
        harness.step();
    }
    touch(&mut harness, 0, TouchPhase::End, pos2(100.0, 400.0));
    harness.run();
    let looked = camera(&harness);
    assert!(looked.forward().dot(start.right()) > 0.05);
    assert_eq!(looked.position, start.position);

    // Two fingers that spread apart move forward without turning.
    touch(&mut harness, 0, TouchPhase::Start, pos2(180.0, 400.0));
    touch(&mut harness, 1, TouchPhase::Start, pos2(220.0, 400.0));
    harness.step();
    for step in 1..=5_u8 {
        let spread = f32::from(step) * 10.0;
        touch(
            &mut harness,
            0,
            TouchPhase::Move,
            pos2(180.0 - spread, 400.0),
        );
        touch(
            &mut harness,
            1,
            TouchPhase::Move,
            pos2(220.0 + spread, 400.0),
        );
        harness.step();
    }
    touch(&mut harness, 1, TouchPhase::End, pos2(270.0, 400.0));
    touch(&mut harness, 0, TouchPhase::End, pos2(130.0, 400.0));
    harness.run();
    let moved = camera(&harness);
    assert!((moved.position - looked.position).dot(looked.forward()) > 0.2);
    assert!(moved.forward().distance(looked.forward()) < 0.02);
}
