//! Events emitted by running sessions: live subtitles, latency metrics, errors.
//! The daemon keeps a bounded log of them and serves it to the GUI.

use crate::config::Direction;
use crate::lang::Lang;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::{HashSet, VecDeque};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Monotonic sequence number assigned by [`EventLog`] (0 before logging).
    #[serde(default)]
    pub seq: u64,
    pub session: String,
    /// Milliseconds since the session started.
    pub at_ms: u64,
    /// Wall clock: milliseconds since the Unix epoch (0 from older daemons).
    #[serde(default)]
    pub time_ms: u64,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventKind {
    SessionStarted { input: String, output: String, engines: String },
    SessionStopped { reason: String },
    SpeechStart,
    SpeechEnd { forced: bool },
    /// What was heard. `utterance` ties partials, the final text, its
    /// translation and its speech together (counts up per session; 0 from
    /// older daemons).
    Transcript {
        text: String,
        is_final: bool,
        #[serde(default)]
        utterance: u64,
    },
    Translation {
        source: String,
        text: String,
        is_final: bool,
        #[serde(default)]
        utterance: u64,
    },
    Speaking {
        text: String,
        #[serde(default)]
        utterance: u64,
    },
    /// Per-stage latency. Stages: `asr_finalize` (speech end -> final text),
    /// `mt`, `ast_first` and `ast` (speech end -> the first words of the
    /// translation, and all of it), `tts_first_audio`, `processing` (speech
    /// end -> first translated audio ready), `playback_wait` (that audio waits
    /// behind earlier speech; real-time outputs only) and `end_to_end` (speech
    /// end -> the translation starts to be heard = processing + playback_wait).
    Latency { stage: String, ms: u64 },
    /// A translated phrase was not spoken because playback was this far behind
    /// (see `CatchUpConfig`); it was still shown as a subtitle.
    Skipped {
        text: String,
        backlog_ms: u64,
        #[serde(default)]
        utterance: u64,
    },
    /// The input device threw away this much audio (since the last such
    /// event) because the session did not read it in time: speech was lost.
    InputDropped { ms: u64 },
    Error { message: String },
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub type EventSender = crossbeam_channel::Sender<Event>;
pub type EventReceiver = crossbeam_channel::Receiver<Event>;

/// Bounded in-memory event history with sequence numbers for polling clients.
pub struct EventLog {
    inner: Mutex<(u64, VecDeque<Event>)>,
    capacity: usize,
}

impl EventLog {
    pub fn new(capacity: usize) -> Self {
        Self { inner: Mutex::new((0, VecDeque::with_capacity(capacity))), capacity }
    }

    pub fn push(&self, mut ev: Event) -> u64 {
        let mut g = self.inner.lock();
        g.0 += 1;
        ev.seq = g.0;
        if g.1.len() == self.capacity {
            g.1.pop_front();
        }
        g.1.push_back(ev);
        g.0
    }

    /// Events with `seq > since`, oldest first.
    pub fn since(&self, since: u64) -> Vec<Event> {
        let g = self.inner.lock();
        g.1.iter().filter(|e| e.seq > since).cloned().collect()
    }

    pub fn last_seq(&self) -> u64 {
        self.inner.lock().0
    }
}

/// One line of the conversation: what was said and its translation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// Changes whenever the line does (a client asks for lines with
    /// `seq > since` and replaces the line of the same session and
    /// utterance).
    pub seq: u64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    pub utterance: u64,
    /// When it was first heard or translated (ms since the Unix epoch): a
    /// stable key to order the lines of both sessions by.
    pub time_ms: u64,
    pub source_lang: Lang,
    pub target_lang: Lang,
    pub source: String,
    /// Empty until translated.
    pub translation: String,
    /// Some of the translation was spoken (false: not yet, or skipped).
    pub spoken: bool,
    /// Some of the translation was not spoken because playback fell too far
    /// behind (`EventKind::Skipped`). With `spoken` too: partly spoken.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skipped: bool,
}

/// What [`LineStore`] needs to know about a session.
#[derive(Debug, Clone)]
pub struct LineSession {
    pub name: String,
    pub direction: Option<Direction>,
    pub source_lang: Lang,
    pub target_lang: Lang,
}

/// The conversation so far, built from the events: one [`Line`] per
/// utterance that was heard or translated. Unlike [`EventLog`] it keeps
/// only final text, so it holds a long conversation (the oldest lines go
/// past `capacity`).
pub struct LineStore {
    inner: Mutex<Lines>,
    capacity: usize,
}

