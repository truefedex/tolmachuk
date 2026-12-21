//! How to show text of a language: the font family to ask the toolkit for,
//! and the writing direction.
//!
//! The toolkits' default fonts cover Latin, Cyrillic and Greek, and on
//! Windows and macOS Arabic and Hebrew too. Chinese, Japanese and Korean
//! need a font of their own, and which one depends on the OS and, for
//! Chinese, on the script: Simplified and Traditional characters are drawn
//! differently. A preference list is given; the first family installed
//! wins, and an empty list means the toolkit's default.
//!
//! Windows names were checked against `C:\Windows\Fonts` (Windows 11);
//! macOS and Linux names are the usual system ones, not yet checked on a
//! machine.

use tolmachuk_core::lang::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    /// The toolkit's default font covers it.
    Default,
    SimplifiedChinese,
    TraditionalChinese,
    Japanese,
    Korean,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextStyle {
    pub script: Script,
    pub direction: Direction,
    /// Font families to try in order; empty = the default font.
    pub fonts: &'static [&'static str],
}

/// How to show text in `lang` on this OS.
pub fn style(lang: &Lang) -> TextStyle {
    let script = script(lang);
    TextStyle { script, direction: direction(lang), fonts: fonts(script, Os::current()) }
}

/// Which characters a language tag is written in, as far as fonts care.
pub fn script(lang: &Lang) -> Script {
    let (base, script, region) = parts(lang);
    match base.as_str() {
        "zh" => match (script.as_deref(), region.as_deref()) {
            (Some("hant"), _) => Script::TraditionalChinese,
            (Some("hans"), _) => Script::SimplifiedChinese,
            (_, Some("tw" | "hk" | "mo")) => Script::TraditionalChinese,
            _ => Script::SimplifiedChinese,
        },
        "yue" => match script.as_deref() {
            Some("hans") => Script::SimplifiedChinese,
            _ => Script::TraditionalChinese,
        },
        "ja" => Script::Japanese,
        "ko" => Script::Korean,
        _ => Script::Default,
    }
}

/// Right to left for Arabic and Hebrew script languages.
pub fn direction(lang: &Lang) -> Direction {
    const RTL: &[&str] = &["ar", "he", "iw", "fa", "ur", "ps", "sd", "yi", "ug", "dv", "ckb"];
    let (base, script, _) = parts(lang);
    let rtl = match script.as_deref() {
        Some("arab" | "hebr" | "thaa" | "syrc") => true,
        Some(_) => false,
        None => RTL.contains(&base.as_str()),
    };
    if rtl {
        Direction::RightToLeft
    } else {
        Direction::LeftToRight
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    MacOs,
    Linux,
}

impl Os {
    pub fn current() -> Os {
        if cfg!(windows) {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else {
            Os::Linux
        }
    }
}

/// The font families for a script on an OS, best first.
pub fn fonts(script: Script, os: Os) -> &'static [&'static str] {
    use Os::*;
    use Script::*;
    match (script, os) {
        (Default, _) => &[],
        (SimplifiedChinese, Windows) => &["Microsoft YaHei UI", "Microsoft YaHei", "SimSun"],
        (TraditionalChinese, Windows) => &["Microsoft JhengHei UI", "Microsoft JhengHei", "MingLiU"],
        (Japanese, Windows) => &["Yu Gothic UI", "Yu Gothic", "Meiryo UI", "Meiryo"],
        (Korean, Windows) => &["Malgun Gothic"],
        (SimplifiedChinese, MacOs) => &["PingFang SC", "Hiragino Sans GB", "STHeiti"],
        (TraditionalChinese, MacOs) => &["PingFang TC", "PingFang HK", "Heiti TC"],
        (Japanese, MacOs) => &["Hiragino Sans", "Hiragino Kaku Gothic ProN"],
        (Korean, MacOs) => &["Apple SD Gothic Neo"],
        (SimplifiedChinese, Linux) => &["Noto Sans CJK SC", "Source Han Sans SC", "WenQuanYi Micro Hei"],
        (TraditionalChinese, Linux) => &["Noto Sans CJK TC", "Source Han Sans TC", "Noto Sans CJK HK"],
        (Japanese, Linux) => &["Noto Sans CJK JP", "Source Han Sans JP", "IPAGothic"],
        (Korean, Linux) => &["Noto Sans CJK KR", "Source Han Sans KR", "NanumGothic"],
    }
}

/// (language, script, region) subtags, lower case.
fn parts(lang: &Lang) -> (String, Option<String>, Option<String>) {
    let mut it = lang.as_str().split(['-', '_']).map(|s| s.trim().to_ascii_lowercase());
    let base = it.next().unwrap_or_default();
    let (mut script, mut region) = (None, None);
    for sub in it {
        match sub.len() {
            4 if sub.chars().all(|c| c.is_ascii_alphabetic()) && script.is_none() => script = Some(sub),
            2 | 3 if region.is_none() => region = Some(sub),
            _ => {}
        }
    }
    (base, script, region)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::models::Catalogue;

    fn s(tag: &str) -> Script {
        script(&Lang::new(tag))
    }
    fn d(tag: &str) -> Direction {
        direction(&Lang::new(tag))
    }

    #[test]
    fn chinese_by_script_then_region() {
        assert_eq!(s("zh"), Script::SimplifiedChinese);
        assert_eq!(s("zh-CN"), Script::SimplifiedChinese);
        assert_eq!(s("zh-Hans"), Script::SimplifiedChinese);
        assert_eq!(s("zh-TW"), Script::TraditionalChinese);
        assert_eq!(s("zh-HK"), Script::TraditionalChinese);
        assert_eq!(s("zh-Hant"), Script::TraditionalChinese);
        assert_eq!(s("zh-Hans-HK"), Script::SimplifiedChinese, "the script wins over the region");
        assert_eq!(s("yue"), Script::TraditionalChinese);
        assert_eq!(s("ja"), Script::Japanese);
        assert_eq!(s("ko-KR"), Script::Korean);
        assert_eq!(s("ru"), Script::Default);
    }

    #[test]
    fn right_to_left() {
        for t in ["ar", "he", "fa", "ur", "ar-EG", "uz-Arab"] {
            assert_eq!(d(t), Direction::RightToLeft, "{t}");
        }
        for t in ["en", "uk", "zh", "ku-Latn", "az"] {
            assert_eq!(d(t), Direction::LeftToRight, "{t}");
        }
    }

    #[test]
    fn every_script_has_fonts_on_every_os() {
        use Script::*;
        for script in [SimplifiedChinese, TraditionalChinese, Japanese, Korean] {
            for os in [Os::Windows, Os::MacOs, Os::Linux] {
                assert!(!fonts(script, os).is_empty(), "{script:?} on {os:?}");
            }
        }
    }

    /// A catalogue language with a script of its own has fonts on every OS;
    /// Arabic-script ones are written right to left.
    #[test]
    fn catalogue_languages_have_fonts_and_direction() {
        for l in Catalogue::builtin().languages() {
            let st = style(&l);
            for os in [Os::Windows, Os::MacOs, Os::Linux] {
                assert!(st.script == Script::Default || !fonts(st.script, os).is_empty(), "{l} on {os:?}");
            }
            let rtl = ["ar", "fa", "ur"].contains(&l.as_str());
            assert_eq!(st.direction == Direction::RightToLeft, rtl, "{l}");
        }
    }
}
