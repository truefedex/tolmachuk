use crate::control_server::{self, DaemonState};
use crate::hints;
use anyhow::Context;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tolmachuk_core::config::{Chain, Config, EngineConfig, EngineRole, Endpoint};
use tolmachuk_core::control::{Phase, Resources, SessionStatus, StartStage};
use tolmachuk_core::echo::{EchoBus, EchoSetup};
use tolmachuk_core::event::{Event, EventKind};
use tolmachuk_core::models::{Catalogue, PACKAGE_KEY};
use tolmachuk_core::pipeline::{spawn_session, SessionHandle, SessionSpec};
use tolmachuk_core::registry::EngineSet;

pub struct RunOptions {
    /// Serve the control socket (not for `dry-run`).
    pub control: bool,
    /// After a failed start, how long to keep answering `failed` (unless a
    /// client asks to stop) before exiting.
    pub fail_linger: Duration,
    /// How long a stop may take before the daemon exits anyway (an output
    /// stuck in a driver).
    pub stop_timeout: Duration,
}

impl RunOptions {
    pub fn daemon() -> Self {
        RunOptions { control: true, fail_linger: Duration::from_secs(30), stop_timeout: Duration::from_secs(3) }
    }
    fn dry_run() -> Self {
        RunOptions { control: false, ..Self::daemon() }
    }
}

/// Run every enabled session of `cfg` until they end, Ctrl+C, or a Shutdown request.
pub fn run(cfg: Config, config_path: Option<PathBuf>, opts: &RunOptions) -> anyhow::Result<()> {
    let state = Arc::new(DaemonState::for_config(config_path, &cfg));
    run_with(cfg, opts, state)
}

