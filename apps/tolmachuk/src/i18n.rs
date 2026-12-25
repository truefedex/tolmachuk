//! The app's language. English is written in the code; Ukrainian, Russian,
//! Czech, Polish, German, French and Spanish come from
//! `translations/<lang>/LC_MESSAGES/tolmachuk.po`, one file per language for
//! both sides:
//!
//! * `@tr("…")` in `ui/app.slint`: Slint bundles the files when it compiles
//!   (`build.rs`) and [`set`] selects one;
//! * texts built in Rust: [`tr`] and [`trf`] read the same files.
//!
//! The English text is the msgid, with no context. A text with values has
//! named placeholders, `{name}`, filled after the lookup, so a translation
//! may put them in another order. The test at the end checks that every
//! text has a translation in every language, with the same placeholders.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// The languages of the app: code, name in that language.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("en", "English"),
    ("uk", "Українська"),
    ("ru", "Русский"),
    ("cs", "Čeština"),
    ("pl", "Polski"),
    ("de", "Deutsch"),
    ("fr", "Français"),
    ("es", "Español"),
];

/// The environment variable that picks the language (`en`, `uk`, `ru`, `cs`,
/// `pl`, `de`, `fr`, `es`), over the app's setting and the system's language.
pub const LANG_ENV: &str = "TOLMACHUK_LANG";

const FILES: &[(&str, &str)] = &[
    ("uk", include_str!("../translations/uk/LC_MESSAGES/tolmachuk.po")),
    ("ru", include_str!("../translations/ru/LC_MESSAGES/tolmachuk.po")),
    ("cs", include_str!("../translations/cs/LC_MESSAGES/tolmachuk.po")),
    ("pl", include_str!("../translations/pl/LC_MESSAGES/tolmachuk.po")),
    ("de", include_str!("../translations/de/LC_MESSAGES/tolmachuk.po")),
    ("fr", include_str!("../translations/fr/LC_MESSAGES/tolmachuk.po")),
    ("es", include_str!("../translations/es/LC_MESSAGES/tolmachuk.po")),
];

/// msgid → msgstr, per language of [`FILES`].
fn catalogs() -> &'static [HashMap<String, String>] {
    static C: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();
    C.get_or_init(|| FILES.iter().map(|(_, text)| parse_po(text)).collect())
}

/// 0 = English, else 1 + the index in [`FILES`].
static CURRENT: AtomicUsize = AtomicUsize::new(0);

/// The language in use.
pub fn current() -> &'static str {
    match CURRENT.load(Ordering::Relaxed) {
        0 => "en",
        i => FILES[i - 1].0,
    }
}

/// Uses `code` (one of [`LANGUAGES`]; anything else is English) for the Rust
/// texts and, once the window exists, for Slint's. Texts already set are
/// not changed: the caller shows them again.
pub fn set(code: &str) {
    let i = FILES.iter().position(|(c, _)| *c == code).map_or(0, |i| i + 1);
    CURRENT.store(i, Ordering::Relaxed);
    let _ = slint::select_bundled_translation(if i == 0 { "" } else { code });
}

