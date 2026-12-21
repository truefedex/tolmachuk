//! Data shared by the UI prototypes: a fake live conversation (what the
//! daemon's transcript would give the app), a model list for the download
//! screen, and text samples in many scripts. No UI code here.
//!
//! My language is Russian, theirs is English. A line keeps both texts:
//! `mine` (in my language) and `theirs` (in theirs). For my lines `mine` is
//! what I said and `theirs` its translation; for their lines the reverse.
//! An empty side is not there yet (still being recognized or translated).

use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Line {
    pub me: bool,
    pub time: String,
    pub mine: String,
    pub theirs: String,
    /// Still being recognized.
    pub partial: bool,
    /// False if the translation was only shown, not spoken (fell behind).
    pub spoken: bool,
}

impl Line {
    /// The text to show in the chosen language, and whether it is greyed
    /// (partial, or the other language shown while the translation comes).
    pub fn display(&self, theirs: bool) -> (&str, bool) {
        let (want, other) = if theirs { (&self.theirs, &self.mine) } else { (&self.mine, &self.theirs) };
        if want.is_empty() {
            (other, true)
        } else {
            (want, self.partial)
        }
    }
}

struct Phrase {
    me: bool,
    source: &'static str,
    translation: &'static str,
    spoken: bool,
}

const fn p(me: bool, source: &'static str, translation: &'static str, spoken: bool) -> Phrase {
    Phrase { me, source, translation, spoken }
}

const SCRIPT: &[Phrase] = &[
    p(true, "Добрый день! Вы меня хорошо слышите?", "Good afternoon! Can you hear me well?", true),
    p(false, "Yes, I can hear you perfectly. Shall we start with next week's schedule?", "Да, я вас прекрасно слышу. Начнём с расписания на следующую неделю?", true),
    p(true, "Давайте. Мне удобно в понедельник после обеда или во вторник утром.", "Sure. Monday afternoon or Tuesday morning works for me.", true),
    p(false, "Tuesday at ten is fine for us. I'll send an invitation for the call.", "Вторник в десять нам подходит. Я пришлю приглашение на звонок.", true),
    p(true, "Отлично. Нужно ли что-то подготовить к встрече?", "Great. Should I prepare anything for the meeting?", true),
    p(false, "Please bring the latest figures for the third quarter and a short summary of the open issues.", "Пожалуйста, принесите последние цифры за третий квартал и краткое описание открытых вопросов.", false),
    p(true, "Хорошо, я всё пришлю заранее, в понедельник вечером.", "Okay, I will send everything in advance, on Monday evening.", true),
    p(false, "Perfect. Thank you, and have a good day!", "Отлично. Спасибо, и хорошего дня!", true),
];

fn now_hms() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

fn finished(ph: &Phrase, time: String) -> Line {
    let (mine, theirs) = if ph.me { (ph.source, ph.translation) } else { (ph.translation, ph.source) };
    Line { me: ph.me, time, mine: mine.into(), theirs: theirs.into(), partial: false, spoken: ph.spoken }
}

enum Stage {
    Pause { until: Instant },
    Speaking { words: usize, next: Instant },
    Translating { at: Instant },
}

/// Lines that changed since the last call: everything from `from` on.
/// `reset`: the view must drop what it has first.
#[derive(Debug, Clone, Serialize)]
pub struct Changes {
    pub reset: bool,
    pub from: usize,
    pub lines: Vec<Line>,
}

/// A conversation that goes on by itself: words appear one by one, then the
/// translation, then a pause, phrase after phrase.
pub struct Feed {
    lines: Vec<Line>,
    next: usize,
    stage: Stage,
    dirty_from: Option<usize>,
    reset: bool,
}

impl Default for Feed {
    fn default() -> Self {
        Self::new()
    }
}

impl Feed {
    /// Starts with the first four phrases already said.
    pub fn new() -> Self {
        let lines = SCRIPT[..4].iter().map(|ph| finished(ph, now_hms())).collect();
        Self {
            lines,
            next: 4,
            stage: Stage::Pause { until: Instant::now() + Duration::from_millis(800) },
            dirty_from: Some(0),
            reset: true,
        }
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }

    fn touch(&mut self, i: usize) {
        self.dirty_from = Some(self.dirty_from.map_or(i, |d| d.min(i)));
    }

    /// Moves the conversation on; call often (every 100 ms).
    pub fn tick(&mut self, now: Instant) {
        let ph = &SCRIPT[self.next % SCRIPT.len()];
        match self.stage {
            Stage::Pause { until } if now >= until => {
                self.lines.push(Line {
                    me: ph.me,
                    time: now_hms(),
                    mine: String::new(),
                    theirs: String::new(),
                    partial: true,
                    spoken: true,
                });
                self.stage = Stage::Speaking { words: 0, next: now };
            }
            Stage::Speaking { words, next } if now >= next => {
                let all: Vec<&str> = ph.source.split(' ').collect();
                let words = words + 1;
                let text = all[..words.min(all.len())].join(" ");
                let i = self.lines.len() - 1;
                let line = &mut self.lines[i];
                if ph.me {
                    line.mine = text;
                } else {
                    line.theirs = text;
                }
                if words >= all.len() {
                    line.partial = false;
                    self.stage = Stage::Translating { at: now + Duration::from_millis(700) };
                } else {
                    self.stage = Stage::Speaking { words, next: now + Duration::from_millis(260) };
                }
                self.touch(i);
            }
            Stage::Translating { at } if now >= at => {
                let i = self.lines.len() - 1;
                let line = &mut self.lines[i];
                if ph.me {
                    line.theirs = ph.translation.into();
                } else {
                    line.mine = ph.translation.into();
                }
                line.spoken = ph.spoken;
                self.next += 1;
                self.stage = Stage::Pause { until: now + Duration::from_millis(1500) };
                self.touch(i);
            }
            _ => {}
        }
    }

