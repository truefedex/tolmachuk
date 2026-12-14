//! Configuration shared by the daemon (`tolmachd`) and the settings GUI.
//!
//! ```toml
//! [engines.mt_main]          # engines are loaded once and shared
//! role = "mt"
//! kind = "llama"             # resolved through the Registry
//! model = "/models/x.gguf"   # every other key is passed to the factory
//!
//! [[sessions]]               # each session = one direction of one conversation
//! name = "me-to-them"
//! source_lang = "uk"
//! target_lang = "en"
//! input  = { kind = "default" }
//! output = { kind = "virtual_mic", name = "tolmach_mic" }
//! asr = "asr_main"
//! mt  = "mt_main"
//! tts = "tts_main"
//! ```

use crate::lang::Lang;
use crate::vad::VadConfig;
use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub general: GeneralConfig,
    pub engines: BTreeMap<String, EngineConfig>,
    pub sessions: Vec<SessionConfig>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    /// `tracing` filter, e.g. "info" or "tolmach=debug".
    pub log_level: String,
    /// Control socket path; `None` = platform default (see [`crate::control`]).
    pub control_socket: Option<PathBuf>,
    /// Rate used for virtual devices and the default device.
    pub device_sample_rate: u32,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self { log_level: "info".into(), control_socket: None, device_sample_rate: 48_000 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineRole {
    Asr,
    Mt,
    Tts,
    S2s,
}

impl EngineRole {
    pub const ALL: [EngineRole; 4] = [EngineRole::Asr, EngineRole::Mt, EngineRole::Tts, EngineRole::S2s];
    pub fn as_str(self) -> &'static str {
        match self {
            EngineRole::Asr => "asr",
            EngineRole::Mt => "mt",
            EngineRole::Tts => "tts",
            EngineRole::S2s => "s2s",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineConfig {
    pub role: EngineRole,
    /// Implementation, e.g. "stub", "llama", "cloud". See `tolmachd engines`.
    pub kind: String,
    /// All remaining keys, passed verbatim to the engine factory.
    #[serde(flatten)]
    pub params: toml::Table,
}

/// Where audio comes from / goes to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Endpoint {
    /// System default input or output device.
    Default,
    /// A physical device by (sub)name, as listed by `tolmachd devices`.
    Device { name: String },
    /// A virtual microphone other apps (Zoom, Discord, browser) can select.
    /// Output-only from Tolmach's point of view.
    VirtualMic {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// A virtual speaker: point a call app's output here and Tolmach hears the
    /// other side. Input-only from Tolmach's point of view.
    VirtualSpeaker {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    },
    /// Capture what one application plays (e.g. Chrome during a call), without
    /// any virtual device: WASAPI process loopback on Windows. `process` is an
    /// exe name (`chrome.exe`) or a PID. Input-only.
    ProcessLoopback {
        process: String,
        /// Also capture child processes (browsers play audio from a child).
        #[serde(default = "default_true")]
        include_tree: bool,
    },
    /// Read/write a WAV file. `realtime = true` paces reading like a live mic.
    WavFile {
        path: PathBuf,
        #[serde(default)]
        realtime: bool,
    },
    /// Speech-like test signal (bursts of harmonics separated by pauses).
    Synthetic {
        #[serde(default = "default_synthetic_utterances")]
        utterances: u32,
        #[serde(default)]
        realtime: bool,
    },
    /// Discard output / never produce input.
    Null,
}

fn default_true() -> bool {
    true
}

fn default_synthetic_utterances() -> u32 {
    3
}

impl Endpoint {
    pub fn kind_str(&self) -> &'static str {
        match self {
            Endpoint::Default => "default",
            Endpoint::Device { .. } => "device",
            Endpoint::VirtualMic { .. } => "virtual_mic",
            Endpoint::VirtualSpeaker { .. } => "virtual_speaker",
            Endpoint::ProcessLoopback { .. } => "process_loopback",
            Endpoint::WavFile { .. } => "wav_file",
            Endpoint::Synthetic { .. } => "synthetic",
            Endpoint::Null => "null",
        }
    }
    pub fn usable_as_input(&self) -> bool {
        !matches!(self, Endpoint::VirtualMic { .. })
    }
    pub fn usable_as_output(&self) -> bool {
        !matches!(
            self,
            Endpoint::VirtualSpeaker { .. } | Endpoint::ProcessLoopback { .. } | Endpoint::Synthetic { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionConfig {
    pub name: String,
    pub enabled: bool,
    /// Spoken language of the input ("auto" if the ASR can detect it).
    pub source_lang: Lang,
    pub target_lang: Lang,
    pub input: Endpoint,
    pub output: Endpoint,
    /// Cascade engines (ids from `[engines]`)...
    pub asr: Option<String>,
    pub mt: Option<String>,
    pub tts: Option<String>,
    /// ...or one direct speech-to-speech engine instead of the three above.
    pub s2s: Option<String>,
    pub voice: Option<String>,
    pub speed: f32,
    pub vad: VadConfig,
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            name: "session".into(),
            enabled: true,
            source_lang: Lang::new("uk"),
            target_lang: Lang::new("en"),
            input: Endpoint::Default,
            output: Endpoint::Default,
            asr: None,
            mt: None,
            tts: None,
            s2s: None,
            voice: None,
            speed: 1.0,
            vad: VadConfig::default(),
        }
    }
}

impl Config {
    /// Default location: `$XDG_CONFIG_HOME/tolmach/config.toml` on Linux,
    /// `%APPDATA%\tolmach\config.toml` on Windows, `~/Library/Application Support/tolmach/...` on macOS.
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("tolmach").join("config.toml")
    }

    pub fn from_toml_str(s: &str) -> crate::Result<Self> {
        let cfg: Config = toml::from_str(s).context("parsing config")?;
        Ok(cfg)
    }

    pub fn to_toml_string(&self) -> crate::Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    pub fn load(path: &Path) -> crate::Result<Self> {
        let s = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Self::from_toml_str(&s).with_context(|| format!("in {}", path.display()))
    }

    pub fn save(&self, path: &Path) -> crate::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, self.to_toml_string()?)?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    /// A working configuration that uses only stub engines and test endpoints.
    pub fn example() -> Self {
        Self::from_toml_str(EXAMPLE_TOML).expect("built-in example config is valid")
    }

    /// Structural validation (engine references, roles, endpoint directions).
    /// Whether a `kind` exists is checked later by the [`crate::registry::Registry`].
    pub fn validate(&self) -> crate::Result<()> {
        let mut names = std::collections::HashSet::new();
        for s in &self.sessions {
            if !names.insert(&s.name) {
                bail!("duplicate session name {:?}", s.name);
            }
            if !s.input.usable_as_input() {
                bail!("session {:?}: {} cannot be used as an input", s.name, s.input.kind_str());
            }
            if !s.output.usable_as_output() {
                bail!("session {:?}: {} cannot be used as an output", s.name, s.output.kind_str());
            }
            let check = |id: &Option<String>, role: EngineRole| -> crate::Result<()> {
                if let Some(id) = id {
                    match self.engines.get(id) {
                        None => bail!("session {:?}: unknown engine {:?}", s.name, id),
                        Some(e) if e.role != role => bail!(
                            "session {:?}: engine {:?} has role {}, expected {}",
                            s.name,
                            id,
                            e.role.as_str(),
                            role.as_str()
                        ),
                        _ => {}
                    }
                }
                Ok(())
            };
            check(&s.asr, EngineRole::Asr)?;
            check(&s.mt, EngineRole::Mt)?;
            check(&s.tts, EngineRole::Tts)?;
            check(&s.s2s, EngineRole::S2s)?;
            let cascade = s.asr.is_some() && s.mt.is_some() && s.tts.is_some();
            match (s.s2s.is_some(), cascade) {
                (true, false) | (false, true) => {}
                (true, true) => bail!("session {:?}: set either s2s or asr+mt+tts, not both", s.name),
                (false, false) => bail!("session {:?}: needs s2s or all of asr, mt and tts", s.name),
            }
        }
        Ok(())
    }
}

/// Also shipped as `config/tolmach.example.toml`.
pub const EXAMPLE_TOML: &str = include_str!("../../../config/tolmach.example.toml");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_parses_and_validates() {
        let cfg = Config::example();
        cfg.validate().unwrap();
        assert!(cfg.sessions.len() >= 2);
        assert!(cfg.engines.values().any(|e| e.role == EngineRole::Mt));
    }

    #[test]
    fn roundtrip_keeps_engine_params() {
        let cfg = Config::example();
        let s = cfg.to_toml_string().unwrap();
        let back = Config::from_toml_str(&s).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn rejects_wrong_role_and_direction() {
        let mut cfg = Config::example();
        cfg.sessions[0].mt = cfg.sessions[0].asr.clone();
        assert!(cfg.validate().is_err());

        let mut cfg = Config::example();
        cfg.sessions[0].input = Endpoint::VirtualMic { name: "x".into(), description: None };
        assert!(cfg.validate().is_err());
    }
}
