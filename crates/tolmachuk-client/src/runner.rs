//! `tolmachukd … --json` run in the background: model downloads and imports,
//! and the computer check (`tolmachukd selftest --json`).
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
use tolmachuk_core::check::{SelftestEvent, SysInfo};
use tolmachuk_core::models::{ModelList, ModelsEvent, Verified, CHOSEN_MODELS_ENV};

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

impl JsonEvent for SelftestEvent {
    fn error_message(&self) -> Option<&str> {
        match self {
            SelftestEvent::Error { message } => Some(message),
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
        let mut cmd = background_command(exe);
        cmd.args(args);
        Self::spawn_command(cmd, notify)
    }

    /// Runs `cmd` (its program and arguments set) the same way.
    pub fn spawn_command(mut cmd: std::process::Command, notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<Self> {
        let exe = PathBuf::from(cmd.get_program());
        let mut child = cmd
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
        None => format!("tolmachukd {code}"),
    }
}

/// `tolmachukd models …` for an app.
#[derive(Debug, Clone)]
pub struct Models {
    pub exe: PathBuf,
    /// The models folder chosen in the app, passed on as
    /// [`CHOSEN_MODELS_ENV`]; `None` = the system's own.
    pub models_dir: Option<PathBuf>,
}

impl Default for Models {
    fn default() -> Self {
        Models { exe: daemon_executable(), models_dir: None }
    }
}

pub type ModelsRunner = JsonRunner<ModelsEvent>;
pub type SelftestRunner = JsonRunner<SelftestEvent>;

impl Models {
    /// `tolmachukd` with the chosen models folder.
    fn command(&self) -> std::process::Command {
        let mut cmd = background_command(&self.exe);
        if let Some(d) = &self.models_dir {
            cmd.env(CHOSEN_MODELS_ENV, d);
        }
        cmd
    }

    fn spawn<E: JsonEvent>(&self, args: &[String], notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<JsonRunner<E>> {
        let mut cmd = self.command();
        cmd.args(args);
        JsonRunner::spawn_command(cmd, notify)
    }

    /// The catalogue and what is installed (`models list --json`). Blocks
    /// for a moment: call it off the UI thread.
    pub fn list(&self) -> anyhow::Result<ModelList> {
        let out = self.output(&["models", "list", "--json"])?;
        serde_json::from_slice(&out).context("unexpected output of tolmachukd models list")
    }

    /// Hashes every file of the packages: slow for big ones.
    pub fn verify(&self, ids: &[String]) -> anyhow::Result<Vec<Verified>> {
        let mut args = vec!["models".to_string(), "verify".into(), "--json".into()];
        args.extend(ids.iter().cloned());
        let out = self.command().args(&args).stdin(Stdio::null()).output()?;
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
        self.spawn(&args, notify)
    }

    pub fn import(&self, path: &Path, notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<ModelsRunner> {
        let args = vec!["models".to_string(), "import".into(), "--json".into(), path.display().to_string()];
        self.spawn(&args, notify)
    }

    /// This computer: memory, GPU, free space, programs (`sysinfo --json`).
    /// Blocks for a moment (llama.cpp lists its GPUs): call it off the UI
    /// thread.
    pub fn sysinfo(&self) -> anyhow::Result<SysInfo> {
        let out = self.output(&["sysinfo", "--json"])?;
        serde_json::from_slice(&out).context("unexpected output of tolmachukd sysinfo")
    }

    /// The computer check on the engines of `config` (`selftest --json`).
    /// It loads the models: run it only while translation is stopped.
    pub fn selftest(&self, config: &Path, notify: impl Fn() + Send + Sync + 'static) -> anyhow::Result<SelftestRunner> {
        let args = vec!["-c".to_string(), config.display().to_string(), "selftest".into(), "--json".into()];
        self.spawn(&args, notify)
    }

    fn output(&self, args: &[&str]) -> anyhow::Result<Vec<u8>> {
        let out = self
            .command()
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

    #[test]
    fn the_chosen_models_folder_goes_to_every_command() {
        let env = |m: &Models| {
            m.command().get_envs().find(|(k, _)| *k == CHOSEN_MODELS_ENV).and_then(|(_, v)| v.map(PathBuf::from))
        };
        let mut m = Models { exe: PathBuf::from("tolmachukd"), models_dir: None };
        assert_eq!(env(&m), None);
        m.models_dir = Some(PathBuf::from("D:/Tolmachuk models"));
        assert_eq!(env(&m), Some(PathBuf::from("D:/Tolmachuk models")));
    }

    /// Lines as `tolmachukd models download --json` prints them.
    const DOWNLOAD: &str = r#"{"event":"start","packages":["tts-piper-uk"],"total":63201294}
{"event":"skipped","package":"tts-kokoro-en","reason":"installed"}
{"event":"progress","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2","done":1048576,"total":63201294,"overall_done":1048576,"overall_total":63201294}
{"event":"verifying","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2"}
{"event":"unpacking","package":"tts-piper-uk","file":"vits-piper-uk_UA-ukrainian_tts-medium.tar.bz2"}
{"event":"installed","package":"tts-piper-uk","dir":"C:\\Users\\x\\AppData\\Local\\tolmachuk\\models\\vits-piper-uk_UA-ukrainian_tts-medium"}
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
        // and they are what tolmachukd writes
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
    fn selftest_lines_parse() {
        // as `tolmachukd selftest --json` prints them (shortened)
        let text = r#"{"event":"loading","engine":"ast"}
{"event":"measuring","session":"me-to-them","together":false,"step":1,"steps":3}
{"event":"report","report":{"results":[{"session":"me-to-them","direction":"outgoing","source_lang":"ru","target_lang":"en","chain":"ast","problem":null,"alone":{"rtf":0.45,"end_to_end_ms":2900.0,"first_piece_ms":2100.0,"tts_first_audio_ms":300.0,"tts_rtf":0.1,"phrases":2},"together":null}],"verdict":{"level":"pass","end_to_end_ms":2900.0,"reasons":[],"suggestions":[]},"speech":"x"}}
{"event":"error","message":"loading engine \"ast\": out of memory"}
"#;
        let mut ev = Vec::new();
        read_events(text.as_bytes(), |r: Result<SelftestEvent, String>| ev.push(r.unwrap()));
        assert_eq!(ev.len(), 4);
        let SelftestEvent::Report { report } = &ev[2] else { panic!("{:?}", ev[2]) };
        assert_eq!(report.verdict.level, tolmachuk_core::check::Level::Pass);
        assert_eq!(report.results[0].alone.as_ref().unwrap().rtf, 0.45);
        assert_eq!(ev[3].error_message(), Some("loading engine \"ast\": out of memory"));
    }

    #[test]
    fn failure_message_prefers_the_error_event() {
        let stderr: VecDeque<String> = ["warning", "Error: no space left on device", ""].map(String::from).into();
        assert_eq!(failure_message(Some("checksum mismatch"), &stderr, "exited with 1"), "checksum mismatch");
        assert_eq!(failure_message(None, &stderr, "exited with 1"), "no space left on device");
        assert_eq!(failure_message(None, &VecDeque::new(), "exited with 1"), "tolmachukd exited with 1");
    }
}
