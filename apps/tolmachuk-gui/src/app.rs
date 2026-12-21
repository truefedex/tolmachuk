use tolmachuk_client::daemon::{DaemonLink, LaunchOptions};
use tolmachuk_client::devices::{DeviceCatalog, DevicesView as View};
use eframe::egui::{self, Color32, RichText};
use std::collections::BTreeMap;
use std::path::PathBuf;
use tolmachuk_core::catalog::{check_language, engine_fits, Side};
use tolmachuk_core::config::{
    Chain, Config, EngineConfig, EngineRole, Endpoint, SessionConfig, MACOS_VIRTUAL_MIC_DEVICE, MACOS_VIRTUAL_SPEAKER_DEVICE,
};
use tolmachuk_core::control;
use tolmachuk_core::event::EventKind;
use tolmachuk_core::lang::Lang;

/// Implementations shipped in the open build. The daemon is the source of
/// truth (`tolmachukd engines`); any other kind can still be typed in by hand,
/// e.g. one added by a closed-source plugin crate.
fn known_kinds(role: EngineRole) -> &'static [&'static str] {
    match role {
        EngineRole::Asr => &["stub", "cloud"],
        EngineRole::Mt => &["stub", "llama", "cloud"],
        EngineRole::Ast => &["stub", "llama_ast"],
        EngineRole::Tts => &["stub", "cloud"],
        EngineRole::S2s => &["stub", "cloud"],
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Sessions,
    Engines,
    Live,
    General,
}

pub struct TolmachukApp {
    path: PathBuf,
    path_edit: String,
    cfg: Config,
    saved: Config,
    message: Option<(bool, String)>,
    tab: Tab,
    sel_session: usize,
    sel_engine: Option<String>,
    /// Raw TOML text of each engine's parameters while it is being edited.
    param_text: BTreeMap<String, String>,
    new_engine_id: String,
    new_engine_role: EngineRole,
    rename_engine: String,
    daemon: DaemonLink,
    devices: DeviceCatalog,
    /// The simple app manages this config (its `app.toml` reads back).
    managed: bool,
}

impl TolmachukApp {
    pub fn new(cc: &eframe::CreationContext<'_>, path: PathBuf) -> Self {
        let ctx = cc.egui_ctx.clone();
        let (cfg, message) = match Config::load(&path) {
            Ok(cfg) => (cfg, None),
            Err(e) if !path.exists() => (
                Config::example(),
                Some((true, format!("{} does not exist yet; showing the example config. Save to create it. ({e})", path.display()))),
            ),
            Err(e) => (Config::default(), Some((false, format!("{e:#}")))),
        };
        let repaint = ctx.clone();
        let daemon = DaemonLink::start(socket_for(&cfg), move || ctx.request_repaint());
        let managed = managed_by_app(&path, &cfg);
        Self {
            path_edit: path.display().to_string(),
            path,
            saved: if message.is_some() { Config::default() } else { cfg.clone() },
            cfg,
            message,
            tab: Tab::Sessions,
            sel_session: 0,
            sel_engine: None,
            param_text: BTreeMap::new(),
            new_engine_id: String::new(),
            new_engine_role: EngineRole::Mt,
            rename_engine: String::new(),
            daemon,
            devices: DeviceCatalog::new(move || repaint.request_repaint()),
            managed,
        }
    }

    fn dirty(&self) -> bool {
        self.cfg != self.saved
    }

    fn load(&mut self) {
        let path = PathBuf::from(self.path_edit.trim());
        match Config::load(&path) {
            Ok(cfg) => {
                self.path = path;
                self.saved = cfg.clone();
                self.cfg = cfg;
                self.param_text.clear();
                self.sel_session = 0;
                self.sel_engine = None;
                self.managed = managed_by_app(&self.path, &self.cfg);
                self.message = Some((true, format!("loaded {}", self.path.display())));
            }
            Err(e) => self.message = Some((false, format!("{e:#}"))),
        }
    }

    fn save(&mut self) -> bool {
        if let Err(e) = self.cfg.validate() {
            self.message = Some((false, format!("not saved: {e:#}")));
            return false;
        }
        self.path = PathBuf::from(self.path_edit.trim());
        match self.cfg.save(&self.path) {
            Ok(()) => {
                self.saved = self.cfg.clone();
                self.managed = managed_by_app(&self.path, &self.cfg);
                self.message = Some((true, format!("saved {}", self.path.display())));
                true
            }
            Err(e) => {
                self.message = Some((false, format!("{e:#}")));
                false
            }
        }
    }
}

/// Whether the simple app's `app.toml` beside `path` describes `cfg`.
fn managed_by_app(path: &std::path::Path, cfg: &Config) -> bool {
    let app = tolmachuk_client::settings::AppFile::load(&tolmachuk_client::settings::AppFile::path_beside(path)).ok().flatten();
    tolmachuk_client::settings::managed_by_app(app.as_ref(), cfg, tolmachuk_core::models::Catalogue::builtin())
}

fn socket_for(cfg: &Config) -> PathBuf {
    cfg.general.control_socket.clone().unwrap_or_else(control::default_socket_path)
}

impl eframe::App for TolmachukApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.daemon.set_socket(socket_for(&self.cfg));

        egui::Panel::top("top").show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("bottom").show(ui, |ui| self.bottom_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.tab {
            Tab::Sessions => self.sessions_tab(ui),
            Tab::Engines => self.engines_tab(ui),
            Tab::Live => self.live_tab(ui),
            Tab::General => self.general_tab(ui),
        });
    }
}

