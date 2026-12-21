//! Voice activity detection and utterance segmentation.
//!
//! The prototype ships an adaptive energy VAD: cheap, zero dependencies, and
//! good enough on a headset mic. The real product should put Silero VAD (ONNX,
//! MIT) or the VAD built into the chosen streaming ASR behind the same
//! [`VadSegmenter`] interface.
//!
//! Segmentation matters for latency: the cascade translates per utterance, so
//! `hangover_ms` (how long a pause ends a phrase), `split_after_ms` /
//! `split_pause_ms` (a shorter pause, such as a breath, ends a long phrase) and
//! `max_utterance_ms` (forced split of long monologues) directly trade latency
//! against translation quality.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VadConfig {
    /// Analysis frame length.
    pub frame_ms: u32,
    /// A frame is voiced when it is this many dB above the tracked noise floor...
    pub threshold_db: f32,
    /// ...and louder than this absolute level.
    pub min_level_dbfs: f32,
    /// Voiced time needed before we believe speech started (rejects clicks).
    pub min_speech_ms: u32,
    /// Silence that ends an utterance.
    pub hangover_ms: u32,
    /// Once an utterance is this long, a pause of `split_pause_ms` already
    /// ends it, so a speaker who barely pauses is still translated in
    /// pieces of a few seconds (0 = off).
    pub split_after_ms: u32,
    pub split_pause_ms: u32,
    /// Audio kept from before the detected onset so first phonemes aren't cut.
    /// Streaming ASR also needs some lead-in after each reset: Nemotron 3.5
    /// returned nothing for a lone "Да" with 200-300 ms before it, and
    /// recognized it from 400 ms on.
    pub pre_roll_ms: u32,
    /// Force-split utterances longer than this.
    pub max_utterance_ms: u32,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            frame_ms: 20,
            threshold_db: 12.0,
            min_level_dbfs: -45.0,
            min_speech_ms: 100,
            hangover_ms: 450,
            split_after_ms: 4_000,
            split_pause_ms: 200,
            pre_roll_ms: 400,
            max_utterance_ms: 8_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum VadEvent {
    SpeechStart,
    /// Samples belonging to the current utterance (pre-roll included).
    Audio(Vec<f32>),
    SpeechEnd { forced: bool },
}

#[derive(Debug)]
enum State {
    Silence { voiced_ms: u32 },
    Speech { silence_ms: u32, utterance_ms: u32 },
}

pub struct VadSegmenter {
    cfg: VadConfig,
    frame_len: usize,
    pending: Vec<f32>,
    pre_roll: VecDeque<f32>,
    pre_roll_len: usize,
    noise_floor_db: f32,
    /// Added to `threshold_db` for now (see [`VadSegmenter::set_extra_threshold_db`]).
    extra_db: f32,
    state: State,
}

fn to_db(rms: f32) -> f32 {
    20.0 * rms.max(1e-9).log10()
}

impl VadSegmenter {
    pub fn new(cfg: VadConfig, sample_rate: u32) -> Self {
        let frame_len = (sample_rate as usize * cfg.frame_ms.max(1) as usize / 1000).max(1);
        let pre_roll_len = sample_rate as usize * cfg.pre_roll_ms as usize / 1000;
        Self {
            noise_floor_db: -70.0,
            extra_db: 0.0,
            frame_len,
            pending: Vec::with_capacity(frame_len),
            pre_roll: VecDeque::with_capacity(pre_roll_len + frame_len),
            pre_roll_len,
            state: State::Silence { voiced_ms: 0 },
            cfg,
        }
    }

    pub fn in_speech(&self) -> bool {
        matches!(self.state, State::Speech { .. })
    }

    pub fn noise_floor_db(&self) -> f32 {
        self.noise_floor_db
    }

    /// From now on a frame must be this much louder to count as voiced
    /// (0 = as configured), and the noise floor is not learned meanwhile.
    /// Echo cancellation raises it while Tolmachuk is playing, so what is
    /// left of the echo does not start a phrase.
    pub fn set_extra_threshold_db(&mut self, db: f32) {
        self.extra_db = db.max(0.0);
    }

