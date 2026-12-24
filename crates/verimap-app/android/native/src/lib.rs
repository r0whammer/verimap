//! Starts the shared app from an Android activity.
//!
//! This crate holds the only `unsafe` of the app: exporting `android_main`
//! under the name the activity looks for.
#![cfg(target_os = "android")]

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use eframe::NativeOptions;
use verimap_app::{
    app::{App, Launch},
    bench::BenchRequest,
    graphics,
    keyboard::{KeyboardBridge, SoftKeyboard},
};
use winit::platform::android::activity::{
    AndroidApp,
    input::{TextInputState, TextSpan},
};

/// Called by the activity on its own thread.
// SAFETY: the name is unique in this library, and the signature is the one
// the android-activity crate documents.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    let started = Instant::now();
    android_logger::init_once(
        android_logger::Config::default()
            .with_tag("verimap")
            .with_max_level(log::LevelFilter::Info),
    );
    // Readable over USB, and by this app without asking for a permission.
    let folder = app
        .external_data_path()
        .map(|path| path.join("scans"))
        .unwrap_or_default();
    if let Err(error) = std::fs::create_dir_all(&folder) {
        log::error!("The scan folder is not available: {error}");
    }
    let bench = bench_request(&folder);
    let options = NativeOptions {
        android_app: Some(app.clone()),
        wgpu_options: graphics(bench.is_some()),
        ..Default::default()
    };
    let launch = Launch {
        folder,
        scan: None,
        bench,
        keyboard: KeyboardBridge::new(Box::new(Ime(app))),
        started,
        patience: Duration::ZERO,
    };
    let result = eframe::run_native(
        "VeriMap",
        options,
        Box::new(|context| Ok(Box::new(App::new(context, launch)))),
    );
    if let Err(error) = result {
        log::error!("{error}");
    }
}

/// A measurement asked for over USB. It runs once.
fn bench_request(folder: &std::path::Path) -> Option<(BenchRequest, PathBuf)> {
    let path = folder.join("bench.json");
    let text = std::fs::read_to_string(&path).ok()?;
    if let Err(error) = std::fs::remove_file(&path) {
        log::error!("{error}");
    }
    match serde_json::from_str(&text) {
        Ok(request) => Some((request, folder.join("bench.result.json"))),
        Err(error) => {
            log::error!("bench.json: {error}");
            None
        }
    }
}

/// The keyboard's text, kept by the activity.
struct Ime(AndroidApp);

impl SoftKeyboard for Ime {
    fn text(&self) -> String {
        self.0.text_input_state().text
    }

    fn set_text(&self, text: &str) {
        let end = text.encode_utf16().count();
        self.0.set_text_input_state(TextInputState {
            text: text.to_owned(),
            selection: TextSpan { start: end, end },
            compose_region: None,
        });
    }
}