impl TolmachukApp {
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Config:");
            ui.add(egui::TextEdit::singleline(&mut self.path_edit).desired_width(360.0));
            if ui.button("Load").clicked() {
                self.load();
            }
            let save_label = if self.dirty() { "Save *" } else { "Save" };
            if ui.button(save_label).clicked() {
                self.save();
            }
            if ui.button("Reset to example").clicked() {
                self.cfg = Config::example();
                self.param_text.clear();
                self.sel_session = 0;
                self.sel_engine = None;
            }
        });
        ui.horizontal(|ui| {
            let (running, label, color) = {
                let v = self.daemon.view();
                match &v.status {
                    Some(s) => {
                        use tolmachuk_core::control::Phase;
                        let active = s.sessions.iter().filter(|x| x.running).count();
                        let amber = Color32::from_rgb(220, 160, 40);
                        let (label, color) = match &s.phase {
                            Phase::Starting { step, .. } => (format!("Daemon starting (pid {}): {step}…", s.pid), amber),
                            Phase::Stopping => (format!("Daemon stopping (pid {})", s.pid), amber),
                            Phase::Failed { error, hint } => (
                                format!(
                                    "Daemon failed: {error}{}",
                                    hint.as_ref().map(|h| format!(" — {}", h.text)).unwrap_or_default()
                                ),
                                Color32::from_rgb(210, 70, 60),
                            ),
                            Phase::Running => (
                                format!(
                                    "Daemon running (pid {}, v{}), {active} of {} sessions active",
                                    s.pid,
                                    s.version,
                                    s.sessions.len()
                                ),
                                Color32::from_rgb(60, 170, 90),
                            ),
                        };
                        (true, label, color)
                    }
                    None => match &v.exited {
                        Some(e) => (false, format!("Daemon not running ({e})"), Color32::GRAY),
                        None => (false, "Daemon not running".to_string(), Color32::GRAY),
                    },
                }
            };
            let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), 5.0, color);
            ui.label(label);
            if running {
                if ui.button("Stop").clicked() {
                    self.daemon.shutdown();
                }
            } else if ui.button("Save and start").clicked() && self.save() {
                let _ = self.daemon.launch(&LaunchOptions::capture_beside(&self.path));
            }
        });
        if self.managed {
            ui.label(
                RichText::new("Languages, models and devices are set in Tolmachuk; other changes here are kept.")
                    .color(Color32::from_rgb(220, 160, 40)),
            );
        }
        ui.horizontal(|ui| {
            for (tab, name) in [(Tab::Sessions, "Sessions"), (Tab::Engines, "Engines"), (Tab::Live, "Live"), (Tab::General, "General")] {
                ui.selectable_value(&mut self.tab, tab, name);
            }
        });
        ui.add_space(2.0);
    }

    fn bottom_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match self.cfg.validate() {
                Ok(()) => ui.label(RichText::new("Config is valid").color(Color32::from_rgb(60, 170, 90))),
                Err(e) => ui.label(RichText::new(format!("{e:#}")).color(Color32::from_rgb(220, 90, 60))),
            };
            if let Some((ok, msg)) = &self.message {
                ui.separator();
                ui.label(RichText::new(msg).color(if *ok { Color32::GRAY } else { Color32::from_rgb(220, 90, 60) }));
            }
            if let Some(note) = &self.daemon.view().note {
                ui.separator();
                ui.label(note);
            }
        });
    }

    // ---------------------------------------------------------------- sessions

    fn sessions_tab(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("session_list").resizable(true).default_size(200.0).show(ui, |ui| {
            ui.heading("Sessions");
            ui.label(RichText::new("One session = one direction of one conversation.").small());
            for (i, s) in self.cfg.sessions.iter().enumerate() {
                let text = if s.enabled { s.name.clone() } else { format!("{} (off)", s.name) };
                if ui.selectable_label(self.sel_session == i, text).clicked() {
                    self.sel_session = i;
                }
            }
            ui.separator();
            if ui.button("Add session").clicked() {
                let mut s = SessionConfig::default();
                s.name = unique_name(self.cfg.sessions.iter().map(|s| s.name.as_str()), "session");
                s.asr = first_engine(&self.cfg, EngineRole::Asr);
                s.mt = first_engine(&self.cfg, EngineRole::Mt);
                s.tts = first_engine(&self.cfg, EngineRole::Tts);
                self.cfg.sessions.push(s);
                self.sel_session = self.cfg.sessions.len() - 1;
            }
            if !self.cfg.sessions.is_empty() && ui.button("Remove selected").clicked() {
                self.cfg.sessions.remove(self.sel_session.min(self.cfg.sessions.len() - 1));
                self.sel_session = self.sel_session.saturating_sub(1);
            }
        });

        if self.cfg.sessions.is_empty() {
            ui.label("No sessions. Add one on the left.");
            return;
        }
        self.sel_session = self.sel_session.min(self.cfg.sessions.len() - 1);
        let engines = self.cfg.engines.clone();
        let idx = self.sel_session;
        let devices = self.devices.clone();
        egui::ScrollArea::vertical().show(ui, |ui| {
            crate::langs::conversation_bar(ui, &mut self.cfg.sessions, &engines);
            ui.add_space(8.0);
            session_editor(ui, &mut self.cfg.sessions[idx], &engines, &devices);
        });
    }

    // ----------------------------------------------------------------- engines

    fn engines_tab(&mut self, ui: &mut egui::Ui) {
        egui::Panel::left("engine_list").resizable(true).default_size(220.0).show(ui, |ui| {
            ui.heading("Engines");
            ui.label(RichText::new("Loaded once, shared by sessions.").small());
            for (id, e) in &self.cfg.engines {
                let text = format!("{id}  [{} · {}]", e.role.as_str(), e.kind);
                if ui.selectable_label(self.sel_engine.as_deref() == Some(id), text).clicked() {
                    self.sel_engine = Some(id.clone());
                    self.rename_engine = id.clone();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.new_engine_id).hint_text("new id").desired_width(110.0));
                role_combo(ui, "new_role", &mut self.new_engine_role);
            });
            let id = self.new_engine_id.trim().to_string();
            if ui.add_enabled(!id.is_empty() && !self.cfg.engines.contains_key(&id), egui::Button::new("Add engine")).clicked() {
                self.cfg.engines.insert(
                    id.clone(),
                    EngineConfig { role: self.new_engine_role, kind: "stub".into(), params: toml::Table::new() },
                );
                self.sel_engine = Some(id.clone());
                self.rename_engine = id;
                self.new_engine_id.clear();
            }
        });

        let Some(id) = self.sel_engine.clone().filter(|id| self.cfg.engines.contains_key(id)) else {
            ui.label("Select an engine on the left.");
            return;
        };

        let users: Vec<String> = self
            .cfg
            .sessions
            .iter()
            .filter(|s| s.engine_ids().any(|r| *r == id))
            .map(|s| s.name.clone())
            .collect();

        ui.heading(&id);
        ui.horizontal(|ui| {
            ui.label("Rename to");
            ui.add(egui::TextEdit::singleline(&mut self.rename_engine).desired_width(160.0));
            let new_id = self.rename_engine.trim().to_string();
            let ok = !new_id.is_empty() && new_id != id && !self.cfg.engines.contains_key(&new_id);
            if ui.add_enabled(ok, egui::Button::new("Rename")).clicked() {
                rename_engine(&mut self.cfg, &id, &new_id);
                if let Some(t) = self.param_text.remove(&id) {
                    self.param_text.insert(new_id.clone(), t);
                }
                self.sel_engine = Some(new_id);
            }
            if ui.add_enabled(users.is_empty(), egui::Button::new("Delete")).on_disabled_hover_text("still used by a session").clicked() {
                self.cfg.engines.remove(&id);
                self.param_text.remove(&id);
                self.sel_engine = None;
            }
        });
        if self.sel_engine.as_deref() != Some(id.as_str()) {
            return;
        }

        let engine = self.cfg.engines.get_mut(&id).expect("checked above");
        egui::Grid::new("engine_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Role");
            ui.add_enabled_ui(users.is_empty(), |ui| role_combo(ui, "engine_role", &mut engine.role));
            ui.end_row();
            ui.label("Kind");
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("engine_kind").selected_text(engine.kind.clone()).show_ui(ui, |ui| {
                    for k in known_kinds(engine.role) {
                        ui.selectable_value(&mut engine.kind, k.to_string(), *k);
                    }
                });
                ui.add(egui::TextEdit::singleline(&mut engine.kind).desired_width(100.0));
            });
            ui.end_row();
            ui.label("Used by");
            ui.label(if users.is_empty() { "nobody".to_string() } else { users.join(", ") });
            ui.end_row();
        });

        ui.add_space(8.0);
        ui.label("Parameters (TOML, passed to the engine as-is):");
        let text = self
            .param_text
            .entry(id.clone())
            .or_insert_with(|| toml::to_string_pretty(&engine.params).unwrap_or_default());
        let resp = ui.add(egui::TextEdit::multiline(text).code_editor().desired_rows(12).desired_width(f32::INFINITY));
        match toml::from_str::<toml::Table>(text) {
            Ok(table) => {
                if resp.changed() {
                    engine.params = table;
                }
            }
            Err(e) => {
                ui.label(RichText::new(format!("not applied: {e}")).color(Color32::from_rgb(220, 90, 60)));
            }
        }
        ui.label(RichText::new(param_hint(&engine.kind)).small());
    }

    // -------------------------------------------------------------------- live

    fn live_tab(&mut self, ui: &mut egui::Ui) {
        let v = self.daemon.view();
        let Some(status) = &v.status else {
            ui.label("The daemon is not running. Start it with “Save and start” above or `tolmachukd run`.");
            if let Some(e) = &v.last_error {
                ui.label(RichText::new(e).small().color(Color32::GRAY));
            }
            return;
        };
        egui::Grid::new("live_sessions").num_columns(4).striped(true).show(ui, |ui| {
            for h in ["Session", "Input", "Output", "Engines"] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for s in &status.sessions {
                ui.label(format!("{} {}", if s.running { "[on] " } else { "[off]" }, s.name));
                ui.label(&s.input);
                ui.label(&s.output);
                ui.label(&s.engines);
                ui.end_row();
            }
        });
        ui.separator();
        ui.label(RichText::new("Subtitles and events").strong());
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            for ev in &v.events {
                let t = format!("{:>7.2}s [{}]", ev.at_ms as f64 / 1000.0, ev.session);
                let (text, color) = match &ev.kind {
                    EventKind::Transcript { text, is_final: true, .. } => (format!("heard: {text}"), None),
                    EventKind::Translation { text, is_final: true, .. } => (format!("said:  {text}"), Some(Color32::from_rgb(90, 150, 230))),
                    EventKind::Latency { stage, ms } if stage == "end_to_end" => (format!("latency {ms} ms"), Some(Color32::GRAY)),
                    EventKind::Skipped { text, backlog_ms, .. } => (
                        format!("not spoken, {:.1} s behind: {text}", *backlog_ms as f64 / 1000.0),
                        Some(Color32::from_rgb(200, 160, 60)),
                    ),
                    EventKind::InputDropped { ms } => (
                        format!("input lost {ms} ms of audio: the session is not keeping up"),
                        Some(Color32::from_rgb(220, 90, 60)),
                    ),
                    EventKind::Error { message } => (format!("error: {message}"), Some(Color32::from_rgb(220, 90, 60))),
                    EventKind::SessionStarted { input, output, .. } => (format!("started: {input} -> {output}"), Some(Color32::GRAY)),
                    EventKind::SessionStopped { reason } => (format!("stopped ({reason})"), Some(Color32::GRAY)),
                    _ => continue,
                };
                let mut rt = RichText::new(format!("{t} {text}")).monospace();
                if let Some(c) = color {
                    rt = rt.color(c);
                }
                ui.label(rt);
            }
        });
    }

    // ----------------------------------------------------------------- general

    fn general_tab(&mut self, ui: &mut egui::Ui) {
        let g = &mut self.cfg.general;
        egui::Grid::new("general").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
            ui.label("Log level");
            ui.text_edit_singleline(&mut g.log_level);
            ui.end_row();
            ui.label("Device sample rate");
            ui.add(egui::DragValue::new(&mut g.device_sample_rate).range(8_000..=192_000).suffix(" Hz"));
            ui.end_row();
            ui.label("Control socket");
            let mut s = g.control_socket.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
            if ui
                .add(egui::TextEdit::singleline(&mut s).hint_text(control::default_socket_path().display().to_string()).desired_width(360.0))
                .changed()
            {
                g.control_socket = if s.trim().is_empty() { None } else { Some(PathBuf::from(s.trim())) };
            }
            ui.end_row();
        });
        ui.add_space(12.0);
        ui.collapsing("Config file preview", |ui| {
            let mut text = self.cfg.to_toml_string().unwrap_or_else(|e| format!("{e:#}"));
            ui.add(egui::TextEdit::multiline(&mut text).code_editor().interactive(false).desired_width(f32::INFINITY));
        });
    }
}

