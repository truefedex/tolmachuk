//! `tolmachukd` — the Tolmachuk daemon and command-line tool.
//!
//! ```text
//! tolmachukd init                 write an example config to the default location
//! tolmachukd run [-c FILE]        run all enabled sessions (virtual devices appear while it runs)
//! tolmachukd dry-run              synthetic speech -> stub engines -> WAV, no devices or models needed
//! tolmachukd translate -e ID TXT  try an MT engine from the config on a piece of text
//! tolmachukd bench --wav F.wav    measure ASR/MT/TTS latency of a session on this computer
//! tolmachukd sysinfo | selftest   the computer check: memory, GPU, disk; then speed on test speech
//! tolmachukd devices | engines    list audio devices / engine kinds compiled into this build
//! tolmachukd echo-test            how much echo cancellation removes on this computer
//! tolmachukd models …             the model catalogue, recommended packages, pinning
//! tolmachukd status               ask a running daemon over the control socket
//! ```

mod bench;
mod control_server;
mod daemon;
mod echo_test;
mod hints;
mod logfile;
mod models_cmd;
mod selftest;
mod setup_cmd;

use anyhow::{bail, Context};
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tolmachuk_core::config::{Chain, Config, EngineRole};
use tolmachuk_core::registry::{EngineSet, Registry};

#[derive(Parser)]
#[command(name = "tolmachukd", version, about = "Offline real-time speech-to-speech translator (prototype)")]
struct Cli {
    /// Config file (default: platform config dir, e.g. ~/.config/tolmachuk/config.toml).
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    /// Log filter, overrides the config (e.g. "debug", "tolmachuk_core=trace").
    #[arg(long, global = true)]
    log: Option<String>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Write the example configuration.
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Run all enabled sessions until Ctrl+C or `tolmachukd stop`.
    Run {
        /// Also write the log here (rotated at 5 MB, one old file kept as
        /// PATH.1). What was said is not logged above debug level.
        #[arg(long)]
        log_file: Option<PathBuf>,
    },
    /// Self-contained pipeline test: synthetic (or WAV) input, stub engines, WAV output.
    DryRun {
        /// Read speech from this WAV instead of the synthetic signal.
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(long, default_value = "dry-run-output.wav")]
        output: PathBuf,
        #[arg(long, default_value_t = 3)]
        utterances: u32,
        /// Use the direct speech-to-speech code path instead of ASR→MT→TTS.
        #[arg(long, conflicts_with = "ast")]
        s2s: bool,
        /// Use the speech → translated text path (AST, then TTS) instead of ASR→MT→TTS.
        #[arg(long)]
        ast: bool,
        /// Pace the input in real time (like a microphone).
        #[arg(long)]
        realtime: bool,
    },
    /// Translate a text with an MT engine from the config.
    Translate {
        #[arg(short, long)]
        engine: String,
        #[arg(long, default_value = "uk")]
        from: String,
        #[arg(long, default_value = "en")]
        to: String,
        text: Vec<String>,
    },
    /// Measure the latency of a session's engines on this computer (no audio devices).
    Bench {
        /// Session to measure (default: the first enabled ASR→MT→TTS or
        /// speech→translated text→TTS session).
        #[arg(short, long)]
        session: Option<String>,
        /// Speech in the session's source language (any WAV; one utterance per file).
        #[arg(long)]
        wav: Vec<PathBuf>,
        /// A phrase to speak with a TTS engine and use as input (repeatable).
        #[arg(long)]
        say: Vec<String>,
        /// TTS engine for --say (default: a TTS of another session that speaks
        /// this session's source language).
        #[arg(long)]
        say_engine: Option<String>,
        /// Measured runs per input.
        #[arg(long, default_value_t = 5)]
        runs: usize,
        /// Unmeasured runs first (model warm-up).
        #[arg(long, default_value_t = 1)]
        warmup: usize,
        /// ASR feed block size.
        #[arg(long, default_value_t = 20)]
        chunk_ms: u32,
        /// Save the translated speech of each input as WAV here.
        #[arg(long)]
        save_dir: Option<PathBuf>,
        /// Print raw measurements as JSON.
        #[arg(long)]
        json: bool,
        /// Cut each input with the session's VAD, as live, and translate the
        /// pieces one by one (speech→translated text sessions). The times are
        /// the last piece's: what is left once the speaker stops.
        #[arg(long)]
        vad: bool,
    },
    /// This computer: memory, processor, the GPU this build can use, free
    /// space for models, and the programs packages need.
    Sysinfo {
        /// Print JSON (`tolmachuk_core::check::SysInfo`).
        #[arg(long)]
        json: bool,
    },
    /// The computer check: load the config's engines as `run` does and
    /// measure every enabled session on test speech, alone and all at once
    /// (no audio devices). Ends with a verdict: fast enough, borderline or
    /// too slow.
    Selftest {
        /// Print progress and the report as JSON lines
        /// (`tolmachuk_core::check::SelftestEvent`).
        #[arg(long)]
        json: bool,
        /// Measured passes per session and phase.
        #[arg(long, default_value_t = 2)]
        runs: usize,
        /// Unmeasured passes first.
        #[arg(long, default_value_t = 1)]
        warmup: usize,
    },
    /// List audio devices and audio backends in this build.
    Devices {
        /// Print JSON (`tolmachuk_core::control::DeviceList`), for the GUI.
        #[arg(long)]
        json: bool,
    },
    /// Play test speech to the speakers and record the microphone: how loud
    /// the echo is, and how much echo cancellation removes.
    EchoTest(echo_test::EchoTestArgs),
    /// List engine kinds compiled into this build, and the configured
    /// engines with the languages they handle.
    Engines,
    /// Validate the config and print what would run.
    Check,
    /// The model catalogue: what can be installed, and what a pair of
    /// languages needs.
    #[command(subcommand)]
    Models(models_cmd::ModelsCmd),
    /// Write the config for a pair of languages from the model catalogue
    /// (keeps the tuning of a config it wrote before).
    Setup(setup_cmd::SetupArgs),
    /// Status of a running daemon.
    Status,
    /// Ask a running daemon to stop.
    Stop,
}

