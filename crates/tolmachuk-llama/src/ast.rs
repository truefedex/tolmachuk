//! `kind = "llama_ast"`: speech straight to translated text with an audio
//! LLM on llama.cpp (Gemma 4 E2B / E4B). One call per utterance hears the
//! audio and answers with what was said and its translation.
//!
//! Design:
//! * The model and its audio projector (`mmproj`) are loaded **once** per
//!   engine and shared by all sessions (both directions of a call). Each
//!   session has a worker thread with its own `LlamaContext`.
//! * llama.cpp cannot encode audio on one projector from two threads, so a
//!   session holds it while its prompt and audio are evaluated, not while
//!   the answer is generated. The other direction waits at most that long.
//! * `lazy = true` (the default) loads the model in llama.cpp's lazy mode:
//!   the large per-layer embedding tables of Gemma's E models are read from
//!   disk as needed instead of up front (E4B: 5.1 GB instead of 9.4 GB).
//! * The prompt is the model card's speech translation prompt in Gemma 4's
//!   chat format, with thinking off. The answer is the source text, a
//!   newline, `"{Target}: "`, then the translation. It is parsed as it
//!   streams, so subtitles and early speech start before it is complete.
//! * Each utterance is heard on its own: no history, and the KV cache is
//!   cleared each time, except the instruction before the audio.
//! * `warm_up = true` (the default): each session hears a short silence as
//!   soon as it starts, before its first phrase. The GPU backend sets itself
//!   up then, and the instruction is in the cache already.
//! * When Gemma hears no speech (a breath, a click, hiss the VAD let through,
//!   silence) it recites its instruction instead: "When formatting the
//!   answer, first output…" from English, its first word ("Когда", "Коли")
//!   from Russian or Ukrainian. Such an answer is dropped before any of its
//!   translation is passed on: one that repeats several three-word runs of
//!   the instruction as soon as it does, and one whose source text is word
//!   for word the session's own answer to its warm-up silence once that
//!   text is complete.
//!   The second also drops a real phrase that is only that word ("Когда?"
//!   alone); without the warm-up only the first applies.
//! * Gemma sometimes copies the source text after `"{Target}: "` instead of
//!   translating it, then writes the marker again and the translation (seen
//!   with E2B on 15 s pieces of continuous English cut mid-word, never on
//!   phrases with pauses). A translation whose first words are the source
//!   text's first words is held back while it is. It is a copy when at
//!   least `COPY_WORDS` such words are followed by the marker again (then
//!   only what follows that is the translation), or when at least
//!   `COPY_WORDS_ALONE` are (cut off; nothing after them: no translation).
//!   Fewer (a name, "Claude …", or the same words in Russian and
//!   Ukrainian, "Я не знаю …") pass on as they are, two words later.
//!
//! Config keys (all optional except `model` and `mmproj`):
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model` | – | the model `.gguf` (`~/` expanded) |
//! | `mmproj` | – | its multimodal projector `.gguf`, with the audio encoder |
//! | `gpu_layers` | 0 | layers offloaded to the GPU; above 0 the projector runs there too |
//! | `lazy` | true | llama.cpp's lazy mode (see above) |
//! | `warm_up` | true | each session hears a short silence first (see above) |
//! | `threads` | CPU threads | for generation and the projector |
//! | `context_size` | 4096 | context window per session |
//! | `batch_size` | 512 | prompt evaluation batch |
//! | `max_tokens` | 512 | answer limit per utterance (source text and translation) |
//! | `prompt` | see [`DEFAULT_AST_PROMPT`] | the instruction; `{source}`/`{target}` are English language names |

use crate::{backend, valid_utf8_prefix};
use std::collections::HashSet;
use anyhow::{anyhow, bail, Context};
use crossbeam_channel::{bounded, Receiver, Sender};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::mtmd::{mtmd_default_marker, MtmdBitmap, MtmdContext, MtmdContextParams, MtmdInputText};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use std::ffi::CString;
use std::num::NonZeroU32;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::{AstEngine, AstResult, AstSession, StreamParams};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::registry::Params;

/// The speech translation prompt from Gemma 4's model card.
pub const DEFAULT_AST_PROMPT: &str = "Transcribe the following speech segment in {source}, then translate it into \
{target}.\nWhen formatting the answer, first output the transcription in {source}, then one newline, then output \
the string '{target}: ', then the translation in {target}.";

/// Gemma 4 hears at most 30 s; longer audio is cut there.
const MAX_AUDIO_S: usize = 30;

/// The warm-up's silence, and how much of an answer to it is generated at
/// most: enough for the source text, which is all it is kept for. It stops
/// earlier, at the translation or once the answer recites the instruction.
const WARM_UP_AUDIO_MS: usize = 3000;
const WARM_UP_TOKENS: usize = 64;

/// A source text that repeats this many three-word runs of the instruction,
/// most of its words the instruction's, is the instruction recited.
const ECHO_TRIGRAMS: usize = 3;
/// A translation that starts with this many words of the source text, in
/// order, is a copy of it when the marker follows; this many, also without
/// the marker (see the module docs).
const COPY_WORDS: usize = 3;
const COPY_WORDS_ALONE: usize = 8;

#[derive(Debug, Clone)]
pub struct LlamaAstOptions {
    pub model_path: PathBuf,
    pub mmproj_path: PathBuf,
    pub gpu_layers: u32,
    pub lazy: bool,
    pub warm_up: bool,
    pub threads: i32,
    pub context_size: u32,
    pub batch_size: u32,
    pub max_tokens: usize,
    pub prompt: String,
}

impl LlamaAstOptions {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        let p = Params::new(id, cfg);
        let default_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as i64;
        let need = |key: &str| p.path(key)?.ok_or_else(|| anyhow!("engine {id:?}: missing `{key}`"));
        Ok(Self {
            model_path: need("model")?,
            mmproj_path: need("mmproj")?,
            gpu_layers: p.int("gpu_layers", 0)?.max(0) as u32,
            lazy: p.bool("lazy", true)?,
            warm_up: p.bool("warm_up", true)?,
            threads: p.int("threads", default_threads)? as i32,
            context_size: p.int("context_size", 4096)? as u32,
            batch_size: p.int("batch_size", 512)? as u32,
            max_tokens: p.int("max_tokens", 512)?.max(1) as usize,
            prompt: p.str("prompt")?.unwrap_or(DEFAULT_AST_PROMPT).to_string(),
        })
    }
}

/// What all sessions share.
struct Loaded {
    // Declared before `model` so it is dropped first: it points at the model.
    mtmd: Mutex<MtmdContext>,
    model: LlamaModel,
    sample_rate: u32,
    /// Gemma 4's end-of-turn token, in case the vocabulary does not mark it
    /// as an end of generation.
    end_of_turn: Option<LlamaToken>,
}

pub struct LlamaAst {
    name: String,
    loaded: Arc<Loaded>,
    opts: Arc<LlamaAstOptions>,
}

impl LlamaAst {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        Self::load(id, LlamaAstOptions::from_config(id, cfg)?)
    }

    pub fn load(id: &str, opts: LlamaAstOptions) -> tolmachuk_core::Result<Self> {
        for (key, path) in [("model", &opts.model_path), ("mmproj", &opts.mmproj_path)] {
            if !path.exists() {
                bail!(
                    "engine {id:?}: {key} file {} not found (download Gemma 4 with \
                     scripts/download-models.sh ast-gemma-4-e2b or ast-gemma-4-e4b)",
                    path.display()
                );
            }
        }
        let backend = backend()?;
        let t0 = Instant::now();
        let model = load_model(backend, &opts.model_path, opts.gpu_layers, opts.lazy)?;
        if !model.chat_template(None).is_ok_and(|t| t.to_string().is_ok_and(|t| t.contains("<|turn>"))) {
            tracing::warn!(engine = id, "the model's chat format is not Gemma 4's, which llama_ast writes its prompt in");
        }
        let mtmd_params = MtmdContextParams {
            use_gpu: opts.gpu_layers > 0,
            print_timings: false,
            n_threads: opts.threads,
            ..MtmdContextParams::default()
        };
        let mmproj = opts.mmproj_path.to_str().ok_or_else(|| anyhow!("engine {id:?}: mmproj path is not UTF-8"))?;
        let mtmd = MtmdContext::init_from_file(mmproj, &model, &mtmd_params)
            .map_err(|e| anyhow!("engine {id:?}: loading {}: {e}", opts.mmproj_path.display()))?;
        if !mtmd.support_audio() {
            bail!("engine {id:?}: {} has no audio encoder", opts.mmproj_path.display());
        }
        let sample_rate = mtmd.audio_sample_rate().ok_or_else(|| anyhow!("engine {id:?}: no audio sample rate"))?;
        let end_of_turn = match model.vocab().tokenize(b"<turn|>", false, true).as_slice() {
            [t] => Some(*t),
            _ => None,
        };
        tracing::info!(
            engine = id,
            params = model.n_params(),
            lazy = opts.lazy,
            sample_rate,
            ms = t0.elapsed().as_millis() as u64,
            "llama ast model loaded"
        );
        let loaded = Loaded { mtmd: Mutex::new(mtmd), model, sample_rate, end_of_turn };
        Ok(Self { name: format!("llama_ast:{id}"), loaded: Arc::new(loaded), opts: Arc::new(opts) })
    }
}

/// A session's llama context.
fn new_context<'a>(loaded: &'a Loaded, opts: &LlamaAstOptions) -> tolmachuk_core::Result<LlamaContext<'a>> {
    let params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(opts.context_size))
        .with_n_batch(opts.batch_size)
        .with_n_threads(opts.threads)
        .with_n_threads_batch(opts.threads)
        // Gemma's sliding-window layers keep only their window, as in
        // llama-server: less memory. Only the instruction is kept between
        // utterances, and `hear` evaluates it again if the window has
        // dropped its start.
        .with_swa_full(false);
    loaded.model.new_context(backend()?, params).map_err(|e| anyhow!("creating llama context: {e}"))
}

/// Loads a model the way `LlamaModel::load_from_file` does, but with
/// llama.cpp's lazy mode, which `LlamaModelParams` cannot set.
fn load_model(_: &LlamaBackend, path: &Path, gpu_layers: u32, lazy: bool) -> tolmachuk_core::Result<LlamaModel> {
    let path_c = CString::new(path.to_str().ok_or_else(|| anyhow!("model path is not UTF-8: {}", path.display()))?)?;
    // SAFETY: plain C call returning a struct by value.
    let mut params = unsafe { llama_cpp_sys_2::llama_model_default_params() };
    params.n_gpu_layers = gpu_layers.min(i32::MAX as u32) as i32;
    if lazy {
        params.lazy_mode = llama_cpp_sys_2::LLAMA_LAZY_MODE_ON;
    }
    // SAFETY: a valid C string and params built from llama.cpp's defaults.
    let raw = unsafe { llama_cpp_sys_2::llama_model_load_from_file(path_c.as_ptr(), params) };
    let model = NonNull::new(raw).ok_or_else(|| anyhow!("llama.cpp could not load {}", path.display()))?;
    // SAFETY: in llama-cpp-2 as pinned in Cargo.toml (rev e01797f) `LlamaModel` is
    // `#[repr(transparent)]` over `Ptr<llama_model>`, itself
    // `#[repr(transparent)]` over `NonNull<llama_model>`, and owns the model:
    // it frees it with `llama_model_free` on drop. This pointer is ours alone.
    Ok(unsafe { std::mem::transmute::<NonNull<llama_cpp_sys_2::llama_model>, LlamaModel>(model) })
}

