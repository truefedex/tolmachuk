//! What to tell the user when the daemon cannot start: a check for model
//! files before anything loads, and [`hint_for`], which recognizes the
//! common failures in an error chain.

use std::path::{Path, PathBuf};
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::control::{Hint, HintKind};
use tolmachuk_core::models::PACKAGE_KEY;

/// Model files of an engine that are not there.
#[derive(Debug)]
pub struct ModelFilesMissing {
    pub engine: String,
    pub package: Option<String>,
    pub paths: Vec<PathBuf>,
}

impl std::fmt::Display for ModelFilesMissing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let paths: Vec<String> = self.paths.iter().map(|p| p.display().to_string()).collect();
        write!(f, "engine {:?}: model files missing: {}", self.engine, paths.join(", "))?;
        if let Some(p) = &self.package {
            write!(f, " (package {p})")?;
        }
        Ok(())
    }
}

impl std::error::Error for ModelFilesMissing {}

fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/").zip(dirs_home()) {
        Some((rest, home)) => home.join(rest),
        None => PathBuf::from(p),
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// Fails if a model file the engine names is missing: `model`, `mmproj`
/// and `model_dir` when they are absolute (or `~/`), and the files named
/// inside an existing `model_dir`. Engines' own errors for a missing file
/// differ, and a native library may abort the process instead of failing.
pub fn check_model_files(id: &str, cfg: &EngineConfig) -> Result<(), ModelFilesMissing> {
    let s = |k: &str| cfg.params.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
    let rooted = |p: &Path| p.is_absolute() || p.has_root();
    let mut missing = Vec::new();
    for key in ["model", "mmproj", "model_dir"] {
        if let Some(v) = s(key) {
            let p = expand(v);
            if rooted(&p) && !p.exists() {
                missing.push(p);
            }
        }
    }
    if let Some(dir) = s("model_dir").map(expand).filter(|d| rooted(d) && d.is_dir()) {
        for key in ["model", "tokens", "voices"] {
            if let Some(v) = s(key) {
                let p = Path::new(v);
                if !rooted(p) && p.components().count() == 1 && !dir.join(p).exists() {
                    missing.push(dir.join(p));
                }
            }
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let package = cfg.params.get(PACKAGE_KEY).and_then(|v| v.as_str()).map(String::from);
    Err(ModelFilesMissing { engine: id.into(), package, paths: missing })
}

/// A hint for a startup failure, if it is a common one.
pub fn hint_for(e: &anyhow::Error) -> Option<Hint> {
    let hint = |kind, text: &str| Some(Hint { kind, text: text.into() });
    if let Some(m) = e.chain().find_map(|c| c.downcast_ref::<ModelFilesMissing>()) {
        let text = match &m.package {
            Some(p) => format!("Model files are missing. Download them in Models, or run `tolmachukd models download {p}`."),
            None => "Model files are missing. Download them in Models, or check the paths in the config.".into(),
        };
        return Some(Hint { kind: HintKind::ModelsMissing, text });
    }
    let text = format!("{e:#}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let not_found = e
        .chain()
        .filter_map(|c| c.downcast_ref::<std::io::Error>())
        .any(|io| io.kind() == std::io::ErrorKind::NotFound)
        || has(&["not found", "no such file", "cannot find", "os error 2"]);
    if text.contains("espeak") && not_found {
        return hint(
            HintKind::EspeakMissing,
            "The voice needs espeak-ng, which is not installed. macOS: `brew install espeak-ng`; Windows: install espeak-ng and add it to PATH.",
        );
    }
    if has(&["tolmachukvad", "virtual audio driver", "audio plug-in, which is not installed", "virtual_mic is not available", "virtual_speaker is not available"]) {
        return hint(
            HintKind::AudioDriverMissing,
            "Tolmachuk's audio device is not installed: install the Tolmachuk audio driver (Windows) or plug-in (macOS), or choose other devices.",
        );
    }
    if has(&["permission", "access is denied", "access denied", "not permitted", "not authorized"])
        && has(&["input", "microphone", "capture", "record"])
    {
        return hint(
            HintKind::MicPermission,
            "Tolmachuk may not use the microphone. macOS: System Settings › Privacy & Security › Microphone; Windows: Settings › Privacy & security › Microphone.",
        );
    }
    if has(&["out of memory", "failed to allocate", "cannot allocate", "bad_alloc", "not enough memory", "insufficient memory"]) {
        return hint(
            HintKind::OutOfMemory,
            "There is not enough memory for the models. Close other programs, or translate one way only.",
        );
    }
    if has(&["no audio device matching", "no default input device", "no default output device", "device is busy", "device busy", "in use by another", "exclusive mode", "device not available", "device stopped"]) {
        return hint(
            HintKind::DeviceUnavailable,
            "An audio device in the settings is missing or used by another program. Plug it in, or choose another device.",
        );
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{anyhow, Context};

    fn engine(params: &str) -> EngineConfig {
        toml::from_str(&format!("role = 'tts'\nkind = 'sherpa_tts'\n{params}")).unwrap()
    }

    #[test]
    fn missing_model_files_are_found_before_loading() {
        let dir = std::env::temp_dir().join(format!("tolmachuk-hints-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("model.onnx"), b"x").unwrap();
        let d = dir.display().to_string().replace('\\', "/");
        assert!(check_model_files("t", &engine(&format!("model_dir = '{d}'\nmodel = 'model.onnx'"))).is_ok());
        let e = check_model_files("t", &engine(&format!("model_dir = '{d}'\nmodel = 'model.onnx'\ntokens = 'tokens.txt'\npackage = 'tts-x'")))
            .unwrap_err();
        assert_eq!((e.paths.len(), e.package.as_deref()), (1, Some("tts-x")));
        let e = check_model_files("ast", &engine(&format!("model = '{d}/none.gguf'\nmmproj = '{d}/model.onnx'"))).unwrap_err();
        assert!(e.paths[0].ends_with("none.gguf"));
        // relative names without a model_dir are the engine's business
        assert!(check_model_files("t", &engine("model = 'model.onnx'")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);

        let err = anyhow::Error::new(e).context("loading engine \"ast\"");
        let h = hint_for(&err).unwrap();
        assert_eq!(h.kind, HintKind::ModelsMissing);
    }

    #[test]
    fn common_failures_get_a_hint() {
        let kind = |e: anyhow::Error| hint_for(&e).map(|h| h.kind);
        let io = std::io::Error::new(std::io::ErrorKind::NotFound, "program not found");
        assert_eq!(
            kind(anyhow::Error::new(io).context("phonemizer: espeak-ng --voices").context("loading engine \"tts_ru\"")),
            Some(HintKind::EspeakMissing)
        );
        assert_eq!(
            kind(anyhow!("cannot open the Tolmachuk virtual microphone driver (\\\\.\\TolmachukVAD): not found. Is it installed?")),
            Some(HintKind::AudioDriverMissing)
        );
        assert_eq!(
            kind(Err::<(), _>(anyhow!("no audio device matching \"USB\" (see `tolmachukd devices`)")).context("session \"a\": opening input").unwrap_err()),
            Some(HintKind::DeviceUnavailable)
        );
        assert_eq!(kind(anyhow!("opening input: permission denied")), Some(HintKind::MicPermission));
        assert_eq!(kind(anyhow!("llama: failed to allocate buffer")), Some(HintKind::OutOfMemory));
        assert_eq!(kind(anyhow!("unknown engine kind \"bogus\"")), None);
    }
}