/// [`run`] with the state the control socket serves: the socket answers
/// first, then the engines load (`starting`), the devices open, and the
/// sessions run (`running`) until a stop (`stopping`). A failed start is
/// `failed`, with a hint, for `fail_linger`.
pub fn run_with(cfg: Config, opts: &RunOptions, state: Arc<DaemonState>) -> anyhow::Result<()> {
    // a second daemon fails here, before loading models a second time
    let server = if opts.control { Some(control_server::start(&cfg, state.clone())?) } else { None };
    {
        let st = state.clone();
        ctrlc::set_handler(move || st.shutdown.store(true, Ordering::SeqCst)).ok();
    }
    let sampling = Arc::new(AtomicBool::new(true));
    let sampler = opts.control.then(|| spawn_sampler(state.clone(), sampling.clone()));

    let result = start_and_supervise(&cfg, opts, &state);
    if let Err(e) = &result {
        if server.is_some() && !state.shutdown_requested() {
            state.set_phase(Phase::Failed { error: format!("{e:#}"), hint: hints::hint_for(e) });
            let t0 = Instant::now();
            while t0.elapsed() < opts.fail_linger && !state.shutdown_requested() {
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    sampling.store(false, Ordering::SeqCst);
    if let Some(t) = sampler {
        let _ = t.join();
    }
    if let Some(server) = server {
        server.close();
    }
    result
}

/// What the daemon shows while loading an engine.
fn loading_phase(id: &str, e: &EngineConfig) -> Phase {
    let package = e.params.get(PACKAGE_KEY).and_then(|v| v.as_str());
    let name = package.and_then(|p| Catalogue::builtin().get(p)).map(|p| p.name.clone());
    let (stage, what) = match e.role {
        EngineRole::Ast | EngineRole::Mt | EngineRole::S2s => (StartStage::LoadingTranslator, "the translation model"),
        EngineRole::Tts => (StartStage::LoadingVoice, "the voice"),
        EngineRole::Asr => (StartStage::LoadingEngine, "speech recognition"),
    };
    let step = match &name {
        Some(n) => format!("Loading {what} ({n})"),
        None => format!("Loading {what} ({id}, {})", e.kind),
    };
    Phase::Starting { step, stage: Some(stage), package: package.map(String::from) }
}

fn start_and_supervise(cfg: &Config, opts: &RunOptions, state: &Arc<DaemonState>) -> anyhow::Result<()> {
    let registry = crate::registry();
    for p in tolmachuk_core::catalog::language_problems(cfg) {
        tracing::warn!(session = %p.session, "{p}");
    }
    let enabled: Vec<_> = cfg.sessions.iter().filter(|s| s.enabled).collect();
    if enabled.is_empty() {
        anyhow::bail!("no enabled sessions in the config");
    }

    // engines one by one, so a client can show which is loading
    let mut engines = EngineSet::default();
    for s in &enabled {
        for id in s.engine_ids() {
            if engines.contains(id) {
                continue;
            }
            if state.shutdown_requested() {
                return Ok(());
            }
            let ecfg = cfg.engines.get(id).with_context(|| format!("unknown engine {id:?}"))?;
            state.set_phase(loading_phase(id, ecfg));
            hints::check_model_files(id, ecfg)?;
            let h = registry.build(id, ecfg).with_context(|| format!("loading engine {id:?}"))?;
            engines.insert(id.clone(), h);
        }
    }
    if state.shutdown_requested() {
        return Ok(());
    }

    state.set_phase(Phase::Starting {
        step: "Opening the audio devices".into(),
        stage: Some(StartStage::OpeningDevices),
        package: None,
    });
    let (ev_tx, ev_rx) = crossbeam_channel::unbounded::<Event>();
    let printer_state = state.clone();
    let printer = std::thread::spawn(move || {
        for ev in ev_rx {
            print_event(&ev);
            printer_state.lines.observe(&ev);
            printer_state.events.push(ev);
        }
    });

    // What sessions play to speakers, for those whose microphone hears it.
    // Made before any device opens: the session that listens may open first.
    let echo_bus = enabled.iter().any(|s| cfg.cancels_echo(s)).then(EchoBus::new);
    let mut handles: Vec<SessionHandle> = Vec::new();
    for s in &enabled {
        let mut spec = SessionSpec::from_config(s, &engines)?;
        if let Some(bus) = echo_bus.as_ref().filter(|_| cfg.cancels_echo(s)) {
            spec.echo = echo_setup(bus, s.echo.guard_db);
        }
        let engines_desc = spec.processor.describe();
        let input = tolmachuk_audio::open_input(&s.input, &cfg.general)
            .with_context(|| format!("session {:?}: opening input", s.name))?;
        let output = tolmachuk_audio::open_output(&s.output, &cfg.general, echo_bus.as_ref())
            .with_context(|| format!("session {:?}: opening output", s.name))?;
        state.sessions.lock().push(SessionStatus {
            name: s.name.clone(),
            running: true,
            input: input.describe(),
            output: output.describe(),
            engines: engines_desc,
            direction: s.direction_or_guess(),
            source_lang: Some(s.source_lang.clone()),
            target_lang: Some(s.target_lang.clone()),
            input_level_dbfs: None,
        });
        handles.push(spawn_session(spec, input, output, ev_tx.clone())?);
    }
    drop(ev_tx);
    state.set_phase(Phase::Running);

    // Supervise: stop everything on request, finish when all sessions ended.
    let mut stop_deadline: Option<Instant> = None;
    loop {
        if state.shutdown_requested() && stop_deadline.is_none() {
            state.set_phase(Phase::Stopping);
            // a stop the user asks for drops queued speech; an input that
            // ends (a file, dry-run) still has everything said
            handles.iter().for_each(SessionHandle::abort);
            stop_deadline = Some(Instant::now() + opts.stop_timeout);
        }
        {
            let mut st = state.sessions.lock();
            for (h, s) in handles.iter().zip(st.iter_mut()) {
                s.running = !h.is_finished();
                s.input_level_dbfs = h.input_level_dbfs();
            }
        }
        if handles.iter().all(SessionHandle::is_finished) {
            break;
        }
        if stop_deadline.is_some_and(|d| Instant::now() > d) {
            let stuck: Vec<&str> = handles.iter().filter(|h| !h.is_finished()).map(|h| h.name()).collect();
            tracing::warn!("sessions did not stop in time, exiting anyway: {}", stuck.join(", "));
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if stop_deadline.is_none() {
        state.set_phase(Phase::Stopping);
    }

    let mut first_err = None;
    for h in handles {
        let name = h.name().to_string();
        if let Err(e) = h.join() {
            tracing::error!(session = %name, "{e:#}");
            first_err.get_or_insert(e);
        }
    }
    let _ = printer.join();
    first_err.map_or(Ok(()), Err)
}

/// Echo cancellation reading from `bus`, if this build has a canceller.
pub fn echo_setup(bus: &std::sync::Arc<EchoBus>, guard_db: f32) -> Option<EchoSetup> {
    #[cfg(feature = "aec")]
    {
        Some(EchoSetup { reader: bus.reader(), canceller: tolmachuk_aec::new_canceller(), guard_db })
    }
    #[cfg(not(feature = "aec"))]
    {
        let _ = (bus, guard_db);
        tracing::warn!("echo cancellation is on in the config, but this build has none (feature `aec`)");
        None
    }
}

/// Samples the daemon's memory and CPU once a second.
fn spawn_sampler(state: Arc<DaemonState>, running: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
        let pid = Pid::from_u32(std::process::id());
        let mut sys = System::new();
        let kind = ProcessRefreshKind::nothing().with_memory().with_cpu();
        let mut tick = 0u32;
        while running.load(Ordering::SeqCst) {
            if tick % 20 == 0 {
                sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
                if let Some(p) = sys.process(pid) {
                    *state.resources.lock() = Some(Resources { rss_bytes: p.memory(), cpu_percent: p.cpu_usage() });
                }
            }
            tick += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
    })
}

/// Build a self-contained config in code and run it (no devices, no models).
pub fn dry_run(
    input: Option<PathBuf>,
    output: PathBuf,
    utterances: u32,
    chain: Chain,
    realtime: bool,
) -> anyhow::Result<()> {
    let cfg = dry_run_config(input, output.clone(), utterances, chain, realtime)?;
    run(cfg, None, &RunOptions::dry_run())?;
    println!("translated audio written to {}", output.display());
    Ok(())
}

fn dry_run_config(
    input: Option<PathBuf>,
    output: PathBuf,
    utterances: u32,
    chain: Chain,
    realtime: bool,
) -> anyhow::Result<Config> {
    let mut cfg = Config::from_toml_str(include_str!("../../../config/dry-run.toml"))?;
    let s = &mut cfg.sessions[0];
    s.input = match input {
        Some(path) => Endpoint::WavFile { path, realtime },
        None => Endpoint::Synthetic { utterances, realtime },
    };
    s.output = Endpoint::WavFile { path: output, realtime: false };
    let script = "script = ['Добрий вечір.', 'Це тестовий прогін конвеєра.', 'До побачення!']";
    match chain {
        Chain::Cascade => {}
        Chain::Ast => {
            cfg.engines.insert("ast".into(), toml_engine(&format!("role = 'ast'\nkind = 'stub'\n{script}")));
            let s = &mut cfg.sessions[0];
            s.asr = None;
            s.mt = None;
            s.ast = Some("ast".into());
        }
        Chain::Direct => {
            cfg.engines.insert("direct".into(), toml_engine(&format!("role = 's2s'\nkind = 'stub'\n{script}")));
            let s = &mut cfg.sessions[0];
            s.asr = None;
            s.mt = None;
            s.tts = None;
            s.s2s = Some("direct".into());
        }
    }
    cfg.validate()?;
    Ok(cfg)
}

fn toml_engine(s: &str) -> tolmachuk_core::config::EngineConfig {
    tolmachuk_core::config::Config::from_toml_str(&format!("[engines.x]\n{s}"))
        .expect("valid engine toml")
        .engines
        .remove("x")
        .unwrap()
}

fn print_event(ev: &Event) {
    let t = format!("{:>7.2}s", ev.at_ms as f64 / 1000.0);
    match &ev.kind {
        EventKind::SessionStarted { input, output, engines } => {
            println!("{t} [{}] started: {input} => {output} via {engines}", ev.session)
        }
        EventKind::SessionStopped { reason } => println!("{t} [{}] stopped ({reason})", ev.session),
        EventKind::Transcript { text, is_final: true, .. } => println!("{t} [{}] heard:      {text}", ev.session),
        EventKind::Translation { text, is_final: true, .. } => {
            println!("{t} [{}] translated: {text}", ev.session)
        }
        EventKind::Latency { stage, ms } if stage == "end_to_end" => {
            println!("{t} [{}] latency end-to-end: {ms} ms", ev.session)
        }
        EventKind::Latency { stage, ms } if stage == "playback_wait" && *ms >= 500 => {
            println!("{t} [{}]   (of which {ms} ms waiting behind earlier speech)", ev.session)
        }
        EventKind::Skipped { text, backlog_ms, .. } => {
            println!("{t} [{}] skipped (playback {:.1} s behind): {text}", ev.session, *backlog_ms as f64 / 1000.0)
        }
        EventKind::InputDropped { ms } => {
            println!("{t} [{}] WARNING: input lost {ms} ms of audio (the session is not keeping up)", ev.session)
        }
        EventKind::Error { message } => println!("{t} [{}] ERROR {message}", ev.session),
        other => tracing::debug!(session = %ev.session, at_ms = ev.at_ms, "{other:?}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::control::{request, HintKind, Request, Status};

    fn socket(tag: &str) -> PathBuf {
        let name = format!("tolmachuk-test-{tag}-{}", std::process::id());
        if cfg!(windows) {
            PathBuf::from(format!(r"\\.\pipe\{name}"))
        } else {
            std::env::temp_dir().join(format!("{name}.sock"))
        }
    }

    fn status(path: &std::path::Path) -> Option<Status> {
        request(path, &Request::Status).ok()?.status
    }

    fn wait_for(path: &std::path::Path, what: &str, f: impl Fn(&Status) -> bool) -> Status {
        let t0 = Instant::now();
        loop {
            if let Some(s) = status(path).filter(|s| f(s)) {
                return s;
            }
            assert!(t0.elapsed() < Duration::from_secs(20), "no {what}: {:?}", status(path));
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn opts() -> RunOptions {
        RunOptions { control: true, fail_linger: Duration::from_secs(10), stop_timeout: Duration::from_secs(3) }
    }

    fn start(cfg: Config) -> (Arc<DaemonState>, std::thread::JoinHandle<anyhow::Result<()>>) {
        let state = Arc::new(DaemonState::for_config(None, &cfg));
        let st = state.clone();
        (state, std::thread::spawn(move || run_with(cfg, &opts(), st)))
    }

    fn live_config(sock: &std::path::Path) -> Config {
        let out = std::env::temp_dir().join(format!("tolmachuk-live-{}.wav", std::process::id()));
        let mut cfg = dry_run_config(None, out, 200, Chain::Ast, true).unwrap();
        cfg.general.control_socket = Some(sock.to_path_buf());
        cfg.sessions[0].output = Endpoint::Null;
        cfg
    }

    #[test]
    fn phases_from_start_to_stop() {
        let sock = socket("phases");
        let (state, daemon) = start(live_config(&sock));
        let s = wait_for(&sock, "running", |s| s.phase == Phase::Running);
        assert_eq!(s.sessions.len(), 1);
        assert_eq!(s.sessions[0].source_lang.as_ref().map(|l| l.as_str()), Some("uk"));
        let t0 = Instant::now();
        assert!(request(&sock, &Request::Shutdown).unwrap().ok);
        daemon.join().unwrap().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2), "stop took {:?}", t0.elapsed());
        let phases = state.phases.lock().clone();
        let at = |f: &dyn Fn(&Phase) -> bool| phases.iter().position(f).unwrap_or_else(|| panic!("{phases:?}"));
        let loading = at(&|p| matches!(p, Phase::Starting { stage: Some(StartStage::LoadingTranslator), step, .. } if step.contains("ast")));
        let devices = at(&|p| matches!(p, Phase::Starting { stage: Some(StartStage::OpeningDevices), .. }));
        let running = at(&|p| *p == Phase::Running);
        let stopping = at(&|p| *p == Phase::Stopping);
        assert!(loading < devices && devices < running && running < stopping, "{phases:?}");
        // a second daemon on the same socket is refused at once
    }

    #[test]
    fn a_failed_start_is_served_with_a_hint_then_exits() {
        let sock = socket("failed");
        let mut cfg = live_config(&sock);
        cfg.engines.get_mut("ast").unwrap().kind = "bogus".into();
        let (_state, daemon) = start(cfg);
        let s = wait_for(&sock, "failed", |s| matches!(s.phase, Phase::Failed { .. }));
        let Phase::Failed { error, hint } = s.phase else { unreachable!() };
        assert!(error.contains("bogus"), "{error}");
        assert_eq!(hint, None);
        let t0 = Instant::now();
        request(&sock, &Request::Shutdown).unwrap();
        assert!(daemon.join().unwrap().is_err());
        assert!(t0.elapsed() < Duration::from_secs(2));

        // missing model files are found before anything loads
        let sock = socket("models");
        let mut cfg = live_config(&sock);
        let missing = std::env::temp_dir().join("tolmachuk-no-such-dir").join("model.gguf");
        let ast = cfg.engines.get_mut("ast").unwrap();
        ast.params.insert("model".into(), toml::Value::String(missing.display().to_string()));
        ast.params.insert("package".into(), toml::Value::String("ast-gemma-4-e2b".into()));
        let (state, daemon) = start(cfg);
        let s = wait_for(&sock, "failed", |s| matches!(s.phase, Phase::Failed { .. }));
        let Phase::Failed { hint, .. } = s.phase else { unreachable!() };
        let hint = hint.expect("a hint");
        assert_eq!(hint.kind, HintKind::ModelsMissing);
        assert!(hint.text.contains("ast-gemma-4-e2b"), "{}", hint.text);
        assert!(state.phases.lock().iter().any(|p| matches!(p, Phase::Starting { step, .. } if step.contains("Gemma 4 E2B"))));
        request(&sock, &Request::Shutdown).unwrap();
        assert!(daemon.join().unwrap().is_err());
    }

    #[test]
    fn the_conversation_is_kept_as_lines() {
        for chain in [Chain::Cascade, Chain::Ast, Chain::Direct] {
            let out = std::env::temp_dir().join(format!("tolmachuk-lines-{}-{chain:?}.wav", std::process::id()));
            let cfg = dry_run_config(None, out.clone(), 3, chain, false).unwrap();
            let state = Arc::new(DaemonState::for_config(None, &cfg));
            run_with(cfg, &RunOptions::dry_run(), state.clone()).unwrap();
            let _ = std::fs::remove_file(&out);
            let lines = state.lines.since(0);
            assert_eq!(lines.len(), 3, "{chain:?}: {lines:?}");
            for l in &lines {
                assert!(!l.source.is_empty() && !l.translation.is_empty(), "{chain:?}: {l:?}");
                assert!(l.time_ms > 1_600_000_000_000);
                assert_eq!((l.source_lang.as_str(), l.target_lang.as_str()), ("uk", "en"));
            }
            let mut ids: Vec<u64> = lines.iter().map(|l| l.utterance).collect();
            ids.sort();
            assert_eq!(ids, [0, 1, 2], "{chain:?}");
        }
    }
}