    pub fn push(&mut self, mut samples: &[f32], out: &mut Vec<VadEvent>) {
        while !samples.is_empty() {
            let need = self.frame_len - self.pending.len();
            let take = need.min(samples.len());
            self.pending.extend_from_slice(&samples[..take]);
            samples = &samples[take..];
            if self.pending.len() == self.frame_len {
                let frame = std::mem::take(&mut self.pending);
                self.process_frame(&frame, out);
                self.pending = frame;
                self.pending.clear();
            }
        }
    }

    /// End of stream: close an open utterance.
    pub fn flush(&mut self, out: &mut Vec<VadEvent>) {
        if self.in_speech() {
            if !self.pending.is_empty() {
                out.push(VadEvent::Audio(std::mem::take(&mut self.pending)));
            }
            out.push(VadEvent::SpeechEnd { forced: false });
        }
        self.pending.clear();
        self.pre_roll.clear();
        self.state = State::Silence { voiced_ms: 0 };
    }

    fn process_frame(&mut self, frame: &[f32], out: &mut Vec<VadEvent>) {
        let level = to_db(crate::audio::rms(frame));
        let voiced = level > self.cfg.min_level_dbfs
            && level > self.noise_floor_db + self.cfg.threshold_db + self.extra_db;
        let fm = self.cfg.frame_ms;

        match &mut self.state {
            State::Silence { voiced_ms } => {
                if voiced {
                    *voiced_ms += fm;
                } else {
                    *voiced_ms = 0;
                    // Track the noise floor only while nobody talks (and
                    // no echo plays).
                    if self.extra_db == 0.0 {
                        self.noise_floor_db = 0.95 * self.noise_floor_db + 0.05 * level;
                    }
                }
                self.pre_roll.extend(frame.iter().copied());
                // keep pre-roll plus the not-yet-confirmed onset
                let keep = self.pre_roll_len + *voiced_ms as usize * self.frame_len / fm as usize;
                while self.pre_roll.len() > keep.max(self.frame_len) {
                    self.pre_roll.pop_front();
                }
                if *voiced_ms >= self.cfg.min_speech_ms.max(fm) {
                    let utterance_ms = (self.pre_roll.len() * fm as usize / self.frame_len) as u32;
                    out.push(VadEvent::SpeechStart);
                    out.push(VadEvent::Audio(self.pre_roll.drain(..).collect()));
                    self.state = State::Speech { silence_ms: 0, utterance_ms };
                }
            }
            State::Speech { silence_ms, utterance_ms } => {
                out.push(VadEvent::Audio(frame.to_vec()));
                *utterance_ms += fm;
                if voiced {
                    *silence_ms = 0;
                } else {
                    *silence_ms += fm;
                }
                let long = self.cfg.split_after_ms > 0 && *utterance_ms >= self.cfg.split_after_ms;
                let pause_ms = if long { self.cfg.split_pause_ms.min(self.cfg.hangover_ms) } else { self.cfg.hangover_ms };
                if *silence_ms >= pause_ms.max(fm) {
                    out.push(VadEvent::SpeechEnd { forced: false });
                    self.state = State::Silence { voiced_ms: 0 };
                } else if *utterance_ms >= self.cfg.max_utterance_ms {
                    out.push(VadEvent::SpeechEnd { forced: true });
                    out.push(VadEvent::SpeechStart);
                    self.state = State::Speech { silence_ms: 0, utterance_ms: 0 };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: u32 = 16_000;

    fn tone(ms: u32, amp: f32) -> Vec<f32> {
        let n = SR as usize * ms as usize / 1000;
        (0..n)
            .map(|i| amp * (2.0 * std::f32::consts::PI * 220.0 * i as f32 / SR as f32).sin())
            .collect()
    }

    fn noise(ms: u32, amp: f32) -> Vec<f32> {
        // deterministic pseudo noise
        let n = SR as usize * ms as usize / 1000;
        let mut x: u32 = 12345;
        (0..n)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                amp * ((x >> 16) as f32 / 32_768.0 - 1.0)
            })
            .collect()
    }

    fn run(cfg: VadConfig, input: &[f32]) -> Vec<VadEvent> {
        let mut vad = VadSegmenter::new(cfg, SR);
        let mut ev = Vec::new();
        for block in input.chunks(333) {
            vad.push(block, &mut ev);
        }
        vad.flush(&mut ev);
        ev
    }

    fn summarize(ev: &[VadEvent]) -> Vec<String> {
        ev.iter()
            .filter_map(|e| match e {
                VadEvent::SpeechStart => Some("start".to_string()),
                VadEvent::SpeechEnd { forced } => Some(format!("end{}", if *forced { "!" } else { "" })),
                VadEvent::Audio(_) => None,
            })
            .collect()
    }

    #[test]
    fn two_utterances_in_noise() {
        let mut input = noise(500, 0.002);
        input.extend(tone(800, 0.3));
        input.extend(noise(700, 0.002));
        input.extend(tone(600, 0.3));
        input.extend(noise(700, 0.002));
        let ev = run(VadConfig::default(), &input);
        assert_eq!(summarize(&ev), vec!["start", "end", "start", "end"]);
        // the utterance audio covers at least the tone
        let speech: usize = ev
            .iter()
            .map(|e| if let VadEvent::Audio(a) = e { a.len() } else { 0 })
            .sum();
        assert!(speech >= SR as usize * 1400 / 1000, "speech samples {speech}");
    }

    #[test]
    fn clicks_are_ignored() {
        let mut input = noise(300, 0.002);
        input.extend(tone(40, 0.5)); // shorter than min_speech_ms
        input.extend(noise(600, 0.002));
        assert!(summarize(&run(VadConfig::default(), &input)).is_empty());
    }

    #[test]
    fn long_monologue_is_split() {
        let cfg = VadConfig { max_utterance_ms: 1000, ..Default::default() };
        let mut input = noise(200, 0.002);
        input.extend(tone(2500, 0.3));
        input.extend(noise(600, 0.002));
        let s = summarize(&run(cfg, &input));
        assert_eq!(s.first().map(String::as_str), Some("start"));
        assert!(s.iter().filter(|x| *x == "end!").count() >= 2, "{s:?}");
        assert_eq!(s.last().map(String::as_str), Some("end"));
    }

    /// A long phrase ends at a breath-length pause; a short one does not.
    #[test]
    fn long_phrase_ends_at_short_pause() {
        let cfg = VadConfig { split_after_ms: 1500, split_pause_ms: 200, max_utterance_ms: 60_000, ..Default::default() };
        let mut short = noise(300, 0.002);
        short.extend(tone(800, 0.3));
        short.extend(noise(250, 0.002)); // breath before 1.5 s: phrase goes on
        short.extend(tone(300, 0.3));
        short.extend(noise(700, 0.002));
        assert_eq!(summarize(&run(cfg.clone(), &short)), vec!["start", "end"]);

        let mut long = noise(300, 0.002);
        long.extend(tone(1800, 0.3));
        long.extend(noise(250, 0.002)); // breath after 1.5 s: split here
        long.extend(tone(600, 0.3));
        long.extend(noise(700, 0.002));
        assert_eq!(summarize(&run(cfg.clone(), &long)), vec!["start", "end", "start", "end"]);
        // off: one phrase
        let off = VadConfig { split_after_ms: 0, ..cfg };
        assert_eq!(summarize(&run(off, &long)), vec!["start", "end"]);
    }

    #[test]
    fn flush_closes_open_utterance() {
        let mut input = noise(200, 0.002);
        input.extend(tone(500, 0.3));
        assert_eq!(summarize(&run(VadConfig::default(), &input)), vec!["start", "end"]);
    }
}
