//! The model catalogue: the models Tolmachuk can install, as data
//! (`config/model-catalog.toml`, compiled in), and the recommender that picks
//! a set of them for two languages.
//!
//! A [`Package`] is one installable model: its files (pinned URLs, sizes and
//! SHA-256), its license, the languages it handles, and the engine section to
//! write for it. The simple app offers `tested` packages only.
//!
//! [`Catalogue::recommend`] picks, for each direction of a conversation, the
//! lightest tested chain: one `s2s` package, or an `ast` package (speech to
//! translated text) and a TTS for the target language. Downloading and pinning
//! live in `tolmachuk-models`; nothing here touches the network or the disk.

use crate::config::{EngineConfig, EngineRole};
use crate::lang::Lang;
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// The built-in catalogue's text.
/// Names a catalogue file to use instead of the built-in one (development).
pub const DEV_CATALOGUE_VAR: &str = "TOLMACHUK_CATALOG";

pub const CATALOGUE_TOML: &str = include_str!("../../../config/model-catalog.toml");

/// Engine-section key that names the package an engine was made from; its
/// languages then come from the catalogue (`catalog.rs`).
pub const PACKAGE_KEY: &str = "package";

/// File written into an installed package's folder; not one of its contents.
pub const PACKAGE_MARKER: &str = ".tolmachuk-package";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Catalogue {
    #[serde(rename = "package", default)]
    pub packages: Vec<Package>,
}

/// One installable model (see the field list at the top of
/// `config/model-catalog.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Package {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub role: EngineRole,
    pub kind: String,
    /// `ast`, `s2s`: the speech it hears.
    #[serde(default)]
    pub source_languages: Vec<Lang>,
    /// `ast`, `s2s`: the languages it translates into.
    #[serde(default)]
    pub target_languages: Vec<Lang>,
    /// `tts`: the languages it speaks.
    #[serde(default)]
    pub languages: Vec<Lang>,
    /// `ast`, `s2s`: (source, target) pairs within its languages that are not
    /// tested yet.
    #[serde(default)]
    pub untested_pairs: Vec<(Lang, Lang)>,
    /// `ast`, `s2s`: languages among its source and target languages that
    /// are claimed but not tested: every pair with one is untested.
    #[serde(default)]
    pub untested_languages: Vec<Lang>,
    /// Higher translates better.
    #[serde(default)]
    pub quality: u32,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub license_url: String,
    #[serde(default)]
    pub attribution: String,
    #[serde(default)]
    pub source_url: String,
    #[serde(default)]
    pub tested: bool,
    /// Resident memory with one session.
    #[serde(default)]
    pub ram_mb: u32,
    /// More for each further session that shares the engine.
    #[serde(default)]
    pub ram_mb_per_extra_session: u32,
    /// Programs that must be installed, e.g. `espeak-ng`.
    #[serde(default)]
    pub needs: Vec<String>,
    /// Folder under the models folder.
    pub install_dir: String,
    #[serde(default)]
    pub files: Vec<PackageFile>,
    /// Template of the engine section; `{dir}` in a string is the install
    /// folder.
    #[serde(default)]
    pub engine: toml::Table,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackageFile {
    pub url: String,
    /// Bytes of the download; 0 = not pinned yet.
    #[serde(default)]
    pub size: u64,
    /// SHA-256 of the download, lower-case hex; empty = not pinned yet.
    #[serde(default)]
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpack: Option<Unpack>,
    /// Archives: what they unpack to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<Contents>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unpack {
    /// Every entry lies under `<install_dir>/`.
    #[serde(rename = "tar.bz2")]
    TarBz2,
}

/// The files an archive unpacks to, relative to the install folder. They are
/// pinned as their number, total size, and the SHA-256 of their listing (see
/// [`Contents::listing`]), because archives are deleted after unpacking and
/// a voice holds hundreds of files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contents {
    pub files: u64,
    pub size: u64,
    pub sha256: String,
}

impl Contents {
    /// The listing whose SHA-256 is [`Contents::sha256`]: one line per file,
    /// `<sha256>  <path>\n` as `sha256sum` writes it, paths relative to the
    /// install folder with `/`, sorted by path (byte order). The same as
    /// `find . -type f | cut -c3- | LC_ALL=C sort | xargs sha256sum` there.
    pub fn listing(entries: &[(String, String)]) -> String {
        let mut sorted: Vec<&(String, String)> = entries.iter().collect();
        sorted.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        sorted.iter().map(|(path, sha)| format!("{sha}  {path}\n")).collect()
    }
}

impl PackageFile {
    /// The last part of the URL's path.
    pub fn file_name(&self) -> &str {
        let path = self.url.split(['?', '#']).next().unwrap_or("");
        path.rsplit('/').next().unwrap_or(path)
    }
    /// Size and SHA-256 known, and the contents of an archive.
    /// Size and SHA-256 known: it can be downloaded and checked. An
    /// archive's `contents` may still be missing: the installer then records
    /// what it unpacked to (see [`PackageFile::contents_pinned`]).
    pub fn is_pinned(&self) -> bool {
        self.size > 0 && is_sha256(&self.sha256)
    }
    /// Pinned, and for an archive its unpacked files too.
    pub fn contents_pinned(&self) -> bool {
        self.is_pinned() && (self.unpack.is_none() || self.contents.is_some())
    }
    /// Bytes an archive unpacks to: pinned, or else a generous guess (the
    /// pinned Piper voices unpack to 1.2 times their archive).
    pub fn unpacked_size(&self) -> Option<u64> {
        self.unpack?;
        Some(self.contents.as_ref().map_or(self.size + self.size / 4, |c| c.size))
    }
}

