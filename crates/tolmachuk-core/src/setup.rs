//! The simple app's settings (languages, directions, devices, packages) →
//! a daemon [`Config`], and back.
//!
//! [`generate`] owns which sessions exist (`me-to-them`, `them-to-me`),
//! their names, directions, languages, endpoints and engine references, and
//! the engines it builds from catalogue packages: the template keys,
//! `package` and `threads`. Everything else comes from the previous config:
//! `[general]`, each session's VAD, catch-up, early speech, speed and voice,
//! other engine keys, and engines it did not create. So tuning done in
//! `tolmachuk-gui` survives a change of language. [`read_back`] recovers the
//! settings from a config, or says it cannot.

use crate::catalog::language_problems;
use crate::config::{Chain, Config, Endpoint, EngineConfig, EngineRole, SessionConfig};
use crate::lang::Lang;
use crate::models::{Catalogue, ChainPlan, Direction, Directions, Package, RecommendOptions, PACKAGE_KEY};
use crate::vad::VadConfig;
use anyhow::{anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Session names.
pub const OUTGOING_SESSION: &str = "me-to-them";
pub const INCOMING_SESSION: &str = "them-to-me";
/// The virtual devices, as in `config/models.example.toml` (the PipeWire
/// node names; Windows and macOS use their own devices).
pub const VIRTUAL_MIC_NAME: &str = "tolmachuk_mic";
pub const VIRTUAL_MIC_DESCRIPTION: &str = "Tolmachuk Mic (translated)";
pub const VIRTUAL_SPEAKER_NAME: &str = "tolmachuk_call";
pub const VIRTUAL_SPEAKER_DESCRIPTION: &str = "Tolmachuk Call Audio";

pub fn session_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Outgoing => OUTGOING_SESSION,
        Direction::Incoming => INCOMING_SESSION,
    }
}

/// Where one direction listens and where it speaks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Route {
    pub listen: Endpoint,
    pub speak: Endpoint,
}

impl Route {
    /// My microphone → the virtual mic the call app records.
    pub fn outgoing_default() -> Self {
        Route {
            listen: Endpoint::Default,
            speak: Endpoint::VirtualMic {
                name: VIRTUAL_MIC_NAME.into(),
                description: Some(VIRTUAL_MIC_DESCRIPTION.into()),
                device: None,
            },
        }
    }
    /// The virtual speaker the call app plays into → my headphones.
    pub fn incoming_default() -> Self {
        Route {
            listen: Endpoint::VirtualSpeaker {
                name: VIRTUAL_SPEAKER_NAME.into(),
                description: Some(VIRTUAL_SPEAKER_DESCRIPTION.into()),
                device: None,
            },
            speak: Endpoint::Default,
        }
    }
    pub fn default_for(direction: Direction) -> Self {
        match direction {
            Direction::Outgoing => Self::outgoing_default(),
            Direction::Incoming => Self::incoming_default(),
        }
    }
}

/// What the simple app's Settings hold.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppSettings {
    pub my_language: Lang,
    pub their_language: Lang,
    pub directions: Directions,
    pub outgoing: Route,
    pub incoming: Route,
    /// The engines of each direction, as package ids; `None` = what
    /// [`Catalogue::recommend`] picks with default options.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packages: Option<Vec<ChainPlan>>,
    /// Echo cancellation (`[sessions.echo] cancel`, written to every
    /// session; it acts where a microphone hears speakers). Settings saved
    /// before it existed load with it on.
    #[serde(default = "yes")]
    pub echo_cancel: bool,
}

fn yes() -> bool {
    true
}

impl AppSettings {
    pub fn new(mine: Lang, theirs: Lang, directions: Directions) -> Self {
        AppSettings {
            my_language: mine,
            their_language: theirs,
            directions,
            outgoing: Route::outgoing_default(),
            incoming: Route::incoming_default(),
            packages: None,
            echo_cancel: true,
        }
    }

