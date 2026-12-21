//! Engine registry: turns `[engines.<id>]` config sections into live engines.
//!
//! This is the open-core seam. The open-source build registers the built-in
//! kinds (`stub`, `llama`, `cloud` client...). A proprietary crate (e.g.
//! `tolmachuk-pro`) can register additional kinds — premium voices, voice
//! cloning, a tuned direct S2S model — without the core knowing about it:
//!
//! ```ignore
//! let mut reg = Registry::with_builtin();
//! tolmachuk_llama::register(&mut reg);
//! tolmachuk_pro::register(&mut reg, &license)?; // closed source, optional
//! ```

use crate::config::{Config, EngineConfig, EngineRole};
use crate::engine::{AsrEngine, AstEngine, S2sEngine, Translator, TtsEngine};
use anyhow::{anyhow, bail, Context};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

type Factory<T> = Box<dyn Fn(&str, &EngineConfig) -> crate::Result<Arc<T>> + Send + Sync>;

#[derive(Clone)]
pub enum EngineHandle {
    Asr(Arc<dyn AsrEngine>),
    Mt(Arc<dyn Translator>),
    Ast(Arc<dyn AstEngine>),
    Tts(Arc<dyn TtsEngine>),
    S2s(Arc<dyn S2sEngine>),
}

#[derive(Default)]
pub struct Registry {
    asr: BTreeMap<String, Factory<dyn AsrEngine>>,
    mt: BTreeMap<String, Factory<dyn Translator>>,
    ast: BTreeMap<String, Factory<dyn AstEngine>>,
    tts: BTreeMap<String, Factory<dyn TtsEngine>>,
    s2s: BTreeMap<String, Factory<dyn S2sEngine>>,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registry with the engines that live in `tolmachuk-core` (the stubs).
    pub fn with_builtin() -> Self {
        let mut r = Self::new();
        crate::stub::register(&mut r);
        r
    }

    pub fn register_asr<F>(&mut self, kind: &str, f: F)
    where
        F: Fn(&str, &EngineConfig) -> crate::Result<Arc<dyn AsrEngine>> + Send + Sync + 'static,
    {
        self.asr.insert(kind.to_string(), Box::new(f));
    }
    pub fn register_mt<F>(&mut self, kind: &str, f: F)
    where
        F: Fn(&str, &EngineConfig) -> crate::Result<Arc<dyn Translator>> + Send + Sync + 'static,
    {
        self.mt.insert(kind.to_string(), Box::new(f));
    }
    pub fn register_ast<F>(&mut self, kind: &str, f: F)
    where
        F: Fn(&str, &EngineConfig) -> crate::Result<Arc<dyn AstEngine>> + Send + Sync + 'static,
    {
        self.ast.insert(kind.to_string(), Box::new(f));
    }
    pub fn register_tts<F>(&mut self, kind: &str, f: F)
    where
        F: Fn(&str, &EngineConfig) -> crate::Result<Arc<dyn TtsEngine>> + Send + Sync + 'static,
    {
        self.tts.insert(kind.to_string(), Box::new(f));
    }
    pub fn register_s2s<F>(&mut self, kind: &str, f: F)
    where
        F: Fn(&str, &EngineConfig) -> crate::Result<Arc<dyn S2sEngine>> + Send + Sync + 'static,
    {
        self.s2s.insert(kind.to_string(), Box::new(f));
    }

    /// Registered kinds for a role (for `tolmachukd engines` and the GUI).
    pub fn kinds(&self, role: EngineRole) -> Vec<String> {
        match role {
            EngineRole::Asr => self.asr.keys().cloned().collect(),
            EngineRole::Mt => self.mt.keys().cloned().collect(),
            EngineRole::Ast => self.ast.keys().cloned().collect(),
            EngineRole::Tts => self.tts.keys().cloned().collect(),
            EngineRole::S2s => self.s2s.keys().cloned().collect(),
        }
    }

