//! Tolmach, the simple app: setup, start and stop, settings, close guard.
//!
//! It holds no audio or model code: `tolmachd` translates (started next to
//! this executable), `tolmachd models … --json` downloads, `tolmachd devices
//! --json` lists devices, all through `tolmach-client`. The decisions are in
//! `flow.rs`, tested without a window.
//!
//! `tolmach [-c CONFIG]`: the daemon config (default: the system's config
//! folder); `app.toml` sits beside it. For development:
//! `TOLMACH_CATALOG=config/dev-catalog/catalog.toml` (stub models) and
//! `TOLMACH_SHOT=<dir>` (saves a PNG of each screen, then quits).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

mod flow;
mod strings;
mod transcript;

use flow::{Close, Slot, Step};
use transcript::{Mark, Show};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;
use strings as s;
use tolmach_client::conversation::ConvLine;
use tolmach_client::daemon::{sibling_executable, DaemonLink, LaunchOptions};
use tolmach_client::devices::{DeviceCatalog, DevicesView};
use tolmach_client::runner::{Models, ModelsRunner, Outcome};
use tolmach_client::settings::{self as cs, AppFile, CloseChoice, ConfigState};
use tolmach_core::config::{Config, Direction};
use tolmach_core::control::{self, DeviceList, Request};
use tolmach_core::lang::Lang;
use tolmach_core::models::{Catalogue, Directions, ModelList, ModelsEvent, RecommendOptions};
use tolmach_core::setup::AppSettings;

const SLOTS: [Slot; 4] = [Slot::OutListen, Slot::OutSpeak, Slot::InListen, Slot::InSpeak];

/// Results of work done on other threads, read by the UI timer.
enum Msg {
    ModelList(Result<ModelList, String>),
    Restarted(Result<u32, String>),
    Removed(Result<(), String>),
}

#[derive(Default)]
struct Download {
    /// (package, bytes done, bytes total)
    files: Vec<(String, u64, u64)>,
    overall: (u64, u64),
    last_error: Option<String>,
}

struct App {
    ui: slint::Weak<AppWindow>,
    cat: &'static Catalogue,
    config: PathBuf,
    app_path: PathBuf,
    log: PathBuf,
    app_file: AppFile,
    /// The settings being edited (setup or the Settings page).
    draft: AppSettings,
    my_langs: Vec<Lang>,
    partners: Vec<Lang>,
    choices: Vec<flow::Choices>,
    devices: DeviceCatalog,
    device_list: Option<DeviceList>,
    models: Models,
    model_list: Option<ModelList>,
    runner: Option<ModelsRunner>,
    download: Download,
    link: DaemonLink,
    restarting: bool,
    /// After "Stop translation and close": quit once it has stopped.
    tx: mpsc::Sender<Msg>,
    rx: mpsc::Receiver<Msg>,
    conversation_rev: u64,
    /// The conversation's rows, one model for the app's life: rows are
    /// changed in place, so a line on screen (and a selection in it) is
    /// not rebuilt when another one changes.
    lines: Rc<VecModel<LineItem>>,
    /// Setup ends by starting translation.
    setup_from_scratch: bool,
    /// Shown under the state line until the next start (a start that failed
    /// before the daemon could say why).
    error: Option<String>,
    /// TOLMACH_SHOT shows made-up states: the daemon is not shown then.
    frozen: bool,
}

fn main() -> Result<(), slint::PlatformError> {
    let config = parse_args();
    let ui = AppWindow::new()?;
    let app = Rc::new(RefCell::new(App::new(&ui, config)));
    app.borrow_mut().open();
    wire(&ui, &app);

    let timer = Timer::default();
    {
        let app = app.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(250), move || app.borrow_mut().tick());
    }
    let _shots = std::env::var_os("TOLMACH_SHOT").map(|dir| shots(&ui, &app, dir.into()));
    ui.run()
}

/// `tolmach [-c|--config PATH]`
fn parse_args() -> PathBuf {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if matches!(a.as_str(), "-c" | "--config") {
            if let Some(p) = args.next() {
                return std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p));
            }
        }
    }
    Config::default_path()
}

fn socket_of(config: &std::path::Path) -> PathBuf {
    Config::load(config)
        .ok()
        .and_then(|c| c.general.control_socket)
        .unwrap_or_else(control::default_socket_path)
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(v))
}

fn strings(v: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    model(v.into_iter().map(SharedString::from).collect())
}