/// The translation of `id` in the current language; `id` itself when there
/// is none.
pub fn tr(id: &'static str) -> &'static str {
    match CURRENT.load(Ordering::Relaxed) {
        0 => id,
        i => catalogs()[i - 1].get(id).map(String::as_str).filter(|t| !t.is_empty()).unwrap_or(id),
    }
}

/// [`tr`], then each `{name}` replaced by its value.
pub fn trf(id: &'static str, args: &[(&str, &str)]) -> String {
    fill(tr(id), args)
}

fn fill(text: &str, args: &[(&str, &str)]) -> String {
    let mut out = text.to_string();
    for (name, value) in args {
        out = out.replace(&format!("{{{name}}}"), value);
    }
    out
}

/// A number with `decimals` places, with the current language's decimal
/// mark ("2.9" in English, "2,9" in the others).
pub fn number(v: f64, decimals: usize) -> String {
    let s = format!("{v:.decimals$}");
    if current() == "en" {
        s
    } else {
        s.replace('.', ",")
    }
}

/// The language to use: `$TOLMACHUK_LANG`, else the one chosen in Settings,
/// else the system's, else English. A region ("ru-RU", "uk_UA") counts as
/// its language.
pub fn pick(env: Option<&str>, chosen: Option<&str>, system: Option<&str>) -> &'static str {
    let known = |l: &str| {
        let base = l.split(['-', '_', '.']).next().unwrap_or("").to_ascii_lowercase();
        LANGUAGES.iter().map(|(c, _)| *c).find(|c| *c == base)
    };
    env.and_then(known).or_else(|| chosen.and_then(known)).or_else(|| system.and_then(known)).unwrap_or("en")
}

/// The system's language, as the system names it ("uk-UA").
pub fn system_language() -> Option<String> {
    sys_locale::get_locale()
}

// ------------------------------------------------------------------ .po --

/// Reads the entries of a `.po` file: msgid → msgstr (the first form of a
/// plural). Contexts are not used (Slint is built without them).
fn parse_po(text: &str) -> HashMap<String, String> {
    #[derive(PartialEq)]
    enum Field {
        None,
        Id,
        Str,
        Other,
    }
    let mut map = HashMap::new();
    let (mut id, mut st, mut field) = (String::new(), String::new(), Field::None);
    let mut flush = |id: &mut String, st: &mut String| {
        if !id.is_empty() {
            map.insert(std::mem::take(id), std::mem::take(st));
        }
        id.clear();
        st.clear();
    };
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, rest) = match line.split_once(' ') {
            Some((k, r)) if !line.starts_with('"') => (k, r.trim()),
            _ => ("", line),
        };
        match key {
            "msgctxt" => {
                flush(&mut id, &mut st);
                field = Field::Other;
            }
            "msgid" => {
                if field != Field::Other {
                    flush(&mut id, &mut st);
                }
                field = Field::Id;
                id.push_str(&unquote(rest));
            }
            "msgstr" | "msgstr[0]" => {
                field = Field::Str;
                st.push_str(&unquote(rest));
            }
            "" => match field {
                Field::Id => id.push_str(&unquote(rest)),
                Field::Str => st.push_str(&unquote(rest)),
                _ => {}
            },
            // msgid_plural, msgstr[1], …
            _ => field = Field::Other,
        }
    }
    flush(&mut id, &mut st);
    map
}

