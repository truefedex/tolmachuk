//! Which languages an engine handles, without loading it: from explicit
//! config keys, from its kind (a CTranslate2 model is one language pair, an
//! LLM translates between any), or from a catalogue of known models matched
//! by the model's file or directory name. Used by `tolmachukd check` and the
//! GUI's language pickers. Nothing here is enforced at run time: an engine
//! whose languages are not known is assumed to handle any.
//!
//! An engine section written from the model catalogue names its package
//! (`package = "<id>"`) and gets that package's languages
//! ([`crate::models`]); the name table below is the fallback for hand-written
//! configs.
//!
//! Any engine section can state its languages, overriding all of this:
//! `languages = ["en", "ru"]` (ASR: what it recognizes; TTS: what it speaks)
//! or `source_languages` / `target_languages` (MT, AST, S2S).

use crate::config::{Config, EngineConfig, EngineRole, SessionConfig};
use crate::lang::Lang;
use std::collections::BTreeMap;
use std::fmt;

/// Engine sections by id, as in [`Config::engines`].
pub type Engines = BTreeMap<String, EngineConfig>;

/// A set of languages an engine handles.
#[derive(Debug, Clone, PartialEq)]
pub enum LangSet {
    /// Any language (LLM translators, stubs, cloud engines).
    Any,
    /// Not known (a model the catalogue does not know): assumed to be any.
    Unknown,
    Only(Vec<Lang>),
}

impl LangSet {
    fn only(codes: &[&str]) -> Self {
        LangSet::Only(codes.iter().map(|c| Lang::from(*c)).collect())
    }
    /// False only when the set is known and `lang` is not in it.
    pub fn allows(&self, lang: &Lang) -> bool {
        match self {
            LangSet::Only(v) => v.iter().any(|l| l.same_language(lang)),
            _ => true,
        }
    }
}

/// What an engine understands and produces.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineLanguages {
    /// ASR: languages it recognizes; MT, S2S: source languages. Any for TTS.
    pub hears: LangSet,
    /// TTS: languages it speaks; MT, S2S: target languages. Any for ASR.
    pub speaks: LangSet,
    /// ASR: whether it can detect the language itself (`source_lang =
    /// "auto"`); None if not known.
    pub detects: Option<bool>,
}

impl EngineLanguages {
    fn any() -> Self {
        Self { hears: LangSet::Any, speaks: LangSet::Any, detects: Some(true) }
    }
    fn unknown(role: EngineRole) -> Self {
        Self::for_role(role, LangSet::Unknown, LangSet::Unknown, None)
    }
    /// Puts `hears` / `speaks` on the side(s) the role has.
    fn for_role(role: EngineRole, hears: LangSet, speaks: LangSet, detects: Option<bool>) -> Self {
        match role {
            EngineRole::Asr => Self { hears, speaks: LangSet::Any, detects },
            EngineRole::Tts => Self { hears: LangSet::Any, speaks, detects: None },
            EngineRole::Mt | EngineRole::Ast | EngineRole::S2s => Self { hears, speaks, detects },
        }
    }
}

const NEMOTRON_35: &[&str] = &[
    "ar", "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "he", "hi", "hr", "hu", "it", "ja", "ko",
    "lt", "lv", "nb", "nl", "nn", "pl", "pt", "ro", "ru", "sk", "sl", "sv", "th", "tr", "uk", "vi", "zh",
];
const PARAKEET_V3: &[&str] = &[
    "bg", "cs", "da", "de", "el", "en", "es", "et", "fi", "fr", "hr", "hu", "it", "lt", "lv", "mt", "nl", "pl",
    "pt", "ro", "ru", "sk", "sl", "sv", "uk",
];
const SENSE_VOICE: &[&str] = &["zh", "en", "ja", "ko", "yue"];
/// Kokoro v1.0 with espeak-ng phonemes; with only its bundled lexicons it
/// speaks English and Chinese.
const KOKORO_ESPEAK: &[&str] = &["en", "es", "fr", "hi", "it", "ja", "pt", "zh"];
const KOKORO_LEXICON: &[&str] = &["en", "zh"];

