//! `tolmachukd models …`: the model catalogue, the recommender, installing
//! packages, and pinning.
//!
//! Packages go to `tolmachuk_core::models::default_models_dir()`
//! (`TOLMACHUK_MODELS` overrides it); the script's folder is searched too.
//! Mirrors: `TOLMACHUK_HF_BASE`, `TOLMACHUK_SHERPA_BASE`. Proxy: `HTTPS_PROXY`.

use anyhow::Context;
use clap::{Subcommand, ValueEnum};
use std::io::Write;
use std::ops::ControlFlow;
use std::path::PathBuf;
use tolmachuk_core::config::EngineRole;
use tolmachuk_core::lang::Lang;
use tolmachuk_core::models::{
    Catalogue, Direction, Directions, InstallState, ListedPackage, ModelList, ModelsEvent, Package, RecommendOptions,
};
use tolmachuk_models::Installer;

#[derive(Subcommand)]
pub enum ModelsCmd {
    /// The model catalogue: packages, languages, sizes, licenses, and what
    /// is installed.
    List {
        /// Print `tolmachuk_core::models::ModelList` as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Download and install packages (resumes an interrupted download).
    Download {
        /// Package ids (see `models list`).
        ids: Vec<String>,
        /// Instead of ids: the recommended set for my language...
        #[arg(long, requires = "theirs", conflicts_with = "ids")]
        mine: Option<String>,
        /// ...and theirs.
        #[arg(long, requires = "mine")]
        theirs: Option<String>,
        /// With --mine/--theirs: one way only.
        #[arg(long, value_enum)]
        only: Option<Only>,
        /// Download and install again even if installed (to repair what
        /// `verify` found damaged).
        #[arg(long)]
        reinstall: bool,
        /// Print progress as JSON lines (`tolmachuk_core::models::ModelsEvent`).
        #[arg(long)]
        json: bool,
    },
    /// Check installed packages' files against the catalogue (hashes every
    /// file); a folder that matches is marked as installed.
    Verify {
        ids: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// Delete installed packages and their partial downloads.
    Remove {
        ids: Vec<String>,
        /// Also a folder whose files are not the package's.
        #[arg(long)]
        force: bool,
        /// Also in the script's folder (~/.local/share/tolmachuk/models), which
        /// configs written by hand use.
        #[arg(long)]
        legacy: bool,
    },
    /// Install from files copied by hand: a downloaded file, or a folder of
    /// them (or of unpacked package folders).
    Import {
        path: PathBuf,
        /// Only these packages.
        ids: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// The languages that can be offered, and the partners of one of them.
    Languages {
        /// Also list the partners of this language for each choice of directions.
        #[arg(long)]
        mine: Option<String>,
        /// Count packages and language pairs that are not tested yet.
        #[arg(long)]
        untested: bool,
        #[arg(long)]
        json: bool,
    },
    /// The packages for a conversation between two languages.
    Recommend {
        /// The language I speak.
        #[arg(long)]
        mine: String,
        /// The language they speak.
        #[arg(long)]
        theirs: String,
        /// Translate one way only (default: both ways).
        #[arg(long, value_enum)]
        only: Option<Only>,
        /// The best translation instead of the lightest (e.g. Gemma 4 E4B).
        #[arg(long)]
        quality: bool,
        /// Also packages and language pairs that are not tested yet.
        #[arg(long)]
        untested: bool,
        /// Print `tolmachuk_core::models::ModelSet` as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Fill in sizes, SHA-256 and archive contents in a catalogue file
    /// (for maintainers; rebuild afterwards to compile it in).
    Pin {
        /// Packages to pin (default: all).
        ids: Vec<String>,
        #[arg(long, default_value = "config/model-catalog.toml")]
        catalog: PathBuf,
        /// A models folder to take files from instead of downloading them
        /// (repeatable), e.g. the one scripts/download-models.sh fills.
        #[arg(long)]
        local: Vec<PathBuf>,
        /// Pin pinned files again, and accept a changed SHA-256.
        #[arg(long)]
        force: bool,
        /// Download Hugging Face files instead of reading their size and
        /// SHA-256 from the server.
        #[arg(long)]
        download: bool,
    },
}

#[derive(Clone, Copy, ValueEnum)]
pub enum Only {
    /// Only what I say.
    Mine,
    /// Only what they say.
    Theirs,
}

pub fn run(cmd: ModelsCmd) -> anyhow::Result<()> {
    let cat = || Catalogue::builtin();
    match cmd {
        ModelsCmd::List { json } => {
            let inst = Installer::for_this_computer();
            let list = ModelList {
                models_dir: inst.dir.clone(),
                legacy_dir: inst.legacy.clone(),
                other_dirs: inst.also.clone(),
                free_bytes: tolmachuk_models::sys::free_space(&inst.dir).ok(),
                packages: cat()
                    .packages
                    .iter()
                    .map(|p| ListedPackage { package: p.clone(), status: inst.status(p) })
                    .collect(),
            };
            if json {
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            for ListedPackage { package: p, status: s } in &list.packages {
                let state = match s.state {
                    InstallState::Installed => "installed",
                    InstallState::Unverified => "not verified",
                    InstallState::Outdated => "outdated",
                    InstallState::Incomplete => "incomplete",
                    InstallState::Absent if s.partial_bytes > 0 => "partly downloaded",
                    InstallState::Absent => "-",
                };
                println!(
                    "{:18} {:4} {:22} {:>8}  {:17} {}{}",
                    p.id,
                    p.role.as_str(),
                    languages(p),
                    size(p.download_size()),
                    state,
                    p.license,
                    if p.tested { "" } else { "  (not tested)" }
                );
                if let Some(d) = &s.dir {
                    println!("{:18} in {}{}", "", d.display(), if s.legacy { " (the script's folder)" } else { "" });
                }
            }
            println!("models folder: {}", list.models_dir.display());
            for d in &list.other_dirs {
                println!("also searched: {}", d.display());
            }
            if let Some(l) = &list.legacy_dir {
                println!("also searched: {}", l.display());
            }
            if let Some(f) = list.free_bytes {
                println!("free space: {}", size(f));
            }
        }
        ModelsCmd::Download { ids, mine, theirs, only, reinstall, json } => {
            let ids = match (mine, theirs) {
                (Some(m), Some(t)) => {
                    let set = cat().recommend(
                        &Lang::from(m.as_str()),
                        &Lang::from(t.as_str()),
                        directions(only),
                        &RecommendOptions::default(),
                    )?;
                    set.packages
                }
                _ => ids,
            };
            if ids.is_empty() {
                anyhow::bail!("name packages (see `tolmachukd models list`), or --mine and --theirs");
            }
            let inst = Installer::for_this_computer();
            let mut printer = Printer::new(json);
            let r = inst.download(cat(), &ids, reinstall, &mut |e| printer.event(e));
            printer.finish(r)?;
        }
        ModelsCmd::Verify { ids, json } => {
            let inst = Installer::for_this_computer();
            let mut all_ok = true;
            for id in &ids {
                let p = cat().get(id).with_context(|| format!("no package {id:?} in the catalogue"))?;
                let v = inst.verify(p)?;
                all_ok &= v.problems.is_empty();
                if json {
                    println!("{}", serde_json::to_string(&v)?);
                } else if v.problems.is_empty() {
                    println!("{id}: OK, {}", v.dir.display());
                } else {
                    println!("{id}: {} differs from the catalogue:", v.dir.display());
                    for pr in &v.problems {
                        println!("  {pr}");
                    }
                }
            }
            if !all_ok {
                anyhow::bail!("some packages differ from the catalogue: repair them with `tolmachukd models download --reinstall ID…`");
            }
        }
        ModelsCmd::Remove { ids, force, legacy } => {
            let inst = Installer::for_this_computer();
            for id in &ids {
                let p = cat().get(id).with_context(|| format!("no package {id:?} in the catalogue"))?;
                match inst.remove(p, force, legacy)? {
                    Some(d) => println!("{id}: deleted {}", d.display()),
                    None => println!("{id}: not installed"),
                }
            }
        }
        ModelsCmd::Import { path, ids, json } => {
            let inst = Installer::for_this_computer();
            let mut printer = Printer::new(json);
            let r = inst.import(cat(), &path, &ids, &mut |e| printer.event(e)).map(|_| ());
            printer.finish(r)?;
        }
        ModelsCmd::Languages { mine, untested, json } => {
            let opts = RecommendOptions { include_untested: untested, ..Default::default() };
            let mine_langs = cat().my_languages(&opts);
            let partners: Option<Vec<(Directions, Vec<Lang>)>> = mine.map(|m| {
                let m = Lang::from(m.as_str());
                Directions::ALL.into_iter().map(|d| (d, cat().partners(&m, d, &opts))).collect()
            });
            if json {
                let mut v = serde_json::json!({ "my_languages": mine_langs });
                if let Some(ps) = &partners {
                    let map: serde_json::Map<String, serde_json::Value> = ps
                        .iter()
                        .map(|(d, l)| (serde_json::to_value(d).unwrap().as_str().unwrap().to_string(), serde_json::json!(l)))
                        .collect();
                    v["partners"] = serde_json::Value::Object(map);
                }
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!("I speak: {}", names(&mine_langs));
                for (d, l) in partners.unwrap_or_default() {
                    println!("  they speak ({}): {}", directions_text(d), if l.is_empty() { "-".into() } else { names(&l) });
                }
            }
        }
        ModelsCmd::Recommend { mine, theirs, only, quality, untested, json } => {
            let directions = directions(only);
            let opts = RecommendOptions { prefer_quality: quality, include_untested: untested };
            let (mine, theirs) = (Lang::from(mine.as_str()), Lang::from(theirs.as_str()));
            let set = cat().recommend(&mine, &theirs, directions, &opts)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&set)?);
                return Ok(());
            }
            println!(
                "{} and {}, {}: {} to download, {} on disk, about {:.1} GB of memory{}",
                mine.english_name(),
                theirs.english_name(),
                directions_text(directions),
                size(set.download_bytes),
                size(set.installed_bytes),
                set.ram_mb as f64 / 1000.0,
                if set.tested { "" } else { " (not tested)" }
            );
            for c in &set.chains {
                let who = match c.direction {
                    Direction::Outgoing => "what I say",
                    Direction::Incoming => "what they say",
                };
                let engines = [&c.ast, &c.s2s, &c.tts].into_iter().flatten().cloned().collect::<Vec<_>>().join(" + ");
                println!("  {who:14} {} -> {}  {engines}", c.source, c.target);
            }
            for id in &set.packages {
                let p = cat().get(id).expect("recommended packages exist");
                println!("  {:18} {:26} {:>8}  {}", p.id, p.name, size(p.download_size()), p.license);
            }
            if !set.needs.is_empty() {
                println!("  needs: {}", set.needs.join(", "));
            }
        }
        ModelsCmd::Pin { ids, catalog, local, force, download } => {
            let text = std::fs::read_to_string(&catalog).with_context(|| {
                format!("reading {} (run this in the repository, or pass --catalog)", catalog.display())
            })?;
            let work_dir = std::env::temp_dir().join(format!("tolmachuk-pin-{}", std::process::id()));
            let opts = tolmachuk_models::pin::PinOptions { ids, local, force, download, offline: false, work_dir };
            let result = tolmachuk_models::pin::pin(&text, &opts, &mut |l| println!("{l}"));
            let _ = std::fs::remove_dir_all(&opts.work_dir);
            let out = result?;
            if out == text {
                println!("nothing to change in {}", catalog.display());
            } else {
                std::fs::write(&catalog, out)?;
                println!("wrote {}; rebuild to compile it in", catalog.display());
            }
        }
    }
    Ok(())
}

pub fn directions(only: Option<Only>) -> Directions {
    match only {
        None => Directions::Both,
        Some(Only::Mine) => Directions::MineOnly,
        Some(Only::Theirs) => Directions::TheirsOnly,
    }
}

/// Prints download and import events: JSON lines on stdout, or a progress
/// line on stderr.
struct Printer {
    json: bool,
    progress_shown: bool,
}

impl Printer {
    fn new(json: bool) -> Self {
        Printer { json, progress_shown: false }
    }
    fn line(&mut self, text: String) {
        if self.progress_shown {
            eprintln!();
            self.progress_shown = false;
        }
        println!("{text}");
    }
    fn event(&mut self, e: ModelsEvent) -> ControlFlow<()> {
        if self.json {
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", serde_json::to_string(&e).unwrap_or_default());
            let _ = out.flush();
            return ControlFlow::Continue(());
        }
        match e {
            ModelsEvent::Start { packages, .. } if packages.is_empty() => {}
            ModelsEvent::Start { packages, total } => {
                self.line(format!("installing {} ({} to download)", packages.join(", "), size(total)))
            }
            ModelsEvent::Skipped { package, reason } => self.line(format!("{package}: {reason}")),
            ModelsEvent::Progress { package, file, done, total, overall_done, overall_total } => {
                let pct = (overall_done * 100).checked_div(overall_total).unwrap_or(100);
                eprint!("\r  {package}: {file}  {} / {}  ({pct}% of all)   ", mb(done), mb(total));
                self.progress_shown = true;
            }
            ModelsEvent::Verifying { package, file } => self.line(format!("{package}: checking {file}")),
            ModelsEvent::Unpacking { package, file } => self.line(format!("{package}: unpacking {file}")),
            ModelsEvent::Installed { package, dir } => self.line(format!("{package}: installed in {}", dir.display())),
            ModelsEvent::Error { message, .. } => self.line(format!("error: {message}")),
            ModelsEvent::Done => self.line("done".into()),
        }
        ControlFlow::Continue(())
    }
    /// In JSON mode an error is also an `error` line; the exit code is 1.
    fn finish(&mut self, r: anyhow::Result<()>) -> anyhow::Result<()> {
        if let Err(e) = &r {
            if self.json {
                let _ = self.event(ModelsEvent::Error { package: None, message: format!("{e:#}") });
            } else if self.progress_shown {
                eprintln!();
            }
        }
        r
    }
}

fn mb(b: u64) -> String {
    format!("{} MB", b / 1_000_000)
}

fn languages(p: &Package) -> String {
    let codes = |v: &[Lang]| v.iter().map(Lang::as_str).collect::<Vec<_>>().join(" ");
    match p.role {
        EngineRole::Tts => codes(p.speaks()),
        _ => format!("{} -> {}", codes(p.hears()), codes(p.speaks())),
    }
}

fn names(v: &[Lang]) -> String {
    v.iter().map(|l| format!("{} ({l})", l.english_name())).collect::<Vec<_>>().join(", ")
}

fn directions_text(d: Directions) -> &'static str {
    match d {
        Directions::Both => "both ways",
        Directions::MineOnly => "only what I say",
        Directions::TheirsOnly => "only what they say",
    }
}

/// "4.3 GB", "65 MB"; "?" while not pinned.
fn size(bytes: u64) -> String {
    match bytes {
        0 => "?".into(),
        b if b >= 1_000_000_000 => format!("{:.1} GB", b as f64 / 1e9),
        b => format!("{} MB", (b + 500_000) / 1_000_000),
    }
}