impl AstEngine for LlamaAst {
    fn name(&self) -> &str {
        &self.name
    }

    fn sample_rate(&self) -> u32 {
        self.loaded.sample_rate
    }

    fn start_session(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn AstSession>> {
        if params.source_lang.is_auto() {
            bail!("{}: llama_ast needs the source language, which its prompt names; \"auto\" is not supported", self.name);
        }
        let (jobs_tx, jobs_rx) = bounded::<Job>(4);
        let (ready_tx, ready_rx) = bounded::<tolmachuk_core::Result<()>>(1);
        let (loaded, opts) = (self.loaded.clone(), self.opts.clone());
        let prompt = Prompt::new(&self.opts.prompt, &params.source_lang, &params.target_lang);
        let thread = std::thread::Builder::new()
            .name(format!("{}:llama_ast", params.session))
            .spawn(move || worker(loaded, opts, prompt, jobs_rx, ready_tx))?;
        let worker = crate::Worker::new(jobs_tx, thread);
        ready_rx.recv().map_err(|_| anyhow!("llama_ast worker died during start-up"))??;
        Ok(Box::new(LlamaAstSession { worker }))
    }
}

struct Job {
    audio: Vec<f32>,
    /// Set when the answer is no longer wanted.
    cancel: Arc<AtomicBool>,
    reply: Sender<Reply>,
    /// The warm-up: only its source text is kept, and nothing about it is
    /// worth a warning.
    quiet: bool,
}

enum Reply {
    Partial(AstResult),
    Done(tolmachuk_core::Result<AstResult>),
}

struct LlamaAstSession {
    worker: crate::Worker<Job>,
}

impl AstSession for LlamaAstSession {
    fn translate(
        &mut self,
        audio: &[f32],
        on_partial: &mut dyn FnMut(&AstResult) -> ControlFlow<()>,
    ) -> tolmachuk_core::Result<AstResult> {
        if audio.is_empty() {
            return Ok(AstResult::default());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = crossbeam_channel::unbounded();
        self.worker
            .send(Job { audio: audio.to_vec(), cancel: cancel.clone(), reply: tx, quiet: false })
            .map_err(|_| anyhow!("llama_ast worker stopped"))?;
        for r in rx {
            match r {
                Reply::Partial(p) => {
                    if on_partial(&p).is_break() {
                        cancel.store(true, Ordering::Relaxed);
                        return Ok(p);
                    }
                }
                Reply::Done(res) => return res,
            }
        }
        Err(anyhow!("llama_ast worker stopped mid-utterance"))
    }
}

// ------------------------------------------------------------- worker ----

fn worker(
    loaded: Arc<Loaded>,
    opts: Arc<LlamaAstOptions>,
    mut prompt: Prompt,
    jobs: Receiver<Job>,
    ready: Sender<tolmachuk_core::Result<()>>,
) {
    let mut ctx = match new_context(&loaded, &opts) {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    let mut cached = 0;
    if opts.warm_up {
        // A phrase that comes meanwhile waits in `jobs`.
        let t0 = Instant::now();
        match warm_up(&loaded, &mut ctx, &opts, &prompt, &mut cached) {
            Ok(silence) => {
                tracing::debug!(ms = t0.elapsed().as_millis() as u64, silence, "llama_ast session warmed up");
                prompt.silence = words(&silence);
            }
            Err(e) => tracing::warn!("llama_ast warm-up failed: {e:#}"),
        }
    }
    for job in jobs {
        let res = hear(&loaded, &mut ctx, &opts, &prompt, &mut cached, &job);
        let _ = job.reply.send(Reply::Done(res));
    }
}

/// Hears a short silence and returns the source text of the answer, what
/// this session's model says when there is no speech. The GPU backend sets
/// up its kernels on first use (after a new build or driver that took the
/// first phrase 22-26 s on the Iris Xe), and the instruction is then in the
/// cache for the first phrase.
fn warm_up(
    loaded: &Loaded,
    ctx: &mut LlamaContext<'_>,
    opts: &LlamaAstOptions,
    prompt: &Prompt,
    cached: &mut usize,
) -> tolmachuk_core::Result<String> {
    let opts = LlamaAstOptions { max_tokens: WARM_UP_TOKENS, ..opts.clone() };
    let (reply, _answer) = crossbeam_channel::unbounded();
    let audio = vec![0.0; WARM_UP_AUDIO_MS * loaded.sample_rate as usize / 1000];
    let job = Job { audio, cancel: Arc::new(AtomicBool::new(false)), reply, quiet: true };
    hear(loaded, ctx, &opts, prompt, cached, &job).map(|r| r.source)
}

/// One utterance: evaluate the prompt with its audio, then generate the
/// answer, reporting it as it grows.
///
/// The text before the audio is the same for every utterance of a session,
/// so it stays in the cache, as `llama-server` keeps a common prefix: on the
/// Iris Xe that saves about 0.4 s a phrase. `cached` is its length in
/// positions (0: not in the cache).
fn hear(
    loaded: &Loaded,
    ctx: &mut LlamaContext<'_>,
    opts: &LlamaAstOptions,
    prompt: &Prompt,
    cached: &mut usize,
    job: &Job,
) -> tolmachuk_core::Result<AstResult> {
    let max = MAX_AUDIO_S * loaded.sample_rate as usize;
    let audio = if job.audio.len() > max {
        tracing::warn!(
            seconds = job.audio.len() / loaded.sample_rate as usize,
            "utterance longer than {MAX_AUDIO_S} s: the rest is not heard"
        );
        &job.audio[..max]
    } else {
        &job.audio[..]
    };
    let t0 = Instant::now();
    let bitmap = MtmdBitmap::from_audio_data(audio).map_err(|e| anyhow!("audio for the model: {e}"))?;
    let n_ctx = ctx.n_ctx() as usize;
    let n_batch = opts.batch_size.max(1) as i32;
    let (n_past, tokenized) = {
        let mut mtmd = loaded.mtmd.lock().unwrap_or_else(PoisonError::into_inner);
        // Keep the text before the audio, drop the rest. The sliding-window
        // layers may have dropped its start after a long utterance: then it
        // is evaluated again.
        let kept = *cached > 0
            && ctx.clear_kv_cache_seq(Some(0), Some(*cached as u32), None).unwrap_or(false)
            && ctx.kv_cache_seq_pos_min(0) == 0
            && ctx.kv_cache_seq_pos_max(0) == *cached as i32 - 1;
        if !kept {
            ctx.clear_kv_cache();
            *cached = 0;
            let head = MtmdInputText { text: prompt.head.clone(), add_special: true, parse_special: true };
            let chunks = mtmd.tokenize(head, &[]).map_err(|e| anyhow!("building the prompt: {e}"))?;
            let n = chunks
                .eval_chunks(&mut mtmd, ctx, 0, 0, n_batch, false)
                .map_err(|e| anyhow!("evaluating the prompt: {e}"))?;
            *cached = n.max(0) as usize;
        }
        // mtmd tokenizes the text on each side of the audio on its own, so
        // the two parts give the same tokens as the whole prompt would
        let tail = MtmdInputText { text: prompt.tail.clone(), add_special: false, parse_special: true };
        let chunks = mtmd.tokenize(tail, &[&bitmap]).map_err(|e| anyhow!("building the prompt: {e}"))?;
        let tokenized = Instant::now();
        let n = *cached + chunks.total_positions().max(0) as usize;
        if n + opts.max_tokens > n_ctx {
            bail!("utterance too long for context_size {n_ctx} ({n} prompt positions + max_tokens {})", opts.max_tokens);
        }
        let n_past = chunks
            .eval_chunks(&mut mtmd, ctx, *cached as i32, 0, n_batch, true)
            .map_err(|e| anyhow!("evaluating the prompt: {e}"))?;
        (n_past, tokenized)
    };
    let evaluated = Instant::now();

    let vocab = loaded.model.vocab();
    let mut sampler = LlamaSampler::greedy();
    let mut batch = LlamaBatch::new(1, 1);
    let mut bytes: Vec<u8> = Vec::new();
    let mut shown = AstResult::default();
    let mut started = false; // the model has begun the translation
    let mut logits = -1; // the last prompt position
    let mut generated = 0;
    for pos in (n_past..).take(opts.max_tokens) {
        if job.cancel.load(Ordering::Relaxed) {
            break;
        }
        let tok = sampler.sample(ctx, logits);
        sampler.accept(tok);
        if vocab.is_eog(tok) || Some(tok) == loaded.end_of_turn {
            break;
        }
        generated += 1;
        bytes.extend(vocab.token_to_piece(tok, false, None));
        let now = prompt.read(valid_utf8_prefix(&bytes), false);
        // An answer to no speech is dropped before any of it is passed on:
        // a recited instruction as soon as it shows, the silence answer
        // once the source text is complete.
        let complete = !started && !now.translation.is_empty();
        started |= complete;
        if (now.translation.is_empty() && prompt.recites(&now.source)) || complete {
            if job.quiet {
                break; // the warm-up wants nothing more
            }
            if prompt.recites(&now.source) || prompt.is_silence(&now.source) {
                tracing::debug!(source = now.source, "heard no speech (the model recited its instruction): dropped");
                return Ok(AstResult::default());
            }
        }
        let now = prompt.uncopy(now, false);
        if now != shown {
            if job.reply.send(Reply::Partial(now.clone())).is_err() {
                break; // nobody is listening any more
            }
            shown = now;
        }
        batch.clear();
        batch.add(tok, pos, &[0], true)?;
        ctx.decode(&mut batch).context("decoding")?;
        logits = 0;
    }
    let answer = valid_utf8_prefix(&bytes);
    let result = prompt.read(answer, true);
    let ms = |a: Instant, b: Instant| b.duration_since(a).as_millis();
    let done = Instant::now();
    tracing::debug!(
        positions = n_past,
        cached = *cached,
        tokenize_ms = ms(t0, tokenized),
        prompt_ms = ms(tokenized, evaluated),
        generated,
        generate_ms = ms(evaluated, done),
        "heard an utterance"
    );
    if job.quiet || job.cancel.load(Ordering::Relaxed) {
        // nobody reads this answer
    } else if generated == opts.max_tokens {
        // what was said goes to debug only: the log file must not hold it
        tracing::warn!("answer cut at max_tokens ({})", opts.max_tokens);
        tracing::debug!(answer, "the answer cut at max_tokens");
    } else if result.translation.is_empty() && !answer.trim().is_empty() {
        tracing::warn!("no {:?} in the model's answer: taken as the source text only", prompt.marker);
        tracing::debug!(answer, "the answer without a translation");
    }
    let read = result.translation.clone();
    let result = prompt.uncopy(result, true);
    if result.translation != read && !job.quiet {
        tracing::warn!("the model copied the source text into the translation: cut off");
        tracing::debug!(answer, translation = result.translation, "the answer with a copied source text");
    }
    Ok(result)
}

// ------------------------------------------------------------- prompt ----

/// The prompt for one language pair, and how to read the answer to it.
struct Prompt {
    /// Gemma 4's chat format, in two parts: the user turn up to the audio
    /// (tokenized with BOS), then the media marker where the audio goes and
    /// the rest. Thinking is off: no system turn with `<|think|>`.
    head: String,
    tail: String,
    /// `"{Target}:"`, which starts the translation in the answer.
    marker: String,
    /// The instruction's words, and this session's source text for silence
    /// (from the warm-up), to tell an answer to no speech.
    instruction: Vec<String>,
    silence: Vec<String>,
}

impl Prompt {
    fn new(instruction: &str, source: &Lang, target: &Lang) -> Self {
        let (source, target) = (source.english_name(), target.english_name());
        let instruction = instruction.replace("{source}", source).replace("{target}", target);
        Self {
            head: format!("<|turn>user\n{}", instruction.trim()),
            tail: format!("{}<turn|>\n<|turn>model\n", mtmd_default_marker()),
            marker: format!("{target}:"),
            instruction: words(&instruction),
            silence: Vec::new(),
        }
    }

    fn read(&self, answer: &str, done: bool) -> AstResult {
        read_answer(answer, &self.marker, done)
    }

    /// Whether a source text, complete or not, is the instruction recited:
    /// the model's answer to no speech in its instruction's language (see
    /// the module docs).
    fn recites(&self, source: &str) -> bool {
        let heard = words(source);
        let runs: HashSet<&[String]> = self.instruction.windows(3).collect();
        let repeated = heard.windows(3).filter(|w| runs.contains(w)).count();
        let theirs = heard.iter().filter(|w| self.instruction.contains(w)).count();
        repeated >= ECHO_TRIGRAMS && theirs * 2 >= heard.len()
    }

    /// Whether a complete source text is word for word this session's
    /// answer to its warm-up silence.
    fn is_silence(&self, source: &str) -> bool {
        let heard = words(source);
        !heard.is_empty() && heard == self.silence
    }

    /// The translation with a copy of the source text taken out (see the
    /// module docs). While the answer is not `done`, a translation that may
    /// still turn into a copy is held back: one whose words so far are all
    /// the source text's first words, and a copy not yet followed by the
    /// marker.
    fn uncopy(&self, mut r: AstResult, done: bool) -> AstResult {
        let source = words(&r.source);
        let spans = word_spans(&r.translation);
        // while it streams, its last word may be only half written
        let open = if done || r.translation.ends_with(|c: char| !c.is_alphanumeric()) { usize::MAX } else { spans.len().saturating_sub(1) };
        let same = { spans.iter().zip(&source).enumerate() }
            .take_while(|(i, ((_, w), s))| w == *s || (*i == open && s.starts_with(w.as_str())))
            .count();
        if same == spans.len() {
            // all of it is the source text's start so far
            if !done || same >= COPY_WORDS_ALONE {
                r.translation.clear();
            }
            return r;
        }
        let rest = &r.translation[spans[same.max(1) - 1].0.end..];
        match rest.rfind(&self.marker) {
            Some(i) if same >= COPY_WORDS => r.translation = one_line(&rest[i + self.marker.len()..]),
            _ if same >= COPY_WORDS_ALONE => {
                r.translation = if done {
                    one_line(rest.trim_start_matches(|c: char| !c.is_alphanumeric()))
                } else {
                    String::new() // the marker may follow
                }
            }
            // the marker may follow a word the source text has cut ("inv",
            // copied as "invites")
            _ if !done && same >= COPY_WORDS && spans.len() - same <= 2 => r.translation.clear(),
            _ => {} // a translation that starts like the source
        }
        r
    }

    #[cfg(test)]
    fn is_echo(&self, source: &str) -> bool {
        self.recites(source) || self.is_silence(source)
    }
}

/// Lowercase words, punctuation dropped.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// The words of `words()`, each with where it is in the text.
fn word_spans(text: &str) -> Vec<(std::ops::Range<usize>, String)> {
    let mut spans = Vec::new();
    let mut start = None;
    for (i, c) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
        match (c.is_alphanumeric(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                spans.push((s..i, text[s..i].to_lowercase()));
                start = None;
            }
            _ => {}
        }
    }
    spans
}

/// Splits an answer, `"{source text}\n{marker} {translation}"`, into its two
/// texts, each on one line. While it is `!done` (still being generated), a
/// last line that may be the start of the marker is left out, so a half
/// written marker never shows up in the source text. When it is done and
/// has no marker at the start of a line, the last marker anywhere splits
/// it; with none at all, it is all source text.
fn read_answer(answer: &str, marker: &str, done: bool) -> AstResult {
    let line_starts = std::iter::once(0).chain(answer.match_indices('\n').map(|(i, _)| i + 1));
    let at = { line_starts }
        .find(|&i| answer[i..].starts_with(marker))
        .or_else(|| if done { answer.rfind(marker) } else { None });
    if let Some(i) = at {
        return AstResult { source: one_line(&answer[..i]), translation: one_line(&answer[i + marker.len()..]) };
    }
    let shown = if done {
        answer
    } else {
        let last_line = answer.rfind('\n').map_or(0, |i| i + 1);
        if marker.starts_with(answer[last_line..].trim_start()) {
            &answer[..last_line]
        } else {
            answer
        }
    };
    AstResult { source: one_line(shown), translation: String::new() }
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(source: &str, translation: &str) -> AstResult {
        AstResult { source: source.into(), translation: translation.into() }
    }

    #[test]
    fn an_answer_to_no_speech_is_told_from_speech() {
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("en"), &Lang::from("ru"));
        // what Gemma 4 E2B said to clicks and hiss in an English session
        assert!(p.is_echo(
            "When formatting the answer, first output the transcription in English, then one newline, \
             then output the string 'Russian: ' then the translation in Russian"
        ));
        assert!(p.is_echo("When formatting the answer, first output the transcription in English,"));
        for speech in [
            "When?",
            "I read the translation in Russian.",
            "First, output the results, then format the answer.",
            "Some patients might have contracted the bug in the hospital.",
            "",
        ] {
            assert!(!p.is_echo(speech), "{speech}");
        }

        // a Russian session says only the instruction's first word; its
        // warm-up said the same
        let mut p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("ru"), &Lang::from("en"));
        assert!(!p.is_echo("Когда"), "nothing to compare with before the warm-up");
        p.silence = words("Когда");
        assert!(p.is_echo("Когда"));
        assert!(p.is_echo("когда."));
        assert!(!p.is_echo("Когда он придёт?"));
        assert!(!p.is_echo("Хорошо."));
    }

