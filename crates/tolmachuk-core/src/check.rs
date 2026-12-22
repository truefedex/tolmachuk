//! The computer check: is this computer fast enough for the chosen models?
//!
//! Two parts, both printed as JSON by `tolmachukd` and read by the apps:
//!
//! * **Static, before the download** ([`SysInfo`], `tolmachukd sysinfo
//!   --json`): memory, processor, the GPU this build can use, free disk
//!   space, and the programs packages need. [`static_check`] compares that
//!   with a [`ModelSet`]: too little disk space blocks the download, too
//!   little memory is a warning, a missing program is reported with how to
//!   get it.
//! * **Measured, after the download** (`tolmachukd selftest --json`, events
//!   [`SelftestEvent`]): each direction alone, then all at once, on test
//!   speech. [`verdict`] turns the numbers into pass, borderline or fail, in
//!   one place, so the command line and the apps agree.
//!
//! The words shown to the user are the client's; this module gives data.

use crate::lang::Lang;
use crate::config::EngineRole;
use crate::models::{Catalogue, Direction, ModelSet};
use serde::{Deserialize, Serialize};

/// With every direction running, each must stay below this real-time factor
/// (compute time / speech time), for some headroom: the speed gate of
/// `docs/s2s-evaluation.md`.
pub const RTF_PASS: f64 = 0.7;
/// At or above this it cannot keep up with someone who talks all the time.
pub const RTF_FAIL: f64 = 1.0;
/// Provisional, to be calibrated on the reference computers (an Apple
/// Silicon Mac, then the i5-1335U laptop): beyond this delay from the end of
/// speech to the first translated sound, the result is only borderline.
pub const END_TO_END_BORDERLINE_MS: f64 = 5_000.0;

// ------------------------------------------------------------------ static --

/// What `tolmachukd sysinfo --json` reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SysInfo {
    #[serde(default)]
    pub ram_total_bytes: u64,
    #[serde(default)]
    pub ram_available_bytes: u64,
    #[serde(default)]
    pub cpu: String,
    /// Logical cores.
    #[serde(default)]
    pub cpu_cores: usize,
    /// The devices this build of `tolmachukd` can run models on, besides the
    /// CPU (Metal on Apple Silicon; Vulkan elsewhere). `None`: this build
    /// cannot tell (no llama.cpp in it).
    #[serde(default)]
    pub gpus: Option<Vec<GpuInfo>>,
    /// Where packages are installed.
    #[serde(default)]
    pub models_dir: String,
    /// Free bytes there (`None`: unknown).
    #[serde(default)]
    pub free_bytes: Option<u64>,
    /// Every program a package of the catalogue needs, found or not.
    #[serde(default)]
    pub programs: Vec<Program>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub name: String,
    /// `Vulkan`, `Metal`, …
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub memory_bytes: u64,
    /// Shares the computer's memory (Apple Silicon, Intel Iris Xe…).
    #[serde(default)]
    pub integrated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    pub found: bool,
}

impl SysInfo {
    /// The programs among `needs` that are not installed.
    pub fn missing(&self, needs: &[String]) -> Vec<String> {
        needs
            .iter()
            .filter(|n| !self.programs.iter().any(|p| &p.name == *n && p.found))
            .cloned()
            .collect()
    }
}

/// What [`static_check`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StaticCheck {
    /// Not enough disk space: (needed, free) bytes. Blocks the download.
    pub disk_short: Option<(u64, u64)>,
    /// The models want more memory than the computer has: (needed, total) MB.
    pub ram_short: Option<(u64, u64)>,
    /// They want more than is free now (other programs use it): (needed,
    /// available) MB. Not reported when `ram_short` is.
    pub ram_busy: Option<(u64, u64)>,
    /// Programs to install first.
    pub missing: Vec<String>,
}

impl StaticCheck {
    pub fn blocks_download(&self) -> bool {
        self.disk_short.is_some()
    }
}

