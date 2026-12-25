//! The app's decisions, in plain Rust (no Slint types), so they are tested:
//! what opens on launch, the setup steps, what Apply does, the close guard,
//! the device choices and the state line.

use crate::strings as s;
use std::path::{Path, PathBuf};
use tolmachuk_client::audio_plugin::PluginState;
use tolmachuk_client::settings::{AppFile, CloseChoice, ConfigState};
use tolmachuk_client::text::Os;
use tolmachuk_core::config::{Config, Direction, EngineRole, Endpoint};
use tolmachuk_core::control::{DeviceList, Phase, Status};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::models::{Catalogue, ChainPlan, Directions, RecommendOptions};
use tolmachuk_core::setup::{read_back, AppSettings, Route};

// ------------------------------------------------------------- launch ----

#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    /// Nothing set up yet.
    Setup,
    /// No `app.toml`, but a config the app can read (`tolmachukd setup`, an
    /// older app): its settings become the app's.
    Adopt(Box<AppSettings>),
    /// No `app.toml`, and a config written by hand: set up automatically
    /// (the old file is kept as `.bak`) or keep using it as it is.
    HandConfig,
    Main,
}

pub fn launch(app: Option<&AppFile>, state: ConfigState, cfg: Option<&Config>, cat: &Catalogue) -> Launch {
    if app.is_some_and(|a| a.settings.is_some()) {
        return Launch::Main;
    }
    // "Keep my settings" was chosen for a hand-written config earlier
    if app.is_some_and(|a| a.config_hash.is_some()) && state != ConfigState::Missing {
        return Launch::Main;
    }
    match state {
        ConfigState::Missing => Launch::Setup,
        _ => match cfg.and_then(|c| read_back(c, cat)) {
            Some(settings) => Launch::Adopt(Box::new(settings)),
            None => Launch::HandConfig,
        },
    }
}

/// A note when the running daemon was started with another config than
/// ours (the app then offers to restart it with its own settings).
pub fn other_config_note(status: &Status, ours: &Path) -> Option<&'static str> {
    match &status.config_path {
        None => Some(s::NO_CONFIG_PATH()),
        Some(p) if same_path(p, ours) => None,
        Some(_) => Some(s::OTHER_CONFIG()),
    }
}

/// The same file, also written differently (case on Windows, `..`).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| resolved(p));
        let t = p.to_string_lossy().replace('\\', "/");
        let t = t.trim_start_matches("//?/").to_string();
        if cfg!(windows) {
            t.to_lowercase()
        } else {
            t
        }
    };
    norm(a) == norm(b)
}

/// `p` absolute, for a path `canonicalize` refuses (a folder in it is
/// missing, as in `x/..`): `..` dropped by name, and the nearest folder that
/// exists resolved, since it may be a link (`/var` is `/private/var` on macOS).
fn resolved(p: &Path) -> PathBuf {
    use std::path::Component;
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
    let mut lexical = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            c => lexical.push(c),
        }
    }
    let mut rest = Vec::new();
    let mut base = lexical.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(base) {
            return rest.iter().rev().fold(real, |acc, name| acc.join(name));
        }
        match (base.parent(), base.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                base = parent;
            }
            _ => return lexical,
        }
    }
}

// -------------------------------------------------------------- setup ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// What the app does, before the first question.
    Welcome,
    Languages,
    Directions,
    Devices,
    Models,
    /// The computer check: can be skipped.
    Check,
    Ready,
}

impl Step {
    pub const ALL: [Step; 7] =
        [Step::Welcome, Step::Languages, Step::Directions, Step::Devices, Step::Models, Step::Check, Step::Ready];

