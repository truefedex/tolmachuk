//! The conversation as a client shows it: the daemon's lines
//! (`Request::Transcript`), with what is being heard and translated right
//! now filled in from the live events.
//!
//! Pure: [`crate::daemon::DaemonLink`] feeds it from its poller; tests feed
//! it recorded responses. Rules:
//!
//! * The daemon's lines are authoritative; partial events only fill a part
//!   of a line the daemon has no text for yet, and never overwrite it. So the
//!   order the two polls arrive in does not matter.
//! * Lines are kept across daemon restarts within one run of the app: a new
//!   pid starts a new epoch, since a new daemon counts utterances and
//!   sequence numbers from zero again.
//! * Events the daemon had before this client connected are history (the
//!   lines carry it): their partials are ignored.
//! * A partial that never became a line (`ast` hears a phrase with nothing
//!   to say) is dropped once its session has moved on to a later utterance,
//!   or has stopped.

use std::collections::{BTreeMap, HashMap};
use tolmachuk_core::config::Direction;
use tolmachuk_core::control::Status;
use tolmachuk_core::event::{now_ms, Event, EventKind, Line};
use tolmachuk_core::lang::Lang;

/// Lines kept; the oldest go first.
pub const MAX_LINES: usize = 5_000;

#[derive(Debug, Clone, PartialEq)]
pub struct ConvLine {
    /// Which daemon run it is from (0 for the first this client saw).
    pub epoch: u32,
    pub session: String,
    pub direction: Option<Direction>,
    pub utterance: u64,
    /// When it was first heard (ms since the Unix epoch); does not change.
    pub time_ms: u64,
    pub source_lang: Lang,
    pub target_lang: Lang,
    pub source: String,
    pub translation: String,
    pub spoken: bool,
    /// Some of it was not spoken: playback fell too far behind.
    pub skipped: bool,
    /// The daemon has the final source text (else it may still change).
    pub source_final: bool,
    /// The daemon has the final translation.
    pub translation_final: bool,
    /// A final source text was seen in the events (the line will come).
    heard_final: bool,
}

impl ConvLine {
    /// An empty line of `session` (for a view's tests; the conversation
    /// makes its own).
    pub fn new(session: &str) -> Self {
        ConvLine {
            epoch: 0,
            session: session.to_string(),
            direction: None,
            utterance: 0,
            time_ms: 0,
            source_lang: Lang::new("und"),
            target_lang: Lang::new("und"),
            source: String::new(),
            translation: String::new(),
            spoken: false,
            skipped: false,
            source_final: false,
            translation_final: false,
            heard_final: false,
        }
    }

    /// The daemon has listed this line (it is not only partial text).
    pub fn is_settled(&self) -> bool {
        self.source_final || self.translation_final
    }
}

#[derive(Debug, Clone, Default)]
struct SessionInfo {
    direction: Option<Direction>,
    source_lang: Option<Lang>,
    target_lang: Option<Lang>,
}

type Key = (u32, String, u64);

#[derive(Debug, Default)]
pub struct Conversation {
    epoch: u32,
    pid: Option<u32>,
    line_seq: u64,
    /// Events up to this seq are history from before we connected.
    event_floor: u64,
    sessions: HashMap<String, SessionInfo>,
    lines: BTreeMap<Key, ConvLine>,
    revision: u64,
    /// After a clear: per (epoch, session), the last utterance cleared.
    /// Later news about those (a final translation, `spoken`) must not
    /// bring them back.
    cleared: HashMap<(u32, String), u64>,
}

