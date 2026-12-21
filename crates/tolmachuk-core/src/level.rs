//! Input level for meters ("we hear you"): the loudest block of the last
//! moments, falling [`FALL_DB_PER_S`], so a client that asks twice a second
//! still sees a syllable said in between.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

/// Silence, and the lowest level reported (never `-inf`, which JSON cannot
/// carry).
pub const FLOOR_DBFS: f32 = -100.0;
/// How fast the held level falls.
pub const FALL_DB_PER_S: f32 = 20.0;

/// The RMS level of `samples` in dBFS, at least [`FLOOR_DBFS`].
pub fn rms_dbfs(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return FLOOR_DBFS;
    }
    let mean = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
    if mean > 0.0 {
        (10.0 * mean.log10()).clamp(FLOOR_DBFS, 0.0)
    } else {
        FLOOR_DBFS
    }
}

/// Peak hold with a fall.
#[derive(Debug, Clone)]
pub struct PeakMeter {
    level: f32,
}

impl Default for PeakMeter {
    fn default() -> Self {
        Self { level: FLOOR_DBFS }
    }
}

impl PeakMeter {
    /// A block of `samples` at `rate`; returns the level now.
    pub fn push(&mut self, samples: &[f32], rate: u32) -> f32 {
        self.idle(samples.len() as f32 / rate.max(1) as f32);
        self.level = self.level.max(rms_dbfs(samples));
        self.level
    }

    /// `secs` with no audio (a device that delivers nothing).
    pub fn idle(&mut self, secs: f32) -> f32 {
        self.level = (self.level - FALL_DB_PER_S * secs).max(FLOOR_DBFS);
        self.level
    }

    pub fn level(&self) -> f32 {
        self.level
    }
}

/// A level shared between the capture thread and whoever reports it.
#[derive(Debug, Clone)]
pub struct SharedLevel(Arc<AtomicU32>);

impl Default for SharedLevel {
    fn default() -> Self {
        Self(Arc::new(AtomicU32::new(f32::NAN.to_bits())))
    }
}

impl SharedLevel {
    pub fn set(&self, dbfs: f32) {
        self.0.store(dbfs.to_bits(), Ordering::Relaxed);
    }
    /// `None` until the first audio arrives.
    pub fn get(&self) -> Option<f32> {
        Some(f32::from_bits(self.0.load(Ordering::Relaxed))).filter(|v| v.is_finite())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels() {
        assert_eq!(rms_dbfs(&[]), FLOOR_DBFS);
        assert_eq!(rms_dbfs(&[0.0; 100]), FLOOR_DBFS);
        assert!((rms_dbfs(&[1.0, -1.0]) - 0.0).abs() < 1e-4);
        assert!((rms_dbfs(&[0.1; 10]) + 20.0).abs() < 1e-3);
    }

    #[test]
    fn holds_then_falls() {
        let mut m = PeakMeter::default();
        let loud = vec![0.1; 800]; // -20 dBFS, 50 ms at 16 kHz
        let quiet = vec![0.0; 8000]; // 0.5 s of silence
        assert!((m.push(&loud, 16_000) + 20.0).abs() < 1e-3);
        // half a second later it has fallen 10 dB, not to silence
        assert!((m.push(&quiet, 16_000) + 30.0).abs() < 1e-3);
        assert!((m.idle(10.0) - FLOOR_DBFS).abs() < 1e-3);
        let s = SharedLevel::default();
        assert_eq!(s.get(), None);
        s.set(m.level());
        assert_eq!(s.get(), Some(FLOOR_DBFS));
    }
}
