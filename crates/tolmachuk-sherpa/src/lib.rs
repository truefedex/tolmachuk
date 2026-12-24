//! # tolmachuk-sherpa
//!
//! Real speech engines for Tolmachuk on top of
//! [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) (Apache-2.0), which runs
//! ONNX models through ONNX Runtime (MIT) on CPU. A GPU needs sherpa-onnx
//! libraries built with a GPU execution provider (DirectML on Windows, CoreML
//! on macOS); its releases ship none for those.
//!
//! | kind | role | what it runs |
//! |------|------|--------------|
//! | `sherpa_online`  | asr | streaming transducer/CTC models: **Nemotron 3.5 ASR Streaming** (multilingual), Zipformer, NeMo streaming FastConformer, T-one |
//! | `sherpa_offline` | asr | non-streaming models, re-decoded per utterance: **Parakeet TDT 0.6B v3**, Whisper, SenseVoice, Canary, NeMo CTC |
//! | `sherpa_tts`     | tts | **Piper** voices (VITS), **Kokoro**, Matcha, Kitten |
//!
//! Each engine loads its model once; every session gets its own stream.
//! Config keys are documented on [`online::OnlineAsr`], [`offline::OfflineAsr`]
//! and [`tts::SherpaTts`]; ready-to-use sections are in
//! `config/models.example.toml` and the model list in `docs/models.md`.
//!
//! ## Text → phonemes
//!
//! sherpa-onnx 2.x no longer bundles espeak-ng (GPL). Kokoro voices work from
//! the lexicon files shipped with the model. Piper voices need IPA phonemes; set
//! `phonemizer = "espeak-ng"` and Tolmachuk runs the `espeak-ng` program as a
//! separate process (see [`espeak`]). Running it as a separate program keeps
//! GPL code out of the Tolmachuk binary.

mod english;
pub mod espeak;
pub mod offline;
pub mod online;
pub mod tts;

use std::path::Path;
use std::sync::Arc;
use tolmachuk_core::registry::{Params, Registry};

pub fn register(r: &mut Registry) {
    r.register_asr("sherpa_online", |id, cfg| Ok(Arc::new(online::OnlineAsr::from_config(id, cfg)?)));
    r.register_asr("sherpa_offline", |id, cfg| Ok(Arc::new(offline::OfflineAsr::from_config(id, cfg)?)));
    r.register_tts("sherpa_tts", |id, cfg| Ok(Arc::new(tts::SherpaTts::from_config(id, cfg)?)));
}

/// Settings shared by every sherpa engine section.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Common {
    pub threads: i32,
    /// ONNX Runtime execution provider: "cpu", or "directml" / "coreml" with
    /// libraries built for it.
    pub provider: String,
    pub debug: bool,
}

impl Common {
    pub fn from_params(p: &Params) -> tolmachuk_core::Result<Self> {
        let default_threads = std::thread::available_parallelism().map(|n| n.get().min(4)).unwrap_or(2) as i64;
        Ok(Self {
            threads: p.int("threads", default_threads)?.clamp(1, 64) as i32,
            provider: p.str("provider")?.unwrap_or("cpu").to_string(),
            debug: p.bool("debug", false)?,
        })
    }
}

/// Resolve a model file: absolute or `~/` paths as given, other relative paths
/// against `model_dir` when it is set. Fails early with a readable message,
/// because sherpa-onnx only reports "failed to create" for a missing file.
pub(crate) fn model_file(p: &Params, key: &str, required: bool) -> tolmachuk_core::Result<Option<String>> {
    let Some(path) = p.path(key)? else {
        if required {
            anyhow::bail!("missing `{key}`");
        }
        return Ok(None);
    };
    let path = match p.path("model_dir")? {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path,
    };
    check_exists(&path, key)?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// Like [`model_file`] for keys that hold several comma-separated files
/// (Kokoro's `lexicon`).
pub(crate) fn model_files(p: &Params, key: &str) -> tolmachuk_core::Result<Option<String>> {
    let Some(raw) = p.str(key)? else { return Ok(None) };
    let dir = p.path("model_dir")?;
    let mut out = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let path = tolmachuk_core::registry::expand_tilde(part);
        let path = match &dir {
            Some(d) if path.is_relative() => d.join(path),
            _ => path,
        };
        check_exists(&path, key)?;
        out.push(path.to_string_lossy().into_owned());
    }
    Ok(if out.is_empty() { None } else { Some(out.join(",")) })
}

fn check_exists(path: &Path, key: &str) -> tolmachuk_core::Result<()> {
    if !path.exists() {
        anyhow::bail!(
            "`{key}`: {} does not exist (download models with scripts/download-models.sh)",
            path.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::config::EngineConfig;

    fn cfg(s: &str) -> EngineConfig {
        toml::from_str(s).unwrap()
    }

    #[test]
    fn model_paths_resolve_against_model_dir_and_must_exist() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-sherpa-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tokens.txt"), "a 0\n").unwrap();
        std::fs::write(dir.join("l1.txt"), "").unwrap();
        std::fs::write(dir.join("l2.txt"), "").unwrap();

        let c = cfg(&format!(
            "role='asr'\nkind='x'\nmodel_dir='{}'\ntokens='tokens.txt'\nmissing='nope.onnx'\nlexicon='l1.txt, l2.txt'",
            dir.display()
        ));
        let p = Params::new("e", &c);
        let tokens = model_file(&p, "tokens", true).unwrap().unwrap();
        assert!(tokens.ends_with("tokens.txt") && Path::new(&tokens).is_absolute());
        let err = model_file(&p, "missing", true).unwrap_err().to_string();
        assert!(err.contains("does not exist"), "{err}");
        assert!(model_file(&p, "absent", false).unwrap().is_none());
        assert!(model_file(&p, "absent", true).is_err());
        let lex = model_files(&p, "lexicon").unwrap().unwrap();
        assert_eq!(lex.split(',').count(), 2);

        let common = Common::from_params(&p).unwrap();
        assert_eq!(common.provider, "cpu");
        assert!(common.threads >= 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn registers_kinds() {
        let mut r = Registry::new();
        register(&mut r);
        use tolmachuk_core::config::EngineRole;
        assert_eq!(r.kinds(EngineRole::Asr), vec!["sherpa_offline", "sherpa_online"]);
        assert_eq!(r.kinds(EngineRole::Tts), vec!["sherpa_tts"]);
    }
}