/// Gemma 4 E2B and E4B (`llama_ast`). Their card says "35+ languages"
/// without a list; these are the languages the model catalogue offers for
/// them (every language with a Piper voice), most of them untested there.
/// A config changes them with `languages = [...]`.
const GEMMA_4_HEARS: &[&str] = &[
    "ar", "ca", "cs", "cy", "da", "de", "el", "en", "es", "eu", "fa", "fi", "fr", "hi", "hu", "id",
    "is", "it", "ka", "kk", "ku", "lb", "lt", "lv", "ml", "nb", "ne", "nl", "pl", "pt", "ro", "ru",
    "sk", "sl", "sq", "sr", "sv", "sw", "tr", "uk", "ur", "vi", "zh",
];
const GEMMA_4_SPEAKS: &[&str] = GEMMA_4_HEARS;

/// Known speech -> translated text models: (name fragment, source languages,
/// target languages). The fragments name the size, so `translategemma-4b`
/// does not match.
const KNOWN_AST: &[(&str, &[&str], &[&str])] = &[
    ("gemma-4-e2b", GEMMA_4_HEARS, GEMMA_4_SPEAKS),
    ("gemma-4-e4b", GEMMA_4_HEARS, GEMMA_4_SPEAKS),
];

/// Known speech recognition models: (name fragment, languages, detects the
/// language itself). Empty languages = any.
const KNOWN_ASR: &[(&str, &[&str], bool)] = &[
    ("nemotron-3.5-asr", NEMOTRON_35, true),
    ("nemotron-speech-streaming-en", &["en"], false),
    ("parakeet-tdt-0.6b-v3", PARAKEET_V3, true),
    ("parakeet-tdt-0.6b-v2", &["en"], false),
    ("sense-voice", SENSE_VOICE, true),
    ("whisper", &[], true),
];

