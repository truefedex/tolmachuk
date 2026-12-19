//! Every user-facing text the Rust side builds, in one place for
//! translation (Phase 10). Texts written in `ui/app.slint` are marked with
//! `@tr(...)` there.

use crate::flow::{RouteNote, Slot};
use tolmach_client::text::Os;
use tolmach_core::check::{Level, Reason, StaticCheck, Suggestion, Verdict};
use tolmach_core::lang::Lang;
use tolmach_core::setup::{INCOMING_SESSION, OUTGOING_SESSION};

pub const STOPPED: &str = "Stopped";
pub const LOADING: &str = "Loading models…";
pub const TRANSLATING: &str = "Translating";
pub const STOPPING: &str = "Stopping…";
pub const FAILED: &str = "Failed";
pub const RESTARTING: &str = "Restarting with the new settings…";

pub const HEADPHONES: &str =
    "Use headphones: Tolmach has no echo suppression, so your speakers would be translated again.";
pub const DEVICES_LOADING: &str = "Looking for audio devices…";

pub const MIC_DEFAULT: &str = "My microphone (system default)";
pub const SPEAKERS_DEFAULT: &str = "My speakers or headphones (system default)";
pub const CALL_MIC: &str = "The call (Tolmach virtual microphone)";
pub const CALL_SPEAKER: &str = "The call (Tolmach virtual speaker)";

pub const MODELS_INSTALLED: &str = "All models are installed.";
pub const ME: &str = "Me";
pub const THEM: &str = "Them";
pub const NOT_SPOKEN: &str = "not spoken";
pub const PARTLY_SPOKEN: &str = "partly spoken";
pub const NOT_TRANSLATED: &str = "not translated";
pub const COPIED: &str = "Copied.";
pub const SAVE_FILTER: &str = "Text";
pub const DOWNLOAD_FIRST: &str = "Download the models first, then apply.";
pub const DOWNLOAD_CANCELLED: &str = "Download stopped. It resumes where it stopped next time.";
pub const DOWNLOAD_DONE: &str = "Downloaded.";
pub const MODELS_LOADING: &str = "Reading the model list…";

pub const OTHER_CONFIG: &str = "Translation is running with settings from somewhere else (Advanced settings or the command line).";
pub const NO_CONFIG_PATH: &str = "Translation is running, started from somewhere else.";
pub const HAND_CONFIG_READONLY: &str =
    "These settings were customized in Advanced settings. Use Reset to automatic setup to change them here.";
pub const APPLIED: &str = "Settings saved.";

pub const CHECK_LOADING: &str = "Loading the models…";
pub const CHECK_CANCELLED: &str = "Check stopped.";
pub const CHECK_NONE: &str = "Not checked yet.";

/// A session as the user knows it.
pub fn session_label(session: &str) -> String {
    match session {
        OUTGOING_SESSION => "what you say".into(),
        INCOMING_SESSION => "what they say".into(),
        other => other.into(),
    }
}

pub fn check_measuring(session: &str, together: bool) -> String {
    if together {
        format!("Translating {} with both directions at once…", session_label(session))
    } else {
        format!("Translating {}…", session_label(session))
    }
}

pub fn check_failed(e: &str) -> String {
    format!("The check did not finish: {e}")
}

fn seconds(ms: f64) -> String {
    format!("{:.1} s", ms / 1000.0)
}

/// The check's result in one sentence.
pub fn verdict_headline(v: &Verdict) -> String {
    let delay = v.end_to_end_ms.map(seconds).unwrap_or_default();
    match v.level {
        Level::Pass => format!("Fast enough: you hear the translation about {delay} after the speaker stops."),
        Level::Borderline => format!(
            "Borderline: you hear the translation about {delay} after the speaker stops, and it may fall behind when people talk for long."
        ),
        Level::Fail => "Too slow: this computer cannot keep up with these models.".into(),
        Level::Unknown => "The speed could not be measured.".into(),
    }
}

