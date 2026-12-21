use anyhow::Context;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tolmachuk_core::audio::{downmix_to_mono, AudioInput, AudioOutput, ReadResult};
use tolmachuk_core::testing::MemoryInput;

/// Reads a whole WAV file (any PCM/float format), downmixes to mono.
pub struct WavInput(MemoryInput);

impl WavInput {
    pub fn open(path: &Path, realtime: bool) -> tolmachuk_core::Result<Self> {
        let mut r = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
        let spec = r.spec();
        let interleaved: Vec<f32> = match spec.sample_format {
            hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
            hound::SampleFormat::Int => {
                let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
                r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
            }
        };
        let mut mono = Vec::with_capacity(interleaved.len() / spec.channels as usize);
        downmix_to_mono(&interleaved, spec.channels as usize, &mut mono);
        Ok(Self(MemoryInput::new(spec.sample_rate, mono, realtime, format!("wav:{}", path.display()))))
    }
}

impl AudioInput for WavInput {
    fn sample_rate(&self) -> u32 {
        self.0.sample_rate()
    }
    fn read(&mut self, timeout: Duration) -> tolmachuk_core::Result<ReadResult> {
        self.0.read(timeout)
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}

/// Writes 16-bit mono PCM.
///
/// `realtime` makes it stand in for a speaker: the session times its
/// playback as for a device (catch-up, `playback_wait`), and the file follows
/// the clock from its creation, with silence where nothing was playing. So a
/// run from a real-time WAV input can be listened to beside that input.
pub struct WavOutput {
    path: PathBuf,
    rate: u32,
    writer: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
    /// Set for a real-time output: when it was created.
    clock: Option<Instant>,
    written: u64,
}

impl WavOutput {
    pub fn create(path: &Path, rate: u32, realtime: bool) -> tolmachuk_core::Result<Self> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let writer = hound::WavWriter::create(path, spec).with_context(|| format!("creating {}", path.display()))?;
        Ok(Self { path: path.to_path_buf(), rate, writer: Some(writer), clock: realtime.then(Instant::now), written: 0 })
    }
}

impl AudioOutput for WavOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn is_realtime(&self) -> bool {
        self.clock.is_some()
    }
    fn write(&mut self, samples: &[f32]) -> tolmachuk_core::Result<()> {
        let w = self.writer.as_mut().context("wav output already finished")?;
        if let Some(start) = self.clock {
            // silence until now, as a speaker that had nothing to play
            let now = (start.elapsed().as_secs_f64() * self.rate as f64) as u64;
            for _ in self.written..now {
                w.write_sample(0i16)?;
            }
            self.written = self.written.max(now);
        }
        for s in samples {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        self.written += samples.len() as u64;
        Ok(())
    }
    fn finish(&mut self) -> tolmachuk_core::Result<()> {
        if let Some(w) = self.writer.take() {
            w.finalize()?;
        }
        Ok(())
    }
    fn describe(&self) -> String {
        format!("wav:{}", self.path.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_then_read_back() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-wav-test-{}", std::process::id()));
        let path = dir.join("t.wav");
        let mut out = WavOutput::create(&path, 16_000, false).unwrap();
        let tone: Vec<f32> = (0..1600).map(|i| (i as f32 * 0.1).sin() * 0.5).collect();
        out.write(&tone).unwrap();
        out.finish().unwrap();

        let mut inp = WavInput::open(&path, false).unwrap();
        assert_eq!(inp.sample_rate(), 16_000);
        let mut got = Vec::new();
        while let ReadResult::Audio(c) = inp.read(Duration::from_millis(10)).unwrap() {
            got.extend(c.samples);
        }
        assert_eq!(got.len(), tone.len());
        assert!((got[10] - tone[10]).abs() < 1e-3);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn realtime_output_keeps_the_clock() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-wav-rt-test-{}", std::process::id()));
        let path = dir.join("t.wav");
        let mut out = WavOutput::create(&path, 16_000, true).unwrap();
        assert!(out.is_realtime());
        std::thread::sleep(Duration::from_millis(200));
        out.write(&[0.5; 160]).unwrap();
        out.finish().unwrap();
        let r = hound::WavReader::open(&path).unwrap();
        let n = r.len() as usize;
        assert!((3200 + 160..3200 + 160 + 1600).contains(&n), "about 0.2 s of silence first: {n} samples");
        std::fs::remove_dir_all(dir).ok();
    }
}
