//! egui prototype of the simple app: the same screens as the Slint one
//! (live conversation, model download, text in many scripts, close guard),
//! with the same fake data from spike-common.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, FontData, FontFamily, FontId, RichText};
use eframe::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use spike_common::{
    default_file_name, fake_progress, font_for, human_size, models, save_png, script_samples, Feed, Line, ModelRow,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(PartialEq, Clone, Copy)]
enum Tab {
    Conversation,
    Models,
    Text,
}

/// `SPIKE_SHOT=<dir>`: PNGs of the screens, then quit.
/// `SPIKE_BENCH=1`: timings into spike-bench-egui.txt.
enum Script {
    Shot { dir: PathBuf, step: u32, next: Instant, got: Arc<Mutex<Vec<(String, Arc<egui::ColorImage>)>>> },
    Bench { step: u32, at: Instant, t0: Instant, frames: Vec<f32>, report: String },
}

struct App {
    started: Instant,
    frame_no: u64,
    note: String,
    feed: Feed,
    lines: Vec<Line>,
    translating: bool,
    last_tick: Instant,
    show_theirs: bool,
    both: bool,
    tab: Tab,
    models: Vec<ModelRow>,
    total: u64,
    download: Option<Instant>,
    samples: Vec<(&'static str, &'static str)>,
    fix_text: bool,
    ask_close: bool,
    closing: bool,
    bulk_t0: Option<Instant>,
    script: Option<Script>,
    /// Measured row heights for the visible-rows-only list (0 = not yet).
    heights: Vec<f32>,
    heights_key: (f32, bool),
    /// SPIKE_EGUI_ALL=1: lay out every row every frame (the naive list).
    all_rows: bool,
    /// SPIKE_EGUI_CJK=1: named "zh"/"ja"/"ko" families loaded (47 MB of files read whole).
    cjk_fonts: bool,
}

/// Fonts for Han text chosen by language (see `font_for`), as named families
/// "zh", "ja", "ko". Everything else comes from egui's fonts plus the system
/// font fallback (eframe's `system_fonts` feature).
fn add_language_fonts(ctx: &egui::Context) {
    for (name, file, family) in [("yahei", "msyh.ttc", "zh"), ("yugothic", "YuGothM.ttc", "ja"), ("malgun", "malgun.ttf", "ko")] {
        let path = PathBuf::from(r"C:\Windows\Fonts").join(file);
        if let Ok(bytes) = std::fs::read(&path) {
            ctx.add_font(FontInsert {
                name: name.into(),
                data: FontData::from_owned(bytes),
                families: vec![InsertFontFamily { family: FontFamily::Name(family.into()), priority: FontPriority::Highest }],
            });
        }
    }
}