// --------------------------------------------------------------------- helpers

fn session_editor(
    ui: &mut egui::Ui,
    s: &mut SessionConfig,
    engines: &BTreeMap<String, EngineConfig>,
    devices: &DeviceCatalog,
) {
    egui::Grid::new("session_grid").num_columns(2).spacing([12.0, 6.0]).show(ui, |ui| {
        ui.label("Name");
        ui.text_edit_singleline(&mut s.name);
        ui.end_row();
        ui.label("Enabled");
        ui.checkbox(&mut s.enabled, "");
        ui.end_row();
        ui.label("Languages");
        ui.horizontal(|ui| {
            let snap = s.clone();
            let src = |l: &Lang| check_language(engines, &snap, Side::Source, l);
            crate::langs::picker(ui, "session_source", &mut s.source_lang, true, &src, false);
            ui.label("to");
            let snap = s.clone();
            let tgt = |l: &Lang| check_language(engines, &snap, Side::Target, l);
            crate::langs::picker(ui, "session_target", &mut s.target_lang, false, &tgt, false);
        });
        ui.end_row();
        if !crate::langs::session_problems(s, engines).is_empty() {
            ui.label("");
            ui.vertical(|ui| {
                crate::langs::session_warnings(ui, s, engines);
            });
            ui.end_row();
        }
        // Each endpoint can take several lines: lines between them show
        // which label a line belongs to.
        grid_separator(ui);
        ui.label("Listen to");
        endpoint_editor(ui, "input", &mut s.input, true, devices);
        ui.end_row();
        grid_separator(ui);
        ui.label("Speak into");
        endpoint_editor(ui, "output", &mut s.output, false, devices);
        ui.end_row();
        grid_separator(ui);

        ui.label("Mode");
        // an unfinished chain (an engine not chosen yet) still shows its mode
        let mut chain = s.chain().unwrap_or(if s.s2s.is_some() {
            Chain::Direct
        } else if s.ast.is_some() {
            Chain::Ast
        } else {
            Chain::Cascade
        });
        ui.horizontal(|ui| {
            let before = chain;
            ui.radio_value(&mut chain, Chain::Cascade, "Cascade: ASR, then MT, then TTS");
            ui.radio_value(&mut chain, Chain::Ast, "Speech to translated text, then TTS");
            ui.radio_value(&mut chain, Chain::Direct, "Direct speech-to-speech");
            if chain != before {
                let tts = s.tts.take().or_else(|| first_of(engines, EngineRole::Tts));
                (s.asr, s.mt, s.ast, s.s2s) = (None, None, None, None);
                match chain {
                    Chain::Cascade => {
                        s.asr = first_of(engines, EngineRole::Asr);
                        s.mt = first_of(engines, EngineRole::Mt);
                        s.tts = tts;
                    }
                    Chain::Ast => {
                        s.ast = first_of(engines, EngineRole::Ast).or_else(|| Some(String::new()));
                        s.tts = tts;
                    }
                    Chain::Direct => {
                        s.s2s = first_of(engines, EngineRole::S2s).or_else(|| Some(String::new()));
                    }
                }
            }
        });
        ui.end_row();
        let langs = (&s.source_lang.clone(), &s.target_lang.clone());
        match chain {
            Chain::Direct => engine_row(ui, "Speech-to-speech", &mut s.s2s, engines, EngineRole::S2s, langs),
            Chain::Ast => {
                engine_row(ui, "Speech to translated text", &mut s.ast, engines, EngineRole::Ast, langs);
                engine_row(ui, "Voice (TTS)", &mut s.tts, engines, EngineRole::Tts, langs);
            }
            Chain::Cascade => {
                engine_row(ui, "Recognition (ASR)", &mut s.asr, engines, EngineRole::Asr, langs);
                engine_row(ui, "Translation (MT)", &mut s.mt, engines, EngineRole::Mt, langs);
                engine_row(ui, "Voice (TTS)", &mut s.tts, engines, EngineRole::Tts, langs);
            }
        }

        ui.label("Voice");
        let mut voice = s.voice.clone().unwrap_or_default();
        if ui.add(egui::TextEdit::singleline(&mut voice).hint_text("engine default")).changed() {
            s.voice = if voice.trim().is_empty() { None } else { Some(voice.trim().to_string()) };
        }
        ui.end_row();
        ui.label("Speech speed");
        ui.add(egui::Slider::new(&mut s.speed, 0.5..=2.0)).on_hover_text("Pitch stays the same");
        ui.end_row();
    });

    ui.add_space(8.0);
    ui.collapsing("Voice activity detection", |ui| {
        let v = &mut s.vad;
        egui::Grid::new("vad_grid").num_columns(2).show(ui, |ui| {
            ui.label("Threshold above noise");
            ui.add(egui::DragValue::new(&mut v.threshold_db).range(3.0..=40.0).suffix(" dB"));
            ui.end_row();
            ui.label("Minimum level");
            ui.add(egui::DragValue::new(&mut v.min_level_dbfs).range(-80.0..=-10.0).suffix(" dBFS"));
            ui.end_row();
            ui.label("Minimum speech");
            ui.add(egui::DragValue::new(&mut v.min_speech_ms).range(20..=2000).suffix(" ms"));
            ui.end_row();
            ui.label("Pause that ends a phrase");
            ui.add(egui::DragValue::new(&mut v.hangover_ms).range(100..=3000).suffix(" ms"));
            ui.end_row();
            ui.label("Pre-roll");
            ui.add(egui::DragValue::new(&mut v.pre_roll_ms).range(0..=1000).suffix(" ms"));
            ui.end_row();
            ui.label("Shorter pause ends a phrase after");
            ui.add(egui::DragValue::new(&mut v.split_after_ms).range(0..=60_000).speed(100).suffix(" ms"))
                .on_hover_text("Long phrases end at a breath-length pause, so a speaker who barely pauses is translated in pieces (0 = off)");
            ui.end_row();
            ui.label("Shorter pause");
            ui.add(egui::DragValue::new(&mut v.split_pause_ms).range(60..=1000).suffix(" ms"));
            ui.end_row();
            ui.label("Split phrases longer than");
            ui.add(egui::DragValue::new(&mut v.max_utterance_ms).range(1000..=60_000).suffix(" ms"));
            ui.end_row();
        });
    });

    ui.collapsing("Speaking early", |ui| {
        ui.label(
            RichText::new(
                "The translation is spoken in pieces while it is still being translated: at sentence \
                 ends, at a comma, or after a number of words. Smaller pieces start speech sooner, \
                 but each ends with a falling intonation.",
            )
            .small(),
        );
        let e = &mut s.early_speech;
        egui::Grid::new("early_speech_grid").num_columns(2).show(ui, |ui| {
            ui.label("Comma ends a piece after");
            ui.add(egui::DragValue::new(&mut e.min_words).range(0..=50).suffix(" words"))
                .on_hover_text("0 = only at sentence ends or by length");
            ui.end_row();
            ui.label("First piece at most");
            ui.add(egui::DragValue::new(&mut e.first_max_words).range(0..=100).suffix(" words"))
                .on_hover_text("0 = no limit");
            ui.end_row();
            ui.label("Later pieces at most");
            ui.add(egui::DragValue::new(&mut e.max_words).range(0..=100).suffix(" words"))
                .on_hover_text("0 = no limit");
            ui.end_row();
        });
    });
    ui.collapsing("Echo", |ui| {
        ui.label(
            RichText::new(
                "What Tolmachuk plays to speakers is removed from a microphone that hears it, so it is \
                 not translated again. Acts when this session listens to a microphone and some \
                 session speaks to a device.",
            )
            .small(),
        );
        let e = &mut s.echo;
        ui.checkbox(&mut e.cancel, "Cancel the echo of the speakers");
        egui::Grid::new("echo_grid").num_columns(2).show(ui, |ui| {
            ui.label("Guard while playing");
            ui.add(egui::DragValue::new(&mut e.guard_db).range(0.0..=30.0).speed(0.5).suffix(" dB"))
                .on_hover_text("While Tolmachuk plays, a phrase starts only if the microphone is this much louder (0 = off)");
            ui.end_row();
        });
    });
    ui.collapsing("Keeping up", |ui| {
        ui.label(
            RichText::new(
                "A translation can take longer to say than the original. It is spoken faster (same \
                 pitch) when needed so that it follows the original at the original's pace, one phrase \
                 behind: a monologue gets one steady speed, a short reply after a pause plays at 1x. \
                 Optionally, far behind, phrases are only shown as subtitles. Only for outputs that \
                 play live (devices, virtual microphone).",
            )
            .small(),
        );
        let c = &mut s.catch_up;
        egui::Grid::new("catch_up_grid").num_columns(2).show(ui, |ui| {
            ui.label("Allowed extra delay");
            ui.add(egui::DragValue::new(&mut c.allowed_delay_ms).range(0..=30_000).speed(100).suffix(" ms"))
                .on_hover_text("How much later than the original's pace a translation may end, at least; raised to the recent recognition + translation time");
            ui.end_row();
            ui.label("Fastest speed");
            ui.add(egui::DragValue::new(&mut c.max_speedup).range(1.0..=4.0).speed(0.05).suffix("x"));
            ui.end_row();
            ui.label("Skip phrases when behind by");
            ui.add(egui::DragValue::new(&mut c.skip_after_ms).range(0..=60_000).speed(100).suffix(" ms"))
                .on_hover_text("0 = never skip");
            ui.end_row();
        });
    });
}

