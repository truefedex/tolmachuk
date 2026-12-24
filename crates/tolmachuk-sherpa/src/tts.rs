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
//!   from the bundled lexicon, with numbers and words the lexicon lacks added
//!   by [`crate::english`] (names through espeak-ng when it is installed);
//!   other languages need `phonemizer = "espeak-ng"`.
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
//! | `noise_scale`, `noise_scale_w` | 0.667, 0.8 | vits/matcha sampling |
//! | `silence_scale` | 0.2 | pause length between sentences inside one call |
//! | `max_sentence_chars` | 200 | longer sentences are cut at commas/spaces |
//! | `threads`, `provider`, `debug` | min(cores, 4), `"cpu"`, false | ONNX Runtime settings |

use crate::english::{self, Lexicon};
use crate::espeak::{codepoints, voice_for_lang, Espeak};
use tolmachuk_core::text::split_sentences;
use crate::{model_file, model_files, Common};
use anyhow::{anyhow, bail};
use parking_lot::Mutex;
use sherpa_onnx::{GenerationConfig, OfflineTts, OfflineTtsConfig};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::{StreamParams, TtsEngine, TtsSession};
use tolmachuk_core::registry::Params;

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
    /// Kokoro's English lexicon, for the words it lacks ([`crate::english`]).
    pub english_lexicon: Option<String>,
    pub espeak_program: Option<String>,
    pub speaker: i32,
    pub silence_scale: f32,
    pub max_sentence_chars: usize,
}

