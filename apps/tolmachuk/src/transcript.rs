//! How the conversation is shown, copied and saved: which text of a line
//! is on screen in each view, when it is greyed, the marks, the time, and
//! the text file. Plain Rust, so it is tested without a window.

use chrono::TimeZone;
use tolmachuk_client::conversation::ConvLine;
use tolmachuk_core::config::Direction;
use tolmachuk_core::lang::Lang;
use tolmachuk_core::setup::OUTGOING_SESSION;

use crate::strings as s;

/// The *Show in* switch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// My lines as I said them, theirs translated (the default).
    Mine,
    /// My lines translated, theirs as they said them.
    Theirs,
}

/// Whether the translation was heard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    /// Translation fell too far behind: this phrase was only shown.
    NotSpoken,
    /// Part of it was spoken, the rest skipped.
    PartlySpoken,
}

/// One line as the view shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub me: bool,
    pub time: String,
    pub text: String,
    /// The language `text` is in (font and writing direction).
    pub lang: Lang,
    /// Not final yet, or the original standing in for a translation to come.
    pub grey: bool,
    /// The original stands in for a translation there is not (yet).
    pub original: bool,
    pub mark: Mark,
}

/// I said it (an outgoing session). A session without a direction counts
/// as mine only under the setup's own name for it.
pub fn is_mine(l: &ConvLine) -> bool {
    l.direction.map_or(l.session == OUTGOING_SESSION, |d| d == Direction::Outgoing)
}

/// "14:03:12" in `tz`.
pub fn clock<Tz: TimeZone>(time_ms: u64, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    tz.timestamp_millis_opt(time_ms as i64).single().map(|t| t.format("%H:%M:%S").to_string()).unwrap_or_default()
}

/// The text of `l` in the language `show` asks for, its language, whether
/// it is greyed, and whether it is the original standing in.
fn text(l: &ConvLine, translated: bool) -> (String, Lang, bool, bool) {
    let source = (l.source.trim(), &l.source_lang, !l.source_final, false);
    let translation = (l.translation.trim(), &l.target_lang, !l.translation_final, false);
    let (text, lang, grey, original) = match (translated, source.0.is_empty(), translation.0.is_empty()) {
        (true, _, false) | (false, true, false) => translation,
        // the translation is still to come: the original stands in, greyed
        (true, false, true) => (source.0, source.1, true, true),
        _ => source,
    };
    (text.to_string(), lang.clone(), grey, original)
}

pub fn row<Tz: TimeZone>(l: &ConvLine, show: Show, tz: &Tz) -> Row
where
    Tz::Offset: std::fmt::Display,
{
    let me = is_mine(l);
    let translated = me == (show == Show::Theirs);
    let (text, lang, grey, original) = text(l, translated);
    let mark = match (l.skipped, l.spoken) {
        (true, false) => Mark::NotSpoken,
        (true, true) => Mark::PartlySpoken,
        _ => Mark::None,
    };
    Row { me, time: clock(l.time_ms, tz), text, lang, grey, original, mark }
}

/// The conversation as text, for *Copy all* and *Save…*: one line per
/// phrase, `[14:03:12] Me: …`, in the language `show` asks for. With
/// `both`, the other language follows in brackets on the next line. Lines
/// still being heard are left out; a phrase with no translation, asked for
/// in the translation's language, is written as said and marked.
pub fn to_text<'a, Tz: TimeZone>(lines: impl IntoIterator<Item = &'a ConvLine>, show: Show, both: bool, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let mut out = String::new();
    for l in lines.into_iter().filter(|l| l.is_settled()) {
        let r = row(l, show, tz);
        if r.text.is_empty() {
            continue;
        }
        let who = if r.me { s::ME() } else { s::THEM() };
        out.push_str(&format!("[{}] {who}: {}", r.time, r.text));
        if r.original {
            out.push_str(&format!(" [{}]", s::NOT_TRANSLATED()));
        }
        match r.mark {
            Mark::NotSpoken => out.push_str(&format!(" [{}]", s::NOT_SPOKEN())),
            Mark::PartlySpoken => out.push_str(&format!(" [{}]", s::PARTLY_SPOKEN())),
            Mark::None => {}
        }
        out.push('\n');
        if both {
            let other = row(l, if show == Show::Mine { Show::Theirs } else { Show::Mine }, tz);
            if !other.grey && !other.text.is_empty() && other.text != r.text {
                out.push_str(&format!("{:width$}({})\n", "", other.text, width = r.time.len() + 3));
            }
        }
    }
    out
}

