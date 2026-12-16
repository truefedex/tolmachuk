//! `kind = "sherpa_tts"`: speech synthesis.
//!
//! The translation is split into sentences; each sentence is synthesized and
//! handed to the output as soon as it is ready, so playback of the first
//! sentence starts while the rest is still being rendered.
//!
//! Recommended voices (commercial use allowed, CPU real-time):
//! * **Piper** (VITS) voices, e.g. `ru_RU-denis-medium` / `ru_RU-dmitri-medium`
//!   (check each voice's model card; many are CC0 or MIT, some are not).
//!   Need `phonemizer = "espeak-ng"` (the default for `model_type = "vits"`).
//! * **Kokoro 82M** (Apache-2.0): English, Spanish, French, Italian,
//!   Portuguese, Hindi, Japanese, Chinese; no Russian/Ukrainian. English works
//!   from the bundled lexicon, other languages need `phonemizer = "espeak-ng"`.
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model_type` | – | `"vits"` (Piper), `"kokoro"`, `"matcha"`, `"kitten"` |
//! | `model_dir` | – | base directory for relative paths |
//! | `model` | – | model `.onnx` (vits, kokoro, kitten) |
//! | `acoustic_model`, `vocoder` | – | matcha files |
//! | `tokens` | – | `tokens.txt` (required) |
//! | `voices` | – | kokoro/kitten `voices.bin` |
//! | `lexicon` | – | lexicon file(s), comma separated (kokoro English, matcha) |
//! | `dict_dir`, `lang` | – | passed to sherpa-onnx (kokoro) |
//! | `phonemizer` | `"espeak-ng"` for vits, else `"none"` | `"espeak-ng"`: run espeak-ng for IPA; `"none"`: the model's lexicon |
//! | `espeak_voice` | from `target_lang` | espeak-ng voice, e.g. `"ru"`, `"en-us"` |
//! | `espeak_program` | `"espeak-ng"` | path to the program |
//! | `speaker` | 0 | speaker id for multi-speaker models; a session's numeric `voice` overrides it |
//! | `speed` | 1.0 | multiplied by the session's `speed` |
//! | `noise_scale`, `noise_scale_w`, `length_scale` | 0.667, 0.8, 1.0 | vits/matcha sampling |
//! | `silence_scale` | 0.2 | pause length between sentences inside one call |
//! | `max_sentence_chars` | 200 | longer sentences are cut at commas/spaces |
//! | `threads`, `provider`, `debug` | min(cores, 4), `"cpu"`, false | ONNX Runtime settings |

use crate::espeak::{codepoints, voice_for_lang, Espeak};
use tolmach_core::text::split_sentences;
use crate::{model_file, model_files, Common};
use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig};
use std::sync::Arc;
use tolmach_core::config::EngineConfig;
use tolmach_core::engine::{StreamParams, TtsEngine, TtsSession};
use tolmach_core::registry::Params;

#[derive(Debug, Clone, PartialEq)]
pub enum Phonemizer {
    /// The model turns text into tokens itself (lexicon).
    None,
    EspeakNg { program: Option<String>, voice: Option<String> },
}

/// Per-engine generation settings (everything that isn't the model itself).
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    pub phonemizer: Phonemizer,
    pub speaker: i32,
    pub speed: f32,
    pub silence_scale: f32,
    pub max_sentence_chars: usize,
}

pub fn tts_config(p: &Params) -> tolmach_core::Result<(OfflineTtsConfig, Settings)> {
    let common = Common::from_params(p)?;
    let mut c = OfflineTtsConfig::default();
    let m = &mut c.model;
    m.num_threads = common.threads;
    m.provider = Some(common.provider);
    m.debug = common.debug;

    let model_type = p.str("model_type")?.ok_or_else(|| anyhow!("missing `model_type` (vits, kokoro, matcha, kitten)"))?;
    let tokens = model_file(p, "tokens", true)?;
    let lexicon = model_files(p, "lexicon")?;
    let dict_dir = model_file(p, "dict_dir", false)?;
    match model_type {
        "vits" => {
            m.vits.model = model_file(p, "model", true)?;
            m.vits.tokens = tokens;
            m.vits.lexicon = lexicon;
            m.vits.dict_dir = dict_dir;
            m.vits.noise_scale = p.float("noise_scale", 0.667)? as f32;
            m.vits.noise_scale_w = p.float("noise_scale_w", 0.8)? as f32;
            m.vits.length_scale = p.float("length_scale", 1.0)? as f32;
        }
        "kokoro" => {
            m.kokoro.model = model_file(p, "model", true)?;
            m.kokoro.voices = model_file(p, "voices", true)?;
            m.kokoro.tokens = tokens;
            m.kokoro.lexicon = lexicon;
            m.kokoro.dict_dir = dict_dir;
            m.kokoro.lang = p.str("lang")?.map(str::to_string);
            m.kokoro.length_scale = p.float("length_scale", 1.0)? as f32;
        }
        "kitten" => {
            m.kitten.model = model_file(p, "model", true)?;
            m.kitten.voices = model_file(p, "voices", true)?;
            m.kitten.tokens = tokens;
            m.kitten.lexicon = lexicon;
            m.kitten.length_scale = p.float("length_scale", 1.0)? as f32;
        }
        "matcha" => {
            m.matcha.acoustic_model = model_file(p, "acoustic_model", true)?;
            m.matcha.vocoder = model_file(p, "vocoder", true)?;
            m.matcha.tokens = tokens;
            m.matcha.lexicon = lexicon;
            m.matcha.dict_dir = dict_dir;
            m.matcha.noise_scale = p.float("noise_scale", 0.667)? as f32;
            m.matcha.length_scale = p.float("length_scale", 1.0)? as f32;
        }
        other => bail!("unknown `model_type` {other:?}"),
    }

    let default_phonemizer = if model_type == "vits" { "espeak-ng" } else { "none" };
    let phonemizer = match p.str("phonemizer")?.unwrap_or(default_phonemizer) {
        "none" => Phonemizer::None,
        "espeak-ng" | "espeak" => Phonemizer::EspeakNg {
            program: p.str("espeak_program")?.map(str::to_string),
            voice: p.str("espeak_voice")?.map(str::to_string),
        },
        other => bail!("`phonemizer` must be \"espeak-ng\" or \"none\", got {other:?}"),
    };
    let settings = Settings {
        phonemizer,
        speaker: p.int("speaker", 0)?.max(0) as i32,
        speed: p.float("speed", 1.0)?.clamp(0.25, 4.0) as f32,
        silence_scale: p.float("silence_scale", 0.2)? as f32,
        max_sentence_chars: p.int("max_sentence_chars", 200)?.max(0) as usize,
    };
    Ok((c, settings))
}

pub struct SherpaTts {
    name: String,
    tts: Arc<OfflineTts>,
    /// sherpa-onnx's front ends (lexicons, text normalizers) are not documented
    /// as safe for concurrent `generate` calls, so sessions take turns.
    lock: Arc<Mutex<()>>,
    rate: u32,
    num_speakers: i32,
    settings: Settings,
}

impl SherpaTts {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmach_core::Result<Self> {
        let p = Params::new(id, cfg);
        let (config, settings) = tts_config(&p).map_err(|e| anyhow!("engine {id:?}: {e:#}"))?;
        let t0 = std::time::Instant::now();
        let tts = OfflineTts::create(&config).ok_or_else(|| {
            anyhow!("engine {id:?}: sherpa-onnx could not load the TTS model (run with debug = true for details)")
        })?;
        let rate = tts.sample_rate().max(8_000) as u32;
        let num_speakers = tts.num_speakers();
        tracing::info!(engine = id, ms = t0.elapsed().as_millis() as u64, rate, num_speakers, "TTS model loaded");
        if num_speakers > 0 && settings.speaker >= num_speakers {
            bail!("engine {id:?}: `speaker` {} but the model has {num_speakers} speakers", settings.speaker);
        }
        Ok(Self {
            name: format!("sherpa-tts:{id}"),
            tts: Arc::new(tts),
            lock: Arc::new(Mutex::new(())),
            rate,
            num_speakers,
            settings,
        })
    }
}

impl TtsEngine for SherpaTts {
    fn name(&self) -> &str {
        &self.name
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn start_session(&self, params: &StreamParams) -> tolmach_core::Result<Box<dyn TtsSession>> {
        let speaker = match params.voice.as_deref().map(str::parse::<i32>) {
            None => self.settings.speaker,
            Some(Ok(sid)) if self.num_speakers == 0 || (0..self.num_speakers).contains(&sid) => sid,
            Some(_) => bail!(
                "session {:?}: voice {:?} must be a speaker number below {}",
                params.session,
                params.voice,
                self.num_speakers
            ),
        };
        let espeak = match &self.settings.phonemizer {
            Phonemizer::None => None,
            Phonemizer::EspeakNg { program, voice } => {
                let voice = voice.clone().unwrap_or_else(|| voice_for_lang(params.target_lang.as_str()));
                Some(Espeak::new(program.as_deref(), &voice)?)
            }
        };
        Ok(Box::new(SherpaTtsSession {
            tts: self.tts.clone(),
            lock: self.lock.clone(),
            espeak,
            speaker,
            base_speed: self.settings.speed * params.speed.clamp(0.25, 4.0),
            speed: self.settings.speed * params.speed.clamp(0.25, 4.0),
            silence_scale: self.settings.silence_scale,
            max_sentence_chars: self.settings.max_sentence_chars,
        }))
    }
}

struct SherpaTtsSession {
    tts: Arc<OfflineTts>,
    lock: Arc<Mutex<()>>,
    espeak: Option<Espeak>,
    speaker: i32,
    /// Configured speed (engine `speed` x session `speed`).
    base_speed: f32,
    speed: f32,
    silence_scale: f32,
    max_sentence_chars: usize,
}

impl TtsSession for SherpaTtsSession {
    fn set_speed_factor(&mut self, factor: f32) {
        self.speed = (self.base_speed * factor).clamp(0.25, 4.0);
    }

    fn synthesize(
        &mut self,
        text: &str,
        sink: &mut dyn FnMut(&[f32]) -> tolmach_core::Result<()>,
    ) -> tolmach_core::Result<()> {
        let text = normalize_apostrophes(text);
        for sentence in split_sentences(&text, self.max_sentence_chars) {
            let mut gen = GenerationConfig {
                speed: self.speed,
                sid: self.speaker,
                silence_scale: self.silence_scale,
                ..Default::default()
            };
            if let Some(e) = &self.espeak {
                let ipa = e.phonemize(&sentence)?;
                if ipa.trim().is_empty() {
                    continue;
                }
                tracing::trace!(%sentence, %ipa, "phonemized");
                gen.phoneme_codepoints = Some(vec![codepoints(&ipa)]);
            }
            let audio = {
                let _turn = self.lock.lock();
                self.tts.generate_with_config(&sentence, &gen, None::<fn(&[f32], f32) -> bool>)
            };
            let audio = audio.ok_or_else(|| anyhow!("TTS failed on {sentence:?}"))?;
            if !audio.samples().is_empty() {
                sink(audio.samples())?;
            }
        }
        Ok(())
    }
}

/// Typographic apostrophes (`Let’s`, which translators like to emit) to
/// ASCII: lexicons such as Kokoro's list only `let's` and skip the word
/// otherwise.
fn normalize_apostrophes(text: &str) -> std::borrow::Cow<'_, str> {
    const APOSTROPHES: [char; 4] = ['\u{2019}', '\u{2018}', '\u{02BC}', '\u{2032}'];
    if text.contains(APOSTROPHES) {
        std::borrow::Cow::Owned(text.replace(APOSTROPHES, "'"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn apostrophes_become_ascii() {
        assert_eq!(normalize_apostrophes("Let\u{2019}s check the project\u{2019}s status"), "Let's check the project's status");
        assert!(matches!(normalize_apostrophes("plain"), std::borrow::Cow::Borrowed(_)));
    }

    use super::*;

    fn dir_with(files: &[&str]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tolmach-tts-test-{}-{}",
            std::process::id(),
            files.join("_").len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), "").unwrap();
        }
        dir
    }

    fn parse(dir: &std::path::Path, extra: &str) -> tolmach_core::Result<(OfflineTtsConfig, Settings)> {
        let cfg: EngineConfig = toml::from_str(&format!(
            "role='tts'\nkind='sherpa_tts'\nmodel_dir='{}'\ntokens='tokens.txt'\n{extra}",
            dir.display()
        ))
        .unwrap();
        tts_config(&Params::new("t", &cfg))
    }

    #[test]
    fn piper_defaults_to_espeak() {
        let dir = dir_with(&["tokens.txt", "voice.onnx"]);
        let (c, s) = parse(&dir, "model_type='vits'\nmodel='voice.onnx'\nspeed=1.2").unwrap();
        assert!(c.model.vits.model.unwrap().ends_with("voice.onnx"));
        assert_eq!(s.phonemizer, Phonemizer::EspeakNg { program: None, voice: None });
        assert!((s.speed - 1.2).abs() < 1e-6);
        let (_, s) = parse(&dir, "model_type='vits'\nmodel='voice.onnx'\nphonemizer='none'").unwrap();
        assert_eq!(s.phonemizer, Phonemizer::None);
        assert!(parse(&dir, "model_type='vits'\nmodel='voice.onnx'\nphonemizer='x'").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn kokoro_uses_lexicon() {
        let dir = dir_with(&["tokens.txt", "model.onnx", "voices.bin", "lexicon-us-en.txt", "lexicon-zh.txt"]);
        let (c, s) = parse(
            &dir,
            "model_type='kokoro'\nmodel='model.onnx'\nvoices='voices.bin'\nlexicon='lexicon-us-en.txt,lexicon-zh.txt'\nspeaker=3",
        )
        .unwrap();
        assert_eq!(c.model.kokoro.lexicon.unwrap().split(',').count(), 2);
        assert_eq!(s.phonemizer, Phonemizer::None);
        assert_eq!(s.speaker, 3);
        assert!(parse(&dir, "model_type='kokoro'\nmodel='model.onnx'").is_err(), "voices required");
        assert!(parse(&dir, "model='model.onnx'").is_err(), "model_type required");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Real voice test, e.g. a Piper voice:
    /// `TOLMACH_TEST_PIPER=<dir with *.onnx and tokens.txt> TOLMACH_TEST_PIPER_LANG=ru`.
    /// Writes `tolmach-tts-test.wav` in the current directory.
    #[test]
    #[ignore]
    fn real_piper_voice() {
        let dir = std::env::var("TOLMACH_TEST_PIPER").expect("TOLMACH_TEST_PIPER");
        let lang = std::env::var("TOLMACH_TEST_PIPER_LANG").unwrap_or_else(|_| "ru".into());
        let model = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .find(|p| p.extension().is_some_and(|x| x == "onnx"))
            .expect("an .onnx file");
        let cfg: EngineConfig = toml::from_str(&format!(
            "role='tts'\nkind='sherpa_tts'\nmodel_type='vits'\nmodel='{}'\ntokens='{dir}/tokens.txt'",
            model.display()
        ))
        .unwrap();
        let tts = SherpaTts::from_config("t", &cfg).unwrap();
        let mut s = tts.start_session(&StreamParams::new("t", "en", lang.as_str())).unwrap();
        let mut all = Vec::new();
        s.synthesize("Добрый день! Это проверка синтеза речи, первая фраза. И вторая.", &mut |b| {
            all.extend_from_slice(b);
            Ok(())
        })
        .unwrap();
        assert!(all.len() > tts.sample_rate() as usize, "expected more than a second of audio");
        sherpa_onnx::write("tolmach-tts-test.wav", &all, tts.sample_rate() as i32);
    }
}