    pub fn route(&self, direction: Direction) -> &Route {
        match direction {
            Direction::Outgoing => &self.outgoing,
            Direction::Incoming => &self.incoming,
        }
    }

    /// The engines of each direction: the chosen ones (checked against the
    /// languages and the catalogue), else the recommended ones.
    pub fn chains(&self, cat: &Catalogue) -> crate::Result<Vec<ChainPlan>> {
        let routes = self.directions.routes(&self.my_language, &self.their_language);
        let Some(chosen) = &self.packages else {
            let set = cat.recommend(&self.my_language, &self.their_language, self.directions, &RecommendOptions::OFFERED)?;
            return Ok(set.chains);
        };
        if chosen.len() != routes.len() {
            bail!("the chosen packages are for {} direction(s), the settings have {}", chosen.len(), routes.len());
        }
        for (c, (direction, source, target)) in chosen.iter().zip(&routes) {
            if c.direction != *direction || c.source != *source || c.target != *target {
                bail!("the chosen packages translate {} → {}, the settings {source} → {target}", c.source, c.target);
            }
            let pkg = |id: &Option<String>, role: EngineRole| -> crate::Result<Option<&Package>> {
                let Some(id) = id else { return Ok(None) };
                match cat.get(id) {
                    Some(p) if p.role == role => Ok(Some(p)),
                    Some(p) => bail!("package {id} is {}, not {}", p.role.as_str(), role.as_str()),
                    None => bail!("no package {id:?} in the catalogue"),
                }
            };
            let translator = match (pkg(&c.ast, EngineRole::Ast)?, pkg(&c.tts, EngineRole::Tts)?, pkg(&c.s2s, EngineRole::S2s)?) {
                (Some(ast), Some(tts), None) => {
                    if !tts.speaks_lang(target) {
                        bail!("{} does not speak {}", tts.id, target.english_name());
                    }
                    ast
                }
                (None, None, Some(s2s)) => s2s,
                _ => bail!("a direction needs ast and tts packages, or one s2s package"),
            };
            if !translator.translates(source, target, true) {
                bail!("{} does not translate {} → {}", translator.id, source.english_name(), target.english_name());
            }
        }
        Ok(chosen.clone())
    }
}

/// What [`generate`] needs to know about this computer.
pub struct Machine<'a> {
    /// The folder a package is (or will be) installed in. `tolmachukd setup`
    /// asks the installer, so packages found in the script's folder are used
    /// there.
    pub dir_of: &'a dyn Fn(&Package) -> PathBuf,
    /// CPU threads to share among the engines.
    pub cores: usize,
}

/// The comment at the top of a config written by `tolmachukd setup` or the
/// simple app.
pub const CONFIG_HEADER: &str = "\
# Written by `tolmachukd setup` (and the simple app's Settings).
# Run it again to change languages: it keeps the tuning in this file (VAD,
# catch_up, early_speech, speed, voice, extra engine keys, [general]) and
# rewrites the sessions' languages, devices and engines.
";

/// A generated config as written to disk: [`CONFIG_HEADER`], then the TOML.
pub fn config_text(cfg: &Config) -> crate::Result<String> {
    Ok(format!("{CONFIG_HEADER}\n{}", cfg.to_toml_string()?))
}

/// Where a config replaced by "Reset to automatic setup" (`--force`) is kept.
pub fn backup_path(path: &std::path::Path) -> PathBuf {
    PathBuf::from(format!("{}.bak", path.display()))
}

/// A fresh session's VAD for a chain. `ast` hears each phrase on its own, so
/// it gets longer phrases than the cascade's default: these values, from A5
/// in docs/ast-plan.md, are also `config/models.example.toml`'s.
pub fn default_vad(chain: Chain) -> VadConfig {
    match chain {
        Chain::Ast => VadConfig {
            hangover_ms: 450,
            split_after_ms: 8_000,
            split_pause_ms: 300,
            max_utterance_ms: 15_000,
            ..VadConfig::default()
        },
        Chain::Cascade | Chain::Direct => VadConfig::default(),
    }
}

