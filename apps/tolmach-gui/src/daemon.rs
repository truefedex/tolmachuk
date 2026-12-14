//! Background link to the daemon over the control socket.
//!
//! A poller thread asks for status and new events twice a second and keeps
//! the latest view in a shared struct; the UI thread only reads it. Commands
//! (start, stop) run on short-lived threads so the window never blocks.

use parking_lot::Mutex;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tolmach_core::control::{self, Request, Status};
use tolmach_core::event::Event;

const MAX_EVENTS: usize = 500;

#[derive(Default)]
pub struct DaemonView {
    pub status: Option<Status>,
    pub last_error: Option<String>,
    pub events: VecDeque<Event>,
    pub last_seq: u64,
    pub note: Option<String>,
}

#[derive(Clone)]
pub struct DaemonLink {
    view: Arc<Mutex<DaemonView>>,
    socket: Arc<Mutex<PathBuf>>,
}

impl DaemonLink {
    pub fn start(socket: PathBuf, repaint: impl Fn() + Send + 'static) -> Self {
        let link = Self {
            view: Arc::new(Mutex::new(DaemonView::default())),
            socket: Arc::new(Mutex::new(socket)),
        };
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

    fn poll_once(&self) {
        let socket = self.socket.lock().clone();
        match control::request(&socket, &Request::Status) {
            Ok(resp) if resp.ok => {
                let status = resp.status;
                let since = {
                    let mut v = self.view.lock();
                    // A restarted daemon starts counting from zero again.
                    if let Some(s) = &status {
                        if s.last_event_seq < v.last_seq || v.status.as_ref().map(|o| o.pid) != Some(s.pid) {
                            v.last_seq = 0;
                            v.events.clear();
                        }
                    }
                    v.status = status;
                    v.last_error = None;
                    v.last_seq
                };
                if let Ok(resp) = control::request(&socket, &Request::Events { since }) {
                    let mut v = self.view.lock();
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

    pub fn shutdown(&self) {
        let socket = self.socket.lock().clone();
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

    /// Launch `tolmachd -c <config> run` detached from the window.
    pub fn launch(&self, config_path: &Path) {
        let exe = daemon_executable();
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("-c")
            .arg(config_path)
            .arg("run")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null());
        #[cfg(windows)]
        {
            // tolmachd is a console program: without this Windows opens a
            // console window for it (closing that window would kill it).
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let res = cmd.spawn();
        self.view.lock().note = Some(match res {
            Ok(child) => format!("started {} (pid {})", exe.display(), child.id()),
            Err(e) => format!("could not start {}: {e}", exe.display()),
        });
    }
}

/// `tolmachd` next to this executable (installed or `cargo build` layout),
/// otherwise whatever is on `PATH`.
fn daemon_executable() -> PathBuf {
    let name = format!("tolmachd{}", std::env::consts::EXE_SUFFIX);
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
