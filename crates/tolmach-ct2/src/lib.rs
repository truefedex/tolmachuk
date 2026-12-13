//! # tolmach-ct2
//!
//! `kind = "ct2"` machine-translation engine backed by
//! [CTranslate2](https://github.com/OpenNMT/CTranslate2) through the
//! [`ct2rs`](https://crates.io/crates/ct2rs) bindings (MIT). CTranslate2 is
//! compiled from source by `ct2rs-sys` (needs cmake and a C++17 compiler).
//!
//! It runs encoder-decoder translation models converted to the CTranslate2
//! format with SentencePiece vocabularies:
//!
//! * [quickmt](https://huggingface.co/quickmt) models (`quickmt/quickmt-en-ru`,
//!   `quickmt-ru-en`, ...; CC-BY-4.0), the recommended default: small, fast on
//!   CPU and commercially usable. One model per language direction.
//! * Opus-MT / Marian models converted with `ct2-transformers-converter`
//!   (check each model's license).
//!
//! These models translate a direction they were trained for, so a session
//! needs one engine per direction (e.g. `mt_en_ru` and `mt_ru_en`). Set
//! `source_lang` / `target_lang` to have a wrong pairing rejected at start.
//!
//! The text of an utterance is split into sentences; each sentence is
//! translated in turn and the growing translation is reported as a partial,
//! so TTS can start speaking the first sentence early.
//!
//! Config keys (all optional except `model`):
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model` | – | directory with `model.bin` and the vocabularies (`~/` expanded) |
//! | `source_spm` | autodetect | source SentencePiece model (`src.spm.model` or `source.spm`) |
//! | `target_spm` | autodetect | target SentencePiece model (`tgt.spm.model` or `target.spm`) |
//! | `source_lang` / `target_lang` | – | the direction the model translates; checked against the session |
//! | `device` | `"cpu"` | `"cpu"` or `"cuda"` (CUDA needs the `cuda` feature) |
//! | `compute_type` | `"int8"` on CPU, `"int8_float16"` on CUDA | CTranslate2 compute type |
//! | `threads` | min(cores, 4) | CPU threads |
//! | `beam_size` | 2 | 1 is greedy and fastest |
//! | `max_decoding_length` | 256 | token limit per sentence |
//! | `split_sentences` | true | translate sentence by sentence (partials) |
//! | `max_sentence_chars` | 400 | longer sentences are cut at clauses |

use anyhow::{anyhow, bail, Context};
use ct2rs::tokenizers::sentencepiece::Tokenizer;
use ct2rs::{ComputeType, Config, Device, TranslationOptions, Translator};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;
use tolmach_core::config::EngineConfig;
use tolmach_core::engine::{StreamParams, Translator as MtEngine, TranslatorSession};
use tolmach_core::lang::Lang;
use tolmach_core::registry::{Params, Registry};
use tolmach_core::text::split_sentences;

/// Register `kind = "ct2"` for the MT role.
pub fn register(r: &mut Registry) {
    r.register_mt("ct2", |id, cfg| Ok(Arc::new(Ct2Translator::from_config(id, cfg)?)));
}

const SOURCE_SPM: &[&str] = &["src.spm.model", "source.spm", "source.model", "spm.model"];
const TARGET_SPM: &[&str] = &["tgt.spm.model", "target.spm", "target.model", "spm.model"];

#[derive(Debug, Clone)]
pub struct Ct2Options {
    pub model_dir: PathBuf,
    pub source_spm: PathBuf,
    pub target_spm: PathBuf,
    pub source_lang: Option<String>,
    pub target_lang: Option<String>,
    pub cuda: bool,
    pub compute_type: String,
    pub threads: usize,
    pub beam_size: usize,
    pub max_decoding_length: usize,
    pub split_sentences: bool,
    pub max_sentence_chars: usize,
}

impl Ct2Options {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmach_core::Result<Self> {
        let p = Params::new(id, cfg);
        let model_dir = p.path("model")?.ok_or_else(|| anyhow!("engine {id:?}: missing `model` (a CTranslate2 model directory)"))?;
        if !model_dir.join("model.bin").is_file() {
            bail!(
                "engine {id:?}: {} has no model.bin (download models with scripts/download-models.sh)",
                model_dir.display()
            );
        }
        let source_spm = spm_path(id, &model_dir, p.path("source_spm")?, SOURCE_SPM, "source_spm")?;
        let target_spm = spm_path(id, &model_dir, p.path("target_spm")?, TARGET_SPM, "target_spm")?;
        let cuda = match p.str("device")?.unwrap_or("cpu") {
            "cpu" => false,
            "cuda" | "gpu" => true,
            other => bail!("engine {id:?}: device must be \"cpu\" or \"cuda\", got {other:?}"),
        };
        let default_compute = if cuda { "int8_float16" } else { "int8" };
        let compute_type = p.str("compute_type")?.unwrap_or(default_compute).to_ascii_lowercase();
        parse_compute_type(&compute_type).with_context(|| format!("engine {id:?}"))?;
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let beam_size = p.int("beam_size", 2)?;
        if !(1..=16).contains(&beam_size) {
            bail!("engine {id:?}: beam_size must be 1..16, got {beam_size}");
        }
        Ok(Self {
            model_dir,
            source_spm,
            target_spm,
            source_lang: p.str("source_lang")?.map(str::to_string),
            target_lang: p.str("target_lang")?.map(str::to_string),
            cuda,
            compute_type,
            threads: p.int("threads", cores.min(4) as i64)?.clamp(1, 64) as usize,
            beam_size: beam_size as usize,
            max_decoding_length: p.int("max_decoding_length", 256)?.clamp(8, 4096) as usize,
            split_sentences: p.bool("split_sentences", true)?,
            max_sentence_chars: p.int("max_sentence_chars", 400)?.max(0) as usize,
        })
    }

    fn ct2_config(&self) -> tolmach_core::Result<Config> {
        Ok(Config {
            device: if self.cuda { Device::CUDA } else { Device::CPU },
            compute_type: parse_compute_type(&self.compute_type)?,
            num_threads_per_replica: if self.cuda { 0 } else { self.threads },
            ..Config::default()
        })
    }

    /// Error when the session asks for a direction this model does not translate.
    pub fn check_direction(&self, source: &Lang, target: &Lang) -> tolmach_core::Result<()> {
        if let Some(want) = &self.source_lang {
            if !source.is_auto() && !same_lang(source.as_str(), want) {
                bail!("this model translates from {want:?}, but the session speaks {:?}", source.as_str());
            }
        }
        if let Some(want) = &self.target_lang {
            if !same_lang(target.as_str(), want) {
                bail!("this model translates into {want:?}, but the session wants {:?}", target.as_str());
            }
        }
        Ok(())
    }
}

fn spm_path(id: &str, dir: &Path, explicit: Option<PathBuf>, candidates: &[&str], key: &str) -> tolmach_core::Result<PathBuf> {
    if let Some(p) = explicit {
        let p = if p.is_relative() { dir.join(p) } else { p };
        if !p.is_file() {
            bail!("engine {id:?}: {key} {} does not exist", p.display());
        }
        return Ok(p);
    }
    candidates
        .iter()
        .map(|c| dir.join(c))
        .find(|p| p.is_file())
        .ok_or_else(|| anyhow!("engine {id:?}: no SentencePiece model in {} (looked for {candidates:?}; set `{key}`)", dir.display()))
}

fn parse_compute_type(s: &str) -> tolmach_core::Result<ComputeType> {
    Ok(match s {
        "default" => ComputeType::DEFAULT,
        "auto" => ComputeType::AUTO,
        "float32" => ComputeType::FLOAT32,
        "int8" => ComputeType::INT8,
        "int8_float32" => ComputeType::INT8_FLOAT32,
        "int8_float16" => ComputeType::INT8_FLOAT16,
        "int8_bfloat16" => ComputeType::INT8_BFLOAT16,
        "int16" => ComputeType::INT16,
        "float16" => ComputeType::FLOAT16,
        "bfloat16" => ComputeType::BFLOAT16,
        other => bail!("unknown compute_type {other:?}"),
    })
}

/// `en` matches `en`, `en-US`, `en_GB`; case-insensitive.
fn same_lang(a: &str, b: &str) -> bool {
    fn base(s: &str) -> String {
        s.split(['-', '_']).next().unwrap_or(s).to_ascii_lowercase()
    }
    base(a) == base(b)
}

pub struct Ct2Translator {
    name: String,
    opts: Arc<Ct2Options>,
    translator: Arc<Translator<Tokenizer>>,
}

impl Ct2Translator {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmach_core::Result<Self> {
        Self::load(id, Ct2Options::from_config(id, cfg)?)
    }

    pub fn load(id: &str, opts: Ct2Options) -> tolmach_core::Result<Self> {
        let t0 = Instant::now();
        let tokenizer = Tokenizer::from_file(&opts.source_spm, &opts.target_spm)
            .with_context(|| format!("engine {id:?}: loading SentencePiece models"))?;
        let translator = Translator::with_tokenizer(&opts.model_dir, tokenizer, &opts.ct2_config()?)
            .with_context(|| format!("engine {id:?}: loading CTranslate2 model {}", opts.model_dir.display()))?;
        tracing::info!(
            engine = id,
            model = %opts.model_dir.display(),
            device = if opts.cuda { "cuda" } else { "cpu" },
            compute_type = %opts.compute_type,
            ms = t0.elapsed().as_millis() as u64,
            "ct2 translation model loaded"
        );
        Ok(Self { name: id.to_string(), opts: Arc::new(opts), translator: Arc::new(translator) })
    }

    /// Translate a list of sentences in one batch (used by the benchmark too).
    pub fn translate_sentences(&self, sentences: &[String]) -> tolmach_core::Result<Vec<String>> {
        if sentences.is_empty() {
            return Ok(vec![]);
        }
        let options = TranslationOptions {
            beam_size: self.opts.beam_size,
            max_decoding_length: self.opts.max_decoding_length,
            ..TranslationOptions::default()
        };
        let out = self
            .translator
            .translate_batch(sentences, &options, None)
            .with_context(|| format!("engine {:?}: translation failed", self.name))?;
        Ok(out.into_iter().map(|(text, _)| text.trim().to_string()).collect())
    }
}

impl MtEngine for Ct2Translator {
    fn name(&self) -> &str {
        &self.name
    }

    fn start_session(&self, params: &StreamParams) -> tolmach_core::Result<Box<dyn TranslatorSession>> {
        self.opts
            .check_direction(&params.source_lang, &params.target_lang)
            .with_context(|| format!("engine {:?}, session {:?}", self.name, params.session))?;
        Ok(Box::new(Ct2Session {
            engine: Ct2Translator { name: self.name.clone(), opts: self.opts.clone(), translator: self.translator.clone() },
        }))
    }
}

struct Ct2Session {
    engine: Ct2Translator,
}

impl TranslatorSession for Ct2Session {
    fn translate(&mut self, text: &str, on_partial: &mut dyn FnMut(&str)) -> tolmach_core::Result<String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(String::new());
        }
        let opts = &self.engine.opts;
        if !opts.split_sentences {
            return Ok(self.engine.translate_sentences(&[text.to_string()])?.join(" "));
        }
        let sentences = split_sentences(text, opts.max_sentence_chars);
        let mut done = String::new();
        for (i, sentence) in sentences.iter().enumerate() {
            let t = self.engine.translate_sentences(std::slice::from_ref(sentence))?.join(" ");
            if t.is_empty() {
                continue;
            }
            if !done.is_empty() {
                done.push(' ');
            }
            done.push_str(&t);
            if i + 1 < sentences.len() {
                on_partial(&done);
            }
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine_cfg(toml_src: &str) -> EngineConfig {
        toml::from_str(&format!("role = \"mt\"\n{toml_src}")).unwrap()
    }

    fn fake_model_dir(files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("tolmach-ct2-test-{}-{}", std::process::id(), files.join("+")));
        std::fs::create_dir_all(&dir).unwrap();
        for f in files {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        dir
    }

    #[test]
    fn options_autodetect_vocabularies() {
        let dir = fake_model_dir(&["model.bin", "src.spm.model", "tgt.spm.model"]);
        let cfg = engine_cfg(&format!("kind = \"ct2\"\nmodel = {:?}\nsource_lang = \"en\"\ntarget_lang = \"ru\"", dir.display().to_string()));
        let o = Ct2Options::from_config("mt", &cfg).unwrap();
        assert_eq!(o.source_spm, dir.join("src.spm.model"));
        assert_eq!(o.target_spm, dir.join("tgt.spm.model"));
        assert_eq!(o.compute_type, "int8");
        assert_eq!(o.beam_size, 2);
        assert!(o.check_direction(&Lang::from("en"), &Lang::from("ru")).is_ok());
        assert!(o.check_direction(&Lang::from("en-US"), &Lang::from("ru")).is_ok());
        assert!(o.check_direction(&Lang::from("ru"), &Lang::from("en")).is_err());
    }

    #[test]
    fn opus_mt_vocabulary_names() {
        let dir = fake_model_dir(&["model.bin", "source.spm", "target.spm"]);
        let cfg = engine_cfg(&format!("kind = \"ct2\"\nmodel = {:?}\ndevice = \"cuda\"", dir.display().to_string()));
        let o = Ct2Options::from_config("mt", &cfg).unwrap();
        assert_eq!(o.source_spm, dir.join("source.spm"));
        assert_eq!(o.compute_type, "int8_float16");
    }

    #[test]
    fn config_errors() {
        let empty = fake_model_dir(&["readme"]);
        let cfg = engine_cfg(&format!("kind = \"ct2\"\nmodel = {:?}", empty.display().to_string()));
        assert!(Ct2Options::from_config("mt", &cfg).unwrap_err().to_string().contains("model.bin"));

        let dir = fake_model_dir(&["model.bin", "src.spm.model", "tgt.spm.model"]);
        for bad in ["compute_type = \"int3\"", "device = \"tpu\"", "beam_size = 0"] {
            let cfg = engine_cfg(&format!("kind = \"ct2\"\nmodel = {:?}\n{bad}", dir.display().to_string()));
            assert!(Ct2Options::from_config("mt", &cfg).is_err(), "{bad}");
        }
    }

    #[test]
    fn registers_kind() {
        let mut r = Registry::new();
        register(&mut r);
        assert_eq!(r.kinds(tolmach_core::config::EngineRole::Mt), vec!["ct2".to_string()]);
    }

    /// Needs a real model: `TOLMACH_TEST_CT2=~/.local/share/tolmach/models/quickmt-en-ru`.
    #[test]
    #[ignore]
    fn real_model() {
        let dir = std::env::var("TOLMACH_TEST_CT2").expect("set TOLMACH_TEST_CT2");
        let cfg = engine_cfg(&format!("kind = \"ct2\"\nmodel = {dir:?}"));
        let t = Ct2Translator::from_config("mt", &cfg).unwrap();
        let mut s = t.start_session(&StreamParams::new("test", "en", "ru")).unwrap();
        let mut partials = vec![];
        let out = s.translate("Hello, how are you? I am fine.", &mut |p| partials.push(p.to_string())).unwrap();
        println!("{out}  (partials: {partials:?})");
        assert!(!out.is_empty());
        assert_eq!(partials.len(), 1);
    }
}
