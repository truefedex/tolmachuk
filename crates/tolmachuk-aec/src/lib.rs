//! # tolmachuk-aec
//!
//! [`EchoCanceller`] on WebRTC's AEC3, from the pure-Rust `sonora` port
//! (BSD-3-Clause): an adaptive filter with its own delay estimation, then a
//! suppressor for what the filter leaves. Mono, 10 ms frames at
//! [`ECHO_RATE`]. See `tolmachuk_core::echo` for where the frames come from.

use sonora::config::EchoCanceller as AecConfig;
use sonora::{AudioProcessing, Config, StreamConfig};
use tolmachuk_core::echo::{EchoCanceller, EchoStats, ECHO_FRAME, ECHO_RATE};

pub struct SonoraCanceller {
    apm: AudioProcessing,
    out: Vec<f32>,
    render_out: Vec<f32>,
}

impl SonoraCanceller {
    pub fn new() -> Self {
        let stream = StreamConfig::new(ECHO_RATE, 1);
        let apm = AudioProcessing::builder()
            .config(Config { echo_canceller: Some(AecConfig::default()), ..Default::default() })
            .capture_config(stream)
            .render_config(stream)
            .build();
        Self { apm, out: vec![0.0; ECHO_FRAME], render_out: vec![0.0; ECHO_FRAME] }
    }
}

impl Default for SonoraCanceller {
    fn default() -> Self {
        Self::new()
    }
}

impl EchoCanceller for SonoraCanceller {
    fn render(&mut self, reference: &[f32]) {
        debug_assert_eq!(reference.len(), ECHO_FRAME);
        let _ = self.apm.process_render_f32(&[reference], &mut [&mut self.render_out]);
    }

    fn capture(&mut self, mic: &mut [f32]) {
        debug_assert_eq!(mic.len(), ECHO_FRAME);
        // The reference reaches us as the device plays it, so what is
        // left is the device and room delay: AEC3 finds it itself.
        let _ = self.apm.set_stream_delay_ms(0);
        if self.apm.process_capture_f32(&[mic], &mut [&mut self.out]).is_ok() {
            mic.copy_from_slice(&self.out);
        }
    }

    fn stats(&self) -> Option<EchoStats> {
        let s = self.apm.statistics();
        Some(EchoStats {
            erle_db: s.echo_return_loss_enhancement.map(|x| x as f32),
            delay_ms: s.delay_median_ms.or(s.delay_ms),
            ..Default::default()
        })
    }
}

