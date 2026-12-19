//! The app's decisions, in plain Rust (no Slint types), so they are tested:
//! what opens on launch, the setup steps, what Apply does, the close guard,
//! the device choices and the state line.

use crate::strings as s;
use std::path::Path;
use tolmach_client::settings::{AppFile, CloseChoice, ConfigState};
use tolmach_core::config::{Config, Endpoint};
use tolmach_core::control::{DeviceList, Phase, Status};
use tolmach_core::lang::Lang;
use tolmach_core::models::{Catalogue, Directions, RecommendOptions};
use tolmach_core::setup::{read_back, AppSettings, Route};

// ------------------------------------------------------------- launch ----

#[derive(Debug, Clone, PartialEq)]
pub enum Launch {
    /// Nothing set up yet.
    Setup,
    /// No `app.toml`, but a config the app can read (`tolmachd setup`, an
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
        None => Some(s::NO_CONFIG_PATH),
        Some(p) if same_path(p, ours) => None,
        Some(_) => Some(s::OTHER_CONFIG),
    }
}

/// The same file, also written differently (case on Windows, `..`).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()));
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

// -------------------------------------------------------------- setup ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Languages,
    Directions,
    Devices,
    Models,
    /// The computer check: can be skipped.
    Check,
    Ready,
}

impl Step {
    pub const ALL: [Step; 6] =
        [Step::Languages, Step::Directions, Step::Devices, Step::Models, Step::Check, Step::Ready];

    pub fn index(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }
    pub fn from_index(i: usize) -> Step {
        Step::ALL.get(i).copied().unwrap_or(Step::Languages)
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
            Step::Check | Step::Ready => true,
        }
    }
}

/// Languages for "I speak".
pub fn my_languages(cat: &Catalogue) -> Vec<Lang> {
    cat.my_languages(&RecommendOptions::default())
}

