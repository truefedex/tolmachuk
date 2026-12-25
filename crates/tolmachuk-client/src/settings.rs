//! `app.toml`: the simple app's settings, beside the daemon's config.
//!
//! The app keeps its choices here (languages, directions, devices, chosen
//! packages) and writes `config.toml` from them with
//! [`tolmachuk_core::setup::generate`], which keeps what it does not own.
//! Every field is optional, so later versions can add fields and older
//! files still load.

use anyhow::Context;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use tolmachuk_core::config::Config;
use tolmachuk_core::models::{Catalogue, ModelList, Package};
use tolmachuk_core::check::{SelftestReport, SysInfo};
use tolmachuk_core::setup::{self, read_back, AppSettings, Machine};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppFile {
    /// SHA-256 of `config.toml` as the app last wrote it ([`config_hash`]):
    /// a different hash means someone edited it since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config_hash: Option<String>,
    /// What closing the window while translating does, once the user
    /// ticked "Don't ask again".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub close_while_translating: Option<CloseChoice>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<AppSettings>,
    /// The last computer check, for the packages and processor it ran on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub computer_check: Option<CheckRecord>,
    /// The models folder chosen in Settings (another drive); `None` = the
    /// system's own. New downloads go there; what is installed elsewhere
    /// stays and is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models_dir: Option<PathBuf>,
    /// The app's language ("en", "uk", "ru", "cs", "pl", "de", "fr", "es"); `None` = the system's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_language: Option<String>,
    /// Closing the window keeps the app in the tray (menu bar), even with
    /// nothing running; it quits from the tray's menu.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_in_tray: bool,
}

/// A computer check's report, kept with what it depends on ([`check_key`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CheckRecord {
    pub key: String,
    pub report: SelftestReport,
}

/// What a computer check's result depends on: the packages (sorted) and
/// the processor. Another model set or another computer checks again.
pub fn check_key(packages: &[String], sys: &SysInfo) -> String {
    let mut p = packages.to_vec();
    p.sort();
    format!("{} | {} | {} cores", p.join(" "), sys.cpu, sys.cpu_cores)
}

impl AppFile {
    /// The kept check report if it is for `key`.
    pub fn check_for(&self, key: &str) -> Option<&SelftestReport> {
        self.computer_check.as_ref().filter(|c| c.key == key).map(|c| &c.report)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseChoice {
    /// Stop translation and close.
    Stop,
    /// Close; translation keeps running in the background.
    Keep,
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

/// The daemon config, as the app sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigState {
    Missing,
    /// What the app last wrote (its hash matches).
    Ours,
    /// Changed since (in `tolmachuk-gui` or by hand), but still read back:
    /// the app can keep those changes and write over it.
    Edited,
    /// Written by hand or changed beyond what the app can read back: the
    /// app's Settings are read-only until "Reset to automatic setup".
    Foreign,
}

pub fn config_state(app: Option<&AppFile>, path: &Path, cat: &Catalogue) -> ConfigState {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return ConfigState::Missing,
        Err(_) => return ConfigState::Foreign,
    };
    if app.and_then(|a| a.config_hash.as_deref()) == Some(config_hash(&text).as_str()) {
        return ConfigState::Ours;
    }
    match Config::from_toml_str(&text).ok().and_then(|c| read_back(&c, cat)) {
        Some(_) => ConfigState::Edited,
        None => ConfigState::Foreign,
    }
}

/// The folder of a package: where it is installed, else where it will be
/// (as `tolmachukd setup` decides with the installer).
pub fn package_dir(list: &ModelList, p: &Package) -> PathBuf {
    list.packages
        .iter()
        .find(|l| l.package.id == p.id)
        .and_then(|l| l.status.dir.clone())
        .unwrap_or_else(|| list.models_dir.join(&p.install_dir))
}

/// The packages `s` needs that are not installed (or not usable).
pub fn missing_packages(s: &AppSettings, list: &ModelList, cat: &Catalogue) -> anyhow::Result<Vec<String>> {
    let set = cat.model_set(s.chains(cat)?);
    Ok(set
        .packages
        .into_iter()
        .filter(|id| !list.packages.iter().any(|l| &l.package.id == id && l.status.state.is_usable()))
        .collect())
}

/// Writes the daemon config for `s`, atomically; returns the hash to keep in
/// `app.toml`. With `keep_changes` a config that reads back is the
/// `previous` (its tuning and hand edits stay); otherwise, or when it does
/// not read back, it is kept as `<config>.bak` and replaced.
pub fn write_config(
    path: &Path,
    s: &AppSettings,
    list: &ModelList,
    cat: &Catalogue,
    keep_changes: bool,
) -> anyhow::Result<String> {
    let previous = match std::fs::read_to_string(path) {
        Ok(text) => Some(Config::from_toml_str(&text).ok().filter(|c| read_back(c, cat).is_some())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let base = match &previous {
        Some(Some(cfg)) if keep_changes => Some(cfg),
        Some(_) => {
            let bak = setup::backup_path(path);
            std::fs::copy(path, &bak).with_context(|| format!("keeping {}", bak.display()))?;
            None
        }
        None => None,
    };
    let dir_of = |p: &Package| package_dir(list, p);
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let cfg = setup::generate(s, cat, &Machine { dir_of: &dir_of, cores }, base)?;
    let text = setup::config_text(&cfg)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, &text)?;
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))?;
    Ok(config_hash(&text))
}

