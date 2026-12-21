//! The About page's credits: the installed models (their license and the
//! attribution a CC-BY model requires) and the libraries and programs
//! Tolmachuk uses (`data/libraries.toml`).

use serde::Deserialize;
use tolmachuk_client::text::Os;
use tolmachuk_core::models::ModelList;

#[derive(Debug, Clone, PartialEq)]
pub struct Credit {
    pub title: String,
    pub detail: String,
    pub license: String,
    pub license_url: String,
    pub source_url: String,
}

#[derive(Deserialize)]
struct Library {
    name: String,
    note: String,
    license: String,
    license_url: String,
    source_url: String,
    os: String,
}

#[derive(Deserialize)]
struct File {
    library: Vec<Library>,
}

/// Read once and kept: translation looks the notes up as `&'static str`.
fn all_libraries() -> &'static [Library] {
    static L: std::sync::OnceLock<Vec<Library>> = std::sync::OnceLock::new();
    L.get_or_init(|| {
        toml::from_str::<File>(include_str!("../data/libraries.toml")).expect("data/libraries.toml parses (a test checks)").library
    })
}

/// The notes to translate, for the translation test.
#[cfg(test)]
pub fn library_notes() -> Vec<String> {
    all_libraries().iter().map(|l| l.note.clone()).collect()
}

/// The libraries used on `os`.
pub fn libraries(os: Os) -> Vec<Credit> {
    let key = match os {
        Os::Windows => "windows",
        Os::MacOs => "macos",
        Os::Linux => "linux",
    };
    all_libraries()
        .iter()
        .filter(|l| l.os == "all" || l.os == key)
        .map(|l| Credit {
            title: l.name.clone(),
            detail: crate::i18n::tr(&l.note).to_string(),
            license: l.license.clone(),
            license_url: l.license_url.clone(),
            source_url: l.source_url.clone(),
        })
        .collect()
}

/// The installed models, with the attribution their license asks for.
pub fn models(list: &ModelList) -> Vec<Credit> {
    list.packages
        .iter()
        .filter(|l| l.status.state.is_usable())
        .map(|l| {
            let p = &l.package;
            Credit {
                title: p.name.clone(),
                detail: p.attribution.clone(),
                license: p.license.clone(),
                license_url: p.license_url.clone(),
                source_url: p.source_url.clone(),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_library_is_complete() {
        let all = all_libraries();
        assert!(all.len() >= 7);
        for l in all {
            assert!(!l.name.is_empty() && !l.note.is_empty() && !l.license.is_empty(), "{}", l.name);
            assert!(l.license_url.starts_with("https://") && l.source_url.starts_with("https://"), "{}", l.name);
            assert!(["all", "windows", "macos", "linux"].contains(&l.os.as_str()), "{}: os {}", l.name, l.os);
        }
        let names = |os| libraries(os).into_iter().map(|c| c.title).collect::<Vec<_>>();
        for want in ["llama.cpp", "sherpa-onnx", "ONNX Runtime", "Slint", "eSpeak NG"] {
            assert!(names(Os::MacOs).iter().any(|n| n == want), "{want}");
        }
        // the driver's sample is Windows only
        assert!(names(Os::Windows).iter().any(|n| n.contains("driver samples")));
        assert!(!names(Os::MacOs).iter().any(|n| n.contains("driver samples")));
    }

    #[test]
    fn every_catalogue_model_can_be_credited() {
        // what the page shows comes from these fields: a test in the
        // catalogue checks them too, this one checks the page's needs
        for p in &tolmachuk_core::models::Catalogue::builtin().packages {
            assert!(!p.attribution.is_empty(), "{}: no attribution", p.id);
            assert!(p.license_url.starts_with("https://"), "{}", p.id);
        }
    }
}