    pub fn index(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
    pub fn from_index(i: usize) -> Step {
        Step::ALL.get(i).copied().unwrap_or(Step::Welcome)
    }
    pub fn next(self) -> Option<Step> {
        Step::ALL.get(self.index() + 1).copied()
    }
    pub fn back(self) -> Option<Step> {
        self.index().checked_sub(1).map(Step::from_index)
    }
    /// Whether Next may be pressed: the languages make a set, the models
    /// are installed.
    pub fn can_leave(self, settings_ok: bool, models_ready: bool) -> bool {
        match self {
            Step::Languages | Step::Directions | Step::Devices => settings_ok,
            Step::Models => settings_ok && models_ready,
            Step::Welcome | Step::Check | Step::Ready => true,
        }
    }
}

/// Languages for "I speak", by name.
pub fn my_languages(cat: &Catalogue) -> Vec<Lang> {
    let mut v = cat.my_languages(&RecommendOptions::OFFERED);
    v.sort_by(|a, b| a.english_name().cmp(b.english_name()));
    v
}

/// Whether `mine` and `theirs` were tried together, in some direction.
pub fn pair_tested(cat: &Catalogue, mine: &Lang, theirs: &Lang) -> bool {
    Directions::ALL.iter().any(|d| cat.works(mine, theirs, *d, &RecommendOptions::default()))
}

/// Whether everything the settings would run was tried: the pair, the
/// directions and the chosen packages.
pub fn settings_tested(cat: &Catalogue, st: &AppSettings) -> bool {
    st.chains(cat).is_ok_and(|c| cat.model_set(c).tested)
}

/// Languages for "They speak" next to `mine`, for any choice of directions
/// (the directions step then offers only the choices that work).
pub fn partners(cat: &Catalogue, mine: &Lang) -> Vec<Lang> {
    let opts = RecommendOptions::OFFERED;
    let mut v: Vec<Lang> = Vec::new();
    for d in Directions::ALL {
        for l in cat.partners(mine, d, &opts) {
            if !v.contains(&l) {
                v.push(l);
            }
        }
    }
    v.sort_by(|a, b| a.english_name().cmp(b.english_name()));
    v
}

/// The language offered where the system's cannot decide: "I speak" on an
/// English system, "They speak" for someone who speaks English.
const FALLBACK_LANGUAGE: &str = "uk";

/// The first settings offered. "I speak" is the system's language
/// (`system`, e.g. "de-DE"); [`FALLBACK_LANGUAGE`] when that is English (the
/// usual partner), unknown or not in the catalogue. Never the first of a
/// list by name: that would choose a language nobody asked for.
pub fn first_settings(cat: &Catalogue, system: Option<&str>) -> Option<AppSettings> {
    let langs = my_languages(cat);
    let find = |l: Lang| langs.iter().find(|x| x.same_language(&l));
    let mine = system
        .map(Lang::new)
        .filter(|l| l.base() != "en")
        .and_then(find)
        .or_else(|| find(Lang::new(FALLBACK_LANGUAGE)))
        .or(langs.first())?
        .clone();
    let theirs = partner_for(cat, &mine)?;
    let dirs = cat.directions_for(&mine, &theirs, &RecommendOptions::OFFERED);
    Some(AppSettings::new(mine, theirs, dirs.first().copied().unwrap_or_default()))
}

/// The partner to start with: English, else [`FALLBACK_LANGUAGE`] (also
/// untested: the note under the lists says so), else the first pair tested
/// both ways, else one way, else the first.
fn partner_for(cat: &Catalogue, mine: &Lang) -> Option<Lang> {
    let ps = partners(cat, mine);
    let both = |l: &&Lang| cat.works(mine, l, Directions::Both, &RecommendOptions::default());
    ps.iter()
        .find(|l| l.as_str() == "en")
        .or_else(|| ps.iter().find(|l| l.as_str() == FALLBACK_LANGUAGE))
        .or_else(|| ps.iter().find(both))
        .or_else(|| ps.iter().find(|l| pair_tested(cat, mine, l)))
        .or(ps.first())
        .cloned()
}

/// After the languages change: keep the partner and directions if they
/// still work, else the first that do. The chosen packages stay wherever
/// they still fit.
pub fn fix_choice(cat: &Catalogue, s: &mut AppSettings) {
    if !partners(cat, &s.my_language).contains(&s.their_language) {
        if let Some(l) = partner_for(cat, &s.my_language) {
            s.their_language = l;
        }
    }
    let dirs = cat.directions_for(&s.my_language, &s.their_language, &RecommendOptions::OFFERED);
    if !dirs.contains(&s.directions) {
        if let Some(d) = dirs.first() {
            s.directions = *d;
        }
    }
    if s.packages.is_some() && s.chains(cat).is_err() {
        carry_packages(cat, s);
    }
}

/// Moves the chosen packages to languages or directions they were not chosen
/// for: the translation model stays where it translates the new pair (that of
/// the same direction first), a voice where its language is still spoken. The
/// rest is what the recommender picks.
fn carry_packages(cat: &Catalogue, s: &mut AppSettings) {
    let Some(old) = s.packages.take() else { return };
    let Ok(mut chains) = s.chains(cat) else { return };
    for c in chains.iter_mut().filter(|c| c.ast.is_some()) {
        let fits = |role: EngineRole, id: &String| {
            cat.alternatives(role, &c.source, &c.target).iter().any(|p| p.role == role && p.id == *id)
        };
        let same = old.iter().filter(|o| o.direction == c.direction);
        let other = old.iter().filter(|o| o.direction != c.direction);
        let ast = same.chain(other).filter_map(|o| o.ast.as_ref()).find(|id| fits(EngineRole::Ast, id)).cloned();
        let tts = old
            .iter()
            .filter(|o| o.target.same_language(&c.target))
            .filter_map(|o| o.tts.as_ref())
            .find(|id| fits(EngineRole::Tts, id))
            .cloned();
        c.ast = ast.or(c.ast.take());
        c.tts = tts.or(c.tts.take());
    }
    keep_packages(cat, s, chains);
}

/// Makes `chains` the chosen packages; what the recommender picks anyway is
/// no choice to keep.
fn keep_packages(cat: &Catalogue, s: &mut AppSettings, chains: Vec<ChainPlan>) {
    let recommended = cat.recommend(&s.my_language, &s.their_language, s.directions, &RecommendOptions::OFFERED).ok();
    s.packages = if recommended.is_some_and(|r| r.chains == chains) { None } else { Some(chains) };
}

/// A place of a direction with more than one package to choose from.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageChoice {
    pub direction: Direction,
    pub role: EngineRole,
    /// Package ids, as [`Catalogue::alternatives`] orders them.
    pub options: Vec<String>,
    pub current: usize,
    /// What the recommender picks for this place.
    pub recommended: Option<String>,
}

/// The places of `st` where a person can choose another package.
pub fn package_choices(cat: &Catalogue, st: &AppSettings) -> Vec<PackageChoice> {
    let Ok(chains) = st.chains(cat) else { return Vec::new() };
    let recommended = cat.recommend(&st.my_language, &st.their_language, st.directions, &RecommendOptions::OFFERED).ok();
    let mut v = Vec::new();
    for (i, c) in chains.iter().enumerate() {
        let rec = recommended.as_ref().and_then(|r| r.chains.get(i));
        let places = [
            (EngineRole::Ast, c.ast.clone(), rec.and_then(|r| r.ast.clone())),
            (EngineRole::Tts, c.tts.clone(), rec.and_then(|r| r.tts.clone())),
        ];
        for (role, current, recommended) in places {
            let Some(current) = current else { continue };
            let options: Vec<String> = cat.alternatives(role, &c.source, &c.target).iter().map(|p| p.id.clone()).collect();
            if options.len() < 2 {
                continue;
            }
            let current = options.iter().position(|o| *o == current).unwrap_or(0);
            v.push(PackageChoice { direction: c.direction, role, options, current, recommended });
        }
    }
    v
}

/// Puts package `id` in `role`'s place of `direction`. One translation
/// model serves both directions when it can: choosing it for one direction
/// chooses it for the other too, so only one is loaded.
pub fn choose_package(cat: &Catalogue, st: &mut AppSettings, direction: Direction, role: EngineRole, id: &str) {
    let Ok(mut chains) = st.chains(cat) else { return };
    for c in chains.iter_mut() {
        let this = c.direction == direction;
        let fits = cat.alternatives(role, &c.source, &c.target).iter().any(|p| p.id == id);
        if !fits || !(this || role == EngineRole::Ast) {
            continue;
        }
        match role {
            EngineRole::Ast => c.ast = Some(id.to_string()),
            EngineRole::Tts => c.tts = Some(id.to_string()),
            _ => {}
        }
    }
    keep_packages(cat, st, chains);
}

// -------------------------------------------------------------- apply ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Apply {
    /// Write the config; it is used at the next start.
    Save,
    /// Write it and restart the running translation.
    SaveAndRestart,
}

pub fn apply(phase: Option<&Phase>) -> Apply {
    match phase {
        Some(Phase::Starting { .. } | Phase::Running) => Apply::SaveAndRestart,
        _ => Apply::Save,
    }
}

