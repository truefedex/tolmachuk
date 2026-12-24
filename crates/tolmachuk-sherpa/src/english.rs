//! Phonemes for English sentences with words Kokoro's lexicon lacks.
//!
//! sherpa-onnx looks each word up in the lexicon and silently skips what is
//! not there: numbers, names, abbreviations, and many plain forms ("minutes",
//! "that's", "results"). A sentence with such a word is turned into phonemes
//! here instead, in the notation of the lexicon (misaki's: `A` is the vowel
//! of "day", `ʧ` one letter). For each word, the first that works:
//!
//! 1. the lexicon itself;
//! 2. an ending on a word of the lexicon: -s, -'s, -ed, -ing;
//! 3. letter by letter, for abbreviations ("API");
//! 4. the `espeak-ng` program, when it is installed;
//! 5. letter by letter: hard to follow, but the listener knows a word was there.
//!
//! Numbers become words first ("10:30" → "ten thirty").

use crate::espeak::Espeak;
use anyhow::Context;
use std::collections::HashMap;
use std::path::Path;
use tolmachuk_core::text::split_clauses;

/// `word p h o n e m e s` lines, searched in place: the file is 5 MB, a map
/// of its 178,000 words would take several times that.
pub struct Lexicon {
    text: String,
    /// Where each line starts, in the order of their words.
    lines: Vec<u32>,
}

impl Lexicon {
    pub fn load(path: &Path) -> tolmachuk_core::Result<Self> {
        Ok(Self::parse(std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?))
    }

    pub fn parse(text: String) -> Self {
        let mut lines = Vec::new();
        let mut at = 0;
        for l in text.split_inclusive('\n') {
            if l.contains(' ') {
                lines.push(at as u32);
            }
            at += l.len();
        }
        lines.sort_by_key(|&o| word_at(&text, o));
        Self { text, lines }
    }

    /// The phonemes of a lower-case word.
    fn get(&self, word: &str) -> Option<String> {
        let i = self.lines.binary_search_by_key(&word, |&o| word_at(&self.text, o)).ok()?;
        let line = self.text[self.lines[i] as usize..].lines().next()?;
        Some(line.split_whitespace().skip(1).collect())
    }
}

fn word_at(text: &str, offset: u32) -> &str {
    text[offset as usize..].split(' ').next().unwrap_or_default()
}

/// Marks around a word that are not part of it.
fn bare(token: &str) -> &str {
    token.trim_matches(|c: char| !c.is_alphanumeric())
}

/// Chinese goes to the model's other lexicon, which only sherpa-onnx reads.
fn is_cjk(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

/// The phonemes of `sentence`, or `None` when sherpa-onnx can say all of it.
/// `cache` keeps what espeak-ng answered.
pub fn phonemes(
    sentence: &str,
    lexicon: &Lexicon,
    espeak: Option<&Espeak>,
    cache: &mut HashMap<String, String>,
) -> Option<String> {
    if sentence.contains(is_cjk) {
        return None;
    }
    let known = |t: &str| {
        let w = bare(t);
        // signs that are said ("%") count as words the lexicon lacks
        w.is_empty() && !t.contains(['%', '&', '+', '@', '$', '€', '£']) || lexicon.get(&w.to_lowercase()).is_some()
    };
    if sentence.split_whitespace().all(known) {
        return None;
    }
    let mut out = String::new();
    for clause in split_clauses(&numbers_to_words(sentence)) {
        for token in clause.text.split_whitespace() {
            let p = say(bare(token), lexicon, espeak, cache);
            if !p.is_empty() {
                if !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(&p);
            }
        }
        if let (Some(p), false) = (clause.punct, out.is_empty()) {
            out.push(p);
        }
    }
    Some(out)
}

fn say(word: &str, lexicon: &Lexicon, espeak: Option<&Espeak>, cache: &mut HashMap<String, String>) -> String {
    if word.is_empty() {
        return String::new();
    }
    if let Some(p) = look_up(word, lexicon).or_else(|| inflected(word, lexicon)) {
        return p;
    }
    let parts: Vec<&str> = word.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|p| !p.is_empty()).collect();
    if parts.len() != 1 || parts[0] != word {
        let said: Vec<_> = parts.iter().map(|p| say(p, lexicon, espeak, cache)).collect();
        return said.join(" ");
    }
    if let Some(p) = cache.get(word) {
        return p.clone();
    }
    let p = espeak
        .and_then(|e| match e.phonemize(word) {
            Ok(ipa) => Some(from_espeak(&ipa)).filter(|p| !p.trim().is_empty()),
            Err(e) => {
                tracing::warn!("no pronunciation for {word:?}: {e:#}");
                None
            }
        })
        .unwrap_or_else(|| spell(word, lexicon));
    tracing::debug!(word, phonemes = %p, "not in the lexicon");
    cache.insert(word.to_string(), p.clone());
    p
}