/// Makes `m` hold `new`, touching only the rows that changed: lines the
/// cap dropped go from the front, changed rows are replaced, new ones
/// are added at the end.
fn sync_rows<T: Clone + PartialEq + 'static>(m: &VecModel<T>, new: Vec<T>) {
    use slint::Model;
    if let Some(first) = new.first() {
        let n = m.row_count();
        if n > 0 && m.row_data(0).as_ref() != Some(first) {
            if let Some(k) = (1..n.min(256)).find(|&k| m.row_data(k).as_ref() == Some(first)) {
                for _ in 0..k {
                    m.remove(0);
                }
            }
        }
    }
    let n = m.row_count();
    for (i, item) in new.iter().enumerate().take(n) {
        if m.row_data(i).as_ref() != Some(item) {
            m.set_row_data(i, item.clone());
        }
    }
    for item in new.iter().skip(n) {
        m.push(item.clone());
    }
    while m.row_count() > new.len() {
        m.remove(m.row_count() - 1);
    }
}

/// The conversation's rows for the view, in local time.
fn line_items(lines: &[&ConvLine], show: Show) -> Vec<LineItem> {
    lines
        .iter()
        .map(|l| {
            let r = transcript::row(l, show, &chrono::Local);
            let style = tolmach_client::text::style(&r.lang);
            LineItem {
                me: r.me,
                time: r.time.into(),
                text: r.text.into(),
                grey: r.grey,
                mark: match r.mark {
                    Mark::None => 0,
                    Mark::NotSpoken => 1,
                    Mark::PartlySpoken => 2,
                },
                font: style.fonts.first().copied().unwrap_or("").into(),
                rtl: style.direction == tolmach_client::text::Direction::RightToLeft,
            }
        })
        .collect()
}

impl App {
    fn new(ui: &AppWindow, config: PathBuf) -> App {
        let (tx, rx) = mpsc::channel();
        let log = if config == Config::default_path() {
            tolmach_client::daemon::default_log_file()
        } else {
            config.with_file_name("tolmachd.log")
        };
        let w = ui.as_weak();
        let devices = DeviceCatalog::new(move || {
            let _ = w.upgrade_in_event_loop(|_| ());
        });
        let cat = Catalogue::builtin();
        let lines = Rc::new(VecModel::default());
        ui.set_lines(ModelRc::from(lines.clone()));
        App {
            lines,
            ui: ui.as_weak(),
            cat,
            app_path: AppFile::path_beside(&config),
            link: DaemonLink::start(socket_of(&config), || ()),
            config,
            log,
            app_file: AppFile::default(),
            draft: flow::first_settings(cat).unwrap_or_else(|| AppSettings::new(Lang::new("en"), Lang::new("en"), Directions::Both)),
            my_langs: Vec::new(),
            partners: Vec::new(),
            choices: Vec::new(),
            devices,
            device_list: None,
            models: Models::default(),
            model_list: None,
            runner: None,
            download: Download::default(),
            restarting: false,
            tx,
            rx,
            conversation_rev: u64::MAX,
            setup_from_scratch: false,
            error: None,
            frozen: false,
        }
    }

    fn ui(&self) -> AppWindow {
        self.ui.upgrade().expect("window")
    }

    /// What opens on launch.
    fn open(&mut self) {
        let ui = self.ui();
        ui.set_version(env!("CARGO_PKG_VERSION").into());
        self.app_file = AppFile::load(&self.app_path).ok().flatten().unwrap_or_default();
        let state = cs::config_state(Some(&self.app_file), &self.config, self.cat);
        let cfg = Config::load(&self.config).ok();
        match flow::launch(Some(&self.app_file).filter(|a| *a != &AppFile::default()), state, cfg.as_ref(), self.cat) {
            flow::Launch::Setup => self.start_setup(),
            flow::Launch::Adopt(settings) => {
                self.app_file.settings = Some(*settings);
                let _ = self.app_file.save(&self.app_path);
                self.show_main();
            }
            flow::Launch::HandConfig => ui.set_screen(2),
            flow::Launch::Main => self.show_main(),
        }
        self.load_model_list();
        self.devices.refresh();
        ui.set_devices_note(s::DEVICES_LOADING.into());
    }

    fn start_setup(&mut self) {
        self.setup_from_scratch = true;
        if let Some(first) = flow::first_settings(self.cat) {
            self.draft = self.app_file.settings.clone().unwrap_or(first);
        }
        let ui = self.ui();
        ui.set_screen(0);
        ui.set_step(0);
        self.show_settings();
    }

