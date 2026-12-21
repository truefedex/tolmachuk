//! `kind = "sherpa_online"`: streaming speech recognition.
//!
//! Audio is decoded while the person speaks, so partial text appears in the
//! subtitles right away and only the last chunk is left to decode when the
//! VAD says the utterance ended. This is the low-latency choice.
//!
//! Recommended model: **Nemotron 3.5 ASR Streaming 0.6B** (NVIDIA, OpenMDW
//! license, about 40 languages incl. English, Russian, Ukrainian, German,
//! Spanish; 560 ms chunks), exported by sherpa-onnx as
//! `sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11`.
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model_dir` | – | base directory for the relative file paths below |
//! | `encoder`, `decoder`, `joiner` | – | transducer model files (Nemotron, Zipformer, NeMo FastConformer) |
//! | `model` | – | single-file CTC model instead of a transducer |
//! | `model_type` | – | for `model`: `"nemo_ctc"`, `"zipformer2_ctc"` or `"t_one_ctc"` |
//! | `tokens` | – | `tokens.txt` (required) |
//! | `language` | `"session"` | `"session"`: the session's `source_lang`; `"auto"`: let the model detect; `"none"`: model has no language option; or a fixed code like `"ru"` |
//! | `tail_padding_ms` | 800 | silence fed after the utterance so the last chunk is decoded |
//! | `decoding_method` | `"greedy_search"` | or `"modified_beam_search"` (needed for `hotwords_file`) |
//! | `max_active_paths` | 4 | beam size for `modified_beam_search` |
//! | `hotwords_file`, `hotwords_score` | –, 1.5 | boost names and terms |
//! | `threads`, `provider`, `debug` | min(cores, 4), `"cpu"`, false | ONNX Runtime settings |

use crate::{model_file, Common};
use anyhow::{anyhow, bail};
use sherpa_onnx::{OnlineRecognizer, OnlineRecognizerConfig, OnlineStream};
use std::sync::Arc;
use tolmachuk_core::audio::samples_to_duration;
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::{AsrEngine, AsrStream, StreamParams, Transcript};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::registry::Params;

pub const SAMPLE_RATE: u32 = 16_000;

/// How the stream's language is chosen (for multilingual models such as
/// Nemotron 3.5 that take a per-stream `language` option).
#[derive(Debug, Clone, PartialEq)]
pub enum LanguageMode {
    Session,
    Auto,
    None,
    Fixed(String),
}

impl LanguageMode {
    pub fn parse(s: &str) -> Self {
        match s {
            "session" | "" => Self::Session,
            "auto" => Self::Auto,
            "none" => Self::None,
            other => Self::Fixed(other.to_string()),
        }
    }
    /// The value for the stream's `language` option, if any.
    pub fn resolve(&self, session_lang: &Lang) -> Option<String> {
        match self {
            Self::Session if session_lang.is_auto() => Some("auto".into()),
            Self::Session => Some(base_lang(session_lang.as_str())),
            Self::Auto => Some("auto".into()),
            Self::None => None,
            Self::Fixed(l) => Some(l.clone()),
        }
    }
}

/// "pt-BR" -> "pt": ASR models name languages by their ISO 639-1 code.
pub(crate) fn base_lang(tag: &str) -> String {
    tag.split(['-', '_']).next().unwrap_or(tag).to_ascii_lowercase()
}

pub struct OnlineAsr {
    name: String,
    recognizer: Arc<OnlineRecognizer>,
    language: LanguageMode,
    tail_padding: usize,
}

/// The sherpa-onnx config for an engine section, without loading anything.
pub fn recognizer_config(p: &Params) -> tolmachuk_core::Result<OnlineRecognizerConfig> {
    let common = Common::from_params(p)?;
    let mut c = OnlineRecognizerConfig::default();
    c.feat_config.sample_rate = SAMPLE_RATE as i32;
    let m = &mut c.model_config;
    m.tokens = model_file(p, "tokens", true)?;
    m.num_threads = common.threads;
    m.provider = Some(common.provider);
    m.debug = common.debug;

    if p.str("encoder")?.is_some() {
        m.transducer.encoder = model_file(p, "encoder", true)?;
        m.transducer.decoder = model_file(p, "decoder", true)?;
        m.transducer.joiner = model_file(p, "joiner", true)?;
    } else if p.str("model")?.is_some() {
        let file = model_file(p, "model", true)?;
        match p.str("model_type")?.unwrap_or("") {
            "nemo_ctc" => m.nemo_ctc.model = file,
            "zipformer2_ctc" => m.zipformer2_ctc.model = file,
            "t_one_ctc" => m.t_one_ctc.model = file,
            other => bail!("`model_type` must be nemo_ctc, zipformer2_ctc or t_one_ctc for a single-file model, got {other:?}"),
        }
    } else {
        bail!("set `encoder`/`decoder`/`joiner` (transducer) or `model` + `model_type` (CTC)");
    }

    let method = p.str("decoding_method")?.unwrap_or("greedy_search");
    if !matches!(method, "greedy_search" | "modified_beam_search") {
        bail!("`decoding_method` must be greedy_search or modified_beam_search");
    }
    c.decoding_method = Some(method.to_string());
    c.max_active_paths = p.int("max_active_paths", 4)? as i32;
    if let Some(h) = model_file(p, "hotwords_file", false)? {
        if method != "modified_beam_search" {
            bail!("`hotwords_file` needs decoding_method = \"modified_beam_search\"");
        }
        c.hotwords_file = Some(h);
        c.hotwords_score = p.float("hotwords_score", 1.5)? as f32;
    }
    // Tolmachuk's own VAD decides where utterances end.
    c.enable_endpoint = false;
    Ok(c)
}

impl OnlineAsr {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        let p = Params::new(id, cfg);
        let config = recognizer_config(&p).map_err(|e| anyhow!("engine {id:?}: {e:#}"))?;
        let language = LanguageMode::parse(p.str("language")?.unwrap_or("session"));
        let tail_ms = p.int("tail_padding_ms", 800)?.clamp(0, 5_000) as usize;
        let t0 = std::time::Instant::now();
        let recognizer = OnlineRecognizer::create(&config).ok_or_else(|| {
            anyhow!("engine {id:?}: sherpa-onnx could not load the streaming model (run with debug = true for details)")
        })?;
        tracing::info!(engine = id, ms = t0.elapsed().as_millis() as u64, "streaming ASR model loaded");
        Ok(Self {
            name: format!("sherpa-online:{id}"),
            recognizer: Arc::new(recognizer),
            language,
            tail_padding: tail_ms * SAMPLE_RATE as usize / 1000,
        })
    }
}

impl AsrEngine for OnlineAsr {
    fn name(&self) -> &str {
        &self.name
    }
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }
    fn start_stream(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn AsrStream>> {
        let language = self.language.resolve(&params.source_lang);
        let stream = self.recognizer.create_stream();
        if let Some(l) = &language {
            stream.set_option("language", l);
        }
        let lang = match &language {
            Some(l) if l != "auto" => Some(Lang::new(l.clone())),
            _ => None,
        };
        Ok(Box::new(OnlineAsrStream {
            recognizer: self.recognizer.clone(),
            stream,
            language,
            lang,
            tail_padding: self.tail_padding,
            last_partial: String::new(),
            utterance_samples: 0,
            total_samples: 0,
        }))
    }
}

struct OnlineAsrStream {
    recognizer: Arc<OnlineRecognizer>,
    stream: OnlineStream,
    language: Option<String>,
    lang: Option<Lang>,
    tail_padding: usize,
    last_partial: String,
    utterance_samples: usize,
    total_samples: usize,
}

impl OnlineAsrStream {
    fn decode_ready(&self) {
        while self.recognizer.is_ready(&self.stream) {
            self.recognizer.decode(&self.stream);
        }
    }
    fn text(&self) -> String {
        self.recognizer.get_result(&self.stream).map(|r| r.text.trim().to_string()).unwrap_or_default()
    }
    fn transcript(&self, text: String, is_final: bool) -> Transcript {
        let end = samples_to_duration(self.total_samples, SAMPLE_RATE);
        Transcript {
            text,
            lang: self.lang.clone(),
            is_final,
            start: end.saturating_sub(samples_to_duration(self.utterance_samples, SAMPLE_RATE)),
            end,
        }
    }
}

impl AsrStream for OnlineAsrStream {
    fn push_audio(&mut self, samples: &[f32]) -> tolmachuk_core::Result<Vec<Transcript>> {
        if samples.is_empty() {
            return Ok(vec![]);
        }
        self.utterance_samples += samples.len();
        self.total_samples += samples.len();
        self.stream.accept_waveform(SAMPLE_RATE as i32, samples);
        self.decode_ready();
        let text = self.text();
        if text.is_empty() || text == self.last_partial {
            return Ok(vec![]);
        }
        self.last_partial = text.clone();
        Ok(vec![self.transcript(text, false)])
    }

    fn end_utterance(&mut self) -> tolmachuk_core::Result<Vec<Transcript>> {
        if self.utterance_samples == 0 {
            return Ok(vec![]);
        }
        if self.tail_padding > 0 {
            self.stream.accept_waveform(SAMPLE_RATE as i32, &vec![0.0; self.tail_padding]);
        }
        self.decode_ready();
        let text = self.text();
        let out = if text.is_empty() { vec![] } else { vec![self.transcript(text, true)] };
        // Same stream, fresh decoder state for the next utterance.
        self.recognizer.reset(&self.stream);
        if let Some(l) = &self.language {
            self.stream.set_option("language", l);
        }
        self.last_partial.clear();
        self.utterance_samples = 0;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_modes() {
        let uk = Lang::from("uk");
        assert_eq!(LanguageMode::parse("session").resolve(&uk).as_deref(), Some("uk"));
        assert_eq!(LanguageMode::parse("session").resolve(&Lang::from("pt-BR")).as_deref(), Some("pt"));
        assert_eq!(LanguageMode::parse("session").resolve(&Lang::from("auto")).as_deref(), Some("auto"));
        assert_eq!(LanguageMode::parse("auto").resolve(&uk).as_deref(), Some("auto"));
        assert_eq!(LanguageMode::parse("none").resolve(&uk), None);
        assert_eq!(LanguageMode::parse("ru").resolve(&uk).as_deref(), Some("ru"));
    }

    #[test]
    fn config_needs_a_model() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-online-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["tokens.txt", "encoder.onnx", "decoder.onnx", "joiner.onnx", "ctc.onnx"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let base = format!("role='asr'\nkind='sherpa_online'\nmodel_dir='{}'\ntokens='tokens.txt'\n", dir.display());
        let parse = |extra: &str| -> tolmachuk_core::Result<OnlineRecognizerConfig> {
            let cfg: EngineConfig = toml::from_str(&format!("{base}{extra}")).unwrap();
            recognizer_config(&Params::new("t", &cfg))
        };

        let c = parse("encoder='encoder.onnx'\ndecoder='decoder.onnx'\njoiner='joiner.onnx'\nthreads=2").unwrap();
        assert!(c.model_config.transducer.encoder.unwrap().ends_with("encoder.onnx"));
        assert_eq!(c.model_config.num_threads, 2);
        assert_eq!(c.decoding_method.as_deref(), Some("greedy_search"));
        assert!(!c.enable_endpoint);

        let c = parse("model='ctc.onnx'\nmodel_type='nemo_ctc'").unwrap();
        assert!(c.model_config.nemo_ctc.model.is_some());

        assert!(parse("").is_err());
        assert!(parse("model='ctc.onnx'").is_err());
        assert!(parse("encoder='encoder.onnx'\ndecoder='decoder.onnx'\njoiner='missing.onnx'").is_err());
        assert!(parse("encoder='encoder.onnx'\ndecoder='decoder.onnx'\njoiner='joiner.onnx'\nhotwords_file='tokens.txt'")
            .is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Real model test: `TOLMACHUK_TEST_ONLINE_ASR=<model dir> TOLMACHUK_TEST_WAV=<16k mono wav>`
    /// (the model dir must hold encoder/decoder/joiner `*.int8.onnx` and tokens.txt).
    #[test]
    #[ignore]
    fn real_model() {
        let dir = std::env::var("TOLMACHUK_TEST_ONLINE_ASR").expect("TOLMACHUK_TEST_ONLINE_ASR");
        let wav = std::env::var("TOLMACHUK_TEST_WAV").expect("TOLMACHUK_TEST_WAV");
        let lang = std::env::var("TOLMACHUK_TEST_LANG").unwrap_or_else(|_| "auto".into());
        let cfg: EngineConfig = toml::from_str(&format!(
            "role='asr'\nkind='sherpa_online'\nmodel_dir='{dir}'\nencoder='encoder.int8.onnx'\n\
             decoder='decoder.int8.onnx'\njoiner='joiner.int8.onnx'\ntokens='tokens.txt'"
        ))
        .unwrap();
        let asr = OnlineAsr::from_config("t", &cfg).unwrap();
        let wave = sherpa_onnx::Wave::read(&wav).expect("read wav");
        assert_eq!(wave.sample_rate(), 16_000, "use a 16 kHz wav");
        let mut s = asr.start_stream(&StreamParams::new("t", lang.as_str(), "en")).unwrap();
        for chunk in wave.samples().chunks(1600) {
            for t in s.push_audio(chunk).unwrap() {
                eprintln!("partial: {}", t.text);
            }
        }
        let fin = s.end_utterance().unwrap();
        eprintln!("final: {fin:?}");
        assert!(!fin.is_empty());
    }
}
