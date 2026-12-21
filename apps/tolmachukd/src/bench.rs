//! `tolmachukd bench`: measure how fast the engines of one session are on this
//! computer, without audio devices.
//!
//! For each input utterance (a WAV file, or a phrase spoken by a TTS engine),
//! a cascade session (ASR → MT → TTS) is measured in three steps:
//!
//! 1. **ASR**: the audio is fed in 20 ms chunks as fast as possible. We record
//!    the real-time factor (compute time / audio time; must stay well below 1
//!    for live use), where in the audio the first partial text appeared, and
//!    the *finalize* time: how long `end_utterance` takes once speech stopped.
//! 2. **MT**: the final transcript is translated; time to the first sentence
//!    and to the whole translation.
//! 3. **TTS**: the translation is synthesized; time to the first audio block
//!    and the real-time factor.
//!
//! A speech → translated text session (`ast` + TTS) hears the whole utterance
//! in one call, as it does live once the VAD has found its end. We record when
//! the source text first appeared, when the translation began, when its first
//! piece was ready for early speech (the session's `early_speech` settings),
//! the whole call, and its real-time factor. TTS then speaks that first piece
//! and the rest.
//!
//! With `--vad`, the session's VAD first cuts each input as it would live (a
//! long sentence becomes several utterances), and the pieces are heard one by
//! one. The text is all of them joined; the times are the last piece's, which
//! is what is left once the speaker stops (live, the earlier pieces are
//! translated while they still speak).
//!
//! The *end-to-end* estimate is the delay from the moment the speaker stops
//! to the first translated sound: VAD silence wait (`hangover_ms`) + the time
//! until the text TTS starts with is ready (cascade: ASR finalize + the whole
//! MT; `ast`: the first piece) + TTS first audio. Audio-device buffering (tens
//! of ms) is not included.

use anyhow::{anyhow, bail, Context};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tolmachuk_core::audio::LinearResampler;
use tolmachuk_core::config::{Chain, Config, EngineRole, SessionConfig};
use tolmachuk_core::engine::{AsrEngine, AstSession, StreamParams, Translator, TtsEngine};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::registry::{EngineSet, Registry};
use tolmachuk_core::vad::{VadConfig, VadEvent, VadSegmenter};

pub struct BenchArgs {
    pub session: Option<String>,
    pub wav: Vec<PathBuf>,
    pub say: Vec<String>,
    pub say_engine: Option<String>,
    pub runs: usize,
    pub warmup: usize,
    pub chunk_ms: u32,
    pub save_dir: Option<PathBuf>,
    pub json: bool,
    /// Cut inputs with the session's VAD first (`ast` sessions).
    pub vad: bool,
}

/// One measured pass over one input.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct Sample {
    pub(crate) input: String,
    pub(crate) audio_ms: f64,
    #[serde(flatten)]
    pub(crate) cascade: Option<CascadeTimes>,
    #[serde(flatten)]
    pub(crate) ast: Option<AstTimes>,
    pub(crate) tts_first_audio_ms: f64,
    pub(crate) tts_total_ms: f64,
    pub(crate) tts_rtf: f64,
    pub(crate) end_to_end_ms: f64,
    pub(crate) transcript: String,
    pub(crate) translation: String,
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct CascadeTimes {
    pub(crate) asr_rtf: f64,
    pub(crate) asr_first_partial_audio_ms: Option<f64>,
    pub(crate) asr_finalize_ms: f64,
    pub(crate) mt_first_ms: f64,
    pub(crate) mt_total_ms: f64,
}

/// Times of one `ast` call, from its start: the end of speech.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub(crate) struct AstTimes {
    /// The source text first appeared.
    pub(crate) ast_source_first_ms: Option<f64>,
    /// The translation began (the pipeline's `ast_first`).
    pub(crate) ast_first_ms: Option<f64>,
    /// The first piece early speech hands to TTS was complete (the whole
    /// translation, if no piece was complete before the end).
    pub(crate) ast_first_piece_ms: f64,
    /// The whole call.
    pub(crate) ast_total_ms: f64,
    /// All calls for this input against its length.
    pub(crate) ast_rtf: f64,
    /// Utterances the VAD cut the input into (1 without `--vad`).
    pub(crate) ast_pieces: usize,
}