    fn show_main(&mut self) {
        if let Some(st) = &self.app_file.settings {
            self.draft = st.clone();
        }
        let ui = self.ui();
        ui.set_screen(1);
        self.show_settings();
    }

    fn config_state(&self) -> ConfigState {
        cs::config_state(Some(&self.app_file), &self.config, self.cat)
    }

    // ------------------------------------------------- settings widgets --

    /// Puts the draft into the language, direction and device widgets.
    fn show_settings(&mut self) {
        let ui = self.ui();
        self.my_langs = flow::my_languages(self.cat);
        if !self.my_langs.contains(&self.draft.my_language) {
            self.my_langs.push(self.draft.my_language.clone());
        }
        self.partners = flow::partners(self.cat, &self.draft.my_language);
        if !self.partners.contains(&self.draft.their_language) {
            self.partners.push(self.draft.their_language.clone());
        }
        ui.set_my_languages(strings(self.my_langs.iter().map(s::language_label)));
        ui.set_my_index(self.my_langs.iter().position(|l| *l == self.draft.my_language).unwrap_or(0) as i32);
        ui.set_their_languages(strings(self.partners.iter().map(s::language_label)));
        ui.set_their_index(self.partners.iter().position(|l| *l == self.draft.their_language).unwrap_or(0) as i32);
        ui.set_partners_note(s::partners_note(&self.draft.my_language, &flow::partners(self.cat, &self.draft.my_language)).into());

        let ok = self.cat.directions_for(&self.draft.my_language, &self.draft.their_language, &RecommendOptions::default());
        ui.set_direction_ok(model(Directions::ALL.iter().map(|d| ok.contains(d)).collect()));
        ui.set_directions(Directions::ALL.iter().position(|d| *d == self.draft.directions).unwrap_or(0) as i32);
        let routes = self.draft.directions.routes(&self.draft.my_language, &self.draft.their_language);
        ui.set_show_out(routes.iter().any(|r| r.0 == Direction::Outgoing));
        ui.set_show_in(routes.iter().any(|r| r.0 == Direction::Incoming));
        self.show_devices();

        let state = self.config_state();
        let readonly = ui.get_screen() == 1 && (state == ConfigState::Foreign || self.app_file.settings.is_none());
        ui.set_settings_readonly(readonly);
        ui.set_settings_note(if readonly { s::HAND_CONFIG_READONLY.into() } else { SharedString::new() });
        self.show_models();
        self.update_nav();
    }

    fn show_devices(&mut self) {
        let ui = self.ui();
        self.choices = SLOTS.iter().map(|slot| flow::choices(*slot, self.device_list.as_ref(), slot.get(&self.draft))).collect();
        let idx = |i: usize| self.choices[i].index_of(SLOTS[i].get(&self.draft)) as i32;
        ui.set_out_listen_options(strings(self.choices[0].labels.clone()));
        ui.set_out_speak_options(strings(self.choices[1].labels.clone()));
        ui.set_in_listen_options(strings(self.choices[2].labels.clone()));
        ui.set_in_speak_options(strings(self.choices[3].labels.clone()));
        ui.set_out_listen(idx(0));
        ui.set_out_speak(idx(1));
        ui.set_in_listen(idx(2));
        ui.set_in_speak(idx(3));
        self.show_dirty();
    }

    /// Apply is offered only when the draft differs from what was saved
    /// (or nothing was saved yet).
    fn show_dirty(&self) {
        let saved = self.app_file.settings.as_ref();
        self.ui().set_settings_dirty(saved != Some(&self.draft) || !self.config.exists());
    }

    /// The widgets changed: read them into the draft.
    fn settings_changed(&mut self) {
        let ui = self.ui();
        let mine = self.my_langs.get(ui.get_my_index().max(0) as usize).cloned();
        let theirs = self.partners.get(ui.get_their_index().max(0) as usize).cloned();
        if let Some(m) = mine.filter(|m| *m != self.draft.my_language) {
            self.draft.my_language = m;
        } else if let Some(t) = theirs {
            self.draft.their_language = t;
        }
        if let Some(d) = Directions::ALL.get(ui.get_directions().max(0) as usize) {
            self.draft.directions = *d;
        }
        let picked = [ui.get_out_listen(), ui.get_out_speak(), ui.get_in_listen(), ui.get_in_speak()];
        for (i, slot) in SLOTS.iter().enumerate() {
            if let Some(ep) = self.choices.get(i).and_then(|c| c.endpoints.get(picked[i].max(0) as usize)) {
                slot.set(&mut self.draft, ep.clone());
            }
        }
        flow::fix_choice(self.cat, &mut self.draft);
        self.show_settings();
    }

