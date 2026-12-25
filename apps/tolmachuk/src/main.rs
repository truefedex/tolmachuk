//! Tolmachuk, the simple app: setup, start and stop, settings, close guard,
//! the conversation and the computer check.
//!
//! It holds no audio or model code: `tolmachukd` translates (started next to
//! this executable), `tolmachukd models … --json` downloads, `tolmachukd devices
//! --json` lists devices, `tolmachukd sysinfo` and `selftest` check the
//! computer, all through `tolmachuk-client`. The decisions are in
//! `flow.rs`, tested without a window.
//!
//! `tolmachuk [-c CONFIG]`: the daemon config (default: the system's config
//! folder); `app.toml` sits beside it. For development:
//! `TOLMACHUK_CATALOG=config/dev-catalog/catalog.toml` (stub models) and
//! `TOLMACHUK_SHOT=<dir>` (saves a PNG of each screen, then quits).
// A window program on Windows, debug builds too: started from Explorer it
// opens no console. Started from a terminal, it writes to that one
// (`attach_console`).
#![windows_subsystem = "windows"]

slint::include_modules!();

mod credits;
mod flow;
mod i18n;
mod routing;
mod strings;
mod transcript;
// Linux has no tray icon yet: what draws and names it is unused there.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code, unused_imports))]
mod tray;

use flow::{Close, Slot, Step};
use transcript::{Mark, Show};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;
use strings as s;
use tolmachuk_client::autostart;
use tolmachuk_client::conversation::ConvLine;
use tolmachuk_client::daemon::{sibling_executable, DaemonLink, LaunchOptions};
use tolmachuk_client::audio_plugin::{self, PluginError};
use tolmachuk_client::devices::{DeviceCatalog, DevicesView};
use tolmachuk_client::text::Os;
use tolmachuk_client::runner::{Models, ModelsRunner, Outcome, SelftestRunner};
use tolmachuk_client::settings::{self as cs, AppFile, CloseChoice, ConfigState};
use tolmachuk_core::check::{self as ck, Level, SelftestEvent, SelftestReport, SysInfo};
use tolmachuk_core::config::{Config, Direction};
use tolmachuk_core::control::{self, DeviceList, Request};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::models::{Catalogue, Directions, ModelList, ModelsEvent, RecommendOptions};
use tolmachuk_core::setup::AppSettings;

const SLOTS: [Slot; 4] = [Slot::OutListen, Slot::OutSpeak, Slot::InListen, Slot::InSpeak];

/// Results of work done on other threads, read by the UI timer.
enum Msg {
    ModelList(Result<ModelList, String>),
    Restarted(Result<u32, String>),
    Removed(Result<(), String>),
    SysInfo(Result<SysInfo, String>),
    /// Installing (`false`) or removing (`true`) the audio plug-in ended.
    Plugin(bool, Result<(), PluginError>),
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
    /// Why the device list could not be read, if it could not.
    devices_error: Option<String>,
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
    /// The input meters while translating, changed in place so their bars
    /// move smoothly.
    meters: Rc<VecModel<MeterItem>>,
    /// Setup ends by starting translation.
    setup_from_scratch: bool,
    /// Shown under the state line until the next start (a start that failed
    /// before the daemon could say why).
    error: Option<String>,
    /// TOLMACHUK_SHOT shows made-up states: the daemon is not shown then.
    frozen: bool,
    /// This computer (`tolmachukd sysinfo`), read once at launch.
    sysinfo: Option<SysInfo>,
    /// The computer check while it runs.
    check: Option<SelftestRunner>,
    /// What the running check is kept under: read when it starts, since the
    /// settings may change while it runs.
    check_running_key: Option<String>,
    /// The config the check runs on, written from the settings being
    /// edited; removed when it ends.
    check_config: PathBuf,
    /// The check starts once translation has stopped.
    check_after_stop: bool,
    /// (session, with the others, step, steps) of each measuring phase.
    check_steps: Vec<(String, bool, usize, usize)>,
    check_status: String,
    /// The tray / menu bar icon, where the system has one. With it, the
    /// window's close button only hides the window.
    tray: Option<tray::Tray>,
    /// Hears a second start of the app (`None` in snapshots, or when the
    /// guard could not be set up).
    single: Option<tolmachuk_client::single::Listener>,
    /// The app starts at sign-in: the tray is its home.
    autostart: bool,
    /// The close question came from the tray's Quit: the app quits after it.
    quitting: bool,
    /// The audio plug-in is being installed or removed (macOS asks for a
    /// password meanwhile).
    plugin_busy: bool,
    /// What became of that, under its button.
    plugin_status: String,
}

fn main() -> Result<(), slint::PlatformError> {
    attach_console();
    let (config, hidden) = parse_args();
    let shot_dir = std::env::var_os("TOLMACHUK_SHOT");
    // One app per user: a second start shows the first one's window.
    let single = if shot_dir.is_none() {
        use tolmachuk_client::single;
        match single::claim(&single::path_beside(&socket_of(&config)), !hidden) {
            Ok(single::Instance::Running) => return Ok(()),
            Ok(single::Instance::First(l)) => Some(l),
            Err(e) => {
                eprintln!("tolmachuk: cannot tell whether Tolmachuk already runs: {e}");
                None
            }
        }
    } else {
        None
    };
    let ui = AppWindow::new()?;
    // Linux: the desktop finds the window's name and icon by it, in
    // scripts/linux/tolmachuk.desktop
    slint::set_xdg_app_id("tolmachuk")?;
    // the language before any text is set (Slint's needs the window)
    let chosen = AppFile::load(&AppFile::path_beside(&config)).ok().flatten().and_then(|a| a.ui_language);
    i18n::set(app_language(chosen.as_deref()));
    let app = Rc::new(RefCell::new(App::new(&ui, config)));
    app.borrow_mut().single = single;
    app.borrow_mut().open();
    wire(&ui, &app);

    let timer = Timer::default();
    {
        let app = app.clone();
        timer.start(TimerMode::Repeated, Duration::from_millis(250), move || app.borrow_mut().tick());
    }
    let with_tray = shot_dir.is_none();
    let _shots = shot_dir.map(|dir| shots(&ui, &app, dir.into()));
    // The tray icon is made once the event loop runs (macOS needs that).
    // Without one, a hidden start would leave no way back to the window.
    {
        let (app, ui_weak) = (app.clone(), ui.as_weak());
        Timer::single_shot(Duration::ZERO, move || {
            let tray = if with_tray { tray::Tray::new().ok() } else { None };
            let has = tray.is_some();
            if let Some(ui) = ui_weak.upgrade() {
                ui.set_has_tray(has || !with_tray);
            }
            app.borrow_mut().tray = tray;
            if !(hidden && has) {
                if let Some(ui) = ui_weak.upgrade() {
                    let _ = ui.show();
                }
            }
        });
    }
    // Hiding the window does not end the app: it quits by `quit_event_loop`.
    slint::run_event_loop_until_quit()
}

