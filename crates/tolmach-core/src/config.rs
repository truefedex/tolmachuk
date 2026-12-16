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
            Endpoint::WavFile { .. } => "wav_file",
            Endpoint::Synthetic { .. } => "synthetic",
            Endpoint::Null => "null",
        }
    }
    pub fn usable_as_input(&self) -> bool {
        !matches!(self, Endpoint::VirtualMic { .. })
    }
    pub fn usable_as_output(&self) -> bool {
        !matches!(self, Endpoint::VirtualSpeaker { .. } | Endpoint::Synthetic { .. })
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
    /// Speaking rate of the translated speech, 0.5..=4.0 (pitch unchanged).
    pub speed: f32,
    pub vad: VadConfig,
    pub catch_up: CatchUpConfig,
    pub early_speech: EarlySpeechConfig,
}

/// Speaking a translation while it is still being generated: the MT engine
/// writes it word by word, and pieces of it go to TTS as soon as they are
/// complete enough to sound natural, so the first words are heard about as
/// soon as they are translated. Speech recognition rarely gives punctuation,
/// so most translations are one long sentence: waiting for the sentence to
/// end would mean waiting for the whole translation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EarlySpeechConfig {
    /// A comma or colon ends a piece once it has this many words (0 = pieces
    /// end only at sentence ends or by length).
    pub min_words: u32,
    /// With no punctuation, the first piece of a translation ends after this
    /// many words (0 = never)...
    pub first_max_words: u32,
    /// ...and the later ones after this many. Smaller pieces start speech
    /// sooner but each is said with a falling, phrase-final intonation.
    pub max_words: u32,
}

impl Default for EarlySpeechConfig {
    fn default() -> Self {
        Self { min_words: 3, first_max_words: 6, max_words: 12 }
    }
}

/// What a session does when the translated speech falls behind: a
/// translation can take longer to say than the original (Russian runs about
/// 1.4x English), so during a monologue it lags more and more. The session
/// then speaks faster; skipping phrases is a last resort and off by default.
/// Applies only to outputs that play in real time (devices, virtual mic).
///
/// "Behind" is how long after the speaker stopped a translation would be
/// heard, for the worst of what is queued: time already spent (waiting for
/// the pause, recognition, translation) plus translated audio queued before it
/// plus the estimated length of translated text before it. Even with no
/// backlog it includes the processing delay (1-3 s), so thresholds sit above
/// that. Speech is sped up without changing its pitch, gradually (at most
/// 0.5x between sentences); listeners follow lectures at 2-4x.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatchUpConfig {
    /// Speak faster when this far behind (ms).
    pub speedup_after_ms: u32,
    /// `max_speedup` is reached this far behind (ms); the rate rises linearly
    /// from `speedup_after_ms`.
    pub full_speed_after_ms: u32,
    /// Fastest rate, on top of the session's `speed` (1.0 = never speed
    /// up, at most 4.0; the two together are capped at 4.0).
    pub max_speedup: f32,
    /// This far behind (ms), phrases are only shown as subtitles, not
    /// spoken. 0 = never skip.
    pub skip_after_ms: u32,
}

impl Default for CatchUpConfig {
    fn default() -> Self {
        Self { speedup_after_ms: 3000, full_speed_after_ms: 10_000, max_speedup: 4.0, skip_after_ms: 0 }
    }
}

impl CatchUpConfig {
    /// Speed multiplier for speech that starts `behind_ms` late.
    pub fn speed_factor(&self, behind_ms: u64) -> f32 {
        let start = self.speedup_after_ms as f32;
        let full = (self.full_speed_after_ms as f32).max(start + 1.0);
        let t = ((behind_ms as f32 - start) / (full - start)).clamp(0.0, 1.0);
        1.0 + (self.max_speedup.clamp(1.0, 4.0) - 1.0) * t
    }

    pub fn should_skip(&self, behind_ms: u64) -> bool {
        self.skip_after_ms > 0 && behind_ms > self.skip_after_ms as u64
    }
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
            catch_up: CatchUpConfig::default(),
            early_speech: EarlySpeechConfig::default(),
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
            if !(0.5..=4.0).contains(&s.speed) {
                bail!("session {:?}: speed must be between 0.5 and 4.0", s.name);
            }
            let c = &s.catch_up;
            if !(1.0..=4.0).contains(&c.max_speedup) {
                bail!("session {:?}: catch_up.max_speedup must be between 1.0 and 4.0", s.name);
            }
            if c.full_speed_after_ms <= c.speedup_after_ms {
                bail!("session {:?}: catch_up.full_speed_after_ms must be above speedup_after_ms", s.name);
            }
            if c.skip_after_ms != 0 && c.skip_after_ms <= c.speedup_after_ms {
                bail!("session {:?}: catch_up.skip_after_ms must be 0 or above speedup_after_ms", s.name);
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

    #[test]
    fn catch_up_is_validated() {
        let mut cfg = Config::example();
        cfg.sessions[0].catch_up.max_speedup = 4.5;
        assert!(cfg.validate().is_err());
        cfg.sessions[0].catch_up = CatchUpConfig { full_speed_after_ms: 500, ..Default::default() };
        assert!(cfg.validate().is_err());
        cfg.sessions[0].catch_up = CatchUpConfig { skip_after_ms: 900, ..Default::default() };
        assert!(cfg.validate().is_err());
        cfg.sessions[0].catch_up.skip_after_ms = 20_000;
        cfg.validate().unwrap();
    }

    #[test]
    fn catch_up_ramps_speed_then_skips() {
        let c = CatchUpConfig::default(); // 3000 .. 10000 ms -> 1x .. 4x, never skip
        assert_eq!(c.speed_factor(0), 1.0);
        assert_eq!(c.speed_factor(3000), 1.0);
        assert!((c.speed_factor(6500) - 2.5).abs() < 1e-3);
        assert!((c.speed_factor(60_000) - 4.0).abs() < 1e-6);
        assert!(!c.should_skip(u64::MAX));
        let skip = CatchUpConfig { skip_after_ms: 10_000, ..c };
        assert!(!skip.should_skip(10_000) && skip.should_skip(10_001));
    }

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
