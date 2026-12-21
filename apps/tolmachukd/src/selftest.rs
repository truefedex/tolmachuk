//! `tolmachukd sysinfo` and `tolmachukd selftest`: the computer check
//! (`tolmachuk_core::check`).
//!
//! `selftest` loads the config's engines once, as `run` does, and measures
//! every enabled session on test speech with no audio devices: each on its
//! own, then all at the same time (they share the computer when both people
//! speak). The measuring is `bench`'s. A session whose test speech gave no
//! translation is reported as not measured: an empty result would look
//! fast.
//!
//! Test speech, in order: a recording `<lang>.wav` in the folder
//! `TOLMACHUK_TEST_SPEECH` or `test-speech` beside the executable (to be
//! recorded by the team, so we own the rights); a sentence spoken by a voice
//! of the config that speaks the session's language; else, as a stand-in,
//! a sentence in the target language spoken by the session's own voice
//! (a one-way set has no other). The model then translates it the other
//! way, and the voice speaks the target language's sentence: the timing
//! depends little on the direction, and the model is never told the speech
//! is in a language it is not, which can make it repeat the input and give
//! no translation.

use crate::bench::{self, Hearing, Input, Sample};
use anyhow::Context;
use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use tolmachuk_core::catalog::{engine_languages, LangSet};
use tolmachuk_core::check::{
    self, find_program, verdict, DirectionResult, GpuInfo, Program, SelftestEvent, SelftestReport, SysInfo, Timing,
};
use tolmachuk_core::config::{Chain, Config, EngineRole, SessionConfig};
use tolmachuk_core::engine::{StreamParams, TtsEngine};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::models::Catalogue;
use tolmachuk_core::registry::{EngineSet, Registry};

// ------------------------------------------------------------------ sysinfo --

pub fn sysinfo() -> SysInfo {
    use sysinfo::{CpuRefreshKind, MemoryRefreshKind, RefreshKind, System};
    let sys = System::new_with_specifics(
        RefreshKind::nothing().with_memory(MemoryRefreshKind::nothing().with_ram()).with_cpu(CpuRefreshKind::nothing()),
    );
    let inst = tolmachuk_models::Installer::for_this_computer();
    let mut needs: Vec<String> = Catalogue::builtin().packages.iter().flat_map(|p| p.needs.iter().cloned()).collect();
    needs.sort();
    needs.dedup();
    SysInfo {
        ram_total_bytes: sys.total_memory(),
        ram_available_bytes: sys.available_memory(),
        cpu: sys.cpus().first().map(|c| c.brand().trim().to_string()).unwrap_or_default(),
        cpu_cores: sys.cpus().len(),
        gpus: gpus(),
        free_bytes: tolmachuk_models::sys::free_space(&inst.dir).ok(),
        models_dir: inst.dir.to_string_lossy().into_owned(),
        programs: needs.into_iter().map(|name| Program { found: find_program(&name).is_some(), name }).collect(),
    }
}

#[cfg(feature = "llama")]
fn gpus() -> Option<Vec<GpuInfo>> {
    Some(
        tolmachuk_llama::gpu_devices()
            .into_iter()
            .map(|(name, backend, memory_bytes, integrated)| GpuInfo { name, backend, memory_bytes, integrated })
            .collect(),
    )
}

#[cfg(not(feature = "llama"))]
fn gpus() -> Option<Vec<GpuInfo>> {
    None
}

pub fn print_sysinfo(s: &SysInfo) {
    const GB: f64 = (1u64 << 30) as f64;
    println!("processor: {} ({} cores)", s.cpu, s.cpu_cores);
    println!("memory:    {:.1} GB, {:.1} GB free", s.ram_total_bytes as f64 / GB, s.ram_available_bytes as f64 / GB);
    match &s.gpus {
        None => println!("gpu:       not known (this build has no llama.cpp)"),
        Some(g) if g.is_empty() => println!("gpu:       none this build can use; models run on the processor"),
        Some(g) => {
            for d in g {
                let shared = if d.integrated { ", shares the computer's memory" } else { "" };
                println!("gpu:       {} ({}, {:.1} GB{shared})", d.name, d.backend, d.memory_bytes as f64 / GB);
            }
        }
    }
    let free = s.free_bytes.map_or("unknown".into(), |b| format!("{:.1} GB free", b as f64 / GB));
    println!("models:    {} ({free})", s.models_dir);
    for p in &s.programs {
        if p.found {
            println!("program:   {} found", p.name);
        } else {
            println!("program:   {} missing: {}", p.name, check::how_to_get(&p.name));
        }
    }
}