/// Messages go to the terminal the app was started from, if any. Output
/// redirected to a file or pipe keeps going there.
#[cfg(windows)]
fn attach_console() {
    use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
    // SAFETY: no arguments to check; it fails harmlessly without a parent console.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
fn attach_console() {}

/// The language to use, with `chosen` from Settings (`None`: the system's).
fn app_language(chosen: Option<&str>) -> &'static str {
    let env = std::env::var(i18n::LANG_ENV).ok();
    i18n::pick(env.as_deref(), chosen, i18n::system_language().as_deref())
}

/// The settings the setup starts with, for the system's language.
fn first_settings(cat: &Catalogue) -> Option<AppSettings> {
    flow::first_settings(cat, i18n::system_language().as_deref())
}

/// `tolmachuk [-c|--config PATH] [--hidden]`; `--hidden` (autostart) starts
/// in the tray, where there is one.
fn parse_args() -> (PathBuf, bool) {
    let (mut config, mut hidden) = (None, false);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--config" => {
                if let Some(p) = args.next() {
                    config = Some(std::path::absolute(&p).unwrap_or_else(|_| PathBuf::from(p)));
                }
            }
            tolmachuk_client::autostart::HIDDEN_ARG => hidden = true,
            _ => {}
        }
    }
    (config.unwrap_or_else(Config::default_path), hidden)
}

/// Windows keeps a background app's window behind the others; this works
/// because the second start allowed it (`AllowSetForegroundWindow`), or
/// the tray icon was just clicked.
#[cfg(windows)]
fn to_front(window: &slint::Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = window.window_handle();
    let Ok(h) = handle.window_handle() else { return };
    if let RawWindowHandle::Win32(w) = h.as_raw() {
        // SAFETY: a live window of this process.
        unsafe { windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(w.hwnd.get() as _) };
    }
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

fn credit_items(v: Vec<credits::Credit>) -> ModelRc<CreditItem> {
    model(
        v.into_iter()
            .map(|c| CreditItem {
                title: c.title.into(),
                detail: c.detail.into(),
                license: c.license.into(),
                license_url: c.license_url.into(),
                source_url: c.source_url.into(),
            })
            .collect(),
    )
}

/// Makes `m` hold `new`, row by row.
fn set_rows<T: Clone + PartialEq + 'static>(m: &VecModel<T>, new: Vec<T>) {
    use slint::Model;
    while m.row_count() > new.len() {
        m.remove(m.row_count() - 1);
    }
    for (i, item) in new.into_iter().enumerate() {
        if i >= m.row_count() {
            m.push(item);
        } else if m.row_data(i).as_ref() != Some(&item) {
            m.set_row_data(i, item);
        }
    }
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
            let style = tolmachuk_client::text::style(&r.lang);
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
                rtl: style.direction == tolmachuk_client::text::Direction::RightToLeft,
            }
        })
        .collect()
}

/// A check report (or none) into the check widgets.
fn show_report(ui: &AppWindow, report: Option<&SelftestReport>) {
    let Some(r) = report else {
        ui.set_check_level(-1);
        ui.set_check_headline(SharedString::new());
        ui.set_check_details(model(Vec::new()));
        return;
    };
    ui.set_check_level(match r.verdict.level {
        Level::Pass => 0,
        Level::Borderline => 1,
        // usable one direction at a time: a warning, not a failure
        Level::Fail if r.verdict.one_at_a_time == Some(Level::Pass) => 1,
        Level::Fail => 2,
        Level::Unknown => 3,
    });
    ui.set_check_headline(s::verdict_headline(&r.verdict).into());
    ui.set_check_details(strings(s::verdict_details(&r.verdict)));
}