/// 64 lower-case hex digits.
pub fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Package {
    /// The languages it hears (none for TTS).
    pub fn hears(&self) -> &[Lang] {
        match self.role {
            EngineRole::Tts => &[],
            _ => &self.source_languages,
        }
    }
    /// The languages it translates into, or speaks (TTS).
    pub fn speaks(&self) -> &[Lang] {
        match self.role {
            EngineRole::Tts => &self.languages,
            _ => &self.target_languages,
        }
    }
    /// Whether it translates speech in `from` into `to` (`ast`, `s2s`).
    /// Untested pairs count only with `include_untested`.
    pub fn translates(&self, from: &Lang, to: &Lang, include_untested: bool) -> bool {
        let has = |v: &[Lang], l: &Lang| v.iter().any(|x| x.same_language(l));
        matches!(self.role, EngineRole::Ast | EngineRole::S2s)
            && !from.same_language(to)
            && has(self.hears(), from)
            && has(self.speaks(), to)
            && (include_untested || !self.is_untested_pair(from, to))
    }
    pub fn is_untested_pair(&self, from: &Lang, to: &Lang) -> bool {
        let untested = |l: &Lang| self.untested_languages.iter().any(|x| x.same_language(l));
        untested(from)
            || untested(to)
            || self.untested_pairs.iter().any(|(a, b)| a.same_language(from) && b.same_language(to))
    }
    /// Whether it speaks `lang` (TTS).
    pub fn speaks_lang(&self, lang: &Lang) -> bool {
        self.role == EngineRole::Tts && self.languages.iter().any(|l| l.same_language(lang))
    }
    /// Bytes to download (0 while not pinned).
    pub fn download_size(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }
    /// Bytes on disk once installed: unpacked archives, plain files.
    pub fn installed_size(&self) -> u64 {
        self.files.iter().map(|f| f.unpacked_size().unwrap_or(f.size)).sum()
    }
    pub fn is_pinned(&self) -> bool {
        !self.files.is_empty() && self.files.iter().all(PackageFile::is_pinned)
    }
    /// Bytes of disk the install needs at its peak: the downloads, plus
    /// what archives unpack to before they are deleted.
    pub fn space_to_install(&self) -> u64 {
        self.download_size() + self.files.iter().filter_map(PackageFile::unpacked_size).sum::<u64>()
    }
    /// Memory with `sessions` sessions on the engine.
    pub fn ram_for(&self, sessions: u32) -> u32 {
        self.ram_mb + self.ram_mb_per_extra_session * sessions.saturating_sub(1)
    }

    /// The engine section for this package installed in `dir`: the template
    /// with `{dir}` filled in, plus `package = "<id>"`.
    pub fn engine_config(&self, dir: &Path) -> EngineConfig {
        let dir = dir.to_string_lossy().into_owned();
        let mut params = self.engine.clone();
        for (_, v) in params.iter_mut() {
            fill_dir(v, &dir);
        }
        params.insert(PACKAGE_KEY.into(), toml::Value::String(self.id.clone()));
        EngineConfig { role: self.role, kind: self.kind.clone(), params }
    }
}

fn fill_dir(v: &mut toml::Value, dir: &str) {
    match v {
        // one kind of separator in the path
        toml::Value::String(s) if dir.contains('\\') => *s = s.replace("{dir}/", &format!("{dir}\\")).replace("{dir}", dir),
        toml::Value::String(s) => *s = s.replace("{dir}", dir),
        toml::Value::Array(a) => a.iter_mut().for_each(|v| fill_dir(v, dir)),
        toml::Value::Table(t) => t.iter_mut().for_each(|(_, v)| fill_dir(v, dir)),
        _ => {}
    }
}

/// The models folder chosen in the app (another drive), as the app passes it
/// to the `tolmachukd` it runs: packages go there, and the system's own folder
/// is still searched. `TOLMACHUK_MODELS` wins over it.
pub const CHOSEN_MODELS_ENV: &str = "TOLMACHUK_MODELS_CHOSEN";

/// Where packages are installed: `$TOLMACHUK_MODELS` (that folder alone, for
/// development), else the folder chosen in the app ([`CHOSEN_MODELS_ENV`]),
/// else the system's local
/// data folder: `~/Library/Application Support/tolmachuk/models` (macOS),
/// `%LOCALAPPDATA%\tolmachuk\models` (Windows), `~/.local/share/tolmachuk/models`
/// (Linux).
pub fn default_models_dir() -> PathBuf {
    let env = |k: &str| std::env::var_os(k).filter(|d| !d.is_empty()).map(PathBuf::from);
    env("TOLMACHUK_MODELS").or_else(|| env(CHOSEN_MODELS_ENV)).unwrap_or_else(system_models_dir)
}

/// Other models folders searched besides `dir`: the system's own, when the
/// app chose another folder. Not with `TOLMACHUK_MODELS`, which names the one
/// folder to use (a scratch folder stays apart from the real one).
pub fn other_models_dirs(dir: &Path) -> Vec<PathBuf> {
    if std::env::var_os("TOLMACHUK_MODELS").is_some_and(|d| !d.is_empty()) {
        return Vec::new();
    }
    let system = system_models_dir();
    if system.as_path() == dir {
        Vec::new()
    } else {
        vec![system]
    }
}

/// The system's own models folder ([`default_models_dir`] without
/// `$TOLMACHUK_MODELS`). When the models folder is another one (another
/// drive), packages here are still found.
pub fn system_models_dir() -> PathBuf {
    dirs::data_local_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tolmachuk")
        .join("models")
}

/// The folder `scripts/download-models.sh` fills on every system,
/// `~/.local/share/tolmachuk/models`. Packages found there count as installed.
/// The same as [`default_models_dir`] on Linux.
pub fn legacy_models_dir() -> Option<PathBuf> {
    dirs::home_dir().map(|h| h.join(".local").join("share").join("tolmachuk").join("models"))
}

/// The state of a package on this computer (`tolmachukd models list --json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPackage {
    pub id: String,
    pub state: InstallState,
    /// Its folder, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    /// The folder is in [`legacy_models_dir`], not the models folder.
    #[serde(default)]
    pub legacy: bool,
    /// Bytes of interrupted downloads kept for resuming.
    #[serde(default)]
    pub partial_bytes: u64,
    pub download_bytes: u64,
    pub installed_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallState {
    /// Installed by Tolmachuk, with the files the catalogue pins.
    Installed,
    /// Files of the right sizes, not checked (e.g. from the script); `verify`
    /// checks them and then marks the folder as installed.
    Unverified,
    /// Installed, but the catalogue now pins other files.
    Outdated,
    /// A folder with files missing or of the wrong size.
    Incomplete,
    Absent,
}

impl InstallState {
    /// Usable as it is (the daemon can load it).
    pub fn is_usable(self) -> bool {
        matches!(self, InstallState::Installed | InstallState::Unverified)
    }
}