/// Compares `set` with this computer. `space_needed`: bytes the packages
/// still to install need on disk (downloads plus what archives unpack to).
pub fn static_check(set: &ModelSet, space_needed: u64, sys: &SysInfo) -> StaticCheck {
    const MB: u64 = 1 << 20;
    let need_mb = set.ram_mb as u64;
    let total_mb = sys.ram_total_bytes / MB;
    let free_mb = sys.ram_available_bytes / MB;
    let ram_short = (total_mb > 0 && need_mb > total_mb).then_some((need_mb, total_mb));
    StaticCheck {
        disk_short: sys.free_bytes.filter(|&free| space_needed > free).map(|free| (space_needed, free)),
        ram_short,
        ram_busy: (ram_short.is_none() && free_mb > 0 && need_mb > free_mb).then_some((need_mb, free_mb)),
        missing: sys.missing(&set.needs),
    }
}

/// Where `name` runs from (with `.exe` on Windows): the folder of the running
/// program first (an app that ships it: `Tolmachuk.app/Contents/MacOS` holds
/// espeak-ng), then a folder of `PATH`. On macOS an app started from Finder
/// or the Dock gets a minimal `PATH` (`/usr/bin:/bin:/usr/sbin:/sbin`)
/// without Homebrew's folders, so the Homebrew locations (Apple Silicon, then
/// Intel) are tried too. The engines that run a program find it the same way.
pub fn find_program(name: &str) -> Option<std::path::PathBuf> {
    let file = if cfg!(windows) && !name.ends_with(".exe") { format!("{name}.exe") } else { name.to_string() };
    let beside = std::env::current_exe().ok().and_then(|e| Some(e.parent()?.join(&file))).filter(|f| f.is_file());
    let on_path = || {
        std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(&file)).find(|f| f.is_file()))
    };
    beside.or_else(on_path).or_else(|| {
        if !cfg!(target_os = "macos") {
            return None;
        }
        ["/opt/homebrew/bin", "/usr/local/bin"].iter().map(|d| std::path::Path::new(d).join(&file)).find(|f| f.is_file())
    })
}

/// How to get a program the packages need, on this OS.
pub fn how_to_get(program: &str) -> &'static str {
    match program {
        "espeak-ng" if cfg!(target_os = "macos") => "brew install espeak-ng",
        "espeak-ng" if cfg!(windows) => {
            "install espeak-ng from github.com/espeak-ng/espeak-ng/releases and add it to PATH"
        }
        "espeak-ng" => "sudo apt install espeak-ng (or your distribution's package)",
        _ => "",
    }
}

/// A package of the same role, covering every language of one in
/// `packages`, that needs less memory: the catalogue has a lighter set.
pub fn lighter_available(cat: &Catalogue, packages: &[String]) -> bool {
    let covers = |a: &[Lang], b: &[Lang]| b.iter().all(|l| a.iter().any(|x| x.same_language(l)));
    packages.iter().filter_map(|id| cat.get(id)).filter(|p| p.role != EngineRole::Tts).any(|p| {
        cat.packages.iter().any(|q| {
            q.id != p.id
                && q.role == p.role
                && q.ram_mb < p.ram_mb
                && covers(q.hears(), p.hears())
                && covers(q.speaks(), p.speaks())
        })
    })
}

// ---------------------------------------------------------------- measured --

/// One direction's numbers, as `tolmachukd selftest` measured them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Timing {
    /// Compute time over speech time, all test phrases together.
    pub rtf: f64,
    /// Median delay from the end of speech to the first translated sound
    /// (VAD silence wait + the first piece of translation + TTS first audio).
    pub end_to_end_ms: f64,
    /// Median time from the end of speech to the text TTS starts with.
    #[serde(default)]
    pub first_piece_ms: f64,
    #[serde(default)]
    pub tts_first_audio_ms: f64,
    #[serde(default)]
    pub tts_rtf: f64,
    /// Phrases measured.
    #[serde(default)]
    pub phrases: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectionResult {
    pub session: String,
    #[serde(default)]
    pub direction: Option<Direction>,
    pub source_lang: Lang,
    pub target_lang: Lang,
    /// `ast`, `cascade` or `s2s`.
    #[serde(default)]
    pub chain: String,
    /// Why there are no numbers (a direct S2S engine is not measured yet; no
    /// translation came out of the test speech; …).
    #[serde(default)]
    pub problem: Option<String>,
    /// Running on its own.
    #[serde(default)]
    pub alone: Option<Timing>,
    /// With every other direction running at the same time.
    #[serde(default)]
    pub together: Option<Timing>,
    /// What it heard in the test speech and how it translated it (the last
    /// pass on its own), to see that the measurement translated something
    /// real.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub heard: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub translated: String,
}