/// Why, then what would help, one line each.
pub fn verdict_details(v: &Verdict) -> Vec<String> {
    let mut lines: Vec<String> = v
        .reasons
        .iter()
        .map(|r| match r {
            Reason::TooSlow { session, rtf } => format!(
                "Translating {} takes {:.0}% of the time it is spoken in: it falls further and further behind.",
                session_label(session),
                rtf * 100.0
            ),
            Reason::Slow { session, rtf } => format!(
                "Translating {} takes {:.0}% of the time it is spoken in: little to spare.",
                session_label(session),
                rtf * 100.0
            ),
            Reason::LongDelay { session, end_to_end_ms } => {
                format!("The translation of {} comes {} after speech ends.", session_label(session), seconds(*end_to_end_ms))
            }
            Reason::NotMeasured { session, problem } => {
                format!("{} was not measured: {problem}.", capitalized(&session_label(session)))
            }
        })
        .collect();
    lines.extend(v.suggestions.iter().map(|s| match s {
        Suggestion::OneDirection { session } => {
            format!("Try translating one direction only ({}): on its own it is fast enough.", session_label(session))
        }
        Suggestion::CloseOtherPrograms => "Close other programs while you translate.".into(),
        Suggestion::LighterModels => "Try a lighter model set.".into(),
    }));
    lines
}

fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// What the static check found before the download, one line each.
pub fn static_warnings(c: &StaticCheck) -> Vec<String> {
    let gb = |mb: u64| format!("{:.1} GB", mb as f64 / 1024.0);
    let mut v = Vec::new();
    if let Some((need, free)) = c.disk_short {
        v.push(format!("Not enough disk space: {} needed, {} free.", size(need), size(free)));
    }
    if let Some((need, total)) = c.ram_short {
        v.push(format!(
            "These models need about {} of memory, and this computer has {}. They may not start, or be very slow.",
            gb(need),
            gb(total)
        ));
    }
    if let Some((need, free)) = c.ram_busy {
        v.push(format!(
            "These models need about {} of memory, and {} is free now. Close other programs before you translate.",
            gb(need),
            gb(free)
        ));
    }
    for p in &c.missing {
        v.push(format!("The voices need {p}, which is not installed: {}.", tolmach_core::check::how_to_get(p)));
    }
    v
}

pub fn language_label(l: &Lang) -> String {
    match l.info() {
        Some(i) if i.native != i.english => format!("{} ({})", i.native, i.english),
        Some(i) => i.english.to_string(),
        None => l.to_string(),
    }
}

/// "For Russian: English, Ukrainian".
pub fn partners_note(mine: &Lang, partners: &[Lang]) -> String {
    if partners.is_empty() {
        return format!("No language can be translated with {} yet.", mine.english_name());
    }
    let names: Vec<&str> = partners.iter().map(|l| l.english_name()).collect();
    format!("For {}: {}", mine.english_name(), names.join(", "))
}

// ------------------------------------------------------------ routing ----

/// Under "What I say" on macOS.
pub const MIC_PERMISSION_MACOS: &str =
    "The first time, macOS asks to let Tolmach use the microphone. If you said no: System Settings › Privacy & Security › Microphone, turn Tolmach on.";

pub fn route_note(n: &RouteNote, os: Os) -> String {
    match n {
        RouteNote::Missing { mic, speaker } => {
            let what = match (mic, speaker) {
                (true, true) => "call apps can neither hear the translation nor send their sound to Tolmach",
                (true, false) => "call apps cannot hear the translation",
                _ => "Tolmach cannot hear the call",
            };
            let (thing, source) = match os {
                Os::MacOs => ("audio plug-in", "drivers/macos/tolmach-audio"),
                _ => ("audio driver", "drivers/windows/tolmach-vad"),
            };
            format!(
                "The Tolmach {thing} is not installed, so {what}. Install it ({source}), then press Refresh. \
                 Until then Tolmach works in person: choose a microphone and your speakers here."
            )
        }
        RouteNote::Broken(problem) => format!("Tolmach's audio driver cannot be used: {problem}"),
        RouteNote::WhileTranslating => format!(
            "Tolmach's devices appear while it translates: start translation, then choose “{}” in the call app.",
            crate::routing::device_names(os).0
        ),
        RouteNote::DefaultIsTolmach(slot) => match slot {
            Slot::OutListen | Slot::InListen => {
                "The system's default microphone is Tolmach's own device, so Tolmach would hear itself. Choose your microphone here."
                    .into()
            }
            Slot::OutSpeak | Slot::InSpeak => "The system's default output is Tolmach's own device, so the translation would go back \
                 into the call. Choose your speakers or headphones here."
                .into(),
        },
        RouteNote::SystemDefaultIsTolmach { input: true } => "Windows made the Tolmach microphone its default microphone, so \
             other programs hear nothing. Choose your own in Settings › System › Sound."
            .into(),
        RouteNote::SystemDefaultIsTolmach { input: false } => "Windows made the Tolmach speaker its default output, so other \
             programs play where nobody hears them. Choose your own in Settings › System › Sound."
            .into(),
        RouteNote::SameMicrophone => "Both directions listen to the same microphone, so each would translate everything said. \
             Translate one direction at a time, or use a second microphone for the other person."
            .into(),
    }
}