pub(crate) struct Input {
    pub(crate) name: String,
    /// Mono audio at the rate the session hears at.
    pub(crate) samples: Vec<f32>,
}

/// What turns speech into translated text.
pub(crate) enum Hearing {
    Cascade { asr: Arc<dyn AsrEngine>, mt: Arc<dyn Translator>, chunk_ms: u32 },
    /// One session for every input, as a live session translates every
    /// utterance with one.
    Ast { session: Box<dyn AstSession>, min_words: usize, first_max_words: usize, vad: Option<VadConfig> },
}

/// What `Hearing` gives TTS.
struct Heard {
    cascade: Option<CascadeTimes>,
    ast: Option<AstTimes>,
    transcript: String,
    translation: String,
    /// The text TTS starts with, and how long after the end of speech it was
    /// ready; then the rest it speaks (with `--vad`, of the last piece only).
    first_piece: String,
    first_piece_ms: f64,
    rest: String,
}

pub fn run(cfg: &Config, registry: &Registry, args: BenchArgs) -> anyhow::Result<()> {
    if args.wav.is_empty() && args.say.is_empty() {
        bail!(
            "nothing to measure: pass --wav FILE (speech in the session's source language) \
             and/or --say \"a phrase\" (spoken by a TTS engine first)"
        );
    }
    let session = pick_session(cfg, args.session.as_deref())?;
    if args.vad && session.chain() != Some(Chain::Ast) {
        bail!("--vad is for speech→translated text sessions; a cascade's streaming ASR already hears in pieces");
    }
    let (hear_ids, tts_id) = engines_of(session)?;

    let say_engine = if args.say.is_empty() {
        None
    } else {
        Some(match &args.say_engine {
            Some(id) => id.clone(),
            None => default_say_engine(cfg, session).ok_or_else(|| {
                anyhow!(
                    "--say needs a TTS engine that speaks {:?}; pass --say-engine ID",
                    session.source_lang.as_str()
                )
            })?,
        })
    };

    let mut set = EngineSet::default();
    let mut wanted = hear_ids.clone();
    wanted.push((tts_id.clone(), EngineRole::Tts));
    if let Some(s) = &say_engine {
        wanted.push((s.clone(), EngineRole::Tts));
    }
    load_engines(cfg, registry, &mut set, &wanted, &mut |id, kind, took| {
        eprintln!("loaded {id:<14} ({kind}) in {} ms", took.as_millis());
    })?;
    let tts = set.tts(&tts_id)?;
    let params = params_of(session);
    let (mut hearing, rate) = hearing(&set, session, &hear_ids, &params, args.chunk_ms, args.vad)?;

    // ---- inputs, resampled to the rate the session hears at
    let mut inputs = Vec::new();
    for path in &args.wav {
        let (from, mono) = read_wav(path)?;
        inputs.push(Input { name: path.display().to_string(), samples: resample(&mono, from, rate) });
    }
    if let Some(say_id) = &say_engine {
        let say_tts = set.tts(say_id)?;
        for text in &args.say {
            let input = spoken(&say_tts, say_id, &session.source_lang, text, session.vad.pre_roll_ms, rate)?;
            inputs.push(input);
        }
    }

    let hangover_ms = session.vad.hangover_ms as f64;
    let engines: Vec<String> = hear_ids
        .iter()
        .map(|(id, role)| format!("{}={id}", role.as_str()))
        .chain([format!("tts={tts_id}")])
        .collect();
    eprintln!(
        "session {:?}: {} -> {}, {}, {} input(s), {} warm-up + {} run(s)",
        session.name,
        session.source_lang.as_str(),
        session.target_lang.as_str(),
        engines.join(" "),
        inputs.len(),
        args.warmup,
        args.runs
    );

    let mut samples = Vec::new();
    for input in &inputs {
        for run in 0..args.warmup + args.runs.max(1) {
            let keep_audio = run == args.warmup && args.save_dir.is_some();
            let (sample, audio) = measure(input, rate, &mut hearing, &Voice { tts: &tts, params: &params, text: None }, &params, hangover_ms, keep_audio)?;
            if run == args.warmup {
                if !args.json {
                    println!("\n{}", input.name);
                    println!("  heard:      {}", sample.transcript);
                    println!("  translated: {}", sample.translation);
                }
                if let (Some(dir), Some(audio)) = (&args.save_dir, audio) {
                    std::fs::create_dir_all(dir)?;
                    let file = dir.join(format!("bench-{}.wav", samples.len() / args.runs.max(1) + 1));
                    write_wav(&file, tts.sample_rate(), &audio)?;
                    if !args.json {
                        println!("  saved:      {}", file.display());
                    }
                }
            }
            if run >= args.warmup {
                samples.push(sample);
            }
        }
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&samples)?);
    } else {
        print_table(&samples, hangover_ms);
    }
    Ok(())
}

