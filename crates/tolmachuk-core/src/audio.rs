//! Audio primitives shared by every crate.
//!
//! Internally the pipeline is **mono f32** everywhere; endpoints are responsible
//! for down-/up-mixing. Each stage may run at its own sample rate (ASR usually
//! 16 kHz, TTS 22.05/24 kHz, devices 48 kHz) and the pipeline inserts
//! [`LinearResampler`]s between them.

use std::time::Duration;

/// A block of mono PCM samples in the range -1.0..=1.0.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioChunk {
    pub sample_rate: u32,
    pub samples: Vec<f32>,
}

impl AudioChunk {
    pub fn new(sample_rate: u32, samples: Vec<f32>) -> Self {
        Self { sample_rate, samples }
    }
    pub fn silence(sample_rate: u32, duration: Duration) -> Self {
        let n = (duration.as_secs_f64() * sample_rate as f64).round() as usize;
        Self::new(sample_rate, vec![0.0; n])
    }
    pub fn duration(&self) -> Duration {
        samples_to_duration(self.samples.len(), self.sample_rate)
    }
    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

pub fn samples_to_duration(n: usize, sample_rate: u32) -> Duration {
    if sample_rate == 0 {
        return Duration::ZERO;
    }
    Duration::from_secs_f64(n as f64 / sample_rate as f64)
}

/// Result of a blocking read from an [`AudioInput`].
#[derive(Debug)]
pub enum ReadResult {
    Audio(AudioChunk),
    /// Nothing arrived within the timeout; the caller should poll again.
    Timeout,
    /// The source is exhausted (end of a file, device unplugged and not coming back).
    Eof,
}

/// Something the pipeline can read speech from: a microphone, a virtual
/// speaker that a call app plays into, a WAV file, a synthetic generator...
pub trait AudioInput: Send {
    fn sample_rate(&self) -> u32;
    fn read(&mut self, timeout: Duration) -> crate::Result<ReadResult>;
    fn describe(&self) -> String;
    /// Samples a live device had to throw away so far because they were not
    /// read in time (the pipeline fell behind). Files never drop: 0.
    fn dropped_samples(&self) -> u64 {
        0
    }
}

/// Something the pipeline writes translated speech to: speakers, a virtual
/// microphone other apps can select, a WAV file...
pub trait AudioOutput: Send {
    fn sample_rate(&self) -> u32;
    /// Queue samples for playback. Must not block for long; real-time devices
    /// buffer internally and play silence on underrun.
    fn write(&mut self, samples: &[f32]) -> crate::Result<()>;
    /// Called once when the session ends (flush files, drain buffers). Not
    /// called when the session is aborted.
    fn finish(&mut self) -> crate::Result<()> {
        Ok(())
    }
    /// A flag set when the session is aborted: `write` and `finish` must
    /// not wait for room in, or the end of, a device buffer once it is set.
    fn set_abort(&mut self, _abort: std::sync::Arc<std::sync::atomic::AtomicBool>) {}
    fn describe(&self) -> String;
    /// True if written audio is played at its sample rate (devices, virtual
    /// mic), so the pipeline can tell how long queued speech waits to be
    /// heard. Files and memory buffers take audio instantly: false.
    fn is_realtime(&self) -> bool {
        false
    }
}

/// Average interleaved multi-channel samples down to mono.
pub fn downmix_to_mono(interleaved: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels <= 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let inv = 1.0 / channels as f32;
    for frame in interleaved.chunks_exact(channels) {
        out.push(frame.iter().sum::<f32>() * inv);
    }
}

/// Root-mean-square level of a block, used by the VAD and level meters.
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

/// Streaming linear-interpolation resampler.
///
/// Good enough for a prototype and for speech going into ASR. For the final
/// product swap in a windowed-sinc resampler (e.g. the `rubato` crate) behind
/// the same API.
#[derive(Debug, Clone)]
pub struct LinearResampler {
    from: u32,
    to: u32,
    step: f64,
    /// Read position relative to `prev` (index 0 = `prev`, 1 = first new sample).
    pos: f64,
    prev: Option<f32>,
}

impl LinearResampler {
    pub fn new(from: u32, to: u32) -> Self {
        assert!(from > 0 && to > 0, "sample rates must be positive");
        Self { from, to, step: from as f64 / to as f64, pos: 0.0, prev: None }
    }
    pub fn from_rate(&self) -> u32 {
        self.from
    }
    pub fn to_rate(&self) -> u32 {
        self.to
    }
    pub fn is_passthrough(&self) -> bool {
        self.from == self.to
    }
    pub fn reset(&mut self) {
        self.pos = 0.0;
        self.prev = None;
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if input.is_empty() {
            return;
        }
        if self.is_passthrough() {
            out.extend_from_slice(input);
            return;
        }
        // Virtual buffer: [prev?] ++ input
        let offset = usize::from(self.prev.is_some());
        let len = input.len() + offset;
        let at = |i: usize| -> f32 {
            if i < offset {
                self.prev.unwrap_or(0.0)
            } else {
                input[i - offset]
            }
        };
        while self.pos + 1.0 < len as f64 {
            let i = self.pos.floor() as usize;
            let frac = (self.pos - i as f64) as f32;
            let a = at(i);
            let b = at(i + 1);
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        // Re-base so that the last input sample becomes `prev` (index 0).
        self.pos -= (len - 1) as f64;
        self.prev = input.last().copied();
    }

    pub fn process_chunk(&mut self, chunk: &AudioChunk) -> AudioChunk {
        debug_assert_eq!(chunk.sample_rate, self.from);
        let mut out = Vec::with_capacity(
            (chunk.samples.len() as f64 / self.step).ceil() as usize + 1,
        );
        self.process(&chunk.samples, &mut out);
        AudioChunk::new(self.to, out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f32, secs: f32) -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn resample_length_matches_ratio() {
        let input = sine(48_000, 440.0, 1.0);
        let mut r = LinearResampler::new(48_000, 16_000);
        let mut out = Vec::new();
        // feed in odd-sized blocks to exercise the streaming state
        for block in input.chunks(997) {
            r.process(block, &mut out);
        }
        let expected = 16_000i64;
        assert!((out.len() as i64 - expected).abs() <= 2, "got {}", out.len());
    }

    #[test]
    fn upsample_preserves_shape() {
        let input = sine(16_000, 200.0, 0.5);
        let mut r = LinearResampler::new(16_000, 48_000);
        let mut out = Vec::new();
        for block in input.chunks(160) {
            r.process(block, &mut out);
        }
        assert!((out.len() as i64 - 24_000).abs() <= 3, "got {}", out.len());
        // energy of a unit sine is ~0.707 RMS before and after
        assert!((rms(&out) - rms(&input)).abs() < 0.02);
    }

    #[test]
    fn passthrough() {
        let mut r = LinearResampler::new(16_000, 16_000);
        let mut out = Vec::new();
        r.process(&[0.1, 0.2], &mut out);
        assert_eq!(out, vec![0.1, 0.2]);
    }

    #[test]
    fn downmix() {
        let mut out = Vec::new();
        downmix_to_mono(&[1.0, 0.0, 0.5, 0.5], 2, &mut out);
        assert_eq!(out, vec![0.5, 0.5]);
    }
}