/// Languages an engine handles (see the module docs).
pub fn engine_languages(cfg: &EngineConfig) -> EngineLanguages {
    let p = &cfg.params;
    let list = |key: &str| -> Option<LangSet> {
        match p.get(key)? {
            toml::Value::Array(a) => {
                Some(LangSet::Only(a.iter().filter_map(|v| v.as_str()).map(Lang::from).collect()))
            }
            toml::Value::String(s) => Some(LangSet::Only(
                s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(Lang::from).collect(),
            )),
            _ => None,
        }
    };
    let str_param = |key: &str| p.get(key).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let model = format!("{} {}", str_param("model_dir"), str_param("model")).to_ascii_lowercase().replace('\\', "/");

    let mut langs = match (cfg.role, cfg.kind.as_str()) {
        (_, "stub" | "cloud") => EngineLanguages::any(),
        (EngineRole::Mt, "llama") => EngineLanguages::any(),
        (EngineRole::Mt, "ct2") => {
            let (src, tgt) = (str_param("source_lang"), str_param("target_lang"));
            match (src.is_empty() || tgt.is_empty(), pair_in_name(&model)) {
                (false, _) => {
                    EngineLanguages { hears: LangSet::only(&[&src]), speaks: LangSet::only(&[&tgt]), detects: None }
                }
                (true, Some((s, t))) => {
                    EngineLanguages { hears: LangSet::only(&[&s]), speaks: LangSet::only(&[&t]), detects: None }
                }
                _ => EngineLanguages::unknown(cfg.role),
            }
        }
        (EngineRole::Ast, "llama_ast") => {
            // its prompt names the source language, so it cannot be "auto"
            match KNOWN_AST.iter().find(|(name, ..)| model.contains(name)) {
                Some((_, hears, speaks)) => EngineLanguages {
                    hears: LangSet::only(hears),
                    speaks: LangSet::only(speaks),
                    detects: Some(false),
                },
                None => EngineLanguages { detects: Some(false), ..EngineLanguages::unknown(cfg.role) },
            }
        }
        (EngineRole::Asr, "sherpa_online" | "sherpa_offline") => {
            let mut l = match KNOWN_ASR.iter().find(|(name, ..)| model.contains(name)) {
                Some((_, codes, detects)) => {
                    let set = if codes.is_empty() { LangSet::Any } else { LangSet::only(codes) };
                    EngineLanguages::for_role(cfg.role, set, LangSet::Any, Some(*detects))
                }
                None => EngineLanguages::unknown(cfg.role),
            };
            // a fixed language in the engine section wins
            let fixed = str_param("language");
            if !fixed.is_empty() && !["session", "auto", "none"].contains(&fixed.as_str()) {
                l.hears = LangSet::only(&[&fixed]);
                l.detects = Some(false);
            }
            l
        }
        (EngineRole::Tts, "sherpa_tts") => {
            let espeak_voice = str_param("espeak_voice");
            let set = match str_param("model_type").as_str() {
                _ if !espeak_voice.is_empty() => LangSet::only(&[&espeak_voice]),
                "kokoro" if str_param("phonemizer") == "espeak-ng" => LangSet::only(KOKORO_ESPEAK),
                "kokoro" => LangSet::only(KOKORO_LEXICON),
                _ => match piper_lang(&model) {
                    Some(l) => LangSet::only(&[&l]),
                    None => LangSet::Unknown,
                },
            };
            EngineLanguages::for_role(cfg.role, LangSet::Any, set, None)
        }
        _ => EngineLanguages::unknown(cfg.role),
    };

    // an engine made from a catalogue package has the package's languages
    let package = p.get(crate::models::PACKAGE_KEY).and_then(|v| v.as_str());
    if let Some(pkg) = package.and_then(|id| crate::models::Catalogue::builtin().get(id)) {
        if pkg.role == cfg.role {
            if cfg.role != EngineRole::Tts {
                langs.hears = LangSet::Only(pkg.hears().to_vec());
            }
            langs.speaks = LangSet::Only(pkg.speaks().to_vec());
        }
    }

    // explicit lists win
    match cfg.role {
        EngineRole::Asr => {
            if let Some(s) = list("languages") {
                langs.hears = s;
            }
        }
        EngineRole::Tts => {
            if let Some(s) = list("languages") {
                langs.speaks = s;
            }
        }
        EngineRole::Mt | EngineRole::Ast | EngineRole::S2s => {
            if let Some(s) = list("source_languages").or_else(|| list("languages")) {
                langs.hears = s;
            }
            if let Some(s) = list("target_languages").or_else(|| list("languages")) {
                langs.speaks = s;
            }
        }
    }
    langs
}

/// "quickmt-en-ru", "opus-mt-en-ru" -> ("en", "ru").
fn pair_in_name(model: &str) -> Option<(String, String)> {
    for prefix in ["quickmt-", "opus-mt-"] {
        if let Some(i) = model.find(prefix) {
            let rest = &model[i + prefix.len()..];
            let mut parts = rest.split(['-', '/', ' ', '_']);
            let (a, b) = (parts.next()?, parts.next()?);
            let ok = |s: &str| (2..=3).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphabetic());
            if ok(a) && ok(b) {
                return Some((a.to_string(), b.to_string()));
            }
        }
    }
    None
}

/// "vits-piper-ru_RU-irina-medium", "ru_RU-denis-medium.onnx" -> "ru".
fn piper_lang(model: &str) -> Option<String> {
    model.split(['/', ' ', '-']).find_map(|part| {
        let (lang, region) = part.split_once('_')?;
        let ok = lang.len() == 2
            && lang.chars().all(|c| c.is_ascii_lowercase())
            && region.len() == 2
            && region.chars().all(|c| c.is_ascii_alphabetic());
        ok.then(|| lang.to_string())
    })
}

/// The source or the target language of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Source,
    Target,
}