// ----------------------------------------------------------------- selftest --

pub struct SelftestArgs {
    pub json: bool,
    /// Measured passes over the test speech, per session and phase.
    pub runs: usize,
    /// Unmeasured passes first (the first call after loading is slow).
    pub warmup: usize,
}

type Emit<'a> = &'a (dyn Fn(SelftestEvent) + Sync);

pub fn run(cfg: &Config, registry: &Registry, args: SelftestArgs) -> anyhow::Result<()> {
    let json = args.json;
    let out = Mutex::new(());
    let emit = move |e: SelftestEvent| {
        let _g = out.lock();
        if json {
            if let Ok(line) = serde_json::to_string(&e) {
                println!("{line}");
            }
            return;
        }
        match e {
            SelftestEvent::Loading { engine } => eprintln!("loading {engine}…"),
            SelftestEvent::Measuring { session, together, step, steps } => {
                let how = if together { "with the others" } else { "alone" };
                eprintln!("measuring {session} {how}: {step}/{steps}");
            }
            SelftestEvent::Report { report } => print_report(&report),
            SelftestEvent::Error { message } => eprintln!("error: {message}"),
        }
    };
    match selftest(cfg, registry, &args, &emit) {
        Ok(report) => {
            emit(SelftestEvent::Report { report });
            Ok(())
        }
        Err(e) => {
            if json {
                emit(SelftestEvent::Error { message: format!("{e:#}") });
            }
            Err(e)
        }
    }
}

/// A session that can be measured, with what it needs.
struct Plan<'a> {
    session: &'a SessionConfig,
    hear_ids: Vec<(String, EngineRole)>,
    tts_id: String,
    speech: Speech,
}

enum Speech {
    Recording(PathBuf),
    /// Spoken by this TTS engine, in this language. A stand-in is speech
    /// in the session's target language (its only voice): the model then
    /// translates it the other way, which takes about as long, and the
    /// voice says a sentence in its own language.
    Voice { engine: String, lang: Lang, stand_in: bool },
}

impl Plan<'_> {
    fn stand_in(&self) -> bool {
        matches!(self.speech, Speech::Voice { stand_in: true, .. })
    }
}