    /// Translation stopped: a phrase still being recognized is dropped.
    pub fn stop(&mut self) {
        if matches!(self.stage, Stage::Speaking { .. }) {
            self.lines.pop();
            self.reset = true;
        } else if matches!(self.stage, Stage::Translating { .. }) {
            self.next += 1;
        }
        self.stage = Stage::Pause { until: Instant::now() + Duration::from_millis(800) };
    }

    pub fn clear(&mut self) {
        self.lines.clear();
        self.reset = true;
    }

    /// Appends `n` finished lines at once (to see how the view copes).
    pub fn add_bulk(&mut self, n: usize) {
        let from = self.lines.len();
        let t = now_hms();
        for k in 0..n {
            self.lines.push(finished(&SCRIPT[(self.next + k) % SCRIPT.len()], t.clone()));
        }
        self.touch(from);
    }

    pub fn take_changes(&mut self) -> Option<Changes> {
        if self.reset {
            self.reset = false;
            self.dirty_from = None;
            return Some(Changes { reset: true, from: 0, lines: self.lines.clone() });
        }
        let from = self.dirty_from.take()?;
        Some(Changes { reset: false, from, lines: self.lines[from..].to_vec() })
    }

    /// The conversation as plain text, in my language or theirs, or both.
    pub fn to_text(&self, theirs: bool, both: bool) -> String {
        let mut out = String::new();
        for l in self.lines.iter().filter(|l| !l.partial) {
            let who = if l.me { "Me" } else { "Them" };
            let (text, _) = l.display(theirs);
            out.push_str(&format!("[{}] {who}: {text}\n", l.time));
            if both {
                let (other, grey) = l.display(!theirs);
                if !grey {
                    out.push_str(&format!("{:width$}({other})\n", "", width = l.time.len() + 3));
                }
            }
        }
        out
    }
}

/// "Tolmachuk 2026-12-16 14-03.txt"
pub fn default_file_name() -> String {
    chrono::Local::now().format("Tolmachuk %Y-%m-%d %H-%M.txt").to_string()
}

/// One row of the "these models will be downloaded" table. Sizes are the
/// estimates from download-models.sh.
#[derive(Debug, Clone, Serialize)]
pub struct ModelRow {
    pub role: &'static str,
    pub name: &'static str,
    pub languages: &'static str,
    pub bytes: u64,
    pub license: &'static str,
    pub license_url: &'static str,
    pub source: &'static str,
    pub source_url: &'static str,
}

const MB: u64 = 1_000_000;

pub fn models() -> Vec<ModelRow> {
    vec![
        ModelRow {
            role: "Speech recognition",
            name: "Nemotron 3.5 ASR Streaming 0.6B",
            languages: "Russian, English and 33 more",
            bytes: 700 * MB,
            license: "NVIDIA Open Model License",
            license_url: "https://www.nvidia.com/en-us/agreements/enterprise-software/nvidia-open-model-license/",
            source: "GitHub: k2-fsa/sherpa-onnx",
            source_url: "https://github.com/k2-fsa/sherpa-onnx/releases/tag/asr-models",
        },
        ModelRow {
            role: "Translation",
            name: "quickmt Russian → English",
            languages: "Russian → English",
            bytes: 410 * MB,
            license: "CC-BY-4.0",
            license_url: "https://creativecommons.org/licenses/by/4.0/",
            source: "Hugging Face: quickmt",
            source_url: "https://huggingface.co/quickmt/quickmt-ru-en",
        },
        ModelRow {
            role: "Translation",
            name: "quickmt English → Russian",
            languages: "English → Russian",
            bytes: 400 * MB,
            license: "CC-BY-4.0",
            license_url: "https://creativecommons.org/licenses/by/4.0/",
            source: "Hugging Face: quickmt",
            source_url: "https://huggingface.co/quickmt/quickmt-en-ru",
        },
        ModelRow {
            role: "Voice",
            name: "Kokoro 82M",
            languages: "English",
            bytes: 330 * MB,
            license: "Apache-2.0",
            license_url: "https://www.apache.org/licenses/LICENSE-2.0",
            source: "GitHub: k2-fsa/sherpa-onnx",
            source_url: "https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models",
        },
        ModelRow {
            role: "Voice",
            name: "Piper ru_RU irina (medium)",
            languages: "Russian",
            bytes: 65 * MB,
            license: "See the voice's model card",
            license_url: "https://huggingface.co/rhasspy/piper-voices",
            source: "GitHub: k2-fsa/sherpa-onnx",
            source_url: "https://github.com/k2-fsa/sherpa-onnx/releases/tag/tts-models",
        },
    ]
}