/// All engine kinds available in this build: core stubs + optional crates.
/// A closed-source `tolmachuk-pro` crate would add its `register` call here.
pub fn registry() -> Registry {
    let mut r = Registry::with_builtin();
    #[cfg(feature = "llama")]
    tolmachuk_llama::register(&mut r);
    #[cfg(any(feature = "sherpa", feature = "sherpa-static"))]
    tolmachuk_sherpa::register(&mut r);
    #[cfg(feature = "ct2")]
    tolmachuk_ct2::register(&mut r);
    tolmachuk_cloud::register(&mut r);
    r
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let config_path = cli.config.clone().unwrap_or_else(Config::default_path);

    let load = || -> anyhow::Result<Config> {
        if !config_path.exists() {
            bail!("no config at {} (run `tolmachukd init` or pass --config)", config_path.display());
        }
        let cfg = Config::load(&config_path)?;
        cfg.validate()?;
        Ok(cfg)
    };

    let log_level = match (&cli.log, &cli.cmd) {
        (Some(l), _) => l.clone(),
        (None, Cmd::Bench { .. } | Cmd::Selftest { .. } | Cmd::Sysinfo { .. }) => "warn".into(),
        (None, Cmd::Run { .. } | Cmd::Check) => load().map(|c| c.general.log_level).unwrap_or_else(|_| "info".into()),
        _ => "info".into(),
    };
    let filter = tracing_subscriber::EnvFilter::try_new(&log_level).unwrap_or_else(|_| "info".into());
    let log_file = match &cli.cmd {
        Cmd::Run { log_file: Some(p) } => {
            Some(logfile::LogFile::open(p, logfile::MAX_BYTES).with_context(|| format!("opening {}", p.display()))?)
        }
        _ => None,
    };
    match log_file {
        Some(file) => {
            use tracing_subscriber::fmt::writer::MakeWriterExt;
            tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_writer(std::io::stderr.and(move || file.clone()))
                .with_ansi(false)
                .init();
        }
        None => tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_writer(std::io::stderr)
            // no colour codes in a log file
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
            .init(),
    }

    match cli.cmd {
        Cmd::Init { force } => {
            if config_path.exists() && !force {
                bail!("{} already exists (use --force to overwrite)", config_path.display());
            }
            if let Some(dir) = config_path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(&config_path, tolmachuk_core::config::EXAMPLE_TOML)?;
            println!("wrote {}", config_path.display());
        }
        Cmd::Run { .. } => {
            // logged too: an app runs the daemon with stderr to nowhere and
            // reads why it exited from the log file
            let result = load().and_then(|cfg| daemon::run(cfg, Some(config_path), &daemon::RunOptions::daemon()));
            if let Err(e) = &result {
                tracing::error!("{e:#}");
            }
            result?;
        }
        Cmd::DryRun { input, output, utterances, s2s, ast, realtime } => {
            let chain = match (s2s, ast) {
                (true, _) => Chain::Direct,
                (_, true) => Chain::Ast,
                _ => Chain::Cascade,
            };
            daemon::dry_run(input, output, utterances, chain, realtime)?;
        }
        Cmd::Translate { engine, from, to, text } => {
            let cfg = load()?;
            let ecfg = cfg.engines.get(&engine).with_context(|| format!("no engine {engine:?} in config"))?;
            if ecfg.role != EngineRole::Mt {
                bail!("engine {engine:?} is not an MT engine");
            }
            let mut set = EngineSet::default();
            set.insert(engine.clone(), registry().build(&engine, ecfg)?);
            let mt = set.mt(&engine)?;
            let params = tolmachuk_core::engine::StreamParams::new("cli", from.as_str(), to.as_str());
            let mut session = mt.start_session(&params)?;
            let t0 = std::time::Instant::now();
            let out = session.translate(&text.join(" "), &mut |_| {})?;
            println!("{out}");
            eprintln!("({} ms)", t0.elapsed().as_millis());
        }
        Cmd::Bench { session, wav, say, say_engine, runs, warmup, chunk_ms, save_dir, json, vad } => {
            let cfg = load()?;
            let args = bench::BenchArgs { session, wav, say, say_engine, runs, warmup, chunk_ms, save_dir, json, vad };
            bench::run(&cfg, &registry(), args)?;
        }
        Cmd::Sysinfo { json } => {
            let info = selftest::sysinfo();
            if json {
                println!("{}", serde_json::to_string_pretty(&info)?);
            } else {
                selftest::print_sysinfo(&info);
            }
        }
        Cmd::Selftest { json, runs, warmup } => {
            let cfg = load()?;
            selftest::run(&cfg, &registry(), selftest::SelftestArgs { json, runs, warmup })?;
        }
        Cmd::Devices { json: true } => {
            let mut list = tolmachuk_core::control::DeviceList {
                backends: tolmachuk_audio::backends().into_iter().map(String::from).collect(),
                ..Default::default()
            };
            match tolmachuk_audio::list_devices() {
                Ok(devs) => {
                    list.virtual_devices = tolmachuk_audio::virtual_devices(&devs);
                    list.devices = devs;
                }
                Err(e) => list.error = Some(format!("{e:#}")),
            }
            println!("{}", serde_json::to_string_pretty(&list)?);
        }
        Cmd::Devices { json: false } => {
            println!("audio backends in this build: {}", tolmachuk_audio::backends().join(", "));
            match tolmachuk_audio::list_devices() {
                Ok(devs) if devs.is_empty() => println!("no physical devices found"),
                Ok(devs) => {
                    for d in devs {
                        let dir = match (d.is_input, d.is_output) {
                            (true, true) => "in/out",
                            (true, false) => "in",
                            (false, true) => "out",
                            _ => "-",
                        };
                        let default = if d.default_input || d.default_output { "  (default)" } else { "" };
                        println!("{:6} {}{}", dir, d.name, default);
                    }
                }
                Err(e) => println!("cannot list devices: {e:#}"),
            }
            if let Some(v) = tolmachuk_audio::list_devices().ok().and_then(|d| tolmachuk_audio::virtual_devices(&d)) {
                let show = |p: &tolmachuk_core::control::Presence| match p {
                    tolmachuk_core::control::Presence::Ready => "installed".to_string(),
                    tolmachuk_core::control::Presence::Missing => "not installed".to_string(),
                    tolmachuk_core::control::Presence::Broken { problem } => format!("cannot be used: {problem}"),
                    tolmachuk_core::control::Presence::WhileTranslating => "made while translating".to_string(),
                };
                println!("Tolmachuk microphone: {}\nTolmachuk speaker:    {}", show(&v.mic), show(&v.speaker));
            }
        }
        Cmd::Engines => {
            let r = registry();
            println!("kinds in this build:");
            for role in EngineRole::ALL {
                println!("  {:4} {}", role.as_str(), r.kinds(role).join(", "));
            }
            if let Ok(cfg) = load() {
                use tolmachuk_core::catalog::{engine_languages, LangSet};
                let show = |s: &LangSet| match s {
                    LangSet::Any => "any".to_string(),
                    LangSet::Unknown => "not known".to_string(),
                    LangSet::Only(v) => v.iter().map(|l| l.as_str()).collect::<Vec<_>>().join(" "),
                };
                println!("engines in {}:", config_path.display());
                for (id, e) in &cfg.engines {
                    let l = engine_languages(e);
                    let langs = match e.role {
                        EngineRole::Asr => format!(
                            "recognizes {}{}",
                            show(&l.hears),
                            if l.detects == Some(true) { " (or detects)" } else { "" }
                        ),
                        EngineRole::Tts => format!("speaks {}", show(&l.speaks)),
                        _ => format!("{} -> {}", show(&l.hears), show(&l.speaks)),
                    };
                    println!("  {id:14} {:4} {:14} {langs}", e.role.as_str(), e.kind);
                }
            }
        }
        Cmd::Check => {
            let cfg = load()?;
            println!("config OK: {}", config_path.display());
            for s in cfg.sessions.iter() {
                println!(
                    "  {:12} {}  {} -> {}  [{} -> {}]  {}",
                    s.name,
                    if s.enabled { "on " } else { "off" },
                    s.source_lang,
                    s.target_lang,
                    s.input.kind_str(),
                    s.output.kind_str(),
                    {
                        let id = |o: &Option<String>| o.as_deref().unwrap_or("-").to_string();
                        match (&s.s2s, &s.ast) {
                            (Some(e), _) => format!("s2s={e}"),
                            (None, Some(e)) => format!("ast={e} tts={}", id(&s.tts)),
                            (None, None) => format!("asr={} mt={} tts={}", id(&s.asr), id(&s.mt), id(&s.tts)),
                        }
                    }
                );
            }
            for s in cfg.sessions.iter().filter(|s| cfg.cancels_echo(s)) {
                let build = if cfg!(feature = "aec") { "" } else { " (not in this build: feature `aec`)" };
                println!("  {:12} cancels the echo of what Tolmachuk plays to speakers{build}", s.name);
            }
            for p in tolmachuk_core::catalog::language_problems(&cfg) {
                println!("warning: session {:?}: {p}", p.session);
            }
        }
        Cmd::EchoTest(args) => echo_test::run(args)?,
        Cmd::Models(cmd) => models_cmd::run(cmd)?,
        Cmd::Setup(args) => setup_cmd::run(args, &config_path)?,
        Cmd::Status => {
            let cfg = load().ok();
            let sock = control_server::socket_path(cfg.as_ref());
            let resp = tolmachuk_core::control::request(&sock, &tolmachuk_core::control::Request::Status)
                .with_context(|| format!("daemon not reachable at {}", sock.display()))?;
            println!("{}", serde_json::to_string_pretty(&resp)?);
        }
        Cmd::Stop => {
            let cfg = load().ok();
            let sock = control_server::socket_path(cfg.as_ref());
            tolmachuk_core::control::request(&sock, &tolmachuk_core::control::Request::Shutdown)?;
            println!("stop requested");
        }
    }
    Ok(())
}
