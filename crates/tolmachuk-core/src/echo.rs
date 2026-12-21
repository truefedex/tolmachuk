//! Acoustic echo cancellation: what Tolmachuk itself plays to speakers is
//! removed from a microphone that hears it.
//!
//! ```text
//!  output device callback ─► EchoSource ─┐            (every sample handed to the
//!  (speakers of any session)             │             device, silence included)
//!                                        ▼
//!                                     EchoBus ─► EchoReader ─► CaptureChain of a session
//!                                                              that listens to a microphone:
//!                                                  mic ─► 16 kHz ─► canceller ─► VAD
//! ```
//!
//! The reference is taken in the output device's callback, not where the
//! pipeline writes, because a device buffer may hold seconds of speech
//! ahead of what is heard. Only physical outputs feed the bus (never a
//! virtual mic: that goes into the call, not into the room).
//!
//! The canceller itself (WebRTC AEC3) lives in `tolmachuk-aec`; this module
//! has only the plumbing and the [`EchoCanceller`] trait, so the core stays
//! free of DSP dependencies. Reference frames are passed to the canceller
//! as they arrive, spread evenly between the microphone's frames: AEC3
//! buffers the reference and finds the delay itself.

use crate::audio::{rms, LinearResampler};
use crate::vad::{VadConfig, VadEvent, VadSegmenter};
use parking_lot::Mutex;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// The rate echo cancellation runs at.
pub const ECHO_RATE: u32 = 16_000;
/// One frame: 10 ms at [`ECHO_RATE`].
pub const ECHO_FRAME: usize = ECHO_RATE as usize / 100;
/// Reference a reader keeps at most (its capture stalled): the oldest goes.
const MAX_QUEUED: usize = ECHO_RATE as usize; // 1 s
/// A source's ring: a few seconds of device audio between two pulls.
const SOURCE_SECONDS: usize = 4;
/// The reference counts as playing (for the VAD guard) while a frame this
/// loud was rendered in the last [`GUARD_HOLD_FRAMES`].
const GUARD_LEVEL_DBFS: f32 = -50.0;
const GUARD_HOLD_FRAMES: u32 = 30; // 300 ms
/// AEC3 needs a few seconds of played sound to converge: until then the
/// guard is this much stronger...
const WARMUP_EXTRA_DB: f32 = 12.0;
/// ...for this many frames of reference that counts as playing.
const WARMUP_FRAMES: u32 = 500; // 5 s
/// The microphone counts as hearing the speakers (so the guard applies)
/// while cancellation makes it this much quieter...
const HEARD_REMOVAL_DB: f32 = 6.0;
/// ...and until this many frames of playing were measured: with
/// headphones the canceller removes little, and the guard would only cost
/// quiet speech.
const MEASURE_FRAMES: u32 = 100; // 1 s
/// Averaging of the measured removal: about 2 s of playing.
const REMOVAL_ALPHA: f64 = 1.0 / 200.0;

/// Removes the echo of a reference signal from a microphone signal, one
/// [`ECHO_FRAME`] at a time, at [`ECHO_RATE`].
pub trait EchoCanceller: Send {
    /// A frame of what was played (call it for every reference frame, in order).
    fn render(&mut self, reference: &[f32]);
    /// A frame of the microphone, cleaned in place.
    fn capture(&mut self, mic: &mut [f32]);
    fn stats(&self) -> Option<EchoStats> {
        None
    }
}

/// How well the canceller is doing, for logs and tuning. Taken while
/// Tolmachuk plays (estimates fade in silence).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EchoStats {
    /// How much quieter the microphone got, dB, measured over the last
    /// seconds of playing (near-end speech lowers it).
    pub removed_db: Option<f32>,
    /// The canceller's own estimate of its echo return loss enhancement, dB.
    pub erle_db: Option<f32>,
    /// Delay between the reference and its echo, ms.
    pub delay_ms: Option<i32>,
}

