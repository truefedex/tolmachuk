//! The streaming pipeline that runs one translation *session*
//! (one direction of one conversation).
//!
//! ```text
//!  AudioInput ─► capture ─► asr ─► mt ─► tts ─► playback ─► AudioOutput
//!               (resample,   │      │      │    (resample)
//!                VAD)        └──────┴──────┴──► events (subtitles, latency)
//!
//!  ast mode:     capture ─► ast ─► tts ─► playback
//!               (speech straight to translated text, one utterance at a time)
//!
//!  direct mode:  capture ─► s2s ─► playback
//! ```
//!
//! Every stage is a dedicated OS thread connected by bounded channels, so the
//! stages overlap: utterance N is being spoken while N+1 is being translated
//! and N+2 recognised. Inference is blocking CPU/GPU work, so plain threads are
//! a better fit than an async runtime here. Shutdown is a cascade: the capture
//! thread stops (stop flag, end of file, or error) and drops its sender, every
//! following stage drains its queue and exits, and the output is finished last.

use crate::audio::{samples_to_duration, AudioInput, AudioOutput, LinearResampler, ReadResult};
use crate::config::{CatchUpConfig, Chain, EarlySpeechConfig, SessionConfig};
use crate::echo::{CaptureChain, EchoSetup};
use crate::engine::*;
use crate::event::{Event, EventKind, EventSender};
use crate::level::{PeakMeter, SharedLevel};
use crate::registry::EngineSet;
use crate::stretch::TimeStretch;
use crate::vad::{VadConfig, VadEvent};
use anyhow::anyhow;
use crossbeam_channel::{bounded, Receiver, Sender};
use parking_lot::Mutex;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// What turns speech in one language into speech in another.
#[derive(Clone)]
pub enum Processor {
    Cascade { asr: Arc<dyn AsrEngine>, mt: Arc<dyn Translator>, tts: Arc<dyn TtsEngine> },
    /// Speech straight to translated text, then TTS.
    Ast { ast: Arc<dyn AstEngine>, tts: Arc<dyn TtsEngine> },
    Direct(Arc<dyn S2sEngine>),
}

impl Processor {
    pub fn from_session(cfg: &SessionConfig, engines: &EngineSet) -> crate::Result<Self> {
        let get = |o: &Option<String>, what: &str| {
            o.clone().ok_or_else(|| anyhow!("session {:?}: no {what} engine", cfg.name))
        };
        Ok(match cfg.chain() {
            Some(Chain::Cascade) => Processor::Cascade {
                asr: engines.asr(&get(&cfg.asr, "asr")?)?,
                mt: engines.mt(&get(&cfg.mt, "mt")?)?,
                tts: engines.tts(&get(&cfg.tts, "tts")?)?,
            },
            Some(Chain::Ast) => Processor::Ast {
                ast: engines.ast(&get(&cfg.ast, "ast")?)?,
                tts: engines.tts(&get(&cfg.tts, "tts")?)?,
            },
            Some(Chain::Direct) => Processor::Direct(engines.s2s(&get(&cfg.s2s, "s2s")?)?),
            None => {
                return Err(anyhow!(
                    "session {:?}: its engines form no chain (asr + mt + tts, ast + tts, or s2s)",
                    cfg.name
                ))
            }
        })
    }

    fn input_rate(&self) -> u32 {
        match self {
            Processor::Cascade { asr, .. } => asr.sample_rate(),
            Processor::Ast { ast, .. } => ast.sample_rate(),
            Processor::Direct(s) => s.input_sample_rate(),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Processor::Cascade { asr, mt, tts } => {
                format!("{} → {} → {}", asr.name(), mt.name(), tts.name())
            }
            Processor::Ast { ast, tts } => format!("{} → {}", ast.name(), tts.name()),
            Processor::Direct(s) => format!("direct {}", s.name()),
        }
    }
}

pub struct SessionSpec {
    pub params: StreamParams,
    /// Speaking rate of the translated speech (1.0 = as the TTS engine says it).
    pub speed: f32,
    pub vad: VadConfig,
    pub catch_up: CatchUpConfig,
    pub early_speech: EarlySpeechConfig,
    pub processor: Processor,
    /// Echo cancellation of the input (set by whoever opens the devices:
    /// it needs to know where sound is played).
    pub echo: Option<EchoSetup>,
}

impl SessionSpec {
    pub fn from_config(cfg: &SessionConfig, engines: &EngineSet) -> crate::Result<Self> {
        let mut params = StreamParams::new(cfg.name.clone(), cfg.source_lang.clone(), cfg.target_lang.clone());
        params.voice = cfg.voice.clone();
        Ok(Self {
            params,
            speed: cfg.speed,
            vad: cfg.vad.clone(),
            catch_up: cfg.catch_up.clone(),
            early_speech: cfg.early_speech.clone(),
            processor: Processor::from_session(cfg, engines)?,
            echo: None,
        })
    }
}

// ------------------------------------------------------------ messages ----

enum Seg {
    Audio(Vec<f32>),
    End { at: Instant },
}

struct Committed {
    text: String,
    /// Its id in events.
    utterance: u64,
    /// When the speaker stopped (or the ASR committed mid-utterance).
    origin: Instant,
    /// How long the speaker took to say it.
    spoken_for: Duration,
}

/// A piece of translation for the TTS stage: one or more sentences. The
/// translation of an utterance arrives sentence by sentence while the MT or
/// AST engine is still generating, so speech can start early.
struct ToSpeak {
    /// May be empty: the last piece of an utterance only tells that its
    /// translation is complete.
    text: String,
    /// Which utterance this belongs to (counts up per session).
    utterance: u64,
    /// When the speaker stopped (end of the source utterance).
    origin: Instant,
    /// How long the speaker took to say the source utterance.
    spoken_for: Duration,
    /// First piece of its utterance: its first sound is the utterance's
    /// end-to-end latency.
    first: bool,
    /// Expected characters of this utterance's translation still to come
    /// after this piece (0 for the last piece).
    chars_to_come: usize,
}

/// What the playback thread receives.
enum Play {
    /// The translation of the utterance that ended at `origin` starts with
    /// the next audio block.
    Start { origin: Instant },
    Audio(Vec<f32>),
}

/// When the audio handed to the output so far will have been played, for
/// outputs that play in real time. Written by the playback thread, read by
/// the TTS stage to decide whether to speed up or skip.
#[derive(Clone)]
struct PlayClock {
    realtime: bool,
    epoch: Instant,
    /// Microseconds after `epoch`.
    done_at_us: Arc<AtomicU64>,
}

impl PlayClock {
    fn new(realtime: bool) -> Self {
        Self { realtime, epoch: Instant::now(), done_at_us: Arc::new(AtomicU64::new(0)) }
    }

    /// Speech queued but not heard yet (zero for non-real-time outputs).
    fn backlog(&self) -> Duration {
        if !self.realtime {
            return Duration::ZERO;
        }
        let now = self.epoch.elapsed().as_micros() as u64;
        Duration::from_micros(self.done_at_us.load(Ordering::Relaxed).saturating_sub(now))
    }

    fn played(&self, samples: usize, rate: u32) {
        let now = self.epoch.elapsed().as_micros() as u64;
        let len = samples as u64 * 1_000_000 / rate.max(1) as u64;
        let done = self.done_at_us.load(Ordering::Relaxed).max(now) + len;
        self.done_at_us.store(done, Ordering::Relaxed);
    }
}

const QUEUE: usize = 1024;

// --------------------------------------------------------------- context ----

#[derive(Clone)]
struct Ctx {
    name: String,
    started: Instant,
    events: EventSender,
    stop: Arc<AtomicBool>,
    /// Stop without speaking what is queued (see [`SessionHandle::abort`]).
    abort: Arc<AtomicBool>,
    error: Arc<Mutex<Option<anyhow::Error>>>,
}