/// An engine choice; engines that don't handle the session's languages
/// (`langs`: source, target) are marked.
fn engine_row(
    ui: &mut egui::Ui,
    label: &str,
    sel: &mut Option<String>,
    engines: &BTreeMap<String, EngineConfig>,
    role: EngineRole,
    langs: (&Lang, &Lang),
) {
    ui.label(label);
    let shown = sel.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "(none)".into());
    egui::ComboBox::from_id_salt(label).selected_text(shown).show_ui(ui, |ui| {
        for (id, e) in engines.iter().filter(|(_, e)| e.role == role) {
            let mut text = RichText::new(format!("{id} ({})", e.kind));
            if !engine_fits(e, langs.0, langs.1) {
                text = RichText::new(format!("{id} ({}) - not for {} to {}", e.kind, langs.0, langs.1)).weak();
            }
            ui.selectable_value(sel, Some(id.clone()), text);
        }
    });
    ui.end_row();
}

/// A horizontal line across both columns of a two-column grid, as its own row.
fn grid_separator(ui: &mut egui::Ui) {
    // One line over both cells and the gap between them, as egui::Separator
    // sizes it (zero width in a sizing pass).
    let cell = |ui: &mut egui::Ui| {
        let w = if ui.is_sizing_pass() { 0.0 } else { ui.available_width() };
        ui.allocate_exact_size(egui::vec2(w, ui.spacing().item_spacing.y), egui::Sense::hover()).0
    };
    let (left, right) = (cell(ui), cell(ui));
    ui.painter().hline(left.left()..=right.right(), left.center().y, ui.visuals().widgets.noninteractive.bg_stroke);
    ui.end_row();
}

