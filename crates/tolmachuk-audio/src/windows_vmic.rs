//! `virtual_mic` on Windows: feeds the "Tolmachuk Virtual Microphone" of our
//! own driver (`drivers/windows/tolmachuk-vad`) through its control device
//! `\\.\TolmachukVAD`.
//!
//! The pipeline writes into a large user-space ring (so `write` never blocks
//! for long); a feeder thread tops the driver's 1 s kernel ring up to
//! [`TARGET_FILL`] every few milliseconds, which keeps the added latency
//! around 100 ms. While no app records from the microphone, the driver
//! reports `CaptureActive = 0` and the feeder drops audio, like a live mic.
//!
//! Wire format and IOCTL codes mirror `Source/Inc/tolmachuk_ioctl.h`.

use crate::ring::{ring, DeviceGuard, RingOutput};
use anyhow::{anyhow, bail};
use ringbuf::traits::Consumer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tolmachuk_core::audio::AudioOutput;
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;

const IOCTL_VERSION: u32 = 1;
const RATE: u32 = 48_000;
const IOCTL_TOLMACHUK_WRITE_PCM: u32 = 0x8A01_A400;
const IOCTL_TOLMACHUK_GET_STATUS: u32 = 0x8A01_6404;
const IOCTL_TOLMACHUK_RESET: u32 = 0x8A01_A408;

/// Keep about this much audio queued in the driver (100 ms).
const TARGET_FILL: u32 = RATE / 10;
const FEED_PERIOD: Duration = Duration::from_millis(10);

#[repr(C)]
#[derive(Debug, Default, Clone, Copy)]
pub struct Status {
    pub version: u32,
    pub sample_rate: u32,
    pub capacity_samples: u32,
    pub fill_samples: u32,
    pub capture_active: u32,
    pub underruns: u32,
    pub overruns: u32,
}

/// An open `\\.\TolmachukVAD`.
pub struct ControlDevice(HANDLE);

// The handle is only a kernel object reference; DeviceIoControl may be called
// from any thread.
unsafe impl Send for ControlDevice {}

impl ControlDevice {
    pub fn open() -> tolmachuk_core::Result<Self> {
        let h = unsafe {
            CreateFileW(
                w!(r"\\.\TolmachukVAD"),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                None,
                OPEN_EXISTING,
                FILE_FLAGS_AND_ATTRIBUTES(0),
                None,
            )
        }
        .map_err(|e| {
            anyhow!(
                "cannot open the Tolmachuk virtual microphone driver (\\\\.\\TolmachukVAD): {e}. \
                 Is it installed? See drivers/windows/tolmachuk-vad/README.md"
            )
        })?;
        let dev = ControlDevice(h);
        let st = dev.status()?;
        if st.version != IOCTL_VERSION || st.sample_rate != RATE {
            bail!(
                "TolmachukVAD driver speaks protocol v{} @{} Hz, this build expects v{IOCTL_VERSION} @{RATE} Hz: \
                 reinstall the driver from this source tree",
                st.version,
                st.sample_rate
            );
        }
        Ok(dev)
    }

    fn ioctl(&self, code: u32, input: &[u8], output: &mut [u8]) -> tolmachuk_core::Result<u32> {
        let mut returned = 0u32;
        unsafe {
            DeviceIoControl(
                self.0,
                code,
                (!input.is_empty()).then_some(input.as_ptr().cast()),
                input.len() as u32,
                (!output.is_empty()).then_some(output.as_mut_ptr().cast()),
                output.len() as u32,
                Some(&mut returned),
                None,
            )
        }?;
        Ok(returned)
    }

    pub fn status(&self) -> tolmachuk_core::Result<Status> {
        let mut st = Status::default();
        let out = unsafe {
            std::slice::from_raw_parts_mut((&mut st as *mut Status).cast::<u8>(), size_of::<Status>())
        };
        let n = self.ioctl(IOCTL_TOLMACHUK_GET_STATUS, &[], out)?;
        if n as usize != size_of::<Status>() {
            bail!("TolmachukVAD status: got {n} bytes");
        }
        Ok(st)
    }

