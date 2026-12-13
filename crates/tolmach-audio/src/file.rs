use anyhow::Context;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tolmach_core::audio::{downmix_to_mono, AudioInput, AudioOutput, ReadResult};
use tolmach_core::testing::MemoryInput;

/// Reads a whole WAV file (any PCM/float format), downmixes to mono.
pub struct WavInput(MemoryInput);

impl WavInput {
    pub fn open(path: &Path, realtime: bool) -> tolmach_core::Result<Self> {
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
    fn read(&mut self, timeout: Duration) -> tolmach_core::Result<ReadResult> {
        self.0.read(timeout)
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}

/// Writes 16-bit mono PCM.
pub struct WavOutput {
    path: PathBuf,
    rate: u32,
    writer: Option<hound::WavWriter<std::io::BufWriter<std::fs::File>>>,
}

impl WavOutput {
    pub fn create(path: &Path, rate: u32) -> tolmach_core::Result<Self> {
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
        Ok(Self { path: path.to_path_buf(), rate, writer: Some(writer) })
    }
}

impl AudioOutput for WavOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn write(&mut self, samples: &[f32]) -> tolmach_core::Result<()> {
        let w = self.writer.as_mut().context("wav output already finished")?;
        for s in samples {
            w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
        }
        Ok(())
    }
    fn finish(&mut self) -> tolmach_core::Result<()> {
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
        let dir = std::env::temp_dir().join(format!("tolmach-wav-test-{}", std::process::id()));
        let path = dir.join("t.wav");
        let mut out = WavOutput::create(&path, 16_000).unwrap();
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
}