/// What `tolmachukd models verify --json` prints, one per line.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verified {
    pub id: String,
    pub dir: PathBuf,
    /// Empty when every file matches the catalogue.
    pub problems: Vec<String>,
}

/// What `tolmachukd models list --json` prints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelList {
    /// Where packages are installed.
    pub models_dir: PathBuf,
    /// Also searched (the script's folder), when it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_dir: Option<PathBuf>,
    /// Other Tolmachuk models folders also searched: the system's own, when
    /// the models folder is another one. Packages there are used where
    /// they are; new ones go to `models_dir`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_dirs: Vec<PathBuf>,
    /// Free bytes on the models folder's volume.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_bytes: Option<u64>,
    pub packages: Vec<ListedPackage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListedPackage {
    pub package: Package,
    pub status: InstalledPackage,
}

/// What `tolmachukd models download|import --json` prints, one JSON object a
/// line, e.g. `{"event":"progress","package":"…","file":"…","done":1,"total":2,…}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ModelsEvent {
    /// The packages to fetch and the bytes still to download.
    Start { packages: Vec<String>, total: u64 },
    /// A package that is already installed.
    Skipped { package: String, reason: String },
    Progress { package: String, file: String, done: u64, total: u64, overall_done: u64, overall_total: u64 },
    /// Checking a downloaded file's SHA-256.
    Verifying { package: String, file: String },
    Unpacking { package: String, file: String },
    Installed { package: String, dir: PathBuf },
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        package: Option<String>,
        message: String,
    },
    /// Every package is installed.
    Done,
}

/// Which ways a conversation is translated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Directions {
    /// What I say and what they say.
    #[default]
    Both,
    /// Only what I say (into their language).
    MineOnly,
    /// Only what they say (into mine).
    TheirsOnly,
}

impl Directions {
    pub const ALL: [Directions; 3] = [Directions::Both, Directions::MineOnly, Directions::TheirsOnly];

    /// (direction, source, target) of each way, outgoing first.
    pub fn routes(self, mine: &Lang, theirs: &Lang) -> Vec<(Direction, Lang, Lang)> {
        let out = (Direction::Outgoing, mine.clone(), theirs.clone());
        let inc = (Direction::Incoming, theirs.clone(), mine.clone());
        match self {
            Directions::Both => vec![out, inc],
            Directions::MineOnly => vec![out],
            Directions::TheirsOnly => vec![inc],
        }
    }
}

/// One way of a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// What I say, into their language.
    Outgoing,
    /// What they say, into mine.
    Incoming,
}

/// What [`Catalogue::recommend`] may choose.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RecommendOptions {
    /// The best translation instead of the lightest (from the computer check,
    /// e.g. Gemma 4 E4B instead of E2B).
    pub prefer_quality: bool,
    /// Also packages and language pairs that are not tested yet.
    pub include_untested: bool,
}

impl RecommendOptions {
    /// What the simple app offers: untested languages and packages too
    /// (it marks them); among the packages that fit, tested ones still come
    /// first.
    pub const OFFERED: Self = Self { prefer_quality: false, include_untested: true };
}

/// The engines of one direction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChainPlan {
    pub direction: Direction,
    pub source: Lang,
    pub target: Lang,
    /// Package ids: `ast` and `tts`, or `s2s` alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ast: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub s2s: Option<String>,
}

impl ChainPlan {
    fn package_ids(&self) -> impl Iterator<Item = &String> {
        [&self.ast, &self.s2s, &self.tts].into_iter().flatten()
    }
    fn translator(&self) -> &str {
        self.ast.as_deref().or(self.s2s.as_deref()).unwrap_or("")
    }
}

/// The packages for a conversation, and what they cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelSet {
    pub chains: Vec<ChainPlan>,
    /// Every package once: translation models first, then voices.
    pub packages: Vec<String>,
    /// Bytes to download (counts only pinned files).
    pub download_bytes: u64,
    /// Bytes on disk once installed.
    pub installed_bytes: u64,
    /// Estimated resident memory of the daemon's engines.
    pub ram_mb: u32,
    /// Programs that must be installed.
    pub needs: Vec<String>,
    /// False if a package or a language pair in it is not tested.
    pub tested: bool,
}

/// Why a conversation cannot be translated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unsupported {
    pub source: Lang,
    pub target: Lang,
    pub missing: Missing,
    /// Whether untested packages were allowed.
    pub include_untested: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    /// The two languages are the same.
    SameLanguage,
    /// No model translates source -> target.
    Translation,
    /// A model translates, but no voice speaks the target language.
    Voice,
}

impl fmt::Display for Unsupported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let tested = if self.include_untested { "" } else { "tested " };
        let (src, tgt) = (self.source.english_name(), self.target.english_name());
        match self.missing {
            Missing::SameLanguage => write!(f, "{src} and {tgt} are the same language"),
            Missing::Translation => write!(f, "no {tested}translation {src} → {tgt}"),
            Missing::Voice => write!(f, "no {tested}voice for {tgt}"),
        }
    }
}

impl std::error::Error for Unsupported {}