    pub fn build(&self, id: &str, cfg: &EngineConfig) -> crate::Result<EngineHandle> {
        let missing = || {
            anyhow!(
                "engine {id:?}: no {} implementation of kind {:?} in this build (available: {:?})",
                cfg.role.as_str(),
                cfg.kind,
                self.kinds(cfg.role)
            )
        };
        let h = match cfg.role {
            EngineRole::Asr => EngineHandle::Asr(self.asr.get(&cfg.kind).ok_or_else(missing)?(id, cfg)?),
            EngineRole::Mt => EngineHandle::Mt(self.mt.get(&cfg.kind).ok_or_else(missing)?(id, cfg)?),
            EngineRole::Ast => EngineHandle::Ast(self.ast.get(&cfg.kind).ok_or_else(missing)?(id, cfg)?),
            EngineRole::Tts => EngineHandle::Tts(self.tts.get(&cfg.kind).ok_or_else(missing)?(id, cfg)?),
            EngineRole::S2s => EngineHandle::S2s(self.s2s.get(&cfg.kind).ok_or_else(missing)?(id, cfg)?),
        };
        Ok(h)
    }
}

/// Loaded engines, by config id.
#[derive(Default, Clone)]
pub struct EngineSet {
    engines: BTreeMap<String, EngineHandle>,
}

impl EngineSet {
    /// Load every engine referenced by an enabled session (each exactly once).
    pub fn load(registry: &Registry, config: &Config) -> crate::Result<Self> {
        let mut set = Self::default();
        for s in config.sessions.iter().filter(|s| s.enabled) {
            for id in s.engine_ids() {
                if set.engines.contains_key(id) {
                    continue;
                }
                let cfg = config.engines.get(id).ok_or_else(|| anyhow!("unknown engine {id:?}"))?;
                tracing::info!(engine = %id, kind = %cfg.kind, role = cfg.role.as_str(), "loading engine");
                let h = registry.build(id, cfg).with_context(|| format!("loading engine {id:?}"))?;
                set.engines.insert(id.clone(), h);
            }
        }
        Ok(set)
    }

    pub fn insert(&mut self, id: impl Into<String>, h: EngineHandle) {
        self.engines.insert(id.into(), h);
    }

    pub fn contains(&self, id: &str) -> bool {
        self.engines.contains_key(id)
    }

    pub fn asr(&self, id: &str) -> crate::Result<Arc<dyn AsrEngine>> {
        match self.engines.get(id) {
            Some(EngineHandle::Asr(e)) => Ok(e.clone()),
            _ => bail!("ASR engine {id:?} not loaded"),
        }
    }
    pub fn mt(&self, id: &str) -> crate::Result<Arc<dyn Translator>> {
        match self.engines.get(id) {
            Some(EngineHandle::Mt(e)) => Ok(e.clone()),
            _ => bail!("MT engine {id:?} not loaded"),
        }
    }
    pub fn ast(&self, id: &str) -> crate::Result<Arc<dyn AstEngine>> {
        match self.engines.get(id) {
            Some(EngineHandle::Ast(e)) => Ok(e.clone()),
            _ => bail!("AST engine {id:?} not loaded"),
        }
    }
    pub fn tts(&self, id: &str) -> crate::Result<Arc<dyn TtsEngine>> {
        match self.engines.get(id) {
            Some(EngineHandle::Tts(e)) => Ok(e.clone()),
            _ => bail!("TTS engine {id:?} not loaded"),
        }
    }
    pub fn s2s(&self, id: &str) -> crate::Result<Arc<dyn S2sEngine>> {
        match self.engines.get(id) {
            Some(EngineHandle::S2s(e)) => Ok(e.clone()),
            _ => bail!("S2S engine {id:?} not loaded"),
        }
    }
}

/// Typed access to the free-form `params` of an engine section.
pub struct Params<'a> {
    id: &'a str,
    table: &'a toml::Table,
}

