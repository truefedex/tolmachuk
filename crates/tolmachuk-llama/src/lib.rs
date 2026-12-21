//! # tolmachuk-llama
//!
//! Two engines on llama.cpp: `kind = "llama_ast"`, speech straight to
//! translated text with an audio LLM (Gemma 4, see [`ast`]), and the
//! `kind = "llama"` machine-translation engine below, backed by llama.cpp through the
//! [`llama-cpp-2`](https://crates.io/crates/llama-cpp-2) bindings (llama.cpp is
//! compiled from source by `llama-cpp-sys-2`; needs cmake + a C++ compiler +
//! libclang).
//!
//! Design:
//! * The GGUF model is loaded **once** per engine and shared by all sessions.
//! * Each session gets a **worker thread** that owns its own `LlamaContext`
//!   (KV cache). Requests/answers go over channels. This avoids a
//!   self-referential struct (a context borrows the model) and keeps the KV
//!   cache alive between utterances.
//! * **Prefix caching**: consecutive prompts share the system prompt and the
//!   translation history, so only the new tail is evaluated each time. For a
//!   dialog this cuts prompt processing to a few dozen tokens per utterance.
//! * Translation history (last `history` pairs) is sent as previous chat turns,
//!   which keeps terminology and pronouns consistent across utterances.
//!
//! Config keys (all optional except `model`):
//!
//! | key | default | meaning |
//! |-----|---------|---------|
//! | `model` | – | path to the `.gguf` file (`~/` expanded) |
//! | `threads` | physical cores | CPU threads for generation |
//! | `context_size` | 2048 | context window per session |
//! | `batch_size` | 512 | prompt evaluation batch |
//! | `gpu_layers` | 0 | layers offloaded to GPU (needs the `vulkan` or `metal` feature) |
//! | `max_tokens` | 256 | generation limit per utterance |
//! | `prompt_mode` | `"chat"` | `"chat"`: model's chat template; `"raw"`: `prompt` verbatim |
//! | `system_prompt` | see [`DEFAULT_SYSTEM_PROMPT`] | `{source}`/`{target}` placeholders |
//! | `prompt` | see [`DEFAULT_RAW_PROMPT`] | raw mode template: `{source}`, `{target}`, `{text}` |
//!
//! `{source}`/`{target}` are English language names ("Russian"),
//! `{source_code}`/`{target_code}` the codes from the session ("ru").
//! | `history` | 4 | previous (source, translation) pairs kept as context |
//! | `stop` | `[]` | extra stop strings (e.g. `"\n"`) |

use anyhow::{anyhow, bail, Context};
use crossbeam_channel::{bounded, Receiver, Sender};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tolmachuk_core::config::EngineConfig;
use tolmachuk_core::engine::{StreamParams, Translator, TranslatorSession};
use tolmachuk_core::lang::Lang;
use tolmachuk_core::registry::{Params, Registry};

pub mod ast;