fn selftest(cfg: &Config, registry: &Registry, args: &SelftestArgs, emit: Emit) -> anyhow::Result<SelftestReport> {
    let mut results: Vec<DirectionResult> = Vec::new();
    let mut plans: Vec<Plan> = Vec::new();
    for s in cfg.sessions.iter().filter(|s| s.enabled) {
        let mut r = DirectionResult {
            session: s.name.clone(),
            direction: s.direction_or_guess(),
            source_lang: s.source_lang.clone(),
            target_lang: s.target_lang.clone(),
            chain: match s.chain() {
                Some(Chain::Ast) => "ast",
                Some(Chain::Cascade) => "cascade",
                Some(Chain::Direct) => "s2s",
                None => "",
            }
            .into(),
            problem: None,
            alone: None,
            together: None,
            heard: String::new(),
            translated: String::new(),
        };
        if s.chain() == Some(Chain::Direct) {
            r.problem = Some("a direct speech-to-speech engine is not measured yet".into());
        } else {
            match bench::engines_of(s) {
                Err(e) => r.problem = Some(format!("{e:#}")),
                Ok((hear_ids, tts_id)) => match test_speech(cfg, s, &tts_id) {
                    Some(speech) => plans.push(Plan { session: s, hear_ids, tts_id, speech }),
                    None => r.problem = Some(format!("no test speech in {}", s.source_lang.as_str())),
                },
            }
        }
        results.push(r);
    }
    if results.is_empty() {
        anyhow::bail!("no enabled session in the config");
    }

    // ---- load every engine once
    let mut set = EngineSet::default();
    for p in &plans {
        let mut wanted = p.hear_ids.clone();
        wanted.push((p.tts_id.clone(), EngineRole::Tts));
        if let Speech::Voice { engine, .. } = &p.speech {
            wanted.push((engine.clone(), EngineRole::Tts));
        }
        for (id, _) in &wanted {
            if !set.contains(id) {
                emit(SelftestEvent::Loading { engine: id.clone() });
            }
        }
        bench::load_engines(cfg, registry, &mut set, &wanted, &mut |_, _, _| {})?;
    }

    // ---- the test speech of each session, at the rate it hears at
    // (a session that fails is reported as not measured; the others go on)
    let mut notes: Vec<String> = Vec::new();
    let mut inputs: Vec<Result<Vec<Input>, String>> = Vec::new();
    for p in &plans {
        let s = p.session;
        let input = || -> anyhow::Result<Input> {
            let rate = hearing_rate(&set, &p.hear_ids)?;
            Ok(match &p.speech {
                Speech::Recording(path) => {
                    let (from, mono) = bench::read_wav(path)?;
                    Input { name: path.display().to_string(), samples: bench::resample(&mono, from, rate) }
                }
                Speech::Voice { engine, lang, .. } => {
                    let tts: Arc<dyn TtsEngine> = set.tts(engine)?;
                    let text = check::test_sentence(lang).unwrap_or(STAND_IN);
                    bench::spoken(&tts, engine, lang, text, s.vad.pre_roll_ms, rate)?
                }
            })
        };
        notes.push(match &p.speech {
            Speech::Recording(path) => format!("{}: recording {}", s.name, path.display()),
            Speech::Voice { engine, lang, stand_in: false } => {
                format!("{}: {} sentence spoken by {engine}", s.name, lang.as_str())
            }
            Speech::Voice { engine, lang, stand_in: true } => format!(
                "{}: {} sentence spoken by {engine}, translated into {} as a stand-in",
                s.name,
                lang.as_str(),
                s.source_lang.as_str()
            ),
        });
        inputs.push(input().map(|i| vec![i]).map_err(|e| format!("{e:#}")));
    }

    // ---- each alone
    let measured: Vec<Result<Vec<Sample>, String>> = plans
        .iter()
        .zip(&inputs)
        .map(|(p, ins)| {
            let ins = ins.as_ref().map_err(Clone::clone)?;
            measure_session(&set, p, ins, args.warmup, args.runs, false, emit).map_err(|e| format!("{e:#}"))
        })
        .collect();
    let alone: Vec<Result<Timing, String>> = measured.iter().map(|r| r.clone().and_then(|s| timing(&s))).collect();
    let texts: Vec<(String, String)> = measured
        .iter()
        .map(|r| {
            let last = r.as_ref().ok().and_then(|s| s.last());
            last.map(|x| (x.transcript.clone(), x.translation.clone())).unwrap_or_default()
        })
        .collect();

    // ---- all at once: the sessions that could be measured alone
    let ok: Vec<usize> = (0..plans.len()).filter(|&i| alone[i].is_ok()).collect();
    let mut together: Vec<Option<Result<Timing, String>>> = vec![None; plans.len()];
    if ok.len() > 1 {
        let barrier = Barrier::new(ok.len());
        let got: Vec<anyhow::Result<Vec<Sample>>> = std::thread::scope(|scope| {
            let handles: Vec<_> = ok
                .iter()
                .map(|&i| {
                    let (set, barrier, p) = (&set, &barrier, &plans[i]);
                    let ins = inputs[i].as_ref().expect("measured alone");
                    scope.spawn(move || {
                        barrier.wait();
                        measure_session(set, p, ins, 0, args.runs, true, emit)
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| Err(anyhow::anyhow!("measuring panicked")))).collect()
        });
        for (&i, r) in ok.iter().zip(got) {
            together[i] = Some(r.map_err(|e| format!("{e:#}")).and_then(|s| timing(&s)));
        }
    }

    // ---- results in config order
    for (i, p) in plans.iter().enumerate() {
        let r = results.iter_mut().find(|r| r.session == p.session.name).expect("planned from results");
        (r.heard, r.translated) = texts[i].clone();
        match &alone[i] {
            Ok(t) => r.alone = Some(t.clone()),
            Err(e) => r.problem = Some(e.clone()),
        }
        match &together[i] {
            Some(Ok(t)) => r.together = Some(t.clone()),
            Some(Err(e)) => {
                r.problem.get_or_insert_with(|| e.clone());
            }
            None => {}
        }
    }
    let packages: Vec<String> = cfg
        .engines
        .values()
        .filter_map(|e| e.params.get("package").and_then(|v| v.as_str()).map(str::to_string))
        .collect();
    let lighter = check::lighter_available(Catalogue::builtin(), &packages);
    Ok(SelftestReport { verdict: verdict(&results, lighter), results, speech: notes.join("; ") })
}

/// Used when a language has no built-in sentence (a recording or a voice
/// still speaks it).
const STAND_IN: &str = "Good afternoon. I would like to talk about the delivery date and the price of the second order.";

fn hearing_rate(set: &EngineSet, hear_ids: &[(String, EngineRole)]) -> anyhow::Result<u32> {
    Ok(match hear_ids {
        [(asr, _), _] => set.asr(asr)?.sample_rate(),
        [(ast, _)] => set.ast(ast)?.sample_rate(),
        _ => unreachable!("one or two engines hear"),
    })
}

/// Where the test speech for `session` comes from (see the module docs).
fn test_speech(cfg: &Config, session: &SessionConfig, own_tts: &str) -> Option<Speech> {
    let lang = &session.source_lang;
    let file = format!("{}.wav", lang.as_str().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase());
    let dirs = std::env::var_os("TOLMACHUK_TEST_SPEECH")
        .map(PathBuf::from)
        .into_iter()
        .chain(std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("test-speech"))));
    for d in dirs {
        if d.join(&file).is_file() {
            return Some(Speech::Recording(d.join(&file)));
        }
    }
    let voice = |engine: String| Speech::Voice { engine, lang: lang.clone(), stand_in: false };
    if let Some(engine) = bench::default_say_engine(cfg, session) {
        return Some(voice(engine));
    }
    // a voice in the config known to speak the language
    let speaks = |e: &tolmachuk_core::config::EngineConfig| match engine_languages(e).speaks {
        LangSet::Only(v) => v.iter().any(|l| l.same_language(lang)),
        _ => false,
    };
    if let Some((id, _)) = cfg.engines.iter().find(|(_, e)| e.role == EngineRole::Tts && speaks(e)) {
        return Some(voice(id.clone()));
    }
    // a stand-in: the session's own voice, in the language it speaks
    let own = cfg.engines.get(own_tts)?;
    match engine_languages(own).speaks {
        LangSet::Only(_) => {
            Some(Speech::Voice { engine: own_tts.to_string(), lang: session.target_lang.clone(), stand_in: true })
        }
        // a voice for any language (stubs): it can say the source sentence
        _ => Some(voice(own_tts.to_string())),
    }
}