impl Ctx {
    fn emit(&self, kind: EventKind) {
        let _ = self.events.send(Event {
            seq: 0,
            session: self.name.clone(),
            at_ms: self.started.elapsed().as_millis() as u64,
            time_ms: crate::event::now_ms(),
            kind,
        });
    }
    fn aborted(&self) -> bool {
        self.abort.load(Ordering::SeqCst)
    }
    fn latency(&self, stage: &str, since: Instant) {
        self.latency_ms(stage, since.elapsed());
    }
    fn latency_ms(&self, stage: &str, d: Duration) {
        self.emit(EventKind::Latency { stage: stage.into(), ms: d.as_millis() as u64 });
    }
    fn fail(&self, stage: &str, err: anyhow::Error) {
        if self.aborted() {
            // a stage whose neighbour already quit: teardown, not a failure
            tracing::debug!(session = %self.name, stage, "after abort: {err:#}");
            return;
        }
        tracing::error!(session = %self.name, stage, "{err:#}");
        self.emit(EventKind::Error { message: format!("{stage}: {err:#}") });
        let mut slot = self.error.lock();
        if slot.is_none() {
            *slot = Some(err.context(format!("session {:?}, stage {stage}", self.name)));
        }
        self.stop.store(true, Ordering::SeqCst);
    }
    fn spawn<F>(&self, stage: &'static str, f: F) -> crate::Result<JoinHandle<()>>
    where
        F: FnOnce(&Ctx) -> crate::Result<()> + Send + 'static,
    {
        let ctx = self.clone();
        Ok(std::thread::Builder::new().name(format!("{}:{stage}", self.name)).spawn(move || {
            if let Err(e) = f(&ctx) {
                ctx.fail(stage, e);
            }
        })?)
    }
}

// ---------------------------------------------------------------- handle ----

pub struct SessionHandle {
    name: String,
    level: SharedLevel,
    stop: Arc<AtomicBool>,
    abort: Arc<AtomicBool>,
    finished: Arc<AtomicBool>,
    supervisor: Option<JoinHandle<()>>,
    error: Arc<Mutex<Option<anyhow::Error>>>,
}

impl SessionHandle {
    pub fn name(&self) -> &str {
        &self.name
    }
    /// Ask the session to stop. Speech already handed to TTS is still
    /// spoken and flushed to the output. The cascade also translates what it
    /// has heard; the `ast` path drops the utterance it is translating (and
    /// any behind it) rather than wait for the model to finish.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }
    /// Stop now: what is queued is dropped instead of spoken, and the output
    /// does not wait for its buffer to play out (a virtual mic nobody reads
    /// would never drain). For a stop the user asks for; an input that ends
    /// still has everything said.
    pub fn abort(&self) {
        self.abort.store(true, Ordering::SeqCst);
        self.stop();
    }
    /// The input's level now (`crate::level`), `None` before any audio.
    pub fn input_level_dbfs(&self) -> Option<f32> {
        self.level.get()
    }
    pub fn is_finished(&self) -> bool {
        self.finished.load(Ordering::SeqCst)
    }
    /// Wait for all threads; returns the first stage error, if any.
    pub fn join(mut self) -> crate::Result<()> {
        if let Some(h) = self.supervisor.take() {
            h.join().map_err(|_| anyhow!("session {:?}: supervisor panicked", self.name))?;
        }
        match self.error.lock().take() {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl Drop for SessionHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

// ----------------------------------------------------------------- spawn ----

pub fn spawn_session(
    spec: SessionSpec,
    mut input: Box<dyn AudioInput>,
    mut output: Box<dyn AudioOutput>,
    events: EventSender,
) -> crate::Result<SessionHandle> {
    let ctx = Ctx {
        name: spec.params.session.clone(),
        started: Instant::now(),
        events,
        stop: Arc::new(AtomicBool::new(false)),
        abort: Arc::new(AtomicBool::new(false)),
        error: Arc::new(Mutex::new(None)),
    };
    output.set_abort(ctx.abort.clone());
    ctx.emit(EventKind::SessionStarted {
        input: input.describe(),
        output: output.describe(),
        engines: spec.processor.describe(),
    });

    let proc_rate = spec.processor.input_rate();
    let out_rate = output.sample_rate();
    let clock = PlayClock::new(output.is_realtime());
    let (seg_tx, seg_rx) = bounded::<Seg>(QUEUE);
    let (play_tx, play_rx) = bounded::<Play>(QUEUE);
    let mut threads = Vec::new();

    // capture: input -> (echo cancellation) -> resample -> VAD -> segments
    let vad_cfg = spec.vad.clone();
    let echo = spec.echo;
    let level = SharedLevel::default();
    let capture_level = level.clone();
    threads.push(ctx.spawn("capture", move |ctx| {
        let mut meter = PeakMeter::default();
        let mut chain = CaptureChain::new(input.sample_rate(), proc_rate, vad_cfg, echo);
        if chain.cancels_echo() {
            tracing::info!(session = %ctx.name, "echo cancellation on");
        }
        let mut stats_told = Instant::now();
        let mut ev = Vec::new();
        let forward = |ev: &mut Vec<VadEvent>| -> bool {
            for e in ev.drain(..) {
                let msg = match e {
                    VadEvent::SpeechStart => {
                        ctx.emit(EventKind::SpeechStart);
                        continue;
                    }
                    VadEvent::Audio(a) => Seg::Audio(a),
                    VadEvent::SpeechEnd { forced } => {
                        ctx.emit(EventKind::SpeechEnd { forced });
                        Seg::End { at: Instant::now() }
                    }
                };
                if seg_tx.send(msg).is_err() {
                    return false; // downstream is gone
                }
            }
            true
        };
        let (mut dropped, mut dropped_told) = (0u64, Instant::now());
        while !ctx.stop.load(Ordering::SeqCst) {
            // report audio the device lost, at most once a second
            let now_dropped = input.dropped_samples();
            if now_dropped > dropped && dropped_told.elapsed() >= Duration::from_secs(1) {
                let ms = (now_dropped - dropped) * 1000 / input.sample_rate().max(1) as u64;
                tracing::warn!(session = %ctx.name, ms, "input audio dropped: the session is not keeping up");
                ctx.emit(EventKind::InputDropped { ms });
                (dropped, dropped_told) = (now_dropped, Instant::now());
            }
            if stats_told.elapsed() >= Duration::from_secs(10) {
                if let Some(s) = chain.echo_stats() {
                    tracing::debug!(session = %ctx.name, "echo cancellation: {s}");
                }
                stats_told = Instant::now();
            }
            match input.read(Duration::from_millis(50))? {
                ReadResult::Audio(chunk) => {
                    capture_level.set(meter.push(&chunk.samples, chunk.sample_rate));
                    chain.push(&chunk.samples, &mut ev);
                    if !forward(&mut ev) {
                        break;
                    }
                }
                ReadResult::Timeout => capture_level.set(meter.idle(0.05)),
                ReadResult::Eof => break,
            }
        }
        chain.flush(&mut ev);
        forward(&mut ev);
        Ok(())
    })?);

    match spec.processor {
        Processor::Cascade { asr, mt, tts } => {
            let (mt_tx, mt_rx) = bounded::<Committed>(QUEUE);
            let (tts_tx, tts_rx) = bounded::<ToSpeak>(QUEUE);
            let p = spec.params.clone();
            threads.push(ctx.spawn("asr", move |ctx| asr_stage(ctx, asr, p, seg_rx, mt_tx))?);
            let p = spec.params.clone();
            let early = spec.early_speech.clone();
            threads.push(ctx.spawn("mt", move |ctx| mt_stage(ctx, mt, p, &early, mt_rx, tts_tx))?);
            let p = spec.params.clone();
            let (speed, catch_up, clock) = (spec.speed, spec.catch_up.clone(), clock.clone());
            threads.push(ctx.spawn("tts", move |ctx| {
                tts_stage(ctx, tts, p, out_rate, speed, &catch_up, &clock, tts_rx, play_tx)
            })?);
        }
        Processor::Ast { ast, tts } => {
            let (tts_tx, tts_rx) = bounded::<ToSpeak>(QUEUE);
            let p = spec.params.clone();
            let early = spec.early_speech.clone();
            threads.push(ctx.spawn("ast", move |ctx| ast_stage(ctx, ast, p, &early, seg_rx, tts_tx))?);
            let p = spec.params.clone();
            let (speed, catch_up, clock) = (spec.speed, spec.catch_up.clone(), clock.clone());
            threads.push(ctx.spawn("tts", move |ctx| {
                tts_stage(ctx, tts, p, out_rate, speed, &catch_up, &clock, tts_rx, play_tx)
            })?);
        }
        Processor::Direct(s2s) => {
            let p = spec.params.clone();
            threads.push(ctx.spawn("s2s", move |ctx| s2s_stage(ctx, s2s, p, out_rate, seg_rx, play_tx))?);
        }
    }

    threads.push(ctx.spawn("playback", move |ctx| {
        for msg in play_rx {
            if ctx.aborted() {
                break;
            }
            match msg {
                Play::Start { origin } => {
                    // Everything before this block plays first.
                    let wait = clock.backlog();
                    if clock.realtime {
                        ctx.latency_ms("playback_wait", wait);
                    }
                    ctx.latency_ms("end_to_end", origin.elapsed() + wait);
                }
                Play::Audio(block) => {
                    output.write(&block)?;
                    clock.played(block.len(), out_rate);
                }
            }
        }
        // aborted: a device's finish no longer waits; a file is still completed
        output.finish()
    })?);

    let finished = Arc::new(AtomicBool::new(false));
    let sup_ctx = ctx.clone();
    let sup_finished = finished.clone();
    let supervisor = std::thread::Builder::new()
        .name(format!("{}:supervisor", ctx.name))
        .spawn(move || {
            for t in threads {
                let _ = t.join();
            }
            let reason = match &*sup_ctx.error.lock() {
                Some(e) => format!("error: {e:#}"),
                None if sup_ctx.stop.load(Ordering::SeqCst) => "stopped".into(),
                None => "input ended".into(),
            };
            sup_ctx.emit(EventKind::SessionStopped { reason });
            sup_finished.store(true, Ordering::SeqCst);
        })?;

    Ok(SessionHandle {
        name: ctx.name.clone(),
        level,
        stop: ctx.stop,
        abort: ctx.abort,
        finished,
        supervisor: Some(supervisor),
        error: ctx.error,
    })
}

// ---------------------------------------------------------------- stages ----

fn asr_stage(
    ctx: &Ctx,
    asr: Arc<dyn AsrEngine>,
    params: StreamParams,
    rx: Receiver<Seg>,
    tx: Sender<Committed>,
) -> crate::Result<()> {
    let mut stream = asr.start_stream(&params)?;
    // When the speech not committed yet began (audio arrives in real time
    // from live inputs, so arrival time is speaking time).
    let mut since: Option<Instant> = None;
    // the id of the text being heard: a final ends it
    let mut utterance = 0u64;
    let mut forward = |ts: Vec<Transcript>, origin: Instant, since: &mut Option<Instant>| -> crate::Result<()> {
        for t in ts {
            ctx.emit(EventKind::Transcript { text: t.text.clone(), is_final: t.is_final, utterance });
            if t.is_final && !t.text.trim().is_empty() {
                let spoken_for = origin.saturating_duration_since(since.unwrap_or(origin));
                *since = Some(origin);
                tx.send(Committed { text: t.text, utterance, origin, spoken_for })
                    .map_err(|_| anyhow!("mt stage stopped"))?;
                utterance += 1;
            }
        }
        Ok(())
    };
    for msg in rx {
        if ctx.aborted() {
            break;
        }
        match msg {
            Seg::Audio(a) => {
                let now = Instant::now();
                since.get_or_insert(now);
                forward(stream.push_audio(&a)?, now, &mut since)?
            }
            Seg::End { at } => {
                let ts = stream.end_utterance()?;
                ctx.latency("asr_finalize", at);
                forward(ts, at, &mut since)?;
                since = None;
            }
        }
    }
    Ok(())
}

fn mt_stage(
    ctx: &Ctx,
    mt: Arc<dyn Translator>,
    params: StreamParams,
    early: &EarlySpeechConfig,
    rx: Receiver<Committed>,
    tx: Sender<ToSpeak>,
) -> crate::Result<()> {
    let mut session = mt.start_session(&params)?;
    let mut ratio = LengthRatio::new();
    for c in rx {
        if ctx.aborted() {
            break;
        }
        let utterance = c.utterance;
        let t0 = Instant::now();
        let expected = ratio.expected(count_chars(&c.text));
        let mut pieces = Pieces::new(&tx, early, utterance, c.origin, c.spoken_for, expected);
        let translated = session.translate(&c.text, &mut |partial| {
            ctx.emit(EventKind::Translation {
                source: c.text.clone(),
                text: partial.to_string(),
                is_final: false,
                utterance,
            });
            pieces.partial(partial);
        })?;
        ctx.latency("mt", t0);
        ctx.emit(EventKind::Translation { source: c.text.clone(), text: translated.clone(), is_final: true, utterance });
        pieces.finish(&translated, &ctx.name)?;
        ratio.learn(&c.text, &translated);
    }
    Ok(())
}

/// Speech straight to translated text: collects each utterance's audio
/// until the VAD ends it, then has the engine hear it all at once. The
/// source text is shown as it comes, and the translation goes to TTS in
/// pieces as in `mt_stage`.
fn ast_stage(
    ctx: &Ctx,
    ast: Arc<dyn AstEngine>,
    params: StreamParams,
    early: &EarlySpeechConfig,
    rx: Receiver<Seg>,
    tx: Sender<ToSpeak>,
) -> crate::Result<()> {
    let mut session = ast.start_session(&params)?;
    let rate = ast.sample_rate();
    let mut ratio = LengthRatio::new();
    let mut audio: Vec<f32> = Vec::new();
    let mut utterance = 0u64;
    for msg in rx {
        let at = match msg {
            Seg::Audio(a) => {
                audio.extend_from_slice(&a);
                continue;
            }
            Seg::End { at } => at,
        };
        if audio.is_empty() {
            continue;
        }
        let this = utterance;
        utterance += 1;
        let utterance = this;
        // from the samples, not arrival times, so file inputs get it right too
        let spoken_for = samples_to_duration(audio.len(), rate);
        let mut heard = String::new();
        let mut source_shown = false;
        let mut pieces: Option<Pieces> = None;
        let result = session.translate(&audio, &mut |p| {
            if ctx.stop.load(Ordering::SeqCst) {
                return ControlFlow::Break(()); // stopping: don't wait for the rest
            }
            if p.translation.is_empty() {
                // the source text as it grows
                if !source_shown && !p.source.trim().is_empty() && p.source != heard {
                    heard.clone_from(&p.source);
                    ctx.emit(EventKind::Transcript { text: p.source.clone(), is_final: false, utterance });
                }
                return ControlFlow::Continue(());
            }
            if pieces.is_none() {
                // the translation has begun, so the source text is complete
                if !p.source.trim().is_empty() {
                    ctx.emit(EventKind::Transcript { text: p.source.clone(), is_final: true, utterance });
                    source_shown = true;
                }
                ctx.latency("ast_first", at);
                let expected = ratio.expected(source_chars(&p.source, spoken_for));
                pieces = Some(Pieces::new(&tx, early, utterance, at, spoken_for, expected));
            }
            ctx.emit(EventKind::Translation {
                source: p.source.clone(),
                text: p.translation.clone(),
                is_final: false,
                utterance,
            });
            if let Some(pieces) = pieces.as_mut() {
                pieces.partial(&p.translation);
                if pieces.stopped {
                    return ControlFlow::Break(()); // nobody to speak it
                }
            }
            ControlFlow::Continue(())
        })?;
        if ctx.stop.load(Ordering::SeqCst) {
            return Ok(()); // what was already sent to TTS is still spoken
        }
        audio.clear();
        ctx.latency("ast", at);
        let AstResult { source, translation } = result;
        if !source_shown && !source.trim().is_empty() {
            ctx.emit(EventKind::Transcript { text: source.clone(), is_final: true, utterance });
        }
        if translation.trim().is_empty() && pieces.is_none() {
            continue; // nothing to say: silence or noise
        }
        ctx.emit(EventKind::Translation { source: source.clone(), text: translation.clone(), is_final: true, utterance });
        let pieces = pieces.unwrap_or_else(|| {
            let expected = ratio.expected(source_chars(&source, spoken_for));
            Pieces::new(&tx, early, utterance, at, spoken_for, expected)
        });
        pieces.finish(&translation, &ctx.name)?;
        ratio.learn(&source, &translation);
    }
    Ok(())
}

/// Characters of a source text, or, when there is none, an estimate from
/// how long the speaker spoke (about 13 a second).
fn source_chars(source: &str, spoken_for: Duration) -> usize {
    match count_chars(source) {
        0 => (spoken_for.as_secs_f32() * 13.0) as usize,
        n => n,
    }
}

/// Translation length over source length in characters, learned per
/// session: tells TTS how much of a translation is still to come.
struct LengthRatio(f32);

impl LengthRatio {
    fn new() -> Self {
        Self(1.1)
    }
    fn expected(&self, source_chars: usize) -> usize {
        (source_chars as f32 * self.0) as usize
    }
    fn learn(&mut self, source: &str, translation: &str) {
        let (src, dst) = (count_chars(source), count_chars(translation));
        if src >= 20 && dst > 0 {
            self.0 = 0.7 * self.0 + 0.3 * (dst as f32 / src as f32).clamp(0.3, 3.0);
        }
    }
}

/// Hands one utterance's translation to the TTS stage: pieces of it as soon
/// as they are complete, while it is still being generated (see
/// `EarlySpeechConfig`), then the rest once it is final.
struct Pieces<'a> {
    tx: &'a Sender<ToSpeak>,
    early: &'a EarlySpeechConfig,
    utterance: u64,
    origin: Instant,
    spoken_for: Duration,
    /// Expected characters of the whole translation.
    expected: usize,
    /// What was sent so far.
    spoken: String,
    /// The TTS stage is gone.
    stopped: bool,
}

impl<'a> Pieces<'a> {
    fn new(
        tx: &'a Sender<ToSpeak>,
        early: &'a EarlySpeechConfig,
        utterance: u64,
        origin: Instant,
        spoken_for: Duration,
        expected: usize,
    ) -> Self {
        Self { tx, early, utterance, origin, spoken_for, expected, spoken: String::new(), stopped: false }
    }

    /// Send `piece`, which follows `said` characters already sent. Only the
    /// last piece may be empty: it tells that the translation is complete.
    fn send(&mut self, piece: &str, said: usize, first: bool, last: bool) {
        let piece = piece.trim();
        if (piece.is_empty() && !last) || self.stopped {
            return;
        }
        let chars_to_come = if last { 0 } else { self.expected.saturating_sub(said + count_chars(piece)).max(1) };
        let item = ToSpeak {
            text: piece.to_string(),
            utterance: self.utterance,
            origin: self.origin,
            spoken_for: self.spoken_for,
            first,
            chars_to_come,
        };
        self.stopped = self.tx.send(item).is_err();
    }

    /// The translation so far: send the pieces of it that are complete.
    fn partial(&mut self, partial: &str) {
        // engines extend their partial translation; if one ever rewrites
        // what was already spoken, wait for the final text
        while let Some(rest) = partial.strip_prefix(self.spoken.as_str()) {
            let first = self.spoken.trim().is_empty();
            let max = if first { self.early.first_max_words } else { self.early.max_words };
            let Some(n) = crate::text::early_chunk(rest, self.early.min_words as usize, max as usize) else { break };
            let piece = &rest[..n];
            self.send(piece, count_chars(&self.spoken), first, false);
            self.spoken.push_str(piece);
        }
    }

    /// The final translation: send what was not sent yet. Should it differ
    /// from what was sent, say it from where they part (repeating a few
    /// words beats losing them).
    fn finish(mut self, translated: &str, session: &str) -> crate::Result<()> {
        let common = common_prefix_len(translated, &self.spoken);
        if common < self.spoken.len() {
            tracing::debug!(session, spoken = %self.spoken, final_text = %translated, "translation changed after speaking began");
        }
        let kept = &self.spoken[..common.min(self.spoken.len())];
        let (said, first) = (count_chars(kept), kept.trim().is_empty());
        self.send(&translated[common..], said, first, true);
        if self.stopped {
            return Err(anyhow!("tts stage stopped"));
        }
        Ok(())
    }
}

fn count_chars(t: &str) -> usize {
    t.chars().filter(|c| !c.is_whitespace()).count()
}

/// Byte length of the longest common prefix of `a` and `b`, at a char boundary.
fn common_prefix_len(a: &str, b: &str) -> usize {
    a.char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((i, _), _)| i)
}

/// Seconds of speech per character at 1x, learned from what the TTS engine
/// actually produces; starts from a typical value for European languages.
struct SpeechRate {
    secs_per_char: f32,
}

impl SpeechRate {
    fn new() -> Self {
        Self { secs_per_char: 0.065 }
    }
    fn estimate_ms(&self, chars: usize) -> u64 {
        (chars as f32 * self.secs_per_char * 1000.0) as u64
    }
    /// The engine produced `secs` of audio (before any speed-up) for `chars`.
    fn learn(&mut self, chars: usize, secs: f32) {
        if chars >= 8 && secs > 0.0 {
            let observed = secs / chars as f32;
            self.secs_per_char = 0.7 * self.secs_per_char + 0.3 * observed.clamp(0.02, 0.3);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn tts_stage(
    ctx: &Ctx,
    tts: Arc<dyn TtsEngine>,
    params: StreamParams,
    out_rate: u32,
    speed: f32,
    catch_up: &CatchUpConfig,
    clock: &PlayClock,
    rx: Receiver<ToSpeak>,
    tx: Sender<Play>,
) -> crate::Result<()> {
    let mut session = tts.start_session(&params)?;
    let mut rs = LinearResampler::new(tts.sample_rate(), out_rate);
    // All speed changes (the session's `speed`, catching up) are made here,
    // by time-stretching what the engine says at its natural pace.
    let mut stretch = TimeStretch::new(tts.sample_rate());
    stretch.set_speed(speed);
    let mut rate = SpeechRate::new();
    // Pieces waiting to be spoken: kept here (not in the channel) so their
    // length counts towards how far behind we are.
    let mut pending: std::collections::VecDeque<ToSpeak> = std::collections::VecDeque::new();
    let chars = count_chars;
    let min_allowed = Duration::from_millis(catch_up.allowed_delay_ms as u64);
    // How long, recently, from a speaker stopping to the first translated
    // audio: the next utterance's translation can't start sooner, so ending
    // the current one earlier would only leave a gap.
    let mut processing = ProcessingTime::default();
    loop {
        if ctx.aborted() {
            return Ok(()); // drop what is queued
        }
        if pending.is_empty() {
            match rx.recv() {
                Ok(item) => pending.push_back(item),
                Err(_) => break,
            }
        }
        pending.extend(rx.try_iter());
        let item = pending.pop_front().expect("not empty");
        if item.text.is_empty() {
            continue; // end of an utterance, nothing more to say
        }

        if clock.realtime {
            // how late after the speaker stopped this piece would start
            let late_ms = (item.origin.elapsed() + clock.backlog()).as_millis() as u64;
            if catch_up.should_skip(late_ms) {
                tracing::debug!(session = %ctx.name, late_ms, text = %item.text, "behind, skipping");
                ctx.emit(EventKind::Skipped { text: item.text, backlog_ms: late_ms, utterance: item.utterance });
                continue;
            }
        }
        ctx.emit(EventKind::Speaking { text: item.text.clone(), utterance: item.utterance });
        let sentences = crate::text::split_sentences(&item.text, 0);
        let t0 = Instant::now();
        let mut first = item.first;
        let mut buf = Vec::new();
        for (k, sentence) in sentences.iter().enumerate() {
            if ctx.aborted() {
                return Ok(());
            }
            if clock.realtime {
                // Re-decide the speed before every sentence: plan it over all
                // that is queued, the rest of each translation still being
                // generated included, so it holds steady instead of ramping
                // up as pieces arrive (see `needed_speed`).
                pending.extend(rx.try_iter());
                let now = Instant::now();
                let allowed = min_allowed.max(processing.estimate());
                let mut plan: Vec<Due> = Vec::new();
                let mut add = |utterance: u64, origin: Instant, spoken_for: Duration, text_chars: usize, to_come: usize| {
                    let due = (origin + spoken_for + allowed).saturating_duration_since(now);
                    match plan.last_mut() {
                        Some(d) if d.utterance == utterance => {
                            d.speech_ms += rate.estimate_ms(text_chars);
                            d.to_come_ms = rate.estimate_ms(to_come);
                        }
                        _ => plan.push(Due {
                            utterance,
                            due_ms: due.as_millis() as u64,
                            speech_ms: rate.estimate_ms(text_chars),
                            to_come_ms: rate.estimate_ms(to_come),
                        }),
                    }
                };
                let rest: usize = sentences[k..].iter().map(|s| chars(s)).sum();
                add(item.utterance, item.origin, item.spoken_for, rest, item.chars_to_come);
                for p in &pending {
                    add(p.utterance, p.origin, p.spoken_for, chars(&p.text), p.chars_to_come);
                }
                let backlog_ms = clock.backlog().as_millis() as u64;
                let needed = needed_speed(backlog_ms, &plan, speed);
                let target = (speed * needed.clamp(1.0, catch_up.max_speedup.clamp(1.0, 4.0))).min(4.0);
                // Change the speed gradually while speech is playing; jump
                // straight to it after silence.
                let current = stretch.speed();
                let next = next_speed(current, target, backlog_ms >= 300);
                if next != current {
                    tracing::debug!(session = %ctx.name, backlog_ms, needed, allowed_ms = allowed.as_millis() as u64, speed = next, "catch-up speed");
                    stretch.set_speed(next);
                }
            }
            let mut samples = 0usize;
            let processing = &mut processing;
            let mut send = |audio: &[f32], first: &mut bool| -> crate::Result<()> {
                if *first {
                    *first = false;
                    ctx.latency("tts_first_audio", t0);
                    ctx.latency("processing", item.origin);
                    processing.learn(item.origin.elapsed());
                    tx.send(Play::Start { origin: item.origin }).map_err(|_| anyhow!("playback stopped"))?;
                }
                if audio.is_empty() {
                    return Ok(());
                }
                let mut out = Vec::with_capacity(audio.len() * out_rate as usize / rs.from_rate() as usize + 2);
                rs.process(audio, &mut out);
                tx.send(Play::Audio(out)).map_err(|_| anyhow!("playback stopped"))
            };
            session.synthesize(sentence, &mut |block| {
                samples += block.len();
                buf.clear();
                stretch.process(block, &mut buf);
                send(&buf, &mut first)
            })?;
            buf.clear();
            stretch.flush(&mut buf);
            send(&buf, &mut first)?;
            rate.learn(chars(sentence), samples as f32 / tts.sample_rate() as f32);
        }
    }
    Ok(())
}

/// One utterance in the speech plan: its translation should be heard by
/// `due_ms` from now.
struct Due {
    utterance: u64,
    due_ms: u64,
    /// Queued translated text of it, as speech at 1x...
    speech_ms: u64,
    /// ...and the expected rest still being translated.
    to_come_ms: u64,
}

/// The speed-up (on top of the session's `speed`) needed so that, playing
/// the queue in order after the `backlog_ms` of audio already queued, the
/// translation of every utterance in `plan` ends by when it is due.
///
/// An utterance is due as long after its speaker stopped as the speaker took
/// to say it, plus `allowed_delay_ms`: as if the translation followed the
/// original at the original's pace, one utterance behind. A continuous
/// monologue is then spoken at one steady speed (the translation's length
/// over the original's), and a short reply after a pause at 1x.
fn needed_speed(backlog_ms: u64, plan: &[Due], speed: f32) -> f32 {
    let mut speech = 0.0f32;
    let mut needed = 0.0f32;
    for d in plan {
        speech += (d.speech_ms + d.to_come_ms) as f32 / speed;
        // already late: as fast as allowed (reached gradually, see `next_speed`)
        let time = d.due_ms as f32 - backlog_ms as f32;
        needed = needed.max(if time <= 0.0 { f32::INFINITY } else { speech / time });
    }
    needed
}

/// Recent time from a speaker stopping to the first translated audio,
/// leaning to the slow end: rises at once with a slow utterance, falls
/// back slowly.
#[derive(Default)]
struct ProcessingTime {
    ms: f32,
}

impl ProcessingTime {
    fn learn(&mut self, took: Duration) {
        let ms = took.as_millis() as f32;
        self.ms = if ms > self.ms { ms } else { 0.9 * self.ms + 0.1 * ms };
    }
    fn estimate(&self) -> Duration {
        Duration::from_millis(self.ms as u64)
    }
}

/// Largest speed change between two sentences while speech is playing.
const MAX_SPEED_STEP: f32 = 0.25;
/// Smaller changes are not made: the speed estimate is noisy.
const SPEED_DEADBAND: f32 = 0.1;

/// Speed for the next sentence: towards `target` by at most
/// `MAX_SPEED_STEP` while speech is playing, straight to it after silence;
/// unchanged if within `SPEED_DEADBAND` of it.
fn next_speed(current: f32, target: f32, playing: bool) -> f32 {
    if (target - current).abs() < SPEED_DEADBAND {
        current
    } else if playing {
        target.clamp(current - MAX_SPEED_STEP, current + MAX_SPEED_STEP)
    } else {
        target
    }
}

fn s2s_stage(
    ctx: &Ctx,
    s2s: Arc<dyn S2sEngine>,
    params: StreamParams,
    out_rate: u32,
    rx: Receiver<Seg>,
    tx: Sender<Play>,
) -> crate::Result<()> {
    let mut stream = s2s.start_stream(&params)?;
    let mut rs: Option<LinearResampler> = None;
    let mut origin = Instant::now();
    let mut first_audio = true;
    // the utterance being heard, and its final source text so far
    let mut utterance = 0u64;
    let mut source = String::new();
    let mut handle = |outs: Vec<S2sOutput>, origin: Instant, first_audio: &mut bool, utterance: u64, source: &mut String| -> crate::Result<()> {
        for o in outs {
            match o {
                S2sOutput::SourceTranscript(t) => {
                    if t.is_final && !t.text.trim().is_empty() {
                        if !source.is_empty() {
                            source.push(' ');
                        }
                        source.push_str(t.text.trim());
                    }
                    ctx.emit(EventKind::Transcript { text: t.text, is_final: t.is_final, utterance })
                }
                S2sOutput::Translation { text, is_final } => {
                    ctx.emit(EventKind::Translation { source: source.clone(), text, is_final, utterance })
                }
                S2sOutput::Audio(chunk) => {
                    if *first_audio {
                        *first_audio = false;
                        ctx.latency("processing", origin);
                        tx.send(Play::Start { origin }).map_err(|_| anyhow!("playback stopped"))?;
                    }
                    let r = match &mut rs {
                        Some(r) if r.from_rate() == chunk.sample_rate => r,
                        slot => slot.insert(LinearResampler::new(chunk.sample_rate, out_rate)),
                    };
                    let mut out = Vec::new();
                    r.process(&chunk.samples, &mut out);
                    tx.send(Play::Audio(out)).map_err(|_| anyhow!("playback stopped"))?;
                }
            }
        }
        Ok(())
    };
    for msg in rx {
        if ctx.aborted() {
            break;
        }
        match msg {
            Seg::Audio(a) => handle(stream.push_audio(&a)?, origin, &mut first_audio, utterance, &mut source)?,
            Seg::End { at } => {
                origin = at;
                first_audio = true;
                handle(stream.end_utterance()?, origin, &mut first_audio, utterance, &mut source)?;
                utterance += 1;
                source.clear();
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::registry::{EngineSet, Registry};
    use crate::testing::{speech_like_signal, MemoryInput, MemoryOutput};

    fn run(session_toml: &str) -> (Vec<Event>, MemoryOutput) {
        let cfg = Config::from_toml_str(session_toml).unwrap();
        cfg.validate().unwrap();
        let engines = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &engines).unwrap();
        let input = MemoryInput::new(48_000, speech_like_signal(48_000, 3), false, "synthetic");
        let output = MemoryOutput::new(48_000);
        let (tx, rx) = crossbeam_channel::unbounded();
        let h = spawn_session(spec, Box::new(input), Box::new(output.clone()), tx).unwrap();
        h.join().unwrap();
        (rx.try_iter().collect(), output)
    }

    const ENGINES: &str = r#"
        [engines.asr]
        role = "asr"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
        [engines.mt]
        role = "mt"
        kind = "stub"
        [engines.tts]
        role = "tts"
        kind = "stub"
        sample_rate = 22050
        [engines.direct]
        role = "s2s"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
        [engines.ast]
        role = "ast"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
    "#;

    fn finals(ev: &[Event]) -> Vec<String> {
        ev.iter()
            .filter_map(|e| match &e.kind {
                EventKind::Translation { text, is_final: true, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn cascade_translates_every_utterance() {
        let toml = format!(
            "{ENGINES}\n[[sessions]]\nname='t'\nsource_lang='uk'\ntarget_lang='en'\n\
             input={{kind='null'}}\noutput={{kind='null'}}\nasr='asr'\nmt='mt'\ntts='tts'\n"
        );
        let (ev, out) = run(&toml);
        assert_eq!(finals(&ev), vec!["[en] Один.", "[en] Два три.", "[en] Чотири п'ять шість."]);
        assert!(ev.iter().any(|e| matches!(&e.kind, EventKind::Transcript { is_final: false, .. })));
        assert!(ev.iter().any(|e| matches!(&e.kind, EventKind::Latency { stage, .. } if stage == "end_to_end")));
        assert!(matches!(ev.last().unwrap().kind, EventKind::SessionStopped { .. }));
        // A file-like output never falls "behind": nothing is skipped.
        assert!(!ev.iter().any(|e| matches!(&e.kind, EventKind::Skipped { .. })));
        assert!(*out.finished.lock());
        // stub TTS speaks ~55 ms per character at 48 kHz output
        assert!(out.buffer.lock().len() > 48_000, "output too short");
    }

    /// (utterance, text) of the final transcripts, final translations and
    /// spoken pieces.
    type ByUtterance = (Vec<(u64, String)>, Vec<(u64, String, String)>, Vec<u64>);
    fn by_utterance(ev: &[Event]) -> ByUtterance {
        let mut heard = Vec::new();
        let mut translated = Vec::new();
        let mut spoken = Vec::new();
        for e in ev {
            match &e.kind {
                EventKind::Transcript { text, is_final: true, utterance } => heard.push((*utterance, text.clone())),
                EventKind::Translation { source, text, is_final: true, utterance } => {
                    translated.push((*utterance, source.clone(), text.clone()))
                }
                EventKind::Speaking { utterance, .. } => spoken.push(*utterance),
                _ => {}
            }
        }
        (heard, translated, spoken)
    }

    #[test]
    fn every_path_ties_events_to_their_utterance() {
        for (name, engines) in [("cascade", "asr='asr'\nmt='mt'\ntts='tts'"), ("ast", "ast='ast'\ntts='tts'"), ("s2s", "s2s='direct'")] {
            let toml = format!(
                "{ENGINES}\n[[sessions]]\nname='t'\nsource_lang='uk'\ntarget_lang='en'\n\
                 input={{kind='null'}}\noutput={{kind='null'}}\n{engines}\n"
            );
            let (ev, _) = run(&toml);
            let (heard, translated, spoken) = by_utterance(&ev);
            assert_eq!(translated.iter().map(|t| t.0).collect::<Vec<_>>(), [0, 1, 2], "{name}");
            for (u, source, _) in &translated {
                let h = heard.iter().find(|h| h.0 == *u).unwrap_or_else(|| panic!("{name}: no source for {u}"));
                assert_eq!(source.trim(), h.1.trim(), "{name}: the translation's source is its utterance's");
            }
            if name != "s2s" {
                let mut ids = spoken.clone();
                ids.dedup();
                assert_eq!(ids, [0, 1, 2], "{name}");
            }
            // and they make three whole lines
            let store = crate::event::LineStore::new(Vec::new(), 100);
            ev.iter().for_each(|e| store.observe(e));
            let lines = store.since(0);
            assert_eq!(lines.len(), 3, "{name}");
            assert!(lines.iter().all(|l| !l.source.is_empty() && !l.translation.is_empty()), "{name}: {lines:?}");
            assert!(lines.iter().all(|l| l.spoken) || name == "s2s", "{name}");
        }
    }

    /// A stop the user asks for does not wait for queued speech to play out
    /// on a device nobody plays (the virtual mic after a call).
    #[test]
    fn abort_is_immediate_even_when_nothing_plays_the_output() {
        let toml = format!(
            "{ENGINES}\n[[sessions]]\nname='t'\nsource_lang='uk'\ntarget_lang='en'\n\
             input={{kind='null'}}\noutput={{kind='null'}}\nasr='asr'\nmt='mt'\ntts='tts'\n"
        );
        let cfg = Config::from_toml_str(&toml).unwrap();
        let engines = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &engines).unwrap();
        let input = MemoryInput::new(48_000, speech_like_signal(48_000, 3), false, "synthetic");
        let output = crate::testing::StuckOutput::new(48_000, 4_800);
        let (tx, rx) = crossbeam_channel::unbounded();
        let h = spawn_session(spec, Box::new(input), Box::new(output), tx).unwrap();
        // the input ends in a moment; the session then hangs on the output
        std::thread::sleep(Duration::from_millis(300));
        assert!(!h.is_finished());
        let t0 = Instant::now();
        h.abort();
        while !h.is_finished() {
            assert!(t0.elapsed() < Duration::from_secs(1), "abort took too long");
            std::thread::sleep(Duration::from_millis(5));
        }
        h.join().unwrap();
        let ev: Vec<Event> = rx.try_iter().collect();
        assert!(
            matches!(&ev.last().unwrap().kind, EventKind::SessionStopped { reason } if reason == "stopped"),
            "{:?}",
            ev.last()
        );
    }

    /// A stage failing because its neighbour quit on abort (TTS sending
    /// to a playback stage that is gone) is not an error.
    #[test]
    fn errors_after_an_abort_are_not_failures() {
        let (tx, rx) = crossbeam_channel::unbounded();
        let ctx = Ctx {
            name: "t".into(),
            started: Instant::now(),
            events: tx,
            stop: Arc::default(),
            abort: Arc::new(AtomicBool::new(true)),
            error: Arc::default(),
        };
        ctx.fail("tts", anyhow!("playback stopped"));
        assert!(ctx.error.lock().is_none());
        assert!(rx.try_iter().next().is_none());
        ctx.abort.store(false, Ordering::SeqCst);
        ctx.fail("tts", anyhow!("real"));
        assert!(ctx.error.lock().is_some());
    }

    #[test]
    fn direct_mode_works_too() {
        let toml = format!(
            "{ENGINES}\n[[sessions]]\nname='d'\ninput={{kind='null'}}\noutput={{kind='null'}}\ns2s='direct'\n"
        );
        let (ev, out) = run(&toml);
        assert_eq!(finals(&ev).len(), 3);
        assert!(!out.buffer.lock().is_empty());
    }

    /// Speech → translated text: one call per utterance gives the source
    /// text (shown as it grows) and the translation, which is spoken.
    #[test]
    fn ast_mode_translates_every_utterance() {
        let toml = format!(
            "{ENGINES}\n[[sessions]]\nname='a'\nsource_lang='uk'\ntarget_lang='en'\n\
             input={{kind='null'}}\noutput={{kind='null'}}\nast='ast'\ntts='tts'\n"
        );
        let (ev, out) = run(&toml);
        let lines = ["Один.", "Два три.", "Чотири п'ять шість."];
        assert_eq!(finals(&ev), lines.map(|l| format!("[en] {l}")));
        let heard: Vec<&str> = ev
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Transcript { text, is_final: true, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(heard, lines);
        // the translation carries its source
        let sources: Vec<&str> = ev
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Translation { source, is_final: true, .. } => Some(source.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(sources, lines);
        // "Два три." grows word by word before it is final
        assert!(ev.iter().any(|e| matches!(&e.kind, EventKind::Transcript { text, is_final: false, .. } if text == "Два")));
        for stage in ["ast_first", "ast", "end_to_end"] {
            let n = count(&ev, |k| matches!(k, EventKind::Latency { stage: s, .. } if s == stage));
            assert_eq!(n, 3, "{stage}");
        }
        assert!(matches!(&ev[0].kind, EventKind::SessionStarted { engines, .. } if engines == "stub-ast → stub-tts"));
        assert!(*out.finished.lock());
        assert!(out.buffer.lock().len() > 48_000, "output too short");
    }

    /// An utterance the engine finds nothing in is neither shown nor spoken.
    #[test]
    fn ast_says_nothing_for_an_empty_result() {
        struct Silent;
        impl AstEngine for Silent {
            fn name(&self) -> &str {
                "silent"
            }
            fn sample_rate(&self) -> u32 {
                16_000
            }
            fn start_session(&self, _: &StreamParams) -> crate::Result<Box<dyn AstSession>> {
                struct S;
                impl AstSession for S {
                    fn translate(
                        &mut self,
                        _: &[f32],
                        _: &mut dyn FnMut(&AstResult) -> ControlFlow<()>,
                    ) -> crate::Result<AstResult> {
                        Ok(AstResult::default())
                    }
                }
                Ok(Box::new(S))
            }
        }
        let spec = SessionSpec {
            params: StreamParams::new("s", "uk", "en"),
            speed: 1.0,
            vad: Default::default(),
            catch_up: Default::default(),
            early_speech: Default::default(),
            processor: Processor::Ast { ast: Arc::new(Silent), tts: Arc::new(crate::stub::StubTts::new(16_000)) },
            echo: None,
        };
        let input = MemoryInput::new(16_000, speech_like_signal(16_000, 2), false, "synthetic");
        let output = MemoryOutput::new(16_000);
        let (tx, rx) = crossbeam_channel::unbounded();
        spawn_session(spec, Box::new(input), Box::new(output.clone()), tx).unwrap().join().unwrap();
        let ev: Vec<Event> = rx.try_iter().collect();
        assert_eq!(count(&ev, |k| matches!(k, EventKind::Latency { stage, .. } if stage == "ast")), 2);
        assert_eq!(count(&ev, |k| matches!(k, EventKind::Transcript { .. } | EventKind::Translation { .. })), 0);
        assert_eq!(count(&ev, |k| matches!(k, EventKind::Speaking { .. })), 0);
        assert!(output.buffer.lock().is_empty());
    }

    #[test]
    fn stop_ends_a_realtime_session_quickly() {
        let cfg = Config::example();
        let engines = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &engines).unwrap();
        let input = MemoryInput::new(16_000, speech_like_signal(16_000, 20), true, "rt");
        let (tx, _rx) = crossbeam_channel::unbounded();
        let h = spawn_session(spec, Box::new(input), Box::new(MemoryOutput::new(16_000)), tx).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let t0 = Instant::now();
        h.stop();
        h.join().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2));
    }

    /// A stop does not wait for an AST call to finish: the engine is told
    /// to stop at its next partial result.
    #[test]
    fn stop_cuts_a_long_ast_call_short() {
        struct Slow;
        impl AstEngine for Slow {
            fn name(&self) -> &str {
                "slow"
            }
            fn sample_rate(&self) -> u32 {
                16_000
            }
            fn start_session(&self, _: &StreamParams) -> crate::Result<Box<dyn AstSession>> {
                struct S;
                impl AstSession for S {
                    fn translate(
                        &mut self,
                        _: &[f32],
                        on_partial: &mut dyn FnMut(&AstResult) -> ControlFlow<()>,
                    ) -> crate::Result<AstResult> {
                        // 30 s of "generation" unless told to stop
                        let mut r = AstResult { source: "slow".into(), translation: String::new() };
                        for i in 0..3000 {
                            r.translation = format!("word{i}");
                            if on_partial(&r).is_break() {
                                break;
                            }
                            std::thread::sleep(Duration::from_millis(10));
                        }
                        Ok(r)
                    }
                }
                Ok(Box::new(S))
            }
        }
        let spec = SessionSpec {
            params: StreamParams::new("s", "uk", "en"),
            speed: 1.0,
            vad: Default::default(),
            catch_up: Default::default(),
            early_speech: Default::default(),
            processor: Processor::Ast { ast: Arc::new(Slow), tts: Arc::new(crate::stub::StubTts::new(16_000)) },
            echo: None,
        };
        let input = MemoryInput::new(16_000, speech_like_signal(16_000, 2), false, "synthetic");
        let (tx, rx) = crossbeam_channel::unbounded();
        let h = spawn_session(spec, Box::new(input), Box::new(MemoryOutput::new(16_000)), tx).unwrap();
        // wait until the engine is busy with the first utterance
        let busy = rx.iter().any(|e| matches!(e.kind, EventKind::Translation { is_final: false, .. }));
        assert!(busy);
        let t0 = Instant::now();
        h.stop();
        h.join().unwrap();
        assert!(t0.elapsed() < Duration::from_secs(2), "stop took {:?}", t0.elapsed());
        // a stop, not a failure
        let rest: Vec<Event> = rx.try_iter().collect();
        assert_eq!(count(&rest, |k| matches!(k, EventKind::Error { .. })), 0, "{rest:?}");
        assert!(rest.iter().any(|e| matches!(&e.kind, EventKind::SessionStopped { reason } if reason == "stopped")));
    }

    #[test]
    fn common_prefix() {
        assert_eq!(common_prefix_len("Доброе утро", "Доброе утро всем"), "Доброе утро".len());
        assert_eq!(common_prefix_len("Добрый день", "Доброе утро"), "Добр".len());
        assert_eq!(common_prefix_len("abc", ""), 0);
    }

    /// A speaker talks without pauses in 8 s utterances; each translation
    /// takes 1.4x as long to say and arrives sentence by sentence from 1.5 s
    /// after the utterance ends. Simulates TTS (instant) and playback in
    /// 10 ms steps: the speed must settle and the audio must not stop.
    #[test]
    fn monologue_is_spoken_at_a_steady_speed_without_gaps() {
        const L: u64 = 8000; // utterance length, ms
        const SENTENCES: u64 = 7;
        const SENTENCE_MS: u64 = L * 14 / 10 / SENTENCES; // at 1x
        let arrives = |u: u64, i: u64| L * (u + 1) + 1500 + 300 * i;
        let allowed = 3000u64;
        let (mut next, mut backlog, mut speed) = ((0u64, 0u64), 0f32, 1.0f32);
        let mut queue: std::collections::VecDeque<(u64, u64)> = Default::default();
        let (mut speeds, mut gaps, mut silent, mut started) = (Vec::new(), Vec::new(), 0u64, false);
        for now in (0..L * 14).step_by(10) {
            while next.0 < 12 && arrives(next.0, next.1) <= now {
                queue.push_back(next);
                next = if next.1 + 1 == SENTENCES { (next.0 + 1, 0) } else { (next.0, next.1 + 1) };
            }
            while let Some((u, i)) = queue.pop_front() {
                // plan as tts_stage does: this sentence, then the queue
                let mut plan: Vec<Due> = Vec::new();
                for (u2, i2) in std::iter::once((u, i)).chain(queue.iter().copied()) {
                    let to_come = if (u2, i2) == (u, i) || queue.back() == Some(&(u2, i2)) {
                        // what of this utterance has not arrived yet
                        let arrived = queue.iter().filter(|q| q.0 == u2).map(|q| q.1).max().unwrap_or(i2);
                        (SENTENCES - 1 - arrived) * SENTENCE_MS
                    } else {
                        0
                    };
                    match plan.last_mut() {
                        Some(d) if d.utterance == u2 => {
                            d.speech_ms += SENTENCE_MS;
                            d.to_come_ms = to_come;
                        }
                        _ => plan.push(Due {
                            utterance: u2,
                            due_ms: (L * (u2 + 2) + allowed).saturating_sub(now),
                            speech_ms: SENTENCE_MS,
                            to_come_ms: to_come,
                        }),
                    }
                }
                let target = needed_speed(backlog as u64, &plan, 1.0).clamp(1.0, 4.0);
                speed = next_speed(speed, target, backlog >= 300.0);
                if u >= 3 {
                    speeds.push(speed);
                }
                backlog += SENTENCE_MS as f32 / speed;
            }
            if backlog > 0.0 {
                started = true;
                if silent >= 300 && now > L * 3 {
                    gaps.push(silent);
                }
                silent = 0;
                backlog = (backlog - 10.0).max(0.0);
            } else if started {
                silent += 10;
            }
        }
        let (lo, hi) = speeds.iter().fold((f32::MAX, 0f32), |(a, b), &s| (a.min(s), b.max(s)));
        assert!(lo >= 1.1 && hi <= 1.8, "speeds {speeds:?}");
        assert!(hi - lo <= 0.5, "speeds {speeds:?}");
        assert!(gaps.iter().all(|&g| g < 1000), "gaps {gaps:?}");
    }

    #[test]
    fn planned_speed() {
        let due = |utterance, due_ms, speech_ms, to_come_ms| Due { utterance, due_ms, speech_ms, to_come_ms };
        // a short reply after a pause fits: 1x
        assert!(needed_speed(0, &[due(0, 4000, 2000, 0)], 1.0) <= 1.0);
        // 11.2 s of translation for an 8 s utterance, 9.5 s left: ~1.2x
        let n = needed_speed(0, &[due(0, 9500, 1500, 9700)], 1.0);
        assert!((n - 1.18).abs() < 0.02, "{n}");
        // a second utterance queued behind counts too
        let n2 = needed_speed(0, &[due(0, 9500, 1500, 9700), due(1, 17_500, 11_200, 0)], 1.0);
        assert!(n2 > n, "{n2}");
        // already late
        assert!(needed_speed(5000, &[due(0, 1000, 3000, 0)], 1.0).is_infinite());
    }

    #[test]
    fn speed_changes_gradually_while_playing() {
        assert_eq!(next_speed(1.0, 4.0, true), 1.25);
        assert_eq!(next_speed(4.0, 1.0, true), 3.75);
        assert_eq!(next_speed(1.2, 1.4, true), 1.4);
        assert_eq!(next_speed(1.4, 1.45, true), 1.4); // too small to bother
        assert_eq!(next_speed(1.0, 4.0, false), 4.0);
    }

    #[test]
    fn processing_time_leans_slow() {
        let mut p = ProcessingTime::default();
        p.learn(Duration::from_millis(2000));
        p.learn(Duration::from_millis(4000));
        assert_eq!(p.estimate(), Duration::from_millis(4000));
        p.learn(Duration::from_millis(2000));
        assert_eq!(p.estimate(), Duration::from_millis(3800));
    }

    /// What a session with stub engines speaks, piece by piece, for one
    /// recognized phrase: through the cascade, or with `ast` through the
    /// speech → translated text chain.
    fn spoken_pieces(script: &str, ast: bool) -> (Vec<String>, Vec<Event>) {
        let chain = if ast { "ast='ast'" } else { "asr='asr'\nmt='mt'" };
        let toml = format!(
            "[engines.asr]\nrole='asr'\nkind='stub'\nscript=['{script}']\n\
             [engines.mt]\nrole='mt'\nkind='stub'\n\
             [engines.ast]\nrole='ast'\nkind='stub'\nscript=['{script}']\n\
             [engines.tts]\nrole='tts'\nkind='stub'\nsample_rate=16000\n\
             [[sessions]]\nname='c'\ninput={{kind='null'}}\noutput={{kind='null'}}\n{chain}\ntts='tts'\n"
        );
        let cfg = Config::from_toml_str(&toml).unwrap();
        let engines = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &engines).unwrap();
        let input = MemoryInput::new(16_000, speech_like_signal(16_000, 1), false, "synthetic");
        let (tx, rx) = crossbeam_channel::unbounded();
        spawn_session(spec, Box::new(input), Box::new(MemoryOutput::new(16_000)), tx).unwrap().join().unwrap();
        let ev: Vec<Event> = rx.try_iter().collect();
        let spoken = ev
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Speaking { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        (spoken, ev)
    }

    /// A translation goes to TTS in pieces while MT still runs: at sentence
    /// ends, and without punctuation after a few words. End-to-end is
    /// measured once per utterance.
    #[test]
    fn translation_is_spoken_in_pieces() {
        for ast in [false, true] {
            let (spoken, ev) = spoken_pieces("One two three. Four five six. Seven eight.", ast);
            assert_eq!(spoken, ["[en] One two three.", "Four five six.", "Seven eight."], "ast: {ast}");
            assert_eq!(count(&ev, |k| matches!(k, EventKind::Latency { stage, .. } if stage == "end_to_end")), 1);
            let (spoken, _) = spoken_pieces("one two three four five six seven eight nine ten", ast);
            assert_eq!(spoken, ["[en] one two three four five", "six seven eight nine ten"], "ast: {ast}");
        }
    }

    /// Twelve long phrases arrive at once; each is spoken in two pieces (its
    /// first 6 words go to TTS early, then the rest). Runs the session into a
    /// file-like or a real-time output and returns (events, seconds of audio).
    fn twelve_phrases(speed: f32, catch_up: &str, realtime: bool) -> (Vec<Event>, f32) {
        let phrase = "This phrase is long enough to take about three seconds to say aloud.";
        let toml = format!(
            "[engines.asr]\nrole='asr'\nkind='stub'\nscript=['{phrase}']\n\
             [engines.mt]\nrole='mt'\nkind='stub'\n\
             [engines.tts]\nrole='tts'\nkind='stub'\nsample_rate=16000\n\
             [[sessions]]\nname='c'\ninput={{kind='null'}}\noutput={{kind='null'}}\nasr='asr'\nmt='mt'\ntts='tts'\nspeed={speed}\n\
             [sessions.catch_up]\n{catch_up}\n"
        );
        let cfg = Config::from_toml_str(&toml).unwrap();
        cfg.validate().unwrap();
        let engines = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &engines).unwrap();
        let input = MemoryInput::new(16_000, speech_like_signal(16_000, 12), false, "synthetic");
        let output = if realtime { MemoryOutput::realtime(16_000) } else { MemoryOutput::new(16_000) };
        let (tx, rx) = crossbeam_channel::unbounded();
        spawn_session(spec, Box::new(input), Box::new(output.clone()), tx).unwrap().join().unwrap();
        let secs = output.buffer.lock().len() as f32 / 16_000.0;
        (rx.try_iter().collect(), secs)
    }

    fn count(ev: &[Event], f: impl Fn(&EventKind) -> bool) -> usize {
        ev.iter().filter(|e| f(&e.kind)).count()
    }

    /// By default nothing is skipped: the backlog is spoken faster instead.
    #[test]
    fn falls_behind_then_speaks_faster() {
        let (_, normal) = twelve_phrases(1.0, "", false);
        let (ev, fast) = twelve_phrases(1.0, "", true);
        assert_eq!(count(&ev, |k| matches!(k, EventKind::Speaking { .. })), 24);
        assert_eq!(count(&ev, |k| matches!(k, EventKind::Skipped { .. })), 0);
        // up to 3x by default: most of the queue is spoken much faster
        assert!(fast < normal * 0.55, "{fast:.1} s vs {normal:.1} s at 1x");
        // Later phrases waited behind earlier ones, and end_to_end includes that.
        let waits: Vec<u64> = ev
            .iter()
            .filter_map(|e| match &e.kind {
                EventKind::Latency { stage, ms } if stage == "playback_wait" => Some(*ms),
                _ => None,
            })
            .collect();
        assert_eq!(waits.len(), 12);
        assert!(*waits.last().unwrap() > 1000, "{waits:?}");
    }

    /// The session's `speed` applies to every output, by time-stretching.
    #[test]
    fn session_speed_stretches_speech() {
        let (_, normal) = twelve_phrases(1.0, "", false);
        let (_, fast) = twelve_phrases(2.0, "", false);
        assert!((fast / normal - 0.5).abs() < 0.03, "{fast:.2} s vs {normal:.2} s");
    }

    /// With `skip_after_ms`, the listener is never more than that (plus one
    /// phrase) behind.
    #[test]
    fn skips_when_configured() {
        let (ev, secs) =
            twelve_phrases(1.0, "allowed_delay_ms=1000\nmax_speedup=1.5\nskip_after_ms=5000", true);
        let spoken = count(&ev, |k| matches!(k, EventKind::Speaking { .. }));
        let skipped = count(&ev, |k| matches!(k, EventKind::Skipped { .. }));
        assert_eq!(spoken + skipped, 24);
        assert!(skipped >= 12, "spoken {spoken}, skipped {skipped}");
        assert!(secs < 5.0 + 4.0, "{secs:.1} s queued");
    }
}
