//! Engine traits: the seams where models plug in.
//!
//! Every stage has an *engine* (heavy, shared between sessions, owns the loaded
//! model; `Send + Sync`, held in an `Arc`) and a per-session *stream/session*
//! object (cheap, owns per-conversation state such as decoder state, KV cache
//! or translation history; `Send`, lives on one pipeline thread).
//!
//! Loading a 2–8 GB model once and serving several conversations from it is
//! what makes "several speakers at once" affordable on a desktop.

use crate::audio::AudioChunk;
use crate::lang::Lang;
use std::ops::ControlFlow;
use std::time::Duration;

/// Per-session parameters handed to every engine when a session starts.
#[derive(Debug, Clone)]
pub struct StreamParams {
    /// Session name from the config, for logs and metrics.
    pub session: String,
    pub source_lang: Lang,
    pub target_lang: Lang,
    /// TTS voice id / speaker embedding path. Engine-specific.
    pub voice: Option<String>,
}

impl StreamParams {
    pub fn new(session: impl Into<String>, source: impl Into<Lang>, target: impl Into<Lang>) -> Self {
        Self {
            session: session.into(),
            source_lang: source.into(),
            target_lang: target.into(),
            voice: None,
        }
    }
}

// ---------------------------------------------------------------- ASR ----

#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    pub text: String,
    /// Detected or configured language of `text`.
    pub lang: Option<Lang>,
    /// `false` = partial hypothesis that may still change (live subtitles),
    /// `true` = committed text that goes to translation.
    pub is_final: bool,
    /// Position inside the session's audio timeline.
    pub start: Duration,
    pub end: Duration,
}

/// Streaming speech recognition.
pub trait AsrEngine: Send + Sync {
    fn name(&self) -> &str;
    /// Sample rate the engine wants (the pipeline resamples to it). Usually 16 kHz.
    fn sample_rate(&self) -> u32;
    fn start_stream(&self, params: &StreamParams) -> crate::Result<Box<dyn AsrStream>>;
}

pub trait AsrStream: Send {
    /// Feed speech audio of the current utterance. May return partial and/or
    /// final transcripts (a streaming ASR can commit text mid-utterance).
    fn push_audio(&mut self, samples: &[f32]) -> crate::Result<Vec<Transcript>>;
    /// The VAD decided the utterance ended: commit everything still pending.
    fn end_utterance(&mut self) -> crate::Result<Vec<Transcript>>;
}

// ----------------------------------------------------------------- MT ----

/// Text-to-text translation. LLM-based translators benefit from context, so a
/// session keeps recent (source, translation) pairs.
pub trait Translator: Send + Sync {
    fn name(&self) -> &str;
    fn start_session(&self, params: &StreamParams) -> crate::Result<Box<dyn TranslatorSession>>;
}

pub trait TranslatorSession: Send {
    /// Translate one committed segment. `on_partial` receives the growing
    /// translation while it is being generated (for live subtitles / early TTS).
    fn translate(&mut self, text: &str, on_partial: &mut dyn FnMut(&str)) -> crate::Result<String>;
}

// ------------------------------------------ speech → translated text ----

/// What an `ast` engine knows about one utterance: what was said, in the
/// source language, and its translation. Both may be empty (silence, noise,
/// or an engine that gives no source text).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AstResult {
    pub source: String,
    pub translation: String,
}

/// Speech straight to translated text in one model (`ast`, e.g. Gemma 4 or
/// Canary), followed by a TTS engine. Takes the place of ASR and MT. Not
/// streaming: it hears a whole utterance once the VAD has ended it.
pub trait AstEngine: Send + Sync {
    fn name(&self) -> &str;
    /// Sample rate the engine wants (the pipeline resamples to it). Usually 16 kHz.
    fn sample_rate(&self) -> u32;
    fn start_session(&self, params: &StreamParams) -> crate::Result<Box<dyn AstSession>>;
}

pub trait AstSession: Send {
    /// Translate one utterance. `on_partial` receives the result so far while
    /// it is being generated (for subtitles and early speech): the source text
    /// as it grows, then, once the translation has begun, the whole source text
    /// with the growing translation. An engine that has the source text only
    /// at the end may report it then.
    ///
    /// `on_partial` returns `Break` when the result is no longer wanted (the
    /// session is stopping): the engine then stops generating and returns what
    /// it has, so a stop does not wait for the whole translation.
    fn translate(
        &mut self,
        audio: &[f32],
        on_partial: &mut dyn FnMut(&AstResult) -> ControlFlow<()>,
    ) -> crate::Result<AstResult>;
}

// ---------------------------------------------------------------- TTS ----

pub trait TtsEngine: Send + Sync {
    fn name(&self) -> &str;
    /// Native output rate; the pipeline resamples to the output device.
    fn sample_rate(&self) -> u32;
    fn start_session(&self, params: &StreamParams) -> crate::Result<Box<dyn TtsSession>>;
}

pub trait TtsSession: Send {
    /// Synthesize `text`, streaming audio blocks into `sink` as soon as they are
    /// ready so playback can start before the sentence is fully rendered.
    fn synthesize(
        &mut self,
        text: &str,
        sink: &mut dyn FnMut(&[f32]) -> crate::Result<()>,
    ) -> crate::Result<()>;
}

// ------------------------------------------------ direct speech-to-speech ----

/// What a direct S2S model emits. Text outputs are optional (not every model
/// produces them) but feed subtitles when present.
#[derive(Debug, Clone, PartialEq)]
pub enum S2sOutput {
    SourceTranscript(Transcript),
    Translation { text: String, is_final: bool },
    Audio(AudioChunk),
}

/// End-to-end speech-to-speech model (e.g. a future open Hibiki/Seamless-like
/// model, or the paid cloud service). Replaces every other engine of a session.
pub trait S2sEngine: Send + Sync {
    fn name(&self) -> &str;
    fn input_sample_rate(&self) -> u32;
    fn start_stream(&self, params: &StreamParams) -> crate::Result<Box<dyn S2sStream>>;
}

pub trait S2sStream: Send {
    fn push_audio(&mut self, samples: &[f32]) -> crate::Result<Vec<S2sOutput>>;
    fn end_utterance(&mut self) -> crate::Result<Vec<S2sOutput>>;
}