impl Conversation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the daemon for lines with `seq` above this.
    pub fn line_seq(&self) -> u64 {
        self.line_seq
    }

    /// Changes whenever the lines do: a UI redraws when it moves.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The lines in the order they were heard.
    pub fn lines(&self) -> Vec<&ConvLine> {
        let mut v: Vec<&ConvLine> = self.lines.values().collect();
        v.sort_by(|a, b| {
            (a.epoch, a.time_ms, &a.session, a.utterance).cmp(&(b.epoch, b.time_ms, &b.session, b.utterance))
        });
        v
    }

    /// Forget every line (a "clear" button). Keeps the daemon it follows.
    /// Lines cleared stay away, even when the daemon changes them later.
    pub fn clear(&mut self) {
        for k in self.lines.keys() {
            let floor = self.cleared.entry((k.0, k.1.clone())).or_insert(k.2);
            *floor = (*floor).max(k.2);
        }
        self.lines.clear();
        self.revision += 1;
    }

    /// The utterance was cleared (in the current epoch).
    fn is_cleared(&self, session: &str, utterance: u64) -> bool {
        self.cleared.get(&(self.epoch, session.to_string())).is_some_and(|&last| utterance <= last)
    }

    /// A status from the daemon: notes a new daemon by its pid, and the
    /// sessions' languages for lines known only from events.
    pub fn observe_status(&mut self, s: &Status) {
        if self.pid != Some(s.pid) {
            if self.pid.is_some() {
                self.epoch += 1;
                self.drop_unsettled(None);
            }
            self.pid = Some(s.pid);
            self.line_seq = 0;
            self.event_floor = s.last_event_seq;
        }
        for ss in &s.sessions {
            self.sessions.insert(
                ss.name.clone(),
                SessionInfo {
                    direction: ss.direction,
                    source_lang: ss.source_lang.clone(),
                    target_lang: ss.target_lang.clone(),
                },
            );
        }
    }

    /// Lines from `Request::Transcript`.
    pub fn observe_lines(&mut self, lines: &[Line]) {
        for l in lines {
            self.line_seq = self.line_seq.max(l.seq);
            if self.is_cleared(&l.session, l.utterance) {
                continue;
            }
            let line = self.entry(&l.session, l.utterance, l.time_ms);
            line.direction = l.direction.or(line.direction);
            line.source_lang = l.source_lang.clone();
            line.target_lang = l.target_lang.clone();
            if l.time_ms > 0 {
                line.time_ms = line.time_ms.min(l.time_ms);
            }
            if !l.source.is_empty() {
                line.source = l.source.clone();
                line.source_final = true;
            }
            if !l.translation.is_empty() {
                line.translation = l.translation.clone();
                line.translation_final = true;
            }
            line.spoken |= l.spoken;
            line.skipped |= l.skipped;
        }
        if !lines.is_empty() {
            self.revision += 1;
            self.cap();
        }
    }

    /// Events from `Request::Events`.
    pub fn observe_events(&mut self, events: &[Event]) {
        let mut changed = false;
        let floor = self.event_floor;
        for ev in events.iter().filter(|e| e.seq > floor) {
            changed |= self.observe_event(ev);
        }
        if changed {
            self.revision += 1;
            self.cap();
        }
    }

    fn observe_event(&mut self, ev: &Event) -> bool {
        let time = if ev.time_ms > 0 { ev.time_ms } else { now_ms() };
        let utterance = match &ev.kind {
            EventKind::Transcript { utterance, .. }
            | EventKind::Translation { utterance, .. }
            | EventKind::Speaking { utterance, .. }
            | EventKind::Skipped { utterance, .. } => Some(*utterance),
            _ => None,
        };
        if utterance.is_some_and(|u| self.is_cleared(&ev.session, u)) {
            return false;
        }
        match &ev.kind {
            EventKind::Transcript { text, is_final, utterance } => {
                if text.trim().is_empty() {
                    return false;
                }
                self.moved_on(&ev.session, *utterance);
                let line = self.entry(&ev.session, *utterance, time);
                if !line.source_final {
                    line.source = text.clone();
                }
                line.heard_final |= *is_final;
                true
            }
            EventKind::Translation { source, text, is_final, utterance } => {
                if text.trim().is_empty() {
                    return false;
                }
                self.moved_on(&ev.session, *utterance);
                let line = self.entry(&ev.session, *utterance, time);
                if !line.translation_final {
                    line.translation = text.clone();
                }
                if !line.source_final && line.source.is_empty() && !source.is_empty() {
                    line.source = source.clone();
                }
                line.heard_final |= *is_final;
                true
            }
            EventKind::Speaking { utterance, .. } => {
                let key = (self.epoch, ev.session.clone(), *utterance);
                match self.lines.get_mut(&key) {
                    Some(l) if !l.spoken => {
                        l.spoken = true;
                        true
                    }
                    _ => false,
                }
            }
            EventKind::Skipped { utterance, .. } => {
                let key = (self.epoch, ev.session.clone(), *utterance);
                match self.lines.get_mut(&key) {
                    Some(l) if !l.skipped => {
                        l.skipped = true;
                        true
                    }
                    _ => false,
                }
            }
            EventKind::SessionStopped { .. } => self.drop_unsettled(Some(&ev.session)),
            _ => false,
        }
    }

    /// Drops the partial-only lines of `session` before `utterance`.
    fn moved_on(&mut self, session: &str, utterance: u64) {
        let epoch = self.epoch;
        self.lines.retain(|k, l| {
            !(k.0 == epoch && k.1 == session && k.2 < utterance && !l.is_settled() && !l.heard_final)
        });
    }

    /// Drops the partial-only lines of a session (or all, in this epoch).
    fn drop_unsettled(&mut self, session: Option<&str>) -> bool {
        let before = self.lines.len();
        let epoch = self.epoch;
        self.lines.retain(|k, l| {
            let ours = session.is_none_or(|s| s == k.1) && (session.is_none() || k.0 == epoch);
            !(ours && !l.is_settled() && !l.heard_final)
        });
        before != self.lines.len()
    }

    fn entry(&mut self, session: &str, utterance: u64, time_ms: u64) -> &mut ConvLine {
        let key = (self.epoch, session.to_string(), utterance);
        let info = self.sessions.get(session).cloned().unwrap_or_default();
        let epoch = self.epoch;
        self.lines.entry(key).or_insert_with(|| ConvLine {
            epoch,
            session: session.to_string(),
            direction: info.direction,
            utterance,
            time_ms: if time_ms > 0 { time_ms } else { now_ms() },
            source_lang: info.source_lang.unwrap_or_else(|| Lang::new("und")),
            target_lang: info.target_lang.unwrap_or_else(|| Lang::new("und")),
            source: String::new(),
            translation: String::new(),
            spoken: false,
            skipped: false,
            source_final: false,
            translation_final: false,
            heard_final: false,
        })
    }

    fn cap(&mut self) {
        let extra = self.lines.len().saturating_sub(MAX_LINES);
        if extra == 0 {
            return;
        }
        let oldest: Vec<Key> =
            self.lines().iter().take(extra).map(|l| (l.epoch, l.session.clone(), l.utterance)).collect();
        for k in oldest {
            self.lines.remove(&k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tolmachuk_core::config::Config;
    use tolmachuk_core::control::{Phase, SessionStatus};
    use tolmachuk_core::event::{LineSession, LineStore};
    use tolmachuk_core::pipeline::{spawn_session, SessionSpec};
    use tolmachuk_core::registry::{EngineSet, Registry};
    use tolmachuk_core::testing::{speech_like_signal, MemoryInput, MemoryOutput};

    const ENGINES: &str = r#"
        [engines.asr]
        role = "asr"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
        [engines.mt]
        role = "mt"
        kind = "stub"
        [engines.tts]
        role = "tts"
        kind = "stub"
        sample_rate = 22050
        [engines.direct]
        role = "s2s"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
        [engines.ast]
        role = "ast"
        kind = "stub"
        script = ["Один.", "Два три.", "Чотири п'ять шість."]
    "#;

    /// What a daemon running one stub session would answer: its events (with
    /// sequence numbers) and its lines.
    struct Recording {
        events: Vec<Event>,
        lines: Vec<Line>,
    }

    fn record(chain: &str) -> Recording {
        let engines = match chain {
            "cascade" => "asr='asr'\nmt='mt'\ntts='tts'",
            "ast" => "ast='ast'\ntts='tts'",
            _ => "s2s='direct'",
        };
        let toml = format!(
            "{ENGINES}\n[[sessions]]\nname='me-to-them'\nsource_lang='uk'\ntarget_lang='en'\n\
             direction='outgoing'\ninput={{kind='null'}}\noutput={{kind='null'}}\n{engines}\n"
        );
        let cfg = Config::from_toml_str(&toml).unwrap();
        let set = EngineSet::load(&Registry::with_builtin(), &cfg).unwrap();
        let spec = SessionSpec::from_config(&cfg.sessions[0], &set).unwrap();
        let input = MemoryInput::new(48_000, speech_like_signal(48_000, 3), false, "synthetic");
        let (tx, rx) = crossbeam_channel::unbounded();
        spawn_session(spec, Box::new(input), Box::new(MemoryOutput::new(48_000)), tx).unwrap().join().unwrap();
        let mut events: Vec<Event> = rx.try_iter().collect();
        for (i, e) in events.iter_mut().enumerate() {
            e.seq = i as u64 + 1;
        }
        let store = LineStore::new(
            vec![LineSession {
                name: "me-to-them".into(),
                direction: Some(Direction::Outgoing),
                source_lang: Lang::new("uk"),
                target_lang: Lang::new("en"),
            }],
            100,
        );
        events.iter().for_each(|e| store.observe(e));
        Recording { events, lines: store.since(0) }
    }

    fn status(pid: u32, last_event_seq: u64) -> Status {
        Status {
            version: "test".into(),
            pid,
            config_path: None,
            phase: Phase::Running,
            sessions: vec![SessionStatus {
                name: "me-to-them".into(),
                running: true,
                input: "null".into(),
                output: "null".into(),
                engines: "stub".into(),
                direction: Some(Direction::Outgoing),
                source_lang: Some(Lang::new("uk")),
                target_lang: Some(Lang::new("en")),
                input_level_dbfs: None,
            }],
            last_event_seq,
            last_line_seq: 0,
            resources: None,
        }
    }

    fn texts(c: &Conversation) -> Vec<(String, String)> {
        c.lines().iter().map(|l| (l.source.trim().to_string(), l.translation.trim().to_string())).collect()
    }

    fn whole(c: &Conversation, chain: &str) {
        let lines = c.lines();
        assert_eq!(lines.len(), 3, "{chain}: {lines:#?}");
        for l in &lines {
            assert!(l.source_final && l.translation_final, "{chain}: {l:?}");
            assert!(!l.source.is_empty() && !l.translation.is_empty(), "{chain}: {l:?}");
            assert_eq!((l.source_lang.as_str(), l.target_lang.as_str()), ("uk", "en"));
            assert_eq!(l.direction, Some(Direction::Outgoing));
        }
        assert_eq!(lines.iter().map(|l| l.utterance).collect::<Vec<_>>(), [0, 1, 2], "{chain}");
    }

    /// Lines first or events first, the result is the same three lines.
    #[test]
    fn lines_and_events_in_either_order() {
        for chain in ["cascade", "ast", "s2s"] {
            let r = record(chain);
            let mut a = Conversation::new();
            a.observe_status(&status(1, 0));
            a.observe_lines(&r.lines);
            a.observe_events(&r.events);
            whole(&a, chain);

            let mut b = Conversation::new();
            b.observe_status(&status(1, 0));
            b.observe_events(&r.events);
            b.observe_lines(&r.lines);
            whole(&b, chain);
            assert_eq!(texts(&a), texts(&b), "{chain}");
            if chain != "s2s" {
                assert!(a.lines().iter().all(|l| l.spoken), "{chain}");
            }
        }
    }

    /// Events alone (before the lines come) show partial text as it grows,
    /// and the daemon's line then replaces it.
    #[test]
    fn partials_are_replaced() {
        let r = record("cascade");
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        let first_final = r
            .events
            .iter()
            .position(|e| matches!(e.kind, EventKind::Transcript { is_final: true, .. }))
            .unwrap();
        let partials = &r.events[..first_final];
        assert!(
            partials.iter().any(|e| matches!(e.kind, EventKind::Transcript { is_final: false, .. })),
            "the stub gives partials"
        );
        c.observe_events(partials);
        let l = c.lines();
        assert_eq!(l.len(), 1);
        assert!(!l[0].is_settled() && !l[0].source.is_empty());
        let rev = c.revision();
        // the daemon's line wins over any partial, even one that comes later
        let mut line = r.lines.iter().find(|l| l.utterance == 0).unwrap().clone();
        line.source = "Остаточно.".into();
        c.observe_lines(&[line]);
        c.observe_events(partials);
        assert!(c.revision() > rev);
        let l = c.lines();
        assert_eq!(l[0].source, "Остаточно.");
        assert!(l[0].source_final);
    }

    /// A partial of a phrase that ended with nothing to say goes away when
    /// the next phrase starts, or when the session stops.
    #[test]
    fn orphan_partials_are_dropped() {
        let ev = |seq, kind| Event { seq, at_ms: 0, time_ms: 1, session: "me-to-them".into(), kind };
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        c.observe_events(&[ev(1, EventKind::Transcript { text: "е-е".into(), is_final: false, utterance: 0 })]);
        assert_eq!(c.lines().len(), 1);
        c.observe_events(&[ev(2, EventKind::Transcript { text: "Добрий".into(), is_final: false, utterance: 1 })]);
        assert_eq!(texts(&c), [("Добрий".to_string(), String::new())]);
        // a heard phrase without a translation stays (the line will come)
        c.observe_events(&[
            ev(3, EventKind::Transcript { text: "Добрий день.".into(), is_final: true, utterance: 1 }),
            ev(4, EventKind::Transcript { text: "А".into(), is_final: false, utterance: 2 }),
        ]);
        assert_eq!(c.lines().len(), 2);
        c.observe_events(&[ev(5, EventKind::SessionStopped { reason: "stopped".into() })]);
        assert_eq!(texts(&c), [("Добрий день.".to_string(), String::new())]);
    }

    /// A client that connects to a daemon running all day keeps the newest
    /// lines, and capping them is quick.
    #[test]
    fn the_oldest_lines_go_first() {
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        let n = MAX_LINES as u64 + 15_000;
        let lines: Vec<Line> = (0..n)
            .map(|u| Line {
                seq: u + 1,
                session: "me-to-them".into(),
                direction: None,
                utterance: u,
                time_ms: 1_000 + u,
                source_lang: Lang::new("uk"),
                target_lang: Lang::new("en"),
                source: format!("{u}"),
                translation: String::new(),
                spoken: false,
                skipped: false,
            })
            .collect();
        let t0 = std::time::Instant::now();
        c.observe_lines(&lines);
        assert!(t0.elapsed() < std::time::Duration::from_secs(2), "{:?}", t0.elapsed());
        let kept = c.lines();
        assert_eq!(kept.len(), MAX_LINES);
        assert_eq!(kept[0].utterance, 15_000);
        assert_eq!(kept.last().unwrap().utterance, n - 1);
    }

    /// A skipped phrase is marked whether the daemon's line or the event
    /// says so first.
    #[test]
    fn skipped_phrases_are_marked() {
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        let daemon_line = |utterance, skipped| Line {
            seq: utterance + 1,
            session: "me-to-them".into(),
            direction: Some(Direction::Outgoing),
            utterance,
            time_ms: 5 + utterance,
            source_lang: Lang::new("uk"),
            target_lang: Lang::new("en"),
            source: "Раз.".into(),
            translation: "One.".into(),
            spoken: false,
            skipped,
        };
        c.observe_lines(&[daemon_line(0, true), daemon_line(1, false)]);
        let rev = c.revision();
        let skip = Event {
            seq: 1,
            at_ms: 0,
            time_ms: 9,
            session: "me-to-them".into(),
            kind: EventKind::Skipped { text: "One.".into(), backlog_ms: 9_000, utterance: 1 },
        };
        c.observe_events(&[skip]);
        assert!(c.revision() > rev);
        assert_eq!(c.lines().iter().map(|l| l.skipped).collect::<Vec<_>>(), [true, true]);
        // a later line without the flag does not clear it
        c.observe_lines(&[Line { seq: 3, ..daemon_line(1, false) }]);
        assert!(c.lines()[1].skipped);
    }

    /// A phrase still being translated or spoken when the user clears
    /// does not come back; the next one does.
    #[test]
    fn cleared_lines_stay_away() {
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        let line = |seq, utterance, translation: &str, spoken| Line {
            seq,
            session: "me-to-them".into(),
            direction: Some(Direction::Outgoing),
            utterance,
            time_ms: 5 + utterance,
            source_lang: Lang::new("uk"),
            target_lang: Lang::new("en"),
            source: "Раз.".into(),
            translation: translation.into(),
            spoken,
            skipped: false,
        };
        let ev = |seq, kind| Event { seq, at_ms: 0, time_ms: 9, session: "me-to-them".into(), kind };
        c.observe_lines(&[line(1, 0, "One.", true), line(2, 1, "", false)]);
        c.clear();
        assert!(c.is_empty());
        // the daemon changes line 1 (its translation, then spoken), a late
        // partial and its speech arrive
        c.observe_lines(&[line(3, 1, "One.", false), line(4, 1, "One.", true)]);
        c.observe_events(&[
            ev(1, EventKind::Translation { source: "Раз.".into(), text: "On".into(), is_final: false, utterance: 1 }),
            ev(2, EventKind::Speaking { text: "One.".into(), utterance: 1 }),
        ]);
        assert!(c.is_empty(), "{:?}", c.lines());
        // a new phrase is shown
        c.observe_events(&[ev(3, EventKind::Transcript { text: "Два.".into(), is_final: true, utterance: 2 })]);
        c.observe_lines(&[line(5, 2, "Two.", false)]);
        assert_eq!(c.lines().iter().map(|l| l.utterance).collect::<Vec<_>>(), [2]);
        // a new daemon counts from zero again: its lines are not cleared ones
        c.observe_status(&status(2, 0));
        c.observe_lines(&[line(1, 0, "One.", false)]);
        assert_eq!(c.lines().len(), 2);
    }

    /// `ast` can give a line with a source and no translation.
    #[test]
    fn a_line_without_translation_is_kept() {
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        let line = Line {
            seq: 1,
            session: "me-to-them".into(),
            direction: Some(Direction::Outgoing),
            utterance: 0,
            time_ms: 5,
            source_lang: Lang::new("uk"),
            target_lang: Lang::new("en"),
            source: "Гм.".into(),
            translation: String::new(),
            spoken: false,
            skipped: false,
        };
        c.observe_lines(&[line]);
        let l = c.lines();
        assert_eq!(l.len(), 1);
        assert!(l[0].source_final && !l[0].translation_final);
        assert_eq!(c.line_seq(), 1);
    }

    /// A restarted daemon counts from zero again: its lines are new ones,
    /// after the old ones; the history it replays is not taken as new.
    #[test]
    fn a_restarted_daemon_adds_lines() {
        let r = record("ast");
        let mut c = Conversation::new();
        c.observe_status(&status(1, 0));
        c.observe_lines(&r.lines);
        c.observe_events(&r.events);
        whole(&c, "first");
        let old = texts(&c);

        // a new daemon (pid 2); this client connects after it has spoken
        let r2 = record("cascade");
        let last = r2.events.last().unwrap().seq;
        c.observe_status(&status(2, last));
        assert_eq!(c.line_seq(), 0, "ask the new daemon for all its lines");
        c.observe_events(&r2.events); // replayed history: ignored
        assert_eq!(c.lines().len(), 3);
        c.observe_lines(&r2.lines);
        let lines = c.lines();
        assert_eq!(lines.len(), 6);
        assert!(lines[..3].iter().all(|l| l.epoch == 0) && lines[3..].iter().all(|l| l.epoch == 1));
        assert_eq!(texts(&c)[..3], old[..]);
    }

    /// The history a daemon had before this client connected comes as
    /// lines; its old partials are not shown.
    #[test]
    fn replayed_partials_are_ignored() {
        let r = record("cascade");
        let mut c = Conversation::new();
        c.observe_status(&status(7, r.events.last().unwrap().seq));
        c.observe_events(&r.events);
        assert!(c.is_empty());
        c.observe_lines(&r.lines);
        whole(&c, "cascade");
    }
}
