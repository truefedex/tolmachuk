//! Deterministic fake engines, kind `"stub"` for every role.
//!
//! They let the full audio path (devices, VAD, threading, latency metrics,
//! GUI) be developed and tested before any model is downloaded:
//! * ASR returns phrases from a `script` list, one per utterance, with partials.
//! * MT tags the text with the target language: `[en] Привіт`.
//! * AST does both: it "hears" the next `script` line and returns it with its
//!   tagged translation, reporting both as they grow.
//! * TTS renders one short tone per character, so you *hear* when and how much
//!   it would speak.
//! * S2S chains the three above, exercising the direct-model code path.

use crate::audio::{samples_to_duration, AudioChunk};
use crate::config::EngineConfig;
use crate::engine::*;
use crate::registry::{Params, Registry};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

pub fn register(r: &mut Registry) {
    r.register_asr("stub", |id, cfg| Ok(Arc::new(StubAsr::from_config(id, cfg)?)));
    r.register_mt("stub", |id, cfg| Ok(Arc::new(StubTranslator::from_config(id, cfg)?)));
    r.register_ast("stub", |id, cfg| Ok(Arc::new(StubAst::new(Params::new(id, cfg).str_list("script")?))));
    r.register_tts("stub", |id, cfg| Ok(Arc::new(StubTts::from_config(id, cfg)?)));
    r.register_s2s("stub", |id, cfg| {
        let p = Params::new(id, cfg);
        Ok(Arc::new(StubS2s {
            asr: StubAsr::new(p.str_list("script")?),
            mt: StubTranslator,
            tts: StubTts::new(p.int("sample_rate", 22_050)? as u32),
        }))
    });
}

// ---------------------------------------------------------------- ASR ----

pub struct StubAsr {
    script: Arc<Vec<String>>,
    /// Shared across streams so two sessions don't say the same line.
    next: Arc<AtomicUsize>,
    partial_every_ms: u64,
}

/// The `script` of a stub engine, or a default one.
fn script_or_default(script: Vec<String>) -> Arc<Vec<String>> {
    Arc::new(if script.is_empty() {
        vec!["Це тестова фраза.".to_string(), "Ще одна фраза.".to_string()]
    } else {
        script
    })
}

impl StubAsr {
    pub fn new(script: Vec<String>) -> Self {
        Self { script: script_or_default(script), next: Arc::new(AtomicUsize::new(0)), partial_every_ms: 300 }
    }
    fn from_config(id: &str, cfg: &EngineConfig) -> crate::Result<Self> {
        let p = Params::new(id, cfg);
        let mut s = Self::new(p.str_list("script")?);
        s.partial_every_ms = p.int("partial_every_ms", 300)? as u64;
        Ok(s)
    }
}

impl AsrEngine for StubAsr {
    fn name(&self) -> &str {
        "stub-asr"
    }
    fn sample_rate(&self) -> u32 {
        16_000
    }
    fn start_stream(&self, params: &StreamParams) -> crate::Result<Box<dyn AsrStream>> {
        Ok(Box::new(StubAsrStream {
            script: self.script.clone(),
            next: self.next.clone(),
            lang: params.source_lang.clone(),
            partial_every: (16 * self.partial_every_ms) as usize,
            utterance_samples: 0,
            total_samples: 0,
            since_partial: 0,
        }))
    }
}

struct StubAsrStream {
    script: Arc<Vec<String>>,
    next: Arc<AtomicUsize>,
    lang: crate::lang::Lang,
    partial_every: usize,
    utterance_samples: usize,
    total_samples: usize,
    since_partial: usize,
}

impl StubAsrStream {
    fn current(&self) -> &str {
        &self.script[self.next.load(Ordering::Relaxed) % self.script.len()]
    }
    fn transcript(&self, text: String, is_final: bool) -> Transcript {
        let end = samples_to_duration(self.total_samples, 16_000);
        Transcript {
            text,
            lang: Some(self.lang.clone()),
            is_final,
            start: end.saturating_sub(samples_to_duration(self.utterance_samples, 16_000)),
            end,
        }
    }
}

impl AsrStream for StubAsrStream {
    fn push_audio(&mut self, samples: &[f32]) -> crate::Result<Vec<Transcript>> {
        self.utterance_samples += samples.len();
        self.total_samples += samples.len();
        self.since_partial += samples.len();
        if self.partial_every == 0 || self.since_partial < self.partial_every {
            return Ok(vec![]);
        }
        self.since_partial = 0;
        // Reveal one more word per partial period, like a real streaming ASR.
        let words: Vec<&str> = self.current().split_whitespace().collect();
        let n = (self.utterance_samples / self.partial_every).clamp(1, words.len().max(1));
        let partial = words[..n.min(words.len())].join(" ");
        Ok(vec![self.transcript(partial, false)])
    }

