//! Every user-facing text the Rust side builds, in one place for
//! translation (Phase 10). Texts written in `ui/app.slint` are marked with
//! `@tr(...)` there.

use tolmach_core::lang::Lang;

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
    fn sizes() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(4_750_000_000), "4.75 GB");
        assert_eq!(size(82_000_000), "82.0 MB");
        assert_eq!(size(349_886_476), "350 MB");
    }

    #[test]
    fn labels() {
        assert_eq!(language_label(&Lang::new("ru")), "Русский (Russian)");
        assert_eq!(language_label(&Lang::new("en")), "English");
        assert_eq!(partners_note(&Lang::new("ru"), &[Lang::new("en"), Lang::new("uk")]), "For Russian: English, Ukrainian");
    }
}