impl Catalogue {
    /// The built-in catalogue, or the one `TOLMACHUK_CATALOG` names (see
    /// [`Catalogue::load_dev`]). Programs started from one with the variable
    /// set (the app starting `tolmachukd`) use the same one.
    pub fn builtin() -> &'static Catalogue {
        static CAT: OnceLock<Catalogue> = OnceLock::new();
        CAT.get_or_init(|| match std::env::var_os(DEV_CATALOGUE_VAR).filter(|v| !v.is_empty()) {
            Some(path) => Catalogue::load_dev(Path::new(&path))
                .unwrap_or_else(|e| panic!("{DEV_CATALOGUE_VAR}={}: {e:#}", Path::new(&path).display())),
            None => Catalogue::parse(CATALOGUE_TOML).expect("built-in model catalogue is valid"),
        })
    }

    pub fn parse(text: &str) -> crate::Result<Catalogue> {
        let cat: Catalogue = toml::from_str(text).context("parsing the model catalogue")?;
        cat.validate_urls(false)?;
        Ok(cat)
    }

    /// A catalogue for development (`config/dev-catalog/catalog.toml`): its
    /// URLs may be `file://`, and `{here}` in them is the file's folder.
    pub fn load_dev(path: &Path) -> crate::Result<Catalogue> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let dir = std::path::absolute(path)?.parent().map(Path::to_path_buf).unwrap_or_default();
        Catalogue::parse_dev(&text, &dir)
    }

    pub fn parse_dev(text: &str, here: &Path) -> crate::Result<Catalogue> {
        let here = here.to_string_lossy().replace('\\', "/");
        let here = if here.starts_with('/') { here } else { format!("/{here}") };
        let mut cat: Catalogue = toml::from_str(text).context("parsing the model catalogue")?;
        for f in cat.packages.iter_mut().flat_map(|p| p.files.iter_mut()) {
            f.url = f.url.replace("{here}", &here);
        }
        cat.validate_urls(true)?;
        Ok(cat)
    }

    /// Structural checks: unique ids, roles, languages, folders, hashes. That
    /// tested packages are pinned is checked by a test, so that `models pin`
    /// can read a catalogue that is not pinned yet.
    pub fn validate(&self) -> crate::Result<()> {
        self.validate_urls(false)
    }

    fn validate_urls(&self, file_urls: bool) -> crate::Result<()> {
        let mut ids = BTreeSet::new();
        let mut dirs = BTreeSet::new();
        for p in &self.packages {
            let id = &p.id;
            if id.is_empty() || !ids.insert(id.as_str()) {
                bail!("model catalogue: package id {id:?} is empty or used twice");
            }
            if !dirs.insert(p.install_dir.as_str()) {
                bail!("model catalogue: {id}: install_dir {:?} is used twice", p.install_dir);
            }
            let dir = &p.install_dir;
            if dir.is_empty() || dir.contains(['/', '\\', ':']) || dir == "." || dir == ".." {
                bail!("model catalogue: {id}: install_dir {dir:?} must be one folder name");
            }
            match p.role {
                EngineRole::Ast | EngineRole::S2s => {
                    if p.source_languages.is_empty() || p.target_languages.is_empty() {
                        bail!("model catalogue: {id}: needs source_languages and target_languages");
                    }
                    if !p.languages.is_empty() {
                        bail!("model catalogue: {id}: `languages` is for TTS; use source_ / target_languages");
                    }
                    let has = |v: &[Lang], l: &Lang| v.iter().any(|x| x.same_language(l));
                    if let Some(l) = p
                        .untested_languages
                        .iter()
                        .find(|l| !has(&p.source_languages, l) && !has(&p.target_languages, l))
                    {
                        bail!("model catalogue: {id}: untested language {l} is neither a source nor a target language");
                    }
                }
                EngineRole::Tts => {
                    if p.languages.is_empty() {
                        bail!("model catalogue: {id}: needs languages");
                    }
                    if !(p.source_languages.is_empty()
                        && p.target_languages.is_empty()
                        && p.untested_pairs.is_empty()
                        && p.untested_languages.is_empty())
                    {
                        bail!("model catalogue: {id}: a TTS has `languages` only");
                    }
                }
                EngineRole::Asr | EngineRole::Mt => {
                    bail!("model catalogue: {id}: role {} is not offered (ast, tts or s2s)", p.role.as_str())
                }
            }
            if p.files.is_empty() {
                bail!("model catalogue: {id}: no files");
            }
            if p.files.len() > 1 && p.files.iter().any(|f| f.unpack.is_some()) {
                bail!("model catalogue: {id}: an archive must be the package's only file");
            }
            let mut names = BTreeSet::new();
            for f in &p.files {
                if !(f.url.starts_with("https://") || (file_urls && f.url.starts_with("file://"))) {
                    bail!("model catalogue: {id}: {:?} is not an https URL", f.url);
                }
                let name = f.file_name();
                if name.is_empty() || !names.insert(name) {
                    bail!("model catalogue: {id}: file name {name:?} is empty or used twice");
                }
                if !(f.sha256.is_empty() || is_sha256(&f.sha256)) {
                    bail!("model catalogue: {id}: {name}: sha256 must be 64 lower-case hex digits");
                }
                if let Some(c) = &f.contents {
                    if f.unpack.is_none() || !is_sha256(&c.sha256) {
                        bail!("model catalogue: {id}: {name}: contents only for archives, with a sha256");
                    }
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Package> {
        self.packages.iter().find(|p| p.id == id)
    }

    /// Packages of `role` that handle `lang`: the speech they hear (`ast`,
    /// `s2s`) or the language they speak (TTS).
    pub fn packages_for<'a>(&'a self, role: EngineRole, lang: &'a Lang) -> impl Iterator<Item = &'a Package> + 'a {
        self.packages.iter().filter(move |p| {
            p.role == role
                && match role {
                    EngineRole::Tts => p.speaks_lang(lang),
                    _ => p.hears().iter().any(|l| l.same_language(lang)),
                }
        })
    }

    /// Every language some package hears or speaks, sorted by code.
    pub fn languages(&self) -> Vec<Lang> {
        let set: BTreeSet<String> =
            self.packages.iter().flat_map(|p| p.hears().iter().chain(p.speaks())).map(Lang::base).collect();
        set.into_iter().map(Lang::new).collect()
    }

    /// Languages the simple app can offer as "I speak": those with at least
    /// one partner for some choice of directions.
    pub fn my_languages(&self, opts: &RecommendOptions) -> Vec<Lang> {
        let all = self.languages();
        all.iter()
            .filter(|mine| Directions::ALL.iter().any(|d| !self.partners(mine, *d, opts).is_empty()))
            .cloned()
            .collect()
    }

    /// Languages that can be "They speak" next to `mine` with `directions`.
    pub fn partners(&self, mine: &Lang, directions: Directions, opts: &RecommendOptions) -> Vec<Lang> {
        self.languages()
            .into_iter()
            .filter(|theirs| !theirs.same_language(mine) && self.works(mine, theirs, directions, opts))
            .collect()
    }

    /// The choices of directions that work for this pair.
    pub fn directions_for(&self, mine: &Lang, theirs: &Lang, opts: &RecommendOptions) -> Vec<Directions> {
        Directions::ALL.into_iter().filter(|d| self.works(mine, theirs, *d, opts)).collect()
    }

    /// Whether [`Catalogue::recommend`] would find packages, without
    /// weighing them: the language lists ask this of every pair.
    pub fn works(&self, mine: &Lang, theirs: &Lang, directions: Directions, opts: &RecommendOptions) -> bool {
        directions.routes(mine, theirs).iter().all(|(_, source, target)| self.route_works(source, target, opts))
    }

    /// A translator for `source` → `target`, and a voice for `target`
    /// unless the translator speaks itself; as `recommend` chooses them.
    fn route_works(&self, source: &Lang, target: &Lang, opts: &RecommendOptions) -> bool {
        if source.same_language(target) {
            return false;
        }
        let allowed = |p: &&Package| p.tested || opts.include_untested;
        let mut translators =
            self.packages.iter().filter(allowed).filter(|p| p.translates(source, target, opts.include_untested));
        let voice = || self.packages.iter().filter(allowed).any(|p| p.speaks_lang(target));
        translators.any(|t| t.role == EngineRole::S2s || voice())
    }

    /// The packages for translating between `mine` and `theirs` (see the
    /// module docs). Among the sets that work it prefers, in order: the
    /// fewest translation models (one serving both directions), the smallest
    /// download, the least memory. With `prefer_quality` the best
    /// translation comes first.
    /// The packages that can take one place of a direction: a translator
    /// (`ast` or `s2s`) for `source` → `target`, or a voice (`tts`) for
    /// `target`. Tested ones first, then by quality (best first), then the
    /// lighter. Untested ones are included: a person may choose them.
    pub fn alternatives(&self, role: EngineRole, source: &Lang, target: &Lang) -> Vec<&Package> {
        let mut v: Vec<&Package> = self
            .packages
            .iter()
            .filter(|p| match role {
                EngineRole::Tts => p.speaks_lang(target),
                _ => p.translates(source, target, true),
            })
            .collect();
        v.sort_by_key(|p| (!p.tested, u32::MAX - p.quality, p.ram_mb, p.id.clone()));
        v
    }

    pub fn recommend(
        &self,
        mine: &Lang,
        theirs: &Lang,
        directions: Directions,
        opts: &RecommendOptions,
    ) -> Result<ModelSet, Unsupported> {
        let allowed = |p: &&Package| p.tested || opts.include_untested;
        let mut per_route: Vec<Vec<ChainPlan>> = Vec::new();
        for (direction, source, target) in directions.routes(mine, theirs) {
            let unsupported =
                |missing| Unsupported { source: source.clone(), target: target.clone(), missing, include_untested: opts.include_untested };
            if source.same_language(&target) {
                return Err(unsupported(Missing::SameLanguage));
            }
            let translators: Vec<&Package> = self
                .packages
                .iter()
                .filter(allowed)
                .filter(|p| p.translates(&source, &target, opts.include_untested))
                .collect();
            let voices: Vec<&Package> =
                self.packages.iter().filter(allowed).filter(|p| p.speaks_lang(&target)).collect();
            let plan = |ast: Option<&str>, tts: Option<&str>, s2s: Option<&str>| ChainPlan {
                direction,
                source: source.clone(),
                target: target.clone(),
                ast: ast.map(String::from),
                tts: tts.map(String::from),
                s2s: s2s.map(String::from),
            };
            let mut options = Vec::new();
            for t in &translators {
                match t.role {
                    EngineRole::S2s => options.push(plan(None, None, Some(&t.id))),
                    _ => options.extend(voices.iter().map(|v| plan(Some(&t.id), Some(&v.id), None))),
                }
            }
            if options.is_empty() {
                return Err(unsupported(if translators.is_empty() { Missing::Translation } else { Missing::Voice }));
            }
            per_route.push(options);
        }

        // every combination of one option per direction (at most two directions)
        let mut combos: Vec<Vec<ChainPlan>> = vec![Vec::new()];
        for options in &per_route {
            combos = combos
                .iter()
                .flat_map(|c| {
                    options.iter().map(move |o| {
                        let mut c = c.clone();
                        c.push(o.clone());
                        c
                    })
                })
                .collect();
        }
        let sets: Vec<ModelSet> = combos.into_iter().map(|chains| self.model_set(chains)).collect();
        let key = |s: &ModelSet| {
            let translators: BTreeSet<&str> = s.chains.iter().map(ChainPlan::translator).collect();
            let quality =
                translators.iter().filter_map(|id| self.get(id)).map(|p| p.quality).min().unwrap_or(0);
            let quality_first = if opts.prefer_quality { u32::MAX - quality } else { 0 };
            // tested sets first, unless the better translation was asked for
            (quality_first, !s.tested, translators.len(), s.download_bytes, s.ram_mb, s.packages.clone())
        };
        Ok(sets.into_iter().min_by_key(key).expect("at least one combination"))
    }

    /// The packages of `chains` and what they cost.
    pub fn model_set(&self, chains: Vec<ChainPlan>) -> ModelSet {
        let mut ids: Vec<String> = Vec::new();
        for c in &chains {
            if let Some(t) = c.ast.as_ref().or(c.s2s.as_ref()) {
                if !ids.contains(t) {
                    ids.push(t.clone());
                }
            }
        }
        for c in &chains {
            if let Some(t) = &c.tts {
                if !ids.contains(t) {
                    ids.push(t.clone());
                }
            }
        }
        let packages: Vec<&Package> = ids.iter().filter_map(|id| self.get(id)).collect();
        let sessions = |id: &str| chains.iter().filter(|c| c.package_ids().any(|p| p == id)).count() as u32;
        let mut needs: Vec<String> = packages.iter().flat_map(|p| p.needs.iter().cloned()).collect();
        needs.sort();
        needs.dedup();
        let untested_pair = chains.iter().any(|c| {
            self.get(c.translator()).is_some_and(|p| p.is_untested_pair(&c.source, &c.target))
        });
        ModelSet {
            download_bytes: packages.iter().map(|p| p.download_size()).sum(),
            installed_bytes: packages.iter().map(|p| p.installed_size()).sum(),
            ram_mb: packages.iter().map(|p| p.ram_for(sessions(&p.id))).sum(),
            needs,
            tested: !untested_pair && packages.iter().all(|p| p.tested),
            packages: ids,
            chains,
        }
    }
}

#[cfg(test)]
mod dev_tests {
    use super::*;

    /// The dev catalogue loads, and its files are where its URLs say.
    #[test]
    fn dev_catalogue() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config/dev-catalog/catalog.toml");
        let cat = Catalogue::load_dev(&path).unwrap();
        for f in cat.packages.iter().flat_map(|p| &p.files) {
            let local = f.url.strip_prefix("file://").unwrap();
            let local = if cfg!(windows) { local.trim_start_matches('/') } else { local };
            assert_eq!(std::fs::metadata(local).unwrap().len(), f.size, "{}", f.url);
        }
        let set = cat.recommend(&Lang::new("ru"), &Lang::new("en"), Directions::Both, &RecommendOptions::default()).unwrap();
        assert!(set.packages.contains(&"ast-stub".to_string()));
        // file:// only there
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(Catalogue::parse(&text).is_err());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::{engine_languages, LangSet};

    const SHA: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    /// A catalogue shaped like the real one, all pinned and tested, plus an
    /// untested larger model, a Japanese s2s model and a German voice.
    fn fixture() -> Catalogue {
        let file = |name: &str, size: u64| format!("[[package.files]]\nurl='https://x/{name}'\nsize={size}\nsha256='{SHA}'\n");
        let ast = |id: &str, q: u32, size: u64, tested: bool, ram: u32| {
            format!(
                "[[package]]\nid='{id}'\nname='{id}'\nrole='ast'\nkind='llama_ast'\n\
                 source_languages=['en','fr','ru','uk']\ntarget_languages=['en','ru','uk']\n\
                 untested_pairs=[['ru','uk'],['uk','ru']]\nquality={q}\ntested={tested}\nram_mb={ram}\n\
                 ram_mb_per_extra_session=600\ninstall_dir='{id}'\n{}",
                file(&format!("{id}.gguf"), size)
            )
        };
        let tts = |id: &str, lang: &str, size: u64, ram: u32, needs: &str| {
            format!(
                "[[package]]\nid='{id}'\nname='{id}'\nrole='tts'\nkind='sherpa_tts'\nlanguages=['{lang}']\n\
                 tested=true\nram_mb={ram}\nneeds=[{needs}]\ninstall_dir='{id}'\n{}",
                file(&format!("{id}.onnx"), size)
            )
        };
        let text = [
            ast("e2b", 1, 4_000, true, 3600),
            ast("e4b", 2, 6_000, true, 5300),
            ast("big-untested", 3, 9_000, false, 9000),
            tts("kokoro", "en", 300, 900, ""),
            tts("piper-ru", "ru", 60, 370, "'espeak-ng'"),
            tts("piper-uk", "uk", 70, 370, "'espeak-ng'"),
            tts("piper-de", "de", 70, 370, "'espeak-ng'"),
            "[[package]]\nid='ja-s2s'\nname='ja'\nrole='s2s'\nkind='x'\nsource_languages=['ja']\n\
             target_languages=['en']\ntested=true\nram_mb=2000\ninstall_dir='ja-s2s'\n"
                .to_string()
                + &file("ja.bin", 1_000),
        ]
        .join("\n");
        Catalogue::parse(&text).unwrap()
    }
    fn l(s: &str) -> Lang {
        Lang::new(s)
    }
    fn codes(v: &[Lang]) -> Vec<&str> {
        v.iter().map(|l| l.as_str()).collect()
    }
    const DEFAULT: RecommendOptions = RecommendOptions { prefer_quality: false, include_untested: false };

    #[test]
    fn builtin_catalogue_parses_and_tested_packages_are_complete() {
        let cat = Catalogue::builtin();
        assert!(cat.get("ast-gemma-4-e2b").is_some());
        for p in &cat.packages {
            assert!(p.is_pinned(), "{}: not pinned", p.id);
            assert!(!p.license.is_empty() && !p.license_url.is_empty(), "{}: no license", p.id);
        }
        for p in cat.packages.iter().filter(|p| p.tested) {
            assert!(p.files.iter().all(PackageFile::contents_pinned), "{}: unpacked files not pinned", p.id);
            assert!(!p.license.is_empty() && !p.license_url.is_empty(), "{}: no license", p.id);
            assert!(p.source_url.starts_with("https://"), "{}: no source", p.id);
            assert!(p.ram_mb > 0, "{}: no memory estimate", p.id);
        }
        // the default set exists
        let set = cat.recommend(&l("ru"), &l("en"), Directions::Both, &DEFAULT).unwrap();
        assert_eq!(set.packages, ["ast-gemma-4-e2b", "tts-kokoro", "tts-piper-ru"]);
        // measured: 5.50 GB peak working set for this set (ast-plan.md, A5)
        assert!((5200..=5800).contains(&set.ram_mb), "{} MB", set.ram_mb);
        assert_eq!(set.needs, ["espeak-ng"]);
    }

    /// The engine section built from each package's template: with
    /// `package = id` it has exactly the package's languages; without it,
    /// `catalog.rs`'s table of model names (the fallback for hand-written
    /// configs) must allow all of them.
    #[test]
    fn engine_templates_agree_with_catalog_rs() {
        let dir = Path::new("/models/x");
        for p in &Catalogue::builtin().packages {
            let only = |s: &LangSet| match s {
                LangSet::Only(v) => v.clone(),
                other => panic!("{}: {other:?}", p.id),
            };
            let mut e = p.engine_config(&dir.join(&p.install_dir));
            let with = engine_languages(&e);
            let (hears, speaks) = match p.role {
                EngineRole::Tts => (None, only(&with.speaks)),
                _ => (Some(only(&with.hears)), only(&with.speaks)),
            };
            assert_eq!(speaks, p.speaks(), "{}", p.id);
            if let Some(h) = hears {
                assert_eq!(h, p.hears(), "{}", p.id);
            }
            e.params.remove(PACKAGE_KEY);
            let by_name = engine_languages(&e);
            for lang in p.speaks() {
                assert!(matches!(by_name.speaks, LangSet::Only(_)) && by_name.speaks.allows(lang), "{}: {lang}", p.id);
            }
            for lang in p.hears() {
                assert!(matches!(by_name.hears, LangSet::Only(_)) && by_name.hears.allows(lang), "{}: {lang}", p.id);
            }
        }
    }

    #[test]
    fn works_agrees_with_recommend() {
        let cat = Catalogue::builtin();
        let langs: Vec<Lang> = ["en", "ru", "uk", "fr", "de", "zh", "ar", "ja"].map(l).to_vec();
        for opts in [DEFAULT, RecommendOptions::OFFERED] {
            for mine in &langs {
                for theirs in &langs {
                    for d in Directions::ALL {
                        assert_eq!(
                            cat.works(mine, theirs, d, &opts),
                            cat.recommend(mine, theirs, d, &opts).is_ok(),
                            "{mine} {theirs} {d:?} {opts:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn untested_languages_are_offered_only_on_request() {
        let cat = Catalogue::builtin();
        let (de, en, ru) = (l("de"), l("en"), l("ru"));
        // German has a voice and Gemma claims it, untested
        assert!(cat.recommend(&de, &en, Directions::Both, &DEFAULT).is_err());
        let set = cat.recommend(&de, &en, Directions::Both, &RecommendOptions::OFFERED).unwrap();
        assert!(!set.tested);
        assert!(set.packages.contains(&"ast-gemma-4-e2b".to_string()));
        assert!(set.packages.contains(&"tts-piper-de".to_string()));
        assert!(cat.my_languages(&RecommendOptions::OFFERED).contains(&de));
        // a tested pair stays tested, with the tested packages
        let offered = cat.recommend(&ru, &en, Directions::Both, &RecommendOptions::OFFERED).unwrap();
        assert_eq!(offered, cat.recommend(&ru, &en, Directions::Both, &DEFAULT).unwrap());
        assert!(offered.tested);
        // French is heard (tested), not yet spoken into
        let gemma = cat.get("ast-gemma-4-e2b").unwrap();
        assert!(!gemma.is_untested_pair(&l("fr"), &en));
        assert!(gemma.is_untested_pair(&en, &l("fr")));
        // every voice is pinned, untested ones without their unpacked files
        for p in cat.packages.iter().filter(|p| p.role == EngineRole::Tts && !p.tested) {
            assert!(p.is_pinned(), "{}", p.id);
        }
    }

    #[test]
    fn engine_config_fills_in_the_folder() {
        let p = Catalogue::builtin().get("tts-kokoro").unwrap();
        let e = p.engine_config(Path::new("/m/kokoro-multi-lang-v1_0"));
        assert_eq!(e.role, EngineRole::Tts);
        assert_eq!(e.kind, "sherpa_tts");
        assert_eq!(e.params["model_dir"].as_str(), Some("/m/kokoro-multi-lang-v1_0"));
        assert_eq!(e.params["package"].as_str(), Some("tts-kokoro"));
        assert_eq!(e.params["speaker"].as_integer(), Some(3));
        let g = Catalogue::builtin().get("ast-gemma-4-e2b").unwrap().engine_config(Path::new("/m/g"));
        assert_eq!(g.params["model"].as_str(), Some("/m/g/gemma-4-E2B_q4_0-it.gguf"));
    }

    #[test]
    fn docs_models_md_lists_every_package() {
        let doc = include_str!("../../../docs/models.md");
        for p in &Catalogue::builtin().packages {
            assert!(doc.contains(&format!("`{}`", p.id)), "docs/models.md has no row for {}", p.id);
        }
    }

    #[test]
    fn both_ways_take_one_ast_model_and_two_voices() {
        let cat = fixture();
        let set = cat.recommend(&l("ru"), &l("en"), Directions::Both, &DEFAULT).unwrap();
        assert_eq!(set.packages, ["e2b", "kokoro", "piper-ru"]);
        assert_eq!(set.chains.len(), 2);
        assert_eq!(set.chains[0].direction, Direction::Outgoing);
        assert_eq!((set.chains[0].ast.as_deref(), set.chains[0].tts.as_deref()), (Some("e2b"), Some("kokoro")));
        assert_eq!((set.chains[1].source.as_str(), set.chains[1].tts.as_deref()), ("en", Some("piper-ru")));
        assert_eq!(set.download_bytes, 4_360);
        assert_eq!(set.ram_mb, 3600 + 600 + 900 + 370);
        assert_eq!(set.needs, ["espeak-ng"]);
        assert!(set.tested);
    }

    #[test]
    fn one_direction_drops_the_other_voice() {
        let cat = fixture();
        let mine = cat.recommend(&l("ru"), &l("en"), Directions::MineOnly, &DEFAULT).unwrap();
        assert_eq!(mine.packages, ["e2b", "kokoro"]);
        assert_eq!(mine.ram_mb, 3600 + 900);
        assert!(mine.needs.is_empty());
        let theirs = cat.recommend(&l("ru"), &l("en"), Directions::TheirsOnly, &DEFAULT).unwrap();
        assert_eq!(theirs.packages, ["e2b", "piper-ru"]);
        assert_eq!(theirs.chains[0].direction, Direction::Incoming);
    }

    #[test]
    fn alternatives_for_one_place() {
        let cat = fixture();
        let ids = |v: Vec<&Package>| v.into_iter().map(|p| p.id.clone()).collect::<Vec<_>>();
        // tested first, the better before the lighter; untested last
        let t = ids(cat.alternatives(EngineRole::Ast, &l("en"), &l("uk")));
        assert_eq!(&t[..2], ["e4b", "e2b"]);
        assert_eq!(t.last().unwrap(), "big-untested");
        assert_eq!(ids(cat.alternatives(EngineRole::Tts, &l("en"), &l("ru"))), ["piper-ru"]);
        assert!(cat.alternatives(EngineRole::Tts, &l("en"), &l("xx")).is_empty());
    }

    #[test]
    fn quality_picks_the_larger_tested_model() {
        let cat = fixture();
        let opts = RecommendOptions { prefer_quality: true, ..DEFAULT };
        let set = cat.recommend(&l("en"), &l("uk"), Directions::Both, &opts).unwrap();
        assert_eq!(set.packages, ["e4b", "piper-uk", "kokoro"]);
        let all = RecommendOptions { prefer_quality: true, include_untested: true };
        let set = cat.recommend(&l("en"), &l("uk"), Directions::Both, &all).unwrap();
        assert_eq!(set.packages[0], "big-untested");
        assert!(!set.tested);
    }

    #[test]
    fn unsupported_pairs_say_what_is_missing() {
        let cat = fixture();
        let e = cat.recommend(&l("ru"), &l("ja"), Directions::Both, &DEFAULT).unwrap_err();
        assert_eq!(e.missing, Missing::Translation);
        assert_eq!(e.to_string(), "no tested translation Russian → Japanese");
        // Gemma hears French but translates only into en, ru, uk
        let e = cat.recommend(&l("en"), &l("fr"), Directions::Both, &DEFAULT).unwrap_err();
        assert_eq!(e.to_string(), "no tested translation English → French");
        assert!(cat.recommend(&l("en"), &l("fr"), Directions::TheirsOnly, &DEFAULT).is_ok());
        // a model translates into German? no; a voice alone is not enough
        let e = cat.recommend(&l("en"), &l("de"), Directions::MineOnly, &DEFAULT).unwrap_err();
        assert_eq!(e.missing, Missing::Translation);
        let e = cat.recommend(&l("ru"), &l("ru-RU"), Directions::Both, &DEFAULT).unwrap_err();
        assert_eq!(e.missing, Missing::SameLanguage);
        // ru <-> uk is an untested pair of Gemma's
        let e = cat.recommend(&l("ru"), &l("uk"), Directions::Both, &DEFAULT).unwrap_err();
        assert_eq!(e.to_string(), "no tested translation Russian → Ukrainian");
        let all = RecommendOptions { include_untested: true, ..DEFAULT };
        let set = cat.recommend(&l("ru"), &l("uk"), Directions::Both, &all).unwrap();
        assert_eq!(set.packages, ["e2b", "piper-uk", "piper-ru"]);
        assert!(!set.tested, "an untested pair makes the set untested");
    }

    #[test]
    fn a_missing_voice_is_named() {
        let mut cat = fixture();
        cat.packages.retain(|p| p.id != "piper-uk");
        let e = cat.recommend(&l("en"), &l("uk"), Directions::Both, &DEFAULT).unwrap_err();
        assert_eq!((e.missing, e.to_string().as_str()), (Missing::Voice, "no tested voice for Ukrainian"));
    }

    #[test]
    fn s2s_serves_one_direction_alone() {
        let cat = fixture();
        let set = cat.recommend(&l("ja"), &l("en"), Directions::MineOnly, &DEFAULT).unwrap();
        assert_eq!(set.packages, ["ja-s2s"]);
        assert_eq!(set.chains[0].s2s.as_deref(), Some("ja-s2s"));
        assert!(cat.recommend(&l("ja"), &l("en"), Directions::Both, &DEFAULT).is_err());
    }

    #[test]
    fn partner_lists() {
        let cat = fixture();
        assert_eq!(codes(&cat.partners(&l("ru"), Directions::Both, &DEFAULT)), ["en"]);
        assert_eq!(codes(&cat.partners(&l("en"), Directions::Both, &DEFAULT)), ["ru", "uk"]);
        // only what they say: French speakers can be heard
        assert_eq!(codes(&cat.partners(&l("en"), Directions::TheirsOnly, &DEFAULT)), ["fr", "ja", "ru", "uk"]);
        assert_eq!(codes(&cat.partners(&l("en"), Directions::MineOnly, &DEFAULT)), ["ru", "uk"]);
        // de has a voice but no translation into it; fr and ja are offered as mine
        // because "only what I say" works for them
        assert_eq!(codes(&cat.my_languages(&DEFAULT)), ["en", "fr", "ja", "ru", "uk"]);
        assert_eq!(
            cat.directions_for(&l("en"), &l("fr"), &DEFAULT),
            [Directions::TheirsOnly]
        );
        let all = RecommendOptions { include_untested: true, ..DEFAULT };
        assert_eq!(codes(&cat.partners(&l("ru"), Directions::Both, &all)), ["en", "uk"]);
    }

    #[test]
    fn validation_rejects_bad_catalogues() {
        let ok = "[[package]]\nid='a'\nname='a'\nrole='tts'\nkind='k'\nlanguages=['en']\ninstall_dir='a'\n\
                  [[package.files]]\nurl='https://x/a.onnx'\n";
        Catalogue::parse(ok).unwrap();
        let bad = [
            (ok.replace("role='tts'", "role='asr'"), "not offered"),
            (ok.replace("install_dir='a'", "install_dir='../a'"), "one folder name"),
            (ok.replace("https://", "http://"), "https URL"),
            (ok.replace("languages=['en']\n", ""), "needs languages"),
            (format!("{ok}sha256='ABC'\n"), "64 lower-case"),
            (format!("{ok}\n{ok}"), "used twice"),
        ];
        for (text, msg) in bad {
            let e = format!("{:#}", Catalogue::parse(&text).unwrap_err());
            assert!(e.contains(msg), "{e}");
        }
    }

    #[test]
    fn contents_listing_is_sha256sum_format_sorted_by_bytes() {
        let entries = vec![
            ("b/x".to_string(), "22".to_string()),
            ("B".to_string(), "11".to_string()),
            ("a.txt".to_string(), "33".to_string()),
        ];
        assert_eq!(Contents::listing(&entries), "11  B\n33  a.txt\n22  b/x\n");
    }

    #[test]
    fn events_are_json_lines() {
        let e = ModelsEvent::Progress {
            package: "p".into(),
            file: "f".into(),
            done: 1,
            total: 2,
            overall_done: 3,
            overall_total: 4,
        };
        let line = serde_json::to_string(&e).unwrap();
        assert_eq!(
            line,
            r#"{"event":"progress","package":"p","file":"f","done":1,"total":2,"overall_done":3,"overall_total":4}"#
        );
        assert_eq!(serde_json::from_str::<ModelsEvent>(&line).unwrap(), e);
        let err: ModelsEvent = serde_json::from_str(r#"{"event":"error","message":"m"}"#).unwrap();
        assert_eq!(err, ModelsEvent::Error { package: None, message: "m".into() });
    }

    #[test]
    fn file_names_come_from_the_url() {
        let f = PackageFile {
            url: "https://h/r/resolve/abc/m.gguf?download=1".into(),
            size: 0,
            sha256: String::new(),
            unpack: None,
            contents: None,
        };
        assert_eq!(f.file_name(), "m.gguf");
    }
}