impl std::fmt::Display for EchoStats {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.removed_db {
            Some(r) => write!(f, "removes {r:.1} dB")?,
            None => write!(f, "nothing played yet")?,
        }
        if let Some(e) = self.erle_db {
            write!(f, " (its estimate {e:.1} dB)")?;
        }
        if let Some(d) = self.delay_ms {
            write!(f, ", echo delay {d} ms")?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ bus ----

/// What the output devices played, for every session that cancels echo.
/// Create it before the devices open: sources and readers may come in any
/// order.
#[derive(Default)]
pub struct EchoBus {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    sources: Vec<SourceState>,
    /// Per reader: reference not taken yet; `None` once it is dropped.
    readers: Vec<Option<VecDeque<f32>>>,
    mixed: Vec<f32>,
}

struct SourceState {
    cons: HeapCons<f32>,
    rs: LinearResampler,
    /// The first pull drops what piled up before anyone read it.
    fresh: bool,
    buf: Vec<f32>,
    tmp: Vec<f32>,
}

impl EchoBus {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// A feed for one output device playing at `rate` (mono).
    pub fn add_source(&self, rate: u32) -> EchoSource {
        let (prod, cons) = HeapRb::<f32>::new((rate as usize * SOURCE_SECONDS).max(ECHO_FRAME)).split();
        self.inner.lock().sources.push(SourceState {
            cons,
            rs: LinearResampler::new(rate.max(1), ECHO_RATE),
            fresh: true,
            buf: Vec::new(),
            tmp: Vec::new(),
        });
        EchoSource { prod, dropped: Arc::new(AtomicU64::new(0)) }
    }

    /// A reader for one session; it gets everything played from now on.
    pub fn reader(self: &Arc<Self>) -> EchoReader {
        let mut inner = self.inner.lock();
        inner.pump(); // what was played until now goes to the others only
        inner.readers.push(Some(VecDeque::new()));
        EchoReader { bus: self.clone(), id: inner.readers.len() - 1 }
    }

    pub fn source_count(&self) -> usize {
        self.inner.lock().sources.len()
    }
}

impl Inner {
    /// Moves what the sources played since the last pump to every reader.
    fn pump(&mut self) {
        self.mixed.clear();
        for s in &mut self.sources {
            let n = s.cons.occupied_len();
            s.tmp.resize(n, 0.0);
            let got = s.cons.pop_slice(&mut s.tmp);
            s.tmp.truncate(got);
            if s.fresh {
                s.fresh = false;
                continue;
            }
            s.buf.clear();
            s.rs.process(&s.tmp, &mut s.buf);
            // Mix from the start: sources run in real time, so what each
            // gave since the last pump covers about the same time.
            if self.mixed.len() < s.buf.len() {
                self.mixed.resize(s.buf.len(), 0.0);
            }
            for (m, x) in self.mixed.iter_mut().zip(&s.buf) {
                *m += x;
            }
        }
        if self.mixed.is_empty() {
            return;
        }
        for q in self.readers.iter_mut().flatten() {
            q.extend(self.mixed.iter().copied());
            let over = q.len().saturating_sub(MAX_QUEUED);
            q.drain(..over);
        }
    }
}

/// The output device's side of the bus: real-time safe, never blocks.
pub struct EchoSource {
    prod: HeapProd<f32>,
    dropped: Arc<AtomicU64>,
}

impl EchoSource {
    /// One sample handed to the device (mono; silence too, so the timeline
    /// stays continuous).
    #[inline]
    pub fn push(&mut self, sample: f32) {
        if self.prod.try_push(sample).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// One session's view of the bus.
pub struct EchoReader {
    bus: Arc<EchoBus>,
    id: usize,
}

impl EchoReader {
    /// Appends the reference played since the last call to `out`.
    pub fn pull(&mut self, out: &mut VecDeque<f32>) {
        let mut inner = self.bus.inner.lock();
        inner.pump();
        if let Some(Some(q)) = inner.readers.get_mut(self.id) {
            out.extend(q.drain(..));
        }
    }

    /// Forgets what was played so far.
    pub fn discard(&mut self) {
        let mut inner = self.bus.inner.lock();
        inner.pump();
        if let Some(Some(q)) = inner.readers.get_mut(self.id) {
            q.clear();
        }
    }
}

impl Drop for EchoReader {
    fn drop(&mut self) {
        if let Some(slot) = self.bus.inner.lock().readers.get_mut(self.id) {
            *slot = None;
        }
    }
}

// -------------------------------------------------------- capture chain ----

/// Echo cancellation for one session.
pub struct EchoSetup {
    pub reader: EchoReader,
    pub canceller: Box<dyn EchoCanceller>,
    /// While Tolmachuk plays, a phrase starts only if the cleaned microphone
    /// is this much louder than the VAD would otherwise need.
    pub guard_db: f32,
}

/// One microphone frame after cancellation, as [`EchoProcessor::push`]
/// hands it on.
pub struct CleanFrame<'a> {
    /// What the microphone heard ([`ECHO_FRAME`] samples at [`ECHO_RATE`]).
    pub raw: &'a [f32],
    /// The same with the echo removed.
    pub clean: &'a [f32],
    /// Whether Tolmachuk was playing (the reference was loud lately).
    pub playing: bool,
    /// How much louder than usual the microphone must be to start a
    /// phrase now (see [`EchoSetup::guard_db`]).
    pub guard_db: f32,
}

/// Echo cancellation of a microphone at any rate: resamples it to
/// [`ECHO_RATE`] and runs the canceller frame by frame, with the reference
/// the bus has for it.
pub struct EchoProcessor {
    setup: EchoSetup,
    to_echo: LinearResampler,
    mic: Vec<f32>,
    raw: Vec<f32>,
    reference: VecDeque<f32>,
    frame: Vec<f32>,
    started: bool,
    /// Frames left during which the reference counts as playing.
    guard_frames: u32,
    /// Frames of playing reference the canceller has had so far.
    heard_frames: u32,
    /// Average energy of the microphone while playing, before and after
    /// cancellation, and over how many frames.
    raw_avg: f64,
    clean_avg: f64,
    measured: u32,
    /// The canceller's statistics, taken while playing.
    last_stats: Option<EchoStats>,
}

impl EchoProcessor {
    pub fn new(input_rate: u32, setup: EchoSetup) -> Self {
        Self {
            setup,
            to_echo: LinearResampler::new(input_rate, ECHO_RATE),
            mic: Vec::new(),
            raw: Vec::with_capacity(ECHO_FRAME),
            reference: VecDeque::new(),
            frame: Vec::with_capacity(ECHO_FRAME),
            started: false,
            guard_frames: 0,
            heard_frames: 0,
            raw_avg: 0.0,
            clean_avg: 0.0,
            measured: 0,
            last_stats: None,
        }
    }

    /// How the canceller did while Tolmachuk last played.
    pub fn stats(&self) -> Option<EchoStats> {
        let mut s = self.last_stats.clone().unwrap_or_default();
        s.removed_db = self.removal_db();
        Some(s)
    }

    /// How much quieter cancellation made the microphone while playing.
    fn removal_db(&self) -> Option<f32> {
        (self.measured > 0).then(|| (10.0 * (self.raw_avg.max(1e-18) / self.clean_avg.max(1e-18)).log10()) as f32)
    }

    /// Whether the microphone hears the speakers, as far as is known.
    fn hears_speakers(&self) -> bool {
        self.measured < MEASURE_FRAMES || self.removal_db().is_some_and(|r| r >= HEARD_REMOVAL_DB)
    }

    /// How much louder than usual the microphone must be to start a phrase
    /// now: `guard_db` while Tolmachuk plays, more while the canceller is
    /// still learning the room, nothing when it is quiet or the guard is off.
    fn guard_db(&self) -> f32 {
        let g = self.setup.guard_db;
        if g <= 0.0 || self.guard_frames == 0 || !self.hears_speakers() {
            0.0
        } else if self.heard_frames < WARMUP_FRAMES {
            g + WARMUP_EXTRA_DB
        } else {
            g
        }
    }

    /// Microphone samples at the input rate; `each` gets every complete
    /// frame, cleaned.
    pub fn push(&mut self, samples: &[f32], mut each: impl FnMut(CleanFrame)) {
        if !self.started {
            // what played before the microphone was first read has no
            // counterpart in it
            self.started = true;
            self.setup.reader.discard();
        }
        self.to_echo.process(samples, &mut self.mic);
        self.setup.reader.pull(&mut self.reference);
        let mut frames = self.mic.len() / ECHO_FRAME;
        let mut at = 0;
        while frames > 0 {
            // spread the reference evenly over the microphone's frames
            let waiting = self.reference.len() / ECHO_FRAME;
            for _ in 0..waiting.div_ceil(frames) {
                self.frame.clear();
                self.frame.extend(self.reference.drain(..ECHO_FRAME));
                if 20.0 * rms(&self.frame).max(1e-9).log10() > GUARD_LEVEL_DBFS {
                    self.guard_frames = GUARD_HOLD_FRAMES;
                    self.heard_frames = self.heard_frames.saturating_add(1);
                } else {
                    self.guard_frames = self.guard_frames.saturating_sub(1);
                }
                self.setup.canceller.render(&self.frame);
            }
            let frame = &mut self.mic[at..at + ECHO_FRAME];
            self.raw.clear();
            self.raw.extend_from_slice(frame);
            self.setup.canceller.capture(frame);
            if self.guard_frames > 0 {
                let energy = |x: &[f32]| x.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / x.len() as f64;
                let (r, c) = (energy(&self.raw), energy(&self.mic[at..at + ECHO_FRAME]));
                let a = if self.measured == 0 { 1.0 } else { REMOVAL_ALPHA.max(1.0 / (self.measured as f64 + 1.0)) };
                self.raw_avg += a * (r - self.raw_avg);
                self.clean_avg += a * (c - self.clean_avg);
                self.measured = self.measured.saturating_add(1);
                if self.measured % 50 == 0 {
                    self.last_stats = self.setup.canceller.stats();
                }
            }
            let guard_db = self.guard_db();
            each(CleanFrame { raw: &self.raw, clean: &self.mic[at..at + ECHO_FRAME], playing: self.guard_frames > 0, guard_db });
            at += ECHO_FRAME;
            frames -= 1;
        }
        self.mic.drain(..at);
    }
}

/// What the capture thread does with the microphone: (echo cancellation),
/// resampling to the engine's rate, VAD. Separate from the thread, so it
/// can be tested on buffers.
pub struct CaptureChain {
    to_proc: LinearResampler,
    echo: Option<(EchoProcessor, LinearResampler)>,
    vad: VadSegmenter,
    buf: Vec<f32>,
}

impl CaptureChain {
    pub fn new(input_rate: u32, proc_rate: u32, vad: VadConfig, echo: Option<EchoSetup>) -> Self {
        Self {
            to_proc: LinearResampler::new(input_rate, proc_rate),
            echo: echo.map(|setup| (EchoProcessor::new(input_rate, setup), LinearResampler::new(ECHO_RATE, proc_rate))),
            vad: VadSegmenter::new(vad, proc_rate),
            buf: Vec::new(),
        }
    }

    pub fn cancels_echo(&self) -> bool {
        self.echo.is_some()
    }

    pub fn echo_stats(&self) -> Option<EchoStats> {
        self.echo.as_ref().and_then(|(e, _)| e.stats())
    }

    /// Microphone samples at the input rate.
    pub fn push(&mut self, samples: &[f32], out: &mut Vec<VadEvent>) {
        let Some((echo, from_echo)) = self.echo.as_mut() else {
            self.buf.clear();
            self.to_proc.process(samples, &mut self.buf);
            self.vad.push(&self.buf, out);
            return;
        };
        let (vad, buf) = (&mut self.vad, &mut self.buf);
        echo.push(samples, |f| {
            buf.clear();
            from_echo.process(f.clean, buf);
            vad.set_extra_threshold_db(f.guard_db);
            vad.push(buf, out);
        });
    }

    /// End of input: close an open utterance.
    pub fn flush(&mut self, out: &mut Vec<VadEvent>) {
        self.vad.flush(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::speech_like_signal;

    fn level_db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    #[test]
    fn readers_get_what_sources_played_from_when_they_joined() {
        let bus = EchoBus::new();
        let mut a = bus.reader();
        let mut src = bus.add_source(48_000);
        // before the first pump: dropped as stale
        for _ in 0..480 {
            src.push(0.5);
        }
        let mut got = VecDeque::new();
        a.pull(&mut got);
        assert!(got.is_empty());
        for _ in 0..4800 {
            src.push(0.25);
        }
        let mut b = bus.reader(); // joins now: sees only what comes after
        a.pull(&mut got);
        assert!((got.len() as i64 - 1600).abs() <= 2, "48k -> 16k: {}", got.len());
        assert!(got.iter().skip(1).all(|&x| (x - 0.25).abs() < 1e-6));
        let mut got_b = VecDeque::new();
        b.pull(&mut got_b);
        assert!(got_b.is_empty(), "{}", got_b.len());

        // two sources mix; both readers get it
        let mut src2 = bus.add_source(16_000);
        src2.push(0.0);
        a.pull(&mut got); // src2's first pump drops its stale sample
        got.clear();
        for _ in 0..480 {
            src.push(0.25);
        }
        for _ in 0..160 {
            src2.push(0.5);
        }
        a.pull(&mut got);
        b.pull(&mut got_b);
        assert_eq!(got.len(), got_b.len());
        assert!(got.iter().skip(2).take(150).all(|&x| (x - 0.75).abs() < 1e-3), "{:?}", got.iter().take(8).collect::<Vec<_>>());
    }

    #[test]
    fn a_stalled_reader_keeps_at_most_a_second() {
        let bus = EchoBus::new();
        let mut r = bus.reader();
        let mut src = bus.add_source(16_000);
        r.discard();
        for round in 0..3 {
            for _ in 0..16_000 {
                src.push(round as f32);
            }
            // someone else pumps, this reader does not read
            let mut other = bus.reader();
            other.discard();
        }
        let mut got = VecDeque::new();
        r.pull(&mut got);
        assert_eq!(got.len(), MAX_QUEUED);
        assert!(got.iter().all(|&x| x == 2.0), "the newest second is kept");
    }

    /// Knows the room: subtracts the reference it was given `delay` frames
    /// earlier, at `gain`.
    struct Perfect {
        past: VecDeque<Vec<f32>>,
        delay: usize,
        gain: f32,
    }

    impl EchoCanceller for Perfect {
        fn render(&mut self, reference: &[f32]) {
            self.past.push_back(reference.to_vec());
        }
        fn capture(&mut self, mic: &mut [f32]) {
            if self.past.len() > self.delay {
                let r = self.past.pop_front().unwrap();
                for (m, x) in mic.iter_mut().zip(r) {
                    *m -= self.gain * x;
                }
            }
        }
    }

    /// A room: what the speaker plays reaches the microphone `delay` frames
    /// later, at `gain`; `near` is the person at the microphone.
    fn run_room(near: &[f32], far: &[f32], cancel: bool, gain: f32) -> (Vec<VadEvent>, Vec<f32>) {
        const DELAY: usize = 3;
        let bus = EchoBus::new();
        let reader = bus.reader();
        let mut src = bus.add_source(ECHO_RATE);
        let echo = cancel.then(|| EchoSetup {
            reader,
            canceller: Box::new(Perfect { past: VecDeque::new(), delay: DELAY, gain }),
            guard_db: 6.0,
        });
        let mut chain = CaptureChain::new(ECHO_RATE, ECHO_RATE, VadConfig::default(), echo);
        let mut ev = Vec::new();
        let mut heard = Vec::new();
        let n = near.len().max(far.len());
        let at = |x: &[f32], i: usize| x.get(i).copied().unwrap_or(0.0);
        // the first push only starts the chain (stale reference is dropped)
        chain.push(&[], &mut ev);
        // 20 ms blocks of speaker and microphone, as devices deliver them
        for start in (0..n).step_by(320) {
            let end = (start + 320).min(n);
            for i in start..end {
                src.push(at(far, i));
            }
            let mic: Vec<f32> = (start..end)
                .map(|i| at(near, i) + gain * if i >= DELAY * ECHO_FRAME { at(far, i - DELAY * ECHO_FRAME) } else { 0.0 })
                .collect();
            heard.extend_from_slice(&mic);
            chain.push(&mic, &mut ev);
        }
        chain.flush(&mut ev);
        (ev, heard)
    }

    fn starts(ev: &[VadEvent]) -> usize {
        ev.iter().filter(|e| matches!(e, VadEvent::SpeechStart)).count()
    }

    #[test]
    fn echo_alone_starts_no_phrase_once_cancelled() {
        let far = speech_like_signal(ECHO_RATE, 3);
        let quiet = vec![0.0f32; far.len()];
        let (ev, heard) = run_room(&quiet, &far, false, 0.5);
        assert!(level_db(&heard) > -40.0);
        assert!(starts(&ev) >= 3, "without cancelling the echo is heard as speech");
        let (ev, _) = run_room(&quiet, &far, true, 0.5);
        assert_eq!(starts(&ev), 0);
    }

    #[test]
    fn the_person_at_the_microphone_is_still_heard_over_the_echo() {
        let far = speech_like_signal(ECHO_RATE, 4);
        // the person speaks while the translation plays
        let mut near = vec![0.0f32; ECHO_RATE as usize];
        near.extend(speech_like_signal(ECHO_RATE, 1).iter().map(|x| x * 1.5));
        let (ev, _) = run_room(&near, &far, true, 0.5);
        assert!(starts(&ev) >= 1, "{ev:?}");
    }

    #[test]
    fn residual_echo_is_held_back_by_the_guard() {
        // a canceller that leaves the echo 20 dB down: quieter than speech,
        // above the noise floor
        struct Weak(VecDeque<Vec<f32>>);
        impl EchoCanceller for Weak {
            fn render(&mut self, r: &[f32]) {
                self.0.push_back(r.to_vec());
            }
            fn capture(&mut self, mic: &mut [f32]) {
                if self.0.len() > 3 {
                    let r = self.0.pop_front().unwrap();
                    for (m, x) in mic.iter_mut().zip(r) {
                        *m -= 0.9 * 0.5 * x;
                    }
                }
            }
        }
        let far = speech_like_signal(ECHO_RATE, 3);
        let run = |guard_db: f32| {
            let bus = EchoBus::new();
            let echo = EchoSetup { reader: bus.reader(), canceller: Box::new(Weak(VecDeque::new())), guard_db };
            let mut src = bus.add_source(ECHO_RATE);
            let vad = VadConfig { threshold_db: 12.0, min_level_dbfs: -60.0, ..VadConfig::default() };
            let mut chain = CaptureChain::new(ECHO_RATE, ECHO_RATE, vad, Some(echo));
            let mut ev = Vec::new();
            chain.push(&[], &mut ev);
            for start in (0..far.len()).step_by(320) {
                let end = (start + 320).min(far.len());
                far[start..end].iter().for_each(|&x| src.push(x));
                let mic: Vec<f32> = (start..end).map(|i| if i >= 480 { 0.5 * far[i - 480] } else { 0.0 }).collect();
                chain.push(&mic, &mut ev);
            }
            chain.flush(&mut ev);
            starts(&ev)
        };
        assert!(run(0.0) >= 1, "without the guard the residue triggers the VAD");
        assert_eq!(run(30.0), 0);
    }

    #[test]
    fn without_echo_it_is_the_plain_vad() {
        let x = speech_like_signal(48_000, 2);
        let mut chain = CaptureChain::new(48_000, 16_000, VadConfig::default(), None);
        let mut ev = Vec::new();
        for b in x.chunks(960) {
            chain.push(b, &mut ev);
        }
        chain.flush(&mut ev);
        assert_eq!(starts(&ev), 2);
        assert!(!chain.cancels_echo());
    }
}