const THREADS: &str = "threads";

/// The config for `s`. `previous` is the config being replaced: what the
/// generator does not own is kept from it.
pub fn generate(s: &AppSettings, cat: &Catalogue, m: &Machine, previous: Option<&Config>) -> crate::Result<Config> {
    let chains = s.chains(cat)?;
    let pkg = |id: &str| cat.get(id).ok_or_else(|| anyhow!("no package {id:?} in the catalogue"));

    // Engine ids as in the example config: "ast" (or "s2s") for the
    // translator, "tts_<language>" for a voice; a package id only if two
    // translators of one role are in use.
    let translators: Vec<&str> = chains.iter().filter_map(|c| c.ast.as_deref().or(c.s2s.as_deref())).collect();
    let translator_id = |p: &Package| {
        let same_role = translators.iter().filter(|t| cat.get(t).is_some_and(|q| q.role == p.role)).count();
        let distinct = translators.iter().filter(|t| **t != p.id && cat.get(t).is_some_and(|q| q.role == p.role)).count();
        if same_role > 0 && distinct > 0 {
            p.id.clone()
        } else {
            p.role.as_str().to_string()
        }
    };
    let voice_id = |target: &Lang| format!("tts_{}", target.as_str().to_ascii_lowercase());

    // Threads: the voices get their templates' values (measured in A5) as
    // long as they fit in two thirds of the cores, else the largest gives
    // way first; the translator, which mostly waits on the GPU, gets the rest.
    let voices: Vec<(&Package, String)> = {
        let mut v: Vec<(&Package, String)> = Vec::new();
        for c in &chains {
            if let Some(t) = &c.tts {
                let id = voice_id(&c.target);
                if !v.iter().any(|(_, i)| *i == id) {
                    v.push((pkg(t)?, id));
                }
            }
        }
        v
    };
    let cores = m.cores.max(1);
    let budget = (cores * 2 / 3).max(voices.len());
    let mut voice_threads: Vec<usize> = voices
        .iter()
        .map(|(p, _)| p.engine.get(THREADS).and_then(|v| v.as_integer()).map_or(2, |t| t.max(1) as usize))
        .collect();
    while voice_threads.iter().sum::<usize>() > budget {
        let largest = (0..voice_threads.len()).max_by_key(|&i| (voice_threads[i], usize::MAX - i)).expect("voices");
        voice_threads[largest] -= 1;
    }
    let voice_total: usize = voice_threads.iter().sum();
    let voice_threads = |id: &str| voices.iter().position(|(_, i)| i == id).map_or(1, |i| voice_threads[i]);
    let translator_threads = cores.saturating_sub(voice_total).max(1);

    let prev_engine = |id: &str| previous.and_then(|p| p.engines.get(id));
    let mut engines: BTreeMap<String, EngineConfig> = BTreeMap::new();
    let mut add = |id: String, p: &Package, threads: Option<usize>| {
        let mut e = p.engine_config(&(m.dir_of)(p));
        if let Some(t) = threads {
            e.params.insert(THREADS.into(), toml::Value::Integer(t as i64));
        }
        if let Some(old) = prev_engine(&id).filter(|o| o.role == e.role && o.kind == e.kind && package_of(o) == Some(&p.id)) {
            for (k, v) in &old.params {
                if !e.params.contains_key(k) {
                    e.params.insert(k.clone(), v.clone());
                }
            }
        }
        engines.insert(id, e);
    };
    let mut ids: Vec<(Option<String>, Option<String>, Option<String>)> = Vec::new();
    for c in &chains {
        let mut ast = None;
        let mut s2s = None;
        if let Some(t) = c.ast.as_deref().or(c.s2s.as_deref()) {
            let p = pkg(t)?;
            let id = translator_id(p);
            let threads = (p.role == EngineRole::Ast || p.engine.contains_key(THREADS)).then_some(translator_threads);
            add(id.clone(), p, threads);
            if p.role == EngineRole::Ast {
                ast = Some(id);
            } else {
                s2s = Some(id);
            }
        }
        let tts = match &c.tts {
            Some(t) => {
                let p = pkg(t)?;
                let id = voice_id(&c.target);
                add(id.clone(), p, Some(voice_threads(&id)));
                Some(id)
            }
            None => None,
        };
        ids.push((ast, tts, s2s));
    }
    // engines someone else added stay (unused ones are not loaded); ours
    // that are no longer used go
    if let Some(prev) = previous {
        for (id, e) in &prev.engines {
            if package_of(e).is_none() && !engines.contains_key(id) {
                engines.insert(id.clone(), e.clone());
            }
        }
    }

    let mut sessions = Vec::new();
    for (c, (ast, tts, s2s)) in chains.iter().zip(ids) {
        let name = session_name(c.direction);
        let chain = if s2s.is_some() { Chain::Direct } else { Chain::Ast };
        let old = previous.and_then(|p| {
            p.sessions.iter().find(|x| x.direction == Some(c.direction)).or_else(|| {
                p.sessions.iter().find(|x| x.direction.is_none() && x.name == name)
            })
        });
        let mut session = match old {
            Some(o) => o.clone(),
            None => SessionConfig { vad: default_vad(chain), ..SessionConfig::default() },
        };
        // a voice name belongs to the voice model it was chosen for
        let same_voice = old.is_some_and(|o| {
            let old_voice = o.tts.as_deref().and_then(|id| previous?.engines.get(id)).and_then(package_of);
            old_voice.is_some() && old_voice == c.tts.as_ref()
        });
        if !same_voice {
            session.voice = None;
        }
        let route = s.route(c.direction);
        session.name = name.into();
        session.enabled = true;
        session.direction = Some(c.direction);
        session.source_lang = c.source.clone();
        session.target_lang = c.target.clone();
        session.input = route.listen.clone();
        session.output = route.speak.clone();
        session.asr = None;
        session.mt = None;
        session.ast = ast;
        session.tts = tts;
        session.s2s = s2s;
        session.echo.cancel = s.echo_cancel;
        sessions.push(session);
    }

    let cfg = Config { general: previous.map(|p| p.general.clone()).unwrap_or_default(), engines, sessions };
    cfg.validate()?;
    if let Some(problem) = language_problems(&cfg).first() {
        bail!("session {}: {problem}", problem.session);
    }
    Ok(cfg)
}