/// `warmup` unmeasured and `runs` measured passes over `inputs`.
fn measure_session(
    set: &EngineSet,
    p: &Plan,
    inputs: &[Input],
    warmup: usize,
    runs: usize,
    together: bool,
    emit: Emit,
) -> anyhow::Result<Vec<Sample>> {
    let s = p.session;
    let params = bench::params_of(s);
    // a stand-in is heard in the voice's language and translated back
    let hear_params = if p.stand_in() {
        StreamParams { source_lang: s.target_lang.clone(), target_lang: s.source_lang.clone(), ..params.clone() }
    } else {
        params.clone()
    };
    let (mut hearing, rate): (Hearing, u32) = bench::hearing(set, s, &p.hear_ids, &hear_params, 20, false)?;
    let tts = set.tts(&p.tts_id)?;
    let fixed = p.stand_in().then(|| check::test_sentence(&s.target_lang).unwrap_or(STAND_IN));
    let voice = bench::Voice { tts: &tts, params: &params, text: fixed };
    let runs = runs.max(1);
    let steps = inputs.len() * (warmup + runs);
    let mut step = 0;
    let mut samples = Vec::new();
    for input in inputs {
        for run in 0..warmup + runs {
            step += 1;
            emit(SelftestEvent::Measuring { session: s.name.clone(), together, step, steps });
            let (sample, _) = bench::measure(input, rate, &mut hearing, &voice, &hear_params, s.vad.hangover_ms as f64, false)
                .with_context(|| format!("measuring {}", s.name))?;
            if run >= warmup {
                samples.push(sample);
            }
        }
    }
    Ok(samples)
}