impl DirectionResult {
    /// The numbers that count: with every direction running, if measured.
    pub fn worst(&self) -> Option<&Timing> {
        self.together.as_ref().or(self.alone.as_ref())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Pass,
    /// Could not be measured: never counts as a pass.
    Unknown,
    Borderline,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reason {
    /// Cannot keep up (real-time factor at or over [`RTF_FAIL`]).
    /// `together`: measured with every direction running at once.
    TooSlow {
        session: String,
        rtf: f64,
        #[serde(default)]
        together: bool,
    },
    /// Keeps up with little headroom ([`RTF_PASS`] or over).
    Slow {
        session: String,
        rtf: f64,
        #[serde(default)]
        together: bool,
    },
    /// The translation comes late.
    LongDelay { session: String, end_to_end_ms: f64 },
    NotMeasured { session: String, problem: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Suggestion {
    /// Translate only this direction: on its own it is fast enough.
    OneDirection { session: String },
    /// Every direction on its own is fast enough: translate one at a time.
    OneAtATime,
    CloseOtherPrograms,
    /// The catalogue has lighter models for these languages.
    LighterModels,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Verdict {
    pub level: Level,
    /// The longest median end-to-end delay of the directions measured, each
    /// alone: one person speaking at a time, as in most conversations.
    #[serde(default)]
    pub end_to_end_ms: Option<f64>,
    #[serde(default)]
    pub reasons: Vec<Reason>,
    #[serde(default)]
    pub suggestions: Vec<Suggestion>,
    /// With two directions: the level of each running on its own (the
    /// worst of them), when both were measured that way.
    #[serde(default)]
    pub one_at_a_time: Option<Level>,
}

/// `speed` decides the real-time factor, `delay` the end-to-end delay.
fn level_of(speed: &Timing, delay: &Timing) -> Level {
    if speed.rtf >= RTF_FAIL {
        Level::Fail
    } else if speed.rtf >= RTF_PASS || delay.end_to_end_ms > END_TO_END_BORDERLINE_MS {
        Level::Borderline
    } else {
        Level::Pass
    }
}

/// Pass, borderline or fail for `results`, why, and what would help.
/// `lighter`: the catalogue has a lighter set ([`lighter_available`]).
pub fn verdict(results: &[DirectionResult], lighter: bool) -> Verdict {
    let mut level = if results.is_empty() { Level::Unknown } else { Level::Pass };
    let mut reasons = Vec::new();
    let mut end_to_end: Option<f64> = None;
    for r in results {
        // the speed with everyone talking at once; the delay of turn-taking,
        // when one person speaks at a time
        let Some(t) = r.worst().filter(|_| r.problem.is_none()) else {
            let problem = r.problem.clone().unwrap_or_else(|| "not measured".into());
            reasons.push(Reason::NotMeasured { session: r.session.clone(), problem });
            level = level.max(Level::Unknown);
            continue;
        };
        let session = r.session.clone();
        let delay = r.alone.as_ref().unwrap_or(t);
        end_to_end = Some(end_to_end.map_or(delay.end_to_end_ms, |e| e.max(delay.end_to_end_ms)));
        let together = r.together.is_some();
        if t.rtf >= RTF_FAIL {
            reasons.push(Reason::TooSlow { session: session.clone(), rtf: t.rtf, together });
        } else if t.rtf >= RTF_PASS {
            reasons.push(Reason::Slow { session: session.clone(), rtf: t.rtf, together });
        }
        if delay.end_to_end_ms > END_TO_END_BORDERLINE_MS {
            reasons.push(Reason::LongDelay { session, end_to_end_ms: delay.end_to_end_ms });
        }
        level = level.max(level_of(t, delay));
    }
    let one_at_a_time = (results.len() > 1)
        .then(|| {
            results
                .iter()
                .map(|r| r.alone.as_ref().filter(|_| r.problem.is_none()).map(|t| level_of(t, t)))
                .collect::<Option<Vec<Level>>>()
        })
        .flatten()
        .and_then(|levels| levels.into_iter().max());
    let mut suggestions = Vec::new();
    if matches!(level, Level::Borderline | Level::Fail) {
        if one_at_a_time == Some(Level::Pass) {
            suggestions.push(Suggestion::OneAtATime);
        } else if results.len() > 1 {
            // the direction that is best on its own, if that is enough
            let alone_ok = results
                .iter()
                .filter(|r| r.problem.is_none())
                .filter_map(|r| r.alone.as_ref().map(|t| (r, t)))
                .filter(|(_, t)| level_of(t, t) == Level::Pass)
                .min_by(|a, b| a.1.rtf.total_cmp(&b.1.rtf));
            if let Some((r, _)) = alone_ok {
                suggestions.push(Suggestion::OneDirection { session: r.session.clone() });
            }
        }
        suggestions.push(Suggestion::CloseOtherPrograms);
        if lighter {
            suggestions.push(Suggestion::LighterModels);
        }
    }
    Verdict { level, end_to_end_ms: end_to_end, reasons, suggestions, one_at_a_time }
}

/// What `tolmachukd selftest --json` prints, one object a line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum SelftestEvent {
    /// An engine is loading.
    Loading { engine: String },
    /// Measuring: `step` of `steps` (each phrase of each pass).
    Measuring {
        session: String,
        #[serde(default)]
        together: bool,
        step: usize,
        steps: usize,
    },
    Report { report: SelftestReport },
    Error { message: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelftestReport {
    pub results: Vec<DirectionResult>,
    pub verdict: Verdict,
    /// What the test speech was (e.g. "synthesized by the voices in the
    /// config"), for the record.
    #[serde(default)]
    pub speech: String,
}

/// A sentence or two in `lang` for synthesized test speech, about 4 s when
/// spoken. Every language a catalogue voice speaks has one (a test checks).
pub fn test_sentence(lang: &Lang) -> Option<&'static str> {
    const SENTENCES: &[(&str, &str)] = &[
        ("en", "Good afternoon. I would like to talk about the delivery date and the price of the second order."),
        ("ru", "Добрый день. Я хотел бы обсудить срок доставки и цену второго заказа."),
        ("uk", "Добрий день. Я хотів би обговорити термін доставки і ціну другого замовлення."),
        ("de", "Guten Tag. Ich möchte über den Liefertermin und den Preis der zweiten Bestellung sprechen."),
        ("cs", "Dobrý den. Rád bych probral termín dodání a cenu druhé objednávky."),
        ("fr", "Bonjour. Je voudrais parler de la date de livraison et du prix de la deuxième commande."),
        ("es", "Buenas tardes. Me gustaría hablar de la fecha de entrega y del precio del segundo pedido."),
        ("it", "Buongiorno. Vorrei parlare della data di consegna e del prezzo del secondo ordine."),
        ("pt", "Boa tarde. Gostaria de falar sobre a data de entrega e o preço do segundo pedido."),
        ("pl", "Dzień dobry. Chciałbym omówić termin dostawy i cenę drugiego zamówienia."),
        ("ja", "こんにちは。二回目の注文の納期と価格についてお話ししたいです。"),
        ("zh", "下午好。我想谈谈第二个订单的交货日期和价格。"),
        ("hi", "नमस्ते। मैं दूसरे ऑर्डर की डिलीवरी की तारीख और कीमत के बारे में बात करना चाहता हूँ।"),
        // for the voices of untested languages: machine-written, unchecked
        ("ar", "مرحبًا. أود أن أتحدث عن موعد التسليم وسعر الطلب الثاني."),
        ("ca", "Bona tarda. M'agradaria parlar de la data de lliurament i del preu de la segona comanda."),
        ("cy", "Prynhawn da. Hoffwn i siarad am y dyddiad danfon a phris yr ail archeb."),
        ("da", "God eftermiddag. Jeg vil gerne tale om leveringsdatoen og prisen på den anden ordre."),
        ("el", "Καλησπέρα. Θα ήθελα να μιλήσουμε για την ημερομηνία παράδοσης και την τιμή της δεύτερης παραγγελίας."),
        ("eu", "Arratsalde on. Bigarren eskaeraren entrega-dataz eta prezioaz hitz egin nahi nuke."),
        ("fa", "عصر بخیر. می‌خواهم درباره‌ی تاریخ تحویل و قیمت سفارش دوم صحبت کنم."),
        ("fi", "Hyvää iltapäivää. Haluaisin puhua toisen tilauksen toimituspäivästä ja hinnasta."),
        ("hu", "Jó napot. Szeretnék beszélni a második rendelés szállítási határidejéről és áráról."),
        ("id", "Selamat siang. Saya ingin membicarakan tanggal pengiriman dan harga pesanan kedua."),
        ("is", "Góðan dag. Mig langar að ræða afhendingardaginn og verðið á annarri pöntuninni."),
        ("ka", "გამარჯობა. მინდა ვისაუბრო მეორე შეკვეთის მიწოდების თარიღსა და ფასზე."),
        ("kk", "Қайырлы күн. Екінші тапсырыстың жеткізу мерзімі мен бағасы туралы сөйлескім келеді."),
        ("ku", "Rojbaş. Ez dixwazim li ser dîroka radestkirinê û bihayê siparîşa duyem biaxivim."),
        ("lb", "Gudde Mëtteg. Ech géif gär iwwer den Liwwerdatum an de Präis vun der zweeter Bestellung schwätzen."),
        ("lt", "Laba diena. Norėčiau aptarti antrojo užsakymo pristatymo datą ir kainą."),
        ("lv", "Labdien. Es vēlētos runāt par otrā pasūtījuma piegādes datumu un cenu."),
        ("ml", "നമസ്കാരം. രണ്ടാമത്തെ ഓർഡറിന്റെ ഡെലിവറി തീയതിയെയും വിലയെയും കുറിച്ച് സംസാരിക്കാൻ ആഗ്രഹിക്കുന്നു."),
        ("nb", "God ettermiddag. Jeg vil gjerne snakke om leveringsdatoen og prisen på den andre bestillingen."),
        ("ne", "नमस्कार। म दोस्रो अर्डरको डेलिभरी मिति र मूल्यबारे कुरा गर्न चाहन्छु।"),
        ("nl", "Goedemiddag. Ik wil graag praten over de leverdatum en de prijs van de tweede bestelling."),
        ("ro", "Bună ziua. Aș dori să discutăm despre data livrării și prețul celei de-a doua comenzi."),
        ("sk", "Dobrý deň. Rád by som prebral termín dodania a cenu druhej objednávky."),
        ("sl", "Dober dan. Rad bi se pogovoril o datumu dobave in ceni drugega naročila."),
        ("sq", "Mirëdita. Do të doja të flisja për datën e dorëzimit dhe çmimin e porosisë së dytë."),
        ("sr", "Добар дан. Желео бих да разговарамо о датуму испоруке и цени друге поруџбине."),
        ("sv", "God eftermiddag. Jag skulle vilja prata om leveransdatumet och priset på den andra beställningen."),
        ("sw", "Habari za mchana. Ningependa kuzungumzia tarehe ya kufikisha na bei ya oda ya pili."),
        ("tr", "İyi günler. İkinci siparişin teslim tarihi ve fiyatı hakkında konuşmak istiyorum."),
        ("ur", "سہ پہر بخیر۔ میں دوسرے آرڈر کی ترسیل کی تاریخ اور قیمت کے بارے میں بات کرنا چاہتا ہوں۔"),
        ("vi", "Xin chào. Tôi muốn trao đổi về ngày giao hàng và giá của đơn hàng thứ hai."),
    ];
    SENTENCES.iter().find(|(l, _)| lang.same_language(&Lang::new(*l))).map(|(_, s)| *s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn timing(rtf: f64, e2e: f64) -> Timing {
        Timing { rtf, end_to_end_ms: e2e, phrases: 3, ..Timing::default() }
    }

    fn dir(session: &str, alone: Option<Timing>, together: Option<Timing>) -> DirectionResult {
        DirectionResult {
            session: session.into(),
            source_lang: Lang::new("ru"),
            target_lang: Lang::new("en"),
            direction: None,
            chain: "ast".into(),
            problem: None,
            alone,
            together,
            heard: String::new(),
            translated: String::new(),
        }
    }

    #[test]
    fn verdict_table() {
        let cases: &[(f64, f64, Level)] = &[
            (0.3, 2_000.0, Level::Pass),
            (0.69, 4_900.0, Level::Pass),
            (0.7, 2_000.0, Level::Borderline),
            (0.5, 5_100.0, Level::Borderline),
            (0.99, 2_000.0, Level::Borderline),
            (1.0, 2_000.0, Level::Fail),
            (1.4, 9_000.0, Level::Fail),
        ];
        for &(rtf, e2e, want) in cases {
            let v = verdict(&[dir("me-to-them", Some(timing(rtf, e2e)), None)], false);
            assert_eq!(v.level, want, "rtf {rtf}, {e2e} ms");
            assert_eq!(v.end_to_end_ms, Some(e2e));
            assert_eq!(v.suggestions.is_empty(), want == Level::Pass);
        }
    }

    #[test]
    fn together_counts_and_one_direction_is_offered() {
        // both fine alone, too slow when both run: one at a time
        let me = dir("me-to-them", Some(timing(0.4, 2_500.0)), Some(timing(1.1, 6_000.0)));
        let them = dir("them-to-me", Some(timing(0.5, 2_800.0)), Some(timing(0.9, 5_500.0)));
        let v = verdict(&[me.clone(), them.clone()], true);
        assert_eq!(v.level, Level::Fail);
        assert_eq!(v.one_at_a_time, Some(Level::Pass));
        // the delay of one person at a time; the speed of both at once
        assert_eq!(v.end_to_end_ms, Some(2_800.0));
        assert!(!v.reasons.iter().any(|r| matches!(r, Reason::LongDelay { .. })), "{:?}", v.reasons);
        assert_eq!(v.suggestions, [Suggestion::OneAtATime, Suggestion::CloseOtherPrograms, Suggestion::LighterModels]);
        assert!(v.reasons.contains(&Reason::TooSlow { session: "me-to-them".into(), rtf: 1.1, together: true }));
        // only one is fine alone: that one
        let slow_alone = dir("them-to-me", Some(timing(0.8, 2_800.0)), Some(timing(1.2, 5_500.0)));
        let v = verdict(&[me.clone(), slow_alone], true);
        assert_eq!(v.one_at_a_time, Some(Level::Borderline));
        assert_eq!(v.suggestions[0], Suggestion::OneDirection { session: "me-to-them".into() });
        // a single direction has no "one at a time"
        assert_eq!(verdict(&[them], false).one_at_a_time, None);
        // too slow even alone: no point in one direction
        let slow = dir("them-to-me", Some(timing(1.2, 7_000.0)), Some(timing(1.5, 9_000.0)));
        let slow_me = dir("me-to-them", Some(timing(1.1, 7_000.0)), Some(timing(1.5, 9_000.0)));
        let v = verdict(&[slow_me, slow], false);
        assert_eq!(v.suggestions, [Suggestion::CloseOtherPrograms]);
        // one direction only: nothing to drop
        let v = verdict(&[dir("me-to-them", Some(timing(0.8, 2_000.0)), None)], false);
        assert_eq!(v.suggestions, [Suggestion::CloseOtherPrograms]);
    }

    #[test]
    fn what_was_not_measured_never_passes() {
        let mut empty = dir("them-to-me", None, None);
        empty.problem = Some("no translation came out of the test speech".into());
        let ok = dir("me-to-them", Some(timing(0.3, 2_000.0)), Some(timing(0.4, 2_100.0)));
        let v = verdict(&[ok.clone(), empty.clone()], false);
        assert_eq!(v.level, Level::Unknown);
        assert!(matches!(&v.reasons[0], Reason::NotMeasured { session, .. } if session == "them-to-me"));
        // numbers next to a problem do not count either
        let mut both = ok.clone();
        both.problem = Some("x".into());
        assert_eq!(verdict(&[both], false).level, Level::Unknown);
        // but a measured failure still shows as one
        let bad = dir("me-to-them", Some(timing(1.3, 2_000.0)), None);
        assert_eq!(verdict(&[bad, empty], false).level, Level::Fail);
        assert_eq!(verdict(&[], false).level, Level::Unknown);
    }

    #[test]
    fn json_round_trip() {
        let report = SelftestReport {
            results: vec![dir("me-to-them", Some(timing(0.4, 2_000.0)), None)],
            verdict: verdict(&[dir("me-to-them", Some(timing(0.4, 2_000.0)), None)], false),
            speech: "synthesized".into(),
        };
        for ev in [
            SelftestEvent::Loading { engine: "ast".into() },
            SelftestEvent::Measuring { session: "me-to-them".into(), together: true, step: 1, steps: 4 },
            SelftestEvent::Report { report },
            SelftestEvent::Error { message: "x".into() },
        ] {
            let j = serde_json::to_string(&ev).unwrap();
            assert!(j.starts_with("{\"event\":"), "{j}");
            assert_eq!(serde_json::from_str::<SelftestEvent>(&j).unwrap(), ev);
        }
        // a client reads a sysinfo with fields it does not know, and without new ones
        let s: SysInfo = serde_json::from_str(r#"{"ram_total_bytes": 5, "future": 1}"#).unwrap();
        assert_eq!((s.ram_total_bytes, s.gpus.clone()), (5, None));
    }

    fn set(ram_mb: u32, needs: &[&str]) -> ModelSet {
        ModelSet {
            chains: Vec::new(),
            packages: Vec::new(),
            download_bytes: 0,
            installed_bytes: 0,
            ram_mb,
            needs: needs.iter().map(|s| s.to_string()).collect(),
            tested: true,
        }
    }

    #[test]
    fn static_check_compares() {
        const GB: u64 = 1 << 30;
        let sys = SysInfo {
            ram_total_bytes: 16 * GB,
            ram_available_bytes: 4 * GB,
            free_bytes: Some(10 * GB),
            programs: vec![Program { name: "espeak-ng".into(), found: false }],
            ..SysInfo::default()
        };
        let c = static_check(&set(5_500, &["espeak-ng"]), 5 * GB, &sys);
        assert_eq!(c.disk_short, None);
        assert_eq!(c.ram_short, None);
        assert_eq!(c.ram_busy, Some((5_500, 4_096)));
        assert_eq!(c.missing, ["espeak-ng"]);
        assert!(!c.blocks_download());
        let c = static_check(&set(20_000, &[]), 11 * GB, &sys);
        assert_eq!(c.disk_short, Some((11 * GB, 10 * GB)));
        assert!(c.blocks_download());
        assert_eq!(c.ram_short, Some((20_000, 16_384)));
        assert_eq!(c.ram_busy, None, "the larger problem is reported");
        // unknown values never warn
        let c = static_check(&set(5_500, &[]), 5 * GB, &SysInfo::default());
        assert_eq!(c, StaticCheck::default());
        assert!(!how_to_get("espeak-ng").is_empty());
    }

    #[test]
    fn every_voice_has_a_test_sentence() {
        let cat = Catalogue::builtin();
        for p in cat.packages.iter().filter(|p| p.role == EngineRole::Tts) {
            for l in &p.languages {
                assert!(test_sentence(l).is_some(), "{}: no test sentence in {}", p.id, l.as_str());
            }
        }
    }

    #[test]
    fn lighter_sets() {
        let cat = Catalogue::builtin();
        // the recommender already takes the lightest: nothing lighter
        let set = cat
            .recommend(&Lang::new("ru"), &Lang::new("en"), crate::models::Directions::Both, &Default::default())
            .unwrap();
        assert!(!lighter_available(cat, &set.packages), "{:?}", set.packages);
        // a heavier translation model has a lighter one beside it
        let heavy: Vec<String> = cat
            .packages
            .iter()
            .filter(|p| p.role == EngineRole::Ast)
            .max_by_key(|p| p.ram_mb)
            .map(|p| vec![p.id.clone()])
            .unwrap();
        let light = cat.packages.iter().filter(|p| p.role == EngineRole::Ast).min_by_key(|p| p.ram_mb).unwrap();
        if cat.get(&heavy[0]).unwrap().ram_mb > light.ram_mb {
            assert!(lighter_available(cat, &heavy), "{heavy:?}");
        }
    }
}
