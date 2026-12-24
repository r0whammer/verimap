//! The app on a PC: `verimap-app [folder or scan.ply] [--bench request.json]`.
#![forbid(unsafe_code)]
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    path::PathBuf,
    process::ExitCode,
    time::{Duration, Instant},
};

use verimap_app::{
    app::{App, Launch},
    bench::BenchRequest,
    graphics,
    keyboard::KeyboardBridge,
};

fn main() -> ExitCode {
    let started = Instant::now();
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,verimap_app=info"),
    )
    .init();
    let launch = match launch(std::env::args().skip(1), started) {
        Ok(launch) => launch,
        Err(problem) => {
            log::error!("{problem}");
            return ExitCode::FAILURE;
        }
    };
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default().with_inner_size([1280.0, 800.0]),
        wgpu_options: graphics(launch.bench.is_some()),
        ..Default::default()
    };
    let result = eframe::run_native(
        "VeriMap",
        options,
        Box::new(|context| Ok(Box::new(App::new(context, launch)))),
    );
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            log::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn launch(mut arguments: impl Iterator<Item = String>, started: Instant) -> Result<Launch, String> {
    let mut place = None;
    let mut bench = None;
    while let Some(argument) = arguments.next() {
        if argument == "--bench" {
            let path = PathBuf::from(arguments.next().ok_or("--bench needs a file")?);
            let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
            let request: BenchRequest =
                serde_json::from_str(&text).map_err(|error| error.to_string())?;
            bench = Some((request, path.with_extension("result.json")));
        } else {
            place = Some(PathBuf::from(argument));
        }
    }
    let place = place.unwrap_or_else(|| PathBuf::from("."));
    let (folder, scan) = if place.is_dir() {
        (place, None)
    } else {
        let folder = place.parent().map(PathBuf::from).unwrap_or_default();
        (folder, Some(place))
    };
    Ok(Launch {
        folder,
        scan,
        bench,
        keyboard: KeyboardBridge::default(),
        started,
        patience: Duration::ZERO,
    })
}