fn endpoint_editor(ui: &mut egui::Ui, id: &str, ep: &mut Endpoint, input: bool, devices: &DeviceCatalog) {
    let choices: Vec<(&str, Endpoint)> = vec![
        ("System default", Endpoint::Default),
        ("Device", Endpoint::Device { name: String::new() }),
        ("Virtual microphone (others hear this)", Endpoint::VirtualMic { name: "tolmachuk_mic".into(), description: None, device: None }),
        ("Virtual speaker (a call app plays into this)", Endpoint::VirtualSpeaker { name: "tolmachuk_call".into(), description: None, device: None }),
        ("WAV file", Endpoint::WavFile { path: PathBuf::from(if input { "input.wav" } else { "output.wav" }), realtime: input }),
        ("Synthetic test speech", Endpoint::Synthetic { utterances: 3, realtime: true }),
        ("Nothing", Endpoint::Null),
    ];
    ui.vertical(|ui| {
        let current = choices.iter().find(|(_, c)| c.kind_str() == ep.kind_str()).map(|(n, _)| *n).unwrap_or("?");
        egui::ComboBox::from_id_salt(id).selected_text(current).width(300.0).show_ui(ui, |ui| {
            for (name, choice) in &choices {
                let allowed = if input { choice.usable_as_input() } else { choice.usable_as_output() };
                if allowed && ui.selectable_label(choice.kind_str() == ep.kind_str(), *name).clicked() && choice.kind_str() != ep.kind_str() {
                    *ep = choice.clone();
                }
            }
        });
        let ep_kind = ep.kind_str();
        match ep {
            Endpoint::Device { name } => device_picker(ui, id, name, input, devices),
            Endpoint::VirtualMic { device, .. } | Endpoint::VirtualSpeaker { device, .. } if cfg!(target_os = "macos") => {
                // A loopback device: we play into its output side (mic) or
                // record its input side (speaker).
                let mic = matches!(ep_kind, "virtual_mic");
                let plugin = if mic { MACOS_VIRTUAL_MIC_DEVICE } else { MACOS_VIRTUAL_SPEAKER_DEVICE };
                ui.label(format!(
                    "Loopback device (empty: \"{plugin}\" of the Tolmachuk audio plug-in; \
                     another one such as BlackHole works too, a different one for each direction)"
                ));
                let mut d = device.clone().unwrap_or_default();
                device_picker(ui, id, &mut d, !mic, devices);
                *device = if d.trim().is_empty() { None } else { Some(d) };
            }
            Endpoint::VirtualMic { name, description, .. } | Endpoint::VirtualSpeaker { name, description, .. } => {
                ui.horizontal(|ui| {
                    ui.label("node name");
                    ui.add(egui::TextEdit::singleline(name).desired_width(140.0));
                    let mut d = description.clone().unwrap_or_default();
                    ui.label("shown as");
                    if ui.add(egui::TextEdit::singleline(&mut d).hint_text("automatic").desired_width(180.0)).changed() {
                        *description = if d.trim().is_empty() { None } else { Some(d) };
                    }
                });
            }
            Endpoint::WavFile { path, realtime } => {
                ui.horizontal(|ui| {
                    let mut p = path.display().to_string();
                    if ui.add(egui::TextEdit::singleline(&mut p).desired_width(240.0)).changed() {
                        *path = PathBuf::from(p);
                    }
                    if input {
                        ui.checkbox(realtime, "real-time pace");
                    }
                });
            }
            Endpoint::Synthetic { utterances, realtime } => {
                ui.horizontal(|ui| {
                    ui.add(egui::DragValue::new(utterances).range(1..=100).suffix(" phrases"));
                    ui.checkbox(realtime, "real-time pace");
                });
            }
            Endpoint::Default | Endpoint::Null => {}
        }
    });
}