    // ----------------------------------------------------------- models --

    fn load_model_list(&self) {
        let (models, tx) = (self.models.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::ModelList(models.list().map_err(|e| format!("{e:#}"))));
        });
    }

    fn missing(&self) -> Option<Vec<String>> {
        let list = self.model_list.as_ref()?;
        cs::missing_packages(&self.draft, list, self.cat).ok()
    }

    fn show_models(&self) {
        let ui = self.ui();
        let Ok(chains) = self.draft.chains(self.cat) else {
            ui.set_model_rows(model(Vec::new()));
            return;
        };
        let set = self.cat.model_set(chains);
        let missing = self.missing();
        let mut rows = Vec::new();
        let mut to_download = 0;
        for id in &set.packages {
            let Some(p) = self.cat.get(id) else { continue };
            let installed = missing.as_ref().is_some_and(|m| !m.contains(id));
            let bytes: u64 = p.files.iter().map(|f| f.size).sum();
            if !installed {
                to_download += bytes;
            }
            let progress = self
                .download
                .files
                .iter()
                .filter(|f| &f.0 == id)
                .map(|f| if f.2 > 0 { f.1 as f32 / f.2 as f32 } else { 0.0 })
                .next_back()
                .unwrap_or(0.0);
            let langs: Vec<&str> = p.hears().iter().chain(p.speaks()).map(|l| l.english_name()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            rows.push(ModelRow {
                role: s::role(p.role).into(),
                name: p.name.clone().into(),
                languages: langs.join(", ").into(),
                size: s::size(bytes).into(),
                license: p.license.clone().into(),
                license_url: p.license_url.clone().into(),
                source_url: p.source_url.clone().into(),
                installed,
                progress,
            });
        }
        ui.set_model_rows(model(rows));
        let ready = missing.as_ref().is_some_and(|m| m.is_empty());
        ui.set_models_total(if ready { s::MODELS_USED.into() } else { s::models_needed(&s::size(to_download)).into() });
        ui.set_models_ready(ready);
        if let Some(list) = &self.model_list {
            ui.set_free_space(list.free_bytes.map(|b| s::free_space(&s::size(b))).unwrap_or_default().into());
            let used: Vec<String> = set.packages.clone();
            let installed: Vec<InstalledRow> = list
                .packages
                .iter()
                .filter(|l| l.status.state.is_usable())
                .map(|l| InstalledRow {
                    id: l.package.id.clone().into(),
                    name: l.package.name.clone().into(),
                    size: s::size(l.status.installed_bytes).into(),
                    used: used.contains(&l.package.id),
                })
                .collect();
            ui.set_installed(model(installed));
            ui.set_attributions(strings(
                list.packages
                    .iter()
                    .filter(|l| l.status.state.is_usable())
                    .map(|l| if l.package.attribution.is_empty() { format!("{}, {}", l.package.name, l.package.license) } else { l.package.attribution.clone() }),
            ));
        }
        if self.runner.is_none() {
            ui.set_download_status(if self.model_list.is_none() {
                s::MODELS_LOADING.into()
            } else if ready {
                s::MODELS_INSTALLED.into()
            } else {
                self.download.last_error.clone().unwrap_or_default().into()
            });
        }
    }

    fn start_download(&mut self) {
        let Some(missing) = self.missing().filter(|m| !m.is_empty()) else { return };
        match self.models.download(&missing, || ()) {
            Ok(r) => {
                self.runner = Some(r);
                self.download = Download::default();
                self.ui().set_downloading(true);
            }
            Err(e) => self.download.last_error = Some(format!("{e:#}")),
        }
        self.show_models();
    }

    fn poll_download(&mut self) {
        let Some(r) = &self.runner else { return };
        let mut changed = false;
        for ev in r.take_events() {
            changed = true;
            match ev {
                ModelsEvent::Start { total, .. } => self.download.overall = (0, total),
                ModelsEvent::Progress { package, done, total, overall_done, overall_total, .. } => {
                    self.download.files.retain(|f| f.0 != package);
                    self.download.files.push((package, done, total));
                    self.download.overall = (overall_done, overall_total);
                }
                ModelsEvent::Error { message, .. } => self.download.last_error = Some(message),
                _ => {}
            }
        }
        let outcome = r.outcome();
        let ui = self.ui();
        let (done, total) = self.download.overall;
        ui.set_overall(if total > 0 { done as f32 / total as f32 } else { 0.0 });
        ui.set_download_status(s::downloading(&s::size(done), &s::size(total)).into());
        if let Some(o) = outcome {
            self.runner = None;
            ui.set_downloading(false);
            self.download.last_error = match o {
                Outcome::Done => Some(s::DOWNLOAD_DONE.into()),
                Outcome::Cancelled => Some(s::DOWNLOAD_CANCELLED.into()),
                Outcome::Failed(e) => Some(e),
            };
            self.load_model_list();
            changed = true;
        }
        if changed {
            self.show_models();
            self.update_nav();
        }
    }

    // ------------------------------------------------------------ setup --

    fn update_nav(&self) {
        let ui = self.ui();
        let ok = self.draft.chains(self.cat).is_ok();
        let ready = self.missing().is_some_and(|m| m.is_empty());
        ui.set_can_next(Step::from_index(ui.get_step().max(0) as usize).can_leave(ok, ready));
    }

    fn next(&mut self) {
        let ui = self.ui();
        let step = Step::from_index(ui.get_step().max(0) as usize);
        match step.next() {
            Some(n) => {
                ui.set_step(n.index() as i32);
                ui.set_setup_error(SharedString::new());
            }
            None => self.finish_setup(),
        }
        self.update_nav();
    }

    fn back(&mut self) {
        let ui = self.ui();
        if let Some(b) = Step::from_index(ui.get_step().max(0) as usize).back() {
            ui.set_step(b.index() as i32);
        }
        self.update_nav();
    }

    /// Writes the config and `app.toml`, then starts translation.
    fn finish_setup(&mut self) {
        if let Err(e) = self.save_settings(true) {
            self.ui().set_setup_error(format!("{e:#}").into());
            return;
        }
        self.setup_from_scratch = false;
        self.show_main();
        self.start_translation();
        self.ui().set_tab(0);
    }

    /// The draft becomes the app's settings and the daemon config.
    fn save_settings(&mut self, keep_changes: bool) -> anyhow::Result<()> {
        let list = self.model_list.clone().ok_or_else(|| anyhow::anyhow!(s::MODELS_LOADING))?;
        let hash = cs::write_config(&self.config, &self.draft, &list, self.cat, keep_changes)?;
        self.app_file.config_hash = Some(hash);
        self.app_file.settings = Some(self.draft.clone());
        self.app_file.save(&self.app_path)?;
        self.link.set_socket(socket_of(&self.config));
        self.show_dirty();
        Ok(())
    }

    // ------------------------------------------------------ translation --

    fn launch_options(&self) -> LaunchOptions {
        LaunchOptions {
            exe: tolmach_client::daemon::daemon_executable(),
            config: self.config.clone(),
            log_file: Some(self.log.clone()),
            capture_output: None,
        }
    }

    fn start_translation(&mut self) {
        if !self.config.exists() {
            if let Err(e) = self.save_settings(true) {
                self.error = Some(format!("{e:#}"));
                return;
            }
        }
        self.error = self.link.launch(&self.launch_options()).err().map(|e| format!("{e:#}"));
    }

    fn toggle(&mut self) {
        let translating = flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating();
        if translating {
            self.link.shutdown();
        } else {
            self.start_translation();
            self.ui().set_tab(0);
        }
    }

    fn restart(&mut self) {
        self.restarting = true;
        let (link, opts, tx) = (self.link.clone(), self.launch_options(), self.tx.clone());
        std::thread::spawn(move || {
            let r = link.restart_blocking(&opts, Duration::from_secs(40)).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Msg::Restarted(r));
        });
    }

    fn apply(&mut self) {
        match flow::apply_ask(self.config_state()) {
            flow::ApplyAsk::Nothing => self.do_apply(true),
            flow::ApplyAsk::Edited => self.ui().set_ask_edited(true),
            flow::ApplyAsk::ReadOnly => {}
        }
    }

    fn do_apply(&mut self, keep_changes: bool) {
        let ui = self.ui();
        // A config naming models that are not there would only fail to start.
        if !self.missing().is_some_and(|m| m.is_empty()) {
            ui.set_settings_note(s::DOWNLOAD_FIRST.into());
            return;
        }
        match self.save_settings(keep_changes) {
            Ok(()) => {
                ui.set_settings_note(s::APPLIED.into());
                let phase = self.link.view().phase().cloned();
                if flow::apply(phase.as_ref()) == flow::Apply::SaveAndRestart {
                    self.restart();
                }
            }
            Err(e) => ui.set_settings_note(format!("{e:#}").into()),
        }
        self.show_models();
    }

    /// Reset to automatic setup: a hand-written config goes through setup
    /// (it is kept as `.bak`); the app's own is written again from scratch.
    fn reset_setup(&mut self) {
        if self.app_file.settings.is_none() {
            self.start_setup();
        } else {
            self.do_apply(false);
            self.show_settings();
        }
    }

    // ------------------------------------------------------------- tick --

    fn tick(&mut self) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::ModelList(Ok(l)) => {
                    self.model_list = Some(l);
                    self.show_models();
                    self.update_nav();
                }
                Msg::ModelList(Err(e)) => self.ui().set_download_status(e.into()),
                Msg::Restarted(r) => {
                    self.restarting = false;
                    self.error = r.err();
                }
                Msg::Removed(r) => {
                    if let Err(e) = r {
                        self.ui().set_settings_note(e.into());
                    }
                    self.load_model_list();
                }
            }
        }
        if self.device_list.is_none() {
            match self.devices.view() {
                DevicesView::Ready(l) => {
                    self.device_list = Some(l);
                    self.ui().set_devices_note(s::HEADPHONES.into());
                    self.show_devices();
                }
                DevicesView::Failed(e) => {
                    self.device_list = Some(DeviceList::default());
                    self.ui().set_devices_note(format!("{} {e}", s::HEADPHONES).into());
                }
                DevicesView::Loading => {}
            }
        }
        self.poll_download();
        self.show_daemon();
    }

    fn show_daemon(&mut self) {
        if self.frozen {
            return;
        }
        let ui = self.ui();
        let v = self.link.view();
        let line = flow::state_line(v.status.as_ref(), v.exited.as_deref(), self.restarting);
        ui.set_translating(line.translating());
        ui.set_state_kind(match line.kind {
            flow::StateKind::Stopped => 0,
            flow::StateKind::Busy => 1,
            flow::StateKind::Running => 2,
            flow::StateKind::Failed => 3,
        });
        ui.set_state_text(line.text.into());
        let hint = if line.hint.is_empty() { self.error.clone().unwrap_or_default() } else { line.hint };
        ui.set_hint_text(hint.into());
        let note = v.status.as_ref().and_then(|st| flow::other_config_note(st, &self.config));
        ui.set_banner(note.unwrap_or_default().into());
        ui.set_offer_restart(note.is_some() && self.app_file.settings.is_some());
        let c = &v.conversation;
        if c.revision() != self.conversation_rev {
            self.conversation_rev = c.revision();
            sync_rows(&self.lines, line_items(&c.lines(), self.show()));
        }
    }

    // ----------------------------------------------------- conversation --

    fn show(&self) -> Show {
        if self.ui().get_show_theirs() { Show::Theirs } else { Show::Mine }
    }

    /// The conversation as text, for Copy all and Save….
    fn conversation_text(&self) -> String {
        let both = self.ui().get_save_both();
        transcript::to_text(self.link.view().conversation.lines(), self.show(), both, &chrono::Local)
    }

    fn copy_all(&self) {
        let text = self.conversation_text();
        let note = match arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
            Ok(()) => s::COPIED.to_string(),
            Err(e) => s::copy_failed(&e.to_string()),
        };
        self.ui().set_conversation_note(note.into());
    }

    fn write_conversation(&self, path: &std::path::Path) {
        let note = match std::fs::write(path, self.conversation_text()) {
            Ok(()) => s::saved(&path.display().to_string()),
            Err(e) => s::not_saved(&e.to_string()),
        };
        self.ui().set_conversation_note(note.into());
    }

    fn clear_conversation(&mut self) {
        self.link.view().conversation.clear();
        self.ui().set_conversation_note(SharedString::new());
        self.ui().set_follow(true);
    }

    // ------------------------------------------------------------ close --

    fn close_requested(&mut self) -> CloseRequestResponse {
        let ui = self.ui();
        let translating = flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating();
        match flow::close(translating, self.runner.is_some(), self.app_file.close_while_translating) {
            Close::Now => CloseRequestResponse::HideWindow,
            Close::StopFirst => {
                let _ = control::request(&self.link.socket(), &Request::Shutdown);
                CloseRequestResponse::HideWindow
            }
            Close::AskTranslating | Close::AskDownloading => {
                ui.set_ask_close_download(self.runner.is_some());
                ui.set_ask_close(true);
                CloseRequestResponse::KeepWindowShown
            }
        }
    }

    fn close_choice(&mut self, choice: i32) {
        let ui = self.ui();
        let downloading = self.runner.is_some();
        match choice {
            0 | 1 => {
                if downloading {
                    if let Some(r) = &self.runner {
                        r.cancel();
                    }
                } else {
                    if choice == 0 {
                        let _ = control::request(&self.link.socket(), &Request::Shutdown);
                    }
                    if ui.get_dont_ask() {
                        self.app_file.close_while_translating = Some(if choice == 0 { CloseChoice::Stop } else { CloseChoice::Keep });
                        let _ = self.app_file.save(&self.app_path);
                    }
                }
                let _ = slint::quit_event_loop();
            }
            _ => ui.set_ask_close(false),
        }
    }

    fn advanced(&self) {
        let exe = sibling_executable("tolmach-gui");
        if let Err(e) = tolmach_client::daemon::background_command(&exe).arg("-c").arg(&self.config).spawn() {
            self.ui().set_settings_note(format!("{}: {e}", exe.display()).into());
        }
    }

    fn remove_model(&self, id: String) {
        let (models, tx) = (self.models.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Removed(models.remove(&[id]).map_err(|e| format!("{e:#}"))));
        });
    }

    fn hand_choice(&mut self, choice: i32) {
        if choice == 0 {
            self.start_setup();
        } else {
            // keep it: remember the choice; Settings are read-only
            if let Ok(text) = std::fs::read_to_string(&self.config) {
                self.app_file.config_hash = Some(cs::config_hash(&text));
            }
            let _ = self.app_file.save(&self.app_path);
            self.show_main();
        }
    }
}

