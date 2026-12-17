//! `tolmachd bench`: measure how fast the engines of one session are on this
//! computer, without audio devices.
//!
//! For each input utterance (a WAV file, or a phrase spoken by a TTS engine):
//!
//! 1. **ASR**: the audio is fed in 20 ms chunks as fast as possible. We record
//!    the real-time factor (compute time / audio time; must stay well below 1
//!    for live use), where in the audio the first partial text appeared, and
//!    the *finalize* time: how long `end_utterance` takes once speech stopped.
//! 2. **MT**: the final transcript is translated; time to the first sentence
//!    and to the whole translation.
//! 3. **TTS**: the translation is synthesized; time to the first audio block
//!    and the real-time factor.
//!
//! The *end-to-end* estimate is the delay from the moment the speaker stops
//! to the first translated sound: VAD silence wait (`hangover_ms`) + ASR
//! finalize + MT (whole utterance) + TTS first audio. Audio-device buffering
//! (tens of ms) is not included.

use anyhow::{anyhow, bail, Context};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tolmach_core::audio::LinearResampler;
use tolmach_core::config::{Chain, Config, EngineRole, SessionConfig};
use tolmach_core::engine::{AsrEngine, StreamParams, Translator, TtsEngine};
use tolmach_core::lang::Lang;
use tolmach_core::registry::{EngineSet, Registry};

pub struct BenchArgs {
    pub session: Option<String>,
    pub wav: Vec<PathBuf>,
    pub say: Vec<String>,
    pub say_engine: Option<String>,
    pub runs: usize,
    pub warmup: usize,
    pub chunk_ms: u32,
    pub save_dir: Option<PathBuf>,
    pub json: bool,
}

/// One measured pass over one input.
#[derive(Debug, Clone, Default, serde::Serialize)]
struct Sample {
    input: String,
    audio_ms: f64,
    asr_rtf: f64,
    asr_first_partial_audio_ms: Option<f64>,
    asr_finalize_ms: f64,
    mt_first_ms: f64,
    mt_total_ms: f64,
    tts_first_audio_ms: f64,
    tts_total_ms: f64,
    tts_rtf: f64,
    end_to_end_ms: f64,
    transcript: String,
    translation: String,
}

struct Input {
    name: String,
    /// Mono audio at the ASR engine's sample rate.
    samples: Vec<f32>,
}

