//! Help for pointing a call app at Tolmach's devices: the texts are data
//! (`data/call-apps.toml`), one per call app and operating system.

use serde::Deserialize;
use std::collections::BTreeMap;
use std::sync::OnceLock;
use tolmach_client::text::Os;

#[derive(Debug, Clone, Deserialize)]
pub struct CallApp {
    pub id: String,
    pub name: String,
    /// When the texts were last tried by hand ("" = not yet): for people
    /// keeping the file, and its test.
    #[serde(default)]
    #[allow(dead_code)]
    pub checked: String,
    mic: Texts,
    speaker: Texts,
}

/// Keyed `any`, `windows`, `macos`, `linux`.
type Texts = BTreeMap<String, String>;

#[derive(Deserialize)]
struct File {
    app: Vec<CallApp>,
}

/// The id of the entry for any other app.
pub const OTHER: &str = "other";

/// The call apps, in the file's order ("other" last).
pub fn apps() -> &'static [CallApp] {
    static APPS: OnceLock<Vec<CallApp>> = OnceLock::new();
    APPS.get_or_init(|| {
        toml::from_str::<File>(include_str!("../data/call-apps.toml")).expect("data/call-apps.toml parses (a test checks)").app
    })
}

/// The app `id`, else "other".
pub fn app(id: Option<&str>) -> &'static CallApp {
    let all = apps();
    id.and_then(|id| all.iter().find(|a| a.id == id))
        .or_else(|| all.iter().find(|a| a.id == OTHER))
        .expect("an \"other\" entry")
}

fn os_key(os: Os) -> &'static str {
    match os {
        Os::Windows => "windows",
        Os::MacOs => "macos",
        Os::Linux => "linux",
    }
}

/// Tolmach's microphone and speaker as the call app lists them.
pub fn device_names(os: Os) -> (&'static str, &'static str) {
    match os {
        Os::Windows => ("Tolmach Virtual Microphone", "Tolmach Virtual Speaker"),
        Os::MacOs => (tolmach_core::config::MACOS_VIRTUAL_MIC_DEVICE, tolmach_core::config::MACOS_VIRTUAL_SPEAKER_DEVICE),
        Os::Linux => (tolmach_core::setup::VIRTUAL_MIC_DESCRIPTION, tolmach_core::setup::VIRTUAL_SPEAKER_DESCRIPTION),
    }
}

impl CallApp {
    fn text(&self, texts: &Texts, os: Os) -> Option<String> {
        let t = kept(texts.get(os_key(os)).or_else(|| texts.get("any"))?);
        let (mic, speaker) = device_names(os);
        Some(crate::i18n::trf(t, &[("mic", mic), ("speaker", speaker)]))
    }
    /// The app's name: "Another app" is translated.
    pub fn label(&self) -> String {
        if self.id == OTHER {
            crate::i18n::tr(kept(&self.name)).to_string()
        } else {
            self.name.clone()
        }
    }
    /// Choosing Tolmach's microphone in this app.
    pub fn mic_help(&self, os: Os) -> String {
        self.text(&self.mic, os).unwrap_or_default()
    }
    /// Choosing Tolmach's speaker in this app.
    pub fn speaker_help(&self, os: Os) -> String {
        self.text(&self.speaker, os).unwrap_or_default()
    }
}

/// The same text, borrowed from [`apps`], which is read once and kept for
/// the app's life (translation looks texts up as `&'static str`).
fn kept(s: &str) -> &'static str {
    apps()
        .iter()
        .flat_map(|a| std::iter::once(&a.name).chain(a.mic.values()).chain(a.speaker.values()))
        .find(|t| t.as_str() == s)
        .map(String::as_str)
        .expect("a text of the call apps")
}

/// Every text to translate, for the translation test.
#[cfg(test)]
pub fn all_texts() -> Vec<String> {
    let mut v = Vec::new();
    for a in apps() {
        if a.id == OTHER {
            v.push(a.name.clone());
        }
        v.extend(a.mic.values().chain(a.speaker.values()).cloned());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_app_has_every_text() {
        let all = apps();
        assert!(all.len() >= 7);
        assert_eq!(all.last().unwrap().id, OTHER);
        for a in all {
            assert!(a.checked.is_empty() || a.checked.len() == 10, "{}: checked = YYYY-MM-DD", a.id);
            for os in [Os::Windows, Os::MacOs, Os::Linux] {
                for t in [a.mic_help(os), a.speaker_help(os)] {
                    assert!(!t.is_empty(), "{} on {os:?}", a.id);
                    assert!(!t.contains('{'), "{}: {t}", a.id);
                }
            }
        }
        let ids: Vec<&str> = all.iter().map(|a| a.id.as_str()).collect();
        for want in ["zoom", "teams", "meet", "discord", "telegram", "whatsapp"] {
            assert!(ids.contains(&want), "{want}");
        }
    }

    #[test]
    fn names_follow_the_system() {
        let zoom = app(Some("zoom"));
        assert!(zoom.mic_help(Os::Windows).contains("“Tolmach Virtual Microphone”"));
        assert!(zoom.speaker_help(Os::MacOs).contains("“Tolmach Speaker”"));
        assert!(app(Some("telegram")).speaker_help(Os::Windows).contains("Volume mixer"));
        assert_eq!(app(Some("nonsense")).id, OTHER);
        assert_eq!(app(None).id, OTHER);
    }
}
