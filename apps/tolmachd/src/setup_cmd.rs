//! `tolmachd setup`: writes the config for a pair of languages with
//! `tolmach_core::setup::generate`, the same function the simple app uses.

use crate::models_cmd::{directions, Only};
use anyhow::{bail, Context};
use clap::Args;
use std::path::{Path, PathBuf};
use tolmach_core::config::Config;
use tolmach_core::lang::Lang;
use tolmach_core::models::{Catalogue, Package, RecommendOptions};
use tolmach_core::setup::{self, AppSettings, Machine};
use tolmach_models::Installer;

#[derive(Args)]
pub struct SetupArgs {
    /// My language, e.g. ru.
    #[arg(long)]
    mine: String,
    /// Theirs, e.g. en.
    #[arg(long)]
    theirs: String,
    /// One way only.
    #[arg(long, value_enum)]
    only: Option<Only>,
    /// The best translation instead of the lightest (Gemma 4 E4B).
    #[arg(long)]
    quality: bool,
    /// Also packages and language pairs not tested yet.
    #[arg(long)]
    untested: bool,
    /// Print the config instead of writing it.
    #[arg(long)]
    print: bool,
    /// Replace a config `setup` cannot read back (hand-written); the old one
    /// is kept as <config>.bak. Starts from the defaults.
    #[arg(long)]
    force: bool,
}

const HEADER: &str = "\
# Written by `tolmachd setup` (and the simple app's Settings).
# Run it again to change languages: it keeps the tuning in this file (VAD,
# catch_up, early_speech, speed, voice, extra engine keys, [general]) and
# rewrites the sessions' languages, devices and engines.
";

pub fn run(a: SetupArgs, path: &Path) -> anyhow::Result<()> {
    let cat = Catalogue::builtin();
    let previous = if path.exists() {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Some(Config::from_toml_str(&text).ok())
    } else {
        None
    };
    let readable = previous.as_ref().map(|p| p.as_ref().and_then(|c| setup::read_back(c, cat)));
    if let Some(None) = readable {
        if !a.force && !a.print {
            bail!(
                "{} was not written by `tolmachd setup`, or was changed beyond what it can keep; \
                 pass --force to replace it (the old file is kept as {})",
                path.display(),
                backup_path(path).display()
            );
        }
    }
    let base = if a.force { None } else { previous.clone().flatten().filter(|_| matches!(readable, Some(Some(_)))) };

    let (mine, theirs) = (Lang::from(a.mine.as_str()), Lang::from(a.theirs.as_str()));
    let dirs = directions(a.only);
    let mut s = AppSettings::new(mine.clone(), theirs.clone(), dirs);
    if let Some(Some(old)) = &readable {
        // keep the devices
        s.outgoing = old.outgoing.clone();
        s.incoming = old.incoming.clone();
    }
    if a.quality || a.untested {
        let opts = RecommendOptions { prefer_quality: a.quality, include_untested: a.untested };
        s.packages = Some(cat.recommend(&mine, &theirs, dirs, &opts)?.chains);
    }

    let inst = Installer::for_this_computer();
    let dir_of = |p: &Package| inst.status(p).dir.unwrap_or_else(|| inst.dir.join(&p.install_dir));
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let cfg = setup::generate(&s, cat, &Machine { dir_of: &dir_of, cores }, base.as_ref())?;
    let text = format!("{HEADER}\n{}", cfg.to_toml_string()?);

    let chains = s.chains(cat)?;
    let set = cat.model_set(chains);
    let missing: Vec<&str> = set
        .packages
        .iter()
        .filter(|id| cat.get(id).is_some_and(|p| !inst.status(p).state.is_usable()))
        .map(String::as_str)
        .collect();

    if a.print {
        print!("{text}");
    } else {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if a.force && path.exists() {
            let bak = backup_path(path);
            std::fs::copy(path, &bak).with_context(|| format!("keeping {}", bak.display()))?;
            eprintln!("kept the old config as {}", bak.display());
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, &text)?;
        std::fs::rename(&tmp, path)?;
        eprintln!("wrote {}", path.display());
    }
    for c in &cfg.sessions {
        eprintln!("  {}: {} → {}", c.name, c.source_lang.english_name(), c.target_lang.english_name());
    }
    if !set.tested {
        eprintln!("note: some of these packages or language pairs are not tested yet");
    }
    if !set.needs.is_empty() {
        eprintln!("needs: {}", set.needs.join(", "));
    }
    if !missing.is_empty() {
        eprintln!("not installed yet: {}; download them with", missing.join(", "));
        eprintln!("  tolmachd models download {}", missing.join(" "));
    }
    Ok(())
}

fn backup_path(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
}