    #[test]
    fn a_copied_source_text_is_not_passed_on() {
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("en"), &Lang::from("ru"));
        let streamed = |answer: &str| {
            let mut last = AstResult::default();
            for (i, _) in answer.char_indices().skip(1) {
                let now = p.uncopy(read_answer(&answer[..i], "Russian:", false), false);
                assert!(
                    !now.translation.contains("going") && !now.translation.contains("Russian"),
                    "{:?} at {i}",
                    now.translation
                );
                last = now;
            }
            let done = p.uncopy(read_answer(answer, "Russian:", true), true);
            (last, done)
        };
        // from the first live call (the source cut mid-sentence at 15 s)
        let src = "the cake and then you're going to send out invites. Claude was the helper here, \
                   but you still did all the work. In fact, it's going to use the way tools to do";
        let (_, done) = streamed(&format!(
            "{src}\nRussian: {src} Russian: торт, а потом вы будете рассылать приглашения."
        ));
        assert_eq!(done, r(&one_line(src), "торт, а потом вы будете рассылать приглашения."));
        // a word cut in the source, finished in the copy
        let (_, done) = streamed("you're going to send out inv\nRussian: you're going to send out invites Russian: вы разошлёте");
        assert_eq!(done.translation, "вы разошлёте");
        // a copy and nothing more: no translation
        let (_, done) = streamed(&format!("{src}\nRussian: {src}"));
        assert_eq!(done, r(&one_line(src), ""));