    /// Queues 48 kHz mono samples; returns how many the driver took.
    pub fn write_pcm(&self, samples: &[i16]) -> tolmachuk_core::Result<usize> {
        if samples.is_empty() {
            return Ok(0);
        }
        let input = unsafe { std::slice::from_raw_parts(samples.as_ptr().cast::<u8>(), samples.len() * 2) };
        let mut taken = [0u8; 4];
        self.ioctl(IOCTL_TOLMACHUK_WRITE_PCM, input, &mut taken)?;
        Ok(u32::from_le_bytes(taken) as usize)
    }

    pub fn reset(&self) -> tolmachuk_core::Result<()> {
        self.ioctl(IOCTL_TOLMACHUK_RESET, &[], &mut [])?;
        Ok(())
    }
}

impl Drop for ControlDevice {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn to_i16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0) as i16
}

pub fn open_virtual_mic(name: &str) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    let dev = ControlDevice::open()?;
    tracing::debug!("virtual_mic {name:?}: Windows has one fixed device, \"Tolmachuk Virtual Microphone\"");
    let (prod, mut cons) = ring(RATE as usize * 60);
    let alive = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let (alive_t, stop_t) = (alive.clone(), stop.clone());

    let thread = std::thread::Builder::new().name("vmic-feeder".into()).spawn(move || {
        let mut chunk: Vec<f32> = Vec::with_capacity(TARGET_FILL as usize);
        let mut pcm: Vec<i16> = Vec::with_capacity(TARGET_FILL as usize);
        let mut run = || -> tolmachuk_core::Result<()> {
            while !stop_t.load(Ordering::SeqCst) {
                let st = dev.status()?;
                if st.capture_active == 0 {
                    // Nobody records: drop what is queued, like a live mic.
                    cons.clear();
                    pcm.clear();
                } else {
                    let want = TARGET_FILL.saturating_sub(st.fill_samples) as usize;
                    if pcm.len() < want {
                        chunk.resize(want - pcm.len(), 0.0);
                        let got = cons.pop_slice(&mut chunk);
                        pcm.extend(chunk[..got].iter().copied().map(to_i16));
                    }
                    let n = want.min(pcm.len());
                    if n > 0 {
                        let taken = dev.write_pcm(&pcm[..n])?;
                        pcm.drain(..taken.min(n));
                    }
                }
                std::thread::sleep(FEED_PERIOD);
            }
            Ok(())
        };
        if let Err(e) = run() {
            tracing::warn!("virtual microphone feeder stopped: {e:#}");
        }
        alive_t.store(false, Ordering::SeqCst);
    })?;

    Ok(Box::new(RingOutput {
        prod,
        rate: RATE,
        label: "virtual mic 'Tolmachuk Virtual Microphone' (TolmachukVAD) @48000 Hz".into(),
        guard: DeviceGuard {
            alive,
            stop: Box::new(move || stop.store(true, Ordering::SeqCst)),
            thread: Some(thread),
        },
        abort: Default::default(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Needs the installed driver. Start recording from "Tolmachuk Virtual
    /// Microphone" (e.g. Sound settings > Recording > Listen, or Voice Recorder),
    /// then: `cargo test -p tolmachuk-audio --features windows-vmic real_vmic -- --ignored --nocapture`
    /// You should hear/record a 440 Hz tone for 3 s.
    #[test]
    #[ignore]
    fn real_vmic_tone() {
        let dev = ControlDevice::open().unwrap();
        println!("before: {:?}", dev.status().unwrap());
        drop(dev);

        let mut out = open_virtual_mic("tolmachuk_mic").unwrap();
        let tone: Vec<f32> = (0..RATE * 3)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / RATE as f32).sin())
            .collect();
        let t = Instant::now();
        // Like TTS: the whole phrase at once, faster than real time.
        out.write(&tone).unwrap();
        out.finish().unwrap();
        println!("fed 3 s in {:?}", t.elapsed());
        let st = ControlDevice::open().unwrap().status().unwrap();
        println!("after: {st:?}");
    }
}