/// What Apply asks first, from the state of the config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyAsk {
    /// Write over it, keeping its tuning.
    Nothing,
    /// Changed outside the app: keep those changes or reset?
    Edited,
    /// Settings are read-only (a hand-written config): only a reset writes.
    ReadOnly,
}

pub fn apply_ask(state: ConfigState) -> ApplyAsk {
    match state {
        ConfigState::Missing | ConfigState::Ours => ApplyAsk::Nothing,
        ConfigState::Edited => ApplyAsk::Edited,
        ConfigState::Foreign => ApplyAsk::ReadOnly,
    }
}

// ----------------------------------------------------- computer check ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckStart {
    Run,
    /// It loads the models itself and measures their speed: translation is
    /// stopped first, after asking.
    AskStop,
    /// Not now: the models are not all there, a download or a check runs.
    No,
}

pub fn check_start(translating: bool, models_ready: bool, downloading: bool, checking: bool) -> CheckStart {
    if !models_ready || downloading || checking {
        CheckStart::No
    } else if translating {
        CheckStart::AskStop
    } else {
        CheckStart::Run
    }
}

// -------------------------------------------------------- close guard ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Close {
    /// Close at once (translation, if any, keeps running).
    Now,
    /// Stop translation, then close.
    StopFirst,
    /// Ask whether to stop translation.
    AskTranslating,
    /// Ask whether to stop the download (it resumes next time). A download
    /// cannot outlive the window: its progress goes to a pipe the app holds.
    AskDownloading,
}

pub fn close(translating: bool, downloading: bool, remembered: Option<CloseChoice>) -> Close {
    if downloading {
        return Close::AskDownloading;
    }
    if !translating {
        return Close::Now;
    }
    match remembered {
        Some(CloseChoice::Stop) => Close::StopFirst,
        Some(CloseChoice::Keep) => Close::Now,
        None => Close::AskTranslating,
    }
}

/// What the window's going away does to the app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterClose {
    Quit,
    /// Hide in the tray / menu bar: the app stays.
    Hide,
}

/// The tray is the place of a translation that keeps running with the
/// window closed, and the app's home when it starts at sign-in or when the
/// person chose to keep it there (`keep_in_tray`). Otherwise closing the
/// window quits, as without a tray.
pub fn after_close(has_tray: bool, keeps_translating: bool, autostart: bool, keep_in_tray: bool) -> AfterClose {
    if has_tray && (keeps_translating || autostart || keep_in_tray) {
        AfterClose::Hide
    } else {
        AfterClose::Quit
    }
}

// ------------------------------------------------------------ devices ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// What I say: where Tolmachuk listens.
    OutListen,
    /// What I say: where the translation goes.
    OutSpeak,
    /// What they say: where Tolmachuk listens.
    InListen,
    /// What they say: where the translation goes.
    InSpeak,
}

impl Slot {
    pub fn get(self, s: &AppSettings) -> &Endpoint {
        match self {
            Slot::OutListen => &s.outgoing.listen,
            Slot::OutSpeak => &s.outgoing.speak,
            Slot::InListen => &s.incoming.listen,
            Slot::InSpeak => &s.incoming.speak,
        }
    }
    pub fn set(self, s: &mut AppSettings, ep: Endpoint) {
        match self {
            Slot::OutListen => s.outgoing.listen = ep,
            Slot::OutSpeak => s.outgoing.speak = ep,
            Slot::InListen => s.incoming.listen = ep,
            Slot::InSpeak => s.incoming.speak = ep,
        }
    }
    fn listens(self) -> bool {
        matches!(self, Slot::OutListen | Slot::InListen)
    }
}

/// The choices of one device list, labels and endpoints side by side.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Choices {
    pub labels: Vec<String>,
    pub endpoints: Vec<Endpoint>,
}

impl Choices {
    /// Which entry `ep` is (the first, a preset, when nothing matches).
    pub fn index_of(&self, ep: &Endpoint) -> usize {
        let same = |a: &Endpoint| match (a, ep) {
            (Endpoint::Device { name: x }, Endpoint::Device { name: y }) => x == y,
            (Endpoint::VirtualMic { .. }, Endpoint::VirtualMic { .. }) => true,
            (Endpoint::VirtualSpeaker { .. }, Endpoint::VirtualSpeaker { .. }) => true,
            (a, b) => a == b,
        };
        self.endpoints.iter().position(same).unwrap_or(0)
    }
}

pub fn choices(slot: Slot, devices: Option<&DeviceList>, current: &Endpoint) -> Choices {
    let mut c = Choices::default();
    let mut add = |label: String, ep: Endpoint| {
        c.labels.push(label);
        c.endpoints.push(ep);
    };
    let call_mic = Route::outgoing_default().speak;
    let call_speaker = Route::incoming_default().listen;
    match slot {
        Slot::OutListen => add(s::MIC_DEFAULT().into(), Endpoint::Default),
        Slot::OutSpeak => {
            add(s::CALL_MIC().into(), call_mic);
            add(s::SPEAKERS_DEFAULT().into(), Endpoint::Default);
        }
        Slot::InListen => {
            add(s::CALL_SPEAKER().into(), call_speaker);
            add(s::MIC_DEFAULT().into(), Endpoint::Default);
        }
        Slot::InSpeak => add(s::SPEAKERS_DEFAULT().into(), Endpoint::Default),
    }
    let mut names = Vec::new();
    for d in devices.map(|l| l.devices.as_slice()).unwrap_or_default() {
        let fits = if slot.listens() { d.is_input } else { d.is_output };
        // Tolmachuk's own devices are offered as "the call" above
        if !fits || d.name.to_lowercase().contains("tolmachuk") || names.contains(&d.name) {
            continue;
        }
        let default = if slot.listens() { d.default_input } else { d.default_output };
        names.push(d.name.clone());
        add(s::device(&d.name, default), Endpoint::Device { name: d.name.clone() });
    }
    // a chosen device that is not plugged in now stays chosen
    if let Endpoint::Device { name } = current {
        if !names.contains(name) {
            add(format!("{name} (not connected)"), current.clone());
        }
    }
    c
}

// ------------------------------------------------------------ routing ----