/// A canceller for one session.
pub fn new_canceller() -> Box<dyn EchoCanceller> {
    Box::new(SonoraCanceller::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use tolmachuk_core::audio::rms;
    use tolmachuk_core::echo::{CaptureChain, EchoBus, EchoSetup};
    use tolmachuk_core::testing::speech_like_signal;
    use tolmachuk_core::vad::{VadConfig, VadEvent};

    fn db(x: &[f32]) -> f32 {
        20.0 * rms(x).max(1e-9).log10()
    }

    /// A small room: direct sound after `delay_ms`, a few decaying
    /// reflections, gain `gain`, the speaker's clock `ppm` off the
    /// microphone's, and a little noise.
    struct Room {
        delay: usize,
        taps: Vec<(usize, f32)>,
        history: VecDeque<f32>,
        ppm: f64,
        phase: f64,
        seed: u32,
    }

    impl Room {
        fn new(delay_ms: usize, gain: f32, ppm: f64) -> Self {
            Self::at(ECHO_RATE, delay_ms, gain, ppm)
        }
        /// The same room for devices at `rate`.
        fn at(rate: u32, delay_ms: usize, gain: f32, ppm: f64) -> Self {
            let k = rate as usize / ECHO_RATE as usize;
            let delay = delay_ms * rate as usize / 1000;
            let taps = vec![(0, gain), (37 * k, -0.35 * gain), (91 * k, 0.2 * gain), (230 * k, -0.1 * gain), (511 * k, 0.05 * gain)];
            Self { delay, taps, history: VecDeque::new(), ppm, phase: 0.0, seed: 7 }
        }
        /// One speaker sample in, one microphone sample (echo + noise) out.
        fn step(&mut self, far: f32) -> f32 {
            // drift: now and then the speaker clock skips or repeats a sample
            self.phase += self.ppm * 1e-6;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
            } else {
                self.history.push_front(far);
            }
            let reach = self.delay + self.taps.last().map_or(0, |t| t.0) + 1;
            self.history.truncate(reach);
            let echo: f32 = self.taps.iter().map(|&(t, g)| g * self.history.get(self.delay + t).copied().unwrap_or(0.0)).sum();
            self.seed = self.seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = ((self.seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0) * 0.0005;
            echo + noise
        }
    }

    /// Runs `far` through the room into a chain with the real canceller;
    /// returns the VAD's events, what the mic heard and what came out.
    fn run(far: &[f32], near: &[f32], room: &mut Room, cancel: bool) -> (Vec<VadEvent>, Vec<f32>, Vec<f32>, Option<EchoStats>) {
        run_at(ECHO_RATE, far, near, room, cancel)
    }

    /// [`run`] with devices at `rate` (the chain hands the VAD 16 kHz).
    fn run_at(rate: u32, far: &[f32], near: &[f32], room: &mut Room, cancel: bool) -> (Vec<VadEvent>, Vec<f32>, Vec<f32>, Option<EchoStats>) {
        let bus = EchoBus::new();
        let mut src = bus.add_source(rate);
        let echo = cancel.then(|| EchoSetup { reader: bus.reader(), canceller: new_canceller(), guard_db: 6.0 });
        let mut chain = CaptureChain::new(rate, ECHO_RATE, VadConfig::default(), echo);
        let k = rate as usize / ECHO_RATE as usize;
        let mut ev = Vec::new();
        chain.push(&[], &mut ev);
        let (mut heard, mut cleaned) = (Vec::new(), Vec::new());
        let at = |x: &[f32], i: usize| x.get(i).copied().unwrap_or(0.0);
        let n = far.len().max(near.len());
        // devices deliver in uneven blocks: 10 ms from the speaker, 20 or 30 from the mic
        let mut i = 0;
        let mut block = 0;
        while i < n {
            let len = if block % 2 == 0 { 320 * k } else { 480 * k };
            let end = (i + len).min(n);
            let mut mic = Vec::new();
            for j in i..end {
                let f = at(far, j);
                src.push(f);
                mic.push(room.step(f) + at(near, j));
            }
            heard.extend_from_slice(&mic);
            let before = ev.len();
            chain.push(&mic, &mut ev);
            for e in &ev[before..] {
                match e {
                    VadEvent::Audio(a) => cleaned.extend_from_slice(a),
                    VadEvent::SpeechStart => println!("  phrase starts at {:.2} s", end as f32 / rate as f32),
                    _ => {}
                }
            }
            i = end;
            block += 1;
        }
        chain.flush(&mut ev);
        let stats = chain.echo_stats();
        (ev, heard, cleaned, stats)
    }

    fn starts(ev: &[VadEvent]) -> usize {
        ev.iter().filter(|e| matches!(e, VadEvent::SpeechStart)).count()
    }

    /// Measures ERLE directly: the canceller alone, frame by frame, past
    /// the first 3 s (convergence).
    #[test]
    fn removes_the_echo_of_a_room() {
        let far = speech_like_signal(ECHO_RATE, 10);
        let mut room = Room::new(80, 0.5, 50.0);
        let mut c = SonoraCanceller::new();
        let (mut mic_db, mut out_db) = (Vec::new(), Vec::new());
        for (k, f) in far.chunks_exact(ECHO_FRAME).enumerate() {
            let mut mic: Vec<f32> = f.iter().map(|&x| room.step(x)).collect();
            c.render(f);
            let before = mic.clone();
            c.capture(&mut mic);
            if k >= 300 && db(f) > -40.0 {
                mic_db.push(rms(&before).powi(2));
                out_db.push(rms(&mic).powi(2));
            }
        }
        let erle = 10.0 * (mic_db.iter().sum::<f32>() / out_db.iter().sum::<f32>().max(1e-12)).log10();
        println!("ERLE {erle:.1} dB, AEC3's estimate at the end {:?}", c.stats());
        assert!(erle >= 15.0, "ERLE {erle:.1} dB");
    }

    #[test]
    fn echo_starts_no_phrase_and_speech_still_does() {
        let far = speech_like_signal(ECHO_RATE, 8);
        let quiet = vec![0.0; far.len()];
        let (ev, heard, _, _) = run(&far, &quiet, &mut Room::new(80, 0.5, 50.0), false);
        assert!(db(&heard) > -40.0);
        assert!(starts(&ev) >= 4, "without cancelling, the echo is speech: {}", starts(&ev));

        let (ev, _, _, stats) = run(&far, &quiet, &mut Room::new(80, 0.5, 50.0), true);
        println!("echo only: {} phrase(s), {stats:?}", starts(&ev));
        assert_eq!(starts(&ev), 0, "phrases from echo alone");

        // the person speaks over the translation after it has converged
        let mut near = vec![0.0f32; ECHO_RATE as usize * 6];
        near.extend(other_voice(ECHO_RATE, 2).iter().map(|x| x * 1.2));
        let (ev, _, _, _) = run(&far, &near, &mut Room::new(80, 0.5, 50.0), true);
        println!("double talk: {} phrase(s)", starts(&ev));
        assert!(starts(&ev) >= 2, "the person is still heard: {}", starts(&ev));
    }

    /// The person at the microphone: the test signal's voice, higher and
    /// faster, so it is not a copy of what is played.
    fn other_voice(rate: u32, phrases: u32) -> Vec<f32> {
        speech_like_signal(rate * 3 / 4, phrases)
    }

    /// Speech with sound up to 20 kHz, as a voice model makes it: harmonics
    /// of the test signal's voice plus hiss.
    fn broadband(rate: u32, phrases: u32) -> Vec<f32> {
        let base = speech_like_signal(rate, phrases);
        let mut seed = 99u32;
        let mut prev = 0.0f32;
        base.iter()
            .map(|&x| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let n = (seed >> 9) as f32 / (1u32 << 23) as f32 * 2.0 - 1.0;
                // hiss that follows the voice's loudness, tilted to the highs
                let hiss = (n - prev) * 0.5;
                prev = n;
                x + hiss * x.abs() * 2.0
            })
            .collect()
    }

    #[test]
    fn devices_at_48_khz_with_sound_above_8_khz() {
        let far = broadband(48_000, 8);
        let quiet = vec![0.0; far.len()];
        let (ev, _, _, _) = run_at(48_000, &far, &quiet, &mut Room::at(48_000, 80, 0.5, 50.0), false);
        assert!(starts(&ev) >= 4, "without cancelling, the echo is speech: {}", starts(&ev));
        let (ev, _, _, stats) = run_at(48_000, &far, &quiet, &mut Room::at(48_000, 80, 0.5, 50.0), true);
        println!("48 kHz echo only: {} phrase(s), {stats:?}", starts(&ev));
        assert_eq!(starts(&ev), 0, "phrases from echo alone");
        let mut near = vec![0.0f32; 48_000 * 6];
        near.extend(other_voice(48_000, 2).iter().map(|x| x * 1.2));
        let (ev, _, _, _) = run_at(48_000, &far, &near, &mut Room::at(48_000, 80, 0.5, 50.0), true);
        assert!(starts(&ev) >= 2, "the person is still heard: {}", starts(&ev));
    }

    /// With headphones the microphone hears nothing of what is played:
    /// quiet speech while Tolmachuk plays, from its first seconds on, still
    /// starts phrases (the guard stays off).
    #[test]
    fn headphones_lose_no_quiet_speech() {
        let far = speech_like_signal(ECHO_RATE, 6);
        let mut near = vec![0.0f32; ECHO_RATE as usize];
        // about 25 dB above the room's noise
        near.extend(other_voice(ECHO_RATE, 4).iter().map(|x| x * 0.06));
        let count = |cancel: bool| starts(&run(&far, &near, &mut Room::new(80, 0.0, 0.0), cancel).0);
        let plain = count(false);
        assert!(plain >= 3, "{plain}");
        assert_eq!(count(true), plain, "as many phrases as without cancellation");
    }

    /// Near-end speech alone (nothing played) goes through unharmed.
    #[test]
    fn speech_without_echo_is_left_alone() {
        let near = other_voice(ECHO_RATE, 3);
        let far = vec![0.0; near.len()];
        let mut room = Room::new(80, 0.5, 0.0);
        let mut c = SonoraCanceller::new();
        let (mut a, mut b) = (0.0f32, 0.0f32);
        for (k, (n, f)) in near.chunks_exact(ECHO_FRAME).zip(far.chunks_exact(ECHO_FRAME)).enumerate() {
            let mut mic: Vec<f32> = n.iter().zip(f).map(|(&x, &y)| x + room.step(y)).collect();
            c.render(f);
            let e = rms(&mic).powi(2);
            c.capture(&mut mic);
            if k > 50 {
                a += e;
                b += rms(&mic).powi(2);
            }
        }
        let loss = 10.0 * (a / b.max(1e-12)).log10();
        println!("near speech loss {loss:.1} dB");
        assert!(loss < 6.0, "{loss:.1} dB");
    }
}