fn role_combo(ui: &mut egui::Ui, id: &str, role: &mut EngineRole) {
    egui::ComboBox::from_id_salt(id).selected_text(role.as_str()).show_ui(ui, |ui| {
        for r in EngineRole::ALL {
            ui.selectable_value(role, r, r.as_str());
        }
    });
}

fn param_hint(kind: &str) -> &'static str {
    match kind {
        "llama" => "llama: model = \"path.gguf\", threads, context_size, gpu_layers, max_tokens, prompt_mode = \"chat\"|\"raw\", system_prompt, prompt, history, stop",
        "llama_ast" => "llama_ast (Gemma 4 E2B/E4B): model = \"path.gguf\", mmproj = \"path-mmproj.gguf\", gpu_layers, lazy = true|false, warm_up = true|false, threads, context_size, batch_size, max_tokens, prompt",
        "cloud" => "cloud: endpoint = \"wss://…\", api_key_env (name of the environment variable that holds the key)",
        "stub" => "stub: asr script = [\"phrase\", …]; tts sample_rate. No models needed.",
        _ => "parameters are defined by the engine implementation",
    }
}

fn first_of(engines: &BTreeMap<String, EngineConfig>, role: EngineRole) -> Option<String> {
    engines.iter().find(|(_, e)| e.role == role).map(|(id, _)| id.clone())
}

