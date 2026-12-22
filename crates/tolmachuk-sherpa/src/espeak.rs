//! Text → IPA phonemes through the `espeak-ng` program, for Piper (VITS)
//! voices.
//!
//! sherpa-onnx 2.x removed its built-in espeak-ng, so a Piper voice must be
//! given phonemes. Piper voices were trained on espeak-ng IPA, so espeak-ng is
//! still the right phonemizer. Tolmachuk runs it as a **separate process**
//! (`espeak-ng -q --ipa -v <voice>`), which keeps the GPL-3.0 espeak-ng code
//! out of the Tolmachuk binary. The macOS app ships its own copy (beside
//! `tolmachukd`, its data found through [`shipped_data`]); elsewhere users
//! install it from their distribution (`apt install espeak-ng`,
//! `dnf install espeak-ng`), and a `cargo build` on macOS uses Homebrew's.
//!
//! Piper's own phonemizer keeps punctuation (it is a pause token for the
//! voice), while the espeak-ng command line drops it. So each sentence is split
//! into clauses, the clauses go to espeak-ng one per line, and the punctuation
//! is put back after each clause's phonemes.
//!
//! Cost: one short process per sentence, about 15–20 ms on a desktop CPU.

use tolmachuk_core::text::{split_clauses, Clause};
use anyhow::{bail, Context};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `espeak-ng` from `PATH`, or Homebrew's folders on macOS
/// ([`tolmachuk_core::check::find_program`], which the computer check uses
/// too).
fn default_program() -> String {
    const NAME: &str = "espeak-ng";
    tolmachuk_core::check::find_program(NAME).map_or_else(|| NAME.to_string(), |p| p.to_string_lossy().into_owned())
}

/// Where a copy of espeak-ng shipped with Tolmachuk keeps its data: the
/// folder that holds `espeak-ng-data`, beside the program (Windows, Linux
/// packages) or in the app bundle's `Contents/Resources` (macOS, the program
/// in `Contents/MacOS`). `None` for a system install, which knows its own.
pub fn shipped_data(program: &Path) -> Option<PathBuf> {
    let dir = program.parent().filter(|d| !d.as_os_str().is_empty())?;
    [dir.to_path_buf(), dir.join("../Resources")].into_iter().find(|d| d.join("espeak-ng-data").is_dir())
}

#[derive(Debug, Clone)]
pub struct Espeak {
    program: String,
    voice: String,
    /// `ESPEAK_DATA_PATH` for a shipped copy ([`shipped_data`]): its data
    /// path compiled in is the build machine's.
    data: Option<PathBuf>,
}

impl Espeak {
    /// `program`: path or name of the espeak-ng binary (default `espeak-ng`).
    /// `voice`: espeak-ng voice, e.g. `ru`, `en-us`, `uk`, `de`.
    /// Checks that the program runs, so a missing install fails at load time.
    pub fn new(program: Option<&str>, voice: &str) -> tolmachuk_core::Result<Self> {
        let program = program.map(str::to_string).unwrap_or_else(default_program);
        let e = Self { data: shipped_data(Path::new(&program)), program, voice: voice.to_string() };
        let program = &e.program;
        let out = e.command().arg("--version").output().with_context(|| {
            format!(
                "phonemizer: cannot run `{program}`; install espeak-ng (`brew install espeak-ng` on macOS, \
                 `sudo apt install espeak-ng` on Debian/Ubuntu) or set `espeak_program`"
            )
        })?;
        if !out.status.success() {
            bail!("phonemizer: `{program} --version` failed");
        }
        // espeak-ng silently falls back to English on an unknown voice, so check
        // the voice list instead of trusting the exit status.
        let list = e.command().arg("--voices").output().context("phonemizer: espeak-ng --voices")?;
        if !voice_listed(&String::from_utf8_lossy(&list.stdout), voice) {
            bail!("phonemizer: espeak-ng has no voice {voice:?} (see `espeak-ng --voices`)");
        }
        e.phonemize("test").with_context(|| format!("phonemizer: espeak-ng voice {voice:?} does not work"))?;
        Ok(e)
    }

    pub fn voice(&self) -> &str {
        &self.voice
    }

    fn command(&self) -> Command {
        let mut c = Command::new(&self.program);
        if let Some(d) = &self.data {
            c.env("ESPEAK_DATA_PATH", d);
        }
        c
    }

    /// IPA for one sentence, with clause punctuation kept, Piper style:
    /// `"Привет, мир!"` → `"prʲivʲˈet, mʲˈir!"`.
    pub fn phonemize(&self, sentence: &str) -> tolmachuk_core::Result<String> {
        let clauses = split_clauses(sentence);
        let spoken: Vec<&Clause> = clauses.iter().filter(|c| !c.text.is_empty()).collect();
        if spoken.is_empty() {
            return Ok(String::new());
        }
        let mut input = String::new();
        for c in &spoken {
            // A line break between clauses; espeak-ng answers one line per line.
            input.push_str(&c.text.replace(['\n', '\r'], " "));
            input.push('\n');
        }
        let mut child = self
            .command()
            .args(["-q", "--ipa", "-v", &self.voice])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("running {}", self.program))?;
        child.stdin.take().expect("piped stdin").write_all(input.as_bytes())?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("espeak-ng failed: {}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(merge_output(&clauses, &String::from_utf8_lossy(&out.stdout)))
    }
}

