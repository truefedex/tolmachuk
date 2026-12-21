//! # tolmachuk-core
//!
//! Platform-independent heart of Tolmachuk, an offline real-time speech-to-speech
//! translator. Nothing in this crate touches an OS audio API or a concrete ML
//! runtime; those live in sibling crates and plug in through the traits below.
//!
//! * [`audio`]    – PCM chunk type, audio endpoint traits, streaming resampler.
//! * [`vad`]      – voice activity detection / utterance segmentation.
//! * [`echo`]     – echo cancellation plumbing: what Tolmachuk plays, removed from a microphone.
//! * [`engine`]   – ASR / MT / TTS / direct speech-to-speech engine traits.
//! * [`registry`] – maps `kind = "..."` strings from the config to engine factories
//!   (this is the open-core extension point: closed crates register more kinds).
//! * [`pipeline`] – the threaded streaming pipeline that runs one translation session.
//! * [`config`]   – TOML configuration shared by the daemon and the settings GUI.
//! * [`models`]   – the model catalogue (installable packages) and the recommender.
//! * [`setup`]    – the simple app's settings → a config, and back.
//! * [`event`]    – events the pipeline emits (subtitles, latency, errors).
//! * [`control`]  – JSON-lines protocol between the daemon and the GUI.
//! * [`stub`]     – deterministic fake engines for dry runs and tests.
//! * [`text`]     – sentence and clause splitting shared by MT and TTS engines.

pub mod audio;
pub mod catalog;
pub mod check;
pub mod config;
pub mod control;
pub mod echo;
pub mod engine;
pub mod event;
pub mod lang;
pub mod level;
pub mod models;
pub mod pipeline;
pub mod registry;
pub mod setup;
pub mod stretch;
pub mod stub;
pub mod testing;
pub mod text;
pub mod vad;

pub use anyhow::{Error, Result};
