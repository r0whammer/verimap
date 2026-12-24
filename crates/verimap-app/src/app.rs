//! The interface, shared by the PC and the phone.

use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

use eframe::{
    egui::{self, Align2, Color32, FontId, Id, Key, Modal, Panel, Rect, RichText, Sense},
    egui_wgpu::RenderState,
};
use glam::{UVec2, Vec2, Vec3};

use crate::{
    bench::{Bench, BenchReport, BenchRequest},
    camera::Camera,
    controls::{self, DragMode},
    keyboard::KeyboardBridge,
    pick,
    pins::Pins,
    scan::{Scan, ScanError},
    viewport::{Quality, Viewport},
};

/// How the app was started.
pub struct Launch {
    /// Folder whose scans are offered.
    pub folder: PathBuf,
    /// Scan to open at once.
    pub scan: Option<PathBuf>,
    /// Run a speed measurement, save the result here and close.
    pub bench: Option<(BenchRequest, PathBuf)>,
    /// On-screen keyboard, on devices that need one.
    pub keyboard: KeyboardBridge,
    /// When the app started.
    pub started: Instant,
    /// How long a picture may wait for its exact drawing order. Zero keeps the
    /// app fluent. Tests wait, so that every run draws the same.
    pub patience: Duration,
}

/// The app.
pub struct App {
    launch: Launch,
    graphics: Option<RenderState>,
    scans: Vec<PathBuf>,
    loading: Option<Loading>,
    room: Option<Room>,
    bench: Option<Bench>,
    message: Option<String>,
    drag: DragMode,
    quality: Quality,
    placing: bool,
    naming: Option<Naming>,
    start_seconds: Option<f64>,
    frame_ms: f32,
}

struct Loading {
    name: String,
    done: Receiver<Result<Room, ScanError>>,
}

/// Redraws the interface when work in the background ends.
struct Wake(egui::Context);

impl Drop for Wake {
    fn drop(&mut self) {
        self.0.request_repaint();
    }
}

/// An open scan.
struct Room {
    scan: Scan,
    viewport: Viewport,
    camera: Camera,
    pins: Pins,
}

/// The dialog for a new pin.
struct Naming {
    position: Vec3,
    name: String,
    problem: Option<String>,
    focused: bool,
}

impl App {
    /// Set up the interface and start opening the first scan.
    pub fn new(context: &eframe::CreationContext<'_>, launch: Launch) -> Self {
        style(&context.egui_ctx);
        let mut app = Self {
            graphics: context.wgpu_render_state.clone(),
            scans: Vec::new(),
            loading: None,
            room: None,
            bench: None,
            message: None,
            drag: DragMode::Look,
            quality: Quality::for_device(),
            placing: false,
            naming: None,
            start_seconds: None,
            frame_ms: 0.0,
            launch,
        };
        app.list_scans();
        let first = match &app.launch.bench {
            Some((request, _)) => Some(app.launch.folder.join(&request.scan)),
            None => app.launch.scan.clone(),
        };
        if let Some(path) = first {
            app.open(&path, &context.egui_ctx);
        }
        app
    }

    /// Show an already loaded scan. Used by tests and generated scans.
    pub fn show_scan(&mut self, scan: Scan, ctx: &egui::Context) {
        let Some(graphics) = &self.graphics else {
            self.message = Some("No usable graphics chip was found.".into());
            return;
        };
        match Room::new(&graphics.device, scan, ctx) {
            Ok(room) => self.enter(room),
            Err(error) => self.message = Some(error.to_string()),
        }
    }

    /// The pins of the open scan.
    pub fn pins(&self) -> Option<&Pins> {
        self.room.as_ref().map(|room| &room.pins)
    }

    /// The camera of the open scan.
    pub fn camera(&self) -> Option<&Camera> {
        self.room.as_ref().map(|room| &room.camera)
    }

    fn list_scans(&mut self) {
        let Ok(entries) = std::fs::read_dir(&self.launch.folder) else {
            self.scans.clear();
            return;
        };
        self.scans = entries
            .filter_map(|entry| Some(entry.ok()?.path()))
            .filter(|path| path.extension().is_some_and(|kind| kind == "ply"))
            .take(200)
            .collect();
        self.scans.sort();
    }

