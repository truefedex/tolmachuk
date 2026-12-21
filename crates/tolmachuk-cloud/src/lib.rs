//! # tolmachuk-cloud
//!
//! Client for the optional **paid cloud backend**, for machines that cannot run
//! the local models. It registers `kind = "cloud"` for every role, so a session
//! can mix and match, e.g. local ASR + cloud MT + local TTS, or a single cloud
//! `s2s` engine.
//!
//! The client is open source (users can audit what leaves their machine); the
//! server, billing and account system are closed. Wire protocol: see
//! `docs/cloud.md`. In this prototype the network transport is not implemented:
//! the engines validate their config and fail with a clear message when a
//! session starts, so the rest of the app can already be built around them.

use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::*;
use tolmachuk_core::registry::{Params, Registry};

pub fn register(r: &mut Registry) {
    r.register_asr("cloud", |id, cfg| Ok(Arc::new(CloudEngine::from_config(id, cfg)?)));
    r.register_mt("cloud", |id, cfg| Ok(Arc::new(CloudEngine::from_config(id, cfg)?)));
    r.register_tts("cloud", |id, cfg| Ok(Arc::new(CloudEngine::from_config(id, cfg)?)));
    r.register_s2s("cloud", |id, cfg| Ok(Arc::new(CloudEngine::from_config(id, cfg)?)));
}

#[derive(Debug, Clone)]
pub struct CloudConfig {
    pub endpoint: String,
    /// Name of the environment variable holding the API key (never stored in the config).
    pub api_key_env: String,
}

pub struct CloudEngine {
    id: String,
    cfg: CloudConfig,
}

impl CloudEngine {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        let p = Params::new(id, cfg);
        let endpoint = p.required_str("endpoint")?.to_string();
        if !(endpoint.starts_with("wss://") || endpoint.starts_with("https://")) {
            bail!("engine {id:?}: cloud endpoint must use wss:// or https://");
        }
        Ok(Self {
            id: id.to_string(),
            cfg: CloudConfig {
                endpoint,
                api_key_env: p.str("api_key_env")?.unwrap_or("TOLMACHUK_CLOUD_KEY").to_string(),
            },
        })
    }

    fn connect(&self, role: &str, params: &StreamParams) -> tolmachuk_core::Result<()> {
        let _key = std::env::var(&self.cfg.api_key_env)
            .map_err(|_| anyhow!("engine {:?}: set {} to use the cloud backend", self.id, self.cfg.api_key_env))?;
        let hello = ClientMessage::Hello {
            protocol: PROTOCOL_VERSION,
            role: role.to_string(),
            session: params.session.clone(),
            source_lang: params.source_lang.to_string(),
            target_lang: params.target_lang.to_string(),
            sample_rate: 16_000,
        };
        tracing::debug!(endpoint = %self.cfg.endpoint, hello = %serde_json::to_string(&hello)?, "cloud connect");
        bail!("engine {:?}: the cloud backend is not implemented in this prototype", self.id)
    }
}

impl AsrEngine for CloudEngine {
    fn name(&self) -> &str {
        "cloud-asr"
    }
    fn sample_rate(&self) -> u32 {
        16_000
    }
    fn start_stream(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn AsrStream>> {
        self.connect("asr", params)?;
        unreachable!()
    }
}

impl Translator for CloudEngine {
    fn name(&self) -> &str {
        "cloud-mt"
    }
    fn start_session(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn TranslatorSession>> {
        self.connect("mt", params)?;
        unreachable!()
    }
}

impl TtsEngine for CloudEngine {
    fn name(&self) -> &str {
        "cloud-tts"
    }
    fn sample_rate(&self) -> u32 {
        24_000
    }
    fn start_session(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn TtsSession>> {
        self.connect("tts", params)?;
        unreachable!()
    }
}

impl S2sEngine for CloudEngine {
    fn name(&self) -> &str {
        "cloud-s2s"
    }
    fn input_sample_rate(&self) -> u32 {
        16_000
    }
    fn start_stream(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn S2sStream>> {
        self.connect("s2s", params)?;
        unreachable!()
    }
}

// ----------------------------------------------------------- protocol ----

pub const PROTOCOL_VERSION: u32 = 1;

/// Text frames client -> server. Audio goes in binary frames (16 kHz mono s16le).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        protocol: u32,
        role: String,
        session: String,
        source_lang: String,
        target_lang: String,
        sample_rate: u32,
    },
    EndOfUtterance,
    Translate { id: u64, text: String },
    Speak { id: u64, text: String, voice: Option<String> },
    Bye,
}

/// Text frames server -> client. Synthesized audio comes back in binary frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Ready { session_id: String },
    Transcript { text: String, is_final: bool },
    Translation { id: Option<u64>, text: String, is_final: bool },
    AudioStart { id: Option<u64>, sample_rate: u32 },
    AudioEnd { id: Option<u64> },
    Usage { seconds: f64, characters: u64 },
    Error { code: String, message: String },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_validation() {
        let cfg: EngineConfig = serde_json::from_value(serde_json::json!({
            "role": "mt", "kind": "cloud", "endpoint": "http://insecure"
        }))
        .unwrap();
        assert!(CloudEngine::from_config("c", &cfg).is_err());
    }

    #[test]
    fn protocol_json() {
        let m = ClientMessage::Translate { id: 1, text: "hi".into() };
        assert_eq!(serde_json::to_string(&m).unwrap(), r#"{"type":"translate","id":1,"text":"hi"}"#);
    }
}
