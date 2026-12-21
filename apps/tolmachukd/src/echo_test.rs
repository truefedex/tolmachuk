//! `tolmachukd echo-test`: plays test speech to the speakers, records the
//! microphone, and tells how loud the echo is before and after
//! cancellation. For trying echo cancellation on a real computer.

use crate::daemon::echo_setup;
use anyhow::bail;
use serde::Serialize;
use std::time::{Duration, Instant};
use tolmachuk_core::audio::ReadResult;
use tolmachuk_core::config::{Endpoint, GeneralConfig};
use tolmachuk_core::echo::{EchoBus, EchoProcessor, EchoStats, ECHO_FRAME, ECHO_RATE};
use tolmachuk_core::testing::speech_like_signal;

#[derive(clap::Args)]
pub struct EchoTestArgs {
    /// Microphone (a name, or part of one, from `tolmachukd devices`; default: the system's).
    #[arg(long)]
    input: Option<String>,
    /// Speakers (default: the system's).
    #[arg(long)]
    output: Option<String>,
    /// Phrases of test speech to play (about 2.5 s each).
    #[arg(long, default_value_t = 8)]
    phrases: u32,
    /// Print JSON.
    #[arg(long)]
    json: bool,
}

#[derive(Serialize)]
struct Report {
    input: String,
    output: String,
    /// The microphone while nothing plays.
    room_dbfs: f32,
    /// The microphone while Tolmachuk plays, after the first 5 s (the
    /// canceller is still learning the room before that).
    echo_dbfs: f32,
    /// The same after cancellation.
    after_dbfs: f32,
    /// How much was removed.
    removed_db: f32,
    stats: Option<EchoStats>,
}

fn endpoint(name: &Option<String>) -> Endpoint {
    match name {
        Some(n) => Endpoint::Device { name: n.clone() },
        None => Endpoint::Default,
    }
}

/// RMS without the frame's mean.
fn ac_rms(x: &[f32]) -> f64 {
    let n = x.len().max(1) as f64;
    let mean = x.iter().map(|&v| v as f64).sum::<f64>() / n;
    (x.iter().map(|&v| (v as f64 - mean).powi(2)).sum::<f64>() / n).sqrt()
}

fn db(energy: f64, n: usize) -> f32 {
    if n == 0 {
        return f32::NAN;
    }
    (10.0 * (energy / n as f64).max(1e-18).log10()) as f32
}

pub fn run(args: EchoTestArgs) -> anyhow::Result<()> {
    let general = GeneralConfig::default();
    let bus = EchoBus::new();
    let Some(setup) = echo_setup(&bus, 0.0) else {
        bail!("this build has no echo cancellation (feature `aec`)");
    };
    let mut output = tolmachuk_audio::open_output(&endpoint(&args.output), &general, Some(&bus))?;
    let mut input = tolmachuk_audio::open_input(&endpoint(&args.input), &general)?;
    let (in_desc, out_desc) = (input.describe(), output.describe());
    if !args.json {
        println!("playing test speech to {out_desc}, recording {in_desc}…");
    }
    let mut proc = EchoProcessor::new(input.sample_rate(), setup);

    let speech = speech_like_signal(output.sample_rate(), args.phrases.max(3));
    let length = Duration::from_secs_f64(speech.len() as f64 / output.sample_rate() as f64);
    output.write(&speech)?;
    let end = Instant::now() + length + Duration::from_secs(1);

    let (mut room, mut room_n) = (0f64, 0usize);
    let (mut echo, mut after, mut echo_n) = (0f64, 0f64, 0usize);
    let mut playing_frames = 0usize;
    // the first 5 s of sound only teach the canceller the room
    let learn = 5 * ECHO_RATE as usize / ECHO_FRAME;
    while Instant::now() < end {
        match input.read(Duration::from_millis(50))? {
            ReadResult::Audio(chunk) => proc.push(&chunk.samples, |f| {
                // sound only: a constant offset is no echo (and the
                // canceller's high-pass filter removes it anyway)
                let (r, c) = (ac_rms(f.raw), ac_rms(f.clean));
                if f.playing {
                    playing_frames += 1;
                    if playing_frames > learn {
                        echo += r * r;
                        after += c * c;
                        echo_n += 1;
                    }
                } else {
                    room += r * r;
                    room_n += 1;
                }
            }),
            ReadResult::Timeout => {}
            ReadResult::Eof => bail!("the microphone stopped"),
        }
    }
    let r = Report {
        input: in_desc,
        output: out_desc,
        room_dbfs: db(room, room_n),
        echo_dbfs: db(echo, echo_n),
        after_dbfs: db(after, echo_n),
        removed_db: db(echo, echo_n) - db(after, echo_n),
        stats: proc.stats(),
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&r)?);
        return Ok(());
    }
    println!("room noise at the microphone: {:6.1} dBFS", r.room_dbfs);
    println!("echo of the speakers:         {:6.1} dBFS", r.echo_dbfs);
    println!("after cancellation:           {:6.1} dBFS ({:.1} dB removed)", r.after_dbfs, r.removed_db);
    if let Some(s) = &r.stats {
        println!("canceller: {s}");
    }
    if r.echo_dbfs.is_nan() {
        println!("too short to tell: play more phrases (--phrases)");
    } else if r.echo_dbfs < -100.0 {
        println!(
            "the microphone gives no sound: muted, not connected, or blocked \
             (Windows: Settings › Privacy & security › Microphone; macOS: Microphone permission)"
        );
    } else if r.echo_dbfs - r.room_dbfs < 6.0 {
        println!("the microphone barely hears the speakers (headphones, or the volume is low): nothing to cancel");
    } else if r.after_dbfs - r.room_dbfs < 6.0 {
        println!("good: what is left of the echo is at the level of the room's noise");
    } else {
        println!(
            "some echo is left ({:.1} dB above the room's noise); a phrase needs the guard (`echo.guard_db`) to keep it out",
            r.after_dbfs - r.room_dbfs
        );
    }
    Ok(())
}