/// What hears in `session` (ASR and MT, or AST) and its TTS: the engines
/// bench and selftest measure.
pub(crate) fn engines_of(session: &SessionConfig) -> anyhow::Result<(Vec<(String, EngineRole)>, String)> {
    Ok(match (session.chain(), &session.asr, &session.mt, &session.ast, &session.tts) {
        (Some(Chain::Cascade), Some(a), Some(m), _, Some(t)) => {
            (vec![(a.clone(), EngineRole::Asr), (m.clone(), EngineRole::Mt)], t.clone())
        }
        (Some(Chain::Ast), _, _, Some(a), Some(t)) => (vec![(a.clone(), EngineRole::Ast)], t.clone()),
        _ => bail!(
            "session {:?} is neither ASR→MT→TTS nor speech→translated text→TTS; bench measures those",
            session.name
        ),
    })
}

/// Loads each of `wanted` into `set` once; `loaded(id, kind, time)` after each.
pub(crate) fn load_engines(
    cfg: &Config,
    registry: &Registry,
    set: &mut EngineSet,
    wanted: &[(String, EngineRole)],
    loaded: &mut dyn FnMut(&str, &str, Duration),
) -> anyhow::Result<()> {
    for (id, role) in wanted {
        if set.contains(id) {
            continue;
        }
        let ecfg = cfg.engines.get(id).with_context(|| format!("no engine {id:?} in config"))?;
        if ecfg.role != *role {
            bail!("engine {id:?} is {}, expected {}", ecfg.role.as_str(), role.as_str());
        }
        let t0 = Instant::now();
        let h = registry.build(id, ecfg)?;
        loaded(id, &ecfg.kind, t0.elapsed());
        set.insert(id.clone(), h);
    }
    Ok(())
}

pub(crate) fn params_of(session: &SessionConfig) -> StreamParams {
    StreamParams {
        voice: session.voice.clone(),
        ..StreamParams::new(session.name.clone(), session.source_lang.clone(), session.target_lang.clone())
    }
}

/// The hearing stage of `session` from engines loaded in `set`, and the
/// sample rate it hears at. An `ast` session opens its own engine session.
pub(crate) fn hearing(
    set: &EngineSet,
    session: &SessionConfig,
    hear_ids: &[(String, EngineRole)],
    params: &StreamParams,
    chunk_ms: u32,
    vad: bool,
) -> anyhow::Result<(Hearing, u32)> {
    Ok(match hear_ids {
        [(asr, _), (mt, _)] => {
            let asr = set.asr(asr)?;
            let rate = asr.sample_rate();
            (Hearing::Cascade { asr, mt: set.mt(mt)?, chunk_ms }, rate)
        }
        [(ast, _)] => {
            let ast = set.ast(ast)?;
            let early = &session.early_speech;
            let hearing = Hearing::Ast {
                session: ast.start_session(params)?,
                min_words: early.min_words as usize,
                first_max_words: early.first_max_words as usize,
                vad: vad.then(|| session.vad.clone()),
            };
            (hearing, ast.sample_rate())
        }
        _ => unreachable!("one or two engines hear"),
    })
}

