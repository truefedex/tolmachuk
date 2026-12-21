//! Language tags. Kept as plain BCP-47-ish strings ("uk", "en", "pt-BR") because
//! every model family names languages differently; engines map them themselves.
//! [`LANGUAGES`] names the common ones for pickers and LLM prompts.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Lang(pub String);

/// A language with its English and native name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LangInfo {
    pub code: &'static str,
    pub english: &'static str,
    pub native: &'static str,
}

const fn l(code: &'static str, english: &'static str, native: &'static str) -> LangInfo {
    LangInfo { code, english, native }
}

/// Languages offered in pickers, by English name. Any other tag can still be
/// used; engines get the tag as is.
pub const LANGUAGES: &[LangInfo] = &[
    l("af", "Afrikaans", "Afrikaans"),
    l("sq", "Albanian", "Shqip"),
    l("ar", "Arabic", "العربية"),
    l("hy", "Armenian", "Հայերեն"),
    l("az", "Azerbaijani", "Azərbaycanca"),
    l("eu", "Basque", "Euskara"),
    l("be", "Belarusian", "Беларуская"),
    l("bn", "Bengali", "বাংলা"),
    l("bs", "Bosnian", "Bosanski"),
    l("bg", "Bulgarian", "Български"),
    l("ca", "Catalan", "Català"),
    l("zh", "Chinese", "中文"),
    l("hr", "Croatian", "Hrvatski"),
    l("cs", "Czech", "Čeština"),
    l("da", "Danish", "Dansk"),
    l("nl", "Dutch", "Nederlands"),
    l("en", "English", "English"),
    l("et", "Estonian", "Eesti"),
    l("tl", "Filipino", "Filipino"),
    l("fi", "Finnish", "Suomi"),
    l("fr", "French", "Français"),
    l("gl", "Galician", "Galego"),
    l("ka", "Georgian", "ქართული"),
    l("de", "German", "Deutsch"),
    l("el", "Greek", "Ελληνικά"),
    l("gu", "Gujarati", "ગુજરાતી"),
    l("he", "Hebrew", "עברית"),
    l("hi", "Hindi", "हिन्दी"),
    l("hu", "Hungarian", "Magyar"),
    l("is", "Icelandic", "Íslenska"),
    l("id", "Indonesian", "Bahasa Indonesia"),
    l("ga", "Irish", "Gaeilge"),
    l("it", "Italian", "Italiano"),
    l("ja", "Japanese", "日本語"),
    l("kn", "Kannada", "ಕನ್ನಡ"),
    l("kk", "Kazakh", "Қазақ тілі"),
    l("ko", "Korean", "한국어"),
    l("ku", "Kurdish", "Kurdî"),
    l("lv", "Latvian", "Latviešu"),
    l("lt", "Lithuanian", "Lietuvių"),
    l("lb", "Luxembourgish", "Lëtzebuergesch"),
    l("mk", "Macedonian", "Македонски"),
    l("ms", "Malay", "Bahasa Melayu"),
    l("ml", "Malayalam", "മലയാളം"),
    l("mt", "Maltese", "Malti"),
    l("mr", "Marathi", "मराठी"),
    l("ne", "Nepali", "नेपाली"),
    l("nb", "Norwegian Bokmål", "Norsk bokmål"),
    l("nn", "Norwegian Nynorsk", "Norsk nynorsk"),
    l("fa", "Persian", "فارسی"),
    l("pl", "Polish", "Polski"),
    l("pt", "Portuguese", "Português"),
    l("pa", "Punjabi", "ਪੰਜਾਬੀ"),
    l("ro", "Romanian", "Română"),
    l("ru", "Russian", "Русский"),
    l("sr", "Serbian", "Српски"),
    l("sk", "Slovak", "Slovenčina"),
    l("sl", "Slovenian", "Slovenščina"),
    l("es", "Spanish", "Español"),
    l("sw", "Swahili", "Kiswahili"),
    l("sv", "Swedish", "Svenska"),
    l("ta", "Tamil", "தமிழ்"),
    l("te", "Telugu", "తెలుగు"),
    l("th", "Thai", "ไทย"),
    l("tr", "Turkish", "Türkçe"),
    l("uk", "Ukrainian", "Українська"),
    l("ur", "Urdu", "اردو"),
    l("uz", "Uzbek", "Oʻzbek"),
    l("vi", "Vietnamese", "Tiếng Việt"),
    l("cy", "Welsh", "Cymraeg"),
];

impl Lang {
    pub fn new(tag: impl Into<String>) -> Self {
        Lang(tag.into())
    }
    /// `"auto"` means "let the ASR detect it".
    pub fn is_auto(&self) -> bool {
        self.0.eq_ignore_ascii_case("auto")
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The language without region or script, lower case: "pt-BR" -> "pt".
    /// "no" (Norwegian) is taken as Bokmål, "nb".
    pub fn base(&self) -> String {
        let base = self.0.split(['-', '_']).next().unwrap_or("").trim().to_ascii_lowercase();
        if base == "no" {
            "nb".into()
        } else {
            base
        }
    }
    /// Same language, ignoring region: "pt-BR" and "pt" match.
    pub fn same_language(&self, other: &Lang) -> bool {
        self.base() == other.base()
    }
    /// The entry in [`LANGUAGES`], if this is one of them.
    pub fn info(&self) -> Option<&'static LangInfo> {
        let base = self.base();
        LANGUAGES.iter().find(|i| i.code == base)
    }
    /// Human-readable English name for prompts ("uk" -> "Ukrainian").
    /// Unknown tags are returned unchanged, which LLM translators handle fine.
    pub fn english_name(&self) -> &str {
        self.info().map_or(&self.0, |i| i.english)
    }
}

impl fmt::Display for Lang {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for Lang {
    fn from(s: &str) -> Self {
        Lang::new(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn names() {
        assert_eq!(Lang::from("uk").english_name(), "Ukrainian");
        assert_eq!(Lang::from("pt-BR").english_name(), "Portuguese");
        assert_eq!(Lang::from("eo").english_name(), "eo");
        assert_eq!(Lang::from("ru").info().unwrap().native, "Русский");
        assert!(Lang::from("AUTO").is_auto());
    }

    #[test]
    fn bases() {
        assert!(Lang::from("pt-BR").same_language(&Lang::from("pt")));
        assert!(Lang::from("en_US").same_language(&Lang::from("EN")));
        assert!(Lang::from("no").same_language(&Lang::from("nb-NO")));
        assert!(!Lang::from("nb").same_language(&Lang::from("nn")));
    }

    #[test]
    fn table_is_sorted_and_unique() {
        for w in LANGUAGES.windows(2) {
            assert!(w[0].english < w[1].english, "{} before {}", w[0].english, w[1].english);
        }
        let mut codes: Vec<_> = LANGUAGES.iter().map(|i| i.code).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), LANGUAGES.len());
    }
}