/// Something to say about where the sound goes (the Sound step and
/// Settings). The words are `strings::route_note`'s.
#[derive(Debug, Clone, PartialEq)]
pub enum RouteNote {
    /// The call is chosen, but Tolmachuk's device for it is not installed.
    Missing { mic: bool, speaker: bool },
    /// Installed, but this Tolmachuk cannot use it.
    Broken(String),
    /// Tolmachuk's devices are made while it translates (Linux).
    WhileTranslating,
    /// This choice is the system default, and the system default is one of
    /// Tolmachuk's own devices: Tolmachuk would hear itself, or speak into the
    /// call's sound.
    DefaultIsTolmachuk(Slot),
    /// (Windows) the system made a Tolmachuk device its default: other
    /// programs hear nothing, or play where nobody hears.
    SystemDefaultIsTolmachuk { input: bool },
    /// Both directions listen to the same microphone: each would translate
    /// everything said.
    SameMicrophone,
}

fn is_tolmachuk(name: &str) -> bool {
    name.to_lowercase().contains("tolmachuk")
}

/// The slots in use with these directions.
pub fn used_slots(directions: Directions) -> Vec<Slot> {
    let (out, inc) = match directions {
        Directions::Both => (true, true),
        Directions::MineOnly => (true, false),
        Directions::TheirsOnly => (false, true),
    };
    let mut v = Vec::new();
    if out {
        v.extend([Slot::OutListen, Slot::OutSpeak]);
    }
    if inc {
        v.extend([Slot::InListen, Slot::InSpeak]);
    }
    v
}

pub fn route_notes(os: Os, st: &AppSettings, devices: Option<&DeviceList>) -> Vec<RouteNote> {
    use tolmachuk_core::control::Presence;
    let mut notes = Vec::new();
    let used = used_slots(st.directions);
    let uses = |slot: Slot, f: fn(&Endpoint) -> bool| used.contains(&slot) && f(slot.get(st));
    let wants_mic = uses(Slot::OutSpeak, |e| matches!(e, Endpoint::VirtualMic { .. }));
    let wants_speaker = uses(Slot::InListen, |e| matches!(e, Endpoint::VirtualSpeaker { .. }));

    // Tolmachuk's own devices
    if let Some(v) = devices.and_then(|d| d.virtual_devices.as_ref()) {
        let missing = |p: &Presence| *p == Presence::Missing;
        let (mic, speaker) = (wants_mic && missing(&v.mic), wants_speaker && missing(&v.speaker));
        if mic || speaker {
            notes.push(RouteNote::Missing { mic, speaker });
        }
        for (wanted, p) in [(wants_mic, &v.mic), (wants_speaker, &v.speaker)] {
            if let (true, Presence::Broken { problem }) = (wanted, p) {
                notes.push(RouteNote::Broken(problem.clone()));
            }
        }
        if (wants_mic && v.mic == Presence::WhileTranslating) || (wants_speaker && v.speaker == Presence::WhileTranslating) {
            notes.push(RouteNote::WhileTranslating);
        }
    }

    // the system default is Tolmachuk's own device
    let list = devices.map(|d| d.devices.as_slice()).unwrap_or_default();
    let default_in = list.iter().find(|d| d.default_input).map(|d| d.name.as_str());
    let default_out = list.iter().find(|d| d.default_output).map(|d| d.name.as_str());
    let (mut told_in, mut told_out) = (false, false);
    for slot in &used {
        if *slot.get(st) != Endpoint::Default {
            continue;
        }
        let default = if slot.listens() { default_in } else { default_out };
        if default.is_some_and(is_tolmachuk) {
            notes.push(RouteNote::DefaultIsTolmachuk(*slot));
            *(if slot.listens() { &mut told_in } else { &mut told_out }) = true;
        }
    }
    if os == Os::Windows {
        if !told_in && default_in.is_some_and(is_tolmachuk) {
            notes.push(RouteNote::SystemDefaultIsTolmachuk { input: true });
        }
        if !told_out && default_out.is_some_and(is_tolmachuk) {
            notes.push(RouteNote::SystemDefaultIsTolmachuk { input: false });
        }
    }

    // one microphone for both directions
    if used.contains(&Slot::OutListen) && used.contains(&Slot::InListen) {
        let mic = |e: &Endpoint| match e {
            Endpoint::Default => Some(default_in.unwrap_or("\0default").to_string()),
            Endpoint::Device { name } => Some(name.clone()),
            _ => None,
        };
        if let (Some(a), Some(b)) = (mic(Slot::OutListen.get(st)), mic(Slot::InListen.get(st))) {
            if a == b {
                notes.push(RouteNote::SameMicrophone);
            }
        }
    }
    notes
}

/// Whether a direction speaks into the call (the call app's help for the
/// microphone applies), and whether one listens to it (the speaker's).
pub fn call_routes(st: &AppSettings) -> (bool, bool) {
    let used = used_slots(st.directions);
    (
        used.contains(&Slot::OutSpeak) && matches!(Slot::OutSpeak.get(st), Endpoint::VirtualMic { .. }),
        used.contains(&Slot::InListen) && matches!(Slot::InListen.get(st), Endpoint::VirtualSpeaker { .. }),
    )
}

// ------------------------------------------------------------ plug-in ----

/// What the Sound step offers for Tolmachuk's audio plug-in (macOS), which
/// the app installs with an administrator's password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginOffer {
    Install,
    Update,
}

/// Install when the call is chosen and its device is not there (or cannot
/// be used: installing again restarts Core Audio); update an older one in
/// any case, since this app's daemon may need the new one.
pub fn plugin_offer(state: &PluginState, notes: &[RouteNote]) -> Option<PluginOffer> {
    let missing = notes.iter().any(|n| matches!(n, RouteNote::Missing { .. } | RouteNote::Broken(_)));
    match state {
        PluginState::NotBundled => None,
        PluginState::Outdated { .. } => Some(PluginOffer::Update),
        _ if missing => Some(PluginOffer::Install),
        _ => None,
    }
}

/// Whether Settings offer to remove it: installed, by an app that can put
/// it back. (Moving the app to the Bin leaves it installed.)
pub fn plugin_removable(state: &PluginState) -> bool {
    matches!(state, PluginState::Outdated { .. } | PluginState::Current)
}

// ------------------------------------------------------------- meters ----

/// The lowest level a meter shows (an empty bar).
pub const METER_FLOOR_DBFS: f32 = -60.0;