/// `text` spoken in `lang` by `tts` (engine `id`), after `pre_roll_ms` of
/// silence (as the VAD's pre-roll gives the engine), at `rate`.
pub(crate) fn spoken(
    tts: &Arc<dyn TtsEngine>,
    id: &str,
    lang: &Lang,
    text: &str,
    pre_roll_ms: u32,
    rate: u32,
) -> anyhow::Result<Input> {
    let params = StreamParams::new("bench-say", lang.clone(), lang.clone());
    let mut s = tts.start_session(&params)?;
    let mut audio = Vec::new();
    s.synthesize(text, &mut |b| {
        audio.extend_from_slice(b);
        Ok(())
    })?;
    if audio.is_empty() {
        bail!("{id:?} produced no audio for {text:?}");
    }
    let lead = tts.sample_rate() as usize * pre_roll_ms as usize / 1000;
    let mut samples = vec![0.0; lead];
    samples.extend(audio);
    Ok(Input { name: format!("say: {text}"), samples: resample(&samples, tts.sample_rate(), rate) })
}

pub(crate) fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// What speaks the translation: the engine and its session's parameters.
/// `text`, when set, is spoken instead of the translation (selftest's
/// stand-in speech, whose translation is not in the voice's language).
pub(crate) struct Voice<'a> {
    pub(crate) tts: &'a Arc<dyn TtsEngine>,
    pub(crate) params: &'a StreamParams,
    pub(crate) text: Option<&'a str>,
}

/// One pass: `hearing` (with `params`) hears `input`, then `voice` speaks.
pub(crate) fn measure(
    input: &Input,
    rate: u32,
    hearing: &mut Hearing,
    voice: &Voice,
    params: &StreamParams,
    hangover_ms: f64,
    keep_audio: bool,
) -> anyhow::Result<(Sample, Option<Vec<f32>>)> {
    let tts = voice.tts;
    let audio_ms = input.samples.len() as f64 * 1000.0 / rate as f64;
    let heard = match hearing {
        Hearing::Cascade { asr, mt, chunk_ms } => hear_cascade(input, asr, mt, params, *chunk_ms)?,
        Hearing::Ast { session, min_words, first_max_words, vad } => {
            let pieces = match vad {
                Some(cfg) => vad_pieces(&input.samples, cfg, rate),
                None => vec![input.samples.clone()],
            };
            hear_ast(&pieces, session.as_mut(), *min_words, *first_max_words, audio_ms)?
        }
    };

    // ---- TTS: the first piece, then the rest
    let mut tts_session = tts.start_session(voice.params)?;
    let mut tts_first = None;
    let mut out_samples = 0usize;
    let mut kept = keep_audio.then(Vec::new);
    let t0 = Instant::now();
    let texts = match voice.text {
        Some(t) => [t.trim(), ""],
        None => [heard.first_piece.trim(), heard.rest.trim()],
    };
    for text in texts {
        if text.is_empty() {
            continue;
        }
        tts_session.synthesize(text, &mut |b| {
            tts_first.get_or_insert_with(|| t0.elapsed());
            out_samples += b.len();
            if let Some(k) = kept.as_mut() {
                k.extend_from_slice(b);
            }
            Ok(())
        })?;
    }
    let tts_total = t0.elapsed();
    let tts_audio_ms = out_samples as f64 * 1000.0 / tts.sample_rate() as f64;
    let tts_first_ms = ms(tts_first.unwrap_or(tts_total));
    let sample = Sample {
        input: input.name.clone(),
        audio_ms,
        cascade: heard.cascade,
        ast: heard.ast,
        tts_first_audio_ms: tts_first_ms,
        tts_total_ms: ms(tts_total),
        tts_rtf: if tts_audio_ms > 0.0 { ms(tts_total) / tts_audio_ms } else { 0.0 },
        end_to_end_ms: hangover_ms + heard.first_piece_ms + tts_first_ms,
        transcript: heard.transcript,
        translation: heard.translation,
    };
    Ok((sample, kept))
}