/// The numbers of one session's measured passes, or why they do not count.
fn timing(samples: &[Sample]) -> Result<Timing, String> {
    if samples.is_empty() {
        return Err("nothing was measured".into());
    }
    if samples.iter().any(|s| s.translation.trim().is_empty()) {
        return Err("no translation came out of the test speech".into());
    }
    let median = |f: &dyn Fn(&Sample) -> f64| {
        let mut v: Vec<f64> = samples.iter().map(f).collect();
        v.sort_by(|a, b| a.total_cmp(b));
        bench::percentile(&v, 0.5)
    };
    // compute time of the hearing stage against the speech it heard
    let (compute, audio) = samples.iter().fold((0.0, 0.0), |(c, a), s| {
        let ms = match (&s.ast, &s.cascade) {
            (Some(t), _) => t.ast_rtf * s.audio_ms,
            (None, Some(t)) => t.asr_rtf * s.audio_ms + t.mt_total_ms,
            (None, None) => 0.0,
        };
        (c + ms, a + s.audio_ms)
    });
    let first_piece = |s: &Sample| match (&s.ast, &s.cascade) {
        (Some(t), _) => t.ast_first_piece_ms,
        (None, Some(t)) => t.asr_finalize_ms + t.mt_total_ms,
        (None, None) => 0.0,
    };
    Ok(Timing {
        rtf: compute / f64::max(audio, 1.0),
        end_to_end_ms: median(&|s| s.end_to_end_ms),
        first_piece_ms: median(&first_piece),
        tts_first_audio_ms: median(&|s| s.tts_first_audio_ms),
        tts_rtf: median(&|s| s.tts_rtf),
        phrases: samples.len(),
    })
}