/// An engine of a session that does not handle the session's language.
#[derive(Debug, Clone, PartialEq)]
pub struct LangProblem {
    pub session: String,
    pub engine: String,
    pub role: EngineRole,
    pub side: Side,
    pub lang: Lang,
    /// What the engine does handle on that side (empty: the problem is that
    /// it cannot detect the language, for `source_lang = "auto"`).
    pub supported: Vec<Lang>,
}

impl fmt::Display for LangProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = |v: &[Lang]| v.iter().map(|l| l.english_name().to_string()).collect::<Vec<_>>().join(", ");
        let lang = self.lang.english_name();
        let e = &self.engine;
        if self.supported.is_empty() {
            return write!(f, "{e} cannot detect the language itself; choose the source language");
        }
        let list = names(&self.supported);
        match (self.role, self.side) {
            (EngineRole::Asr, _) => write!(f, "{e} does not recognize {lang}; it recognizes {list}"),
            (EngineRole::Tts, _) => write!(f, "{e} does not speak {lang}; it speaks {list}"),
            (_, Side::Source) => write!(f, "{e} does not translate from {lang}; only from {list}"),
            (_, Side::Target) => write!(f, "{e} does not translate into {lang}; only into {list}"),
        }
    }
}

/// The engines of `session` that handle its `side` language, with their
/// config sections.
pub fn side_engines<'a>(engines: &'a Engines, session: &'a SessionConfig, side: Side) -> Vec<(&'a str, &'a EngineConfig)> {
    let ids: Vec<&Option<String>> = match side {
        Side::Source => vec![&session.asr, &session.mt, &session.ast, &session.s2s],
        Side::Target => vec![&session.mt, &session.ast, &session.tts, &session.s2s],
    };
    ids.into_iter()
        .flatten()
        .filter_map(|id| engines.get(id).map(|e| (id.as_str(), e)))
        .collect()
}

/// Problems with `lang` as the `side` language of `session` (none if every
/// engine handles it, or its languages are not known).
pub fn check_language(engines: &Engines, session: &SessionConfig, side: Side, lang: &Lang) -> Vec<LangProblem> {
    let mut out = Vec::new();
    for (id, e) in side_engines(engines, session, side) {
        let langs = engine_languages(e);
        let problem = |supported: Vec<Lang>| LangProblem {
            session: session.name.clone(),
            engine: id.to_string(),
            role: e.role,
            side,
            lang: lang.clone(),
            supported,
        };
        if side == Side::Source && lang.is_auto() {
            // only engines that hear speech need to know the language
            if matches!(e.role, EngineRole::Asr | EngineRole::Ast) && langs.detects == Some(false) {
                out.push(problem(Vec::new()));
            }
            continue;
        }
        let set = if side == Side::Source { &langs.hears } else { &langs.speaks };
        if let LangSet::Only(v) = set {
            if !set.allows(lang) {
                out.push(problem(v.clone()));
            }
        }
    }
    out
}

/// Whether engine `cfg` could take the place of a session's engine of the
/// same role for these languages (MT: both; ASR: source; TTS: target).
pub fn engine_fits(cfg: &EngineConfig, source: &Lang, target: &Lang) -> bool {
    let l = engine_languages(cfg);
    let hears = if source.is_auto() { l.detects != Some(false) } else { l.hears.allows(source) };
    match cfg.role {
        EngineRole::Asr => hears,
        EngineRole::Tts => l.speaks.allows(target),
        EngineRole::Ast => hears && l.speaks.allows(target),
        EngineRole::Mt | EngineRole::S2s => (source.is_auto() || l.hears.allows(source)) && l.speaks.allows(target),
    }
}