fn hear_cascade(
    input: &Input,
    asr: &Arc<dyn AsrEngine>,
    mt: &Arc<dyn Translator>,
    params: &StreamParams,
    chunk_ms: u32,
) -> anyhow::Result<Heard> {
    let rate = asr.sample_rate() as f64;
    let chunk = ((rate * chunk_ms.max(1) as f64 / 1000.0) as usize).max(1);
    let audio_ms = input.samples.len() as f64 * 1000.0 / rate;

    // ---- ASR
    let mut stream = asr.start_stream(params)?;
    let mut compute = Duration::ZERO;
    let mut first_partial = None;
    let mut finals: Vec<String> = Vec::new();
    for (i, block) in input.samples.chunks(chunk).enumerate() {
        let t0 = Instant::now();
        let out = stream.push_audio(block)?;
        compute += t0.elapsed();
        for t in out {
            if first_partial.is_none() && !t.text.is_empty() {
                first_partial = Some(((i + 1) * chunk) as f64 * 1000.0 / rate);
            }
            if t.is_final && !t.text.is_empty() {
                finals.push(t.text);
            }
        }
    }
    let t0 = Instant::now();
    for t in stream.end_utterance()? {
        if t.is_final && !t.text.is_empty() {
            finals.push(t.text);
        }
    }
    let finalize = t0.elapsed();
    compute += finalize;
    let transcript = finals.join(" ");

    // ---- MT
    let mut mt_session = mt.start_session(params)?;
    let t0 = Instant::now();
    let mut mt_first = None;
    let translation = if transcript.is_empty() {
        String::new()
    } else {
        mt_session.translate(&transcript, &mut |_| {
            mt_first.get_or_insert_with(|| t0.elapsed());
        })?
    };
    let mt_total = t0.elapsed();

    Ok(Heard {
        cascade: Some(CascadeTimes {
            asr_rtf: ms(compute) / audio_ms.max(1.0),
            asr_first_partial_audio_ms: first_partial,
            asr_finalize_ms: ms(finalize),
            mt_first_ms: ms(mt_first.unwrap_or(mt_total)),
            mt_total_ms: ms(mt_total),
        }),
        ast: None,
        transcript,
        first_piece: translation.clone(),
        translation,
        first_piece_ms: ms(finalize) + ms(mt_total),
        rest: String::new(),
    })
}

/// The utterances the session's VAD cuts `samples` into, as it does live.
fn vad_pieces(samples: &[f32], cfg: &VadConfig, rate: u32) -> Vec<Vec<f32>> {
    let mut vad = VadSegmenter::new(cfg.clone(), rate);
    let mut events = Vec::new();
    vad.push(samples, &mut events);
    vad.flush(&mut events);
    let mut pieces = Vec::new();
    let mut current: Option<Vec<f32>> = None;
    for e in events {
        match e {
            VadEvent::SpeechStart => current = Some(Vec::new()),
            VadEvent::Audio(a) => current.get_or_insert_with(Vec::new).extend(a),
            VadEvent::SpeechEnd { .. } => pieces.extend(current.take()),
        }
    }
    pieces.extend(current);
    pieces.retain(|p| !p.is_empty());
    pieces
}

/// Hears `pieces` one after the other. Times are the last piece's.
fn hear_ast(
    pieces: &[Vec<f32>],
    session: &mut dyn AstSession,
    min_words: usize,
    first_max_words: usize,
    audio_ms: f64,
) -> anyhow::Result<Heard> {
    let (mut sources, mut translations) = (Vec::new(), Vec::new());
    let mut compute = Duration::ZERO;
    let mut times = AstTimes::default();
    let (mut first_piece, mut rest) = (String::new(), String::new());
    for audio in pieces {
        let mut source_first = None;
        let mut first = None;
        let mut piece: Option<(Duration, String)> = None;
        let t0 = Instant::now();
        let result = session.translate(audio, &mut |p| {
            if source_first.is_none() && !p.source.trim().is_empty() {
                source_first = Some(t0.elapsed());
            }
            if !p.translation.is_empty() {
                first.get_or_insert_with(|| t0.elapsed());
                if piece.is_none() {
                    // the same cut the pipeline's early speech makes
                    if let Some(n) = tolmachuk_core::text::early_chunk(&p.translation, min_words, first_max_words) {
                        piece = Some((t0.elapsed(), p.translation[..n].to_string()));
                    }
                }
            }
            ControlFlow::Continue(())
        })?;
        let total = t0.elapsed();
        compute += total;
        let (piece_at, piece_text) = piece.unwrap_or_else(|| (total, result.translation.clone()));
        times = AstTimes {
            ast_source_first_ms: source_first.map(ms),
            ast_first_ms: first.map(ms),
            ast_first_piece_ms: ms(piece_at),
            ast_total_ms: ms(total),
            ..AstTimes::default()
        };
        // (if the translation changed after the piece, only the timing matters here)
        rest = result.translation.strip_prefix(piece_text.as_str()).unwrap_or_default().to_string();
        first_piece = piece_text;
        sources.push(result.source);
        translations.push(result.translation);
    }
    let join = |v: Vec<String>| v.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ");
    let first_piece_ms = times.ast_first_piece_ms;
    Ok(Heard {
        cascade: None,
        ast: Some(AstTimes { ast_rtf: ms(compute) / audio_ms.max(1.0), ast_pieces: pieces.len(), ..times }),
        transcript: join(sources),
        translation: join(translations),
        first_piece,
        first_piece_ms,
        rest,
    })
}