fn wire(ui: &AppWindow, app: &Rc<RefCell<App>>) {
    macro_rules! on {
        ($setter:ident, |$a:ident $(, $arg:ident)*| $body:expr) => {{
            let app = app.clone();
            ui.$setter(move |$($arg),*| {
                #[allow(unused_mut)]
                let mut $a = app.borrow_mut();
                $body
            });
        }};
    }
    on!(on_next, |a| a.next());
    on!(on_back, |a| a.back());
    on!(on_settings_changed, |a| a.settings_changed());
    on!(on_refresh_devices, |a| {
        a.device_list = None;
        a.devices.refresh();
    });
    on!(on_download, |a| a.start_download());
    on!(on_cancel_download, |a| {
        if let Some(r) = &a.runner {
            r.cancel();
        }
    });
    on!(on_toggle, |a| a.toggle());
    on!(on_restart_with_ours, |a| a.restart());
    on!(on_apply, |a| a.apply());
    on!(on_reset_setup, |a| a.reset_setup());
    on!(on_advanced, |a| a.advanced());
    on!(on_remove_model, |a, id| a.remove_model(id.to_string()));
    on!(on_hand_choice, |a, c| a.hand_choice(c));
    on!(on_close_choice, |a, c| a.close_choice(c));
    on!(on_edited_choice, |a, c| {
        a.ui().set_ask_edited(false);
        if c < 2 {
            a.do_apply(c == 0);
        }
    });
    on!(on_show_changed, |a| a.conversation_rev = u64::MAX);
    on!(on_copy_all, |a| a.copy_all());
    {
        // The save dialog runs its own event loop: the app is not borrowed
        // while it is open, so the timer can still run.
        let app = app.clone();
        ui.on_save_conversation(move || {
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(transcript::file_name(&chrono::Local::now()))
                .add_filter(s::SAVE_FILTER, &["txt"])
                .save_file()
            else {
                return;
            };
            app.borrow().write_conversation(&path);
        });
    }
    on!(on_clear_conversation, |a| a.clear_conversation());
    ui.on_open_url(|url| {
        let _ = open::that(url.as_str());
    });
    let app = app.clone();
    ui.window().on_close_requested(move || app.borrow_mut().close_requested());
}