struct Lines {
    seq: u64,
    lines: VecDeque<Line>,
    sessions: Vec<LineSession>,
    /// Utterances spoken (or skipped) before their line existed.
    spoken_early: HashSet<(String, u64)>,
    skipped_early: HashSet<(String, u64)>,
}

impl LineStore {
    pub fn new(sessions: Vec<LineSession>, capacity: usize) -> Self {
        LineStore {
            inner: Mutex::new(Lines {
                seq: 0,
                lines: VecDeque::new(),
                sessions,
                spoken_early: HashSet::new(),
                skipped_early: HashSet::new(),
            }),
            capacity,
        }
    }

    pub fn observe(&self, ev: &Event) {
        let mut g = self.inner.lock();
        let g = &mut *g;
        type Change = Box<dyn FnOnce(&mut Line)>;
        let (utterance, change): (u64, Change) = match &ev.kind {
            EventKind::Transcript { text, is_final: true, utterance } if !text.trim().is_empty() => {
                let text = text.trim().to_string();
                (*utterance, Box::new(move |l: &mut Line| {
                    if l.source.is_empty() {
                        l.source = text;
                    } else if !l.source.ends_with(&text) {
                        l.source.push(' ');
                        l.source.push_str(&text);
                    }
                }))
            }
            EventKind::Translation { source, text, is_final: true, utterance } => {
                let (source, text) = (source.trim().to_string(), text.trim().to_string());
                (*utterance, Box::new(move |l: &mut Line| {
                    if !source.is_empty() {
                        l.source = source;
                    }
                    l.translation = text;
                }))
            }
            EventKind::Speaking { utterance, .. } => {
                let key = (ev.session.clone(), *utterance);
                if !g.lines.iter().rev().any(|l| l.session == key.0 && l.utterance == key.1) {
                    g.spoken_early.insert(key);
                    return;
                }
                (*utterance, Box::new(|l: &mut Line| l.spoken = true))
            }
            EventKind::Skipped { utterance, .. } => {
                let key = (ev.session.clone(), *utterance);
                if !g.lines.iter().rev().any(|l| l.session == key.0 && l.utterance == key.1) {
                    g.skipped_early.insert(key);
                    return;
                }
                (*utterance, Box::new(|l: &mut Line| l.skipped = true))
            }
            _ => return,
        };
        let at = g.lines.iter().rposition(|l| l.session == ev.session && l.utterance == utterance);
        let mut line = match at.and_then(|i| g.lines.remove(i)) {
            Some(l) => l,
            None => {
                let s = g.sessions.iter().find(|s| s.name == ev.session);
                let und = || Lang::new("und");
                Line {
                    seq: 0,
                    session: ev.session.clone(),
                    direction: s.and_then(|s| s.direction),
                    utterance,
                    time_ms: 0,
                    source_lang: s.map_or_else(und, |s| s.source_lang.clone()),
                    target_lang: s.map_or_else(und, |s| s.target_lang.clone()),
                    source: String::new(),
                    translation: String::new(),
                    spoken: g.spoken_early.remove(&(ev.session.clone(), utterance)),
                    skipped: g.skipped_early.remove(&(ev.session.clone(), utterance)),
                }
            }
        };
        change(&mut line);
        g.seq += 1;
        line.seq = g.seq;
        if line.time_ms == 0 {
            line.time_ms = if ev.time_ms > 0 { ev.time_ms } else { now_ms() };
        }
        g.lines.push_back(line);
        while g.lines.len() > self.capacity {
            g.lines.pop_front();
        }
    }

    /// Lines changed after `since`, oldest change first.
    pub fn since(&self, since: u64) -> Vec<Line> {
        let g = self.inner.lock();
        g.lines.iter().filter(|l| l.seq > since).cloned().collect()
    }

    pub fn last_seq(&self) -> u64 {
        self.inner.lock().seq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(i: u64) -> Event {
        Event { seq: 0, session: "s".into(), at_ms: i, time_ms: 0, kind: EventKind::SpeechStart }
    }

    #[test]
    fn bounded_and_sequenced() {
        let log = EventLog::new(3);
        for i in 0..5 {
            log.push(ev(i));
        }
        let all = log.since(0);
        assert_eq!(all.iter().map(|e| e.seq).collect::<Vec<_>>(), vec![3, 4, 5]);
        assert_eq!(log.since(4).len(), 1);
    }

    #[test]
    fn json_shape() {
        let e = Event {
            seq: 1,
            session: "a".into(),
            at_ms: 10,
            time_ms: 1_700_000_000_000,
            kind: EventKind::Transcript { text: "hi".into(), is_final: true, utterance: 3 },
        };
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains("\"type\":\"transcript\""), "{j}");
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
    }