    fn open(&mut self, path: &Path, ctx: &egui::Context) {
        let Some(graphics) = self.graphics.clone() else {
            self.message = Some("No usable graphics chip was found.".into());
            return;
        };
        let (send, done) = channel();
        let (path, ctx) = (path.to_owned(), ctx.clone());
        self.loading = Some(Loading {
            name: title(&path),
            done,
        });
        self.message = None;
        std::thread::spawn(move || {
            // Dropped after `send`, also when the graphics library panics.
            let wake = Wake(ctx);
            let send = send;
            let room =
                Scan::open(&path).and_then(|scan| Room::new(&graphics.device, scan, &wake.0));
            // The app may have closed or moved on. Then nobody listens.
            let _ = send.send(room);
        });
    }

    fn finish_loading(&mut self) {
        let Some(loading) = &self.loading else { return };
        match loading.done.try_recv() {
            Ok(Ok(room)) => self.enter(room),
            Ok(Err(error)) => {
                log::error!("{}: {error}", loading.name);
                self.message = Some(error.to_string());
                self.loading = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.message = Some("Opening the scan stopped unexpectedly.".into());
                self.loading = None;
            }
        }
    }

    fn enter(&mut self, room: Room) {
        if let Some((request, _)) = &self.launch.bench {
            self.quality.resolution = request.resolution.unwrap_or(self.quality.resolution);
            self.quality.shading = request.shading.unwrap_or(self.quality.shading);
            self.quality.reach = request.reach.unwrap_or(self.quality.reach);
            self.bench = Some(Bench::new(request.clone(), room.camera));
        }
        self.loading = None;
        self.placing = false;
        self.naming = None;
        self.message = None;
        self.room = Some(room);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let mut chosen = None;
        let mut opened = false;
        ui.horizontal_wrapped(|ui| {
            let menu = ui.menu_button("Open", |ui| {
                if self.scans.is_empty() {
                    ui.label(format!("No .ply scans in {}", self.launch.folder.display()));
                }
                for path in &self.scans {
                    if ui.button(title(path)).clicked() {
                        chosen = Some(path.clone());
                    }
                }
            });
            opened = menu.response.clicked();
            if let Some(room) = &mut self.room {
                if ui
                    .selectable_label(self.placing, "Add pin")
                    .on_hover_text("Then click a surface")
                    .clicked()
                {
                    self.placing = !self.placing;
                }
                ui.selectable_value(&mut self.drag, DragMode::Look, "Look");
                ui.selectable_value(&mut self.drag, DragMode::Orbit, "Orbit");
                if ui.button("Home").clicked() {
                    room.camera = room.scan.start;
                }
                ui.menu_button(format!("Pins ({})", room.pins.as_slice().len()), |ui| {
                    pin_list(ui, room);
                });
                ui.menu_button("Quality", |ui| {
                    quality_controls(ui, &mut self.quality);
                    ui.separator();
                    ui.label(format!("{} splats", room.scan.splats.len()));
                    if room.scan.left_out > 0 {
                        ui.label(format!("{} unreadable left out", room.scan.left_out));
                    }
                    ui.label(format!("{:.0} frames per second", 1000.0 / self.frame_ms));
                });
            }
        });
        if opened {
            self.list_scans();
        }
        if let Some(path) = chosen {
            self.open(&path, &ctx);
        }
    }

