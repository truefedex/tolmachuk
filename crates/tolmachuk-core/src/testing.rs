//! In-memory endpoints and a synthetic speech-like signal, used by tests,
//! the `synthetic` endpoint and `tolmachukd dry-run`.

use crate::audio::{AudioChunk, AudioInput, AudioOutput, ReadResult};
use parking_lot::Mutex;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Bursts of a harmonic "voice" with a wobbling pitch, separated by quiet
/// noise-floor pauses. Not speech, but it has the energy envelope of speech,
/// which is what the VAD looks at.
pub fn speech_like_signal(sample_rate: u32, utterances: u32) -> Vec<f32> {
    let sr = sample_rate as f32;
    let mut out = Vec::new();
    let mut seed: u32 = 0x1234_5678;
    let mut noise = move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0
    };
    fn pause(out: &mut Vec<f32>, sr: f32, secs: f32, noise: &mut dyn FnMut() -> f32) {
        for _ in 0..(secs * sr) as usize {
            out.push(0.003 * noise());
        }
    }
    pause(&mut out, sr, 0.6, &mut noise);
    for u in 0..utterances {
        let dur = 1.2 + 0.4 * (u % 3) as f32;
        let n = (dur * sr) as usize;
        let f0 = 110.0 + 25.0 * (u % 4) as f32;
        let mut phase = 0.0f32;
        for i in 0..n {
            let t = i as f32 / sr;
            // syllable-rate amplitude modulation (~4 Hz) and pitch wobble
            let syll = 0.55 + 0.45 * (2.0 * std::f32::consts::PI * 4.0 * t).sin().abs();
            let f = f0 * (1.0 + 0.08 * (2.0 * std::f32::consts::PI * 1.3 * t).sin());
            phase += 2.0 * std::f32::consts::PI * f / sr;
            let voice: f32 = (1..=6).map(|h| (phase * h as f32).sin() / h as f32).sum();
            let edge = (i.min(n - i) as f32 / (0.03 * sr)).min(1.0);
            out.push(0.18 * syll * edge * voice + 0.003 * noise());
        }
        pause(&mut out, sr, 0.9, &mut noise);
    }
    out
}

/// Plays back a fixed buffer in blocks, optionally paced in real time.
pub struct MemoryInput {
    rate: u32,
    data: Vec<f32>,
    pos: usize,
    block: usize,
    realtime: bool,
    started: Option<Instant>,
    label: String,
}

impl MemoryInput {
    pub fn new(rate: u32, data: Vec<f32>, realtime: bool, label: impl Into<String>) -> Self {
        Self {
            rate,
            data,
            pos: 0,
            block: (rate / 50) as usize, // 20 ms blocks
            realtime,
            started: None,
            label: label.into(),
        }
    }
}

impl AudioInput for MemoryInput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, timeout: Duration) -> crate::Result<ReadResult> {
        if self.pos >= self.data.len() {
            return Ok(ReadResult::Eof);
        }
        if self.realtime {
            let started = *self.started.get_or_insert_with(Instant::now);
            let due = started + crate::audio::samples_to_duration(self.pos, self.rate);
            let now = Instant::now();
            if due > now {
                let wait = due - now;
                if wait > timeout {
                    std::thread::sleep(timeout);
                    return Ok(ReadResult::Timeout);
                }
                std::thread::sleep(wait);
            }
        }
        let end = (self.pos + self.block).min(self.data.len());
        let chunk = AudioChunk::new(self.rate, self.data[self.pos..end].to_vec());
        self.pos = end;
        Ok(ReadResult::Audio(chunk))
    }
    fn describe(&self) -> String {
        self.label.clone()
    }
}

/// Collects everything written into a shared buffer.
#[derive(Clone)]
pub struct MemoryOutput {
    rate: u32,
    realtime: bool,
    pub buffer: Arc<Mutex<Vec<f32>>>,
    pub finished: Arc<Mutex<bool>>,
}

impl MemoryOutput {
    pub fn new(rate: u32) -> Self {
        Self { rate, realtime: false, buffer: Arc::default(), finished: Arc::default() }
    }
    /// Pretends to be a device playing in real time (for catch-up tests).
    pub fn realtime(rate: u32) -> Self {
        Self { realtime: true, ..Self::new(rate) }
    }
}

impl AudioOutput for MemoryOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn write(&mut self, samples: &[f32]) -> crate::Result<()> {
        self.buffer.lock().extend_from_slice(samples);
        Ok(())
    }
    fn finish(&mut self) -> crate::Result<()> {
        *self.finished.lock() = true;
        Ok(())
    }
    fn describe(&self) -> String {
        "memory".into()
    }
    fn is_realtime(&self) -> bool {
        self.realtime
    }
}

/// A real-time device nobody plays: takes `room` samples, then `write`
/// waits (like a full virtual-mic buffer no call app reads), and `finish`
/// waits for it to drain, until the session is aborted.
pub struct StuckOutput {
    rate: u32,
    room: usize,
    abort: Arc<std::sync::atomic::AtomicBool>,
}

impl StuckOutput {
    pub fn new(rate: u32, room: usize) -> Self {
        Self { rate, room, abort: Arc::default() }
    }
    fn wait(&self) {
        while !self.abort.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl AudioOutput for StuckOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn write(&mut self, samples: &[f32]) -> crate::Result<()> {
        if samples.len() <= self.room {
            self.room -= samples.len();
        } else {
            self.room = 0;
            self.wait();
        }
        Ok(())
    }
    fn finish(&mut self) -> crate::Result<()> {
        self.wait();
        Ok(())
    }
    fn set_abort(&mut self, abort: Arc<std::sync::atomic::AtomicBool>) {
        self.abort = abort;
    }
    fn describe(&self) -> String {
        "stuck".into()
    }
    fn is_realtime(&self) -> bool {
        true
    }
}
