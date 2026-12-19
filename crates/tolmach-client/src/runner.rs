//! `tolmachd … --json` run in the background: model downloads and imports
//! now, the computer check (`tolmachd selftest --json`, Phase 8) later.
//!
//! [`JsonRunner`] spawns the command, parses each stdout line as an event,
//! keeps the tail of stderr (drained on its own thread, so the child never
//! blocks on a full pipe), and can be cancelled. Its outcome is
//! [`Outcome::Done`], [`Outcome::Failed`] (with the last `error` event's
//! message, else the end of stderr, else the exit code) or
//! [`Outcome::Cancelled`]: a cancel is not a failure.

use crate::daemon::{background_command, daemon_executable};
use anyhow::{bail, Context};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use tolmach_core::models::{ModelList, ModelsEvent, Verified};

/// An event type a command prints, one JSON object a line.
pub trait JsonEvent: DeserializeOwned + Send + 'static {
    /// The message of an error event.
    fn error_message(&self) -> Option<&str> {
        None
    }
}

impl JsonEvent for ModelsEvent {
    fn error_message(&self) -> Option<&str> {
        match self {
            ModelsEvent::Error { message, .. } => Some(message),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed(String),
    Cancelled,
}

/// Lines of stderr kept for a failure message.
const STDERR_LINES: usize = 20;

struct Inner<E> {
    /// Events not yet taken.
    events: Vec<E>,
    last_error: Option<String>,
    /// Lines of stdout that were not events.
    unparsed: Vec<String>,
    stderr: VecDeque<String>,
    outcome: Option<Outcome>,
    cancelled: bool,
}

pub struct JsonRunner<E> {
    inner: Arc<Mutex<Inner<E>>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl<E> Clone for JsonRunner<E> {
    fn clone(&self) -> Self {
        Self { inner: self.inner.clone(), child: self.child.clone() }
    }
}

impl<E: JsonEvent> JsonRunner<E> {
    /// Run `exe args…`; `notify` is called (on another thread) after each
    /// event and when the command ends.
    pub fn spawn(exe: &Path, args: &[String], notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Self> {
        let mut child = background_command(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {}", exe.display()))?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take().context("no stderr")?;
        let runner = JsonRunner {
            inner: Arc::new(Mutex::new(Inner {
                events: Vec::new(),
                last_error: None,
                unparsed: Vec::new(),
                stderr: VecDeque::new(),
                outcome: None,
                cancelled: false,
            })),
            child: Arc::new(Mutex::new(Some(child))),
        };
        let notify = Arc::new(notify);

        let inner = runner.inner.clone();
        let err_thread = std::thread::spawn(move || {
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                let mut i = inner.lock();
                if i.stderr.len() == STDERR_LINES {
                    i.stderr.pop_front();
                }
                i.stderr.push_back(line);
            }
        });

        let r = runner.clone();
        std::thread::spawn(move || {
            read_events(stdout, |ev: Result<E, String>| {
                let mut i = r.inner.lock();
                match ev {
                    Ok(ev) => {
                        if let Some(m) = ev.error_message() {
                            i.last_error = Some(m.to_string());
                        }
                        i.events.push(ev);
                    }
                    Err(line) => i.unparsed.push(line),
                }
                drop(i);
                notify();
            });
            let _ = err_thread.join();
            let status = r.child.lock().take().map(|mut c| c.wait());
            let mut i = r.inner.lock();
            i.outcome = Some(if i.cancelled {
                Outcome::Cancelled
            } else {
                match status {
                    Some(Ok(s)) if s.success() => Outcome::Done,
                    other => {
                        let code = match other {
                            Some(Ok(s)) => format!("exited with {s}"),
                            Some(Err(e)) => format!("{e}"),
                            None => "lost".into(),
                        };
                        Outcome::Failed(failure_message(i.last_error.as_deref(), &i.stderr, &code))
                    }
                }
            });
            drop(i);
            notify();
        });
        Ok(runner)
    }

    /// The events since the last call.
    pub fn take_events(&self) -> Vec<E> {
        std::mem::take(&mut self.inner.lock().events)
    }

    /// `None` while it runs.
    pub fn outcome(&self) -> Option<Outcome> {
        self.inner.lock().outcome.clone()
    }

    pub fn is_running(&self) -> bool {
        self.outcome().is_none()
    }

    /// Stop it (kills the process; a download resumes where it stopped).
    pub fn cancel(&self) {
        self.inner.lock().cancelled = true;
        if let Some(c) = self.child.lock().as_mut() {
            let _ = c.kill();
        }
    }
}

/// Parses JSON lines; a line that is no event goes to `f` as `Err(line)`.
pub fn read_events<E: DeserializeOwned>(r: impl Read, mut f: impl FnMut(Result<E, String>)) {
    for line in BufReader::new(r).lines().map_while(Result::ok) {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        f(serde_json::from_str(t).map_err(|_| line.clone()));
    }
}

fn failure_message(last_error: Option<&str>, stderr: &VecDeque<String>, code: &str) -> String {
    if let Some(e) = last_error {
        return e.to_string();
    }
    let tail: Vec<&str> = stderr.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
    match tail.last() {
        Some(last) => last.trim_start_matches("Error: ").to_string(),
        None => format!("tolmachd {code}"),
    }
}

/// `tolmachd models …` for an app.
#[derive(Debug, Clone)]
pub struct Models {
    pub exe: PathBuf,
}

impl Default for Models {
    fn default() -> Self {
        Models { exe: daemon_executable() }
    }
}

pub type ModelsRunner = JsonRunner<ModelsEvent>;

impl Models {
    /// The catalogue and what is installed (`models list --json`). Blocks
    /// for a moment: call it off the UI thread.
    pub fn list(&self) -> anyhow::Result<ModelList> {
        let out = self.output(&["models", "list", "--json"])?;
        serde_json::from_slice(&out).context("unexpected output of tolmachd models list")
    }

    /// Hashes every file of the packages: slow for big ones.
    pub fn verify(&self, ids: &[String]) -> anyhow::Result<Vec<Verified>> {
        let mut args = vec!["models".to_string(), "verify".into(), "--json".into()];
        args.extend(ids.iter().cloned());
        let out = background_command(&self.exe).args(&args).stdin(Stdio::null()).output()?;
        // exit code 1 when a package differs: the lines say which
        let mut v = Vec::new();
        read_events(&out.stdout[..], |r: Result<Verified, String>| v.extend(r.ok()));
        if v.is_empty() && !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(v)
    }

    pub fn remove(&self, ids: &[String]) -> anyhow::Result<()> {
        let mut args = vec!["models".to_string(), "remove".into()];
        args.extend(ids.iter().cloned());
        self.output(&args.iter().map(String::as_str).collect::<Vec<_>>()).map(drop)
    }

    pub fn download(&self, ids: &[String], notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<ModelsRunner> {
        let mut args = vec!["models".to_string(), "download".into(), "--json".into()];
        args.extend(ids.iter().cloned());
        JsonRunner::spawn(&self.exe, &args, notify)
    }

    pub fn import(&self, path: &Path, notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<ModelsRunner> {
        let args = vec!["models".to_string(), "import".into(), "--json".into(), path.display().to_string()];
        JsonRunner::spawn(&self.exe, &args, notify)
    }

    fn output(&self, args: &[&str]) -> anyhow::Result<Vec<u8>> {
        let out = background_command(&self.exe)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .with_context(|| format!("cannot run {}", self.exe.display()))?;
        if !out.status.success() {
            bail!("{}", String::from_utf8_lossy(&out.stderr).trim().trim_start_matches("Error: "));
        }
        Ok(out.stdout)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines as `tolmachd models download --json` prints them.
    const DOWNLOAD: &str = r#"{"event":"start","packages":["tts-piper-uk"],"total":63201294}
{"event":"skipped","package":"tts-kokoro-en","reason":"installed"}
{"event":"progress","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2","done":1048576,"total":63201294,"overall_done":1048576,"overall_total":63201294}
{"event":"verifying","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2"}
{"event":"unpacking","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2"}
{"event":"installed","package":"tts-piper-uk","dir":"C:\\Users\\x\\AppData\\Local\\tolmach\\models\\vits-piper-uk_UA-ukrainian_tts-medium"}
{"event":"done"}
"#;

    #[test]
    fn download_lines_parse() {
        let mut ev = Vec::new();
        read_events(DOWNLOAD.as_bytes(), |r: Result<ModelsEvent, String>| ev.push(r.unwrap()));
        assert_eq!(ev.len(), 7);
        assert!(matches!(&ev[0], ModelsEvent::Start { packages, total: 63201294 } if packages.len() == 1));
        assert!(matches!(&ev[2], ModelsEvent::Progress { done: 1048576, .. }));
        assert_eq!(ev[6], ModelsEvent::Done);
        // and they are what tolmachd writes
        for (line, e) in DOWNLOAD.lines().zip(&ev) {
            assert_eq!(serde_json::from_str::<serde_json::Value>(line).unwrap(), serde_json::to_value(e).unwrap());
        }
    }

    #[test]
    fn start_with_nothing_to_do_and_errors() {
        let text = "{\"event\":\"start\",\"packages\":[],\"total\":0}\nnot json\n\
                    {\"event\":\"error\",\"message\":\"unknown package x\"}\n";
        let mut ok = Vec::new();
        let mut bad = Vec::new();
        read_events(text.as_bytes(), |r: Result<ModelsEvent, String>| match r {
            Ok(e) => ok.push(e),
            Err(l) => bad.push(l),
        });
        assert_eq!(bad, ["not json"]);
        assert_eq!(ok[1].error_message(), Some("unknown package x"));
        assert!(matches!(&ok[0], ModelsEvent::Start { packages, .. } if packages.is_empty()));
    }

    #[test]
    fn failure_message_prefers_the_error_event() {
        let stderr: VecDeque<String> = ["warning", "Error: no space left on device", ""].map(String::from).into();
        assert_eq!(failure_message(Some("checksum mismatch"), &stderr, "exited with 1"), "checksum mismatch");
        assert_eq!(failure_message(None, &stderr, "exited with 1"), "no space left on device");
        assert_eq!(failure_message(None, &VecDeque::new(), "exited with 1"), "tolmachd exited with 1");
    }
}
