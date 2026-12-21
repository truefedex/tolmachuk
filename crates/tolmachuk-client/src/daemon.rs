//! Background link to the daemon over the control socket, and launching it.
//!
//! A poller thread asks for status, new events and changed conversation
//! lines twice a second and keeps the latest view in a shared struct; the UI
//! thread only reads it. Commands (start, stop, restart) run on short-lived
//! threads so a window never blocks.

use crate::conversation::Conversation;
use anyhow::{bail, Context};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tolmachuk_core::control::{self, Phase, Request, Status};
use tolmachuk_core::event::Event;

const MAX_EVENTS: usize = 500;

#[derive(Default)]
pub struct DaemonView {
    pub status: Option<Status>,
    pub last_error: Option<String>,
    /// Recent events, for a log view (replayed history included).
    pub events: VecDeque<Event>,
    pub last_seq: u64,
    /// The outcome of the last command (started, stop requested, ...).
    pub note: Option<String>,
    /// Set when the daemon this link last started has exited, e.g.
    /// "tolmachukd exited with code 1" (another daemon holds the socket, a
    /// bad config); cleared by the next launch.
    pub exited: Option<String>,
    pub conversation: Conversation,
}

impl DaemonView {
    /// The daemon's phase, if it answers.
    pub fn phase(&self) -> Option<&Phase> {
        self.status.as_ref().map(|s| &s.phase)
    }
}

/// How to start `tolmachukd run`.
#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub exe: PathBuf,
    pub config: PathBuf,
    /// `--log-file`: the daemon writes its log there itself.
    pub log_file: Option<PathBuf>,
    /// Write the daemon's stdout and stderr to this file (the last run's
    /// only). Its stdout carries the subtitles, so only a debugging tool
    /// should; otherwise both go nowhere.
    pub capture_output: Option<PathBuf>,
}

impl LaunchOptions {
    /// For the simple app: the log in [`default_log_file`], output dropped.
    pub fn with_log_file(config: &Path) -> Self {
        LaunchOptions {
            exe: daemon_executable(),
            config: config.to_path_buf(),
            log_file: Some(default_log_file()),
            capture_output: None,
        }
    }
    /// For `tolmachuk-gui`: everything the daemon prints in `tolmachukd.log`
    /// beside the config.
    pub fn capture_beside(config: &Path) -> Self {
        LaunchOptions {
            exe: daemon_executable(),
            config: config.to_path_buf(),
            log_file: None,
            capture_output: Some(config.with_file_name("tolmachukd.log")),
        }
    }
}

/// `tolmachukd.log` in the local data folder.
pub fn default_log_file() -> PathBuf {
    dirs::data_local_dir().unwrap_or_else(|| PathBuf::from(".")).join("tolmachuk").join("tolmachukd.log")
}

#[derive(Clone)]
pub struct DaemonLink {
    view: Arc<Mutex<DaemonView>>,
    socket: Arc<Mutex<PathBuf>>,
    /// The daemon this link started, until it exits.
    child: Arc<Mutex<Option<Child>>>,
}

impl DaemonLink {
    pub fn start(socket: PathBuf, repaint: impl Fn() + Send + 'static) -> Self {
        let link = Self::new(socket);
        let l = link.clone();
        std::thread::Builder::new()
            .name("daemon-poll".into())
            .spawn(move || loop {
                l.poll_once();
                repaint();
                std::thread::sleep(Duration::from_millis(500));
            })
            .expect("spawn poller");
        link
    }

    /// A link that polls only when [`DaemonLink::poll_once`] is called.
    pub fn new(socket: PathBuf) -> Self {
        Self {
            view: Arc::new(Mutex::new(DaemonView::default())),
            socket: Arc::new(Mutex::new(socket)),
            child: Arc::default(),
        }
    }

    pub fn socket(&self) -> PathBuf {
        self.socket.lock().clone()
    }

    pub fn set_socket(&self, path: PathBuf) {
        let mut s = self.socket.lock();
        if *s != path {
            *s = path;
            *self.view.lock() = DaemonView::default();
        }
    }