pub fn human_size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.1} GB", bytes as f64 / 1e9)
    } else {
        format!("{} MB", bytes / MB)
    }
}

/// A fake download of all models in about `secs` seconds: (model index,
/// that model's fraction, overall fraction) after `elapsed`.
pub fn fake_progress(elapsed: Duration, secs: f64) -> (usize, f64, f64) {
    let rows = models();
    let total: u64 = rows.iter().map(|m| m.bytes).sum();
    let done = ((elapsed.as_secs_f64() / secs).min(1.0) * total as f64) as u64;
    let mut before = 0;
    for (i, m) in rows.iter().enumerate() {
        if done < before + m.bytes {
            return (i, (done - before) as f64 / m.bytes as f64, done as f64 / total as f64);
        }
        before += m.bytes;
    }
    (rows.len(), 1.0, 1.0)
}

/// The same sentence in many scripts, for the "Text test" page: mixed
/// right-to-left and left-to-right text, joined and combining scripts.
pub fn script_samples() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Ukrainian", "Привіт! Зустрінемося завтра о 10:30 у Zoom."),
        ("Greek", "Γεια σας! Τα λέμε αύριο στις 10:30 στο Zoom."),
        ("Georgian", "გამარჯობა! ხვალ 10:30-ზე Zoom-ში შევხვდეთ."),
        ("Chinese", "你好！我们明天上午10:30在Zoom上见。"),
        ("Japanese", "こんにちは。明日の10:30にZoomで会いましょう。"),
        ("Korean", "안녕하세요! 내일 10:30에 Zoom에서 만나요."),
        ("Hindi", "नमस्ते! कल सुबह 10:30 बजे Zoom पर मिलते हैं।"),
        ("Thai", "สวัสดีครับ พรุ่งนี้เจอกันเวลา 10:30 น. ทาง Zoom"),
        ("Arabic", "مرحبا! لنلتقِ غدًا في الساعة 10:30 على Zoom."),
        ("Hebrew", "שלום! ניפגש מחר ב-10:30 ב-Zoom."),
        ("Persian", "سلام! فردا ساعت ۱۰:۳۰ در Zoom همدیگر را می‌بینیم."),
    ]
}

/// Han characters look different in Chinese and Japanese, and a fallback font
/// picked by script alone can lack some of them. A real app maps each line's
/// language code to a font family per OS (Windows and macOS here; Linux
/// would ask fontconfig for Noto CJK).
pub fn font_for(language: &str) -> &'static str {
    if cfg!(target_os = "macos") {
        match language {
            "Chinese" => "PingFang SC",
            "Japanese" => "Hiragino Sans",
            "Korean" => "Apple SD Gothic Neo",
            _ => "",
        }
    } else {
        match language {
            "Chinese" => "Microsoft YaHei UI",
            "Japanese" => "Yu Gothic UI",
            "Korean" => "Malgun Gothic",
            _ => "",
        }
    }
}

/// Right-to-left by its first strong character (Hebrew, Arabic scripts).
/// A real app would use the language code, or unicode-bidi.
pub fn is_rtl(text: &str) -> bool {
    for c in text.chars() {
        let u = c as u32;
        if matches!(u, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF) {
            return true;
        }
        if c.is_alphabetic() {
            return false;
        }
    }
    false
}

/// Saves RGBA pixels (snapshot modes of the prototypes).
pub fn save_png(path: &std::path::Path, width: u32, height: u32, rgba: &[u8]) {
    image::save_buffer(path, rgba, width, height, image::ExtendedColorType::Rgba8).expect("png written");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feed_runs_and_formats() {
        let mut f = Feed::new();
        let t0 = Instant::now();
        let c = f.take_changes().unwrap();
        assert!(c.reset && c.lines.len() == 4);
        for i in 0..200 {
            f.tick(t0 + Duration::from_millis(100 * i));
        }
        assert!(f.lines().len() > 4);
        let ch = f.take_changes().unwrap();
        assert!(!ch.reset && ch.from >= 4);
        let text = f.to_text(false, true);
        assert!(text.contains("Me: Добрый день!") && text.contains("(Good afternoon!"), "{text}");
        assert!(f.to_text(true, false).contains("Them: Yes, I can hear you"));
    }

    #[test]
    fn display_falls_back_greyed() {
        let l = Line { me: true, time: "1".into(), mine: "Привет".into(), theirs: String::new(), partial: false, spoken: true };
        assert_eq!(l.display(true), ("Привет", true));
        assert_eq!(l.display(false), ("Привет", false));
    }

    #[test]
    fn progress_ends_at_one() {
        assert_eq!(fake_progress(Duration::from_secs(100), 6.0).2, 1.0);
        assert_eq!(fake_progress(Duration::ZERO, 6.0).0, 0);
    }
}