/// The lexicon's own word, or an abbreviation in capitals spelled out.
fn look_up(word: &str, lexicon: &Lexicon) -> Option<String> {
    lexicon.get(&word.to_lowercase()).or_else(|| {
        let abbreviation = (2..=5).contains(&word.len()) && word.chars().all(|c| c.is_ascii_uppercase());
        abbreviation.then(|| spell(word, lexicon))
    })
}

fn spell(word: &str, lexicon: &Lexicon) -> String {
    let letter = |c: char| {
        let p = lexicon.get(&c.to_lowercase().to_string())?;
        // "a" is there as the article, without stress: barely heard in "USA"
        Some(if p.contains('ˈ') { p } else { format!("ˈ{p}") })
    };
    word.chars().filter_map(letter).collect::<Vec<_>>().join(" ")
}

/// A word of the lexicon with a regular ending.
fn inflected(word: &str, lexicon: &Lexicon) -> Option<String> {
    // "discuss" for "discussed", "stop" for "stopped"
    let base = |stem: &str| {
        look_up(stem, lexicon).or_else(|| {
            let mut c = stem.chars().rev();
            let doubled = c.next().is_some_and(|a| a.is_alphabetic() && c.next() == Some(a));
            doubled.then(|| look_up(&stem[..stem.len() - 1], lexicon)).flatten()
        })
    };
    let with = |stem: &str, add: &str| look_up(&format!("{stem}{add}"), lexicon);

    if let Some(stem) = word.strip_suffix("'s") {
        return base(stem).or_else(|| inflected(stem, lexicon)).map(plural);
    }
    if let Some(stem) = word.strip_suffix('\'') {
        return look_up(stem, lexicon).or_else(|| inflected(stem, lexicon));
    }
    if word.ends_with("ss") {
        return None;
    }
    if let Some(stem) = word.strip_suffix('s') {
        let y = stem.strip_suffix("ie").and_then(|s| with(s, "y"));
        let es = || stem.strip_suffix('e').and_then(|s| look_up(s, lexicon));
        return y.or_else(|| look_up(stem, lexicon)).or_else(es).map(plural);
    }
    if let Some(stem) = word.strip_suffix("ed") {
        let y = stem.strip_suffix('i').and_then(|s| with(s, "y"));
        return y.or_else(|| with(stem, "e")).or_else(|| base(stem)).map(past);
    }
    if let Some(stem) = word.strip_suffix("ing") {
        return with(stem, "e").or_else(|| base(stem)).map(|p| flap(p) + "ɪŋ");
    }
    None
}

fn plural(p: String) -> String {
    let end = match p.chars().last() {
        Some('s' | 'z' | 'ʃ' | 'ʒ' | 'ʧ' | 'ʤ') => "ᵻz",
        Some('p' | 't' | 'k' | 'f' | 'θ') => "s",
        _ => "z",
    };
    p + end
}

fn past(p: String) -> String {
    match p.chars().last() {
        Some('t' | 'd') => flap(p) + "ᵻd",
        Some('p' | 'k' | 'f' | 'θ' | 's' | 'ʃ' | 'ʧ') => p + "t",
        _ => p + "d",
    }
}