    pub fn view(&self) -> parking_lot::MutexGuard<'_, DaemonView> {
        self.view.lock()
    }

    pub fn poll_once(&self) {
        self.reap();
        let socket = self.socket();
        match control::request(&socket, &Request::Status) {
            Ok(resp) if resp.ok => {
                let status = resp.status;
                let (since, line_seq) = {
                    let mut v = self.view.lock();
                    // A restarted daemon starts counting from zero again.
                    if let Some(s) = &status {
                        if s.last_event_seq < v.last_seq || v.status.as_ref().map(|o| o.pid) != Some(s.pid) {
                            v.last_seq = 0;
                            v.events.clear();
                        }
                        v.conversation.observe_status(s);
                    }
                    let wants_lines = status.as_ref().is_some_and(|s| s.last_line_seq > v.conversation.line_seq());
                    v.status = status;
                    v.last_error = None;
                    (v.last_seq, wants_lines.then(|| v.conversation.line_seq()))
                };
                if let Some(since) = line_seq {
                    if let Ok(resp) = control::request(&socket, &Request::Transcript { since }) {
                        self.view.lock().conversation.observe_lines(&resp.lines);
                    }
                }
                if let Ok(resp) = control::request(&socket, &Request::Events { since }) {
                    let mut v = self.view.lock();
                    v.conversation.observe_events(&resp.events);
                    for ev in resp.events {
                        v.last_seq = v.last_seq.max(ev.seq);
                        if v.events.len() == MAX_EVENTS {
                            v.events.pop_front();
                        }
                        v.events.push_back(ev);
                    }
                }
            }
            Ok(resp) => {
                let mut v = self.view.lock();
                v.status = None;
                v.last_error = resp.error;
            }
            Err(e) => {
                let mut v = self.view.lock();
                v.status = None;
                v.last_error = Some(format!("{e:#}"));
            }
        }
    }

    /// Notes a started daemon that has exited (and reaps it on unix).
    fn reap(&self) {
        let mut child = self.child.lock();
        let Some(c) = child.as_mut() else { return };
        if let Ok(Some(code)) = c.try_wait() {
            let text = match code.code() {
                Some(0) => "tolmachukd exited".to_string(),
                Some(n) => format!("tolmachukd exited with code {n}"),
                None => "tolmachukd was killed".to_string(),
            };
            *child = None;
            self.view.lock().exited = Some(text);
        }
    }

    /// Whether a daemon this link started is still running.
    pub fn child_running(&self) -> bool {
        self.reap();
        self.child.lock().is_some()
    }

    pub fn shutdown(&self) {
        let socket = self.socket();
        let view = self.view.clone();
        std::thread::spawn(move || {
            let note = match control::request(&socket, &Request::Shutdown) {
                Ok(r) if r.ok => "stop requested".to_string(),
                Ok(r) => format!("daemon refused: {}", r.error.unwrap_or_default()),
                Err(e) => format!("could not reach daemon: {e:#}"),
            };
            view.lock().note = Some(note);
        });
    }

    /// Launch `tolmachukd -c <config> run` detached from the window; returns
    /// its pid. The outcome is also in the view's `note`.
    pub fn launch(&self, opts: &LaunchOptions) -> anyhow::Result<u32> {
        let mut cmd = background_command(&opts.exe);
        cmd.arg("-c").arg(&opts.config).arg("run").stdin(Stdio::null());
        if let Some(log) = &opts.log_file {
            cmd.arg("--log-file").arg(log);
        }
        let mut log_note = String::new();
        match &opts.capture_output {
            Some(path) => match std::fs::File::create(path).and_then(|f| Ok((f.try_clone()?, f))) {
                Ok((out, err)) => {
                    cmd.stdout(out).stderr(err);
                    log_note = format!(", output in {}", path.display());
                }
                Err(e) => {
                    cmd.stdout(Stdio::null()).stderr(Stdio::null());
                    log_note = format!(", no output file ({}: {e})", path.display());
                }
            },
            None => {
                cmd.stdout(Stdio::null()).stderr(Stdio::null());
            }
        }
        if let Some(log) = &opts.log_file {
            log_note.push_str(&format!(", log in {}", log.display()));
        }
        let result = cmd.spawn();
        let mut v = self.view.lock();
        match result {
            Ok(child) => {
                let pid = child.id();
                v.note = Some(format!("started {} (pid {pid}){log_note}", opts.exe.display()));
                v.exited = None;
                drop(v);
                *self.child.lock() = Some(child);
                Ok(pid)
            }
            Err(e) => {
                v.note = Some(format!("could not start {}: {e}", opts.exe.display()));
                Err(e).with_context(|| format!("starting {}", opts.exe.display()))
            }
        }
    }

    /// Stop the running daemon, wait until it is gone (its socket or pipe
    /// no longer answers, and the process this link started has exited),
    /// then launch a new one. A daemon still loading an engine stops after
    /// it, hence the long `timeout`. Blocks: run it off the UI thread.
    pub fn restart_blocking(&self, opts: &LaunchOptions, timeout: Duration) -> anyhow::Result<u32> {
        let socket = self.socket();
        let _ = control::request(&socket, &Request::Shutdown);
        let t0 = Instant::now();
        loop {
            let answers = control::request(&socket, &Request::Status).is_ok();
            if !answers && !self.child_running() {
                break;
            }
            if t0.elapsed() > timeout {
                bail!("the daemon did not stop within {} s", timeout.as_secs());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        self.launch(opts)
    }

    /// [`DaemonLink::restart_blocking`] on another thread; the outcome goes
    /// to the view's `note`.
    pub fn restart(&self, opts: LaunchOptions) {
        let link = self.clone();
        std::thread::spawn(move || {
            if let Err(e) = link.restart_blocking(&opts, Duration::from_secs(40)) {
                link.view.lock().note = Some(format!("restart failed: {e:#}"));
            }
        });
    }
}

/// A command for `tolmachukd` that opens no window. tolmachukd is a console
/// program: without this Windows opens a console for it, and closing that
/// console would kill it.
pub fn background_command(exe: &Path) -> std::process::Command {
    #[allow(unused_mut)]
    let mut cmd = std::process::Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// `tolmachukd` next to this executable (installed or `cargo build` layout),
/// otherwise whatever is on `PATH`.
pub fn daemon_executable() -> PathBuf {
    sibling_executable("tolmachukd")
}

/// A program of ours next to this executable, else whatever is on `PATH`.
pub fn sibling_executable(base: &str) -> PathBuf {
    let name = format!("{base}{}", std::env::consts::EXE_SUFFIX);
    if let Ok(me) = std::env::current_exe() {
        if let Some(dir) = me.parent() {
            let candidate = dir.join(&name);
            if candidate.exists() {
                return candidate;
            }
        }
    }
    PathBuf::from(name)
}