/// Made-up lines for the snapshots: both directions, one waiting for its
/// translation, one not spoken.
fn sample_lines() -> Vec<ConvLine> {
    let now = tolmach_core::event::now_ms();
    let mk = |i: u64, me: bool, source: &str, translation: &str| {
        let mut l = ConvLine::new(if me { "me-to-them" } else { "them-to-me" });
        l.direction = Some(if me { Direction::Outgoing } else { Direction::Incoming });
        l.utterance = i;
        l.time_ms = now - 60_000 + i * 7_000;
        (l.source_lang, l.target_lang) = if me { (Lang::new("ru"), Lang::new("en")) } else { (Lang::new("en"), Lang::new("ru")) };
        l.source = source.into();
        l.translation = translation.into();
        l.source_final = true;
        l.translation_final = !translation.is_empty();
        l.spoken = !translation.is_empty();
        l
    };
    let mut skipped = mk(3, false, "And the second thing is the delivery date.", "И второе — это дата доставки.");
    (skipped.spoken, skipped.skipped) = (false, true);
    vec![
        mk(0, true, "Добрый день! Вы меня слышите?", "Good afternoon! Can you hear me?"),
        mk(1, false, "Yes, perfectly. Shall we start with the contract?", "Да, отлично. Начнём с договора?"),
        mk(2, true, "Да, давайте. У меня есть два вопроса по оплате.", "Yes, let's. I have two questions about the payment."),
        skipped,
        mk(4, true, "Хорошо, дата нас устраивает.", ""),
    ]
}