/// Languages for "They speak" next to `mine`, for any choice of directions
/// (the directions step then offers only the choices that work).
pub fn partners(cat: &Catalogue, mine: &Lang) -> Vec<Lang> {
    let opts = RecommendOptions::default();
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

/// The first settings offered: the first language, and English for them
/// if it can be (else the first partner).
pub fn first_settings(cat: &Catalogue) -> Option<AppSettings> {
    let mine = my_languages(cat).into_iter().find(|l| l.as_str() != "en").or_else(|| my_languages(cat).into_iter().next())?;
    let ps = partners(cat, &mine);
    let theirs = ps.iter().find(|l| l.as_str() == "en").or(ps.first())?.clone();
    let dirs = cat.directions_for(&mine, &theirs, &RecommendOptions::default());
    Some(AppSettings::new(mine, theirs, dirs.first().copied().unwrap_or_default()))
}

/// After the languages change: keep the partner and directions if they
/// still work, else the first that do.
pub fn fix_choice(cat: &Catalogue, s: &mut AppSettings) {
    let ps = partners(cat, &s.my_language);
    if !ps.contains(&s.their_language) {
        if let Some(l) = ps.iter().find(|l| l.as_str() == "en").or(ps.first()) {
            s.their_language = l.clone();
        }
    }
    let dirs = cat.directions_for(&s.my_language, &s.their_language, &RecommendOptions::default());
    if !dirs.contains(&s.directions) {
        if let Some(d) = dirs.first() {
            s.directions = *d;
        }
    }
    s.packages = None;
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

// ------------------------------------------------------------ devices ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// What I say: where Tolmach listens.
    OutListen,
    /// What I say: where the translation goes.
    OutSpeak,
    /// What they say: where Tolmach listens.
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
        Slot::OutListen => add(s::MIC_DEFAULT.into(), Endpoint::Default),
        Slot::OutSpeak => {
            add(s::CALL_MIC.into(), call_mic);
            add(s::SPEAKERS_DEFAULT.into(), Endpoint::Default);
        }
        Slot::InListen => {
            add(s::CALL_SPEAKER.into(), call_speaker);
            add(s::MIC_DEFAULT.into(), Endpoint::Default);
        }
        Slot::InSpeak => add(s::SPEAKERS_DEFAULT.into(), Endpoint::Default),
    }
    let mut names = Vec::new();
    for d in devices.map(|l| l.devices.as_slice()).unwrap_or_default() {
        let fits = if slot.listens() { d.is_input } else { d.is_output };
        // Tolmach's own devices are offered as "the call" above
        if !fits || d.name.to_lowercase().contains("tolmach") || names.contains(&d.name) {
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
        return line(StateKind::Busy, s::RESTARTING.into(), String::new());
    }
    let Some(st) = status else {
        return match exited {
            Some(e) if e != "tolmachd exited" => line(StateKind::Stopped, s::exited(e), String::new()),
            _ => line(StateKind::Stopped, s::STOPPED.into(), String::new()),
        };
    };
    match &st.phase {
        Phase::Starting { step, .. } => line(StateKind::Busy, format!("{} {step}", s::LOADING), String::new()),
        Phase::Running => {
            let langs: Vec<String> = st
                .sessions
                .iter()
                .filter_map(|x| Some(format!("{} → {}", x.source_lang.as_ref()?.english_name(), x.target_lang.as_ref()?.english_name())))
                .collect();
            let text = if langs.is_empty() { s::TRANSLATING.to_string() } else { format!("{} · {}", s::TRANSLATING, langs.join(", ")) };
            line(StateKind::Running, text, String::new())
        }
        Phase::Stopping => line(StateKind::Busy, s::STOPPING.into(), String::new()),
        Phase::Failed { error, hint } => line(
            StateKind::Failed,
            format!("{}: {error}", s::FAILED),
            hint.as_ref().map(|h| h.text.clone()).unwrap_or_default(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmach_core::control::{DeviceInfo, Hint, HintKind, SessionStatus};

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
        let dir_of = |p: &tolmach_core::models::Package| std::path::PathBuf::from("/m").join(&p.install_dir);
        let m = tolmach_core::setup::Machine { dir_of: &dir_of, cores: 8 };
        let cfg = tolmach_core::setup::generate(&settings(), cat(), &m, None).unwrap();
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
            }],
            last_event_seq: 0,
            last_line_seq: 0,
            resources: None,
        }
    }

    #[test]
    fn a_daemon_with_another_config_is_noticed() {
        let dir = std::env::temp_dir().join(format!("tolmach-flow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ours = dir.join("config.toml");
        std::fs::write(&ours, "").unwrap();
        let written_otherwise = dir.join("x").join("..").join(if cfg!(windows) { "CONFIG.toml" } else { "config.toml" });
        assert_eq!(other_config_note(&status(Some(&written_otherwise), Phase::Running), &ours), None);
        assert_eq!(other_config_note(&status(Some(&dir.join("other.toml")), Phase::Running), &ours), Some(s::OTHER_CONFIG));
        assert_eq!(other_config_note(&status(None, Phase::Running), &ours), Some(s::NO_CONFIG_PATH));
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
        assert_eq!(Step::Languages.back(), None);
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
    fn language_choices_stay_valid() {
        let first = first_settings(cat()).unwrap();
        assert!(cat().recommend(&first.my_language, &first.their_language, first.directions, &Default::default()).is_ok());
        assert!(partners(cat(), &Lang::new("ru")).contains(&Lang::new("en")));
        // English for both is fixed to another partner
        let mut s = AppSettings::new(Lang::new("en"), Lang::new("en"), Directions::Both);
        fix_choice(cat(), &mut s);
        assert_ne!(s.their_language, s.my_language);
        assert!(cat().recommend(&s.my_language, &s.their_language, s.directions, &Default::default()).is_ok());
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
                dev("Tolmach Virtual Speaker", true, false),
            ],
            error: None,
        };
        let c = choices(Slot::InListen, Some(&list), &Endpoint::Default);
        assert_eq!(c.labels, [s::CALL_SPEAKER, s::MIC_DEFAULT, "Headset Mic (default)"]);
        assert_eq!(c.index_of(&Endpoint::Default), 1);
        assert_eq!(c.index_of(&Route::incoming_default().listen), 0);
        let c = choices(Slot::OutSpeak, Some(&list), &Endpoint::Device { name: "USB Speaker".into() });
        assert_eq!(c.labels.last().unwrap(), "USB Speaker (not connected)");
        assert_eq!(c.index_of(&Endpoint::Device { name: "Laptop Speakers".into() }), 2);
        assert_eq!(choices(Slot::OutListen, None, &Endpoint::Default).labels, [s::MIC_DEFAULT]);
        let mut st = settings();
        Slot::InSpeak.set(&mut st, Endpoint::Device { name: "x".into() });
        assert_eq!(Slot::InSpeak.get(&st), &Endpoint::Device { name: "x".into() });
    }

    #[test]
    fn state_lines() {
        assert_eq!(state_line(None, None, false).kind, StateKind::Stopped);
        assert_eq!(state_line(None, Some("tolmachd exited with code 1"), false).text, "Stopped (tolmachd exited with code 1)");
        let r = state_line(Some(&status(None, Phase::Running)), None, false);
        assert_eq!((r.kind, r.text.as_str()), (StateKind::Running, "Translating · Russian → English"));
        assert!(r.translating());
        let f = Phase::Failed {
            error: "no model".into(),
            hint: Some(Hint { kind: HintKind::ModelsMissing, text: "Download it".into() }),
        };
        let l = state_line(Some(&status(None, f)), None, false);
        assert_eq!((l.kind, l.hint.as_str()), (StateKind::Failed, "Download it"));
        assert!(!l.translating());
        assert_eq!(state_line(None, None, true).kind, StateKind::Busy);
    }
}