/// SHA-256 of a config file's text, as hex.
pub fn config_hash(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether `cfg` is the one the simple app manages: `app.toml` has
/// settings, and the config still reads back to the same languages. Then
/// `tolmachuk-gui` says that languages, models and devices are set in the app.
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
    use tolmachuk_core::lang::Lang;
    use tolmachuk_core::models::Directions;
    use tolmachuk_core::setup::{generate, Machine};

    fn settings() -> AppSettings {
        AppSettings::new(Lang::new("ru"), Lang::new("en"), Directions::Both)
    }

    #[test]
    fn round_trip() {
        let cat = Catalogue::builtin();
        let mut s = settings();
        s.packages = Some(s.chains(cat).unwrap());
        let file = AppFile {
            config_hash: Some(config_hash("x")),
            close_while_translating: Some(CloseChoice::Keep),
            settings: Some(s),
            computer_check: Some(CheckRecord { key: "k".into(), report: report() }),
            models_dir: Some(PathBuf::from("D:/Tolmachuk models")),
            ui_language: Some("uk".into()),
            keep_in_tray: true,
        };
        let dir = std::env::temp_dir().join(format!("tolmachuk-app-toml-{}", std::process::id()));
        let path = dir.join("app.toml");
        file.save(&path).unwrap();
        assert_eq!(AppFile::load(&path).unwrap(), Some(file));
        // an empty or older file loads too; a missing one is None
        std::fs::write(&path, "").unwrap();
        assert_eq!(AppFile::load(&path).unwrap(), Some(AppFile::default()));
        assert_eq!(AppFile::load(&dir.join("none.toml")).unwrap(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A report with what TOML has to keep: absent values, tagged reasons.
    fn report() -> SelftestReport {
        use tolmachuk_core::check::{verdict, DirectionResult, Timing};
        let t = |rtf| Timing { rtf, end_to_end_ms: 3_100.5, first_piece_ms: 2_200.0, phrases: 2, ..Timing::default() };
        let results = vec![
            DirectionResult {
                session: "me-to-them".into(),
                direction: Some(tolmachuk_core::config::Direction::Outgoing),
                source_lang: Lang::new("ru"),
                target_lang: Lang::new("en"),
                chain: "ast".into(),
                problem: None,
                alone: Some(t(0.4)),
                together: Some(t(0.75)),
                heard: String::new(),
                translated: String::new(),
            },
            DirectionResult {
                session: "them-to-me".into(),
                direction: None,
                source_lang: Lang::new("en"),
                target_lang: Lang::new("ru"),
                chain: "s2s".into(),
                problem: Some("not measured yet".into()),
                alone: None,
                together: None,
                heard: String::new(),
                translated: String::new(),
            },
        ];
        SelftestReport { verdict: verdict(&results, true), results, speech: "x".into() }
    }

    #[test]
    fn check_is_kept_per_packages_and_processor() {
        let sys = SysInfo { cpu: "i5".into(), cpu_cores: 12, ..SysInfo::default() };
        let key = check_key(&["b".into(), "a".into()], &sys);
        assert_eq!(key, check_key(&["a".into(), "b".into()], &sys));
        assert_ne!(key, check_key(&["a".into()], &sys));
        assert_ne!(key, check_key(&["a".into(), "b".into()], &SysInfo { cpu_cores: 8, ..sys.clone() }));
        let file = AppFile { computer_check: Some(CheckRecord { key: key.clone(), report: report() }), ..AppFile::default() };
        assert!(file.check_for(&key).is_some());
        assert!(file.check_for("other").is_none());
    }

    fn list(dir: &Path) -> ModelList {
        ModelList { models_dir: dir.join("models"), legacy_dir: None, other_dirs: Vec::new(), free_bytes: None, packages: Vec::new() }
    }

    #[test]
    fn write_then_keep_or_reset() {
        let cat = Catalogue::builtin();
        let dir = std::env::temp_dir().join(format!("tolmachuk-write-config-{}", std::process::id()));
        let path = dir.join("config.toml");
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = AppFile { config_hash: None, settings: Some(settings()), ..Default::default() };
        assert_eq!(config_state(Some(&app), &path, cat), ConfigState::Missing);

        app.config_hash = Some(write_config(&path, &settings(), &list(&dir), cat, true).unwrap());
        assert_eq!(config_state(Some(&app), &path, cat), ConfigState::Ours);
        let cfg = Config::load(&path).unwrap();
        assert!(cfg.engines["ast"].params["model"].as_str().unwrap().contains("models"));
        assert_eq!(read_back(&cfg, cat).unwrap().my_language.as_str(), "ru");
        assert!(missing_packages(&settings(), &list(&dir), cat).unwrap().contains(&"ast-gemma-4-e2b".to_string()));

        // an edit that reads back is kept by "keep my changes"
        let mut edited = cfg.clone();
        edited.sessions[0].vad.hangover_ms = 777;
        edited.save(&path).unwrap();
        assert_eq!(config_state(Some(&app), &path, cat), ConfigState::Edited);
        let uk = AppSettings::new(Lang::new("ru"), Lang::new("en"), Directions::MineOnly);
        write_config(&path, &uk, &list(&dir), cat, true).unwrap();
        assert_eq!(Config::load(&path).unwrap().sessions[0].vad.hangover_ms, 777);
        // and dropped by a reset, which keeps a copy
        write_config(&path, &uk, &list(&dir), cat, false).unwrap();
        assert_ne!(Config::load(&path).unwrap().sessions[0].vad.hangover_ms, 777);
        assert!(setup::backup_path(&path).exists());

        // a hand-written config is foreign, and replaced only with a copy kept
        Config::example().save(&path).unwrap();
        assert_eq!(config_state(Some(&app), &path, cat), ConfigState::Foreign);
        std::fs::remove_file(setup::backup_path(&path)).unwrap();
        write_config(&path, &uk, &list(&dir), cat, true).unwrap();
        assert!(!Config::from_toml_str(&std::fs::read_to_string(setup::backup_path(&path)).unwrap()).unwrap().sessions.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hash_is_sha256() {
        assert_eq!(config_hash("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn the_banner_shows_only_for_the_apps_config() {
        let cat = Catalogue::builtin();
        let dir_of = |p: &tolmachuk_core::models::Package| PathBuf::from("/models").join(&p.id);
        let m = Machine { dir_of: &dir_of, cores: 8 };
        let cfg = generate(&settings(), cat, &m, None).unwrap();
        let app = AppFile { config_hash: None, settings: Some(settings()), ..Default::default() };
        assert!(managed_by_app(Some(&app), &cfg, cat));
        assert!(!managed_by_app(None, &cfg, cat), "no app.toml");
        assert!(!managed_by_app(Some(&AppFile::default()), &cfg, cat));
        let other = AppFile { config_hash: None, close_while_translating: None, settings: Some(AppSettings::new(Lang::new("uk"), Lang::new("en"), Directions::Both)), computer_check: None, models_dir: None, ui_language: None, keep_in_tray: false };
        assert!(!managed_by_app(Some(&other), &cfg, cat), "other languages");
        assert!(!managed_by_app(Some(&app), &Config::example(), cat), "a hand-written config");
    }
}