pub fn run(cfg: &Config, registry: &Registry, args: BenchArgs) -> anyhow::Result<()> {
    if args.wav.is_empty() && args.say.is_empty() {
        bail!(
            "nothing to measure: pass --wav FILE (speech in the session's source language) \
             and/or --say \"a phrase\" (spoken by a TTS engine first)"
        );
    }
    let session = pick_session(cfg, args.session.as_deref())?;
    let (asr_id, mt_id, tts_id) = match (session.chain(), &session.asr, &session.mt, &session.tts) {
        (Some(Chain::Cascade), Some(a), Some(m), Some(t)) => (a.clone(), m.clone(), t.clone()),
        _ => bail!("session {:?} is not an ASR→MT→TTS session; bench measures cascades", session.name),
    };

    let say_engine = if args.say.is_empty() {
        None
    } else {
        Some(match &args.say_engine {
            Some(id) => id.clone(),
            None => default_say_engine(cfg, session).ok_or_else(|| {
                anyhow!(
                    "--say needs a TTS engine that speaks {:?}; pass --say-engine ID",
                    session.source_lang.as_str()
                )
            })?,
        })
    };

    let mut set = EngineSet::default();
    let mut wanted = vec![(asr_id.clone(), EngineRole::Asr), (mt_id.clone(), EngineRole::Mt), (tts_id.clone(), EngineRole::Tts)];
    if let Some(s) = &say_engine {
        wanted.push((s.clone(), EngineRole::Tts));
    }
    for (id, role) in wanted {
        if set.contains(&id) {
            continue;
        }
        let ecfg = cfg.engines.get(&id).with_context(|| format!("no engine {id:?} in config"))?;
        if ecfg.role != role {
            bail!("engine {id:?} is {}, expected {}", ecfg.role.as_str(), role.as_str());
        }
        let t0 = Instant::now();
        let h = registry.build(&id, ecfg)?;
        eprintln!("loaded {id:<14} ({}) in {} ms", ecfg.kind, t0.elapsed().as_millis());
        set.insert(id, h);
    }
    let asr = set.asr(&asr_id)?;
    let mt = set.mt(&mt_id)?;
    let tts = set.tts(&tts_id)?;

    // ---- inputs, resampled to the ASR rate
    let mut inputs = Vec::new();
    for path in &args.wav {
        let (rate, mono) = read_wav(path)?;
        inputs.push(Input { name: path.display().to_string(), samples: resample(&mono, rate, asr.sample_rate()) });
    }
    if let Some(say_id) = &say_engine {
        let say_tts = set.tts(say_id)?;
        let params = StreamParams::new("bench-say", session.source_lang.clone(), session.source_lang.clone());
        let mut s = say_tts.start_session(&params)?;
        for text in &args.say {
            let mut audio = Vec::new();
            s.synthesize(text, &mut |b| {
                audio.extend_from_slice(b);
                Ok(())
            })?;
            if audio.is_empty() {
                bail!("{say_id:?} produced no audio for {text:?}");
            }
            // Silence before the speech, as the VAD's pre-roll gives the ASR.
            let lead = say_tts.sample_rate() as usize * session.vad.pre_roll_ms as usize / 1000;
            let mut samples = vec![0.0; lead];
            samples.extend(audio);
            inputs.push(Input { name: format!("say: {text}"), samples: resample(&samples, say_tts.sample_rate(), asr.sample_rate()) });
        }
    }

    let params = StreamParams {
        voice: session.voice.clone(),
        ..StreamParams::new(session.name.clone(), session.source_lang.clone(), session.target_lang.clone())
    };
    let hangover_ms = session.vad.hangover_ms as f64;
    eprintln!(
        "session {:?}: {} -> {}, asr={asr_id} mt={mt_id} tts={tts_id}, {} input(s), {} warm-up + {} run(s)",
        session.name,
        session.source_lang.as_str(),
        session.target_lang.as_str(),
        inputs.len(),
        args.warmup,
        args.runs
    );

    let mut samples = Vec::new();
    for input in &inputs {
        for run in 0..args.warmup + args.runs.max(1) {
            let keep_audio = run == args.warmup && args.save_dir.is_some();
            let (sample, audio) = measure(input, &asr, &mt, &tts, &params, args.chunk_ms, hangover_ms, keep_audio)?;
            if run == args.warmup {
                if !args.json {
                    println!("\n{}", input.name);
                    println!("  heard:      {}", sample.transcript);
                    println!("  translated: {}", sample.translation);
                }
                if let (Some(dir), Some(audio)) = (&args.save_dir, audio) {
                    std::fs::create_dir_all(dir)?;
                    let file = dir.join(format!("bench-{}.wav", samples.len() / args.runs.max(1) + 1));
                    write_wav(&file, tts.sample_rate(), &audio)?;
                    if !args.json {
                        println!("  saved:      {}", file.display());
                    }
                }
            }
            if run >= args.warmup {
                samples.push(sample);
            }
        }
    }

    if args.json {
        println!("{}", serde_json::to_string_pretty(&samples)?);
    } else {
        print_table(&samples, hangover_ms);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn measure(
    input: &Input,
    asr: &Arc<dyn AsrEngine>,
    mt: &Arc<dyn Translator>,
    tts: &Arc<dyn TtsEngine>,
    params: &StreamParams,
    chunk_ms: u32,
    hangover_ms: f64,
    keep_audio: bool,
) -> anyhow::Result<(Sample, Option<Vec<f32>>)> {
    let rate = asr.sample_rate() as f64;
    let chunk = ((rate * chunk_ms.max(1) as f64 / 1000.0) as usize).max(1);
    let audio_ms = input.samples.len() as f64 * 1000.0 / rate;

    // ---- ASR
    let mut stream = asr.start_stream(params)?;
    let mut compute = Duration::ZERO;
    let mut first_partial = None;
    let mut finals: Vec<String> = Vec::new();
    for (i, block) in input.samples.chunks(chunk).enumerate() {
        let t0 = Instant::now();
        let out = stream.push_audio(block)?;
        compute += t0.elapsed();
        for t in out {
            if first_partial.is_none() && !t.text.is_empty() {
                first_partial = Some(((i + 1) * chunk) as f64 * 1000.0 / rate);
            }
            if t.is_final && !t.text.is_empty() {
                finals.push(t.text);
            }
        }
    }
    let t0 = Instant::now();
    for t in stream.end_utterance()? {
        if t.is_final && !t.text.is_empty() {
            finals.push(t.text);
        }
    }
    let finalize = t0.elapsed();
    compute += finalize;
    let transcript = finals.join(" ");

    // ---- MT
    let mut mt_session = mt.start_session(params)?;
    let t0 = Instant::now();
    let mut mt_first = None;
    let translation = if transcript.is_empty() {
        String::new()
    } else {
        mt_session.translate(&transcript, &mut |_| {
            mt_first.get_or_insert_with(|| t0.elapsed());
        })?
    };
    let mt_total = t0.elapsed();

    // ---- TTS
    let mut tts_session = tts.start_session(params)?;
    let mut tts_first = None;
    let mut out_samples = 0usize;
    let mut kept = keep_audio.then(Vec::new);
    let t0 = Instant::now();
    if !translation.is_empty() {
        tts_session.synthesize(&translation, &mut |b| {
            tts_first.get_or_insert_with(|| t0.elapsed());
            out_samples += b.len();
            if let Some(k) = kept.as_mut() {
                k.extend_from_slice(b);
            }
            Ok(())
        })?;
    }
    let tts_total = t0.elapsed();
    let tts_audio_ms = out_samples as f64 * 1000.0 / tts.sample_rate() as f64;

    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    let tts_first_ms = ms(tts_first.unwrap_or(tts_total));
    let sample = Sample {
        input: input.name.clone(),
        audio_ms,
        asr_rtf: ms(compute) / audio_ms.max(1.0),
        asr_first_partial_audio_ms: first_partial,
        asr_finalize_ms: ms(finalize),
        mt_first_ms: ms(mt_first.unwrap_or(mt_total)),
        mt_total_ms: ms(mt_total),
        tts_first_audio_ms: tts_first_ms,
        tts_total_ms: ms(tts_total),
        tts_rtf: if tts_audio_ms > 0.0 { ms(tts_total) / tts_audio_ms } else { 0.0 },
        end_to_end_ms: hangover_ms + ms(finalize) + ms(mt_total) + tts_first_ms,
        transcript,
        translation,
    };
    Ok((sample, kept))
}

fn print_table(samples: &[Sample], hangover_ms: f64) {
    type Col = (&'static str, fn(&Sample) -> Option<f64>, &'static str);
    let cols: [Col; 9] = [
        ("ASR real-time factor", |s| Some(s.asr_rtf), "x"),
        ("ASR first text at (audio)", |s| s.asr_first_partial_audio_ms, "ms"),
        ("ASR finalize after speech", |s| Some(s.asr_finalize_ms), "ms"),
        ("MT first sentence", |s| Some(s.mt_first_ms), "ms"),
        ("MT whole utterance", |s| Some(s.mt_total_ms), "ms"),
        ("TTS first audio", |s| Some(s.tts_first_audio_ms), "ms"),
        ("TTS real-time factor", |s| Some(s.tts_rtf), "x"),
        ("TTS whole utterance", |s| Some(s.tts_total_ms), "ms"),
        ("END-TO-END (speech stop -> sound)", |s| Some(s.end_to_end_ms), "ms"),
    ];
    println!("\n{:<36} {:>10} {:>10} {:>10}", "", "median", "p90", "max");
    for (name, f, unit) in cols {
        let mut v: Vec<f64> = samples.iter().filter_map(f).collect();
        if v.is_empty() {
            println!("{name:<36} {:>10}", "-");
            continue;
        }
        v.sort_by(|a, b| a.total_cmp(b));
        let fmt = |x: f64| if unit == "x" { format!("{x:.2}x") } else { format!("{x:.0} ms") };
        println!("{name:<36} {:>10} {:>10} {:>10}", fmt(percentile(&v, 0.5)), fmt(percentile(&v, 0.9)), fmt(*v.last().unwrap()));
    }
    println!(
        "\nEnd-to-end = VAD silence wait {hangover_ms:.0} ms + ASR finalize + MT + TTS first audio.\n\
         A real-time factor below 1.0 keeps up with live speech; aim for 0.3 or less."
    );
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

fn pick_session<'a>(cfg: &'a Config, name: Option<&str>) -> anyhow::Result<&'a SessionConfig> {
    match name {
        Some(n) => cfg.sessions.iter().find(|s| s.name == n).with_context(|| format!("no session {n:?} in config")),
        None => cfg
            .sessions
            .iter()
            .find(|s| s.enabled && s.chain() == Some(Chain::Cascade))
            .context("no enabled ASR→MT→TTS session in config; pass --session"),
    }
}

/// A TTS engine of another session that speaks this session's source language.
fn default_say_engine(cfg: &Config, session: &SessionConfig) -> Option<String> {
    let base = |l: &Lang| l.as_str().split(['-', '_']).next().unwrap_or("").to_ascii_lowercase();
    cfg.sessions
        .iter()
        .find(|s| s.name != session.name && base(&s.target_lang) == base(&session.source_lang) && s.tts.is_some())
        .and_then(|s| s.tts.clone())
}

fn read_wav(path: &Path) -> anyhow::Result<(u32, Vec<f32>)> {
    let mut r = hound::WavReader::open(path).with_context(|| format!("opening {}", path.display()))?;
    let spec = r.spec();
    let interleaved: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => r.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32;
            r.samples::<i32>().map(|s| s.map(|v| v as f32 * scale)).collect::<Result<_, _>>()?
        }
    };
    let mut mono = Vec::with_capacity(interleaved.len() / spec.channels.max(1) as usize);
    tolmach_core::audio::downmix_to_mono(&interleaved, spec.channels as usize, &mut mono);
    Ok((spec.sample_rate, mono))
}