        // translations that only start like the source pass on
        let ok = |answer: &str, want: &str| {
            let (last, done) = streamed(answer);
            assert_eq!(done.translation, want, "{answer}");
            assert!(want.starts_with(&last.translation), "{:?}", last.translation);
        };
        ok("Claude Code is great.\nRussian: Claude Code — это здорово.", "Claude Code — это здорово.");
        ok("Claude.\nRussian: Claude.", "Claude.");
        ok("Hello everyone.\nRussian: Всем привет.", "Всем привет.");
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("ru"), &Lang::from("en"));
        let done = p.uncopy(read_answer("Проверка. Раз, два, три.\nEnglish: Check. One, two, three.", "English:", true), true);
        assert_eq!(done.translation, "Check. One, two, three.");
        // Ukrainian and Russian often share their first words
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("uk"), &Lang::from("ru"));
        for (answer, want) in [
            ("Я не знаю, що робити.\nRussian: Я не знаю, что делать.", "Я не знаю, что делать."),
            ("Я не знаю.\nRussian: Я не знаю.", "Я не знаю."),
        ] {
            assert_eq!(p.uncopy(read_answer(answer, "Russian:", true), true).translation, want);
            for (i, _) in answer.char_indices().skip(1) {
                let now = p.uncopy(read_answer(&answer[..i], "Russian:", false), false);
                assert!(want.starts_with(&now.translation), "{:?}", now.translation);
            }
        }
    }

    #[test]
    fn prompt_is_gemma_4_chat_with_the_audio_after_the_text() {
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("uk"), &Lang::from("en"));
        let text = format!("{}{}", p.head, p.tail);
        assert!(text.starts_with("<|turn>user\nTranscribe the following speech segment in Ukrainian, then translate it into English.\n"));
        assert!(text.ends_with("'English: ', then the translation in English.<__media__><turn|>\n<|turn>model\n"), "{text}");
        assert!(p.tail.starts_with("<__media__>"), "the cached part ends where the audio starts");
        assert_eq!(p.marker, "English:");
    }

    #[test]
    fn answer_is_read_as_it_streams() {
        let answer = "Bonjour à tous.\nEnglish: Hello everyone.";
        let mut seen: Vec<AstResult> = Vec::new();
        for (i, _) in answer.char_indices().skip(1) {
            let now = read_answer(&answer[..i], "English:", false);
            assert!(!now.source.contains("Eng") && !now.source.contains(':'), "{:?} at {i}", now.source);
            if seen.last() != Some(&now) {
                seen.push(now);
            }
        }
        assert_eq!(seen.first(), Some(&r("B", "")));
        assert!(seen.contains(&r("Bonjour à tous.", "")));
        assert!(seen.contains(&r("Bonjour à tous.", "Hello")));
        assert_eq!(read_answer(answer, "English:", true), r("Bonjour à tous.", "Hello everyone."));
    }

    #[test]
    fn answer_variants() {
        // the source text over several lines
        assert_eq!(read_answer("Line one\nline two\nRussian: Строка", "Russian:", true), r("Line one line two", "Строка"));
        // no source text
        assert_eq!(read_answer("English: Hi", "English:", false), r("", "Hi"));
        // the marker not at the start of a line: found only once the answer is done
        assert_eq!(read_answer("Bonjour. English: Hello.", "English:", false), r("Bonjour. English: Hello.", ""));
        assert_eq!(read_answer("Bonjour. English: Hello.", "English:", true), r("Bonjour.", "Hello."));
        // no marker at all: source text only
        assert_eq!(read_answer("Bonjour.\nHello.", "English:", true), r("Bonjour. Hello.", ""));
        // a source text that starts like the marker shows once it is not the marker
        assert_eq!(read_answer("E", "English:", false), r("", ""));
        assert_eq!(read_answer("Elle", "English:", false), r("Elle", ""));
        assert_eq!(read_answer("", "English:", true), r("", ""));
    }

    #[test]
    fn options_need_model_and_mmproj() {
        let cfg: EngineConfig = toml::from_str("role='ast'\nkind='llama_ast'\nmodel='m.gguf'").unwrap();
        let err = LlamaAstOptions::from_config("g", &cfg).unwrap_err().to_string();
        assert!(err.contains("missing `mmproj`"), "{err}");
        let cfg: EngineConfig =
            toml::from_str("role='ast'\nkind='llama_ast'\nmodel='m.gguf'\nmmproj='p.gguf'\ngpu_layers=99").unwrap();
        let o = LlamaAstOptions::from_config("g", &cfg).unwrap();
        assert!(o.lazy && o.gpu_layers == 99 && o.max_tokens == 512);
        let err = LlamaAst::load("g", o).err().unwrap().to_string();
        assert!(err.contains("not found"), "{err}");
    }

    // ---------------------------------------------------- real model ----

    /// 16-bit PCM WAV, channels mixed: (sample rate, samples).
    fn read_wav(path: &str) -> (u32, Vec<f32>) {
        let b = std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
        assert!(b.len() > 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE", "{path}: not a WAV file");
        let (mut i, mut rate, mut channels, mut bits) = (12, 0u32, 1usize, 0u16);
        while i + 8 <= b.len() {
            let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
            let body = &b[i + 8..(i + 8 + len).min(b.len())];
            match &b[i..i + 4] {
                b"fmt " => {
                    channels = u16::from_le_bytes([body[2], body[3]]) as usize;
                    rate = u32::from_le_bytes(body[4..8].try_into().unwrap());
                    bits = u16::from_le_bytes([body[14], body[15]]);
                }
                b"data" => {
                    assert_eq!(bits, 16, "{path}: only 16-bit PCM");
                    let s: Vec<f32> = body.chunks_exact(2).map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0).collect();
                    let mixed = s.chunks(channels).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect();
                    return (rate, mixed);
                }
                _ => {}
            }
            i += 8 + len + (len & 1);
        }
        panic!("{path}: no data chunk");
    }

    fn env(key: &str) -> String {
        std::env::var(key).unwrap_or_else(|_| panic!("set {key}"))
    }

    fn real_engine() -> LlamaAst {
        let cfg: EngineConfig = toml::from_str(&format!(
            "role='ast'\nkind='llama_ast'\nmodel='{}'\nmmproj='{}'\ngpu_layers={}\nlazy={}\nwarm_up={}",
            env("TOLMACHUK_TEST_AST_MODEL").replace('\\', "/"),
            env("TOLMACHUK_TEST_AST_MMPROJ").replace('\\', "/"),
            std::env::var("TOLMACHUK_TEST_GPU_LAYERS").unwrap_or_else(|_| "0".into()),
            std::env::var("TOLMACHUK_TEST_AST_LAZY").unwrap_or_else(|_| "true".into()),
            std::env::var("TOLMACHUK_TEST_AST_WARM_UP").unwrap_or_else(|_| "true".into()),
        ))
        .unwrap();
        let t0 = Instant::now();
        let e = LlamaAst::from_config("test", &cfg).unwrap();
        eprintln!("loaded in {:.1} s", t0.elapsed().as_secs_f32());
        e
    }

    fn hear_wav(s: &mut dyn AstSession, wav: &str, rate: u32) -> (AstResult, usize, f32) {
        let (wav_rate, audio) = read_wav(wav);
        assert_eq!(wav_rate, rate, "{wav}: resample it to {rate} Hz");
        let t0 = Instant::now();
        let mut partials = 0;
        let r = s
            .translate(&audio, &mut |_| {
                partials += 1;
                ControlFlow::Continue(())
            })
            .unwrap();
        (r, partials, t0.elapsed().as_secs_f32())
    }

    /// `TOLMACHUK_TEST_AST_MODEL=<model.gguf> TOLMACHUK_TEST_AST_MMPROJ=<mmproj.gguf>
    /// TOLMACHUK_TEST_WAV=<16 kHz speech> TOLMACHUK_TEST_LANG=<its language> [TOLMACHUK_TEST_TARGET=en]
    /// [TOLMACHUK_TEST_GPU_LAYERS=99] [TOLMACHUK_TEST_AST_LAZY=false] cargo test -p tolmachuk-llama real_ast -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_ast_hears_and_translates() {
        let e = real_engine();
        let target = std::env::var("TOLMACHUK_TEST_TARGET").unwrap_or_else(|_| "en".into());
        let mut s = e.start_session(&StreamParams::new("test", env("TOLMACHUK_TEST_LANG").as_str(), target.as_str())).unwrap();
        // As in a call, the session starts before anyone speaks: its warm-up
        // runs meanwhile.
        std::thread::sleep(std::time::Duration::from_secs(3));
        let (r, partials, secs) = hear_wav(s.as_mut(), &env("TOLMACHUK_TEST_WAV"), e.sample_rate());
        eprintln!("{secs:.2} s, {partials} partials\nsource:      {}\ntranslation: {}", r.source, r.translation);
        assert!(!r.source.is_empty() && !r.translation.is_empty());
        let (again, _, secs) = hear_wav(s.as_mut(), &env("TOLMACHUK_TEST_WAV"), e.sample_rate());
        eprintln!("again: {secs:.2} s");
        assert_eq!(again, r, "greedy decoding of the same audio must give the same answer");
    }

    /// The prompt in two parts (the cached text, then the audio and the
    /// rest) gives the same tokens as the whole prompt.
    #[test]
    #[ignore = "needs TOLMACHUK_TEST_AST_MODEL and TOLMACHUK_TEST_AST_MMPROJ"]
    fn real_ast_prompt_parts_tokenize_as_the_whole() {
        use llama_cpp_2::mtmd::MtmdInputChunkType;
        let e = real_engine();
        let p = Prompt::new(DEFAULT_AST_PROMPT, &Lang::from("ru"), &Lang::from("en"));
        let bitmap = MtmdBitmap::from_audio_data(&vec![0.0; 16_000]).unwrap();
        let mtmd = e.loaded.mtmd.lock().unwrap();
        let tokens = |text: String, add_special: bool, media: &[&MtmdBitmap]| {
            let chunks = mtmd.tokenize(MtmdInputText { text, add_special, parse_special: true }, media).unwrap();
            let mut out = Vec::new();
            for i in 0..chunks.len() {
                let c = chunks.get(i).unwrap();
                match c.chunk_type() {
                    MtmdInputChunkType::Text => out.extend(c.text_tokens().unwrap().iter().map(|t| Some(t.0))),
                    _ => out.extend(std::iter::repeat_n(None, c.n_tokens())),
                }
            }
            out
        };
        let whole = tokens(format!("{}{}", p.head, p.tail), true, &[&bitmap]);
        let mut parts = tokens(p.head.clone(), true, &[]);
        parts.extend(tokens(p.tail.clone(), false, &[&bitmap]));
        assert_eq!(parts, whole);
        assert!(whole.len() > 50, "{}", whole.len());
    }

    /// The engine in a session, as the daemon runs it: the VAD cuts the
    /// clip into utterances, the source text grows as a subtitle, and the
    /// translation goes to (stub) TTS in pieces before it is complete. Same
    /// variables as above.
    #[test]
    #[ignore]
    fn real_ast_in_a_session() {
        use tolmachuk_core::event::{Event, EventKind};
        use tolmachuk_core::pipeline::{spawn_session, Processor, SessionSpec};
        use tolmachuk_core::testing::{MemoryInput, MemoryOutput};
        let e = real_engine();
        let rate = e.sample_rate();
        let (wav_rate, mut audio) = read_wav(&env("TOLMACHUK_TEST_WAV"));
        assert_eq!(wav_rate, rate);
        audio.extend(std::iter::repeat_n(0.0, rate as usize)); // silence ends the last utterance
        let target = std::env::var("TOLMACHUK_TEST_TARGET").unwrap_or_else(|_| "en".into());
        let spec = SessionSpec {
            params: StreamParams::new("s", env("TOLMACHUK_TEST_LANG").as_str(), target.as_str()),
            speed: 1.0,
            vad: Default::default(),
            catch_up: Default::default(),
            early_speech: Default::default(),
            processor: Processor::Ast { ast: Arc::new(e), tts: Arc::new(tolmachuk_core::stub::StubTts::new(16_000)) },
            echo: None,
        };
        let output = MemoryOutput::new(16_000);
        let (tx, rx) = crossbeam_channel::unbounded();
        let input = MemoryInput::new(rate, audio, false, "wav");
        spawn_session(spec, Box::new(input), Box::new(output.clone()), tx).unwrap().join().unwrap();
        let ev: Vec<Event> = rx.try_iter().collect();
        for e in &ev {
            match &e.kind {
                EventKind::Translation { is_final: false, .. } => {}
                k => eprintln!("{:>6} ms  {k:?}", e.at_ms),
            }
        }
        let count = |f: &dyn Fn(&EventKind) -> bool| ev.iter().filter(|e| f(&e.kind)).count();
        assert_eq!(count(&|k| matches!(k, EventKind::Error { .. })), 0);
        // (ast_first, ast) per utterance; one heard as no speech has no ast_first
        let mut times: Vec<(Option<u64>, u64)> = Vec::new();
        let mut first = None;
        for e in &ev {
            match &e.kind {
                EventKind::Latency { stage, ms } if stage == "ast_first" => first = Some(*ms),
                EventKind::Latency { stage, ms } if stage == "ast" => times.push((first.take(), *ms)),
                _ => {}
            }
        }
        assert!(times.iter().any(|t| t.0.is_some()), "nothing translated: {times:?}");
        assert!(times.iter().all(|&(f, a)| f.is_none_or(|f| f < a)), "{times:?}");
        assert!(count(&|k| matches!(k, EventKind::Transcript { is_final: false, .. })) >= 2, "no growing source text");
        assert!(count(&|k| matches!(k, EventKind::Speaking { .. })) >= 2, "not spoken in pieces");
        assert!(!output.buffer.lock().is_empty());
        assert!(ev.iter().any(|e| matches!(&e.kind, EventKind::SessionStopped { reason } if reason == "input ended")));
    }

    /// Both directions of a call on one engine at once, as in the daemon:
    /// the same answers as one after the other. Also needs
    /// `TOLMACHUK_TEST_WAV2`, speech in `TOLMACHUK_TEST_TARGET`.
    #[test]
    #[ignore]
    fn real_ast_two_sessions_at_once() {
        let e = real_engine();
        let (lang, target) = (env("TOLMACHUK_TEST_LANG"), std::env::var("TOLMACHUK_TEST_TARGET").unwrap_or_else(|_| "en".into()));
        let (wav_a, wav_b) = (env("TOLMACHUK_TEST_WAV"), env("TOLMACHUK_TEST_WAV2"));
        let mut a = e.start_session(&StreamParams::new("a", lang.as_str(), target.as_str())).unwrap();
        let mut b = e.start_session(&StreamParams::new("b", target.as_str(), lang.as_str())).unwrap();
        let rate = e.sample_rate();
        let t0 = Instant::now();
        let alone = (hear_wav(a.as_mut(), &wav_a, rate).0, hear_wav(b.as_mut(), &wav_b, rate).0);
        let one_by_one = t0.elapsed().as_secs_f32();
        let t0 = Instant::now();
        let together = std::thread::scope(|sc| {
            let ta = sc.spawn(|| hear_wav(a.as_mut(), &wav_a, rate).0);
            let tb = sc.spawn(|| hear_wav(b.as_mut(), &wav_b, rate).0);
            (ta.join().unwrap(), tb.join().unwrap())
        });
        let at_once = t0.elapsed().as_secs_f32();
        eprintln!("one by one {one_by_one:.2} s, at once {at_once:.2} s");
        eprintln!("a: {:?}\nb: {:?}", together.0, together.1);
        assert_eq!(together, alone);
    }
}