/// `TOLMACH_SHOT=<dir>`: a PNG of each setup step and of the main window,
/// then quits. The main window's states are shown, not run.
fn shots(ui: &AppWindow, app: &Rc<RefCell<App>>, dir: PathBuf) -> Timer {
    let _ = std::fs::create_dir_all(&dir);
    let step = std::cell::Cell::new(0);
    let (w, app) = (ui.as_weak(), app.clone());
    let t = Timer::default();
    t.start(TimerMode::Repeated, Duration::from_millis(700), move || {
        let ui = w.unwrap();
        let snap = |name: &str| {
            if let Ok(img) = ui.window().take_snapshot() {
                save_png(&dir.join(name), img.width(), img.height(), img.as_bytes());
            }
        };
        let n = step.get();
        match n {
            0 => {
                ui.set_screen(0);
                ui.set_step(0);
            }
            1..=5 => {
                app.borrow().update_nav();
                snap(&format!("setup-{n}.png"));
                ui.set_step(n);
            }
            6 => {
                app.borrow_mut().show_main();
                ui.set_screen(1);
                ui.set_tab(1);
            }
            7 => snap("main-settings.png"),
            8 => ui.set_tab(2),
            9 => snap("main-about.png"),
            10 => {
                app.borrow_mut().frozen = true;
                ui.set_tab(0);
                ui.set_translating(true);
                ui.set_state_kind(2);
                ui.set_state_text("Translating · Russian ⇄ English".into());
                let lines = sample_lines();
                sync_rows(&app.borrow().lines, line_items(&lines.iter().collect::<Vec<_>>(), Show::Mine));
            }
            11 => snap("conversation-mine.png"),
            12 => {
                let lines = sample_lines();
                ui.set_show_theirs(true);
                ui.set_follow(false);
                sync_rows(&app.borrow().lines, line_items(&lines.iter().collect::<Vec<_>>(), Show::Theirs));
            }
            13 => snap("conversation-theirs.png"),
            14 => ui.set_ask_clear(true),
            15 => snap("conversation-clear.png"),
            16 => {
                ui.set_ask_clear(false);
                ui.set_translating(false);
                // a failure with its hint, shown as the daemon would report it
                ui.set_state_kind(3);
                ui.set_state_text("Failed: model files missing: C:/…/gemma-4-E2B_q4_0-it.gguf".into());
                ui.set_hint_text("Download the models: tolmachd models download ast-gemma-4-e2b".into());
            }
            17 => snap("main-failed.png"),
            18 => {
                ui.set_ask_close_download(false);
                ui.set_ask_close(true);
            }
            19 => snap("close-guard.png"),
            20 => {
                ui.set_ask_close(false);
                ui.set_screen(2);
            }
            21 => snap("hand-config.png"),
            _ => {
                let _ = slint::quit_event_loop();
            }
        }
        step.set(n + 1);
    });
    t
}

fn save_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
    let Ok(file) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut w) = enc.write_header() {
        let _ = w.write_image_data(rgba);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn rows_change_in_place() {
        let m = VecModel::from(vec![1, 2, 3]);
        let rows = |m: &VecModel<i32>| m.iter().collect::<Vec<_>>();
        sync_rows(&m, vec![1, 2, 3, 4, 5]);
        assert_eq!(rows(&m), [1, 2, 3, 4, 5]);
        // the cap dropped the first two, the last changed, one more came
        sync_rows(&m, vec![3, 4, 50, 6]);
        assert_eq!(rows(&m), [3, 4, 50, 6]);
        // a line in the middle went (a partial that came to nothing)
        sync_rows(&m, vec![3, 50, 6]);
        assert_eq!(rows(&m), [3, 50, 6]);
        sync_rows(&m, Vec::new());
        assert_eq!(m.row_count(), 0);
    }
}
