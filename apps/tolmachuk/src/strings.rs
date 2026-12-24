//! Every user-facing text the Rust side builds, in one place for
//! translation. Texts written in `ui/app.slint` are marked with `@tr(...)`
//! there; both are translated from `translations/` ([`crate::i18n`]).

use crate::flow::{PluginOffer, RouteNote, Slot};
use tolmachuk_client::audio_plugin::PluginError;
use crate::i18n::{number, tr, trf};
use tolmachuk_client::text::Os;
use tolmachuk_core::check::{Level, Reason, StaticCheck, Suggestion, Verdict};
use tolmachuk_core::control::{HintKind, StartStage};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::setup::{INCOMING_SESSION, OUTGOING_SESSION};

/// Fixed texts: each is a function giving it in the current language.
macro_rules! texts {
    ($($(#[$m:meta])* $name:ident = $text:literal;)*) => {
        $(
            $(#[$m])*
            #[allow(non_snake_case)]
            // the tray's texts: Linux has no tray icon
            #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
            pub fn $name() -> &'static str {
                tr($text)
            }
        )*
        /// Every fixed text, for the translation test.
        #[allow(dead_code)]
        pub const ALL_TEXTS: &[&str] = &[$($text),*];
    };
}

texts! {
    STOPPED = "Stopped";
    LOADING = "Loading models…";
    TRANSLATING = "Translating";
    STOPPING = "Stopping…";
    FAILED = "Failed";
    RESTARTING = "Restarting with the new settings…";

    HEADPHONES = "Echo suppression is off: use headphones, or your speakers would be translated again.";
    HEADPHONES_AEC = "Tolmachuk removes the echo of your speakers from your microphone. Headphones still give the cleanest sound.";
    DEVICES_LOADING = "Looking for audio devices…";

    PLUGIN_INSTALL = "Install audio devices";
    PLUGIN_UPDATE = "Update audio devices";
    PLUGIN_BUSY = "Waiting for macOS…";
    PLUGIN_OUTDATED = "This Tolmachuk comes with a newer audio plug-in. Update it: macOS asks for an administrator's password, and the sound stops for a moment.";
    PLUGIN_STOP_FIRST = "Stop translation first: installing the audio devices restarts the Mac's sound.";
    PLUGIN_REMOVED = "The audio devices are removed.";
    /// The line in macOS's password dialog (removing).
    PLUGIN_PROMPT_REMOVE = "Tolmachuk wants to remove its audio devices.";

    MIC_DEFAULT = "My microphone (system default)";
    SPEAKERS_DEFAULT = "My speakers or headphones (system default)";
    CALL_MIC = "The call (Tolmachuk virtual microphone)";
    CALL_SPEAKER = "The call (Tolmachuk virtual speaker)";

    MODELS_INSTALLED = "All models are installed.";
    ME = "Me";
    THEM = "Them";
    NOT_SPOKEN = "not spoken";
    PARTLY_SPOKEN = "partly spoken";
    NOT_TRANSLATED = "not translated";
    COPIED = "Copied.";
    SAVE_FILTER = "Text";
    DOWNLOAD_FIRST = "Download the models first, then apply.";
    DOWNLOAD_CANCELLED = "Download stopped. It resumes where it stopped next time.";
    DOWNLOAD_DONE = "Downloaded.";
    MODELS_LOADING = "Reading the model list…";

    OTHER_CONFIG = "Translation is running with settings from somewhere else (Advanced settings or the command line).";
    NO_CONFIG_PATH = "Translation is running, started from somewhere else.";
    HAND_CONFIG_READONLY = "These settings were customized in Advanced settings. Use Reset to automatic setup to change them here.";
    APPLIED = "Settings saved.";

    CHECK_LOADING = "Loading the models…";
    CHECK_CANCELLED = "Check stopped.";
    CHECK_NONE = "Not checked yet.";

    /// Under "What I say" on macOS.
    MIC_PERMISSION_MACOS = "The first time, macOS asks to let Tolmachuk use the microphone. If you said no: System Settings › Privacy & Security › Microphone, turn Tolmachuk on.";

    METER_ME = "What you say";
    METER_THEM = "What they say";
    METER_QUIET = "Quiet";
    HEAR_YOU = "We hear you";
    HEAR_CALL = "The call's sound reaches Tolmachuk";
    HEAR_THEM = "We hear them";

    MODELS_USED = "Tolmachuk uses these models. They stay on this computer.";
    MODELS_FOLDER_NOTE = "New downloads go to this folder. Models downloaded before stay where they are and are still used.";
    MODELS_FOLDER_ENV = "Set by TOLMACHUK_MODELS for this run.";

    TRAY_SHOW = "Show Tolmachuk";
    TRAY_STOP = "Stop translation";
    TRAY_QUIT = "Quit Tolmachuk";
    TRAY_IDLE = "Tolmachuk";
    TRAY_TRANSLATING = "Tolmachuk: translating";

    /// The choice of the system's language in Settings.
    LANGUAGE_SYSTEM = "As the system";
    NOT_TESTED_PAIR = "Not tested yet: the translation and the voice for these languages may be poor or fail.";
}

/// A session as the user knows it.
pub fn session_label(session: &str) -> String {
    match session {
        OUTGOING_SESSION => tr("what you say").into(),
        INCOMING_SESSION => tr("what they say").into(),
        other => other.into(),
    }
}

pub fn check_measuring(session: &str, together: bool) -> String {
    let session = session_label(session);
    if together {
        trf("Translating {session} with both directions at once…", &[("session", &session)])
    } else {
        trf("Translating {session}…", &[("session", &session)])
    }
}

pub fn check_failed(e: &str) -> String {
    trf("The check did not finish: {error}", &[("error", e)])
}

fn seconds(ms: f64) -> String {
    trf("{n} s", &[("n", &number(ms / 1000.0, 1))])
}

/// The check's result in one sentence.
pub fn verdict_headline(v: &Verdict) -> String {
    let delay = v.end_to_end_ms.map(seconds).unwrap_or_default();
    // each direction alone is fine, both at once are not
    if v.one_at_a_time == Some(Level::Pass) {
        match v.level {
            Level::Borderline => {
                return trf(
                    "Fast enough for one direction at a time: you hear the translation about {delay} after the speaker stops. With both directions at once it may fall behind when people talk for long.",
                    &[("delay", &delay)],
                )
            }
            Level::Fail => {
                return trf(
                    "Fast enough for one direction at a time: you hear the translation about {delay} after the speaker stops. Both directions at once are too slow.",
                    &[("delay", &delay)],
                )
            }
            _ => {}
        }
    }
    match v.level {
        Level::Pass => trf("Fast enough: you hear the translation about {delay} after the speaker stops.", &[("delay", &delay)]),
        Level::Borderline => trf(
            "Borderline: you hear the translation about {delay} after the speaker stops, and it may fall behind when people talk for long.",
            &[("delay", &delay)],
        ),
        Level::Fail => tr("Too slow: this computer cannot keep up with these models.").into(),
        Level::Unknown => tr("The speed could not be measured.").into(),
    }
}

/// Why, then what would help, one line each.
pub fn verdict_details(v: &Verdict) -> Vec<String> {
    let mut lines: Vec<String> = v
        .reasons
        .iter()
        .map(|r| match r {
            Reason::TooSlow { session, rtf, together: false } => trf(
                "Translating {session} takes {percent}% of the time it is spoken in: it falls further and further behind.",
                &[("session", &session_label(session)), ("percent", &number(rtf * 100.0, 0))],
            ),
            Reason::TooSlow { session, rtf, together: true } => trf(
                "With both directions at once, translating {session} takes {percent}% of the time it is spoken in: it falls further and further behind.",
                &[("session", &session_label(session)), ("percent", &number(rtf * 100.0, 0))],
            ),
            Reason::Slow { session, rtf, together: false } => trf(
                "Translating {session} takes {percent}% of the time it is spoken in: little to spare.",
                &[("session", &session_label(session)), ("percent", &number(rtf * 100.0, 0))],
            ),
            Reason::Slow { session, rtf, together: true } => trf(
                "With both directions at once, translating {session} takes {percent}% of the time it is spoken in: little to spare.",
                &[("session", &session_label(session)), ("percent", &number(rtf * 100.0, 0))],
            ),
            Reason::LongDelay { session, end_to_end_ms } => trf(
                "The translation of {session} comes {delay} after speech ends.",
                &[("session", &session_label(session)), ("delay", &seconds(*end_to_end_ms))],
            ),
            Reason::NotMeasured { session, problem } => trf(
                "{session} was not measured: {problem}.",
                &[("session", &capitalized(&session_label(session))), ("problem", problem)],
            ),
        })
        .collect();
    lines.extend(v.suggestions.iter().map(|s| match s {
        Suggestion::OneDirection { session } => trf(
            "Translate in one direction only: in Directions, choose “{choice}”. On its own that direction is fast enough.",
            &[("choice", &direction_choice(session))],
        ),
        Suggestion::OneAtATime => trf(
            "Translate one direction at a time: in Directions, choose “{mine}” or “{theirs}”.",
            &[("mine", tr("Only what I say")), ("theirs", tr("Only what they say"))],
        ),
        Suggestion::CloseOtherPrograms => tr("Close other programs while you translate.").into(),
        Suggestion::LighterModels => tr("Try a lighter model set.").into(),
    }));
    lines
}

/// The Directions choice that runs only `session`.
fn direction_choice(session: &str) -> String {
    match session {
        OUTGOING_SESSION => tr("Only what I say").into(),
        INCOMING_SESSION => tr("Only what they say").into(),
        other => other.into(),
    }
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What the static check found before the download, one line each.
pub fn static_warnings(c: &StaticCheck) -> Vec<String> {
    let gb = |mb: u64| gigabytes(mb as f64 / 1024.0);
    let mut v = Vec::new();
    if let Some((need, free)) = c.disk_short {
        v.push(trf("Not enough disk space: {need} needed, {free} free.", &[("need", &size(need)), ("free", &size(free))]));
    }
    if let Some((need, total)) = c.ram_short {
        v.push(trf(
            "These models need about {need} of memory, and this computer has {total}. They may not start, or be very slow.",
            &[("need", &gb(need)), ("total", &gb(total))],
        ));
    }
    if let Some((need, free)) = c.ram_busy {
        v.push(trf(
            "These models need about {need} of memory, and {free} is free now. Close other programs before you translate.",
            &[("need", &gb(need)), ("free", &gb(free))],
        ));
    }
    for p in &c.missing {
        v.push(trf(
            "The voices need {program}, which is not installed: {how}.",
            &[("program", p.as_str()), ("how", &how_to_get(p))],
        ));
    }
    v
}

/// How to install a program the voices need (`check::how_to_get`, in the
/// app's language).
fn how_to_get(program: &str) -> String {
    match program {
        "espeak-ng" if cfg!(target_os = "macos") => "brew install espeak-ng".into(),
        "espeak-ng" if cfg!(windows) => tr("install espeak-ng from github.com/espeak-ng/espeak-ng/releases and add it to PATH").into(),
        "espeak-ng" => tr("sudo apt install espeak-ng (or your distribution's package)").into(),
        _ => tolmachuk_core::check::how_to_get(program).into(),
    }
}

/// A language's name in the app's language ("English", "англійська").
pub fn lang_name(l: &Lang) -> &str {
    match l.info() {
        Some(i) => tr(i.english),
        None => l.english_name(),
    }
}

/// A language in the lists: its own name, then the name in the app's
/// language when it differs ("Русский (Russian)", "English (англійська)").
pub fn language_label(l: &Lang) -> String {
    match l.info() {
        Some(i) => {
            let here = tr(i.english);
            if i.native.to_lowercase() == here.to_lowercase() {
                i.native.to_string()
            } else {
                format!("{} ({})", i.native, here)
            }
        }
        None => l.to_string(),
    }
}

/// "For Russian: English, Ukrainian".
/// The tested partners are named; the untested ones only counted.
pub fn partners_note(mine: &Lang, tested: &[Lang], untested: usize) -> String {
    if tested.is_empty() && untested == 0 {
        return trf("No language can be translated with {language} yet.", &[("language", lang_name(mine))]);
    }
    let count = untested.to_string();
    if tested.is_empty() {
        return trf(
            "For {language}: {count} languages, none of them tested yet",
            &[("language", lang_name(mine)), ("count", &count)],
        );
    }
    let names: Vec<&str> = tested.iter().map(lang_name).collect();
    let tested = trf("For {language}: {list}", &[("language", lang_name(mine)), ("list", &names.join(", "))]);
    if untested == 0 {
        return tested;
    }
    trf("{tested}; {count} more, not tested yet", &[("tested", &tested), ("count", &count)])
}

/// A package's languages; a long list as the chosen ones and a count.
pub fn language_list(all: &[&str], chosen: &[&str]) -> String {
    const LONG: usize = 6;
    if all.len() <= LONG {
        return all.join(", ");
    }
    let named: Vec<&str> = all.iter().copied().filter(|l| chosen.contains(l)).collect();
    let count = (all.len() - named.len()).to_string();
    trf("{list} and {count} more", &[("list", &named.join(", ")), ("count", &count)])
}

/// The state line's languages: "Russian → English".
pub fn route(source: &Lang, target: &Lang) -> String {
    format!("{} → {}", lang_name(source), lang_name(target))
}

/// What the daemon is doing while it starts, from its `stage` and the
/// package's name; its own English `step` when it gives no stage.
pub fn start_step(stage: Option<StartStage>, package: Option<&str>, step: &str) -> String {
    let what = match stage {
        Some(StartStage::LoadingTranslator) => tr("Loading the translation model"),
        Some(StartStage::LoadingVoice) => tr("Loading the voice"),
        Some(StartStage::LoadingEngine) => tr("Loading speech recognition"),
        Some(StartStage::OpeningDevices) => return tr("Opening the audio devices").into(),
        None => return step.to_string(),
    };
    match package {
        Some(p) => format!("{what} ({p})"),
        None => what.to_string(),
    }
}

/// What to do about a failure, from the daemon's hint kind; its own
/// English text for a kind this app does not know.
pub fn hint(kind: HintKind, text: &str) -> String {
    match kind {
        HintKind::ModelsMissing => tr("Model files are missing. Download them in Settings › Models and storage, or set up again.").into(),
        HintKind::EspeakMissing => tr("The voice needs espeak-ng, which is not installed. macOS: `brew install espeak-ng`; Windows: install espeak-ng and add it to PATH.").into(),
        HintKind::MicPermission => tr("Tolmachuk may not use the microphone. macOS: System Settings › Privacy & Security › Microphone; Windows: Settings › Privacy & security › Microphone.").into(),
        HintKind::AudioDriverMissing => tr("Tolmachuk's audio device is not installed: install the Tolmachuk audio driver (Windows) or plug-in (macOS), or choose other devices.").into(),
        HintKind::DeviceUnavailable => tr("An audio device in the settings is missing or used by another program. Plug it in, or choose another device.").into(),
        HintKind::OutOfMemory => tr("There is not enough memory for the models. Close other programs, or translate one way only.").into(),
        #[allow(unreachable_patterns)]
        _ => text.to_string(),
    }
}

// ------------------------------------------------------------ routing ----

/// `installer`: the app can install the missing device itself (macOS, the
/// plug-in in the app bundle), with the button `plugin_action` names.
pub fn route_note(n: &RouteNote, os: Os, installer: bool) -> String {
    match n {
        RouteNote::Missing { mic, speaker } => {
            let what = match (mic, speaker) {
                (true, true) => tr("call apps can neither hear the translation nor send their sound to Tolmachuk"),
                (true, false) => tr("call apps cannot hear the translation"),
                _ => tr("Tolmachuk cannot hear the call"),
            };
            match os {
                Os::MacOs if installer => trf(
                    "The Tolmachuk audio plug-in is not installed, so {what}. Press “{button}”: macOS asks for an \
                     administrator's password, and the sound stops for a moment. Until then Tolmachuk works in person: \
                     choose a microphone and your speakers here.",
                    &[("what", what), ("button", PLUGIN_INSTALL())],
                ),
                Os::MacOs => trf(
                    "The Tolmachuk audio plug-in is not installed, so {what}. Install it ({source}), then press Refresh. \
                     Until then Tolmachuk works in person: choose a microphone and your speakers here.",
                    &[("what", what), ("source", "drivers/macos/tolmachuk-audio")],
                ),
                _ => trf(
                    "The Tolmachuk audio driver is not installed, so {what}. Install it ({source}), then press Refresh. \
                     Until then Tolmachuk works in person: choose a microphone and your speakers here.",
                    &[("what", what), ("source", "drivers/windows/tolmachuk-vad")],
                ),
            }
        }
        RouteNote::Broken(problem) => trf("Tolmachuk's audio driver cannot be used: {problem}", &[("problem", problem)]),
        RouteNote::WhileTranslating => trf(
            "Tolmachuk's devices appear while it translates: start translation, then choose “{mic}” in the call app.",
            &[("mic", crate::routing::device_names(os).0)],
        ),
        RouteNote::DefaultIsTolmachuk(slot) => match slot {
            Slot::OutListen | Slot::InListen => tr(
                "The system's default microphone is Tolmachuk's own device, so Tolmachuk would hear itself. Choose your microphone here.",
            )
            .into(),
            Slot::OutSpeak | Slot::InSpeak => tr("The system's default output is Tolmachuk's own device, so the translation would go back \
                 into the call. Choose your speakers or headphones here.")
            .into(),
        },
        RouteNote::SystemDefaultIsTolmachuk { input: true } => tr("Windows made the Tolmachuk microphone its default microphone, so \
             other programs hear nothing. Choose your own in Settings › System › Sound.")
        .into(),
        RouteNote::SystemDefaultIsTolmachuk { input: false } => tr("Windows made the Tolmachuk speaker its default output, so other \
             programs play where nobody hears them. Choose your own in Settings › System › Sound.")
        .into(),
        RouteNote::SameMicrophone => tr("Both directions listen to the same microphone, so each would translate everything said. \
             Translate one direction at a time, or use a second microphone for the other person.")
        .into(),
    }
}

// ------------------------------------------------------------ plug-in ----

/// The button for Tolmachuk's audio plug-in.
pub fn plugin_action(offer: PluginOffer) -> &'static str {
    match offer {
        PluginOffer::Install => PLUGIN_INSTALL(),
        PluginOffer::Update => PLUGIN_UPDATE(),
    }
}

fn plugin_devices() -> [(&'static str, &'static str); 2] {
    use tolmachuk_core::config::{MACOS_VIRTUAL_MIC_DEVICE, MACOS_VIRTUAL_SPEAKER_DEVICE};
    [("mic", MACOS_VIRTUAL_MIC_DEVICE), ("speaker", MACOS_VIRTUAL_SPEAKER_DEVICE)]
}

/// The line in macOS's password dialog (installing).
pub fn plugin_prompt_install() -> String {
    trf("Tolmachuk wants to install its audio devices, “{mic}” and “{speaker}”.", &plugin_devices())
}

/// What became of installing or removing it.
pub fn plugin_result(removing: bool, r: &Result<(), PluginError>) -> String {
    match (removing, r) {
        (_, Err(PluginError::Cancelled)) => String::new(),
        (false, Ok(())) => trf("The audio devices are installed: “{mic}” and “{speaker}”.", &plugin_devices()),
        (true, Ok(())) => PLUGIN_REMOVED().into(),
        (false, Err(PluginError::Failed(e))) => trf("The audio devices were not installed: {error}", &[("error", e)]),
        (true, Err(PluginError::Failed(e))) => trf("The audio devices were not removed: {error}", &[("error", e)]),
    }
}

// ------------------------------------------------------------- meters ----

pub fn device(name: &str, default: bool) -> String {
    if default {
        trf("{name} (default)", &[("name", name)])
    } else {
        name.to_string()
    }
}

pub fn models_needed(total: &str) -> String {
    trf("Tolmachuk needs these models ({total} to download). They stay on this computer.", &[("total", total)])
}

/// "What you say: translation model".
pub fn package_place(direction: tolmachuk_core::config::Direction, role: tolmachuk_core::config::EngineRole) -> String {
    use tolmachuk_core::config::{Direction, EngineRole};
    match (direction, role) {
        (Direction::Outgoing, EngineRole::Tts) => tr("What you say: voice"),
        (Direction::Incoming, EngineRole::Tts) => tr("What they say: voice"),
        (Direction::Outgoing, _) => tr("What you say: translation model"),
        (Direction::Incoming, _) => tr("What they say: translation model"),
    }
    .to_string()
}

/// "Gemma 4 E4B · about 5.3 GB of memory", from the
/// catalogue's own fields.
pub fn package_option(p: &tolmachuk_core::models::Package) -> String {
    let mut parts = vec![p.name.clone()];
    if p.ram_mb > 0 {
        parts.push(trf("about {size} of memory", &[("size", &gigabytes(p.ram_mb as f64 / 1000.0))]));
    }
    parts.join(" · ")
}

/// The models folder's note, when other folders are searched too.
pub fn models_folder_also(dirs: &[String]) -> String {
    format!("{} {}", MODELS_FOLDER_NOTE(), trf("Also used: {folders}.", &[("folders", &dirs.join(", "))]))
}

pub fn copy_failed(e: &str) -> String {
    trf("Not copied: {error}", &[("error", e)])
}

pub fn saved(path: &str) -> String {
    trf("Saved to {path}", &[("path", path)])
}

pub fn not_saved(e: &str) -> String {
    trf("Not saved: {error}", &[("error", e)])
}

pub fn free_space(free: &str) -> String {
    trf("Free disk space: {free}", &[("free", free)])
}

pub fn downloading(done: &str, total: &str) -> String {
    trf("Downloading: {done} of {total}", &[("done", done), ("total", total)])
}

pub fn exited(why: &str) -> String {
    format!("{} ({why})", STOPPED())
}

pub fn role(role: tolmachuk_core::config::EngineRole) -> &'static str {
    use tolmachuk_core::config::EngineRole::*;
    match role {
        Ast | S2s => tr("Speech translation"),
        Tts => tr("Voice"),
        Asr => tr("Speech recognition"),
        Mt => tr("Text translation"),
    }
}

fn gigabytes(v: f64) -> String {
    format!("{} {}", number(v, 1), tr("GB"))
}

/// Sizes as people read them: "4.75 GB", "82 MB".
pub fn size(bytes: u64) -> String {
    let units = [tr("B"), tr("KB"), tr("MB"), tr("GB"), tr("TB")];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < units.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} {}", units[0])
    } else if v < 10.0 {
        format!("{} {}", number(v, 2), units[u])
    } else if v < 100.0 {
        format!("{} {}", number(v, 1), units[u])
    } else {
        format!("{} {}", number(v, 0), units[u])
    }
}