    fn at(session: &str, kind: EventKind) -> Event {
        Event { seq: 0, session: session.into(), at_ms: 0, time_ms: 5, kind }
    }

    #[test]
    fn lines_follow_their_utterance() {
        let store = LineStore::new(
            vec![LineSession {
                name: "out".into(),
                direction: Some(Direction::Outgoing),
                source_lang: Lang::new("ru"),
                target_lang: Lang::new("en"),
            }],
            2,
        );
        let tr = |text: &str, is_final, utterance| EventKind::Transcript { text: text.into(), is_final, utterance };
        store.observe(&at("out", tr("при", false, 0)));
        assert!(store.since(0).is_empty(), "partials make no line");
        store.observe(&at("out", tr("привет", true, 0)));
        store.observe(&at("out", EventKind::Speaking { text: "Hi".into(), utterance: 1 }));
        store.observe(&at("out", tr("как дела", true, 1)));
        let seen = store.last_seq();
        let first_time = store.since(0)[0].time_ms;
        store.observe(&at(
            "out",
            EventKind::Translation { source: "привет".into(), text: "hi".into(), is_final: true, utterance: 0 },
        ));
        let changed = store.since(seen);
        assert_eq!(changed.len(), 1);
        let l = &changed[0];
        assert_eq!(l.time_ms, first_time, "the time stays");
        assert_eq!((l.utterance, l.source.as_str(), l.translation.as_str(), l.spoken), (0, "привет", "hi", false));
        assert_eq!((l.direction, l.source_lang.as_str(), l.target_lang.as_str()), (Some(Direction::Outgoing), "ru", "en"));
        let all = store.since(0);
        assert_eq!(all.iter().map(|l| l.utterance).collect::<Vec<_>>(), [1, 0], "by last change");
        assert!(all[0].spoken, "spoken before its line existed");
        store.observe(&at("out", tr("третья", true, 2)));
        assert_eq!(store.since(0).len(), 2, "capped");
        // an unknown session still gets lines
        store.observe(&at("x", tr("y", true, 0)));
        assert_eq!(store.since(0).last().unwrap().source_lang.as_str(), "und");
    }

    #[test]
    fn skipped_phrases_are_marked() {
        let store = LineStore::new(Vec::new(), 10);
        let tr = |text: &str, utterance| EventKind::Transcript { text: text.into(), is_final: true, utterance };
        let skip = |utterance| EventKind::Skipped { text: "x".into(), backlog_ms: 9_000, utterance };
        store.observe(&at("out", skip(0)));
        store.observe(&at("out", tr("раз", 0)));
        store.observe(&at("out", tr("два", 1)));
        store.observe(&at("out", EventKind::Speaking { text: "two".into(), utterance: 1 }));
        store.observe(&at("out", skip(1)));
        store.observe(&at("out", tr("три", 2)));
        let l = store.since(0);
        let flags: Vec<(u64, bool, bool)> = l.iter().map(|l| (l.utterance, l.spoken, l.skipped)).collect();
        assert_eq!(flags, [(0, false, true), (1, true, true), (2, false, false)]);
        // older clients and daemons: the field is optional and left out when false
        let j = serde_json::to_string(&l[2]).unwrap();
        assert!(!j.contains("skipped"), "{j}");
        assert!(!serde_json::from_str::<Line>(&j).unwrap().skipped);
    }

    #[test]
    fn events_of_older_daemons_parse() {
        let old = r#"{"seq":7,"session":"a","at_ms":5,"type":"translation","source":"привет","text":"hi","is_final":true}"#;
        let e: Event = serde_json::from_str(old).unwrap();
        assert_eq!((e.time_ms, &e.kind), (0, &EventKind::Translation { source: "привет".into(), text: "hi".into(), is_final: true, utterance: 0 }));
        let old = r#"{"seq":8,"session":"a","at_ms":6,"type":"skipped","text":"x","backlog_ms":9000}"#;
        assert!(matches!(serde_json::from_str::<Event>(old).unwrap().kind, EventKind::Skipped { utterance: 0, .. }));
    }
}
