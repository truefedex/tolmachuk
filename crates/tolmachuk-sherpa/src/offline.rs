//! `kind = "sherpa_offline"`: non-streaming speech recognition.
//!
//! The utterance is buffered and decoded when the VAD says it ended. Offline
//! models are often more accurate than streaming ones, at the cost of the
//! whole decode happening after the speaker stops (about 0.2–0.5 s for a
//! short phrase with Parakeet on a 4-core CPU). Optional partial results
//! re-decode the buffer every `partial_every_ms`, which costs CPU.
//!
//! Recommended model: **Parakeet TDT 0.6B v3** (NVIDIA, CC-BY-4.0, 25
//! European languages incl. English, Russian, Ukrainian, German, Polish;
//! detects the language itself), exported by sherpa-onnx as
//! `sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8`.
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model_type` | – | `"nemo_transducer"` (Parakeet), `"transducer"` (Zipformer), `"nemo_ctc"`, `"whisper"`, `"sense_voice"`, `"canary"` |
//! | `model_dir` | – | base directory for relative paths |
//! | `encoder`, `decoder`, `joiner` | – | transducer / whisper / canary files (joiner: transducers only) |
//! | `model` | – | single-file models (nemo_ctc, sense_voice) |
//! | `tokens` | – | `tokens.txt` (required) |
//! | `language` | `""` | whisper / sense_voice / canary source language; empty = detect |
//! | `partial_every_ms` | 0 | re-decode for live subtitles every N ms of speech (0 = off) |
//! | `decoding_method` | `"greedy_search"` | or `"modified_beam_search"` (transducers) |
//! | `threads`, `provider`, `debug` | min(cores, 4), `"cpu"`, false | ONNX Runtime settings |

use crate::online::SAMPLE_RATE;
use crate::{model_file, Common};
use anyhow::{anyhow, bail};
use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig};
use std::sync::Arc;
use tolmachuk_core::audio::samples_to_duration;
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::{AsrEngine, AsrStream, StreamParams, Transcript};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::registry::Params;

pub struct OfflineAsr {
    name: String,
    recognizer: Arc<OfflineRecognizer>,
    partial_every: usize,
    language: Option<Lang>,
}

pub fn recognizer_config(p: &Params) -> tolmachuk_core::Result<OfflineRecognizerConfig> {
    let common = Common::from_params(p)?;
    let mut c = OfflineRecognizerConfig::default();
    c.feat_config.sample_rate = SAMPLE_RATE as i32;
    let language = p.str("language")?.unwrap_or("").to_string();
    let m = &mut c.model_config;
    m.tokens = model_file(p, "tokens", true)?;
    m.num_threads = common.threads;
    m.provider = Some(common.provider);
    m.debug = common.debug;

    let model_type = p.str("model_type")?.ok_or_else(|| {
        anyhow!("missing `model_type` (nemo_transducer, transducer, nemo_ctc, whisper, sense_voice, canary)")
    })?;
    match model_type {
        "nemo_transducer" | "transducer" => {
            m.transducer.encoder = model_file(p, "encoder", true)?;
            m.transducer.decoder = model_file(p, "decoder", true)?;
            m.transducer.joiner = model_file(p, "joiner", true)?;
            if model_type == "nemo_transducer" {
                m.model_type = Some("nemo_transducer".into());
            }
        }
        "nemo_ctc" => m.nemo_ctc.model = model_file(p, "model", true)?,
        "sense_voice" => {
            m.sense_voice.model = model_file(p, "model", true)?;
            m.sense_voice.language = Some(if language.is_empty() { "auto".into() } else { language.clone() });
            m.sense_voice.use_itn = p.bool("use_itn", true)?;
        }
        "whisper" => {
            m.whisper.encoder = model_file(p, "encoder", true)?;
            m.whisper.decoder = model_file(p, "decoder", true)?;
            m.whisper.language = Some(language.clone());
            m.whisper.task = Some("transcribe".into());
            m.whisper.tail_paddings = p.int("tail_paddings", -1)? as i32;
        }
        "canary" => {
            m.canary.encoder = model_file(p, "encoder", true)?;
            m.canary.decoder = model_file(p, "decoder", true)?;
            let l = if language.is_empty() { "en".to_string() } else { language.clone() };
            m.canary.src_lang = Some(l.clone());
            m.canary.tgt_lang = Some(l);
            m.canary.use_pnc = true;
        }
        other => bail!("unknown `model_type` {other:?}"),
    }
    let method = p.str("decoding_method")?.unwrap_or("greedy_search");
    if !matches!(method, "greedy_search" | "modified_beam_search") {
        bail!("`decoding_method` must be greedy_search or modified_beam_search");
    }
    c.decoding_method = Some(method.to_string());
    Ok(c)
}

impl OfflineAsr {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        let p = Params::new(id, cfg);
        let config = recognizer_config(&p).map_err(|e| anyhow!("engine {id:?}: {e:#}"))?;
        let partial_ms = p.int("partial_every_ms", 0)?.max(0) as usize;
        let language = p.str("language")?.filter(|l| !l.is_empty() && *l != "auto").map(Lang::from);
        let t0 = std::time::Instant::now();
        let recognizer = OfflineRecognizer::create(&config).ok_or_else(|| {
            anyhow!("engine {id:?}: sherpa-onnx could not load the model (run with debug = true for details)")
        })?;
        tracing::info!(engine = id, ms = t0.elapsed().as_millis() as u64, "offline ASR model loaded");
        Ok(Self {
            name: format!("sherpa-offline:{id}"),
            recognizer: Arc::new(recognizer),
            partial_every: partial_ms * SAMPLE_RATE as usize / 1000,
            language,
        })
    }
}

impl AsrEngine for OfflineAsr {
    fn name(&self) -> &str {
        &self.name
    }
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }
    fn start_stream(&self, _params: &StreamParams) -> tolmachuk_core::Result<Box<dyn AsrStream>> {
        Ok(Box::new(OfflineAsrStream {
            recognizer: self.recognizer.clone(),
            partial_every: self.partial_every,
            language: self.language.clone(),
            buffer: Vec::with_capacity(SAMPLE_RATE as usize * 10),
            since_partial: 0,
            last_partial: String::new(),
            total_samples: 0,
        }))
    }
}

struct OfflineAsrStream {
    recognizer: Arc<OfflineRecognizer>,
    partial_every: usize,
    language: Option<Lang>,
    buffer: Vec<f32>,
    since_partial: usize,
    last_partial: String,
    total_samples: usize,
}

impl OfflineAsrStream {
    fn decode(&self) -> (String, Option<Lang>) {
        let stream = self.recognizer.create_stream();
        stream.accept_waveform(SAMPLE_RATE as i32, &self.buffer);
        self.recognizer.decode(&stream);
        match stream.get_result() {
            Some(r) => {
                let detected = Some(r.lang.trim_matches(|c| c == '<' || c == '|' || c == '>').to_string())
                    .filter(|l| !l.is_empty())
                    .map(Lang::new);
                (r.text.trim().to_string(), self.language.clone().or(detected))
            }
            None => (String::new(), self.language.clone()),
        }
    }
    fn transcript(&self, text: String, lang: Option<Lang>, is_final: bool) -> Transcript {
        let end = samples_to_duration(self.total_samples, SAMPLE_RATE);
        Transcript {
            text,
            lang,
            is_final,
            start: end.saturating_sub(samples_to_duration(self.buffer.len(), SAMPLE_RATE)),
            end,
        }
    }
}

impl AsrStream for OfflineAsrStream {
    fn push_audio(&mut self, samples: &[f32]) -> tolmachuk_core::Result<Vec<Transcript>> {
        self.buffer.extend_from_slice(samples);
        self.total_samples += samples.len();
        self.since_partial += samples.len();
        if self.partial_every == 0 || self.since_partial < self.partial_every {
            return Ok(vec![]);
        }
        self.since_partial = 0;
        let (text, lang) = self.decode();
        if text.is_empty() || text == self.last_partial {
            return Ok(vec![]);
        }
        self.last_partial = text.clone();
        Ok(vec![self.transcript(text, lang, false)])
    }

    fn end_utterance(&mut self) -> tolmachuk_core::Result<Vec<Transcript>> {
        if self.buffer.is_empty() {
            return Ok(vec![]);
        }
        let (text, lang) = self.decode();
        let out = if text.is_empty() { vec![] } else { vec![self.transcript(text, lang, true)] };
        self.buffer.clear();
        self.since_partial = 0;
        self.last_partial.clear();
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_by_model_type() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-offline-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for f in ["tokens.txt", "encoder.onnx", "decoder.onnx", "joiner.onnx", "model.onnx"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        let base = format!("role='asr'\nkind='sherpa_offline'\nmodel_dir='{}'\ntokens='tokens.txt'\n", dir.display());
        let parse = |extra: &str| -> tolmachuk_core::Result<OfflineRecognizerConfig> {
            let cfg: EngineConfig = toml::from_str(&format!("{base}{extra}")).unwrap();
            recognizer_config(&Params::new("t", &cfg))
        };
        let tr = "encoder='encoder.onnx'\ndecoder='decoder.onnx'\njoiner='joiner.onnx'\n";

        let c = parse(&format!("model_type='nemo_transducer'\n{tr}")).unwrap();
        assert_eq!(c.model_config.model_type.as_deref(), Some("nemo_transducer"));
        assert!(c.model_config.transducer.joiner.is_some());

        let c = parse("model_type='whisper'\nencoder='encoder.onnx'\ndecoder='decoder.onnx'\nlanguage='ru'").unwrap();
        assert_eq!(c.model_config.whisper.language.as_deref(), Some("ru"));

        let c = parse("model_type='sense_voice'\nmodel='model.onnx'").unwrap();
        assert_eq!(c.model_config.sense_voice.language.as_deref(), Some("auto"));

        assert!(parse(tr).is_err(), "model_type is required");
        assert!(parse("model_type='nemo_ctc'").is_err(), "nemo_ctc needs `model`");
        assert!(parse("model_type='bogus'").is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Real model test: `TOLMACHUK_TEST_OFFLINE_ASR=<parakeet dir> TOLMACHUK_TEST_WAV=<16k mono wav>`.
    #[test]
    #[ignore]
    fn real_model() {
        let dir = std::env::var("TOLMACHUK_TEST_OFFLINE_ASR").expect("TOLMACHUK_TEST_OFFLINE_ASR");
        let wav = std::env::var("TOLMACHUK_TEST_WAV").expect("TOLMACHUK_TEST_WAV");
        let cfg: EngineConfig = toml::from_str(&format!(
            "role='asr'\nkind='sherpa_offline'\nmodel_type='nemo_transducer'\nmodel_dir='{dir}'\n\
             encoder='encoder.int8.onnx'\ndecoder='decoder.int8.onnx'\njoiner='joiner.int8.onnx'\ntokens='tokens.txt'"
        ))
        .unwrap();
        let asr = OfflineAsr::from_config("t", &cfg).unwrap();
        let wave = sherpa_onnx::Wave::read(&wav).expect("read wav");
        let mut s = asr.start_stream(&StreamParams::new("t", "auto", "en")).unwrap();
        s.push_audio(wave.samples()).unwrap();
        let fin = s.end_utterance().unwrap();
        eprintln!("final: {fin:?}");
        assert!(!fin.is_empty());
    }
}
