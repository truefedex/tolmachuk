//! Control socket of the daemon (JSON lines, see `tolmach_core::control`).

use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tolmach_core::config::Config;
use tolmach_core::control::{default_socket_path, SessionStatus};
use tolmach_core::event::EventLog;

pub struct DaemonState {
    pub config_path: Option<PathBuf>,
    pub sessions: Mutex<Vec<SessionStatus>>,
    pub events: EventLog,
    pub shutdown: AtomicBool,
}

impl DaemonState {
    pub fn new(config_path: Option<PathBuf>) -> Self {
        Self {
            config_path,
            sessions: Mutex::new(Vec::new()),
            events: EventLog::new(2000),
            shutdown: AtomicBool::new(false),
        }
    }
}

pub fn socket_path(cfg: Option<&Config>) -> PathBuf {
    cfg.and_then(|c| c.general.control_socket.clone()).unwrap_or_else(default_socket_path)
}

pub struct ServerHandle {
    #[allow(dead_code)]
    path: PathBuf,
}

impl ServerHandle {
    pub fn close(self) {
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(unix)]
pub fn start(cfg: &Config, state: Arc<DaemonState>) -> anyhow::Result<ServerHandle> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::sync::atomic::Ordering;
    use tolmach_core::control::{Request, Response, Status};

    let path = socket_path(Some(cfg));
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            anyhow::bail!("another tolmachd is already listening on {}", path.display());
        }
        std::fs::remove_file(&path)?; // stale socket from a crash
    }
    let listener = UnixListener::bind(&path)?;
    tracing::info!(socket = %path.display(), "control socket listening");

    std::thread::Builder::new().name("control".into()).spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            let state = state.clone();
            std::thread::spawn(move || {
                let mut writer = match conn.try_clone() {
                    Ok(w) => w,
                    Err(_) => return,
                };
                for line in BufReader::new(conn).lines() {
                    let Ok(line) = line else { break };
                    let resp = match serde_json::from_str::<Request>(&line) {
                        Err(e) => Response::err(format!("bad request: {e}")),
                        Ok(Request::Status) => Response {
                            ok: true,
                            status: Some(Status {
                                version: env!("CARGO_PKG_VERSION").into(),
                                pid: std::process::id(),
                                config_path: state.config_path.clone(),
                                sessions: state.sessions.lock().clone(),
                                last_event_seq: state.events.last_seq(),
                            }),
                            ..Response::ok()
                        },
                        Ok(Request::Events { since }) => {
                            Response { events: state.events.since(since), ..Response::ok() }
                        }
                        Ok(Request::Shutdown) => {
                            state.shutdown.store(true, Ordering::SeqCst);
                            Response::ok()
                        }
                    };
                    let mut out = serde_json::to_string(&resp).unwrap_or_default();
                    out.push('\n');
                    if writer.write_all(out.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    })?;
    Ok(ServerHandle { path })
}

#[cfg(not(unix))]
pub fn start(_cfg: &Config, _state: Arc<DaemonState>) -> anyhow::Result<ServerHandle> {
    anyhow::bail!("control socket not implemented on this platform yet")
}