fn print_table(samples: &[Sample], hangover_ms: f64) {
    type Col = (&'static str, fn(&Sample) -> Option<f64>, &'static str);
    let cascade: [Col; 5] = [
        ("ASR real-time factor", |s| s.cascade.as_ref().map(|c| c.asr_rtf), "x"),
        ("ASR first text at (audio)", |s| s.cascade.as_ref().and_then(|c| c.asr_first_partial_audio_ms), "ms"),
        ("ASR finalize after speech", |s| s.cascade.as_ref().map(|c| c.asr_finalize_ms), "ms"),
        ("MT first sentence", |s| s.cascade.as_ref().map(|c| c.mt_first_ms), "ms"),
        ("MT whole utterance", |s| s.cascade.as_ref().map(|c| c.mt_total_ms), "ms"),
    ];
    let ast: [Col; 5] = [
        ("AST source text first", |s| s.ast.as_ref().and_then(|a| a.ast_source_first_ms), "ms"),
        ("AST translation first", |s| s.ast.as_ref().and_then(|a| a.ast_first_ms), "ms"),
        ("AST first piece for TTS", |s| s.ast.as_ref().map(|a| a.ast_first_piece_ms), "ms"),
        ("AST whole utterance", |s| s.ast.as_ref().map(|a| a.ast_total_ms), "ms"),
        ("AST real-time factor", |s| s.ast.as_ref().map(|a| a.ast_rtf), "x"),
    ];
    let tts: [Col; 4] = [
        ("TTS first audio", |s| Some(s.tts_first_audio_ms), "ms"),
        ("TTS real-time factor", |s| Some(s.tts_rtf), "x"),
        ("TTS whole utterance", |s| Some(s.tts_total_ms), "ms"),
        ("END-TO-END (speech stop -> sound)", |s| Some(s.end_to_end_ms), "ms"),
    ];
    let is_ast = samples.first().is_some_and(|s| s.ast.is_some());
    let hear: &[Col] = if is_ast { &ast } else { &cascade };
    println!("\n{:<36} {:>10} {:>10} {:>10}", "", "median", "p90", "max");
    for (name, f, unit) in hear.iter().chain(&tts) {
        let mut v: Vec<f64> = samples.iter().filter_map(f).collect();
        if v.is_empty() {
            println!("{name:<36} {:>10}", "-");
            continue;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        let fmt = |x: f64| if *unit == "x" { format!("{x:.2}x") } else { format!("{x:.0} ms") };
        println!("{name:<36} {:>10} {:>10} {:>10}", fmt(percentile(&v, 0.5)), fmt(percentile(&v, 0.9)), fmt(*v.last().unwrap()));
    }
    if is_ast {
        let (time, audio) = samples
            .iter()
            .filter_map(|s| s.ast.as_ref().map(|a| (a.ast_total_ms, s.audio_ms)))
            .fold((0.0, 0.0), |(t, a), (st, sa)| (t + st, a + sa));
        println!(
            "\nAST times count from the end of speech: the engine hears the whole utterance then.\n\
             All inputs: {:.1} s of AST for {:.1} s of speech (real-time factor {:.2}).\n\
             End-to-end = VAD silence wait {hangover_ms:.0} ms + AST first piece + TTS first audio. Live, TTS\n\
             speaks that piece while the rest is generated; here they run one after the other.\n\
             To compare with a cascade's end-to-end, take AST whole utterance instead of the first piece.",
            time / 1000.0,
            audio / 1000.0,
            time / audio.max(1.0)
        );
    } else {
        println!("\nEnd-to-end = VAD silence wait {hangover_ms:.0} ms + ASR finalize + MT + TTS first audio.");
    }
    println!("A real-time factor below 1.0 keeps up with live speech; aim for 0.3 or less.");
}

pub(crate) fn percentile(sorted: &[f64], q: f64) -> f64 {
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn pick_session<'a>(cfg: &'a Config, name: Option<&str>) -> anyhow::Result<&'a SessionConfig> {
    match name {
        Some(n) => cfg.sessions.iter().find(|s| s.name == n).with_context(|| format!("no session {n:?} in config")),
        None => cfg
            .sessions
            .iter()
            .find(|s| s.enabled && matches!(s.chain(), Some(Chain::Cascade | Chain::Ast)))
            .context("no enabled ASR→MT→TTS or speech→translated text→TTS session in config; pass --session"),
    }
}