fn first_engine(cfg: &Config, role: EngineRole) -> Option<String> {
    first_of(&cfg.engines, role)
}

fn unique_name<'a>(existing: impl Iterator<Item = &'a str> + Clone, base: &str) -> String {
    (1..)
        .map(|i| format!("{base}-{i}"))
        .find(|n| !existing.clone().any(|e| e == n))
        .expect("infinite iterator")
}

/// Rename an engine and every session reference to it.
fn rename_engine(cfg: &mut Config, old: &str, new: &str) {
    if let Some(e) = cfg.engines.remove(old) {
        cfg.engines.insert(new.to_string(), e);
    }
    for s in &mut cfg.sessions {
        for r in [&mut s.asr, &mut s.mt, &mut s.ast, &mut s.tts, &mut s.s2s] {
            if r.as_deref() == Some(old) {
                *r = Some(new.to_string());
            }
        }
    }
}

/// Device chooser: a list from `tolmachukd devices --json`, plus the name as
/// text (the daemon matches any part of it, case-insensitively).
fn device_picker(ui: &mut egui::Ui, id: &str, name: &mut String, input: bool, devices: &DeviceCatalog) {
    let view = devices.view();
    ui.horizontal(|ui| {
        let shown = if name.is_empty() { "choose a device…" } else { name.as_str() };
        egui::ComboBox::from_id_salt((id, "device")).selected_text(shown).width(300.0).show_ui(ui, |ui| match &view {
            View::Loading => {
                ui.label("loading…");
            }
            View::Failed(e) => {
                ui.colored_label(Color32::LIGHT_RED, e);
            }
            View::Ready(list) => {
                let mut any = false;
                for d in list.devices.iter().filter(|d| if input { d.is_input } else { d.is_output }) {
                    any = true;
                    let default = if input { d.default_input } else { d.default_output };
                    let label = if default { format!("{}  (default)", d.name) } else { d.name.clone() };
                    if ui.selectable_label(*name == d.name, label).clicked() {
                        *name = d.name.clone();
                    }
                }
                if !any {
                    ui.label(if input { "no input devices found" } else { "no output devices found" });
                }
            }
        });
        if ui.button("Refresh").on_hover_text("Read the device list again (after plugging in a headset)").clicked() {
            devices.refresh();
        }
    });
    ui.add(egui::TextEdit::singleline(name).hint_text("or type part of the device name").desired_width(300.0));
    if let View::Ready(list) = &view {
        let want = name.trim().to_lowercase();
        let found = list
            .devices
            .iter()
            .any(|d| (if input { d.is_input } else { d.is_output }) && d.name.to_lowercase().contains(&want));
        if !want.is_empty() && !found {
            ui.colored_label(Color32::YELLOW, "no connected device matches this name");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rename_updates_sessions() {
        let mut cfg = Config::example();
        let old = cfg.sessions[0].mt.clone().unwrap();
        rename_engine(&mut cfg, &old, "renamed");
        assert!(cfg.engines.contains_key("renamed"));
        assert!(cfg.sessions.iter().all(|s| s.mt.as_deref() != Some(old.as_str())));
        cfg.validate().unwrap();
    }

    #[test]
    fn unique_names() {
        let names = ["session-1", "session-2"];
        assert_eq!(unique_name(names.iter().copied(), "session"), "session-3");
    }
}