impl<'a> Params<'a> {
    pub fn new(id: &'a str, cfg: &'a EngineConfig) -> Self {
        Self { id, table: &cfg.params }
    }
    pub fn str(&self, key: &str) -> crate::Result<Option<&'a str>> {
        match self.table.get(key) {
            None => Ok(None),
            Some(toml::Value::String(s)) => Ok(Some(s.as_str())),
            Some(v) => bail!("engine {:?}: `{key}` must be a string, got {}", self.id, v.type_str()),
        }
    }
    pub fn required_str(&self, key: &str) -> crate::Result<&'a str> {
        self.str(key)?.ok_or_else(|| anyhow!("engine {:?}: missing `{key}`", self.id))
    }
    pub fn int(&self, key: &str, default: i64) -> crate::Result<i64> {
        match self.table.get(key) {
            None => Ok(default),
            Some(toml::Value::Integer(i)) => Ok(*i),
            Some(v) => bail!("engine {:?}: `{key}` must be an integer, got {}", self.id, v.type_str()),
        }
    }
    pub fn float(&self, key: &str, default: f64) -> crate::Result<f64> {
        match self.table.get(key) {
            None => Ok(default),
            Some(toml::Value::Float(f)) => Ok(*f),
            Some(toml::Value::Integer(i)) => Ok(*i as f64),
            Some(v) => bail!("engine {:?}: `{key}` must be a number, got {}", self.id, v.type_str()),
        }
    }
    pub fn bool(&self, key: &str, default: bool) -> crate::Result<bool> {
        match self.table.get(key) {
            None => Ok(default),
            Some(toml::Value::Boolean(b)) => Ok(*b),
            Some(v) => bail!("engine {:?}: `{key}` must be true/false, got {}", self.id, v.type_str()),
        }
    }
    pub fn str_list(&self, key: &str) -> crate::Result<Vec<String>> {
        match self.table.get(key) {
            None => Ok(Vec::new()),
            Some(toml::Value::Array(a)) => a
                .iter()
                .map(|v| {
                    v.as_str()
                        .map(str::to_string)
                        .ok_or_else(|| anyhow!("engine {:?}: `{key}` must contain strings", self.id))
                })
                .collect(),
            Some(v) => bail!("engine {:?}: `{key}` must be a list, got {}", self.id, v.type_str()),
        }
    }
    /// A path with `~/` expanded.
    pub fn path(&self, key: &str) -> crate::Result<Option<PathBuf>> {
        Ok(self.str(key)?.map(expand_tilde))
    }
}

pub fn expand_tilde(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest);
        }
    }
    PathBuf::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_stub_engines_and_reports_missing_kinds() {
        let reg = Registry::with_builtin();
        let cfg = Config::example();
        // the example's sessions only reference stub engines
        let set = EngineSet::load(&reg, &cfg).unwrap();
        assert!(set.asr("asr_stub").is_ok());
        assert!(set.mt("mt_stub").is_ok());
        assert!(set.mt("asr_stub").is_err());

        let ast: EngineConfig = toml::from_str("role='ast'\nkind='stub'").unwrap();
        let mut set = set;
        set.insert("ast", reg.build("ast", &ast).unwrap());
        assert!(set.ast("ast").is_ok());
        assert!(set.tts("ast").is_err());
        assert!(reg.kinds(EngineRole::Ast).contains(&"stub".to_string()));

        let err = reg.build("mt_llama", &cfg.engines["mt_llama"]).err().unwrap();
        assert!(err.to_string().contains("no mt implementation of kind \"llama\""), "{err}");
    }

    #[test]
    fn params() {
        let cfg: EngineConfig =
            toml::from_str("role='mt'\nkind='x'\nthreads=4\nmodel='~/m.gguf'\nscript=['a','b']").unwrap();
        let p = Params::new("e", &cfg);
        assert_eq!(p.int("threads", 1).unwrap(), 4);
        assert_eq!(p.float("threads", 1.0).unwrap(), 4.0);
        assert_eq!(p.str_list("script").unwrap(), vec!["a", "b"]);
        assert!(p.required_str("nope").is_err());
        assert!(p.int("model", 0).is_err());
        assert!(!p.path("model").unwrap().unwrap().starts_with("~"));
    }
}