/// A TTS engine of another session that speaks this session's source language.
pub(crate) fn default_say_engine(cfg: &Config, session: &SessionConfig) -> Option<String> {
    let base = |l: &Lang| l.as_str().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    cfg.sessions
        .iter()
        .find(|s| s.name != session.name && base(&s.target_lang) == base(&session.source_lang) && s.tts.is_some())
        .and_then(|s| s.tts.clone())
}

pub(crate) fn read_wav(path: &Path) -> anyhow::Result<(u32, Vec<f32>)> {
    let mut r = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = r.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let mut mono = Vec::with_capacity(interleaved.len() / spec.channels.max(1) as usize);
    tolmachuk_core::audio::downmix_to_mono(&interleaved, spec.channels as usize, &mut mono);
    Ok((spec.sample_rate, mono))
}

fn write_wav(path: &Path, rate: u32, samples: &[f32]) -> anyhow::Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).with_context(|| format!("creating {}", path.display()))?;
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

pub(crate) fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len() * to as usize / from.max(1) as usize + 1);
    LinearResampler::new(from, to).process(samples, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_runs_on_stub_engines() {
        let cfg: Config = toml::from_str(tolmachuk_core::config::EXAMPLE_TOML).unwrap();
        let reg = Registry::with_builtin();
        let dir = std::env::temp_dir().join(format!("tolmachuk-bench-{}", std::process::id()));
        let wav = dir.join("in.wav");
        std::fs::create_dir_all(&dir).unwrap();
        let tone: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        write_wav(&wav, 16000, &tone).unwrap();
        // Only stub engines are compiled into the test registry, so point the
        // first session at them.
        let mut cfg = cfg;
        let s = &mut cfg.sessions[0];
        s.asr = Some("asr_stub".into());
        s.mt = Some("mt_stub".into());
        s.tts = Some("tts_stub".into());
        s.s2s = None;
        let name = s.name.clone();
        let args = BenchArgs {
            session: Some(name),
            wav: vec![wav],
            say: vec![],
            say_engine: None,
            runs: 2,
            warmup: 1,
            chunk_ms: 20,
            save_dir: Some(dir.clone()),
            json: true,
            vad: false,
        };
        run(&cfg, &reg, args).unwrap();
        assert!(dir.join("bench-1.wav").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bench_measures_the_ast_path() {
        let mut cfg: Config = toml::from_str(tolmachuk_core::config::EXAMPLE_TOML).unwrap();
        cfg.engines.insert("ast_stub".into(), toml::from_str("role = 'ast'\nkind = 'stub'").unwrap());
        let s = &mut cfg.sessions[0];
        (s.asr, s.mt, s.s2s) = (None, None, None);
        s.ast = Some("ast_stub".into());
        s.tts = Some("tts_stub".into());
        let name = s.name.clone();
        assert_eq!(pick_session(&cfg, None).unwrap().name, name, "an ast session is picked by default");
        let mut set = EngineSet::default();
        set.insert("ast_stub".to_string(), Registry::with_builtin().build("ast_stub", &cfg.engines["ast_stub"]).unwrap());
        let params = StreamParams::new("t", "ru", "en");
        let session = set.ast("ast_stub").unwrap().start_session(&params).unwrap();
        let mut hearing = Hearing::Ast { session, min_words: 3, first_max_words: 2, vad: None };
        let input = Input { name: "tone".into(), samples: vec![0.1; 16000] };
        let tts: Arc<dyn TtsEngine> = Arc::new(tolmachuk_core::stub::StubTts::new(16000));
        let (sample, _) = measure(&input, 16000, &mut hearing, &Voice { tts: &tts, params: &params, text: None }, &params, 450.0, false).unwrap();
        let a = sample.ast.as_ref().expect("ast times");
        assert!(sample.cascade.is_none());
        assert!(!sample.translation.is_empty(), "{sample:?}");
        assert!(a.ast_first_ms.is_some() && a.ast_first_piece_ms <= a.ast_total_ms, "{a:?}");
        assert!((sample.audio_ms - 1000.0).abs() < 1.0);
        assert_eq!(sample.end_to_end_ms, 450.0 + a.ast_first_piece_ms + sample.tts_first_audio_ms);
        // the cascade's JSON keeps its shape; the ast's has its own fields
        let json = serde_json::to_value(&sample).unwrap();
        assert!(json.get("ast_total_ms").is_some() && json.get("asr_rtf").is_none(), "{json}");
        assert_eq!(a.ast_pieces, 1);

        // --vad: three bursts of "speech" are heard as three utterances, joined
        let speech = tolmachuk_core::testing::speech_like_signal(16000, 3);
        assert_eq!(vad_pieces(&speech, &VadConfig::default(), 16000).len(), 3);
        let session = set.ast("ast_stub").unwrap().start_session(&params).unwrap();
        let mut hearing = Hearing::Ast { session, min_words: 3, first_max_words: 2, vad: Some(VadConfig::default()) };
        let input = Input { name: "bursts".into(), samples: speech };
        let (sample, _) = measure(&input, 16000, &mut hearing, &Voice { tts: &tts, params: &params, text: None }, &params, 450.0, false).unwrap();
        let a = sample.ast.as_ref().expect("ast times");
        assert_eq!(a.ast_pieces, 3, "{sample:?}");
        assert!(sample.translation.matches("[en]").count() >= 2, "the pieces' translations are joined: {sample:?}");
    }

    /// The real-model example config parses, validates and only names engine
    /// kinds this build provides.
    #[test]
    fn models_example_config_is_valid() {
        let cfg: Config = toml::from_str(include_str!("../../../config/models.example.toml")).unwrap();
        cfg.validate().unwrap();
        let reg = crate::registry();
        for (id, e) in &cfg.engines {
            let kinds = reg.kinds(e.role);
            let optional = matches!(e.kind.as_str(), "sherpa_online" | "sherpa_offline" | "sherpa_tts" | "ct2");
            assert!(kinds.contains(&e.kind) || optional, "engine {id}: kind {} not built", e.kind);
        }
        // With the default features every engine resolves.
        #[cfg(all(feature = "sherpa", feature = "ct2"))]
        for (id, e) in &cfg.engines {
            assert!(reg.kinds(e.role).contains(&e.kind), "engine {id}: kind {}", e.kind);
            // Models are not downloaded here: loading must say how to get them.
            if !crate::bench::tests::models_present() {
                let err = format!("{:#}", reg.build(id, e).err().expect("models are missing"));
                assert!(err.contains("download-models.sh"), "engine {id}: {err}");
            }
        }
    }

    fn models_present() -> bool {
        tolmachuk_core::registry::expand_tilde("~/.local/share/tolmachuk/models").exists()
    }

    #[test]
    fn percentiles() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(percentile(&v, 0.5), 6.0);
        assert_eq!(percentile(&v, 0.9), 9.0);
        assert_eq!(percentile(&[3.0], 0.9), 3.0);
    }
}