/// Language problems of every enabled session.
pub fn language_problems(config: &Config) -> Vec<LangProblem> {
    config
        .sessions
        .iter()
        .filter(|s| s.enabled)
        .flat_map(|s| {
            let mut v = check_language(&config.engines, s, Side::Source, &s.source_lang);
            v.extend(check_language(&config.engines, s, Side::Target, &s.target_lang));
            v
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(src: &str) -> EngineConfig {
        toml::from_str(src).unwrap()
    }
    fn codes(s: &LangSet) -> Vec<&str> {
        match s {
            LangSet::Only(v) => v.iter().map(|l| l.as_str()).collect(),
            _ => vec![],
        }
    }

    #[test]
    fn known_models() {
        let asr = engine_languages(&engine(
            "role='asr'\nkind='sherpa_online'\nmodel_dir='~/m/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11'",
        ));
        assert!(asr.hears.allows(&"ru".into()) && asr.hears.allows(&"uk-UA".into()));
        assert!(!asr.hears.allows(&"ka".into()));
        assert_eq!(asr.detects, Some(true));

        let en = engine_languages(&engine(
            "role='asr'\nkind='sherpa_online'\nmodel_dir='sherpa-onnx-nemotron-speech-streaming-en-0.6b'",
        ));
        assert_eq!(codes(&en.hears), ["en"]);
        assert_eq!(en.detects, Some(false));

        let fixed = engine_languages(&engine(
            "role='asr'\nkind='sherpa_online'\nmodel_dir='nemotron-3.5-asr'\nlanguage='uk'",
        ));
        assert_eq!(codes(&fixed.hears), ["uk"]);

        let kokoro = engine_languages(&engine("role='tts'\nkind='sherpa_tts'\nmodel_type='kokoro'\nmodel_dir='kokoro-multi-lang-v1_0'"));
        assert_eq!(codes(&kokoro.speaks), ["en", "zh"]);
        let piper = engine_languages(&engine(
            "role='tts'\nkind='sherpa_tts'\nmodel_type='vits'\nmodel_dir='~/models/vits-piper-ru_RU-irina-medium'",
        ));
        assert_eq!(codes(&piper.speaks), ["ru"]);
        let piper2 = engine_languages(&engine("role='tts'\nkind='sherpa_tts'\nmodel_type='vits'\nmodel='C:\\v\\de_DE-thorsten-high.onnx'"));
        assert_eq!(codes(&piper2.speaks), ["de"]);

        let ct2 = engine_languages(&engine("role='mt'\nkind='ct2'\nmodel='~/m/quickmt-en-ru'"));
        assert_eq!((codes(&ct2.hears), codes(&ct2.speaks)), (vec!["en"], vec!["ru"]));
        let ct2b = engine_languages(&engine("role='mt'\nkind='ct2'\nmodel='x'\nsource_lang='uk'\ntarget_lang='en'"));
        assert_eq!((codes(&ct2b.hears), codes(&ct2b.speaks)), (vec!["uk"], vec!["en"]));

        let e2b = engine_languages(&engine(
            "role='ast'\nkind='llama_ast'\nmodel='~/m/gemma-4-E2B-it-qat-q4_0-gguf/gemma-4-E2B_q4_0-it.gguf'\nmmproj='x.gguf'",
        ));
        assert_eq!(codes(&e2b.hears), GEMMA_4_HEARS);
        assert_eq!(codes(&e2b.speaks), GEMMA_4_SPEAKS);
        assert!(["en", "fr", "ru", "uk", "de", "zh"].iter().all(|l| GEMMA_4_SPEAKS.contains(l)));
        assert_eq!(e2b.detects, Some(false));
        let e4b = engine_languages(&engine("role='ast'\nkind='llama_ast'\nmodel='C:\\m\\gemma-4-E4B_q4_0-it.gguf'"));
        assert_eq!(codes(&e4b.speaks), GEMMA_4_SPEAKS);
        let tg = engine_languages(&engine("role='ast'\nkind='llama_ast'\nmodel='translategemma-4b-it.Q4_K_M.gguf'"));
        assert_eq!((tg.hears, tg.detects), (LangSet::Unknown, Some(false)));

        let llm = engine_languages(&engine("role='mt'\nkind='llama'\nmodel='translategemma-4b-it.Q4_K_M.gguf'"));
        assert_eq!((llm.hears, llm.speaks), (LangSet::Any, LangSet::Any));

        let other = engine_languages(&engine("role='asr'\nkind='sherpa_offline'\nmodel_dir='something-new'"));
        assert_eq!(other.hears, LangSet::Unknown);
    }

    #[test]
    fn explicit_languages_win() {
        let a = engine_languages(&engine("role='asr'\nkind='sherpa_offline'\nmodel_dir='x'\nlanguages=['de','fr']"));
        assert_eq!(codes(&a.hears), ["de", "fr"]);
        let t = engine_languages(&engine("role='tts'\nkind='mine'\nlanguages='ja, ko'"));
        assert_eq!(codes(&t.speaks), ["ja", "ko"]);
        let m = engine_languages(&engine("role='mt'\nkind='llama'\nmodel='m.gguf'\ntarget_languages=['en']"));
        assert_eq!((m.hears, codes(&m.speaks)), (LangSet::Any, vec!["en"]));
    }

    #[test]
    fn ast_engine_is_checked_on_both_sides() {
        let cfg = Config::from_toml_str(
            "[engines.ast]\nrole='ast'\nkind='llama_ast'\nlanguages=['en','ru','uk']\n\
             [engines.tts]\nrole='tts'\nkind='sherpa_tts'\nmodel_type='kokoro'\n\
             [[sessions]]\nname='s'\nsource_lang='de'\ntarget_lang='en'\nast='ast'\ntts='tts'\n",
        )
        .unwrap();
        let p = language_problems(&cfg);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].engine.as_str(), p[0].side), ("ast", Side::Source));
        assert_eq!(p[0].to_string(), "ast does not translate from German; only from English, Russian, Ukrainian");
        let ast = &cfg.engines["ast"];
        assert!(engine_fits(ast, &"ru".into(), &"en".into()));
        assert!(!engine_fits(ast, &"ru".into(), &"de".into()));
        // llama_ast's prompt names the source language
        let auto = check_language(&cfg.engines, &cfg.sessions[0], Side::Source, &"auto".into());
        assert_eq!(auto.len(), 1, "{auto:?}");
        assert!(auto[0].to_string().contains("cannot detect"), "{}", auto[0]);
        assert!(!engine_fits(ast, &"auto".into(), &"en".into()));
        let stub: EngineConfig = engine("role='ast'\nkind='stub'");
        assert!(engine_fits(&stub, &"auto".into(), &"en".into()));
    }

    #[test]
    fn session_problems() {
        let cfg = Config::from_toml_str(
            "[engines.asr]\nrole='asr'\nkind='sherpa_online'\nmodel_dir='nemotron-speech-streaming-en'\n\
             [engines.mt]\nrole='mt'\nkind='ct2'\nmodel='quickmt-en-ru'\n\
             [engines.tts]\nrole='tts'\nkind='sherpa_tts'\nmodel_type='kokoro'\n\
             [[sessions]]\nname='s'\nsource_lang='en'\ntarget_lang='ru'\nasr='asr'\nmt='mt'\ntts='tts'\n",
        )
        .unwrap();
        let p = language_problems(&cfg);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].engine.as_str(), p[0].side), ("tts", Side::Target));
        assert_eq!(p[0].to_string(), "tts does not speak Russian; it speaks English, Chinese");

        let s = &cfg.sessions[0];
        let de = check_language(&cfg.engines, s, Side::Source, &"de".into());
        assert_eq!(de.iter().map(|p| p.engine.as_str()).collect::<Vec<_>>(), ["asr", "mt"]);
        let auto = check_language(&cfg.engines, s, Side::Source, &"auto".into());
        assert_eq!(auto.len(), 1);
        assert!(auto[0].to_string().contains("cannot detect"));

        assert!(!engine_fits(&cfg.engines["tts"], &"en".into(), &"ru".into()));
        assert!(engine_fits(&cfg.engines["tts"], &"ru".into(), &"en".into()));
        assert!(engine_fits(&cfg.engines["mt"], &"en".into(), &"ru".into()));
        assert!(!engine_fits(&cfg.engines["mt"], &"ru".into(), &"en".into()));
    }
}
