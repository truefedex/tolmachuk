//! Events emitted by running sessions: live subtitles, latency metrics, errors.
//! The daemon keeps a bounded log of them and serves it to the GUI.

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    /// Monotonic sequence number assigned by [`EventLog`] (0 before logging).
    #[serde(default)]
    pub seq: u64,
    pub session: String,
    /// Milliseconds since the session started.
    pub at_ms: u64,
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
    Transcript { text: String, is_final: bool },
    Translation { source: String, text: String, is_final: bool },
    Speaking { text: String },
    /// Per-stage latency. Stages: `asr_finalize` (speech end -> final text),
    /// `mt`, `ast_first` and `ast` (speech end -> the first words of the
    /// translation, and all of it), `tts_first_audio`, `processing` (speech
    /// end -> first translated audio ready), `playback_wait` (that audio waits
    /// behind earlier speech; real-time outputs only) and `end_to_end` (speech
    /// end -> the translation starts to be heard = processing + playback_wait).
    Latency { stage: String, ms: u64 },
    /// A translated phrase was not spoken because playback was this far behind
    /// (see `CatchUpConfig`); it was still shown as a subtitle.
    Skipped { text: String, backlog_ms: u64 },
    /// The input device threw away this much audio (since the last such
    /// event) because the session did not read it in time: speech was lost.
    InputDropped { ms: u64 },
    Error { message: String },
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

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(i: u64) -> Event {
        Event { seq: 0, session: "s".into(), at_ms: i, kind: EventKind::SpeechStart }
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
            kind: EventKind::Transcript { text: "hi".into(), is_final: true },
        };
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains("\"type\":\"transcript\""), "{j}");
        assert_eq!(serde_json::from_str::<Event>(&j).unwrap(), e);
    }
}