/// American `t` between vowels, as the lexicon has it: "meeting" is `mˈiɾɪŋ`.
fn flap(p: String) -> String {
    let mut c = p.chars().rev();
    let after_vowel = c.next() == Some('t') && c.next().is_some_and(|v| "AIOWYiuæɑɔəɛɜɪʊʌɹ".contains(v));
    match p.strip_suffix('t') {
        Some(stem) if after_vowel => format!("{stem}ɾ"),
        _ => p,
    }
}

/// espeak-ng's American IPA in the lexicon's notation.
fn from_espeak(ipa: &str) -> String {
    const MAP: [(&str, &str); 17] = [
        ("ʔn", "tᵊn"),
        ("aɪ", "I"),
        ("aʊ", "W"),
        ("eɪ", "A"),
        ("oʊ", "O"),
        ("ɔɪ", "Y"),
        ("tʃ", "ʧ"),
        ("dʒ", "ʤ"),
        ("əl", "ᵊl"),
        ("ɚ", "əɹ"),
        ("ɜː", "ɜɹ"),
        ("ɐ", "ə"),
        ("r", "ɹ"),
        ("x", "k"),
        ("ʔ", "t"),
        ("ː", ""),
        ("\u{0329}", ""), // syllabic mark
    ];
    MAP.iter().fold(ipa.trim().to_string(), |s, (from, to)| s.replace(from, to))
}

// ------------------------------------------------------------- numbers ----