/// A meter for an input level: how full the bar is (0..1), and whether it
/// is loud enough for the translator to take it as speech (the VAD's
/// threshold).
pub fn meter(dbfs: Option<f32>) -> (f32, bool) {
    let Some(db) = dbfs else { return (0.0, false) };
    let fill = ((db - METER_FLOOR_DBFS) / -METER_FLOOR_DBFS).clamp(0.0, 1.0);
    (fill, db > tolmachuk_core::vad::VadConfig::default().min_level_dbfs)
}

/// One meter of the main screen.
#[derive(Debug, Clone, PartialEq)]
pub struct Meter {
    pub label: String,
    pub fill: f32,
    pub heard: bool,
    pub text: &'static str,
}

/// A meter per running session, while translating. `settings` says whether
/// "what they say" listens to the call or to a microphone.
pub fn meters(status: Option<&Status>, settings: Option<&AppSettings>) -> Vec<Meter> {
    let Some(st) = status.filter(|st| st.phase == Phase::Running) else { return Vec::new() };
    let from_call = settings.is_none_or(|s| matches!(s.incoming.listen, Endpoint::VirtualSpeaker { .. }));
    st.sessions
        .iter()
        .filter(|x| x.running)
        .map(|x| {
            let (fill, heard) = meter(x.input_level_dbfs);
            let (label, hears) = match x.direction {
                Some(Direction::Outgoing) => (s::METER_ME().to_string(), s::HEAR_YOU()),
                Some(Direction::Incoming) => (s::METER_THEM().to_string(), if from_call { s::HEAR_CALL() } else { s::HEAR_THEM() }),
                None => (x.name.clone(), s::HEAR_THEM()),
            };
            Meter { label, fill, heard, text: if heard { hears } else { s::METER_QUIET() } }
        })
        .collect()
}

// --------------------------------------------------------- state line ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StateKind {
    Stopped,
    Busy,
    Running,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StateLine {
    pub kind: StateKind,
    pub text: String,
    /// What to do about a failure.
    pub hint: String,
}

impl StateLine {
    /// The daemon is there: Stop stops it, the close guard asks.
    pub fn translating(&self) -> bool {
        matches!(self.kind, StateKind::Busy | StateKind::Running)
    }
}