fn family_for(language: &str) -> FontFamily {
    match font_for(language) {
        "Microsoft YaHei UI" => FontFamily::Name("zh".into()),
        "Yu Gothic UI" => FontFamily::Name("ja".into()),
        "Malgun Gothic" => FontFamily::Name("ko".into()),
        _ => FontFamily::Proportional,
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, started: Instant) -> Self {
        let cjk_fonts = std::env::var_os("SPIKE_EGUI_CJK").is_some();
        if cjk_fonts {
            add_language_fonts(&cc.egui_ctx);
        }
        cc.egui_ctx.global_style_mut(|s| {
            s.spacing.button_padding = egui::vec2(10.0, 6.0);
            s.spacing.item_spacing = egui::vec2(8.0, 6.0);
            for (style, size) in [(egui::TextStyle::Body, 14.0), (egui::TextStyle::Button, 14.0)] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = size;
                }
            }
        });
        let models = models();
        let total = models.iter().map(|m| m.bytes).sum();
        let script = if let Some(dir) = std::env::var_os("SPIKE_SHOT") {
            Some(Script::Shot { dir: dir.into(), step: 0, next: Instant::now() + Duration::from_millis(800), got: Arc::default() })
        } else if std::env::var_os("SPIKE_BENCH").is_some() {
            let now = Instant::now();
            Some(Script::Bench { step: 0, at: now + Duration::from_millis(1500), t0: now, frames: Vec::new(), report: String::new() })
        } else {
            None
        };
        let mut app = App {
            started,
            frame_no: 0,
            note: String::new(),
            feed: Feed::new(),
            lines: Vec::new(),
            translating: false,
            last_tick: Instant::now(),
            show_theirs: false,
            both: false,
            tab: Tab::Conversation,
            models,
            total,
            download: None,
            samples: script_samples(),
            fix_text: true,
            ask_close: false,
            closing: false,
            bulk_t0: None,
            script,
            heights: Vec::new(),
            heights_key: (0.0, false),
            all_rows: std::env::var_os("SPIKE_EGUI_ALL").is_some(),
            cjk_fonts,
        };
        // For CPU sampling: SPIKE_BULK=<n> starts with n more lines,
        // SPIKE_LIVE=1 starts translating at once.
        if let Some(n) = std::env::var("SPIKE_BULK").ok().and_then(|v| v.parse().ok()) {
            app.feed.add_bulk(n);
        }
        app.translating = std::env::var_os("SPIKE_LIVE").is_some();
        app.apply();
        app
    }

    /// Copies what changed in the feed into `lines`.
    fn apply(&mut self) {
        let Some(c) = self.feed.take_changes() else { return };
        let from = if c.reset { 0 } else { c.from };
        self.lines.truncate(from);
        self.heights.truncate(from);
        self.lines.extend(c.lines);
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let label = if self.translating { "Stop translation" } else { "Start translation" };
            let mut b = egui::Button::new(RichText::new(label).size(15.0));
            if !self.translating {
                b = b.fill(Color32::from_rgb(0x2f, 0x6f, 0xde));
            }
            if ui.add(b).clicked() {
                self.translating = !self.translating;
                if !self.translating {
                    self.feed.stop();
                    self.apply();
                }
            }
            ui.label(RichText::new(if self.translating { "Translating · Russian ⇄ English" } else { "Stopped" }).size(15.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(&self.note).color(Color32::GRAY));
            });
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Conversation, "Conversation");
            ui.selectable_value(&mut self.tab, Tab::Models, "Models");
            ui.selectable_value(&mut self.tab, Tab::Text, "Text test");
        });
    }

    fn conversation(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Show in:");
            ui.selectable_value(&mut self.show_theirs, false, "My language (Russian)");
            ui.selectable_value(&mut self.show_theirs, true, "Their language (English)");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("+5,000 lines").clicked() {
                    self.bulk_t0 = Some(Instant::now());
                    self.feed.add_bulk(5000);
                    self.apply();
                }
                if ui.button("Clear").clicked() {
                    self.feed.clear();
                    self.apply();
                }
                if ui.button("Save…").clicked() {
                    let text = self.feed.to_text(self.show_theirs, self.both);
                    if let Some(path) =
                        rfd::FileDialog::new().set_file_name(default_file_name()).add_filter("Text", &["txt"]).save_file()
                    {
                        self.note = match std::fs::write(&path, text) {
                            Ok(()) => format!("saved {}", path.display()),
                            Err(e) => format!("not saved: {e}"),
                        };
                    }
                }
                if ui.button("Copy all").clicked() {
                    ui.ctx().copy_text(self.feed.to_text(self.show_theirs, self.both));
                    self.note = "copied".into();
                }
                ui.checkbox(&mut self.both, "Both languages");
            });
        });
        ui.add_space(4.0);
        let scroll = egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]);
        if self.all_rows {
            scroll.show(ui, |ui| {
                for line in &self.lines {
                    line_row(ui, line, self.show_theirs);
                }
            });
            return;
        }
        // Only the visible rows are laid out. Rows have different heights
        // (wrapping), so each row's height is measured when it is first
        // shown; rows not seen yet count as ESTIMATE.
        const ESTIMATE: f32 = 48.0;
        let key = (ui.available_width().round(), self.show_theirs);
        if key != self.heights_key {
            self.heights.clear();
            self.heights_key = key;
        }
        self.heights.resize(self.lines.len(), 0.0);
        let h = |x: f32| if x > 0.0 { x } else { ESTIMATE };
        let total: f32 = self.heights.iter().map(|&x| h(x)).sum();
        scroll.show_viewport(ui, |ui, viewport| {
            let origin = ui.max_rect().min;
            let width = ui.available_width();
            ui.set_min_height(total);
            let mut y = 0.0;
            let mut i = 0;
            while i < self.lines.len() && y + h(self.heights[i]) < viewport.min.y {
                y += h(self.heights[i]);
                i += 1;
            }
            while i < self.lines.len() && y < viewport.max.y {
                let rect = egui::Rect::from_min_size(origin + egui::vec2(0.0, y), egui::vec2(width, f32::INFINITY));
                let used = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| line_row(ui, &self.lines[i], self.show_theirs)).response.rect;
                self.heights[i] = used.height() + ui.spacing().item_spacing.y;
                y += self.heights[i];
                i += 1;
            }
        });
    }

    fn models_page(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new(format!(
            "Tolmachuk needs these models ({}). They stay on this computer.",
            human_size(self.total)
        ))
        .size(15.0));
        ui.add_space(6.0);
        let (current, fraction, overall) = match self.download {
            Some(t) => fake_progress(t.elapsed(), 6.0),
            None => (0, 0.0, 0.0),
        };
        for (i, m) in self.models.iter().enumerate() {
            egui::Frame::new()
                .stroke(egui::Stroke::new(1.0, Color32::from_gray(80)))
                .corner_radius(6)
                .inner_margin(10)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(330.0);
                            ui.label(RichText::new(m.role).size(12.0).color(Color32::GRAY));
                            ui.label(RichText::new(m.name).strong());
                            ui.label(RichText::new(m.languages).size(12.0));
                        });
                        ui.label(human_size(m.bytes));
                        ui.vertical(|ui| {
                            ui.set_width(300.0);
                            ui.hyperlink_to(m.license, m.license_url);
                            ui.hyperlink_to(m.source, m.source_url);
                        });
                        let p = if self.download.is_none() || i > current {
                            0.0
                        } else if i < current {
                            1.0
                        } else {
                            fraction
                        };
                        ui.add(egui::ProgressBar::new(p as f32).desired_width(150.0));
                    });
                });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Free disk space is shown here.").color(Color32::GRAY));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let busy = self.download.is_some_and(|_| overall < 1.0);
                if ui.add_enabled(!busy, egui::Button::new(if busy { "Downloading…" } else { "Download" })).clicked() {
                    self.download = Some(Instant::now());
                }
                ui.add(egui::ProgressBar::new(overall as f32).desired_width(220.0));
            });
        });
    }

    fn text_page(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("samples").num_columns(2).spacing([16.0, 14.0]).show(ui, |ui| {
            for (language, text) in &self.samples {
                ui.label(RichText::new(*language).color(Color32::GRAY));
                let family = if self.fix_text && self.cjk_fonts { family_for(language) } else { FontFamily::Proportional };
                ui.label(RichText::new(*text).font(FontId::new(20.0, family)));
                ui.end_row();
            }
        });
    }

    fn close_guard(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().close_requested()) && self.translating && !self.closing {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask_close = true;
        }
        if !self.ask_close {
            return;
        }
        egui::Modal::new(egui::Id::unique("ask-close")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(RichText::new("Translation is still running").size(17.0).strong());
            ui.add_space(6.0);
            ui.label(
                "If you close the window, translation keeps running in the background and uses about 2.1 GB of \
                 memory and some processor time.",
            );
            ui.add_space(10.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Cancel").clicked() {
                    self.ask_close = false;
                }
                if ui.button("Keep running").clicked() {
                    self.closing = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if ui.add(egui::Button::new("Stop translation and close").fill(Color32::from_rgb(0x2f, 0x6f, 0xde))).clicked() {
                    self.translating = false;
                    self.closing = true;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                }
            });
        });
    }

    fn run_script(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(mut script) = self.script.take() else { return };
        ctx.request_repaint();
        let now = Instant::now();
        let mut done = false;
        match &mut script {
            Script::Shot { dir, step, next, got } => {
                for (name, img) in got.lock().unwrap().drain(..) {
                    let rgba: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
                    save_png(&dir.join(name), img.width() as u32, img.height() as u32, &rgba);
                }
                if now < *next {
                    self.script = Some(script);
                    return;
                }
                *next = now + Duration::from_millis(400);
                let snap = |name: &str| {
                    let got = got.clone();
                    let name = name.to_string();
                    ctx.request_screenshot(move |img| got.lock().unwrap().push((name, img)));
                };
                match *step {
                    0 => snap("egui-conversation.png"),
                    1 => {
                        self.fix_text = false;
                        self.tab = Tab::Text;
                    }
                    2 => snap("egui-text-default.png"),
                    3 => self.fix_text = true,
                    4 => snap("egui-text-fixed.png"),
                    5 => self.tab = Tab::Models,
                    6 => snap("egui-models.png"),
                    7 => {}
                    _ => {
                        self.closing = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                *step += 1;
            }
            Script::Bench { step, at, t0, frames, report } => {
                // cpu_usage: seconds spent on the previous frame (ui + paint).
                let last = frame.info().cpu_usage.unwrap_or(0.0) * 1000.0;
                match *step {
                    0 => {
                        if self.frame_no == 2 {
                            report.push_str(&format!("first_frame_ms={}\n", self.started.elapsed().as_millis()));
                        }
                        if now >= *at {
                            *t0 = now;
                            self.feed.add_bulk(5000);
                            self.apply();
                            report.push_str(&format!("lines={}\n", self.lines.len()));
                            *step = 1;
                        }
                    }
                    1 => {
                        report.push_str(&format!(
                            "add_5000_frame_cpu_ms={last:.1}\nadd_5000_to_next_frame_ms={}\n",
                            t0.elapsed().as_millis()
                        ));
                        frames.clear();
                        *step = 2;
                    }
                    2 => {
                        frames.push(last);
                        if frames.len() == 60 {
                            let avg = frames.iter().sum::<f32>() / frames.len() as f32;
                            report.push_str(&format!("steady_frame_cpu_ms_5000_lines={avg:.1}\n"));
                            *t0 = now;
                            self.show_theirs = true;
                            *step = 3;
                        }
                    }
                    3 => {
                        report.push_str(&format!(
                            "toggle_language_frame_cpu_ms={last:.1}\ntoggle_language_to_next_frame_ms={}\n",
                            t0.elapsed().as_millis()
                        ));
                        let _ = std::fs::write("spike-bench-egui.txt", report.as_str());
                        done = true;
                    }
                    _ => {}
                }
            }
        }
        if !done {
            self.script = Some(script);
        }
    }
}

fn chip(ui: &mut egui::Ui, me: bool) {
    let (text, color) = if me { ("Me", Color32::from_rgb(0x2f, 0x6f, 0xde)) } else { ("Them", Color32::from_rgb(0x2e, 0x9d, 0x63)) };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(52.0, 22.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 11.0, color);
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, FontId::proportional(12.0), Color32::WHITE);
}

