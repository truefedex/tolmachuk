use crate::control_server::{self, DaemonState};
use anyhow::Context;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tolmach_core::config::{Chain, Config, Endpoint};
use tolmach_core::control::SessionStatus;
use tolmach_core::event::{Event, EventKind};
use tolmach_core::pipeline::{spawn_session, SessionHandle, SessionSpec};
use tolmach_core::registry::EngineSet;

/// Run every enabled session of `cfg` until they end, Ctrl+C, or a Shutdown request.
pub fn run(cfg: Config, config_path: Option<PathBuf>, with_control: bool) -> anyhow::Result<()> {
    let registry = crate::registry();
    for p in tolmach_core::catalog::language_problems(&cfg) {
        tracing::warn!(session = %p.session, "{p}");
    }
    let engines = EngineSet::load(&registry, &cfg)?;
    let state = Arc::new(DaemonState::new(config_path));

    let (ev_tx, ev_rx) = crossbeam_channel::unbounded::<Event>();
    let printer_state = state.clone();
    let printer = std::thread::spawn(move || {
        for ev in ev_rx {
            print_event(&ev);
            printer_state.events.push(ev);
        }
    });

    let mut handles: Vec<SessionHandle> = Vec::new();
    for s in cfg.sessions.iter().filter(|s| s.enabled) {
        let spec = SessionSpec::from_config(s, &engines)?;
        let engines_desc = spec.processor.describe();
        let input = tolmach_audio::open_input(&s.input, &cfg.general)
            .with_context(|| format!("session {:?}: opening input", s.name))?;
        let output = tolmach_audio::open_output(&s.output, &cfg.general)
            .with_context(|| format!("session {:?}: opening output", s.name))?;
        state.sessions.lock().push(SessionStatus {
            name: s.name.clone(),
            running: true,
            input: input.describe(),
            output: output.describe(),
            engines: engines_desc,
        });
        handles.push(spawn_session(spec, input, output, ev_tx.clone())?);
    }
    drop(ev_tx);
    if handles.is_empty() {
        anyhow::bail!("no enabled sessions in the config");
    }

    let server = if with_control { Some(control_server::start(&cfg, state.clone())) } else { None };
    if let Some(Err(e)) = &server {
        tracing::warn!("control socket disabled: {e:#}");
    }

    {
        let st = state.clone();
        ctrlc::set_handler(move || st.shutdown.store(true, Ordering::SeqCst)).ok();
    }

    // Supervise: stop everything on request, finish when all sessions ended.
    loop {
        if state.shutdown.load(Ordering::SeqCst) {
            tracing::info!("stopping sessions");
            handles.iter().for_each(SessionHandle::stop);
        }
        {
            let mut st = state.sessions.lock();
            for (h, s) in handles.iter().zip(st.iter_mut()) {
                s.running = !h.is_finished();
            }
        }
        if handles.iter().all(SessionHandle::is_finished) {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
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
    if let Some(Ok(server)) = server {
        server.close();
    }
    first_err.map_or(Ok(()), Err)
}

/// Build a self-contained config in code and run it (no devices, no models).
pub fn dry_run(
    input: Option<PathBuf>,
    output: PathBuf,
    utterances: u32,
    chain: Chain,
    realtime: bool,
) -> anyhow::Result<()> {
    let mut cfg = Config::from_toml_str(include_str!("../../../config/dry-run.toml"))?;
    let s = &mut cfg.sessions[0];
    s.input = match input {
        Some(path) => Endpoint::WavFile { path, realtime },
        None => Endpoint::Synthetic { utterances, realtime },
    };
    s.output = Endpoint::WavFile { path: output.clone(), realtime: false };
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
    run(cfg, None, false)?;
    println!("translated audio written to {}", output.display());
    Ok(())
}

fn toml_engine(s: &str) -> tolmach_core::config::EngineConfig {
    tolmach_core::config::Config::from_toml_str(&format!("[engines.x]\n{s}"))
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
        EventKind::Transcript { text, is_final: true } => println!("{t} [{}] heard:      {text}", ev.session),
        EventKind::Translation { text, is_final: true, .. } => {
            println!("{t} [{}] translated: {text}", ev.session)
        }
        EventKind::Latency { stage, ms } if stage == "end_to_end" => {
            println!("{t} [{}] latency end-to-end: {ms} ms", ev.session)
        }
        EventKind::Latency { stage, ms } if stage == "playback_wait" && *ms >= 500 => {
            println!("{t} [{}]   (of which {ms} ms waiting behind earlier speech)", ev.session)
        }
        EventKind::Skipped { text, backlog_ms } => {
            println!("{t} [{}] skipped (playback {:.1} s behind): {text}", ev.session, *backlog_ms as f64 / 1000.0)
        }
        EventKind::InputDropped { ms } => {
            println!("{t} [{}] WARNING: input lost {ms} ms of audio (the session is not keeping up)", ev.session)
        }
        EventKind::Error { message } => println!("{t} [{}] ERROR {message}", ev.session),
        other => tracing::debug!(session = %ev.session, at_ms = ev.at_ms, "{other:?}"),
    }
}