/// "Tolmachuk 2026-12-16 14-03.txt"
pub fn file_name<Tz: TimeZone>(now: &chrono::DateTime<Tz>) -> String
where
    Tz::Offset: std::fmt::Display,
{
    now.format("Tolmachuk %Y-%m-%d %H-%M.txt").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, Utc};

    fn line(dir: Direction, source: &str, translation: &str) -> ConvLine {
        let (src, dst) = if dir == Direction::Outgoing { ("ru", "en") } else { ("en", "ru") };
        let mut l = ConvLine::new(if dir == Direction::Outgoing { "me-to-them" } else { "them-to-me" });
        l.direction = Some(dir);
        l.time_ms = 1_765_893_792_000; // 2025-12-16 14:03:12 UTC
        l.source_lang = Lang::new(src);
        l.target_lang = Lang::new(dst);
        l.source = source.into();
        l.translation = translation.into();
        l.source_final = !source.is_empty();
        l.translation_final = !translation.is_empty();
        l
    }

    #[test]
    fn the_switch_flips_every_line() {
        let mine = line(Direction::Outgoing, "Привет", "Hello");
        let theirs = line(Direction::Incoming, "How are you?", "Как дела?");
        let shown = |l: &ConvLine, show| {
            let r = row(l, show, &Utc);
            (r.text, r.lang.as_str().to_string(), r.grey)
        };
        assert_eq!(shown(&mine, Show::Mine), ("Привет".into(), "ru".into(), false));
        assert_eq!(shown(&theirs, Show::Mine), ("Как дела?".into(), "ru".into(), false));
        assert_eq!(shown(&mine, Show::Theirs), ("Hello".into(), "en".into(), false));
        assert_eq!(shown(&theirs, Show::Theirs), ("How are you?".into(), "en".into(), false));
        assert!(row(&mine, Show::Mine, &Utc).me && !row(&theirs, Show::Mine, &Utc).me);
    }

    #[test]
    fn waiting_and_partial_text_is_grey() {
        // my phrase heard, its translation still coming: the original, greyed
        let waiting = line(Direction::Outgoing, "Привет", "");
        let r = row(&waiting, Show::Theirs, &Utc);
        assert_eq!((r.text.as_str(), r.lang.as_str(), r.grey, r.original), ("Привет", "ru", true, true));
        assert!(!row(&waiting, Show::Mine, &Utc).original);
        // a translation still being written is greyed
        let mut partial = line(Direction::Incoming, "Hi", "При");
        partial.translation_final = false;
        assert!(row(&partial, Show::Mine, &Utc).grey);
        assert!(!row(&partial, Show::Theirs, &Utc).grey, "its source is final");
        // S2S gives no source: the translation stands in for it
        let s2s = line(Direction::Outgoing, "", "Hello");
        assert_eq!(row(&s2s, Show::Mine, &Utc).text, "Hello");
        // a direction-less line counts as mine under the setup's name
        let mut old = line(Direction::Outgoing, "a", "b");
        old.direction = None;
        assert!(is_mine(&old));
        old.session = "custom".into();
        assert!(!is_mine(&old));
    }

    #[test]
    fn marks() {
        let mut l = line(Direction::Outgoing, "Раз", "One");
        assert_eq!(row(&l, Show::Mine, &Utc).mark, Mark::None);
        l.skipped = true;
        assert_eq!(row(&l, Show::Mine, &Utc).mark, Mark::NotSpoken);
        l.spoken = true;
        assert_eq!(row(&l, Show::Mine, &Utc).mark, Mark::PartlySpoken);
    }

    #[test]
    fn time_and_file_name() {
        let kyiv = FixedOffset::east_opt(2 * 3600).unwrap();
        assert_eq!(clock(1_765_893_792_000, &Utc), "14:03:12");
        assert_eq!(clock(1_765_893_792_000, &kyiv), "16:03:12");
        let now = Utc.timestamp_millis_opt(1_765_893_792_000).unwrap();
        assert_eq!(file_name(&now), "Tolmachuk 2025-12-16 14-03.txt");
    }

    #[test]
    fn text_file() {
        let mine = line(Direction::Outgoing, "Привет", "Hello");
        let mut theirs = line(Direction::Incoming, "How are you?", "Как дела?");
        theirs.time_ms += 4_000;
        theirs.skipped = true;
        let mut heard = line(Direction::Incoming, "Wait", "");
        heard.source_final = false; // still partial: left out
        let lines = [mine, theirs, heard];
        assert_eq!(
            to_text(&lines, Show::Mine, false, &Utc),
            "[14:03:12] Me: Привет\n[14:03:16] Them: Как дела? [not spoken]\n"
        );
        assert_eq!(
            to_text(&lines, Show::Theirs, true, &Utc),
            "[14:03:12] Me: Hello\n           (Привет)\n[14:03:16] Them: How are you? [not spoken]\n           (Как дела?)\n"
        );
        // a line with no translation yet has nothing to add in brackets
        let only = [line(Direction::Outgoing, "Гм.", "")];
        assert_eq!(to_text(&only, Show::Mine, true, &Utc), "[14:03:12] Me: Гм.\n");
        // asked for in English, it is written as said, and marked
        assert_eq!(to_text(&only, Show::Theirs, false, &Utc), "[14:03:12] Me: Гм. [not translated]\n");
    }
}
