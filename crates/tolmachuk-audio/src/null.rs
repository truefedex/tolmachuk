use std::time::Duration;
use tolmachuk_core::audio::{AudioInput, AudioOutput, ReadResult};

/// Never produces audio (but does not end either).
pub struct NullInput {
    rate: u32,
}
impl NullInput {
    pub fn new(rate: u32) -> Self {
        Self { rate }
    }
}
impl AudioInput for NullInput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, timeout: Duration) -> tolmachuk_core::Result<ReadResult> {
        std::thread::sleep(timeout);
        Ok(ReadResult::Timeout)
    }
    fn describe(&self) -> String {
        "null".into()
    }
}

/// Discards everything.
pub struct NullOutput {
    rate: u32,
}
impl NullOutput {
    pub fn new(rate: u32) -> Self {
        Self { rate }
    }
}
impl AudioOutput for NullOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn write(&mut self, _samples: &[f32]) -> tolmachuk_core::Result<()> {
        Ok(())
    }
    fn describe(&self) -> String {
        "null".into()
    }
}