    /// A line over the picture. It must not move the picture, or a pin would
    /// seem to land beside the finger.
    fn hint(&self, ctx: &egui::Context, view: Rect) {
        let text = if let Some(loading) = &self.loading {
            format!("Opening {}...", loading.name)
        } else if self.placing {
            "Choose a point on a surface.".into()
        } else if let Some(message) = &self.message {
            message.clone()
        } else {
            return;
        };
        egui::Area::new(Id::unique("hint"))
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(view.center_top() + egui::vec2(0.0, 12.0))
            .interactable(false)
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| ui.label(text));
            });
    }

    fn view(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        self.hint(ui.ctx(), rect);
        let response = ui.interact(rect, Id::unique("3d view"), Sense::click_and_drag());
        let (Some(graphics), Some(room)) = (&self.graphics, &mut self.room) else {
            if self.loading.is_none() && self.message.is_none() {
                ui.centered_and_justified(|ui| ui.label("Choose Open to look at a scan."));
            }
            return;
        };

        if let Some(bench) = &mut self.bench {
            match bench.frame(Instant::now(), room.viewport.orders()) {
                Some(camera) => room.camera = camera,
                None => {
                    self.finish_bench(ui.ctx(), rect);
                    return;
                }
            }
            ui.request_repaint();
        } else if self.naming.is_none() {
            let typing = ui.ctx().egui_wants_keyboard_input();
            let motion = controls::motion(ui, &response, &room.camera, self.drag, typing);
            if !motion.is_still() {
                room.camera.apply(motion);
                ui.request_repaint();
            }
        }

        let pixels = pixel_size(ui.ctx(), rect);
        let picture = room.viewport.picture(
            graphics,
            &room.camera,
            self.quality,
            pixels,
            self.launch.patience,
        );
        if let Some(picture) = picture {
            let whole = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
            ui.painter().image(picture, rect, whole, Color32::WHITE);
            self.start_seconds
                .get_or_insert_with(|| self.launch.started.elapsed().as_secs_f64());
        }

        let aspect = rect.width() / rect.height().max(1.0);
        for pin in room.pins.as_slice() {
            if let Some(at) = room.camera.project(pin.position, aspect) {
                draw_pin(ui, rect.lerp_inside(egui::vec2(at.x, at.y)), &pin.name);
            }
        }

        if self.placing
            && response.clicked()
            && let Some(at) = response.interact_pointer_pos()
        {
            let inside = (at - rect.min) / rect.size();
            let ray = room.camera.ray(Vec2::new(inside.x, inside.y), aspect);
            match pick::surface(&room.scan.splats, ray, room.camera.scale() * 0.005) {
                Some(position) => {
                    self.placing = false;
                    self.message = None;
                    self.naming = Some(Naming {
                        position,
                        name: String::new(),
                        problem: None,
                        focused: false,
                    });
                }
                None => {
                    self.placing = false;
                    self.message = Some("There is no surface there.".into());
                }
            }
        }
    }

    fn name_dialog(&mut self, ctx: &egui::Context) {
        let (Some(naming), Some(room)) = (&mut self.naming, &mut self.room) else {
            return;
        };
        let mut close = false;
        let dialog = Modal::new(Id::unique("name pin")).show(ctx, |ui| {
            ui.set_width(260.0);
            ui.heading("Name this pin");
            let label = ui.label("Name");
            let field = ui
                .add(
                    egui::TextEdit::singleline(&mut naming.name)
                        .desired_width(f32::INFINITY)
                        .align(Align2::LEFT_CENTER),
                )
                .labelled_by(label.id);
            if !naming.focused {
                field.request_focus();
                naming.focused = true;
            }
            if let Some(problem) = &naming.problem {
                ui.colored_label(ui.visuals().error_fg_color, problem);
            }
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() || enter {
                    match room.pins.add(&naming.name, naming.position) {
                        Ok(()) => close = true,
                        Err(error) => {
                            naming.problem = Some(error.to_string());
                            field.request_focus();
                        }
                    }
                }
                close |= ui.button("Cancel").clicked();
            });
        });
        if close || dialog.should_close() {
            self.naming = None;
        }
    }

    fn finish_bench(&mut self, ctx: &egui::Context, rect: Rect) {
        let (Some(bench), Some(room), Some(graphics)) =
            (self.bench.take(), &self.room, &self.graphics)
        else {
            return;
        };
        let info = graphics.adapter.get_info();
        let pixels = pixel_size(ctx, rect).as_vec2() * self.quality.resolution;
        let report = bench.finish(BenchReport {
            scan: bench.request.scan.clone(),
            splats: room.scan.splats.len(),
            picture: pixels.round().as_uvec2().to_array(),
            graphics: format!("{} ({:?})", info.name, info.backend),
            start_seconds: self.start_seconds.unwrap_or_default(),
            seconds: 0.0,
            frames: 0,
            fps: 0.0,
            frame_ms: [0.0; 3],
            fps_by_half_minute: Vec::new(),
            orders_per_second: 0.0,
        });
        match serde_json::to_string(&report) {
            Ok(text) => {
                log::info!("bench {text}");
                if let Some((_, path)) = &self.launch.bench
                    && let Err(error) = std::fs::write(path, text)
                {
                    log::error!("The result was not saved: {error}");
                }
            }
            Err(error) => log::error!("The result was not saved: {error}"),
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl Room {
    fn new(
        device: &eframe::wgpu::Device,
        scan: Scan,
        ctx: &egui::Context,
    ) -> Result<Self, ScanError> {
        let ctx = ctx.clone();
        Ok(Self {
            viewport: Viewport::new(device, &scan, move || ctx.request_repaint())?,
            camera: scan.start,
            pins: Pins::default(),
            scan,
        })
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let field = self
            .naming
            .as_ref()
            .filter(|_| ctx.text_edit_focused())
            .map(|naming| naming.name.as_str());
        input.events.extend(self.launch.keyboard.poll(field));
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let elapsed = ctx.input(|input| input.stable_dt) * 1000.0;
        self.frame_ms = if self.frame_ms > 0.0 {
            self.frame_ms * 0.9 + elapsed * 0.1
        } else {
            elapsed.max(0.1)
        };
        self.finish_loading();
        let dropped = ctx.input(|input| {
            let file = input.raw.dropped_files.first()?;
            Some(file.path().to_owned())
        });
        if let Some(path) = dropped {
            self.open(&path, &ctx);
        }

        Panel::top("tools").show(ui, |ui| self.top_bar(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(Color32::BLACK))
            .show(ui, |ui| self.view(ui));
        self.name_dialog(&ctx);
    }
}

fn pixel_size(ctx: &egui::Context, rect: Rect) -> UVec2 {
    let size = rect.size() * ctx.pixels_per_point();
    Vec2::new(size.x, size.y).round().as_uvec2().max(UVec2::ONE)
}

fn title(path: &Path) -> String {
    path.file_stem()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn pin_list(ui: &mut egui::Ui, room: &mut Room) {
    if room.pins.as_slice().is_empty() {
        ui.label("No pins yet.");
    }
    let mut remove = None;
    for (index, pin) in room.pins.as_slice().iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(&pin.name);
            if ui.button("Remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if let Some(index) = remove {
        room.pins.remove(index);
    }
}

fn quality_controls(ui: &mut egui::Ui, quality: &mut Quality) {
    ui.add(
        egui::Slider::new(&mut quality.resolution, 0.25..=1.0)
            .step_by(0.05)
            .text("Resolution"),
    );
    ui.add(egui::Slider::new(&mut quality.shading, 0..=3).text("Shading"));
    ui.add(
        egui::Slider::new(&mut quality.reach, 1.5..=3.0)
            .step_by(0.1)
            .text("Splat size"),
    );
}

fn draw_pin(ui: &egui::Ui, at: egui::Pos2, name: &str) {
    let painter = ui.painter();
    painter.circle(
        at,
        6.0,
        Color32::from_rgb(255, 196, 0),
        egui::Stroke::new(2.0, Color32::BLACK),
    );
    let text = painter.layout_no_wrap(
        RichText::new(name).text().to_owned(),
        FontId::proportional(15.0),
        Color32::WHITE,
    );
    let area = Align2::LEFT_CENTER.anchor_size(at + egui::vec2(14.0, 0.0), text.size());
    painter.rect_filled(area.expand(4.0), 4.0, Color32::from_black_alpha(200));
    painter.galley(area.min, text, Color32::WHITE);
}

fn style(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Dark);
    if cfg!(target_os = "android") {
        ctx.all_styles_mut(|style| {
            // 44 points is a comfortable size for a finger.
            style.spacing.interact_size.y = 44.0;
            style.spacing.button_padding = egui::vec2(12.0, 8.0);
        });
        // Fingers wobble more than a mouse while tapping.
        ctx.options_mut(|options| options.input_options.max_click_dist = 14.0);
    }
}