fn print_report(r: &SelftestReport) {
    use tolmachuk_core::check::{Level, Reason, Suggestion};
    println!();
    for d in &r.results {
        println!("{} ({} -> {}, {})", d.session, d.source_lang.as_str(), d.target_lang.as_str(), d.chain);
        if let Some(p) = &d.problem {
            println!("  not measured: {p}");
        }
        if !d.heard.is_empty() || !d.translated.is_empty() {
            println!("  heard:      {}", d.heard);
            println!("  translated: {}", d.translated);
        }
        for (name, t) in [("alone", &d.alone), ("with the others", &d.together)] {
            if let Some(t) = t {
                println!(
                    "  {name:16} real-time factor {:.2}, translated sound {:.1} s after speech ends \
                     (text {:.1} s, voice {:.2} s)",
                    t.rtf,
                    t.end_to_end_ms / 1000.0,
                    t.first_piece_ms / 1000.0,
                    t.tts_first_audio_ms / 1000.0
                );
            }
        }
    }
    if !r.speech.is_empty() {
        println!("test speech: {}", r.speech);
    }
    let v = &r.verdict;
    let level = match v.level {
        Level::Pass => "fast enough",
        Level::Borderline => "borderline",
        Level::Fail => "too slow",
        Level::Unknown => "could not be measured",
    };
    match v.end_to_end_ms {
        Some(ms) if v.level != Level::Unknown => {
            println!("\nverdict: {level}; you hear the translation about {:.1} s after the speaker stops", ms / 1000.0)
        }
        _ => println!("\nverdict: {level}"),
    }
    for reason in &v.reasons {
        match reason {
            Reason::TooSlow { session, rtf, together } => {
                let when = if *together { ", both directions at once" } else { "" };
                println!("  {session}: cannot keep up (real-time factor {rtf:.2}{when}, at least {:.1})", check::RTF_FAIL)
            }
            Reason::Slow { session, rtf, together } => {
                let when = if *together { ", both directions at once" } else { "" };
                println!("  {session}: little headroom (real-time factor {rtf:.2}{when}, aim below {:.1})", check::RTF_PASS)
            }
            Reason::LongDelay { session, end_to_end_ms } => {
                println!("  {session}: the translation comes {:.1} s after speech ends", end_to_end_ms / 1000.0)
            }
            Reason::NotMeasured { session, problem } => println!("  {session}: not measured: {problem}"),
        }
    }
    for s in &v.suggestions {
        match s {
            Suggestion::OneDirection { session } => println!("  try: translate one direction only ({session})"),
            Suggestion::OneAtATime => println!("  try: translate one direction at a time (each is fast enough on its own)"),
            Suggestion::CloseOtherPrograms => println!("  try: close other programs"),
            Suggestion::LighterModels => println!("  try: a lighter model set"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::check::Level;

    const ENGINES: &str = r#"
[engines.ast]
role = "ast"
kind = "stub"

[engines.asr]
role = "asr"
kind = "stub"

[engines.mt]
role = "mt"
kind = "stub"

[engines.s2s]
role = "s2s"
kind = "stub"

[engines.tts_en]
role = "tts"
kind = "stub"

[engines.tts_ru]
role = "tts"
kind = "stub"

[engines.only_en]
role = "tts"
kind = "stub"
languages = ["en"]
"#;

    fn session(name: &str, dir: &str, from: &str, to: &str, engines: &str) -> String {
        format!(
            "\n[[sessions]]\nname = \"{name}\"\ndirection = \"{dir}\"\nsource_lang = \"{from}\"\n\
             target_lang = \"{to}\"\ninput = {{ kind = \"null\" }}\noutput = {{ kind = \"null\" }}\n{engines}\n"
        )
    }

    fn check(sessions: &[String]) -> SelftestReport {
        let cfg = Config::from_toml_str(&format!("{ENGINES}{}", sessions.concat())).unwrap();
        let events = Mutex::new(Vec::new());
        let emit = |e: SelftestEvent| events.lock().push(e);
        let args = SelftestArgs { json: true, runs: 2, warmup: 1 };
        let report = selftest(&cfg, &crate::registry(), &args, &emit).unwrap();
        let events = events.into_inner();
        assert!(matches!(events.first(), Some(SelftestEvent::Loading { .. })), "{events:?}");
        report
    }

    #[test]
    fn both_directions_alone_and_together() {
        let r = check(&[
            session("me-to-them", "outgoing", "ru", "en", "ast = \"ast\"\ntts = \"tts_en\""),
            session("them-to-me", "incoming", "en", "ru", "ast = \"ast\"\ntts = \"tts_ru\""),
        ]);
        assert_eq!(r.verdict.level, Level::Pass, "{r:?}");
        for d in &r.results {
            assert_eq!(d.problem, None);
            assert!(!d.heard.is_empty() && d.translated.starts_with('['), "{d:?}");
            let (alone, together) = (d.alone.as_ref().unwrap(), d.together.as_ref().unwrap());
            assert_eq!((alone.phrases, together.phrases), (2, 2));
            // the VAD's silence wait is part of the delay
            assert!(alone.end_to_end_ms >= 450.0, "{alone:?}");
        }
        // each heard a sentence in its own language, said by the other's voice
        assert!(r.speech.contains("me-to-them: ru sentence spoken by tts_ru"), "{}", r.speech);
        assert!(r.speech.contains("them-to-me: en sentence spoken by tts_en"), "{}", r.speech);
    }

    #[test]
    fn one_cascade_direction() {
        let r = check(&[session("me-to-them", "outgoing", "ru", "en", "asr = \"asr\"\nmt = \"mt\"\ntts = \"tts_en\"")]);
        assert_eq!(r.verdict.level, Level::Pass, "{r:?}");
        let d = &r.results[0];
        assert_eq!(d.chain, "cascade");
        assert!(d.alone.is_some() && d.together.is_none());
    }

    #[test]
    fn direct_speech_is_not_measured() {
        let r = check(&[
            session("me-to-them", "outgoing", "ru", "en", "ast = \"ast\"\ntts = \"tts_en\""),
            session("them-to-me", "incoming", "en", "ru", "s2s = \"s2s\""),
        ]);
        assert_eq!(r.verdict.level, Level::Unknown, "never a pass: {r:?}");
        assert!(r.results[1].problem.as_deref().unwrap().contains("not measured"));
        // the other is measured, alone only
        assert!(r.results[0].alone.is_some() && r.results[0].together.is_none());
    }

    #[test]
    fn one_direction_with_a_stand_in() {
        // a mine-only set: its only voice speaks the target language
        let r = check(&[session("me-to-them", "outgoing", "ru", "en", "ast = \"ast\"\ntts = \"only_en\"")]);
        assert_eq!(r.verdict.level, Level::Pass, "{r:?}");
        let d = &r.results[0];
        assert!(d.alone.is_some() && d.problem.is_none(), "{d:?}");
        // heard in English, translated the other way
        assert!(d.translated.starts_with("[ru]"), "{d:?}");
        assert!(r.speech.contains("en sentence spoken by only_en, translated into ru as a stand-in"), "{}", r.speech);
    }

    #[test]
    fn an_empty_translation_does_not_count() {
        let ok = Sample { audio_ms: 4_000.0, end_to_end_ms: 2_000.0, translation: "Hello".into(), ..Sample::default() };
        assert!(timing(&[ok.clone(), ok.clone()]).is_ok());
        let empty = Sample { translation: " ".into(), ..ok.clone() };
        assert_eq!(timing(&[ok, empty]).unwrap_err(), "no translation came out of the test speech");
        assert!(timing(&[]).is_err());
    }
}