pub fn tts_config(p: &Params) -> tolmachuk_core::Result<(OfflineTtsConfig, Settings)> {
    let common = Common::from_params(p)?;
    let mut c = OfflineTtsConfig::default();
    let m = &mut c.model;
    m.num_threads = common.threads;
    m.provider = Some(common.provider);
    m.debug = common.debug;

    let model_type = p.str("model_type")?.ok_or_else(|| anyhow!("missing `model_type` (vits, kokoro, matcha, kitten)"))?;
    let tokens = model_file(p, "tokens", true)?;
    let lexicon = model_files(p, "lexicon")?;
    let english_lexicon = lexicon
        .as_deref()
        .filter(|_| model_type == "kokoro")
        .and_then(|l| l.split(',').find(|f| Path::new(f).file_stem().is_some_and(|n| n.to_string_lossy().ends_with("-en"))))
        .map(str::to_string);
    let dict_dir = model_file(p, "dict_dir", false)?;
    match model_type {
        "vits" => {
            m.vits.model = model_file(p, "model", true)?;
            m.vits.tokens = tokens;
            m.vits.lexicon = lexicon;
            m.vits.dict_dir = dict_dir;
            m.vits.noise_scale = p.float("noise_scale", 0.667)? as f32;
            m.vits.noise_scale_w = p.float("noise_scale_w", 0.8)? as f32;
        }
        "kokoro" => {
            m.kokoro.model = model_file(p, "model", true)?;
            m.kokoro.voices = model_file(p, "voices", true)?;
            m.kokoro.tokens = tokens;
            m.kokoro.lexicon = lexicon;
            m.kokoro.dict_dir = dict_dir;
            m.kokoro.lang = p.str("lang")?.map(str::to_string);
        }
        "kitten" => {
            m.kitten.model = model_file(p, "model", true)?;
            m.kitten.voices = model_file(p, "voices", true)?;
            m.kitten.tokens = tokens;
            m.kitten.lexicon = lexicon;
        }
        "matcha" => {
            m.matcha.acoustic_model = model_file(p, "acoustic_model", true)?;
            m.matcha.vocoder = model_file(p, "vocoder", true)?;
            m.matcha.tokens = tokens;
            m.matcha.lexicon = lexicon;
            m.matcha.dict_dir = dict_dir;
            m.matcha.noise_scale = p.float("noise_scale", 0.667)? as f32;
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
    for key in ["speed", "length_scale"] {
        if !p.float(key, f64::NAN)?.is_nan() {
            tracing::warn!("TTS `{key}` is no longer used: set the session's `speed` instead");
        }
    }
    let settings = Settings {
        phonemizer,
        english_lexicon,
        espeak_program: p.str("espeak_program")?.map(str::to_string),
        speaker: p.int("speaker", 0)?.max(0) as i32,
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
    english: Option<Arc<Lexicon>>,
}

impl SherpaTts {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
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
        let english = match (&settings.phonemizer, &settings.english_lexicon) {
            (Phonemizer::None, Some(f)) => Some(Arc::new(Lexicon::load(Path::new(f))?)),
            _ => None,
        };
        Ok(Self {
            english,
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
    fn start_session(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn TtsSession>> {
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
        let target = params.target_lang.as_str().to_ascii_lowercase();
        let english = self.english.clone().filter(|_| target.split(['-', '_']).next() == Some("en")).map(|lexicon| {
            let espeak = Espeak::new(self.settings.espeak_program.as_deref(), "en-us")
                .map_err(|e| tracing::info!("English names not in the voice's lexicon will be spelled out: {e:#}"))
                .ok();
            English { lexicon, espeak, cache: HashMap::new() }
        });
        Ok(Box::new(SherpaTtsSession {
            english,
            tts: self.tts.clone(),
            lock: self.lock.clone(),
            espeak,
            speaker,
            silence_scale: self.settings.silence_scale,
            max_sentence_chars: self.settings.max_sentence_chars,
        }))
    }
}

/// What it takes to say English words the lexicon lacks.
struct English {
    lexicon: Arc<Lexicon>,
    espeak: Option<Espeak>,
    cache: HashMap<String, String>,
}

struct SherpaTtsSession {
    english: Option<English>,
    tts: Arc<OfflineTts>,
    lock: Arc<Mutex<()>>,
    espeak: Option<Espeak>,
    speaker: i32,
    silence_scale: f32,
    max_sentence_chars: usize,
}

impl TtsSession for SherpaTtsSession {
    fn synthesize(
        &mut self,
        text: &str,
        sink: &mut dyn FnMut(&[f32]) -> tolmachuk_core::Result<()>,
    ) -> tolmachuk_core::Result<()> {
        let text = normalize_apostrophes(text);
        for sentence in split_sentences(&text, self.max_sentence_chars) {
            let mut gen = GenerationConfig {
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
            } else if let Some(e) = &mut self.english {
                if let Some(p) = english::phonemes(&sentence, &e.lexicon, e.espeak.as_ref(), &mut e.cache) {
                    if p.is_empty() {
                        continue;
                    }
                    tracing::trace!(%sentence, phonemes = %p, "words added to the lexicon's");
                    gen.phoneme_codepoints = Some(vec![codepoints(&p)]);
                }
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
            "tolmachuk-tts-test-{}-{}",
            std::process::id(),
            files.join("_").len()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), "").unwrap();
        }
        dir
    }

    fn parse(dir: &std::path::Path, extra: &str) -> tolmachuk_core::Result<(OfflineTtsConfig, Settings)> {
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
        let (c, s) = parse(&dir, "model_type='vits'\nmodel='voice.onnx'").unwrap();
        assert!(c.model.vits.model.unwrap().ends_with("voice.onnx"));
        assert_eq!(s.phonemizer, Phonemizer::EspeakNg { program: None, voice: None });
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
    /// `TOLMACHUK_TEST_PIPER=<dir with *.onnx and tokens.txt> TOLMACHUK_TEST_PIPER_LANG=ru`.
    /// Writes `tolmachuk-tts-test.wav` in the current directory.
    #[test]
    #[ignore]
    fn real_piper_voice() {
        let dir = std::env::var("TOLMACHUK_TEST_PIPER").expect("TOLMACHUK_TEST_PIPER");
        let lang = std::env::var("TOLMACHUK_TEST_PIPER_LANG").unwrap_or_else(|_| "ru".into());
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
        sherpa_onnx::write("tolmachuk-tts-test.wav", &all, tts.sample_rate() as i32);
    }

    /// Kokoro says words its lexicon lacks, checked by listening to it:
    /// `TOLMACHUK_TEST_KOKORO=<kokoro-multi-lang-v1_0> TOLMACHUK_TEST_ONLINE_ASR=<Nemotron dir>`.
    /// `TOLMACHUK_TEST_TEXT` replaces the phrases (nothing is asserted then);
    /// `TOLMACHUK_TEST_NO_ESPEAK=1` tests a computer without espeak-ng.
    #[test]
    #[ignore]
    fn real_kokoro_says_every_word() {
        use tolmachuk_core::audio::LinearResampler;
        use tolmachuk_core::engine::AsrEngine;
        let dir = std::env::var("TOLMACHUK_TEST_KOKORO").expect("TOLMACHUK_TEST_KOKORO");
        let asr_dir = std::env::var("TOLMACHUK_TEST_ONLINE_ASR").expect("TOLMACHUK_TEST_ONLINE_ASR");
        let espeak = if std::env::var_os("TOLMACHUK_TEST_NO_ESPEAK").is_some() {
            "espeak_program='/nonexistent/espeak-ng'"
        } else {
            ""
        };
        let engine = |text: String| -> EngineConfig { toml::from_str(&text).unwrap() };
        let tts = SherpaTts::from_config(
            "t",
            &engine(format!(
                "role='tts'\nkind='sherpa_tts'\nmodel_type='kokoro'\nmodel_dir='{dir}'\nmodel='model.onnx'\n\
                 voices='voices.bin'\ntokens='tokens.txt'\nlexicon='lexicon-us-en.txt,lexicon-zh.txt'\nspeaker=3\n{espeak}"
            )),
        )
        .unwrap();
        let asr = crate::online::OnlineAsr::from_config(
            "a",
            &engine(format!(
                "role='asr'\nkind='sherpa_online'\nmodel_dir='{asr_dir}'\nencoder='encoder.int8.onnx'\n\
                 decoder='decoder.int8.onnx'\njoiner='joiner.int8.onnx'\ntokens='tokens.txt'"
            )),
        )
        .unwrap();
        // (what to say, what must be heard)
        let mut phrases: Vec<(String, Vec<&str>)> = [
            ("We have a lot of questions.", vec!["questions"]),
            ("That's what's missing from today's results.", vec!["that's", "what's", "today's", "results"]),
            ("The meeting starts in twenty minutes.", vec!["minutes"]),
            ("The company discussed new services and decided to wait.", vec!["discussed", "services"]),
        ]
        .map(|(t, w)| (t.to_string(), w))
        .into();
        if let Ok(t) = std::env::var("TOLMACHUK_TEST_TEXT") {
            phrases = t.split('|').map(|t| (t.to_string(), vec![])).collect();
        }
        let mut session = tts.start_session(&StreamParams::new("t", "ru", "en")).unwrap();
        for (i, (text, words)) in phrases.iter().enumerate() {
            let t0 = std::time::Instant::now();
            let mut audio = Vec::new();
            session
                .synthesize(text, &mut |b| {
                    audio.extend_from_slice(b);
                    Ok(())
                })
                .unwrap();
            let ms = t0.elapsed().as_millis();
            if let Ok(out) = std::env::var("TOLMACHUK_TEST_OUT") {
                sherpa_onnx::write(&format!("{out}/kokoro-{i}.wav"), &audio, tts.sample_rate() as i32);
            }
            let mut heard = asr.start_stream(&StreamParams::new("a", "en", "ru")).unwrap();
            let mut samples = vec![0.0; 16_000 / 2];
            LinearResampler::new(tts.sample_rate(), 16_000).process(&audio, &mut samples);
            samples.extend(vec![0.0; 16_000]);
            for chunk in samples.chunks(1600) {
                heard.push_audio(chunk).unwrap();
            }
            let heard = heard.end_utterance().unwrap().iter().map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
            println!("{text}\n  -> {heard}  ({ms} ms)");
            for w in words {
                assert!(normalize_apostrophes(&heard).to_lowercase().contains(w), "{w:?} is not heard in {heard:?}");
            }
        }
    }
}
