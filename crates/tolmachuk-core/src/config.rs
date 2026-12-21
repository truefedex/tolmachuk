//! Configuration shared by the daemon (`tolmachukd`) and the settings GUI.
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
//! output = { kind = "virtual_mic", name = "tolmachuk_mic" }
//! asr = "asr_main"
//! mt  = "mt_main"
//! tts = "tts_main"
//! ```

use crate::lang::Lang;
pub use crate::models::Direction;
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
    /// `tracing` filter, e.g. "info" or "tolmachuk=debug".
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
    /// Speech straight to translated text (ASR and MT in one model).
    Ast,
    Tts,
    S2s,
}

impl EngineRole {
    pub const ALL: [EngineRole; 5] =
        [EngineRole::Asr, EngineRole::Mt, EngineRole::Ast, EngineRole::Tts, EngineRole::S2s];
    pub fn as_str(self) -> &'static str {
        match self {
            EngineRole::Asr => "asr",
            EngineRole::Mt => "mt",
            EngineRole::Ast => "ast",
            EngineRole::Tts => "tts",
            EngineRole::S2s => "s2s",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EngineConfig {
    pub role: EngineRole,
    /// Implementation, e.g. "stub", "llama", "cloud". See `tolmachukd engines`.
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
    /// A physical device by (sub)name, as listed by `tolmachukd devices`.
    Device { name: String },
    /// A virtual microphone other apps (Zoom, Discord, browser) can select.
    /// Output-only from Tolmachuk's point of view.
    ///
    /// Linux: Tolmachuk creates it (PipeWire node `name`, shown as
    /// `description`). Windows: our driver. macOS: Tolmachuk plays into the
    /// output side of a loopback device, `device` (see
    /// [`Endpoint::macos_device`]).
    VirtualMic {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    /// A virtual speaker: point a call app's output here and Tolmachuk hears the
    /// other side. Input-only from Tolmachuk's point of view. macOS: Tolmachuk
    /// records the input side of the loopback device `device`.
    VirtualSpeaker {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        device: Option<String>,
    },
    /// Read/write a WAV file. `realtime = true` paces reading like a live mic;
    /// on an output it times playback as a speaker's (catch-up) and writes the
    /// file on the clock, with silence between phrases.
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

/// macOS device of the Tolmachuk audio plug-in (`drivers/macos/tolmachuk-audio`) used by
/// `virtual_mic` when it names no `device`.
pub const MACOS_VIRTUAL_MIC_DEVICE: &str = "Tolmachuk Mic";
/// Same for `virtual_speaker`.
pub const MACOS_VIRTUAL_SPEAKER_DEVICE: &str = "Tolmachuk Speaker";

impl Endpoint {
    /// The Core Audio loopback device a virtual endpoint uses on macOS: its
    /// `device` (a name, or part of one, as in `tolmachukd devices`), else the
    /// Tolmachuk plug-in's. Any other loopback device works too, e.g.
    /// BlackHole, with a different device for each direction.
    /// Ignored on Linux and Windows.
    pub fn macos_device(&self) -> Option<&str> {
        match self {
            Endpoint::VirtualMic { device, .. } => Some(device.as_deref().unwrap_or(MACOS_VIRTUAL_MIC_DEVICE)),
            Endpoint::VirtualSpeaker { device, .. } => Some(device.as_deref().unwrap_or(MACOS_VIRTUAL_SPEAKER_DEVICE)),
            _ => None,
        }
    }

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
    /// A real device (`default` or `device`): sound in a room, where a
    /// microphone can hear speakers.
    pub fn is_physical(&self) -> bool {
        matches!(self, Endpoint::Default | Endpoint::Device { .. })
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
    /// Which way of a call it translates (written by `tolmachukd setup`), so
    /// clients label it without guessing from the endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    /// Spoken language of the input ("auto" if the ASR can detect it).
    pub source_lang: Lang,
    pub target_lang: Lang,
    pub input: Endpoint,
    pub output: Endpoint,
    /// Engines (ids from `[engines]`), one of three chains: `asr` + `mt` +
    /// `tts` (the cascade), `ast` + `tts`, or `s2s` alone.
    pub asr: Option<String>,
    pub mt: Option<String>,
    /// Speech straight to translated text, in place of `asr` and `mt`.
    pub ast: Option<String>,
    pub tts: Option<String>,
    /// One direct speech-to-speech engine in place of all the others.
    pub s2s: Option<String>,
    pub voice: Option<String>,
    /// Speaking rate of the translated speech, 0.5..=4.0 (pitch unchanged).
    pub speed: f32,
    pub vad: VadConfig,
    pub catch_up: CatchUpConfig,
    pub early_speech: EarlySpeechConfig,
    pub echo: EchoConfig,
}

/// Echo cancellation: what Tolmachuk plays to speakers is removed from a
/// microphone that hears it, so a session does not translate Tolmachuk's own
/// voice (`crate::echo`). Applies to a session that listens to a microphone
/// (`default` or `device`) while some session speaks into a `default` or
/// `device` output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EchoConfig {
    pub cancel: bool,
    /// While Tolmachuk plays, a phrase starts only if the microphone (after
    /// cancellation) is this many dB louder than the VAD otherwise needs:
    /// what is left of the echo must not start one. 0..=30.
    pub guard_db: f32,
}

impl Default for EchoConfig {
    fn default() -> Self {
        Self { cancel: true, guard_db: 6.0 }
    }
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

/// How a session keeps up when the translated speech takes longer to say
/// than the original (Russian runs about 1.4x English): it speaks faster,
/// without changing pitch. Skipping phrases is a last resort and off by
/// default. Applies only to outputs that play in real time (devices, virtual
/// mic).
///
/// The speed is planned over everything queued, including the expected rest
/// of translations still being generated: the translation of an utterance
/// should be heard by as long after the speaker stopped as the speaker took
/// to say it, plus `allowed_delay_ms`. That is, it may follow the original
/// at the original's pace, one utterance behind. A monologue is then spoken
/// at one steady speed (the translation's length over the original's), and
/// a short reply after a pause at 1x. The speed changes gradually (at most
/// 0.25x between sentences); listeners follow lectures at 2-4x.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CatchUpConfig {
    /// How much later than that a translation may end (ms), at least. The
    /// session raises it to how long recognition, translation and synthesis
    /// recently took (the next translation can't start sooner, so ending
    /// earlier would only leave a gap).
    #[serde(alias = "speedup_after_ms")]
    pub allowed_delay_ms: u32,
    /// Fastest rate, on top of the session's `speed` (1.0 = never speed
    /// up, at most 4.0; the two together are capped at 4.0).
    pub max_speedup: f32,
    /// When a phrase would start this late after its speaker stopped (ms),
    /// it is only shown as a subtitle, not spoken. 0 = never skip.
    pub skip_after_ms: u32,
}

impl Default for CatchUpConfig {
    fn default() -> Self {
        Self { allowed_delay_ms: 3000, max_speedup: 4.0, skip_after_ms: 0 }
    }
}

impl CatchUpConfig {
    pub fn should_skip(&self, late_ms: u64) -> bool {
        self.skip_after_ms > 0 && late_ms > self.skip_after_ms as u64
    }
}

/// Which engines a session runs (see [`SessionConfig::chain`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chain {
    /// `asr` + `mt` + `tts`.
    Cascade,
    /// `ast` + `tts`.
    Ast,
    /// `s2s` alone.
    Direct,
}

impl SessionConfig {
    /// The chain this session's engines form, or `None` if they form none
    /// (one missing, or engines of two chains).
    pub fn chain(&self) -> Option<Chain> {
        let set = |o: &Option<String>| o.is_some();
        match (set(&self.asr), set(&self.mt), set(&self.ast), set(&self.tts), set(&self.s2s)) {
            (true, true, false, true, false) => Some(Chain::Cascade),
            (false, false, true, true, false) => Some(Chain::Ast),
            (false, false, false, false, true) => Some(Chain::Direct),
            _ => None,
        }
    }

    /// Its `direction`, else a guess from what it listens to: a microphone
    /// (default or named) is me speaking, the virtual speaker is them.
    pub fn direction_or_guess(&self) -> Option<Direction> {
        self.direction.or(match self.input {
            Endpoint::Default | Endpoint::Device { .. } => Some(Direction::Outgoing),
            Endpoint::VirtualSpeaker { .. } => Some(Direction::Incoming),
            _ => None,
        })
    }

    /// Whether echo cancellation can apply to its input: a microphone.
    pub fn listens_to_microphone(&self) -> bool {
        self.input.is_physical()
    }

    /// Every engine id the session refers to.
    pub fn engine_ids(&self) -> impl Iterator<Item = &String> {
        [&self.asr, &self.mt, &self.ast, &self.tts, &self.s2s].into_iter().flatten()
    }
}

impl Default for SessionConfig {
    fn default() -> Self {
        Self {
            name: "session".into(),
            enabled: true,
            direction: None,
            source_lang: Lang::new("uk"),
            target_lang: Lang::new("en"),
            input: Endpoint::Default,
            output: Endpoint::Default,
            asr: None,
            mt: None,
            ast: None,
            tts: None,
            s2s: None,
            voice: None,
            speed: 1.0,
            vad: VadConfig::default(),
            catch_up: CatchUpConfig::default(),
            early_speech: EarlySpeechConfig::default(),
            echo: EchoConfig::default(),
        }
    }
}

impl Config {
    /// Default location: `$XDG_CONFIG_HOME/tolmachuk/config.toml` on Linux,
    /// `%APPDATA%\tolmachuk\config.toml` on Windows, `~/Library/Application Support/tolmachuk/...` on macOS.
    pub fn default_path() -> PathBuf {
        dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join("tolmachuk").join("config.toml")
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

    /// Whether echo cancellation applies to session `s`: it wants it,
    /// listens to a microphone, and some enabled session plays to speakers.
    pub fn cancels_echo(&self, s: &SessionConfig) -> bool {
        s.enabled
            && s.echo.cancel
            && s.listens_to_microphone()
            && self.sessions.iter().any(|o| o.enabled && o.output.is_physical())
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
            if c.skip_after_ms != 0 && c.skip_after_ms <= c.allowed_delay_ms {
                bail!("session {:?}: catch_up.skip_after_ms must be 0 or above allowed_delay_ms", s.name);
            }
            if !(0.0..=30.0).contains(&s.echo.guard_db) {
                bail!("session {:?}: echo.guard_db must be between 0 and 30", s.name);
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
            check(&s.ast, EngineRole::Ast)?;
            check(&s.tts, EngineRole::Tts)?;
            check(&s.s2s, EngineRole::S2s)?;
            if s.chain().is_none() {
                bail!(
                    "session {:?}: set the engines of one chain: asr + mt + tts, ast + tts, or s2s alone",
                    s.name
                );
            }
        }
        // On macOS a loopback device carries what is played into it to its
        // recording side: one device as the virtual mic of one session and
        // the virtual speaker of another would feed the translation back in.
        let mics: Vec<(&str, &str)> = self
            .sessions
            .iter()
            .filter_map(|s| match &s.output {
                e @ Endpoint::VirtualMic { .. } => Some((s.name.as_str(), e.macos_device()?)),
                _ => None,
            })
            .collect();
        for s in &self.sessions {
            if let e @ Endpoint::VirtualSpeaker { .. } = &s.input {
                let spk = e.macos_device().unwrap_or_default();
                if let Some((other, _)) = mics.iter().find(|(_, m)| m.trim().eq_ignore_ascii_case(spk.trim())) {
                    bail!(
                        "session {:?}: the virtual speaker uses device {spk:?}, the virtual mic of session {other:?} too \
                         (macOS); use a different loopback device for each direction",
                        s.name
                    );
                }
            }
        }
        Ok(())
    }
}

/// Also shipped as `config/tolmachuk.example.toml`.
pub const EXAMPLE_TOML: &str = include_str!("../../../config/tolmachuk.example.toml");

#[cfg(test)]
mod tests {

    #[test]
    fn catch_up_is_validated() {
        let mut cfg = Config::example();
        cfg.sessions[0].catch_up.max_speedup = 4.5;
        assert!(cfg.validate().is_err());
        cfg.sessions[0].catch_up = CatchUpConfig { skip_after_ms: 900, ..Default::default() };
        assert!(cfg.validate().is_err());
        cfg.sessions[0].catch_up.skip_after_ms = 20_000;
        cfg.validate().unwrap();
    }

    /// Echo cancellation is on unless a config says otherwise.
    #[test]
    fn echo_defaults_and_validation() {
        let cfg = Config::example();
        assert!(cfg.sessions.iter().all(|s| s.echo == EchoConfig { cancel: true, guard_db: 6.0 }));
        let s: SessionConfig = toml::from_str("name = 'x'\n[echo]\ncancel = false").unwrap();
        assert_eq!(s.echo, EchoConfig { cancel: false, guard_db: 6.0 });
        let mut cfg = Config::example();
        cfg.sessions[0].echo.guard_db = 31.0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn echo_is_cancelled_where_a_mic_hears_speakers() {
        let toml = "[engines.s2s]\nrole='s2s'\nkind='stub'\n\
                    [[sessions]]\nname='out'\ns2s='s2s'\ninput={kind='default'}\noutput={kind='virtual_mic',name='m'}\n\
                    [[sessions]]\nname='in'\ns2s='s2s'\ninput={kind='virtual_speaker',name='c'}\noutput={kind='default'}\n";
        let mut cfg = Config::from_toml_str(toml).unwrap();
        cfg.validate().unwrap();
        assert!(cfg.cancels_echo(&cfg.sessions[0]));
        assert!(!cfg.cancels_echo(&cfg.sessions[1]), "the call is no microphone");
        // nothing plays to speakers: nothing to cancel
        cfg.sessions[1].enabled = false;
        assert!(!cfg.cancels_echo(&cfg.sessions[0]));
        cfg.sessions[1].enabled = true;
        cfg.sessions[0].echo.cancel = false;
        assert!(!cfg.cancels_echo(&cfg.sessions[0]));
        // in person: one session hears its own speakers
        cfg.sessions[0].echo.cancel = true;
        cfg.sessions[0].output = Endpoint::Device { name: "Speakers".into() };
        cfg.sessions[1].enabled = false;
        assert!(cfg.cancels_echo(&cfg.sessions[0]));
    }

    /// Configs written before the speed was planned still load: the old
    /// start of the speed-up becomes the allowed delay.
    #[test]
    fn old_catch_up_fields_load() {
        let c: CatchUpConfig =
            toml::from_str("speedup_after_ms = 2500\nfull_speed_after_ms = 10000\nmax_speedup = 3.0").unwrap();
        assert_eq!(c, CatchUpConfig { allowed_delay_ms: 2500, max_speedup: 3.0, skip_after_ms: 0 });
    }

    #[test]
    fn catch_up_skips_only_when_configured() {
        let c = CatchUpConfig::default();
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
        cfg.sessions[0].input = Endpoint::VirtualMic { name: "x".into(), description: None, device: None };
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn engines_must_form_one_chain() {
        let toml = "[engines.asr]\nrole='asr'\nkind='stub'\n[engines.mt]\nrole='mt'\nkind='stub'\n\
                    [engines.ast]\nrole='ast'\nkind='stub'\n[engines.tts]\nrole='tts'\nkind='stub'\n\
                    [engines.s2s]\nrole='s2s'\nkind='stub'\n[[sessions]]\nname='s'\n";
        let with = |engines: &[&str]| {
            let mut cfg = Config::from_toml_str(toml).unwrap();
            let s = &mut cfg.sessions[0];
            for e in engines {
                let id = Some(e.to_string());
                match *e {
                    "asr" => s.asr = id,
                    "mt" => s.mt = id,
                    "ast" => s.ast = id,
                    "tts" => s.tts = id,
                    _ => s.s2s = id,
                }
            }
            (cfg.sessions[0].chain(), cfg.validate().is_ok())
        };
        assert_eq!(with(&["asr", "mt", "tts"]), (Some(Chain::Cascade), true));
        assert_eq!(with(&["ast", "tts"]), (Some(Chain::Ast), true));
        assert_eq!(with(&["s2s"]), (Some(Chain::Direct), true));
        for broken in [&["ast"][..], &["ast", "mt", "tts"], &["asr", "ast", "tts"], &["s2s", "tts"], &["asr", "mt"], &[]] {
            assert_eq!(with(broken), (None, false), "{broken:?}");
        }
        // an ast slot must name an ast engine
        let mut cfg = Config::from_toml_str(toml).unwrap();
        cfg.sessions[0].ast = Some("mt".into());
        cfg.sessions[0].tts = Some("tts".into());
        let err = cfg.validate().unwrap_err().to_string();
        assert!(err.contains("has role mt, expected ast"), "{err}");
    }

    #[test]
    fn rejects_one_loopback_device_for_both_directions() {
        let mic = |d: &str| Endpoint::VirtualMic { name: "m".into(), description: None, device: Some(d.into()) };
        let spk = |d: Option<&str>| Endpoint::VirtualSpeaker { name: "s".into(), description: None, device: d.map(Into::into) };
        let mut cfg = Config::example();
        assert_eq!(cfg.sessions.len(), 2);
        cfg.sessions[0].output = mic("BlackHole 2ch");
        cfg.sessions[1].input = spk(Some("blackhole 2ch"));
        assert!(cfg.validate().is_err());
        cfg.sessions[1].input = spk(Some("BlackHole 16ch"));
        cfg.validate().unwrap();
        // Defaults: the plug-in's two devices.
        cfg.sessions[0].output = Endpoint::VirtualMic { name: "m".into(), description: None, device: None };
        cfg.sessions[1].input = spk(None);
        cfg.validate().unwrap();
        assert_eq!(cfg.sessions[0].output.macos_device(), Some(MACOS_VIRTUAL_MIC_DEVICE));
    }

    #[test]
    fn virtual_device_is_optional_in_toml() {
        let e: Endpoint = toml::from_str(r#"kind = "virtual_mic"
name = "tolmachuk_mic"
device = "BlackHole 2ch""#).unwrap();
        assert_eq!(e.macos_device(), Some("BlackHole 2ch"));
        let back = toml::to_string(&Endpoint::VirtualSpeaker { name: "c".into(), description: None, device: None }).unwrap();
        assert!(!back.contains("device"), "{back}");
    }
}