fn write_wav(path: &Path, rate: u32, samples: &[f32]) -> anyhow::Result<()> {
    let spec = hound::WavSpec { channels: 1, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
    let mut w = hound::WavWriter::create(path, spec).with_context(|| format!("creating {}", path.display()))?;
    for s in samples {
        w.write_sample((s.clamp(-1.0, 1.0) * i16::MAX as f32) as i16)?;
    }
    w.finalize()?;
    Ok(())
}

fn resample(samples: &[f32], from: u32, to: u32) -> Vec<f32> {
    let mut out = Vec::with_capacity(samples.len() * to as usize / from.max(1) as usize + 1);
    LinearResampler::new(from, to).process(samples, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_runs_on_stub_engines() {
        let cfg: Config = toml::from_str(tolmach_core::config::EXAMPLE_TOML).unwrap();
        let reg = Registry::with_builtin();
        let dir = std::env::temp_dir().join(format!("tolmach-bench-{}", std::process::id()));
        let wav = dir.join("in.wav");
        std::fs::create_dir_all(&dir).unwrap();
        let tone: Vec<f32> = (0..16000).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        write_wav(&wav, 16000, &tone).unwrap();
        // Only stub engines are compiled into the test registry, so point the
        // first session at them.
        let mut cfg = cfg;
        let s = &mut cfg.sessions[0];
        s.asr = Some("asr_stub".into());
        s.mt = Some("mt_stub".into());
        s.tts = Some("tts_stub".into());
        s.s2s = None;
        let name = s.name.clone();
        let args = BenchArgs {
            session: Some(name),
            wav: vec![wav],
            say: vec![],
            say_engine: None,
            runs: 2,
            warmup: 1,
            chunk_ms: 20,
            save_dir: Some(dir.clone()),
            json: true,
        };
        run(&cfg, &reg, args).unwrap();
        assert!(dir.join("bench-1.wav").exists());
    }

    /// The real-model example config parses, validates and only names engine
    /// kinds this build provides.
    #[test]
    fn models_example_config_is_valid() {
        let cfg: Config = toml::from_str(include_str!("../../../config/models.example.toml")).unwrap();
        cfg.validate().unwrap();
        let reg = crate::registry();
        for (id, e) in &cfg.engines {
            let kinds = reg.kinds(e.role);
            let optional = matches!(e.kind.as_str(), "sherpa_online" | "sherpa_offline" | "sherpa_tts" | "ct2");
            assert!(kinds.contains(&e.kind) || optional, "engine {id}: kind {} not built", e.kind);
        }
        // With the default features every engine resolves.
        #[cfg(all(feature = "sherpa", feature = "ct2"))]
        for (id, e) in &cfg.engines {
            assert!(reg.kinds(e.role).contains(&e.kind), "engine {id}: kind {}", e.kind);
            // Models are not downloaded here: loading must say how to get them.
            if !crate::bench::tests::models_present() {
                let err = format!("{:#}", reg.build(id, e).err().expect("models are missing"));
                assert!(err.contains("download-models.sh"), "engine {id}: {err}");
            }
        }
    }

    fn models_present() -> bool {
        tolmach_core::registry::expand_tilde("~/.local/share/tolmach/models").exists()
    }

    #[test]
    fn percentiles() {
        let v = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        assert_eq!(percentile(&v, 0.5), 6.0);
        assert_eq!(percentile(&v, 0.9), 9.0);
        assert_eq!(percentile(&[3.0], 0.9), 3.0);
    }
}