impl App {
    fn new(ui: &AppWindow, config: PathBuf) -> App {
        let (tx, rx) = mpsc::channel();
        let log = if config == Config::default_path() {
            tolmachuk_client::daemon::default_log_file()
        } else {
            config.with_file_name("tolmachukd.log")
        };
        let w = ui.as_weak();
        let devices = DeviceCatalog::new(move || {
            let _ = w.upgrade_in_event_loop(|_| ());
        });
        let cat = Catalogue::builtin();
        let lines = Rc::new(VecModel::default());
        ui.set_lines(ModelRc::from(lines.clone()));
        let meters = Rc::new(VecModel::default());
        ui.set_meters(ModelRc::from(meters.clone()));
        App {
            lines,
            meters,
            ui: ui.as_weak(),
            cat,
            app_path: AppFile::path_beside(&config),
            check_config: config.with_file_name("computer-check.toml"),
            link: DaemonLink::start(socket_of(&config), || ()),
            config,
            log,
            app_file: AppFile::default(),
            draft: first_settings(cat).unwrap_or_else(|| AppSettings::new(Lang::new("en"), Lang::new("en"), Directions::Both)),
            my_langs: Vec::new(),
            partners: Vec::new(),
            choices: Vec::new(),
            devices,
            device_list: None,
            devices_error: None,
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
            sysinfo: None,
            check: None,
            check_running_key: None,
            check_after_stop: false,
            check_steps: Vec::new(),
            check_status: String::new(),
            tray: None,
            single: None,
            autostart: false,
            quitting: false,
            plugin_busy: false,
            plugin_status: String::new(),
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
        self.models.models_dir = self.app_file.models_dir.clone();
        self.autostart = std::env::current_exe().is_ok_and(|e| autostart::runs(&e));
        ui.set_autostart(self.autostart);
        ui.set_keep_in_tray(self.app_file.keep_in_tray);
        self.show_texts();
        let state = cs::config_state(Some(&self.app_file), &self.config, self.cat);
        let cfg = Config::load(&self.config).ok();
        match flow::launch(Some(&self.app_file).filter(|a| *a != &AppFile::default()), state, cfg.as_ref(), self.cat) {
            flow::Launch::Setup => self.start_setup(Step::Welcome),
            flow::Launch::Adopt(settings) => {
                self.app_file.settings = Some(*settings);
                let _ = self.app_file.save(&self.app_path);
                self.show_main();
            }
            flow::Launch::HandConfig => ui.set_screen(2),
            flow::Launch::Main => self.show_main(),
        }
        self.load_model_list();
        self.load_sysinfo();
        self.devices.refresh();
        ui.set_devices_note(s::DEVICES_LOADING().into());
    }

    /// Opens setup at `first`: the welcome for a new user, the languages for
    /// someone who already has settings.
    fn start_setup(&mut self, first: Step) {
        self.setup_from_scratch = true;
        if let Some(first) = first_settings(self.cat) {
            self.draft = self.app_file.settings.clone().unwrap_or(first);
        }
        let ui = self.ui();
        ui.set_screen(0);
        ui.set_step(first.index() as i32);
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
        let cat = self.cat;
        let option = |l: &Lang| s::language_label(l);
        ui.set_my_languages(strings(self.my_langs.iter().map(option)));
        ui.set_my_index(self.my_langs.iter().position(|l| *l == self.draft.my_language).unwrap_or(0) as i32);
        let mine = &self.draft.my_language;
        ui.set_their_languages(strings(self.partners.iter().map(option)));
        ui.set_their_index(self.partners.iter().position(|l| *l == self.draft.their_language).unwrap_or(0) as i32);
        let (tested, untested): (Vec<Lang>, Vec<Lang>) =
            flow::partners(cat, mine).into_iter().partition(|l| flow::pair_tested(cat, mine, l));
        let mut note = s::partners_note(mine, &tested, untested.len());
        if !flow::settings_tested(cat, &self.draft) {
            note = format!("{note}\n{}", s::NOT_TESTED_PAIR());
        }
        ui.set_partners_note(note.into());

        let ok = self.cat.directions_for(&self.draft.my_language, &self.draft.their_language, &RecommendOptions::OFFERED);
        ui.set_direction_ok(model(Directions::ALL.iter().map(|d| ok.contains(d)).collect()));
        ui.set_directions(Directions::ALL.iter().position(|d| *d == self.draft.directions).unwrap_or(0) as i32);
        let routes = self.draft.directions.routes(&self.draft.my_language, &self.draft.their_language);
        ui.set_show_out(routes.iter().any(|r| r.0 == Direction::Outgoing));
        ui.set_show_in(routes.iter().any(|r| r.0 == Direction::Incoming));
        ui.set_show_echo(self.echo_applies());
        self.show_devices();

        let state = self.config_state();
        let readonly = ui.get_screen() == 1 && (state == ConfigState::Foreign || self.app_file.settings.is_none());
        ui.set_settings_readonly(readonly);
        ui.set_settings_note(if readonly { s::HAND_CONFIG_READONLY().into() } else { SharedString::new() });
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
        ui.set_echo_cancel(self.draft.echo_cancel);
        self.show_devices_note();
        self.show_routing();
        self.show_dirty();
    }

    /// Whether a microphone could hear Tolmachuk: some direction listens to a
    /// microphone and some plays to speakers (as `Config::cancels_echo`).
    fn echo_applies(&self) -> bool {
        let routes: Vec<_> = self.draft.directions.routes(&self.draft.my_language, &self.draft.their_language).into_iter().map(|r| self.draft.route(r.0)).collect();
        routes.iter().any(|r| r.listen.is_physical()) && routes.iter().any(|r| r.speak.is_physical())
    }

    /// Below the devices: headphones or not, and why the list is empty.
    fn show_devices_note(&self) {
        if self.device_list.is_none() {
            return; // still looking (DEVICES_LOADING)
        }
        let headphones = if !self.echo_applies() {
            ""
        } else if self.draft.echo_cancel {
            s::HEADPHONES_AEC()
        } else {
            s::HEADPHONES()
        };
        let note = match &self.devices_error {
            Some(e) => format!("{headphones} {e}").trim_start().to_string(),
            None => headphones.to_string(),
        };
        self.ui().set_devices_note(note.into());
    }

    /// The Sound step's warnings and where the devices go in the call app.
    fn show_routing(&self) {
        let ui = self.ui();
        let os = Os::current();
        let notes = flow::route_notes(os, &self.draft, self.device_list.as_ref());
        let plugin = audio_plugin::state();
        // the same words for two choices (both listen to the default) once
        let mut texts: Vec<String> = Vec::new();
        for t in notes.iter().map(|n| s::route_note(n, os, plugin.installable())) {
            if !texts.contains(&t) {
                texts.push(t);
            }
        }
        let offer = flow::plugin_offer(&plugin, &notes);
        if offer == Some(flow::PluginOffer::Update) {
            texts.push(s::PLUGIN_OUTDATED().into());
        }
        ui.set_route_warnings(strings(texts));
        ui.set_plugin_action(offer.map(s::plugin_action).unwrap_or_default().into());
        ui.set_plugin_removable(flow::plugin_removable(&plugin));
        ui.set_plugin_busy(self.plugin_busy);
        ui.set_plugin_status(if self.plugin_busy { s::PLUGIN_BUSY() } else { &self.plugin_status }.into());
        let (mic, speaker) = flow::call_routes(&self.draft);
        let mut out_help = Vec::new();
        if mic {
            out_help.push(routing::mic_help(os));
        }
        if os == Os::MacOs {
            out_help.push(s::MIC_PERMISSION_MACOS().to_string());
        }
        ui.set_out_help(out_help.join("\n").into());
        ui.set_in_help(if speaker { routing::speaker_help(os) } else { String::new() }.into());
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
        self.draft.echo_cancel = ui.get_echo_cancel();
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
        let choices = flow::package_choices(self.cat, &self.draft);
        ui.set_package_choices(model(
            choices
                .iter()
                .map(|c| ChoiceRow {
                    label: s::package_place(c.direction, c.role).into(),
                    options: strings(c.options.iter().filter_map(|id| self.cat.get(id)).map(|p| {
                        s::package_option(p)
                    })),
                    current: c.current as i32,
                })
                .collect(),
        ));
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
            let langs: Vec<&str> = p.hears().iter().chain(p.speaks()).map(s::lang_name).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
            let chosen = [s::lang_name(&self.draft.my_language), s::lang_name(&self.draft.their_language)];
            rows.push(ModelRow {
                role: s::role(p.role).into(),
                name: p.name.clone().into(),
                languages: s::language_list(&langs, &chosen).into(),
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
        // memory, disk space and programs, before the download
        let space: u64 = missing.iter().flatten().filter_map(|id| self.cat.get(id)).map(|p| p.space_to_install()).sum();
        let sys = self.sysinfo.clone().unwrap_or_default();
        let found = ck::static_check(&set, space, &sys);
        ui.set_can_download(!found.blocks_download());
        let warnings = if self.sysinfo.is_some() { s::static_warnings(&found) } else { Vec::new() };
        if !self.frozen {
            ui.set_models_warning(warnings.join("\n").into());
        }
        ui.set_models_total(if ready { s::MODELS_USED().into() } else { s::models_needed(&s::size(to_download)).into() });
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
            ui.set_model_credits(credit_items(credits::models(list)));
            ui.set_models_folder(list.models_dir.display().to_string().into());
            let by_env = std::env::var_os("TOLMACHUK_MODELS").is_some_and(|d| !d.is_empty());
            ui.set_can_change_folder(!by_env);
            ui.set_folder_chosen(self.app_file.models_dir.is_some());
            let others: Vec<String> = list.other_dirs.iter().map(|d| d.display().to_string()).collect();
            ui.set_models_folder_note(
                if by_env {
                    s::MODELS_FOLDER_ENV().to_string()
                } else if others.is_empty() {
                    s::MODELS_FOLDER_NOTE().to_string()
                } else {
                    s::models_folder_also(&others)
                }
                .into(),
            );
        }
        self.show_check();
        if self.runner.is_none() {
            ui.set_download_status(if self.model_list.is_none() {
                s::MODELS_LOADING().into()
            } else if ready {
                s::MODELS_INSTALLED().into()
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
                Outcome::Done => Some(s::DOWNLOAD_DONE().into()),
                Outcome::Cancelled => Some(s::DOWNLOAD_CANCELLED().into()),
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
            None => self.finish_setup(true),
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

    /// Writes the config and `app.toml`, then opens the main screen and,
    /// with `start`, starts translation.
    fn finish_setup(&mut self, start: bool) {
        if let Err(e) = self.save_settings(true) {
            self.ui().set_setup_error(format!("{e:#}").into());
            return;
        }
        self.setup_from_scratch = false;
        self.show_main();
        if start {
            self.start_translation();
        }
        self.ui().set_tab(0);
    }

    /// The draft becomes the app's settings and the daemon config.
    fn save_settings(&mut self, keep_changes: bool) -> anyhow::Result<()> {
        let list = self.model_list.clone().ok_or_else(|| anyhow::anyhow!(s::MODELS_LOADING()))?;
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
            exe: tolmachuk_client::daemon::daemon_executable(),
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
        if self.check.is_some() || self.check_after_stop {
            return;
        }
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
            ui.set_settings_note(s::DOWNLOAD_FIRST().into());
            return;
        }
        match self.save_settings(keep_changes) {
            Ok(()) => {
                ui.set_settings_note(s::APPLIED().into());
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
            self.start_setup(Step::Languages);
        } else {
            self.do_apply(false);
            self.show_settings();
        }
    }

    // ------------------------------------------------------------- tick --

    fn tick(&mut self) {
        self.tray_actions();
        if self.single.as_ref().is_some_and(|l| l.take_show()) {
            self.show_window();
        }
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
                Msg::Plugin(removing, r) => {
                    self.plugin_busy = false;
                    self.plugin_status = s::plugin_result(removing, &r);
                    // Core Audio restarted: its device list is new
                    self.device_list = None;
                    self.devices.refresh();
                    self.show_routing();
                }
                Msg::SysInfo(r) => {
                    // without it the check still runs; only the warnings and
                    // the kept result need it
                    self.sysinfo = Some(r.unwrap_or_default());
                    self.show_models();
                }
            }
        }
        if self.check_after_stop && !self.translating() {
            self.run_check();
        }
        self.poll_check();
        if self.device_list.is_none() {
            match self.devices.view() {
                DevicesView::Ready(l) => {
                    self.device_list = Some(l);
                    self.devices_error = None;
                    self.show_devices();
                }
                DevicesView::Failed(e) => {
                    self.device_list = Some(DeviceList::default());
                    self.devices_error = Some(e.to_string());
                    self.show_devices_note();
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
        let meters = flow::meters(v.status.as_ref(), self.app_file.settings.as_ref());
        set_rows(
            &self.meters,
            meters
                .into_iter()
                .map(|m| MeterItem { label: m.label.into(), fill: m.fill, heard: m.heard, text: m.text.into() })
                .collect(),
        );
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
            Ok(()) => s::COPIED().to_string(),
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

    // --------------------------------------------------- computer check --

    fn translating(&self) -> bool {
        flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating()
    }

    /// Texts set once from Rust, and the language list (again after the
    /// language changes).
    fn show_texts(&self) {
        let ui = self.ui();
        ui.set_library_credits(credit_items(credits::libraries(Os::current())));
        ui.set_autostart_note(s::autostart_note(Os::current()).into());
        ui.set_keep_in_tray_text(s::keep_in_tray(Os::current()).into());
        ui.set_keep_in_tray_note(s::keep_in_tray_note(Os::current()).into());
        let system = i18n::LANGUAGES.iter().find(|(c, _)| *c == app_language(None)).map_or("English", |l| l.1);
        let mut names = vec![format!("{} ({system})", s::LANGUAGE_SYSTEM())];
        names.extend(i18n::LANGUAGES.iter().map(|(_, n)| n.to_string()));
        ui.set_ui_languages(strings(names));
        let chosen = self.app_file.ui_language.as_deref();
        ui.set_ui_language(chosen.and_then(|c| i18n::LANGUAGES.iter().position(|(l, _)| *l == c)).map_or(0, |i| i as i32 + 1));
    }

    /// The welcome step and Settings › Language: 0 = the system's, else one of [`i18n::LANGUAGES`].
    fn language_changed(&mut self, index: i32) {
        let chosen = usize::try_from(index - 1).ok().and_then(|i| i18n::LANGUAGES.get(i)).map(|(c, _)| c.to_string());
        if chosen == self.app_file.ui_language {
            return;
        }
        self.app_file.ui_language = chosen;
        let _ = self.app_file.save(&self.app_path);
        i18n::set(app_language(self.app_file.ui_language.as_deref()));
        // the texts set from Rust, in the new language
        self.show_texts();
        self.show_settings();
        self.show_models();
        self.devices.refresh();
        self.ui().set_devices_note(s::DEVICES_LOADING().into());
        self.conversation_rev = u64::MAX;
        if let Some(t) = &mut self.tray {
            t.retext();
        }
    }

    fn set_keep_in_tray(&mut self, on: bool) {
        self.app_file.keep_in_tray = on;
        if let Err(e) = self.app_file.save(&self.app_path) {
            self.ui().set_settings_note(format!("{e:#}").into());
        }
    }

    fn set_autostart(&mut self, on: bool) {
        let r = std::env::current_exe().map_err(anyhow::Error::from).and_then(|e| autostart::set(on, &e));
        match r {
            Ok(()) => self.autostart = on,
            Err(e) => {
                self.ui().set_autostart(!on);
                self.ui().set_settings_note(format!("{e:#}").into());
            }
        }
    }

    /// The person chose option `k` of place `i` on the Models page.
    fn choose_package(&mut self, i: usize, k: usize) {
        let choices = flow::package_choices(self.cat, &self.draft);
        if let Some(c) = choices.get(i) {
            if let Some(id) = c.options.get(k) {
                flow::choose_package(self.cat, &mut self.draft, c.direction, c.role, id);
            }
        }
        self.show_settings();
    }

    /// Another models folder (`None`: the system's own). Nothing is moved.
    fn set_models_dir(&mut self, dir: Option<PathBuf>) {
        self.app_file.models_dir = dir.clone();
        let _ = self.app_file.save(&self.app_path);
        self.models.models_dir = dir;
        self.model_list = None;
        self.load_model_list();
        self.load_sysinfo();
        self.show_models();
    }

    fn load_sysinfo(&self) {
        let (models, tx) = (self.models.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::SysInfo(models.sysinfo().map_err(|e| format!("{e:#}"))));
        });
    }

    /// A config written by hand is checked as it is; otherwise the
    /// settings being edited.
    fn checks_hand_config(&self) -> bool {
        self.app_file.settings.is_none() && self.ui().get_screen() == 1 && self.config.exists()
    }

    /// What the check's result depends on (see `cs::check_key`).
    fn check_key(&self) -> Option<String> {
        let sys = self.sysinfo.clone().unwrap_or_default();
        if self.checks_hand_config() {
            let text = std::fs::read_to_string(&self.config).ok()?;
            return Some(cs::check_key(&[format!("config {}", cs::config_hash(&text))], &sys));
        }
        let set = self.cat.model_set(self.draft.chains(self.cat).ok()?);
        Some(cs::check_key(&set.packages, &sys))
    }

    fn current_check(&self) -> Option<&SelftestReport> {
        self.app_file.check_for(&self.check_key()?)
    }

    fn checking(&self) -> bool {
        self.check.is_some() || self.check_after_stop
    }

    fn check_start(&self) -> flow::CheckStart {
        let ready = self.checks_hand_config() || self.missing().is_some_and(|m| m.is_empty());
        flow::check_start(self.translating(), ready, self.runner.is_some(), self.checking())
    }

    fn show_check(&self) {
        if self.frozen {
            return;
        }
        let ui = self.ui();
        let checking = self.checking();
        ui.set_checking(checking);
        ui.set_can_check(self.check_start() != flow::CheckStart::No);
        show_report(&ui, self.current_check());
        let status = if !checking && self.check_status.is_empty() && self.current_check().is_none() {
            s::CHECK_NONE().to_string()
        } else {
            self.check_status.clone()
        };
        ui.set_check_status(status.into());
        // phases not seen yet count as many steps as the first one
        let n = self.draft.directions.routes(&self.draft.my_language, &self.draft.their_language).len().max(1);
        let phases = if n > 1 { 2 * n } else { 1 };
        let done: usize = self.check_steps.iter().map(|p| p.2).sum();
        let mut total: usize = self.check_steps.iter().map(|p| p.3).sum();
        let guess = self.check_steps.first().map_or(3, |p| p.3);
        total += guess * phases.saturating_sub(self.check_steps.len());
        ui.set_check_progress(if total > 0 { done as f32 / total as f32 } else { 0.0 });
    }

    fn check_computer(&mut self) {
        match self.check_start() {
            flow::CheckStart::Run => self.run_check(),
            flow::CheckStart::AskStop => self.ui().set_ask_check_stop(true),
            flow::CheckStart::No => {}
        }
    }

    fn check_stop_choice(&mut self, choice: i32) {
        self.ui().set_ask_check_stop(false);
        if choice == 0 {
            self.link.shutdown();
            self.check_after_stop = true;
            self.check_status = s::STOPPING().into();
            self.show_check();
        }
    }

    fn run_check(&mut self) {
        self.check_after_stop = false;
        self.check_steps.clear();
        let config = if self.checks_hand_config() {
            self.config.clone()
        } else {
            let Some(list) = self.model_list.clone() else { return };
            let _ = std::fs::remove_file(&self.check_config);
            if let Err(e) = cs::write_config(&self.check_config, &self.draft, &list, self.cat, false) {
                self.check_status = s::check_failed(&format!("{e:#}"));
                self.show_check();
                return;
            }
            self.check_config.clone()
        };
        match self.models.selftest(&config, || ()) {
            Ok(r) => {
                self.check = Some(r);
                self.check_running_key = self.check_key();
                self.check_status = s::CHECK_LOADING().into();
            }
            Err(e) => self.check_status = s::check_failed(&format!("{e:#}")),
        }
        self.show_check();
    }

    fn poll_check(&mut self) {
        let Some(r) = self.check.clone() else { return };
        let mut changed = false;
        for ev in r.take_events() {
            changed = true;
            match ev {
                SelftestEvent::Loading { .. } => self.check_status = s::CHECK_LOADING().into(),
                SelftestEvent::Measuring { session, together, step, steps } => {
                    self.check_status = s::check_measuring(&session, together);
                    match self.check_steps.iter_mut().find(|p| p.0 == session && p.1 == together) {
                        Some(p) => (p.2, p.3) = (step, steps),
                        None => self.check_steps.push((session, together, step, steps)),
                    }
                }
                SelftestEvent::Report { report } => {
                    if let Some(key) = self.check_running_key.clone() {
                        self.app_file.computer_check = Some(cs::CheckRecord { key, report });
                        let _ = self.app_file.save(&self.app_path);
                    }
                }
                SelftestEvent::Error { .. } => {}
            }
        }
        if let Some(o) = r.outcome() {
            self.check = None;
            self.check_running_key = None;
            if self.check_config.exists() {
                let _ = std::fs::remove_file(&self.check_config);
            }
            self.check_status = match o {
                Outcome::Done => String::new(),
                Outcome::Cancelled => s::CHECK_CANCELLED().into(),
                Outcome::Failed(e) => s::check_failed(&e),
            };
            changed = true;
        }
        if changed {
            self.show_check();
        }
    }

    fn cancel_check(&mut self) {
        self.check_after_stop = false;
        if let Some(c) = &self.check {
            c.cancel();
        }
        self.show_check();
    }

    // ------------------------------------------------------------ close --

    /// A check cannot outlive the window: nobody would see its result, and it
    /// would keep the processor busy unseen. Called only once the window
    /// really closes (the close question may still keep it open).
    fn end_check(&mut self) {
        self.check_after_stop = false;
        if let Some(c) = self.check.take() {
            c.cancel();
            let _ = std::fs::remove_file(&self.check_config);
        }
    }

    /// The window's close button: asks first when something would stop,
    /// then quits, or hides in the tray ([`flow::after_close`]).
    fn close_requested(&mut self) -> CloseRequestResponse {
        if self.try_close(false) {
            CloseRequestResponse::HideWindow
        } else {
            CloseRequestResponse::KeepWindowShown
        }
    }

    /// The window goes: quit, or hide in the tray (never with `quit`, the
    /// tray menu's Quit).
    fn leave(&mut self, keeps_translating: bool, quit: bool) {
        // A check nobody sees would only keep the processor busy.
        self.end_check();
        let has_tray = self.tray.is_some() && !quit;
        match flow::after_close(has_tray, keeps_translating, self.autostart, self.app_file.keep_in_tray) {
            flow::AfterClose::Quit => {
                let _ = slint::quit_event_loop();
            }
            flow::AfterClose::Hide => {
                let _ = self.ui().hide();
            }
        }
    }

    /// Closes the window (`quit`: and the app), or asks first: the question
    /// shows in the window, which the caller keeps or makes visible.
    /// `true`: closing.
    fn try_close(&mut self, quit: bool) -> bool {
        let ui = self.ui();
        self.quitting = quit;
        let translating = flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating();
        match flow::close(translating, self.runner.is_some(), self.app_file.close_while_translating) {
            Close::Now => {
                self.leave(translating, quit);
                true
            }
            Close::StopFirst => {
                let _ = control::request(&self.link.socket(), &Request::Shutdown);
                self.leave(false, quit);
                true
            }
            Close::AskTranslating | Close::AskDownloading => {
                ui.set_ask_close_download(self.runner.is_some());
                ui.set_ask_close(true);
                false
            }
        }
    }

    fn show_window(&self) {
        let ui = self.ui();
        let _ = ui.show();
        // bring it to the front: winit has no other way through Slint
        ui.window().set_minimized(false);
        #[cfg(windows)]
        to_front(ui.window());
    }

    fn tray_actions(&mut self) {
        let Some(tray) = &mut self.tray else { return };
        let translating = flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating();
        tray.set_translating(translating);
        for a in tray.poll() {
            match a {
                tray::TrayAction::Show => self.show_window(),
                tray::TrayAction::Stop => {
                    if translating {
                        self.link.shutdown();
                    }
                }
                tray::TrayAction::Quit => {
                    if !self.try_close(true) {
                        self.show_window();
                    }
                }
            }
        }
    }

    fn close_choice(&mut self, choice: i32) {
        let ui = self.ui();
        let downloading = self.runner.is_some();
        match choice {
            0 | 1 => {
                self.end_check();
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
                ui.set_ask_close(false);
                let translating = flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating();
                // a stopped download leaves translation as it was
                let keeps = if downloading { translating } else { choice == 1 };
                let quit = self.quitting;
                self.leave(keeps, quit);
            }
            _ => ui.set_ask_close(false),
        }
    }

    fn advanced(&self) {
        let exe = sibling_executable("tolmachuk-gui");
        if let Err(e) = tolmachuk_client::daemon::background_command(&exe).arg("-c").arg(&self.config).spawn() {
            self.ui().set_settings_note(format!("{}: {e}", exe.display()).into());
        }
    }

    fn remove_model(&self, id: String) {
        let (models, tx) = (self.models.clone(), self.tx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Removed(models.remove(&[id]).map_err(|e| format!("{e:#}"))));
        });
    }

    /// Installs (or updates) or removes the audio plug-in; macOS asks for an
    /// administrator's password. Core Audio restarts, which a running
    /// translation would not survive.
    fn plugin(&mut self, removing: bool) {
        if self.plugin_busy {
            return;
        }
        if flow::state_line(self.link.view().status.as_ref(), None, self.restarting).translating() {
            self.plugin_status = s::PLUGIN_STOP_FIRST().into();
            self.show_routing();
            return;
        }
        self.plugin_busy = true;
        self.show_routing();
        let tx = self.tx.clone();
        let prompt = if removing { s::PLUGIN_PROMPT_REMOVE().to_string() } else { s::plugin_prompt_install() };
        std::thread::spawn(move || {
            let r = if removing { audio_plugin::remove(&prompt) } else { audio_plugin::install(&prompt) };
            let _ = tx.send(Msg::Plugin(removing, r));
        });
    }

    fn hand_choice(&mut self, choice: i32) {
        if choice == 0 {
            self.start_setup(Step::Languages);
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
    on!(on_finish_later, |a| a.finish_setup(false));
    on!(on_settings_changed, |a| a.settings_changed());
    on!(on_refresh_devices, |a| {
        a.device_list = None;
        a.devices.refresh();
    });
    on!(on_plugin, |a| a.plugin(false));
    on!(on_remove_plugin, |a| a.plugin(true));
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
                .add_filter(s::SAVE_FILTER(), &["txt"])
                .save_file()
            else {
                return;
            };
            app.borrow().write_conversation(&path);
        });
    }
    on!(on_clear_conversation, |a| a.clear_conversation());
    on!(on_default_models_folder, |a| a.set_models_dir(None));
    on!(on_autostart_toggled, |a, on| a.set_autostart(on));
    on!(on_keep_in_tray_toggled, |a, on| a.set_keep_in_tray(on));
    on!(on_language_changed, |a, i| a.language_changed(i));
    on!(on_choose_package, |a, i, k| a.choose_package(i.max(0) as usize, k.max(0) as usize));
    {
        // a dialog with its own event loop, as Save…
        let app = app.clone();
        ui.on_choose_models_folder(move || {
            let Some(dir) = rfd::FileDialog::new().pick_folder() else { return };
            app.borrow_mut().set_models_dir(Some(dir));
        });
    }
    on!(on_check_computer, |a| a.check_computer());
    on!(on_cancel_check, |a| a.cancel_check());
    on!(on_check_stop_choice, |a, c| a.check_stop_choice(c));
    ui.on_open_url(|url| {
        let _ = open::that(url.as_str());
    });
    let app = app.clone();
    ui.window().on_close_requested(move || app.borrow_mut().close_requested());
}

/// Made-up lines for the snapshots: both directions, one waiting for its
/// translation, one not spoken.
fn sample_lines() -> Vec<ConvLine> {
    let now = tolmachuk_core::event::now_ms();
    let mk = |i: u64, me: bool, source: &str, translation: &str| {
        let mut l = ConvLine::new(if me { "me-to-them" } else { "them-to-me" });
        l.direction = Some(if me { Direction::Outgoing } else { Direction::Incoming });
        l.utterance = i;
        l.time_ms = now - 60_000 + i * 7_000;
        (l.source_lang, l.target_lang) = if me { (Lang::new("uk"), Lang::new("en")) } else { (Lang::new("en"), Lang::new("uk")) };
        l.source = source.into();
        l.translation = translation.into();
        l.source_final = true;
        l.translation_final = !translation.is_empty();
        l.spoken = !translation.is_empty();
        l
    };
    let mut skipped = mk(3, false, "And the second thing is the delivery date.", "І друге — це дата доставки.");
    (skipped.spoken, skipped.skipped) = (false, true);
    vec![
        mk(0, true, "Добрий день! Ви мене чуєте?", "Good afternoon! Can you hear me?"),
        mk(1, false, "Yes, perfectly. Shall we start with the contract?", "Так, чудово. Почнемо з договору?"),
        mk(2, true, "Так, давайте. У мене є два питання щодо оплати.", "Yes, let's. I have two questions about the payment."),
        skipped,
        mk(4, true, "Добре, дата нас влаштовує.", ""),
    ]
}

/// Made-up check reports for the snapshots.
fn sample_report(level: Level) -> SelftestReport {
    use tolmachuk_core::check::{DirectionResult, Timing};
    use tolmachuk_core::setup::{INCOMING_SESSION, OUTGOING_SESSION};
    let (alone, together) = match level {
        Level::Pass => ((0.38, 2_700.0), (0.52, 2_900.0)),
        Level::Borderline => ((0.5, 3_300.0), (0.78, 4_100.0)),
        _ => ((0.62, 3_900.0), (1.15, 6_800.0)),
    };
    let t = |(rtf, e2e)| Timing { rtf, end_to_end_ms: e2e, phrases: 2, ..Timing::default() };
    let d = |session: &str, out: bool| DirectionResult {
        session: session.into(),
        direction: Some(if out { Direction::Outgoing } else { Direction::Incoming }),
        source_lang: Lang::new(if out { "uk" } else { "en" }),
        target_lang: Lang::new(if out { "en" } else { "uk" }),
        chain: "ast".into(),
        problem: None,
        alone: Some(t(alone)),
        together: Some(t(together)),
        heard: String::new(),
        translated: String::new(),
    };
    let results = vec![d(OUTGOING_SESSION, true), d(INCOMING_SESSION, false)];
    SelftestReport { verdict: ck::verdict(&results, false), results, speech: String::new() }
}

/// `TOLMACHUK_SHOT=<dir>`: a PNG of each setup step and of the main window,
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
                app.borrow().update_nav();
            }
            // setup-0 is the welcome, the others as numbered in the window
            1..=6 => {
                snap(&format!("setup-{}.png", n - 1));
                ui.set_step(n);
                app.borrow().update_nav();
            }
            7 => {
                snap("setup-6.png");
                app.borrow_mut().show_main();
                ui.set_screen(1);
                ui.set_tab(1);
            }
            8 => snap("main-settings.png"),
            9 => ui.set_tab(2),
            10 => snap("main-about.png"),
            11 => {
                app.borrow_mut().frozen = true;
                ui.set_tab(0);
                ui.set_translating(true);
                ui.set_state_kind(2);
                ui.set_state_text("Translating · Ukrainian ⇄ English".into());
                let lines = sample_lines();
                sync_rows(&app.borrow().lines, line_items(&lines.iter().collect::<Vec<_>>(), Show::Mine));
            }
            12 => snap("conversation-mine.png"),
            13 => {
                let lines = sample_lines();
                ui.set_show_theirs(true);
                ui.set_follow(false);
                sync_rows(&app.borrow().lines, line_items(&lines.iter().collect::<Vec<_>>(), Show::Theirs));
            }
            14 => snap("conversation-theirs.png"),
            15 => ui.set_ask_clear(true),
            16 => snap("conversation-clear.png"),
            17 => {
                ui.set_ask_clear(false);
                ui.set_translating(false);
                // a failure with its hint, shown as the daemon would report it
                ui.set_state_kind(3);
                ui.set_state_text("Failed: model files missing: C:/…/gemma-4-E2B_q4_0-it.gguf".into());
                ui.set_hint_text("Download the models: tolmachukd models download ast-gemma-4-e2b".into());
            }
            18 => snap("main-failed.png"),
            19 => {
                ui.set_ask_close_download(false);
                ui.set_ask_close(true);
            }
            20 => snap("close-guard.png"),
            21 => {
                ui.set_ask_close(false);
                ui.set_screen(2);
            }
            22 => snap("hand-config.png"),
            23 => {
                // made-up check results, through the real texts
                app.borrow_mut().frozen = true;
                ui.set_screen(0);
                ui.set_step(Step::Check.index() as i32);
                ui.set_checking(false);
                ui.set_can_check(true);
                ui.set_check_status(SharedString::new());
                show_report(&ui, Some(&sample_report(Level::Pass)));
            }
            24 => snap("check-pass.png"),
            25 => show_report(&ui, Some(&sample_report(Level::Borderline))),
            26 => snap("check-borderline.png"),
            27 => show_report(&ui, Some(&sample_report(Level::Fail))),
            28 => snap("check-fail.png"),
            29 => {
                ui.set_checking(true);
                ui.set_check_progress(0.4);
                ui.set_check_status(s::check_measuring(tolmachuk_core::setup::OUTGOING_SESSION, true).into());
            }
            30 => snap("check-running.png"),
            31 => {
                ui.set_checking(false);
                ui.set_step(Step::Models.index() as i32);
                let found = ck::StaticCheck {
                    disk_short: None,
                    ram_short: None,
                    ram_busy: Some((5_500, 3_400)),
                    missing: vec!["espeak-ng".into()],
                };
                ui.set_models_warning(s::static_warnings(&found).join("\n").into());
            }
            32 => snap("models-warning.png"),
            33 => {
                // made-up routing problems, through the real texts
                ui.set_models_warning(SharedString::new());
                ui.set_step(Step::Devices.index() as i32);
                let os = Os::current();
                let notes = [flow::RouteNote::Missing { mic: true, speaker: true }, flow::RouteNote::SameMicrophone];
                ui.set_route_warnings(strings(notes.iter().map(|n| s::route_note(n, os, os == Os::MacOs))));
                if os == Os::MacOs {
                    ui.set_plugin_action(s::PLUGIN_INSTALL().into());
                }
                ui.set_out_help(routing::mic_help(os).into());
                ui.set_in_help(routing::speaker_help(os).into());
            }
            34 => snap("sound-warnings.png"),
            35 => {
                ui.set_screen(1);
                ui.set_tab(0);
                ui.set_translating(true);
                ui.set_state_kind(2);
                ui.set_state_text("Translating · Ukrainian ⇄ English".into());
                ui.set_hint_text(SharedString::new());
                let item = |label: &str, db: f32, hears: &str| {
                    let (fill, heard) = flow::meter(Some(db));
                    MeterItem { label: label.into(), fill, heard, text: if heard { hears } else { s::METER_QUIET() }.into() }
                };
                set_rows(
                    &app.borrow().meters,
                    vec![item(s::METER_ME(), -22.0, s::HEAR_YOU()), item(s::METER_THEM(), -70.0, s::HEAR_CALL())],
                );
            }
            36 => snap("main-meters.png"),
            37 => {
                set_rows(&app.borrow().meters, Vec::new());
                ui.set_translating(false);
                ui.set_tab(1);
                // tall, so the end of Settings (models folder, starting) shows
                ui.window().set_size(slint::LogicalSize::new(760.0, 2000.0));
            }
            38 => snap("settings-tall.png"),
            39 => {
                ui.window().set_size(slint::LogicalSize::new(760.0, 900.0));
                app.borrow().show_models();
                ui.set_screen(0);
                ui.set_step(Step::Models.index() as i32);
            }
            40 => snap("models-choice.png"),
            41 => {
                // the larger model chosen: not installed yet, so Download
                let mut a = app.borrow_mut();
                let i = flow::package_choices(a.cat, &a.draft)
                    .first()
                    .and_then(|c| c.options.iter().position(|o| o != &c.options[c.current]));
                if let Some(k) = i {
                    a.choose_package(0, k);
                }
                a.update_nav();
            }
            42 => snap("models-chosen.png"),
            43 => {
                let mut a = app.borrow_mut();
                a.show_main();
                ui.set_screen(1);
                ui.set_tab(1);
                // the same choice on the Settings page
                let i = flow::package_choices(a.cat, &a.draft)
                    .first()
                    .and_then(|c| c.options.iter().position(|o| o != &c.options[c.current]));
                if let Some(k) = i {
                    a.choose_package(0, k);
                }
                ui.window().set_size(slint::LogicalSize::new(760.0, 2000.0));
            }
            44 => snap("settings-chosen.png"),
            45 => {
                // the language changed in Settings while the app runs
                app.borrow_mut().language_changed(3);
                ui.set_ui_language(3);
            }
            46 => snap("settings-switched.png"),
            47 => {
                // and back to English
                app.borrow_mut().language_changed(1);
                ui.set_ui_language(1);
            }
            48 => snap("settings-english.png"),
            49 => {
                app.borrow_mut().language_changed(0);
                ui.set_ui_language(0);
            }
            50 => {
                // the language chosen on the welcome step
                ui.window().set_size(slint::LogicalSize::new(620.0, 480.0));
                ui.set_screen(0);
                ui.set_step(Step::Welcome.index() as i32);
                app.borrow_mut().language_changed(2);
                app.borrow().update_nav();
            }
            51 => snap("welcome-switched.png"),
            52 => app.borrow_mut().language_changed(0),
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
