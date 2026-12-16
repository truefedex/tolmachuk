//! Speeding up speech without changing its pitch (WSOLA: waveform-similarity
//! overlap-add). Used to catch up when translated speech falls behind. TTS
//! engines' own speed setting tops out near 2x (Kokoro gets no shorter past
//! ~2.3x, Piper's pauses don't shrink), while listeners follow speech at 3-4x.
//!
//! Short frames of the input are cut at a faster pace than they are laid down
//! in the output and cross-faded; each frame is shifted by up to `SEARCH_MS`
//! to where it best continues the previous one, so pitch periods line up.

use std::f32::consts::PI;

const FRAME_MS: f32 = 24.0;
const SEARCH_MS: f32 = 10.0;

/// Streaming time-stretcher for one mono signal. Feed blocks with
/// [`TimeStretch::process`], end a stretch of audio (a sentence) with
/// [`TimeStretch::flush`]; change the speed with
/// [`TimeStretch::set_speed`] between sentences.
pub struct TimeStretch {
    /// frame length, output hop (= frame / 2), search radius, in samples
    n: usize,
    hop: usize,
    search: usize,
    window: Vec<f32>,
    speed: f64,
    /// Buffered input; `inp[0]` is input sample number `base`.
    inp: Vec<f32>,
    base: usize,
    /// Nominal input position of the next frame.
    next: f64,
    /// Start of the previous frame, once there is one.
    prev: Option<usize>,
    /// Second half of the previous frame, windowed, waiting for the next.
    tail: Vec<f32>,
    /// Input taken and output given since the last flush.
    taken: usize,
    given: usize,
}

impl TimeStretch {
    pub fn new(sample_rate: u32) -> Self {
        let n = ((sample_rate as f32 * FRAME_MS / 1000.0) as usize / 2 * 2).max(16);
        let hop = n / 2;
        // periodic Hann: two windows half a frame apart sum to exactly 1
        let window = (0..n).map(|i| 0.5 - 0.5 * (2.0 * PI * i as f32 / n as f32).cos()).collect();
        Self {
            n,
            hop,
            search: (sample_rate as f32 * SEARCH_MS / 1000.0) as usize,
            window,
            speed: 1.0,
            inp: Vec::new(),
            base: 0,
            next: 0.0,
            prev: None,
            tail: vec![0.0; hop],
            taken: 0,
            given: 0,
        }
    }

    pub fn speed(&self) -> f32 {
        self.speed as f32
    }

    /// Speed for what comes next, 0.5..=4.0 (1.0 = unchanged).
    pub fn set_speed(&mut self, speed: f32) {
        self.speed = speed.clamp(0.5, 4.0) as f64;
    }

    fn passthrough(&self) -> bool {
        (self.speed - 1.0).abs() < 0.01 && self.prev.is_none() && self.inp.is_empty()
    }