const ONES: [&str; 20] = [
    "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen",
];
const TENS: [&str; 10] = ["", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety"];

fn cardinal(n: u64) -> String {
    let join = |head: String, rest: u64| if rest == 0 { head } else { format!("{head} {}", cardinal(rest)) };
    match n {
        0..=19 => ONES[n as usize].into(),
        20..=99 => join(TENS[n as usize / 10].into(), n % 10),
        100..=999 => join(format!("{} hundred", cardinal(n / 100)), n % 100),
        1_000..=999_999 => join(format!("{} thousand", cardinal(n / 1_000)), n % 1_000),
        1_000_000..=999_999_999 => join(format!("{} million", cardinal(n / 1_000_000)), n % 1_000_000),
        _ => join(format!("{} billion", cardinal(n / 1_000_000_000)), n % 1_000_000_000),
    }
}

fn digits(s: &str) -> String {
    let d: Vec<_> = s.chars().filter_map(|c| c.to_digit(10)).map(|d| ONES[d as usize]).collect();
    d.join(" ")
}

/// A whole number as written: "1,250", "1995" (a year), "007" (digits).
fn whole(s: &str) -> String {
    let plain: String = s.chars().filter(|c| *c != ',').collect();
    match plain.parse::<u64>() {
        _ if plain.len() > 1 && plain.starts_with('0') || plain.len() > 12 => digits(&plain),
        Ok(n @ 1100..=1999) if !s.contains(',') => match n % 100 {
            0 => format!("{} hundred", cardinal(n / 100)),
            r @ 1..=9 => format!("{} oh {}", cardinal(n / 100), cardinal(r)),
            r => format!("{} {}", cardinal(n / 100), cardinal(r)),
        },
        Ok(n) => cardinal(n),
        Err(_) => digits(&plain),
    }
}

fn ordinal(s: &str) -> String {
    let words = whole(s);
    let (head, last) = words.rsplit_once(' ').map_or(("", words.as_str()), |(h, l)| (h, l));
    let last = match last {
        "one" => "first".into(),
        "two" => "second".into(),
        "three" => "third".into(),
        "five" => "fifth".into(),
        "eight" => "eighth".into(),
        "nine" => "ninth".into(),
        "twelve" => "twelfth".into(),
        l => l.strip_suffix('y').map_or_else(|| format!("{l}th"), |l| format!("{l}ieth")),
    };
    format!("{head} {last}").trim().to_string()
}

/// Numbers and the signs around them as words; the rest is kept.
fn numbers_to_words(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let digit = |i: usize| c.get(i).is_some_and(char::is_ascii_digit);
    let run = |mut i: usize| {
        while digit(i) {
            i += 1;
        }
        i
    };
    let string = |a: usize, b: usize| c[a..b].iter().collect::<String>();
    let mut out = String::new();
    let mut i = 0;
    // a currency sign is said after its number
    let mut currency = None;
    while i < c.len() {
        if !digit(i) {
            match c[i] {
                '$' if digit(i + 1) => currency = Some("dollar"),
                '€' if digit(i + 1) => currency = Some("euro"),
                '£' if digit(i + 1) => currency = Some("pound"),
                '-' | '−' if digit(i + 1) && (i == 0 || c[i - 1].is_whitespace()) => out.push_str("minus "),
                '%' => out.push_str(" percent "),
                '&' => out.push_str(" and "),
                '+' => out.push_str(" plus "),
                '@' => out.push_str(" at "),
                other => out.push(other),
            }
            i += 1;
            continue;
        }
        // "MP3", "10am": the number is a word of its own
        if out.ends_with(|c: char| c.is_alphanumeric()) {
            out.push(' ');
        }
        let start = i;
        i = run(i);
        // thousands: "1,250"
        while c.get(i) == Some(&',') && run(i + 1) == i + 4 {
            i += 4;
        }
        let number = string(start, i);
        let suffix = string(i, (i + 2).min(c.len())).to_lowercase();
        let ends = !c.get(i + 2).is_some_and(|c| c.is_alphanumeric());
        if c.get(i) == Some(&':') && run(i + 1) == i + 3 {
            // the time
            let minutes = string(i + 1, i + 3);
            out.push_str(&whole(number.trim_start_matches('0').get(..).filter(|n| !n.is_empty()).unwrap_or("0")));
            match minutes.as_str() {
                "00" => {}
                m if m.starts_with('0') => out.push_str(&format!(" oh {}", digits(&m[1..]))),
                m => out.push_str(&format!(" {}", whole(m))),
            }
            i += 3;
        } else if c.get(i) == Some(&'.') && digit(i + 1) {
            let end = run(i + 1);
            out.push_str(&format!("{} point {}", whole(&number), digits(&string(i + 1, end))));
            i = end;
        } else if ends && matches!(suffix.as_str(), "st" | "nd" | "rd" | "th") {
            out.push_str(&ordinal(&number));
            i += 2;
        } else {
            out.push_str(&whole(&number));
        }
        if let Some(unit) = currency.take() {
            // "$3 million": the unit follows the million
            let rest = string(i, c.len());
            let scale = ["million", "billion", "thousand"]
                .into_iter()
                .find(|s| rest.trim_start().to_lowercase().starts_with(s));
            if let Some(s) = scale {
                out.push_str(&format!(" {s}"));
                i += rest.len() - rest.trim_start().len() + s.len();
            }
            let one = number == "1" && scale.is_none();
            out.push_str(&format!(" {unit}{}", if one { "" } else { "s" }));
        }
        if c.get(i).is_some_and(|c| c.is_alphanumeric()) {
            out.push(' ');
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lexicon() -> Lexicon {
        Lexicon::parse(
            "question k w ˈ ɛ s ʧ ᵊ n\na A\nthat ð æ t\ndiscuss d ɪ s k ˈ ʌ s\ncity s ˈ ɪ ɾ i\nbox b ˈ ɑ k s\n\
             translate t ɹ æ n z l ˈ A t\nstop s t ˈ ɑ p\ndeploy d ə p l ˈ Y\np p ˈ i\ni ˈ I\nten t ˈ ɛ n\n\
             thirty θ ˈ ɜ ɹ ɾ i\nservice s ˈ ɜ ɹ v ə s\nwell-known w ˌ ɛ l n ˈ O n\nx ˈ ɛ k s\nat æ t\n"
                .into(),
        )
    }

    fn say_all(text: &str) -> Option<String> {
        phonemes(text, &lexicon(), None, &mut HashMap::new())
    }

    #[test]
    fn known_sentences_stay_with_the_model() {
        assert_eq!(say_all("A question, that well-known box."), None);
        assert_eq!(say_all("\"Stop!\""), None);
        assert_eq!(say_all("你好 questions"), None);
        assert!(say_all("A question & a box").is_some());
    }

    #[test]
    fn regular_endings() {
        let l = lexicon();
        for (word, want) in [
            ("questions", "kwˈɛsʧᵊnz"),
            ("that's", "ðæts"),
            ("boxes", "bˈɑksᵻz"),
            ("cities", "sˈɪɾiz"),
            ("services", "sˈɜɹvəsᵻz"),
            ("service's", "sˈɜɹvəsᵻz"),
            ("discussed", "dɪskˈʌst"),
            ("deployed", "dəplˈYd"),
            ("translated", "tɹænzlˈAɾᵻd"),
            ("translating", "tɹænzlˈAɾɪŋ"),
            ("stopped", "stˈɑpt"),
            ("stopping", "stˈɑpɪŋ"),
            ("questions'", "kwˈɛsʧᵊnz"),
        ] {
            assert_eq!(inflected(word, &l).as_deref(), Some(want), "{word}");
        }
        assert_eq!(inflected("kubernetes", &l), None);
        assert_eq!(inflected("boss", &l), None);
        assert_eq!(inflected("s", &l), None);
        assert_eq!(inflected("'s", &l), None);
    }

    #[test]
    fn words_keep_their_place_and_marks() {
        assert_eq!(say_all("That's a question, API?").unwrap(), "ðæts A kwˈɛsʧᵊn, ˈA pˈi ˈI?");
        assert_eq!(say_all("Stop at 10:30.").unwrap(), "stˈɑp æt tˈɛn θˈɜɹɾi.");
        // without espeak-ng an unknown word is spelled, not lost
        assert_eq!(say_all("Stop Pixi").unwrap(), "stˈɑp pˈi ˈI ˈɛks ˈI");
        // parts of a compound the lexicon does not have
        assert_eq!(say_all("(box/questions)").unwrap(), "bˈɑks kwˈɛsʧᵊnz");
        assert_eq!(say_all("APIs").unwrap(), "ˈA pˈi ˈIz");
    }

    #[test]
    fn numbers() {
        for (text, want) in [
            ("250 dollars", "two hundred fifty dollars"),
            ("15% less", "fifteen percent  less"),
            ("at 10:30, or 9:05", "at ten thirty, or nine oh five"),
            ("at 14:00.", "at fourteen."),
            ("00:15", "zero fifteen"),
            ("3.5 million", "three point five million"),
            ("1,250,300", "one million two hundred fifty thousand three hundred"),
            ("In 1995 and 2026.", "In nineteen ninety five and two thousand twenty six."),
            ("1905, 1900", "nineteen oh five, nineteen hundred"),
            ("$5, $1 and €20", "five dollars, one dollar and twenty euros"),
            ("$3 million.", "three million dollars."),
            ("$3.5 million", "three point five million dollars"),
            ("the 21st, 2nd and 30th", "the twenty first, second and thirtieth"),
            ("007", "zero zero seven"),
            ("-5 degrees", "minus five degrees"),
            ("5-10", "five-ten"),
            ("MP3 at 10am", "MP three at ten am"),
            ("1, 2, 3.", "one, two, three."),
            ("no numbers", "no numbers"),
            ("99999999999999", "nine nine nine nine nine nine nine nine nine nine nine nine nine nine"),
        ] {
            assert_eq!(numbers_to_words(text), want);
        }
    }

    #[test]
    fn espeak_in_the_lexicons_notation() {
        assert_eq!(from_espeak("kwˈɛstʃənz"), "kwˈɛsʧənz");
        assert_eq!(from_espeak("ɡˈɪthʌb"), "ɡˈɪthʌb");
        assert_eq!(from_espeak("kˌuːbɚnˈɛɾiːz"), "kˌubəɹnˈɛɾiz");
        assert_eq!(from_espeak("dʒˈoʊ wˈaɪfaɪ"), "ʤˈO wˈIfI");
    }
}