    fn end_utterance(&mut self) -> crate::Result<Vec<Transcript>> {
        if self.utterance_samples == 0 {
            return Ok(vec![]);
        }
        let text = self.current().to_string();
        self.next.fetch_add(1, Ordering::Relaxed);
        let t = self.transcript(text, true);
        self.utterance_samples = 0;
        self.since_partial = 0;
        Ok(vec![t])
    }
}

// ----------------------------------------------------------------- MT ----

pub struct StubTranslator;

impl StubTranslator {
    fn from_config(_id: &str, _cfg: &EngineConfig) -> crate::Result<Self> {
        Ok(Self)
    }
}

impl Translator for StubTranslator {
    fn name(&self) -> &str {
        "stub-mt"
    }
    fn start_session(&self, params: &StreamParams) -> crate::Result<Box<dyn TranslatorSession>> {
        Ok(Box::new(StubTranslatorSession { target: params.target_lang.to_string() }))
    }
}

struct StubTranslatorSession {
    target: String,
}

impl TranslatorSession for StubTranslatorSession {
    fn translate(&mut self, text: &str, on_partial: &mut dyn FnMut(&str)) -> crate::Result<String> {
        let mut out = format!("[{}]", self.target);
        for w in text.split_whitespace() {
            out.push(' ');
            out.push_str(w);
            on_partial(&out);
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- AST ----

/// Speech to translated text: one `script` line per utterance (shared across
/// sessions, like [`StubAsr`]), translated as [`StubTranslator`] does.
pub struct StubAst {
    script: Arc<Vec<String>>,
    next: Arc<AtomicUsize>,
}

impl StubAst {
    pub fn new(script: Vec<String>) -> Self {
        Self { script: script_or_default(script), next: Arc::new(AtomicUsize::new(0)) }
    }
}

impl AstEngine for StubAst {
    fn name(&self) -> &str {
        "stub-ast"
    }
    fn sample_rate(&self) -> u32 {
        16_000
    }
    fn start_session(&self, params: &StreamParams) -> crate::Result<Box<dyn AstSession>> {
        Ok(Box::new(StubAstSession {
            script: self.script.clone(),
            next: self.next.clone(),
            target: params.target_lang.to_string(),
        }))
    }
}

struct StubAstSession {
    script: Arc<Vec<String>>,
    next: Arc<AtomicUsize>,
    target: String,
}

impl AstSession for StubAstSession {
    fn translate(
        &mut self,
        audio: &[f32],
        on_partial: &mut dyn FnMut(&AstResult) -> ControlFlow<()>,
    ) -> crate::Result<AstResult> {
        if audio.is_empty() {
            return Ok(AstResult::default());
        }
        let line = &self.script[self.next.fetch_add(1, Ordering::Relaxed) % self.script.len()];
        // the source text word by word, then the translation word by word
        let mut r = AstResult::default();
        for w in line.split_whitespace() {
            if !r.source.is_empty() {
                r.source.push(' ');
            }
            r.source.push_str(w);
            if on_partial(&r).is_break() {
                return Ok(r);
            }
        }
        r.translation = format!("[{}]", self.target);
        for w in line.split_whitespace() {
            r.translation.push(' ');
            r.translation.push_str(w);
            if on_partial(&r).is_break() {
                break;
            }
        }
        Ok(r)
    }
}

// ---------------------------------------------------------------- TTS ----

pub struct StubTts {
    rate: u32,
}

impl StubTts {
    pub fn new(rate: u32) -> Self {
        Self { rate: rate.max(8_000) }
    }
    fn from_config(id: &str, cfg: &EngineConfig) -> crate::Result<Self> {
        Ok(Self::new(Params::new(id, cfg).int("sample_rate", 22_050)? as u32))
    }
}

impl TtsEngine for StubTts {
    fn name(&self) -> &str {
        "stub-tts"
    }
    fn sample_rate(&self) -> u32 {
        self.rate
    }
    fn start_session(&self, _params: &StreamParams) -> crate::Result<Box<dyn TtsSession>> {
        Ok(Box::new(StubTtsSession { rate: self.rate }))
    }
}

struct StubTtsSession {
    rate: u32,
}

impl TtsSession for StubTtsSession {
    fn synthesize(
        &mut self,
        text: &str,
        sink: &mut dyn FnMut(&[f32]) -> crate::Result<()>,
    ) -> crate::Result<()> {
        let rate = self.rate as f32;
        let char_len = (0.055 * rate) as usize;
        let gap_len = (0.08 * rate) as usize;
        for word in text.split_whitespace() {
            let mut block = Vec::with_capacity(word.chars().count() * char_len + gap_len);
            for ch in word.chars() {
                let freq = 160.0 + (ch as u32 % 24) as f32 * 14.0;
                for i in 0..char_len {
                    let t = i as f32 / rate;
                    // short fade in/out avoids clicks
                    let env = (i.min(char_len - i) as f32 / (0.008 * rate)).min(1.0);
                    let s = (2.0 * std::f32::consts::PI * freq * t).sin()
                        + 0.4 * (4.0 * std::f32::consts::PI * freq * t).sin();
                    block.push(0.22 * env * s);
                }
            }
            block.extend(std::iter::repeat(0.0).take(gap_len));
            sink(&block)?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- S2S ----

/// Fake end-to-end model built from the three stubs.
pub struct StubS2s {
    asr: StubAsr,
    mt: StubTranslator,
    tts: StubTts,
}

impl S2sEngine for StubS2s {
    fn name(&self) -> &str {
        "stub-s2s"
    }
    fn input_sample_rate(&self) -> u32 {
        16_000
    }
    fn start_stream(&self, params: &StreamParams) -> crate::Result<Box<dyn S2sStream>> {
        Ok(Box::new(StubS2sStream {
            asr: self.asr.start_stream(params)?,
            mt: self.mt.start_session(params)?,
            tts: self.tts.start_session(params)?,
            rate: self.tts.sample_rate(),
        }))
    }
}

struct StubS2sStream {
    asr: Box<dyn AsrStream>,
    mt: Box<dyn TranslatorSession>,
    tts: Box<dyn TtsSession>,
    rate: u32,
}

impl StubS2sStream {
    fn render(&mut self, ts: Vec<Transcript>) -> crate::Result<Vec<S2sOutput>> {
        let mut out = Vec::new();
        for t in ts {
            let is_final = t.is_final;
            let text = t.text.clone();
            out.push(S2sOutput::SourceTranscript(t));
            if is_final {
                let tr = self.mt.translate(&text, &mut |_| {})?;
                out.push(S2sOutput::Translation { text: tr.clone(), is_final: true });
                let mut audio = Vec::new();
                self.tts.synthesize(&tr, &mut |b| {
                    audio.extend_from_slice(b);
                    Ok(())
                })?;
                out.push(S2sOutput::Audio(AudioChunk::new(self.rate, audio)));
            }
        }
        Ok(out)
    }
}

impl S2sStream for StubS2sStream {
    fn push_audio(&mut self, samples: &[f32]) -> crate::Result<Vec<S2sOutput>> {
        let ts = self.asr.push_audio(samples)?;
        self.render(ts)
    }
    fn end_utterance(&mut self) -> crate::Result<Vec<S2sOutput>> {
        let ts = self.asr.end_utterance()?;
        self.render(ts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asr_partials_then_final_cycles_script() {
        let asr = StubAsr::new(vec!["one two three".into(), "four".into()]);
        let mut s = asr.start_stream(&StreamParams::new("t", "en", "uk")).unwrap();
        let mut partials = 0;
        for _ in 0..20 {
            partials += s.push_audio(&[0.0; 1600]).unwrap().len(); // 100 ms each
        }
        assert!(partials >= 3);
        let f = s.end_utterance().unwrap();
        assert_eq!(f[0].text, "one two three");
        assert!(f[0].is_final);
        assert!((f[0].end.as_secs_f32() - 2.0).abs() < 0.01);
        s.push_audio(&[0.0; 160]).unwrap();
        assert_eq!(s.end_utterance().unwrap()[0].text, "four");
        assert!(s.end_utterance().unwrap().is_empty(), "no audio -> no transcript");
    }

    #[test]
    fn ast_gives_source_then_translation() {
        let ast = StubAst::new(vec!["one two".into(), "three".into()]);
        let mut s = ast.start_session(&StreamParams::new("t", "en", "uk")).unwrap();
        let mut seen = Vec::new();
        let r = s
            .translate(&[0.0; 1600], &mut |p| {
                seen.push(p.clone());
                ControlFlow::Continue(())
            })
            .unwrap();
        assert_eq!(r, AstResult { source: "one two".into(), translation: "[uk] one two".into() });
        let at = |source: &str, translation: &str| AstResult { source: source.into(), translation: translation.into() };
        assert_eq!(seen, [at("one", ""), at("one two", ""), at("one two", "[uk] one"), at("one two", "[uk] one two")]);
        let go = &mut |_: &AstResult| ControlFlow::Continue(());
        assert_eq!(s.translate(&[0.0; 160], go).unwrap().source, "three");
        assert_eq!(s.translate(&[], go).unwrap(), AstResult::default(), "no audio -> no text");
        // a Break stops it where it is
        let mut calls = 0;
        let r = s
            .translate(&[0.0; 160], &mut |_| {
                calls += 1;
                if calls == 2 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
            })
            .unwrap();
        assert_eq!((calls, r.translation.as_str()), (2, ""));
    }

    #[test]
    fn tts_duration_scales_with_text() {
        let tts = StubTts::new(16_000);
        let p = StreamParams::new("t", "uk", "en");
        let len = |p: &StreamParams, text: &str| {
            let mut n = 0;
            tts.start_session(p).unwrap().synthesize(text, &mut |b| {
                n += b.len();
                Ok(())
            })
            .unwrap();
            n
        };
        let short = len(&p, "hi");
        let long = len(&p, "hello there");
        assert!(long > short * 3);
    }
}