pub fn state_line(status: Option<&Status>, exited: Option<&str>, restarting: bool) -> StateLine {
    let line = |kind, text: String, hint: String| StateLine { kind, text, hint };
    if restarting {
        return line(StateKind::Busy, s::RESTARTING().into(), String::new());
    }
    let Some(st) = status else {
        return match exited {
            Some(e) if e != "tolmachukd exited" => line(StateKind::Stopped, s::exited(e), String::new()),
            _ => line(StateKind::Stopped, s::STOPPED().into(), String::new()),
        };
    };
    match &st.phase {
        Phase::Starting { step, stage, package } => {
            line(StateKind::Busy, format!("{} {}", s::LOADING(), s::start_step(*stage, package.as_deref(), step)), String::new())
        }
        Phase::Running => {
            let langs: Vec<String> = st
                .sessions
                .iter()
                .filter_map(|x| Some(s::route(x.source_lang.as_ref()?, x.target_lang.as_ref()?)))
                .collect();
            let text = if langs.is_empty() { s::TRANSLATING().to_string() } else { format!("{} · {}", s::TRANSLATING(), langs.join(", ")) };
            line(StateKind::Running, text, String::new())
        }
        Phase::Stopping => line(StateKind::Busy, s::STOPPING().into(), String::new()),
        Phase::Failed { error, hint } => line(
            StateKind::Failed,
            format!("{}: {error}", s::FAILED()),
            hint.as_ref().map(|h| s::hint(h.kind, &h.text)).unwrap_or_default(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::control::{DeviceInfo, Hint, HintKind, Presence, SessionStatus, VirtualDevices};

    fn cat() -> &'static Catalogue {
        Catalogue::builtin()
    }

    fn settings() -> AppSettings {
        AppSettings::new(Lang::new("ru"), Lang::new("en"), Directions::Both)
    }

    #[test]
    fn what_opens_on_launch() {
        let app = AppFile { config_hash: None, settings: Some(settings()), ..Default::default() };
        assert_eq!(launch(Some(&app), ConfigState::Foreign, None, cat()), Launch::Main);
        assert_eq!(launch(None, ConfigState::Missing, None, cat()), Launch::Setup);
        assert_eq!(launch(Some(&AppFile::default()), ConfigState::Missing, None, cat()), Launch::Setup);
        assert_eq!(launch(None, ConfigState::Foreign, Some(&Config::example()), cat()), Launch::HandConfig);
        let kept = AppFile { config_hash: Some("x".into()), ..Default::default() };
        assert_eq!(launch(Some(&kept), ConfigState::Foreign, Some(&Config::example()), cat()), Launch::Main);
        assert_eq!(launch(Some(&kept), ConfigState::Missing, None, cat()), Launch::Setup);
        let dir_of = |p: &tolmachuk_core::models::Package| std::path::PathBuf::from("/m").join(&p.install_dir);
        let m = tolmachuk_core::setup::Machine { dir_of: &dir_of, cores: 8 };
        let cfg = tolmachuk_core::setup::generate(&settings(), cat(), &m, None).unwrap();
        assert_eq!(launch(None, ConfigState::Edited, Some(&cfg), cat()), Launch::Adopt(Box::new(settings())));
    }

    fn status(config: Option<&Path>, phase: Phase) -> Status {
        Status {
            version: "t".into(),
            pid: 1,
            config_path: config.map(Path::to_path_buf),
            phase,
            sessions: vec![SessionStatus {
                name: "me-to-them".into(),
                running: true,
                input: "x".into(),
                output: "y".into(),
                engines: "z".into(),
                direction: None,
                source_lang: Some(Lang::new("ru")),
                target_lang: Some(Lang::new("en")),
                input_level_dbfs: None,
            }],
            last_event_seq: 0,
            last_line_seq: 0,
            resources: None,
        }
    }

    #[test]
    fn a_daemon_with_another_config_is_noticed() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-flow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("config.toml");
        std::fs::write(&ours, "").unwrap();
        let written_otherwise = dir.join("x").join("..").join(if cfg!(windows) { "CONFIG.toml" } else { "config.toml" });
        assert_eq!(other_config_note(&status(Some(&written_otherwise), Phase::Running), &ours), None);
        assert_eq!(other_config_note(&status(Some(&dir.join("other.toml")), Phase::Running), &ours), Some(s::OTHER_CONFIG()));
        assert_eq!(other_config_note(&status(None, Phase::Running), &ours), Some(s::NO_CONFIG_PATH()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_check_runs_only_when_it_can() {
        assert_eq!(check_start(false, true, false, false), CheckStart::Run);
        assert_eq!(check_start(true, true, false, false), CheckStart::AskStop);
        assert_eq!(check_start(false, false, false, false), CheckStart::No, "models missing");
        assert_eq!(check_start(false, true, true, false), CheckStart::No, "downloading");
        assert_eq!(check_start(true, true, false, true), CheckStart::No, "already checking");
    }

    #[test]
    fn steps_go_forward_and_back() {
        assert_eq!(Step::Welcome.back(), None);
        assert_eq!(Step::Welcome.next(), Some(Step::Languages));
        assert!(Step::Welcome.can_leave(false, false), "nothing is asked yet");
        assert_eq!(Step::Languages.next(), Some(Step::Directions));
        assert_eq!(Step::Ready.next(), None);
        assert_eq!(Step::Models.next(), Some(Step::Check));
        assert!(Step::Check.can_leave(true, true), "the check can be skipped");
        assert_eq!(Step::Models.back(), Some(Step::Devices));
        assert!(!Step::Models.can_leave(true, false), "models must be installed first");
        assert!(Step::Models.can_leave(true, true));
        assert!(!Step::Languages.can_leave(false, true));
        for s in Step::ALL {
            assert_eq!(Step::from_index(s.index()), s);
        }
    }

    #[test]
    fn the_first_languages_follow_the_system() {
        let pair = |system: Option<&str>| {
            let s = first_settings(cat(), system).unwrap();
            assert_eq!(s.directions, Directions::Both, "{system:?}");
            (s.my_language.to_string(), s.their_language.to_string())
        };
        let to_en = |mine: &str| (mine.to_string(), "en".to_string());
        assert_eq!(pair(Some("uk-UA")), to_en("uk"));
        assert_eq!(pair(Some("de-DE")), to_en("de"));
        assert_eq!(pair(Some("pl_PL")), to_en("pl"));
        assert_eq!(pair(Some("ru-RU")), to_en("ru"), "only because the system is Russian");
        // English, unknown or not offered: Ukrainian
        for system in [Some("en-US"), Some("en"), Some("C"), Some("eo"), Some(""), None] {
            assert_eq!(pair(system), to_en("uk"), "{system:?}");
        }
        // nor is Russian chosen for the other side
        for mine in my_languages(cat()) {
            let theirs = partner_for(cat(), &mine).unwrap();
            assert_eq!(theirs.as_str(), if mine.as_str() == "en" { "uk" } else { "en" }, "{mine}");
        }
    }

    #[test]
    fn language_choices_stay_valid() {
        let first = first_settings(cat(), None).unwrap();
        assert!(first.chains(cat()).is_ok());
        assert!(partners(cat(), &Lang::new("ru")).contains(&Lang::new("en")));
        // English for both is fixed to another partner
        let mut s = AppSettings::new(Lang::new("en"), Lang::new("en"), Directions::Both);
        fix_choice(cat(), &mut s);
        assert_ne!(s.their_language, s.my_language);
        assert!(s.chains(cat()).is_ok());
        // untested languages are offered and keep a partner
        assert!(my_languages(cat()).contains(&Lang::new("de")));
        let mut de = AppSettings::new(Lang::new("de"), Lang::new("de"), Directions::Both);
        fix_choice(cat(), &mut de);
        assert_eq!(de.their_language, Lang::new("en"));
        assert!(!settings_tested(cat(), &de));
        assert!(settings_tested(cat(), &settings()));
    }

    #[test]
    fn the_tray_keeps_only_what_has_a_reason_to_stay() {
        use AfterClose::*;
        // no tray (Linux): closing quits, translation or not
        assert_eq!(after_close(false, true, true, true), Quit);
        // a translation kept running: the tray shows it
        assert_eq!(after_close(true, true, false, false), Hide);
        // nothing running: quit, unless the app lives in the tray (autostart,
        // or the person chose so)
        assert_eq!(after_close(true, false, false, false), Quit);
        assert_eq!(after_close(true, false, true, false), Hide);
        assert_eq!(after_close(true, false, false, true), Hide);
    }

    #[test]
    fn a_package_can_be_chosen_and_is_kept() {
        let mut s = settings(); // ru ⇄ en
        let choices = package_choices(cat(), &s);
        // today only the translation model has alternatives, in both directions
        assert_eq!(choices.len(), 2, "{choices:?}");
        assert!(choices.iter().all(|c| c.role == EngineRole::Ast));
        assert_eq!(choices[0].options[choices[0].current], "ast-gemma-4-e2b");
        assert_eq!(choices[0].recommended.as_deref(), Some("ast-gemma-4-e2b"));
        assert!(choices[0].options.contains(&"ast-gemma-4-e4b".to_string()));
        // E4B for one direction: both take it (one model loaded)
        choose_package(cat(), &mut s, Direction::Outgoing, EngineRole::Ast, "ast-gemma-4-e4b");
        let chains = s.packages.clone().expect("a choice is kept");
        assert!(chains.iter().all(|c| c.ast.as_deref() == Some("ast-gemma-4-e4b")));
        // a device change keeps it
        Slot::InSpeak.set(&mut s, Endpoint::Device { name: "x".into() });
        fix_choice(cat(), &mut s);
        assert!(s.packages.is_some());
        // choosing the recommended one again keeps no choice
        let mut s = settings();
        choose_package(cat(), &mut s, Direction::Outgoing, EngineRole::Ast, "ast-gemma-4-e4b");
        choose_package(cat(), &mut s, Direction::Incoming, EngineRole::Ast, "ast-gemma-4-e2b");
        assert_eq!(s.packages, None);
    }

    #[test]
    fn a_chosen_model_stays_when_languages_or_directions_change() {
        let models = |s: &AppSettings| -> Vec<String> { s.chains(cat()).unwrap().into_iter().filter_map(|c| c.ast).collect() };
        let e4b = "ast-gemma-4-e4b";
        let mut s = settings(); // ru ⇄ en
        choose_package(cat(), &mut s, Direction::Outgoing, EngineRole::Ast, e4b);
        // one direction, the other one, both again
        for (d, n) in [(Directions::MineOnly, 1), (Directions::TheirsOnly, 1), (Directions::Both, 2)] {
            s.directions = d;
            fix_choice(cat(), &mut s);
            assert_eq!(models(&s), vec![e4b; n], "{d:?}");
        }
        // every language on either side, next to one partner (all pairs take long)
        for l in my_languages(cat()) {
            let partner = Lang::new(if l.as_str() == "en" { "ru" } else { "en" });
            for (mine, theirs) in [(l.clone(), partner.clone()), (partner, l)] {
                (s.my_language, s.their_language) = (mine.clone(), theirs.clone());
                fix_choice(cat(), &mut s);
                assert_eq!((&s.my_language, &s.their_language), (&mine, &theirs));
                assert!(models(&s).iter().all(|m| m == e4b), "{mine} {theirs}: {:?}", s.packages);
            }
        }
        // the recommended model is still no choice
        let mut s = settings();
        s.their_language = Lang::new("uk");
        fix_choice(cat(), &mut s);
        assert_eq!(s.packages, None);
    }

    #[test]
    fn apply_restarts_only_a_running_translation() {
        assert_eq!(apply(None), Apply::Save);
        assert_eq!(apply(Some(&Phase::Running)), Apply::SaveAndRestart);
        let starting = Phase::Starting { step: "x".into(), stage: None, package: None };
        assert_eq!(apply(Some(&starting)), Apply::SaveAndRestart);
        assert_eq!(apply(Some(&Phase::Stopping)), Apply::Save);
        assert_eq!(apply(Some(&Phase::Failed { error: "e".into(), hint: None })), Apply::Save);
        assert_eq!(apply_ask(ConfigState::Ours), ApplyAsk::Nothing);
        assert_eq!(apply_ask(ConfigState::Edited), ApplyAsk::Edited);
        assert_eq!(apply_ask(ConfigState::Foreign), ApplyAsk::ReadOnly);
    }

    #[test]
    fn the_close_guard() {
        assert_eq!(close(false, false, None), Close::Now);
        assert_eq!(close(true, false, None), Close::AskTranslating);
        assert_eq!(close(true, false, Some(CloseChoice::Keep)), Close::Now);
        assert_eq!(close(true, false, Some(CloseChoice::Stop)), Close::StopFirst);
        // a download always asks, remembered or not
        assert_eq!(close(true, true, Some(CloseChoice::Keep)), Close::AskDownloading);
        assert_eq!(close(false, true, None), Close::AskDownloading);
    }

    fn dev(name: &str, input: bool, default: bool) -> DeviceInfo {
        DeviceInfo {
            name: name.into(),
            is_input: input,
            is_output: !input,
            default_input: input && default,
            default_output: !input && default,
        }
    }

    #[test]
    fn device_choices() {
        let list = DeviceList {
            backends: vec![],
            devices: vec![
                dev("Headset Mic", true, true),
                dev("Laptop Speakers", false, true),
                dev("Tolmachuk Virtual Speaker", true, false),
            ],
            error: None,
            virtual_devices: None,
        };
        let c = choices(Slot::InListen, Some(&list), &Endpoint::Default);
        assert_eq!(c.labels, [s::CALL_SPEAKER(), s::MIC_DEFAULT(), "Headset Mic (default)"]);
        assert_eq!(c.index_of(&Endpoint::Default), 1);
        assert_eq!(c.index_of(&Route::incoming_default().listen), 0);
        let c = choices(Slot::OutSpeak, Some(&list), &Endpoint::Device { name: "USB Speaker".into() });
        assert_eq!(c.labels.last().unwrap(), "USB Speaker (not connected)");
        assert_eq!(c.index_of(&Endpoint::Device { name: "Laptop Speakers".into() }), 2);
        assert_eq!(choices(Slot::OutListen, None, &Endpoint::Default).labels, [s::MIC_DEFAULT()]);
        let mut st = settings();
        Slot::InSpeak.set(&mut st, Endpoint::Device { name: "x".into() });
        assert_eq!(Slot::InSpeak.get(&st), &Endpoint::Device { name: "x".into() });
    }

    fn list(devices: Vec<DeviceInfo>, mic: Presence, speaker: Presence) -> DeviceList {
        DeviceList {
            backends: vec![],
            devices,
            error: None,
            virtual_devices: Some(VirtualDevices { mic, speaker }),
        }
    }

    #[test]
    fn routing_notes() {
        use Presence::*;
        let both = settings(); // the defaults: my mic → the call, the call → my speakers
        let laptop = || vec![dev("Mic", true, true), dev("Speakers", false, true)];
        // all there: nothing to say
        assert_eq!(route_notes(Os::Windows, &both, Some(&list(laptop(), Ready, Ready))), []);
        // not known (a build without devices): nothing either
        assert_eq!(route_notes(Os::Windows, &both, None), []);
        // the driver is missing; only what is used counts
        let missing = list(laptop(), Missing, Missing);
        assert_eq!(route_notes(Os::Windows, &both, Some(&missing)), [RouteNote::Missing { mic: true, speaker: true }]);
        let mut mine = both.clone();
        mine.directions = Directions::MineOnly;
        assert_eq!(route_notes(Os::Windows, &mine, Some(&missing)), [RouteNote::Missing { mic: true, speaker: false }]);
        // in person: no call device is used
        let mut person = mine.clone();
        Slot::OutSpeak.set(&mut person, Endpoint::Default);
        assert_eq!(route_notes(Os::Windows, &person, Some(&missing)), []);
        let broken = list(laptop(), Broken { problem: "v1".into() }, Ready);
        assert_eq!(route_notes(Os::Windows, &both, Some(&broken)), [RouteNote::Broken("v1".into())]);
        assert_eq!(
            route_notes(Os::Linux, &both, Some(&list(laptop(), WhileTranslating, WhileTranslating))),
            [RouteNote::WhileTranslating]
        );
    }

    #[test]
    fn a_tolmachuk_default_device_is_noticed() {
        use Presence::*;
        let both = settings();
        let tolmachuk_mic = dev("Tolmachuk Virtual Microphone (Tolmachuk Virtual Audio Device)", true, true);
        let tolmachuk_out = dev("Tolmachuk Virtual Speaker (Tolmachuk Virtual Audio Device)", false, true);
        // my microphone is "the system default", which is Tolmachuk's: it hears itself
        let l = list(vec![tolmachuk_mic.clone(), dev("Speakers", false, true)], Ready, Ready);
        assert_eq!(route_notes(Os::Windows, &both, Some(&l)), [RouteNote::DefaultIsTolmachuk(Slot::OutListen)]);
        // a microphone chosen by name: only Windows' own warning remains
        let mut named = both.clone();
        Slot::OutListen.set(&mut named, Endpoint::Device { name: "Headset".into() });
        assert_eq!(route_notes(Os::Windows, &named, Some(&l)), [RouteNote::SystemDefaultIsTolmachuk { input: true }]);
        // macOS: a Tolmachuk default may be on purpose (an app with no speaker setting)
        assert_eq!(route_notes(Os::MacOs, &named, Some(&l)), []);
        // the translation would go into the call's own sound
        let l = list(vec![dev("Mic", true, true), tolmachuk_out], Ready, Ready);
        assert_eq!(route_notes(Os::MacOs, &both, Some(&l)), [RouteNote::DefaultIsTolmachuk(Slot::InSpeak)]);
    }

    #[test]
    fn one_microphone_for_both_directions() {
        let mut st = settings();
        let l = list(vec![dev("Mic", true, true), dev("Speakers", false, true)], Presence::Ready, Presence::Ready);
        Slot::OutSpeak.set(&mut st, Endpoint::Default);
        Slot::InListen.set(&mut st, Endpoint::Default);
        assert_eq!(route_notes(Os::Windows, &st, Some(&l)), [RouteNote::SameMicrophone]);
        // the default and the same microphone by name
        Slot::InListen.set(&mut st, Endpoint::Device { name: "Mic".into() });
        assert_eq!(route_notes(Os::Windows, &st, Some(&l)), [RouteNote::SameMicrophone]);
        // two microphones
        Slot::InListen.set(&mut st, Endpoint::Device { name: "Second mic".into() });
        assert_eq!(route_notes(Os::Windows, &st, Some(&l)), []);
        // one direction at a time
        Slot::InListen.set(&mut st, Endpoint::Default);
        st.directions = Directions::TheirsOnly;
        assert_eq!(route_notes(Os::Windows, &st, Some(&l)), []);
        assert_eq!(call_routes(&st), (false, false));
        assert_eq!(call_routes(&settings()), (true, true));
    }

    #[test]
    fn the_plug_in_is_offered_when_needed() {
        use PluginState::*;
        let missing = [RouteNote::Missing { mic: true, speaker: false }];
        let broken = [RouteNote::Broken("x".into())];
        assert_eq!(plugin_offer(&NotBundled, &missing), None);
        assert_eq!(plugin_offer(&Missing, &missing), Some(PluginOffer::Install));
        // not needed (in person): not offered
        assert_eq!(plugin_offer(&Missing, &[]), None);
        // installed but not seen: install again
        assert_eq!(plugin_offer(&Current, &broken), Some(PluginOffer::Install));
        assert_eq!(plugin_offer(&Current, &[RouteNote::SameMicrophone]), None);
        assert_eq!(plugin_offer(&Outdated { installed: 1, bundled: 2 }, &[]), Some(PluginOffer::Update));
        assert!(plugin_removable(&Current) && !plugin_removable(&Missing) && !plugin_removable(&NotBundled));
    }

    #[test]
    fn meter_fill() {
        assert_eq!(meter(None), (0.0, false));
        assert_eq!(meter(Some(-100.0)), (0.0, false));
        let (fill, heard) = meter(Some(-30.0));
        assert!((fill - 0.5).abs() < 1e-6 && heard);
        assert!(!meter(Some(-50.0)).1);
        assert_eq!(meter(Some(3.0)).0, 1.0);
    }

    #[test]
    fn meters_while_translating() {
        let mut st = status(None, Phase::Running);
        st.sessions[0].direction = Some(Direction::Outgoing);
        st.sessions[0].input_level_dbfs = Some(-20.0);
        let mut them = st.sessions[0].clone();
        them.direction = Some(Direction::Incoming);
        them.input_level_dbfs = None;
        st.sessions.push(them);
        let m = meters(Some(&st), Some(&settings()));
        assert_eq!(m.len(), 2);
        assert_eq!((m[0].label.as_str(), m[0].heard, m[0].text), (s::METER_ME(), true, s::HEAR_YOU()));
        assert_eq!((m[1].label.as_str(), m[1].fill, m[1].text), (s::METER_THEM(), 0.0, s::METER_QUIET()));
        // in person, "what they say" comes from a microphone
        let mut person = settings();
        Slot::InListen.set(&mut person, Endpoint::Default);
        st.sessions[1].input_level_dbfs = Some(-10.0);
        assert_eq!(meters(Some(&st), Some(&person))[1].text, s::HEAR_THEM());
        assert_eq!(meters(Some(&st), None)[1].text, s::HEAR_CALL());
        assert!(meters(Some(&status(None, Phase::Stopping)), None).is_empty());
        assert!(meters(None, None).is_empty());
    }

    #[test]
    fn state_lines() {
        assert_eq!(state_line(None, None, false).kind, StateKind::Stopped);
        assert_eq!(state_line(None, Some("tolmachukd exited with code 1"), false).text, "Stopped (tolmachukd exited with code 1)");
        let r = state_line(Some(&status(None, Phase::Running)), None, false);
        assert_eq!((r.kind, r.text.as_str()), (StateKind::Running, "Translating · Russian → English"));
        assert!(r.translating());
        let f = Phase::Failed {
            error: "no model".into(),
            hint: Some(Hint { kind: HintKind::ModelsMissing, text: "Download it".into() }),
        };
        let l = state_line(Some(&status(None, f)), None, false);
        // the app words a hint it knows in its own language
        assert_eq!(l.kind, StateKind::Failed);
        assert!(l.hint.starts_with("Model files are missing."), "{}", l.hint);
        let starting = Phase::Starting {
            step: "Loading the voice (x)".into(),
            stage: Some(tolmachuk_core::control::StartStage::LoadingVoice),
            package: Some("Kokoro".into()),
        };
        assert_eq!(state_line(Some(&status(None, starting)), None, false).text, "Loading models… Loading the voice (Kokoro)");
        assert!(!l.translating());
        assert_eq!(state_line(None, None, true).kind, StateKind::Busy);
    }
}