// ------------------------------------------------------------- meters ----

pub const METER_ME: &str = "What you say";
pub const METER_THEM: &str = "What they say";
pub const METER_QUIET: &str = "Quiet";
pub const HEAR_YOU: &str = "We hear you";
pub const HEAR_CALL: &str = "The call's sound reaches Tolmach";
pub const HEAR_THEM: &str = "We hear them";

pub fn device(name: &str, default: bool) -> String {
    if default {
        format!("{name} (default)")
    } else {
        name.to_string()
    }
}

pub fn models_needed(total: &str) -> String {
    format!("Tolmach needs these models ({total} to download). They stay on this computer.")
}

pub const MODELS_USED: &str = "Tolmach uses these models. They stay on this computer.";

pub fn copy_failed(e: &str) -> String {
    format!("Not copied: {e}")
}

pub fn saved(path: &str) -> String {
    format!("Saved to {path}")
}

pub fn not_saved(e: &str) -> String {
    format!("Not saved: {e}")
}

pub fn free_space(free: &str) -> String {
    format!("Free disk space: {free}")
}

pub fn downloading(done: &str, total: &str) -> String {
    format!("Downloading: {done} of {total}")
}

pub fn exited(why: &str) -> String {
    format!("{STOPPED} ({why})")
}

pub fn role(role: tolmach_core::config::EngineRole) -> &'static str {
    use tolmach_core::config::EngineRole::*;
    match role {
        Ast | S2s => "Speech translation",
        Tts => "Voice",
        Asr => "Speech recognition",
        Mt => "Text translation",
    }
}

/// Sizes as people read them: "4.75 GB", "82 MB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1000.0 && u < UNITS.len() - 1 {
        v /= 1000.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else if v < 10.0 {
        format!("{v:.2} {}", UNITS[u])
    } else if v < 100.0 {
        format!("{v:.1} {}", UNITS[u])
    } else {
        format!("{v:.0} {}", UNITS[u])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_texts() {
        let n = RouteNote::Missing { mic: true, speaker: false };
        let w = route_note(&n, Os::Windows);
        assert!(w.starts_with("The Tolmach audio driver is not installed, so call apps cannot hear the translation."), "{w}");
        assert!(w.contains("Install it (drivers/windows/tolmach-vad), then press Refresh. Until"), "{w}");
        assert!(route_note(&n, Os::MacOs).contains("audio plug-in"));
        assert!(route_note(&RouteNote::WhileTranslating, Os::Linux).contains("“Tolmach Mic (translated)”"));
        for n in [
            RouteNote::DefaultIsTolmach(Slot::InSpeak),
            RouteNote::SystemDefaultIsTolmach { input: true },
            RouteNote::SameMicrophone,
        ] {
            let t = route_note(&n, Os::Windows);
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
        use tolmach_core::check::{verdict, DirectionResult, Timing};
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
                "Translating what you say takes 120% of the time it is spoken in: it falls further and further behind.",
                "The translation of what you say comes 6.0 s after speech ends.",
                "Translating what they say takes 80% of the time it is spoken in: little to spare.",
                "Try translating one direction only (what they say): on its own it is fast enough.",
                "Close other programs while you translate.",
                "Try a lighter model set.",
            ]
        );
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
        assert_eq!(partners_note(&Lang::new("ru"), &[Lang::new("en"), Lang::new("uk")]), "For Russian: English, Ukrainian");
    }
}
