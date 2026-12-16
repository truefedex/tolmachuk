//! Lock-free bridge between real-time audio callbacks and pipeline threads.
//!
//! Device callbacks (cpal, PipeWire `process`) must never block or allocate,
//! so each device endpoint owns an SPSC ring buffer: the callback side only
//! pushes/pops what fits; the pipeline side polls.

#![allow(dead_code)] // only used when a device backend feature is enabled

use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tolmach_core::audio::{AudioChunk, AudioInput, AudioOutput, ReadResult};

pub fn ring(capacity: usize) -> (HeapProd<f32>, HeapCons<f32>) {
    HeapRb::<f32>::new(capacity).split()
}

/// Keeps a device thread alive; stops and joins it on drop.
pub struct DeviceGuard {
    pub alive: Arc<AtomicBool>,
    pub stop: Box<dyn FnMut() + Send>,
    pub thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for DeviceGuard {
    fn drop(&mut self) {
        (self.stop)();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

const POLL: Duration = Duration::from_millis(5);

pub struct RingInput {
    pub cons: HeapCons<f32>,
    pub rate: u32,
    pub label: String,
    pub guard: DeviceGuard,
}

impl AudioInput for RingInput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn read(&mut self, timeout: Duration) -> tolmach_core::Result<ReadResult> {
        let deadline = Instant::now() + timeout;
        loop {
            let n = self.cons.occupied_len();
            if n > 0 {
                let mut buf = vec![0.0; n];
                let got = self.cons.pop_slice(&mut buf);
                buf.truncate(got);
                return Ok(ReadResult::Audio(AudioChunk::new(self.rate, buf)));
            }
            if !self.guard.alive.load(Ordering::SeqCst) {
                return Ok(ReadResult::Eof);
            }
            if Instant::now() >= deadline {
                return Ok(ReadResult::Timeout);
            }
            std::thread::sleep(POLL);
        }
    }
    fn describe(&self) -> String {
        self.label.clone()
    }
}

pub struct RingOutput {
    pub prod: HeapProd<f32>,
    pub rate: u32,
    pub label: String,
    pub guard: DeviceGuard,
}

impl AudioOutput for RingOutput {
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn is_realtime(&self) -> bool {
        true
    }
    fn write(&mut self, mut samples: &[f32]) -> tolmach_core::Result<()> {
        while !samples.is_empty() {
            let n = self.prod.push_slice(samples);
            samples = &samples[n..];
            if !samples.is_empty() {
                if !self.guard.alive.load(Ordering::SeqCst) {
                    anyhow::bail!("{}: device stopped", self.label);
                }
                std::thread::sleep(POLL);
            }
        }
        Ok(())
    }
    /// Let queued speech play out (bounded) before the device is closed.
    fn finish(&mut self) -> tolmach_core::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        while self.prod.occupied_len() > 0
            && self.guard.alive.load(Ordering::SeqCst)
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    }
    fn describe(&self) -> String {
        self.label.clone()
    }
}
