//! `app.toml`: the simple app's settings, beside the daemon's config.
//!
//! The app keeps its choices here (languages, directions, devices, chosen
//! packages) and writes `config.toml` from them with
//! [`tolmach_core::setup::generate`], which keeps what it does not own.
//! Every field is optional, so later versions can add fields and older
//! files still load.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tolmach_core::config::Config;
use tolmach_core::models::Catalogue;
use tolmach_core::setup::{read_back, AppSettings};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppFile {
    /// SHA-256 of `config.toml` as the app last wrote it ([`config_hash`]):
    /// a different hash means someone edited it since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<AppSettings>,
}

impl AppFile {
    /// `app.toml` beside the default config.
    pub fn default_path() -> PathBuf {
        Config::default_path().with_file_name("app.toml")
    }

    /// `app.toml` beside a config.
    pub fn path_beside(config: &Path) -> PathBuf {
        config.with_file_name("app.toml")
    }

    /// The file, or `None` when there is none yet (the app then starts
    /// with setup).
    pub fn load(path: &Path) -> anyhow::Result<Option<AppFile>> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(Some(toml::from_str(&s).with_context(|| format!("in {}", path.display()))?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Written whole or not at all.
    pub fn save(&self, path: &Path) -> anyhow::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }
}

/// SHA-256 of a config file's text, as hex.
pub fn config_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `cfg` is the one the simple app manages: `app.toml` has
/// settings, and the config still reads back to the same languages. Then
/// `tolmach-gui` says that languages, models and devices are set in the app.
pub fn managed_by_app(app: Option<&AppFile>, cfg: &Config, cat: &Catalogue) -> bool {
    let Some(s) = app.and_then(|a| a.settings.as_ref()) else { return false };
    read_back(cfg, cat).is_some_and(|r| {
        r.my_language.same_language(&s.my_language)
            && r.their_language.same_language(&s.their_language)
            && r.directions == s.directions
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmach_core::lang::Lang;
    use tolmach_core::models::Directions;
    use tolmach_core::setup::{generate, Machine};

    fn settings() -> AppSettings {
        AppSettings::new(Lang::new("ru"), Lang::new("en"), Directions::Both)
    }

    #[test]
    fn round_trip() {
        let cat = Catalogue::builtin();
        let mut s = settings();
        s.packages = Some(s.chains(cat).unwrap());
        let file = AppFile { config_hash: Some(config_hash("x")), settings: Some(s) };
        let dir = std::env::temp_dir().join(format!("tolmach-app-toml-{}", std::process::id()));
        let path = dir.join("app.toml");
        file.save(&path).unwrap();
        assert_eq!(AppFile::load(&path).unwrap(), Some(file));
        // an empty or older file loads too; a missing one is None
        std::fs::write(&path, "").unwrap();
        assert_eq!(AppFile::load(&path).unwrap(), Some(AppFile::default()));
        assert_eq!(AppFile::load(&dir.join("none.toml")).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_is_sha256() {
        assert_eq!(config_hash("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn the_banner_shows_only_for_the_apps_config() {
        let cat = Catalogue::builtin();
        let dir_of = |p: &tolmach_core::models::Package| PathBuf::from("/models").join(&p.id);
        let m = Machine { dir_of: &dir_of, cores: 8 };
        let cfg = generate(&settings(), cat, &m, None).unwrap();
        let app = AppFile { config_hash: None, settings: Some(settings()) };
        assert!(managed_by_app(Some(&app), &cfg, cat));
        assert!(!managed_by_app(None, &cfg, cat), "no app.toml");
        assert!(!managed_by_app(Some(&AppFile::default()), &cfg, cat));
        let other = AppFile { config_hash: None, settings: Some(AppSettings::new(Lang::new("uk"), Lang::new("en"), Directions::Both)) };
        assert!(!managed_by_app(Some(&other), &cfg, cat), "other languages");
        assert!(!managed_by_app(Some(&app), &Config::example(), cat), "a hand-written config");
    }
}