/// Put punctuation back. If espeak-ng returned exactly one line per spoken
/// clause, each clause gets its own mark; otherwise (espeak-ng split a long
/// clause itself) the phonemes are joined and only the final mark is kept.
pub fn merge_output(clauses: &[Clause], stdout: &str) -> String {
    let lines: Vec<&str> = stdout.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let spoken: Vec<&Clause> = clauses.iter().filter(|c| !c.text.is_empty()).collect();
    let mut out = String::new();
    if lines.len() == spoken.len() {
        for (clause, line) in spoken.iter().zip(&lines) {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(line);
            if let Some(p) = clause.punct {
                out.push(p);
            }
        }
    } else {
        out = lines.join(" ");
        if let Some(p) = clauses.last().and_then(|c| c.punct) {
            out.push(p);
        }
    }
    out
}

/// Whether `espeak-ng --voices` output lists `voice` as a language code, a
/// voice name or a voice file (`gmw/en-US` or `en-US`). Case-insensitive.
fn voice_listed(list: &str, voice: &str) -> bool {
    let v = voice.to_ascii_lowercase();
    list.lines().skip(1).any(|line| {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            return false;
        }
        let file = cols[4].to_ascii_lowercase();
        let file_base = file.rsplit('/').next().unwrap_or(&file).to_string();
        cols[1].eq_ignore_ascii_case(&v) || cols[3].eq_ignore_ascii_case(&v) || file == v || file_base == v
    })
}

/// espeak-ng voice for a language tag ("en" → "en-us", "pt-BR" → "pt-br").
pub fn voice_for_lang(lang: &str) -> String {
    let l = lang.to_ascii_lowercase().replace('_', "-");
    match l.as_str() {
        "en" => "en-us".into(),
        "en-gb" | "en-uk" => "en-gb".into(),
        "zh" | "zh-cn" => "cmn".into(),
        "pt" => "pt".into(),
        "pt-br" => "pt-br".into(),
        "nb" | "no" => "nb".into(),
        other => other.split('-').next().unwrap_or(other).to_string(),
    }
}

/// Unicode code points of a phoneme string, as sherpa-onnx's
/// `phoneme_codepoints` input wants them. Spaces are kept (word boundaries).
pub fn codepoints(ipa: &str) -> Vec<i32> {
    ipa.chars().map(|c| c as i32).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_punctuation_per_clause() {
        let clauses = split_clauses("Привет, как дела?");
        let ipa = merge_output(&clauses, "prʲivʲˈet\nkˈɑk dʲˈeɭa\n");
        assert_eq!(ipa, "prʲivʲˈet, kˈɑk dʲˈeɭa?");
    }

    #[test]
    fn falls_back_when_line_count_differs() {
        let clauses = split_clauses("one long clause.");
        assert_eq!(merge_output(&clauses, "wˈʌn\nlˈɔŋ klˈɔz\n"), "wˈʌn lˈɔŋ klˈɔz.");
        assert_eq!(merge_output(&[], ""), "");
    }

    #[test]
    fn voices() {
        assert_eq!(voice_for_lang("en"), "en-us");
        assert_eq!(voice_for_lang("ru"), "ru");
        assert_eq!(voice_for_lang("uk"), "uk");
        assert_eq!(voice_for_lang("pt_BR"), "pt-br");
        assert_eq!(voice_for_lang("de-AT"), "de");
        assert_eq!(codepoints("aˈb c"), vec![97, 712, 98, 32, 99]);
    }

    #[test]
    fn voice_list_parsing() {
        let list = "Pty Language       Age/Gender VoiceName          File                 Other Languages\n \
 5  cmn             --/M      Chinese_(Mandarin,_latin_as_English) sit/cmn              (zh-cmn 5)(zh 5)\n \
 2  en-us           --/M      English_(America)  gmw/en-US            (en 3)\n";
        assert!(voice_listed(list, "en-us"));
        assert!(voice_listed(list, "EN-US"));
        assert!(voice_listed(list, "gmw/en-US"));
        assert!(voice_listed(list, "cmn"));
        assert!(!voice_listed(list, "ru"));
    }

    #[test]
    fn data_of_a_shipped_copy() {
        let root = std::env::temp_dir().join(format!("tolmachuk-espeak-{}", std::process::id()));
        let app = root.join("Tolmachuk.app/Contents");
        std::fs::create_dir_all(app.join("MacOS")).unwrap();
        std::fs::create_dir_all(app.join("Resources/espeak-ng-data")).unwrap();
        let beside = root.join("bin");
        std::fs::create_dir_all(beside.join("espeak-ng-data")).unwrap();
        let found = shipped_data(&app.join("MacOS/espeak-ng")).unwrap();
        assert!(found.join("espeak-ng-data").is_dir() && found.ends_with("MacOS/../Resources"), "{found:?}");
        assert_eq!(shipped_data(&beside.join("espeak-ng")), Some(beside.clone()));
        // a system install, and a bare name
        assert_eq!(shipped_data(&root.join("elsewhere/espeak-ng")), None);
        assert_eq!(shipped_data(Path::new("espeak-ng")), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Runs only where espeak-ng is installed.
    #[test]
    fn real_espeak_if_installed() {
        let Ok(e) = Espeak::new(None, "ru") else {
            eprintln!("espeak-ng not installed, skipping");
            return;
        };
        let ipa = e.phonemize("Привет, как дела?").unwrap();
        assert!(ipa.contains(", ") && ipa.ends_with('?'), "{ipa}");
        assert!(ipa.contains('ˈ'), "stress marks expected: {ipa}");
        assert!(Espeak::new(None, "no-such-voice-xx").is_err());
    }
}