    /// Stretch `input`, appending what is ready to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if self.passthrough() {
            out.extend_from_slice(input);
            return;
        }
        self.inp.extend_from_slice(input);
        self.taken += input.len();
        self.frames(out, usize::MAX);
    }

    /// End of a stretch of audio: output the rest and start afresh.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        if self.prev.is_none() && self.inp.is_empty() {
            return;
        }
        let end = self.base + self.inp.len();
        let start = out.len();
        self.inp.resize(self.inp.len() + self.n + 2 * self.search + self.hop, 0.0);
        self.frames(out, end);
        out.extend_from_slice(&self.tail);
        self.given += self.tail.len();
        // the padding was silence: drop what goes past the stretched length
        let want = (self.taken as f64 / self.speed).round() as usize;
        if self.given > want {
            let cut = (self.given - want).min(out.len() - start);
            out.truncate(out.len() - cut);
        }
        *self = Self::new_like(self);
    }

    fn new_like(other: &Self) -> Self {
        Self {
            n: other.n,
            hop: other.hop,
            search: other.search,
            window: other.window.clone(),
            speed: other.speed,
            inp: Vec::new(),
            base: 0,
            next: 0.0,
            prev: None,
            tail: vec![0.0; other.hop],
            taken: 0,
            given: 0,
        }
    }

    /// Lay down frames while there is input for them and their nominal
    /// position is below `limit`.
    fn frames(&mut self, out: &mut Vec<f32>, limit: usize) {
        let (n, hop) = (self.n, self.hop);
        loop {
            let nominal = self.next.round() as usize;
            if nominal >= limit {
                break;
            }
            let end = self.base + self.inp.len();
            let start = match self.prev {
                None => {
                    if nominal + n > end {
                        break;
                    }
                    nominal.max(self.base)
                }
                Some(prev) => {
                    // the natural continuation of the previous frame
                    let target = prev + hop;
                    let lo = nominal.saturating_sub(self.search).max(self.base);
                    let hi = nominal + self.search;
                    if hi + n > end || target + n > end {
                        break;
                    }
                    self.best_match(target, lo, hi)
                }
            };
            let x = &self.inp[start - self.base..start - self.base + n];
            if self.prev.is_none() {
                // nothing to cross-fade with: take the first half as is
                out.extend_from_slice(&x[..hop]);
            } else {
                out.extend((0..hop).map(|i| self.tail[i] + x[i] * self.window[i]));
            }
            for i in 0..hop {
                self.tail[i] = x[hop + i] * self.window[hop + i];
            }
            self.given += hop;
            self.prev = Some(start);
            self.next += hop as f64 * self.speed;
            // keep only what later frames can still reach
            let keep = (self.next.round() as usize).saturating_sub(self.search).min(start + hop);
            if keep > self.base {
                let drop = (keep - self.base).min(self.inp.len());
                self.inp.drain(..drop);
                self.base += drop;
            }
        }
    }

    /// Start in `lo..=hi` whose frame looks most like the one at `target`.
    fn best_match(&self, target: usize, lo: usize, hi: usize) -> usize {
        let at = |p: usize| &self.inp[p - self.base..p - self.base + self.n];
        let t = at(target);
        let mut best = (f32::MIN, target.clamp(lo, hi));
        for s in lo..=hi {
            let c = at(s);
            let (mut dot, mut energy) = (0.0f32, 1e-9f32);
            for i in (0..self.n).step_by(2) {
                dot += c[i] * t[i];
                energy += c[i] * c[i];
            }
            let score = dot / energy.sqrt();
            if score > best.0 {
                best = (score, s);
            }
        }
        best.1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(rate: u32, secs: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| {
                let t = i as f32 / rate as f32;
                0.5 * (2.0 * PI * 180.0 * t).sin() + 0.2 * (2.0 * PI * 540.0 * t).sin()
            })
            .collect()
    }

    fn stretch(input: &[f32], speed: f32, block: usize) -> Vec<f32> {
        let mut ts = TimeStretch::new(24_000);
        ts.set_speed(speed);
        let mut out = Vec::new();
        for b in input.chunks(block) {
            ts.process(b, &mut out);
        }
        ts.flush(&mut out);
        out
    }

    #[test]
    fn length_follows_speed() {
        let input = tone(24_000, 2.0);
        for speed in [1.5f32, 2.0, 3.0, 4.0, 0.8] {
            for block in [256, 4096, input.len()] {
                let out = stretch(&input, speed, block);
                let want = input.len() as f32 / speed;
                assert!((out.len() as f32 - want).abs() / want < 0.03, "{speed}x block {block}: {} vs {want}", out.len());
                assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
            }
        }
    }

    #[test]
    fn keeps_pitch_and_level() {
        let input = tone(24_000, 1.0);
        let out = stretch(&input, 3.0, 1024);
        // zero crossings per second stay those of the input
        let rate = |x: &[f32]| x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f32 / x.len() as f32;
        let (a, b) = (rate(&input), rate(&out[200..out.len() - 200]));
        assert!((a - b).abs() / a < 0.05, "{a} vs {b}");
        let rms = |x: &[f32]| (x.iter().map(|s| s * s).sum::<f32>() / x.len() as f32).sqrt();
        let (a, b) = (rms(&input), rms(&out[200..out.len() - 200]));
        assert!((a - b).abs() / a < 0.1, "{a} vs {b}");
    }

    #[test]
    fn unchanged_at_1x_and_reusable() {
        let input = tone(24_000, 0.3);
        assert_eq!(stretch(&input, 1.0, 500), input);
        let mut ts = TimeStretch::new(24_000);
        ts.set_speed(2.0);
        let mut first = Vec::new();
        ts.process(&input, &mut first);
        ts.flush(&mut first);
        let mut second = Vec::new();
        ts.process(&input, &mut second);
        ts.flush(&mut second);
        assert_eq!(first, second);
        // very short input still comes out
        let mut out = Vec::new();
        ts.process(&input[..100], &mut out);
        ts.flush(&mut out);
        assert_eq!(out.len(), 50);
    }
}