fn line_row(ui: &mut egui::Ui, line: &Line, show_theirs: bool) {
    let bg = if line.me { Color32::from_rgba_unmultiplied(0x2f, 0x6f, 0xde, 0x18) } else { Color32::from_rgba_unmultiplied(0x2e, 0x9d, 0x63, 0x18) };
    egui::Frame::new().fill(bg).corner_radius(6).inner_margin(8).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_top(|ui| {
            chip(ui, line.me);
            ui.add_sized([58.0, 18.0], egui::Label::new(RichText::new(&line.time).size(12.0).color(Color32::GRAY)));
            ui.vertical(|ui| {
                let (text, grey) = line.display(show_theirs);
                let color = if grey { Color32::from_gray(150) } else { ui.visuals().strong_text_color() };
                ui.add(egui::Label::new(RichText::new(text).size(15.0).color(color)).wrap());
                if !line.spoken {
                    ui.label(RichText::new("not spoken: translation fell behind").size(11.0).color(Color32::from_rgb(0xc0, 0x8a, 0x1e)));
                }
            });
        });
    });
    ui.add_space(2.0);
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.frame_no += 1;
        if self.frame_no == 1 {
            self.note = format!("ready in {} ms", self.started.elapsed().as_millis());
        }
        let ctx = ui.ctx().clone();
        if self.translating && self.last_tick.elapsed() >= Duration::from_millis(100) {
            self.feed.tick(Instant::now());
            self.last_tick = Instant::now();
            self.apply();
        }
        if self.translating || self.download.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
        if let Some(t0) = self.bulk_t0.take() {
            self.note = format!("{} lines; added in {} ms", self.lines.len(), t0.elapsed().as_millis());
        }
        self.run_script(&ctx, frame);

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(6.0);
            self.top_bar(ui);
        });
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Conversation => self.conversation(ui),
            Tab::Models => self.models_page(ui),
            Tab::Text => self.text_page(ui),
        });
        self.close_guard(&ctx);
    }
}

fn main() -> eframe::Result {
    let started = Instant::now();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Tolmachuk (egui prototype)").with_inner_size([980.0, 680.0]),
        ..Default::default()
    };
    eframe::run_native("tolmachuk-egui-spike", options, Box::new(move |cc| Ok(Box::new(App::new(cc, started)))))
}
