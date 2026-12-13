//! Language tags. Kept as plain BCP-47-ish strings ("uk", "en", "pt-BR") because
//! every model family names languages differently; engines map them themselves.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Lang(pub String);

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
    /// Human-readable English name for prompts ("uk" -> "Ukrainian").
    /// Unknown tags are returned unchanged, which LLM translators handle fine.
    pub fn english_name(&self) -> &str {
        let base = self.0.split(['-', '_']).next().unwrap_or("");
        match base.to_ascii_lowercase().as_str() {
            "uk" => "Ukrainian",
            "ru" => "Russian",
            "en" => "English",
            "de" => "German",
            "fr" => "French",
            "es" => "Spanish",
            "it" => "Italian",
            "pl" => "Polish",
            "pt" => "Portuguese",
            "nl" => "Dutch",
            "cs" => "Czech",
            "tr" => "Turkish",
            "zh" => "Chinese",
            "ja" => "Japanese",
            "ko" => "Korean",
            "ar" => "Arabic",
            "hi" => "Hindi",
            _ => &self.0,
        }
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
        assert!(Lang::from("AUTO").is_auto());
    }
}