fn package_of(e: &EngineConfig) -> Option<&String> {
    match e.params.get(PACKAGE_KEY) {
        Some(toml::Value::String(s)) => Some(s),
        _ => None,
    }
}

/// The settings `cfg` was generated from, or `None` if it is not a config
/// [`generate`] can write (say, three sessions, a cascade, a disabled
/// session, an engine that names no catalogue package). Directions come from
/// the sessions that exist; the route of a missing direction is the
/// default. `packages` is `None` when they are what is recommended now.
pub fn read_back(cfg: &Config, cat: &Catalogue) -> Option<AppSettings> {
    if cfg.sessions.is_empty() || cfg.sessions.len() > 2 {
        return None;
    }
    let mut found: [Option<(ChainPlan, Route)>; 2] = [None, None];
    for s in &cfg.sessions {
        let by_name = match s.name.as_str() {
            OUTGOING_SESSION => Some(Direction::Outgoing),
            INCOMING_SESSION => Some(Direction::Incoming),
            _ => None,
        };
        let direction = s.direction.or(by_name)?;
        if !s.enabled || s.name != session_name(direction) || s.asr.is_some() || s.mt.is_some() {
            return None;
        }
        let package = |id: &Option<String>, role: EngineRole| -> Option<Option<String>> {
            let Some(id) = id else { return Some(None) };
            let e = cfg.engines.get(id)?;
            let p = cat.get(package_of(e)?)?;
            (e.role == role && p.role == role && e.kind == p.kind).then(|| Some(p.id.clone()))
        };
        let plan = ChainPlan {
            direction,
            source: s.source_lang.clone(),
            target: s.target_lang.clone(),
            ast: package(&s.ast, EngineRole::Ast)?,
            tts: package(&s.tts, EngineRole::Tts)?,
            s2s: package(&s.s2s, EngineRole::S2s)?,
        };
        let slot = &mut found[direction as usize];
        if slot.is_some() {
            return None;
        }
        *slot = Some((plan, Route { listen: s.input.clone(), speak: s.output.clone() }));
    }
    let [out, inc] = found;
    let (mine, theirs) = match (&out, &inc) {
        (Some((o, _)), Some((i, _))) => {
            if o.source != i.target || o.target != i.source {
                return None;
            }
            (o.source.clone(), o.target.clone())
        }
        (Some((o, _)), None) => (o.source.clone(), o.target.clone()),
        (None, Some((i, _))) => (i.target.clone(), i.source.clone()),
        (None, None) => return None,
    };
    let directions = match (&out, &inc) {
        (Some(_), Some(_)) => Directions::Both,
        (Some(_), None) => Directions::MineOnly,
        _ => Directions::TheirsOnly,
    };
    let mut chains = Vec::new();
    let mut routes = [Route::outgoing_default(), Route::incoming_default()];
    for (i, f) in [out, inc].into_iter().enumerate() {
        if let Some((plan, route)) = f {
            chains.push(plan);
            routes[i] = route;
        }
    }
    let [outgoing, incoming] = routes;
    // written to every session; the one that hears a microphone tells
    let echo_cancel = cfg.sessions.iter().find(|s| s.listens_to_microphone()).or(cfg.sessions.first()).is_none_or(|s| s.echo.cancel);
    let mut s = AppSettings {
        my_language: mine,
        their_language: theirs,
        directions,
        outgoing,
        incoming,
        packages: Some(chains),
        echo_cancel,
    };
    // the generator must be able to write it
    let chosen = s.chains(cat).ok()?;
    let recommended = cat.recommend(&s.my_language, &s.their_language, directions, &RecommendOptions::OFFERED).ok();
    if recommended.is_some_and(|r| r.chains == chosen) {
        s.packages = None;
    }
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CatchUpConfig;
    use std::path::Path;

    fn cat() -> &'static Catalogue {
        Catalogue::builtin()
    }
    fn dir_of(p: &Package) -> PathBuf {
        Path::new("/m").join(&p.install_dir)
    }
    fn machine() -> Machine<'static> {
        Machine { dir_of: &dir_of, cores: 12 }
    }
    fn settings(mine: &str, theirs: &str, d: Directions) -> AppSettings {
        AppSettings::new(Lang::new(mine), Lang::new(theirs), d)
    }

    /// Every pair and choice of directions the catalogue offers.
    fn all_settings() -> Vec<AppSettings> {
        let opts = RecommendOptions::default();
        let mut v = Vec::new();
        for mine in cat().my_languages(&opts) {
            for theirs in cat().partners(&mine, Directions::Both, &opts).into_iter().chain(
                cat().partners(&mine, Directions::MineOnly, &opts).into_iter().chain(cat().partners(&mine, Directions::TheirsOnly, &opts)),
            ) {
                for d in cat().directions_for(&mine, &theirs, &opts) {
                    let s = AppSettings::new(mine.clone(), theirs.clone(), d);
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
            }
        }
        v
    }

    #[test]
    fn every_offered_setup_is_valid_and_reads_back() {
        let all = all_settings();
        assert!(all.len() >= 6, "{}", all.len());
        for s in &all {
            let cfg = generate(s, cat(), &machine(), None).unwrap_or_else(|e| panic!("{s:?}: {e:#}"));
            assert!(language_problems(&cfg).is_empty());
            assert_eq!(cfg.sessions.len(), s.directions.routes(&s.my_language, &s.their_language).len());
            for e in cfg.engines.values() {
                assert!(package_of(e).is_some());
            }
            assert_eq!(read_back(&cfg, cat()).as_ref(), Some(s), "{}", cfg.to_toml_string().unwrap());
            // and the same config again, from itself
            assert_eq!(generate(s, cat(), &machine(), Some(&cfg)).unwrap(), cfg);
            assert_eq!(generate(s, cat(), &machine(), None).unwrap(), cfg);
        }
    }

    #[test]
    fn ru_en_looks_like_the_example_config() {
        let cfg = generate(&settings("ru", "en", Directions::Both), cat(), &machine(), None).unwrap();
        assert_eq!(cfg.engines.keys().collect::<Vec<_>>(), ["ast", "tts_en", "tts_ru"]);
        let ast = &cfg.engines["ast"];
        let model = ast.params["model"].as_str().unwrap();
        assert!(Path::new(model).is_absolute() || model.starts_with('/'), "{model}");
        assert!(model.contains("gemma-4-E2B"), "{model}");
        assert_eq!(ast.params["package"].as_str(), Some("ast-gemma-4-e2b"));
        // 12 cores: the voices as in A5 (Kokoro 4, Piper 2), Gemma the rest
        assert_eq!(cfg.engines["tts_en"].params["threads"].as_integer(), Some(4));
        assert_eq!(cfg.engines["tts_ru"].params["threads"].as_integer(), Some(2));
        assert_eq!(ast.params["threads"].as_integer(), Some(6));
        // 8 cores (a base Apple M chip): Kokoro gives way first
        let m8 = Machine { dir_of: &dir_of, cores: 8 };
        let cfg8 = generate(&settings("ru", "en", Directions::Both), cat(), &m8, None).unwrap();
        let t = |id: &str| cfg8.engines[id].params["threads"].as_integer().unwrap();
        assert_eq!((t("tts_en"), t("tts_ru"), t("ast")), (3, 2, 3));

        let [out, inc] = &cfg.sessions[..] else { panic!() };
        assert_eq!((out.name.as_str(), out.direction), (OUTGOING_SESSION, Some(Direction::Outgoing)));
        assert_eq!((out.source_lang.as_str(), out.target_lang.as_str()), ("ru", "en"));
        assert_eq!((out.ast.as_deref(), out.tts.as_deref()), (Some("ast"), Some("tts_en")));
        assert_eq!(out.input, Endpoint::Default);
        assert!(matches!(&out.output, Endpoint::VirtualMic { name, .. } if name == "tolmachuk_mic"));
        assert_eq!((inc.name.as_str(), inc.tts.as_deref()), (INCOMING_SESSION, Some("tts_ru")));
        assert!(matches!(&inc.input, Endpoint::VirtualSpeaker { name, .. } if name == "tolmachuk_call"));
        assert_eq!(out.vad, default_vad(Chain::Ast));
        assert_eq!((out.vad.split_after_ms, out.vad.max_utterance_ms), (8_000, 15_000));

        // the example config's sessions, as the hand-written file has them
        let example = Config::from_toml_str(include_str!("../../../config/models.example.toml")).unwrap();
        for (g, e) in cfg.sessions.iter().zip(&example.sessions) {
            assert_eq!((&g.name, &g.input, &g.output, &g.vad), (&e.name, &e.input, &e.output, &e.vad));
        }
    }

    #[test]
    fn few_cores_still_give_every_engine_one() {
        let m = Machine { dir_of: &dir_of, cores: 2 };
        let cfg = generate(&settings("ru", "en", Directions::Both), cat(), &m, None).unwrap();
        for e in cfg.engines.values() {
            assert_eq!(e.params["threads"].as_integer(), Some(1));
        }
    }

    #[test]
    fn one_direction_gets_one_session_and_only_its_engines() {
        let cfg = generate(&settings("ru", "en", Directions::TheirsOnly), cat(), &machine(), None).unwrap();
        assert_eq!(cfg.sessions.len(), 1);
        assert_eq!(cfg.sessions[0].name, INCOMING_SESSION);
        assert_eq!(cfg.engines.keys().collect::<Vec<_>>(), ["ast", "tts_ru"]);
        // one voice: it may have more threads
        assert_eq!(cfg.engines["tts_ru"].params["threads"].as_integer(), Some(2));
    }

    #[test]
    fn tuning_survives_a_change_of_language() {
        let first = generate(&settings("ru", "en", Directions::Both), cat(), &machine(), None).unwrap();
        let mut tuned = first.clone();
        tuned.general.log_level = "tolmachuk=debug".into();
        let out = &mut tuned.sessions[0];
        out.vad.hangover_ms = 600;
        out.speed = 1.2;
        out.catch_up = CatchUpConfig { max_speedup: 2.0, ..Default::default() };
        out.early_speech.max_words = 20;
        out.voice = Some("af_heart".into());
        tuned.sessions[1].voice = Some("irina".into());
        tuned.engines.get_mut("ast").unwrap().params.insert("max_tokens".into(), toml::Value::Integer(300));
        tuned.engines.get_mut("ast").unwrap().params.insert("gpu_layers".into(), toml::Value::Integer(0));
        tuned.engines.insert(
            "mt_mine".into(),
            EngineConfig { role: EngineRole::Mt, kind: "stub".into(), params: toml::Table::new() },
        );

        // Piper uk is not tested yet, so the recommender leaves it out: choose it
        let uk_en = |d: Directions| {
            let mut s = settings("uk", "en", d);
            let opts = RecommendOptions { include_untested: true, ..Default::default() };
            s.packages = Some(cat().recommend(&s.my_language, &s.their_language, d, &opts).unwrap().chains);
            s
        };
        let next = generate(&uk_en(Directions::Both), cat(), &machine(), Some(&tuned)).unwrap();
        assert_eq!(next.general.log_level, "tolmachuk=debug");
        let out = &next.sessions[0];
        assert_eq!((out.source_lang.as_str(), out.vad.hangover_ms, out.speed), ("uk", 600, 1.2));
        assert_eq!((out.catch_up.max_speedup, out.early_speech.max_words), (2.0, 20));
        assert_eq!(out.voice.as_deref(), Some("af_heart"), "same English voice");
        assert_eq!(next.sessions[1].voice, None, "Piper uk is another voice model");
        assert_eq!(next.engines["ast"].params["max_tokens"].as_integer(), Some(300));
        assert_eq!(next.engines["ast"].params["gpu_layers"].as_integer(), Some(99), "a template key");
        assert!(next.engines.contains_key("mt_mine"));
        assert!(!next.engines.contains_key("tts_ru"), "unused, ours: gone");
        assert_eq!(next.engines["tts_uk"].params["package"].as_str(), Some("tts-piper-uk"));
        assert!(read_back(&next, cat()).is_some(), "an unused engine of someone else's is fine");

        // a direction turned off and on again starts from the defaults
        let off = generate(&uk_en(Directions::MineOnly), cat(), &machine(), Some(&next)).unwrap();
        let on = generate(&uk_en(Directions::Both), cat(), &machine(), Some(&off)).unwrap();
        assert_eq!(on.sessions[0].vad.hangover_ms, 600);
        assert_eq!(on.sessions[1].vad, default_vad(Chain::Ast));
    }

    #[test]
    fn devices_and_chosen_packages_read_back() {
        let mut s = settings("ru", "en", Directions::Both);
        s.outgoing.listen = Endpoint::Device { name: "USB headset".into() };
        s.incoming.speak = Endpoint::Device { name: "Headphones".into() };
        let e4b = |d: Direction, src: &str, tgt: &str, tts: &str| ChainPlan {
            direction: d,
            source: Lang::new(src),
            target: Lang::new(tgt),
            ast: Some("ast-gemma-4-e4b".into()),
            tts: Some(tts.into()),
            s2s: None,
        };
        s.packages = Some(vec![
            e4b(Direction::Outgoing, "ru", "en", "tts-kokoro"),
            e4b(Direction::Incoming, "en", "ru", "tts-piper-ru"),
        ]);
        let cfg = generate(&s, cat(), &machine(), None).unwrap();
        assert!(cfg.engines["ast"].params["model"].as_str().unwrap().contains("E4B"));
        assert_eq!(read_back(&cfg, cat()), Some(s.clone()));

        // the devices of an unused direction are not in the config
        let mut one = s.clone();
        one.directions = Directions::MineOnly;
        one.packages = None;
        let cfg = generate(&one, cat(), &machine(), None).unwrap();
        let back = read_back(&cfg, cat()).unwrap();
        assert_eq!(back.outgoing, one.outgoing);
        assert_eq!(back.incoming, Route::incoming_default());
    }

    #[test]
    fn echo_cancellation_round_trips() {
        let mut s = settings("ru", "en", Directions::Both);
        assert!(s.echo_cancel);
        let cfg = generate(&s, cat(), &machine(), None).unwrap();
        assert!(cfg.sessions.iter().all(|x| x.echo.cancel));
        assert_eq!(read_back(&cfg, cat()), Some(s.clone()));
        s.echo_cancel = false;
        let mut prev = cfg.clone();
        prev.sessions[0].echo.guard_db = 9.0; // tuning stays
        let cfg = generate(&s, cat(), &machine(), Some(&prev)).unwrap();
        assert!(cfg.sessions.iter().all(|x| !x.echo.cancel));
        assert_eq!(cfg.sessions[0].echo.guard_db, 9.0);
        assert_eq!(read_back(&cfg, cat()), Some(s.clone()));
        // settings saved before echo cancellation existed
        let mut json = serde_json::to_value(&s).unwrap();
        json.as_object_mut().unwrap().remove("echo_cancel");
        let old: AppSettings = serde_json::from_value(json).unwrap();
        assert!(old.echo_cancel);
    }

    #[test]
    fn wrong_choices_are_errors() {
        let mut s = settings("ru", "en", Directions::MineOnly);
        s.packages = Some(vec![ChainPlan {
            direction: Direction::Outgoing,
            source: Lang::new("ru"),
            target: Lang::new("en"),
            ast: Some("ast-gemma-4-e2b".into()),
            tts: Some("tts-piper-ru".into()),
            s2s: None,
        }]);
        let e = generate(&s, cat(), &machine(), None).unwrap_err();
        assert!(e.to_string().contains("does not speak English"), "{e}");
        assert!(generate(&settings("ru", "ru", Directions::Both), cat(), &machine(), None).is_err());
    }

    #[test]
    fn foreign_configs_do_not_read_back() {
        assert_eq!(read_back(&Config::example(), cat()), None, "stubs, three sessions");
        let cfg = generate(&settings("ru", "en", Directions::Both), cat(), &machine(), None).unwrap();
        let mut c = cfg.clone();
        c.sessions[1].enabled = false;
        assert_eq!(read_back(&c, cat()), None);
        let mut c = cfg.clone();
        c.engines.get_mut("ast").unwrap().params.remove("package");
        assert_eq!(read_back(&c, cat()), None);
        let mut c = cfg.clone();
        c.sessions[1].target_lang = Lang::new("uk");
        assert_eq!(read_back(&c, cat()), None, "two languages of mine");
        // the hand-written example: no package keys
        let example = Config::from_toml_str(include_str!("../../../config/models.example.toml")).unwrap();
        assert_eq!(read_back(&example, cat()), None);
    }

    #[test]
    fn paths_use_one_separator() {
        let win = |p: &Package| PathBuf::from(format!("C:\\m\\{}", p.install_dir));
        let m = Machine { dir_of: &win, cores: 4 };
        let cfg = generate(&settings("ru", "en", Directions::MineOnly), cat(), &m, None).unwrap();
        let model = cfg.engines["ast"].params["model"].as_str().unwrap();
        assert!(model.starts_with("C:\\m\\") && !model.contains('/'), "{model}");
    }
}