// --------------------------------------------------------------- tray ----

/// Under "Start Tolmachuk when I sign in".
/// The choice to keep the app in the tray when its window closes.
pub fn keep_in_tray(os: Os) -> &'static str {
    match os {
        Os::MacOs => tr("Keep Tolmachuk in the menu bar when I close the window"),
        _ => tr("Keep Tolmachuk in the tray when I close the window"),
    }
}

pub fn keep_in_tray_note(os: Os) -> String {
    let quit = &[("quit", TRAY_QUIT())];
    match os {
        Os::MacOs => trf("To quit, choose “{quit}” in its menu in the menu bar.", quit),
        _ => trf("To quit, choose “{quit}” in the menu of its tray icon.", quit),
    }
}

pub fn autostart_note(os: Os) -> &'static str {
    match os {
        Os::MacOs => tr("It starts in the menu bar, without a window."),
        Os::Windows => tr("It starts in the tray, by the clock, without a window."),
        Os::Linux => tr("It opens its window."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_texts() {
        let n = RouteNote::Missing { mic: true, speaker: false };
        let w = route_note(&n, Os::Windows, false);
        assert!(w.starts_with("The Tolmachuk audio driver is not installed, so call apps cannot hear the translation."), "{w}");
        assert!(w.contains("Install it (drivers/windows/tolmachuk-vad), then press Refresh. Until"), "{w}");
        assert!(route_note(&n, Os::MacOs, false).contains("Install it (drivers/macos/tolmachuk-audio)"));
        let m = route_note(&n, Os::MacOs, true);
        assert!(m.contains("Press “Install audio devices”: macOS asks for an administrator's password, and the sound"), "{m}");
        assert_eq!(plugin_result(false, &Err(PluginError::Cancelled)), "");
        assert!(plugin_result(true, &Err(PluginError::Failed("e".into()))).ends_with("removed: e"));
        assert!(route_note(&RouteNote::WhileTranslating, Os::Linux, false).contains("“Tolmachuk Mic (translated)”"));
        for n in [
            RouteNote::DefaultIsTolmachuk(Slot::InSpeak),
            RouteNote::SystemDefaultIsTolmachuk { input: true },
            RouteNote::SameMicrophone,
        ] {
            let t = route_note(&n, Os::Windows, false);
            assert!(!t.contains("  ") && t.ends_with('.'), "{t}");
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4_750_000_000), "4.75 GB");
        assert_eq!(size(82_000_000), "82.0 MB");
        assert_eq!(size(349_886_476), "350 MB");
    }

    #[test]
    fn check_texts() {
        use tolmachuk_core::check::{verdict, DirectionResult, Timing};
        let t = |rtf, e2e| Timing { rtf, end_to_end_ms: e2e, ..Timing::default() };
        let d = |session: &str, alone, together| DirectionResult {
            session: session.into(),
            direction: None,
            source_lang: Lang::new("ru"),
            target_lang: Lang::new("en"),
            chain: "ast".into(),
            problem: None,
            alone,
            together,
            heard: String::new(),
            translated: String::new(),
        };
        let pass = verdict(&[d(OUTGOING_SESSION, Some(t(0.4, 2_940.0)), None)], false);
        assert_eq!(verdict_headline(&pass), "Fast enough: you hear the translation about 2.9 s after the speaker stops.");
        assert!(verdict_details(&pass).is_empty());
        let fail = verdict(
            &[
                // the delay counts alone (one person at a time), the speed together
                d(OUTGOING_SESSION, Some(t(0.4, 6_000.0)), Some(t(1.2, 9_000.0))),
                d(INCOMING_SESSION, Some(t(0.5, 3_000.0)), Some(t(0.8, 5_000.0))),
            ],
            true,
        );
        assert!(verdict_headline(&fail).starts_with("Too slow"));
        assert_eq!(
            verdict_details(&fail),
            [
                "With both directions at once, translating what you say takes 120% of the time it is spoken in: it falls further and further behind.",
                "The translation of what you say comes 6.0 s after speech ends.",
                "With both directions at once, translating what they say takes 80% of the time it is spoken in: little to spare.",
                "Translate in one direction only: in Directions, choose “Only what they say”. On its own that direction is fast enough.",
                "Close other programs while you translate.",
                "Try a lighter model set.",
            ]
        );
        // each fine alone, too slow together
        let one_way = verdict(
            &[
                d(OUTGOING_SESSION, Some(t(0.4, 2_500.0)), Some(t(1.2, 9_000.0))),
                d(INCOMING_SESSION, Some(t(0.5, 3_000.0)), Some(t(0.8, 5_000.0))),
            ],
            false,
        );
        assert_eq!(
            verdict_headline(&one_way),
            "Fast enough for one direction at a time: you hear the translation about 3.0 s after the speaker stops. Both directions at once are too slow."
        );
        assert!(verdict_details(&one_way).contains(
            &"Translate one direction at a time: in Directions, choose “Only what I say” or “Only what they say”.".to_string()
        ));
        let c = StaticCheck {
            disk_short: Some((5_000_000_000, 1_000_000_000)),
            ram_short: None,
            ram_busy: Some((5_500, 3_072)),
            missing: vec!["espeak-ng".into()],
        };
        let w = static_warnings(&c);
        assert_eq!(w[0], "Not enough disk space: 5.00 GB needed, 1.00 GB free.");
        assert!(w[1].contains("5.4 GB of memory, and 3.0 GB is free"), "{}", w[1]);
        assert!(w[2].starts_with("The voices need espeak-ng"));
    }

    #[test]
    fn labels() {
        assert_eq!(language_label(&Lang::new("ru")), "Русский (Russian)");
        assert_eq!(language_label(&Lang::new("en")), "English");
        assert_eq!(partners_note(&Lang::new("ru"), &[Lang::new("en"), Lang::new("uk")], 0), "For Russian: English, Ukrainian");
        assert_eq!(
            partners_note(&Lang::new("ru"), &[Lang::new("en")], 40),
            "For Russian: English; 40 more, not tested yet"
        );
        assert_eq!(partners_note(&Lang::new("de"), &[], 42), "For German: 42 languages, none of them tested yet");
        assert_eq!(language_list(&["English", "Russian"], &["Russian"]), "English, Russian");
        let many = ["A", "B", "C", "D", "E", "F", "G", "H"];
        assert_eq!(language_list(&many, &["B", "H"]), "B, H and 6 more");
    }
}