fn unquote(s: &str) -> String {
    let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).unwrap_or(s);
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => {}
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn languages_are_picked_in_order() {
        assert_eq!(pick(None, None, None), "en");
        assert_eq!(pick(None, None, Some("uk-UA")), "uk");
        assert_eq!(pick(None, None, Some("ru_RU.UTF-8")), "ru");
        assert_eq!(pick(None, None, Some("cs-CZ")), "cs");
        assert_eq!(pick(None, None, Some("pl_PL.UTF-8")), "pl");
        assert_eq!(pick(None, None, Some("de-DE")), "de");
        assert_eq!(pick(None, None, Some("fr-FR")), "fr");
        assert_eq!(pick(None, None, Some("es-MX")), "es");
        assert_eq!(pick(None, None, Some("ja-JP")), "en");
        assert_eq!(pick(None, Some("ru"), Some("uk-UA")), "ru");
        assert_eq!(pick(Some("uk"), Some("ru"), Some("en-US")), "uk");
        assert_eq!(pick(Some("xx"), Some("ru"), None), "ru");
    }

    #[test]
    fn po_files_parse() {
        let po = "msgid \"\"\nmsgstr \"\"\n\"Plural-Forms: nplurals=3;\\n\"\n\n# a comment\nmsgid \"One\"\nmsgstr \"Один\"\n\nmsgid \"\"\n\"Two \"\n\"lines\"\nmsgstr \"Два \\\"рядки\\\"\"\n";
        let m = parse_po(po);
        assert_eq!(m["One"], "Один");
        assert_eq!(m["Two lines"], "Два \"рядки\"");
        assert!(!m.contains_key(""));
    }

    #[test]
    fn numbers_and_placeholders() {
        assert_eq!(fill("{a} of {b}", &[("a", "1"), ("b", "2")]), "1 of 2");
        assert_eq!(number(2.94, 1), "2.9");
    }

    /// The `{name}` placeholders of a text.
    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut v = BTreeSet::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            let Some(j) = rest[i..].find('}') else { break };
            v.insert(rest[i..i + j + 1].to_string());
            rest = &rest[i + j + 1..];
        }
        v
    }

    /// The literals that open a call of `name` (`@tr`, `tr`, `trf`) in
    /// `src`, also on the next line; not when `name` ends a longer name
    /// (`str(`).
    pub(crate) fn literals(src: &str, name: &str) -> Vec<String> {
        let mut v = Vec::new();
        let mut rest = src;
        let prefix = format!("{name}(");
        while let Some(i) = rest.find(&prefix) {
            let before = rest[..i].chars().next_back();
            rest = &rest[i + prefix.len()..];
            if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let Some(r) = rest.trim_start().strip_prefix('"') else { continue };
            rest = r;
            let mut s = String::new();
            let mut chars = rest.chars().peekable();
            while let Some(c) = chars.next() {
                match c {
                    '"' => break,
                    '\\' => match chars.next() {
                        Some('n') => s.push('\n'),
                        Some('\n') => {
                            // a Rust string continued on the next line
                            while chars.peek().is_some_and(|c| c.is_whitespace()) {
                                chars.next();
                            }
                        }
                        Some(o) => s.push(o),
                        None => {}
                    },
                    c => s.push(c),
                }
            }
            v.push(s);
        }
        v
    }

    /// Every text the app shows, from the code and its data files.
    fn all_texts() -> Vec<String> {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let read = |p: &str| std::fs::read_to_string(dir.join(p)).unwrap();
        let mut v = literals(&read("ui/app.slint"), "@tr");
        for f in std::fs::read_dir(dir.join("src")).unwrap() {
            let path = f.unwrap().path();
            let src = std::fs::read_to_string(&path).unwrap();
            // the tests' own made-up texts are not shown
            let src = src.split("#[cfg(test)]").next().unwrap_or_default();
            for name in ["tr", "trf"] {
                v.extend(literals(src, name));
            }
        }
        v.extend(crate::strings::ALL_TEXTS.iter().map(|s| s.to_string()));
        v.extend(crate::credits::library_notes());
        v.extend(tolmachuk_core::lang::LANGUAGES.iter().map(|l| l.english.to_string()));
        v.retain(|s| !s.is_empty());
        v
    }

    #[test]
    fn every_text_is_translated() {
        let texts: BTreeSet<String> = all_texts().into_iter().collect();
        assert!(texts.len() > 250, "only {} texts found", texts.len());
        for (i, (lang, file)) in FILES.iter().enumerate() {
            let cat = &catalogs()[i];
            let missing: Vec<&String> = texts.iter().filter(|t| cat.get(*t).is_none_or(|s| s.is_empty())).collect();
            assert!(missing.is_empty(), "{lang}: {} not translated, e.g. {:#?}", missing.len(), &missing[..missing.len().min(8)]);
            for t in &texts {
                assert_eq!(placeholders(t), placeholders(&cat[t]), "{lang}: placeholders of {t:?}");
            }
            let forms = if ["de", "fr", "es"].contains(lang) { 2 } else { 3 };
            assert!(file.contains(&format!("Plural-Forms: nplurals={forms};")), "{lang}: Plural-Forms");
        }
    }
}
