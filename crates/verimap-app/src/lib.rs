//! The shared VeriMap app: look around a 3D scan and place named pins.
//!
//! Windows starts it from `main.rs`, Android from `android/native`.
#![forbid(unsafe_code)]

pub mod app;
pub mod bench;
pub mod camera;
mod controls;
pub mod keyboard;
mod order;
pub mod pick;
pub mod pins;
pub mod scan;
pub mod viewport;

use std::sync::Arc;

use eframe::egui_wgpu::{SurfaceConfig, WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};

/// Graphics setup shared by both platforms. `unlimited` draws as fast as
/// possible instead of waiting for the screen, for measurements.
pub fn graphics(unlimited: bool) -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.device_descriptor = Arc::new(viewport::device_descriptor);
    WgpuConfiguration {
        wgpu_setup: WgpuSetup::CreateNew(setup),
        surface: SurfaceConfig {
            present_mode: if unlimited {
                wgpu::PresentMode::AutoNoVsync
            } else {
                wgpu::PresentMode::AutoVsync
            },
            // One frame of extra delay lets the processor and the graphics
            // chip work at the same time, which phones need.
            desired_maximum_frame_latency: Some(2),
        },
        ..Default::default()
    }
}
