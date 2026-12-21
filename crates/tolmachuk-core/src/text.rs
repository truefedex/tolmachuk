//! Text helpers: split text into sentences (TTS plays the first sentence while
//! the next is synthesized; MT translates sentences as one batch) and sentences
//! into clauses (so punctuation survives phonemization).

/// Sentence-final punctuation, including CJK and the ellipsis character.
const SENTENCE_END: &[char] = &['.', '!', '?', '…', '。', '！', '？', ';', '；'];
/// Clause punctuation kept as a pause in phoneme input.
const CLAUSE_END: &[char] = &[',', ':', '，', '：', '、'];

/// Split `text` into sentences of at most `max_chars` characters (0 = no limit).
/// A sentence ends after `.`/`!`/`?`/`…` (and runs of them, plus closing quotes
/// or brackets) followed by whitespace or the end of the text. Abbreviation-like
/// dots inside words ("3.14", "e.g.x") don't split. Over-long sentences are cut
/// at clause punctuation, then at spaces.
pub fn split_sentences(text: &str, max_chars: usize) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < chars.len() {
        if SENTENCE_END.contains(&chars[i]) {
            let mut j = i + 1;
            while j < chars.len()
                && (SENTENCE_END.contains(&chars[j]) || matches!(chars[j], '"' | '\'' | '»' | '”' | ')' | ']'))
            {
                j += 1;
            }
            let at_boundary = j == chars.len() || chars[j].is_whitespace() || is_cjk_punct(chars[i]);
            if at_boundary {
                push_trimmed(&mut out, chars[start..j].iter().collect());
                start = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    if start < chars.len() {
        push_trimmed(&mut out, chars[start..].iter().collect());
    }
    if max_chars == 0 {
        return out;
    }
    out.into_iter().flat_map(|s| limit_length(s, max_chars)).collect()
}

/// Where to cut the not yet spoken `rest` of a translation that is still
/// being generated, so speech can start before it is complete. Returns the
/// byte length of the piece to speak now, or None to wait for more text.
///
/// Only words followed by whitespace count: the last one may still grow. A
/// piece ends after sentence punctuation at any length; after a comma or
/// colon once it has `min_words` words (0 = never); and, with no punctuation,
/// after `max_words` words (0 = never), though not right after a short word
/// such as a preposition, unless the piece has grown 4 words past the limit.
pub fn early_chunk(rest: &str, min_words: usize, max_words: usize) -> Option<usize> {
    let mut words = 0;
    let mut start = None;
    for (i, c) in rest.char_indices() {
        if !c.is_whitespace() {
            start.get_or_insert(i);
            continue;
        }
        let Some(s) = start.take() else { continue };
        let word = &rest[s..i];
        words += 1;
        let last = word.trim_end_matches(['"', '\'', '»', '”', ')', ']']).chars().last().unwrap_or(' ');
        if SENTENCE_END.contains(&last) {
            return Some(i);
        }
        if min_words > 0 && words >= min_words && CLAUSE_END.contains(&last) {
            return Some(i);
        }
        let letters = word.chars().filter(|c| c.is_alphanumeric()).count();
        if max_words > 0 && words >= max_words && (letters >= 4 || words >= max_words + 4) {
            return Some(i);
        }
    }
    None
}

fn is_cjk_punct(c: char) -> bool {
    matches!(c, '。' | '！' | '？' | '；')
}

fn push_trimmed(out: &mut Vec<String>, s: String) {
    let t = s.trim();
    if !t.is_empty() {
        out.push(t.to_string());
    }
}

fn limit_length(s: String, max: usize) -> Vec<String> {
    if s.chars().count() <= max {
        return vec![s];
    }
    let mut parts = Vec::new();
    let mut cur = String::new();
    for clause in split_clauses(&s) {
        let piece = format!("{}{}", clause.text, clause.punct.map(String::from).unwrap_or_default());
        if !cur.is_empty() && cur.chars().count() + 1 + piece.chars().count() > max {
            parts.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&piece);
    }
    if !cur.is_empty() {
        parts.push(cur);
    }
    // A single clause can still be too long: cut at spaces.
    parts
        .into_iter()
        .flat_map(|p| {
            if p.chars().count() <= max {
                return vec![p];
            }
            let mut v = Vec::new();
            let mut cur = String::new();
            for w in p.split_whitespace() {
                if !cur.is_empty() && cur.chars().count() + 1 + w.chars().count() > max {
                    v.push(std::mem::take(&mut cur));
                }
                if !cur.is_empty() {
                    cur.push(' ');
                }
                cur.push_str(w);
            }
            if !cur.is_empty() {
                v.push(cur);
            }
            v
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clause {
    /// Clause text without its trailing punctuation.
    pub text: String,
    /// The punctuation that ended the clause, if any.
    pub punct: Option<char>,
}

/// Split one sentence into clauses at `, : ; . ! ? …` keeping the punctuation
/// separately. Empty clauses (e.g. "...") keep only their punctuation.
pub fn split_clauses(sentence: &str) -> Vec<Clause> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = sentence.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        let is_punct = CLAUSE_END.contains(&c) || SENTENCE_END.contains(&c);
        // "3,5" or "3.5": punctuation between digits is part of a number.
        let in_number = matches!(c, ',' | '.')
            && i > 0
            && i + 1 < chars.len()
            && chars[i - 1].is_ascii_digit()
            && chars[i + 1].is_ascii_digit();
        if is_punct && !in_number {
            let text = cur.trim().to_string();
            cur.clear();
            match out.last_mut() {
                // "?!" or "..." after an already closed clause: keep the first mark.
                Some(Clause { punct: Some(_), .. }) if text.is_empty() => {}
                _ => out.push(Clause { text, punct: Some(normalize_punct(c)) }),
            }
        } else {
            cur.push(c);
        }
    }
    let rest = cur.trim();
    if !rest.is_empty() {
        out.push(Clause { text: rest.to_string(), punct: None });
    }
    out
}

/// Map full-width/CJK punctuation to the ASCII mark Piper voices know.
fn normalize_punct(c: char) -> char {
    match c {
        '，' | '、' => ',',
        '：' => ':',
        '；' => ';',
        '。' => '.',
        '！' => '!',
        '？' => '?',
        '…' => '.',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentences() {
        assert_eq!(
            split_sentences("Привіт! Як справи? Добре... А в тебе?!", 0),
            vec!["Привіт!", "Як справи?", "Добре...", "А в тебе?!"]
        );
        assert_eq!(split_sentences("Pi is 3.14 today. Ok", 0), vec!["Pi is 3.14 today.", "Ok"]);
        assert_eq!(split_sentences("He said \"stop.\" Then left.", 0), vec!["He said \"stop.\"", "Then left."]);
        assert_eq!(split_sentences("  ", 0), Vec::<String>::new());
        assert_eq!(split_sentences("no punctuation at all", 0), vec!["no punctuation at all"]);
        assert_eq!(split_sentences("你好。再见！", 0), vec!["你好。", "再见！"]);
    }

    #[test]
    fn long_sentences_are_cut_at_clauses_then_spaces() {
        let s = "one two three, four five six, seven eight nine.";
        let parts = split_sentences(s, 20);
        assert_eq!(parts, vec!["one two three,", "four five six,", "seven eight nine."]);
        let parts = split_sentences("aaaa bbbb cccc dddd eeee", 10);
        assert_eq!(parts, vec!["aaaa bbbb", "cccc dddd", "eeee"]);
        for p in split_sentences(&"слово ".repeat(100), 50) {
            assert!(p.chars().count() <= 50);
        }
    }

    #[test]
    fn early_chunks() {
        let cut = |t: &str, min, max| early_chunk(t, min, max).map(|n| t[..n].trim().to_string());
        // the last word may still grow
        assert_eq!(cut("Доброе утро", 3, 6), None);
        assert_eq!(cut("Доброе утро. Спас", 3, 6).as_deref(), Some("Доброе утро."));
        // a comma ends a piece only once it is long enough
        assert_eq!(cut("Да, мы закончили перенос, и ", 3, 0).as_deref(), Some("Да, мы закончили перенос,"));
        // no punctuation: after max_words, not after a short word
        assert_eq!(
            cut("Мы закончили перенос сервиса на новую базу данных ", 3, 4).as_deref(),
            Some("Мы закончили перенос сервиса")
        );
        assert_eq!(cut("один два три в новую базу ", 0, 4).as_deref(), Some("один два три в новую"));
        assert_eq!(cut("a b c d e f g h i ", 0, 4).as_deref(), Some("a b c d e f g h"));
        assert_eq!(cut("один два три четыре пять ", 0, 0), None);
        // numbers: "2." followed by a space is a finished sentence
        assert_eq!(cut("Выросло в 2. Да", 0, 0).as_deref(), Some("Выросло в 2."));
    }

    #[test]
    fn clauses() {
        let c = split_clauses("Hello, world: it costs 3,5 dollars?!");
        assert_eq!(
            c,
            vec![
                Clause { text: "Hello".into(), punct: Some(',') },
                Clause { text: "world".into(), punct: Some(':') },
                Clause { text: "it costs 3,5 dollars".into(), punct: Some('?') },
            ]
        );
        assert_eq!(split_clauses("no end"), vec![Clause { text: "no end".into(), punct: None }]);
        assert_eq!(split_clauses("Wait…"), vec![Clause { text: "Wait".into(), punct: Some('.') }]);
    }
}