/// A session's worker thread and the channel that feeds it jobs. Dropping it
/// closes the channel and waits for the thread: the thread owns a context on
/// the model, and a process that exits while it is still on the GPU aborts in
/// llama.cpp's Metal clean-up (`GGML_ASSERT([rsets->data count] == 0)`).
pub(crate) struct Worker<J> {
    jobs: Option<Sender<J>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl<J> Worker<J> {
    pub(crate) fn new(jobs: Sender<J>, thread: std::thread::JoinHandle<()>) -> Self {
        Self { jobs: Some(jobs), thread: Some(thread) }
    }

    /// Hand a job to the thread; `Err` once it has stopped.
    pub(crate) fn send(&self, job: J) -> Result<(), ()> {
        self.jobs.as_ref().ok_or(())?.send(job).map_err(|_| ())
    }
}

impl<J> Drop for Worker<J> {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

pub const DEFAULT_SYSTEM_PROMPT: &str = "You are a professional simultaneous interpreter. \
Translate the user's message from {source} to {target}. Keep the meaning, tone and names. \
Output only the translation, without quotes or comments.";

pub const DEFAULT_RAW_PROMPT: &str =
    "Translate the following {source} text into {target}.\n\n{source}: {text}\n{target}:";

/// Register `kind = "llama"` for the MT role and `kind = "llama_ast"` for AST.
pub fn register(r: &mut Registry) {
    r.register_mt("llama", |id, cfg| Ok(Arc::new(LlamaTranslator::from_config(id, cfg)?)));
    r.register_ast("llama_ast", |id, cfg| Ok(Arc::new(ast::LlamaAst::from_config(id, cfg)?)));
}

pub(crate) fn backend() -> tolmachuk_core::Result<&'static LlamaBackend> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    BACKEND
        .get_or_init(|| {
            llama_cpp_2::send_logs_to_tracing(llama_cpp_2::LogOptions::default());
            LlamaBackend::init().map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| anyhow!("llama.cpp backend init failed: {e}"))
}

/// The GPUs llama.cpp in this build can run models on (Vulkan, Metal…), as
/// (name, backend, memory bytes, integrated). The CPU is not listed.
pub fn gpu_devices() -> Vec<(String, String, u64, bool)> {
    use llama_cpp_2::LlamaBackendDeviceType as T;
    if backend().is_err() {
        return Vec::new();
    }
    llama_cpp_2::list_llama_ggml_backend_devices()
        .into_iter()
        .filter(|d| matches!(d.device_type, T::Gpu | T::IntegratedGpu))
        .map(|d| {
            let name = if d.description.is_empty() { d.name } else { d.description };
            (name, d.backend, d.memory_total as u64, d.device_type == T::IntegratedGpu)
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum PromptMode {
    Chat,
    Raw,
}

#[derive(Debug, Clone)]
pub struct LlamaMtOptions {
    pub model_path: PathBuf,
    pub threads: i32,
    pub context_size: u32,
    pub batch_size: u32,
    pub gpu_layers: u32,
    pub max_tokens: usize,
    pub prompt_mode: PromptMode,
    pub system_prompt: String,
    pub raw_prompt: String,
    pub history: usize,
    pub stop: Vec<String>,
}

impl LlamaMtOptions {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        let p = Params::new(id, cfg);
        let default_threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4) as i64;
        Ok(Self {
            model_path: p.path("model")?.ok_or_else(|| anyhow!("engine {id:?}: missing `model`"))?,
            threads: p.int("threads", default_threads)? as i32,
            context_size: p.int("context_size", 2048)? as u32,
            batch_size: p.int("batch_size", 512)? as u32,
            gpu_layers: p.int("gpu_layers", 0)? as u32,
            max_tokens: p.int("max_tokens", 256)? as usize,
            prompt_mode: match p.str("prompt_mode")?.unwrap_or("chat") {
                "chat" => PromptMode::Chat,
                "raw" => PromptMode::Raw,
                other => bail!("engine {id:?}: prompt_mode must be \"chat\" or \"raw\", got {other:?}"),
            },
            system_prompt: p.str("system_prompt")?.unwrap_or(DEFAULT_SYSTEM_PROMPT).to_string(),
            raw_prompt: p.str("prompt")?.unwrap_or(DEFAULT_RAW_PROMPT).to_string(),
            history: p.int("history", 4)?.max(0) as usize,
            stop: p.str_list("stop")?,
        })
    }
}

pub struct LlamaTranslator {
    name: String,
    model: Arc<LlamaModel>,
    opts: Arc<LlamaMtOptions>,
}

impl LlamaTranslator {
    pub fn from_config(id: &str, cfg: &EngineConfig) -> tolmachuk_core::Result<Self> {
        Self::load(id, LlamaMtOptions::from_config(id, cfg)?)
    }

    pub fn load(id: &str, opts: LlamaMtOptions) -> tolmachuk_core::Result<Self> {
        if !opts.model_path.exists() {
            bail!(
                "engine {id:?}: model file {} not found (download a GGUF translation model and set `model`)",
                opts.model_path.display()
            );
        }
        let backend = backend()?;
        let params = LlamaModelParams::default().with_n_gpu_layers(opts.gpu_layers);
        let t0 = std::time::Instant::now();
        let model = LlamaModel::load_from_file(backend, &opts.model_path, &params)
            .with_context(|| format!("loading {}", opts.model_path.display()))?;
        tracing::info!(
            engine = id,
            params = model.n_params(),
            ctx_train = model.n_ctx_train(),
            ms = t0.elapsed().as_millis() as u64,
            "llama model loaded"
        );
        Ok(Self { name: format!("llama:{id}"), model: Arc::new(model), opts: Arc::new(opts) })
    }
}

impl Translator for LlamaTranslator {
    fn name(&self) -> &str {
        &self.name
    }

    fn start_session(&self, params: &StreamParams) -> tolmachuk_core::Result<Box<dyn TranslatorSession>> {
        let (req_tx, req_rx) = bounded::<Job>(4);
        let (ready_tx, ready_rx) = bounded::<tolmachuk_core::Result<()>>(1);
        let model = self.model.clone();
        let opts = self.opts.clone();
        let langs = (params.source_lang.clone(), params.target_lang.clone());
        let thread = std::thread::Builder::new()
            .name(format!("{}:llama", params.session))
            .spawn(move || worker(model, opts, langs, req_rx, ready_tx))?;
        let worker = Worker::new(req_tx, thread);
        ready_rx.recv().map_err(|_| anyhow!("llama worker died during start-up"))??;
        Ok(Box::new(LlamaSession { worker }))
    }
}

struct Job {
    text: String,
    reply: Sender<Reply>,
}

enum Reply {
    Partial(String),
    Done(tolmachuk_core::Result<String>),
}

struct LlamaSession {
    worker: Worker<Job>,
}

impl TranslatorSession for LlamaSession {
    fn translate(&mut self, text: &str, on_partial: &mut dyn FnMut(&str)) -> tolmachuk_core::Result<String> {
        let (tx, rx) = crossbeam_channel::unbounded();
        self.worker
            .send(Job { text: text.to_string(), reply: tx })
            .map_err(|_| anyhow!("llama worker stopped"))?;
        for r in rx {
            match r {
                Reply::Partial(p) => on_partial(&p),
                Reply::Done(res) => return res,
            }
        }
        Err(anyhow!("llama worker stopped mid-translation"))
    }
}

// ------------------------------------------------------------- worker ----

fn worker(
    model: Arc<LlamaModel>,
    opts: Arc<LlamaMtOptions>,
    langs: (Lang, Lang),
    jobs: Receiver<Job>,
    ready: Sender<tolmachuk_core::Result<()>>,
) {
    let backend = match backend() {
        Ok(b) => b,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let ctx_params = LlamaContextParams::default()
        .with_n_ctx(NonZeroU32::new(opts.context_size))
        .with_n_batch(opts.batch_size)
        .with_n_threads(opts.threads)
        .with_n_threads_batch(opts.threads);
    let mut ctx = match model.new_context(backend, ctx_params) {
        Ok(c) => c,
        Err(e) => {
            let _ = ready.send(Err(anyhow!("creating llama context: {e}")));
            return;
        }
    };
    let _ = ready.send(Ok(()));

    let builder = PromptBuilder::new(&opts, &langs.0, &langs.1);
    let template = model.chat_template(None).ok();
    let mut history: Vec<(String, String)> = Vec::new();
    let mut cached: Vec<LlamaToken> = Vec::new();

    for job in jobs {
        let res = (|| -> tolmachuk_core::Result<String> {
            let n_ctx = ctx.n_ctx() as usize;
            // Drop the oldest history until prompt + answer fit into the context.
            let mut keep = history.len().min(opts.history);
            let tokens = loop {
                let hist = &history[history.len() - keep..];
                let prompt = builder.build(&model, template.as_ref(), hist, &job.text)?;
                let tokens = model.vocab().tokenize(prompt.as_bytes(), true, true);
                if tokens.len() + opts.max_tokens <= n_ctx || keep == 0 {
                    break tokens;
                }
                keep -= 1;
            };
            if tokens.len() + opts.max_tokens > n_ctx {
                bail!("utterance too long for context_size {n_ctx} ({} prompt tokens)", tokens.len());
            }
            let out = generate(&model, &mut ctx, &mut cached, &tokens, &opts, &mut |partial| {
                let _ = job.reply.send(Reply::Partial(partial.to_string()));
            })?;
            Ok(out)
        })();
        if let Ok(t) = &res {
            history.push((job.text.clone(), t.clone()));
            if history.len() > opts.history.max(1) * 2 {
                history.drain(..history.len() - opts.history);
            }
        }
        let _ = job.reply.send(Reply::Done(res));
    }
}

/// Evaluate `prompt` (reusing the KV cache for the shared prefix) and generate greedily.
fn generate(
    model: &LlamaModel,
    ctx: &mut llama_cpp_2::context::LlamaContext<'_>,
    cached: &mut Vec<LlamaToken>,
    prompt: &[LlamaToken],
    opts: &LlamaMtOptions,
    on_partial: &mut dyn FnMut(&str),
) -> tolmachuk_core::Result<String> {
    // --- prompt (prefix-cached) ---
    let mut common = common_prefix(cached, prompt);
    if common == prompt.len() {
        common -= 1; // we need fresh logits for the last prompt token
    }
    ctx.clear_kv_cache_seq(Some(0), Some(common as u32), None)?;
    cached.truncate(common);

    let n_batch = opts.batch_size.max(1) as usize;
    let mut batch = LlamaBatch::new(n_batch, 1);
    let mut pos = common;
    for chunk in prompt[common..].chunks(n_batch) {
        batch.clear();
        for (i, &tok) in chunk.iter().enumerate() {
            let is_last = pos + i == prompt.len() - 1;
            batch.add(tok, (pos + i) as i32, &[0], is_last)?;
        }
        ctx.decode(&mut batch).context("evaluating prompt")?;
        pos += chunk.len();
    }
    cached.extend_from_slice(&prompt[common..]);

    // --- generation ---
    let vocab = model.vocab();
    let mut sampler = LlamaSampler::greedy();
    let mut bytes: Vec<u8> = Vec::new();
    let mut last_logits = batch.n_tokens() - 1;
    for _ in 0..opts.max_tokens {
        let tok = sampler.sample(ctx, last_logits);
        sampler.accept(tok);
        if vocab.is_eog(tok) {
            break;
        }
        bytes.extend(vocab.token_to_piece(tok, false, None));
        let text = valid_utf8_prefix(&bytes);
        if opts.stop.iter().any(|s| !s.is_empty() && text.contains(s.as_str())) {
            break;
        }
        on_partial(text.trim());

        batch.clear();
        batch.add(tok, pos as i32, &[0], true)?;
        ctx.decode(&mut batch).context("decoding")?;
        cached.push(tok);
        pos += 1;
        last_logits = 0;
    }
    let mut text = valid_utf8_prefix(&bytes).to_string();
    for s in &opts.stop {
        if let Some(i) = text.find(s.as_str()).filter(|_| !s.is_empty()) {
            text.truncate(i);
        }
    }
    Ok(text.trim().to_string())
}

fn common_prefix(a: &[LlamaToken], b: &[LlamaToken]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// Longest valid UTF-8 prefix (a multi-byte character may be split across tokens).
pub(crate) fn valid_utf8_prefix(bytes: &[u8]) -> &str {
    match std::str::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => std::str::from_utf8(&bytes[..e.valid_up_to()]).unwrap_or(""),
    }
}

// ------------------------------------------------------------- prompts ----

/// Builds the prompt text. Separate from the model so it can be unit-tested.
pub struct PromptBuilder {
    mode: PromptMode,
    system: String,
    raw: String,
    source: String,
    target: String,
}

impl PromptBuilder {
    pub fn new(opts: &LlamaMtOptions, source_lang: &Lang, target_lang: &Lang) -> Self {
        let (source, target) = (source_lang.english_name(), target_lang.english_name());
        let fill = |s: &str| {
            s.replace("{source_code}", source_lang.as_str())
                .replace("{target_code}", target_lang.as_str())
                .replace("{source}", source)
                .replace("{target}", target)
        };
        Self {
            mode: opts.prompt_mode.clone(),
            system: fill(&opts.system_prompt),
            raw: fill(&opts.raw_prompt),
            source: source.to_string(),
            target: target.to_string(),
        }
    }

    /// Chat messages: system, then history as user/assistant turns, then the new text.
    pub fn chat_messages(&self, history: &[(String, String)], text: &str) -> Vec<(String, String)> {
        let mut m = vec![("system".to_string(), self.system.clone())];
        for (src, dst) in history {
            m.push(("user".into(), src.clone()));
            m.push(("assistant".into(), dst.clone()));
        }
        m.push(("user".into(), text.to_string()));
        m
    }

    /// Raw mode: history lines are prepended as examples of the same format.
    pub fn raw_prompt(&self, history: &[(String, String)], text: &str) -> String {
        let mut out = String::new();
        for (src, dst) in history {
            out.push_str(&format!("{}: {src}\n{}: {dst}\n", self.source, self.target));
        }
        out.push_str(&self.raw.replace("{text}", text));
        out
    }

    fn build(
        &self,
        model: &LlamaModel,
        template: Option<&llama_cpp_2::model::LlamaChatTemplate>,
        history: &[(String, String)],
        text: &str,
    ) -> tolmachuk_core::Result<String> {
        match (&self.mode, template) {
            (PromptMode::Chat, Some(tmpl)) => {
                let msgs = self
                    .chat_messages(history, text)
                    .into_iter()
                    .map(|(r, c)| LlamaChatMessage::new(r, c))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(model.apply_chat_template(tmpl, &msgs, true)?)
            }
            (PromptMode::Chat, None) => {
                tracing::warn!("model has no chat template, falling back to raw prompt");
                Ok(self.raw_prompt(history, text))
            }
            (PromptMode::Raw, _) => Ok(self.raw_prompt(history, text)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(mode: PromptMode) -> LlamaMtOptions {
        LlamaMtOptions {
            model_path: "/nonexistent.gguf".into(),
            threads: 1,
            context_size: 512,
            batch_size: 64,
            gpu_layers: 0,
            max_tokens: 16,
            prompt_mode: mode,
            system_prompt: DEFAULT_SYSTEM_PROMPT.into(),
            raw_prompt: DEFAULT_RAW_PROMPT.into(),
            history: 2,
            stop: vec![],
        }
    }

    #[test]
    fn raw_prompt_fills_language_codes() {
        let mut o = opts(PromptMode::Raw);
        o.raw_prompt = "Translate the following {source} sentence into {target}:\n{text} <{target_code}>".into();
        let b = PromptBuilder::new(&o, &Lang::from("en"), &Lang::from("ru"));
        assert_eq!(b.raw_prompt(&[], "Hi"), "Translate the following English sentence into Russian:\nHi <ru>");
    }

    #[test]
    fn chat_messages_include_history() {
        let b = PromptBuilder::new(&opts(PromptMode::Chat), &Lang::from("uk"), &Lang::from("en"));
        let m = b.chat_messages(&[("Привіт".into(), "Hi".into())], "Як справи?");
        assert_eq!(m.len(), 4);
        assert!(m[0].1.contains("from Ukrainian to English"));
        assert_eq!(m[2], ("assistant".to_string(), "Hi".to_string()));
        assert_eq!(m[3].1, "Як справи?");
    }

    #[test]
    fn raw_prompt_fills_placeholders() {
        let b = PromptBuilder::new(&opts(PromptMode::Raw), &Lang::from("uk"), &Lang::from("en"));
        let p = b.raw_prompt(&[("Так".into(), "Yes".into())], "Ні");
        assert_eq!(
            p,
            "Ukrainian: Так\nEnglish: Yes\nTranslate the following Ukrainian text into English.\n\nUkrainian: Ні\nEnglish:"
        );
    }

    #[test]
    fn utf8_prefix_handles_split_chars() {
        let s = "Привіт".as_bytes();
        assert_eq!(valid_utf8_prefix(&s[..3]), "П");
        assert_eq!(valid_utf8_prefix(s), "Привіт");
    }

    #[test]
    fn prefix_len() {
        let t = |v: &[i32]| v.iter().map(|&x| LlamaToken(x)).collect::<Vec<_>>();
        assert_eq!(common_prefix(&t(&[1, 2, 3]), &t(&[1, 2, 4, 5])), 2);
        assert_eq!(common_prefix(&t(&[]), &t(&[1])), 0);
    }

    #[test]
    fn missing_model_is_a_clear_error() {
        let err = LlamaTranslator::load("mt", opts(PromptMode::Chat)).err().unwrap().to_string();
        assert!(err.contains("not found"), "{err}");
    }

    /// Real model smoke test: `TOLMACHUK_TEST_GGUF=/path/model.gguf cargo test -p tolmachuk-llama -- --ignored`
    #[test]
    #[ignore]
    fn translate_with_real_model() {
        let path = std::env::var("TOLMACHUK_TEST_GGUF").expect("set TOLMACHUK_TEST_GGUF");
        let mut o = opts(PromptMode::Chat);
        o.model_path = path.into();
        o.context_size = 1024;
        o.max_tokens = 48;
        let t = LlamaTranslator::load("mt", o).unwrap();
        let mut s = t.start_session(&StreamParams::new("test", "uk", "en")).unwrap();
        let out = s.translate("Добрий день, як справи?", &mut |p| eprintln!("… {p}")).unwrap();
        eprintln!("=> {out}");
        assert!(!out.is_empty());
        let out2 = s.translate("Дякую, все добре.", &mut |_| {}).unwrap();
        eprintln!("=> {out2}");
    }
}
