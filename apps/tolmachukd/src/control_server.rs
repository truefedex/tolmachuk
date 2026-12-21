//! Control socket of the daemon (JSON lines, see `tolmachuk_core::control`).

use parking_lot::Mutex;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tolmachuk_core::config::Config;
use tolmachuk_core::control::{default_socket_path, Phase, Resources, SessionStatus};
use tolmachuk_core::event::{EventLog, LineSession, LineStore};

/// Lines of the conversation kept for a client that is reopened.
pub const LINES_KEPT: usize = 20_000;

pub struct DaemonState {
    pub config_path: Option<PathBuf>,
    pub phase: Mutex<Phase>,
    pub sessions: Mutex<Vec<SessionStatus>>,
    pub events: EventLog,
    pub lines: LineStore,
    pub resources: Mutex<Option<Resources>>,
    pub shutdown: AtomicBool,
    /// Every phase set, for tests (stubs load too fast to see `starting`).
    #[cfg(test)]
    pub phases: Mutex<Vec<Phase>>,
}

impl DaemonState {
    #[cfg(test)]
    pub fn new(config_path: Option<PathBuf>) -> Self {
        Self::with_sessions(config_path, Vec::new())
    }

    /// For running `cfg`: the line store knows its sessions' directions and
    /// languages.
    pub fn for_config(config_path: Option<PathBuf>, cfg: &Config) -> Self {
        let sessions = cfg
            .sessions
            .iter()
            .filter(|s| s.enabled)
            .map(|s| LineSession {
                name: s.name.clone(),
                direction: s.direction_or_guess(),
                source_lang: s.source_lang.clone(),
                target_lang: s.target_lang.clone(),
            })
            .collect();
        Self::with_sessions(config_path, sessions)
    }

    fn with_sessions(config_path: Option<PathBuf>, sessions: Vec<LineSession>) -> Self {
        Self {
            config_path,
            phase: Mutex::new(Phase::Starting { step: "Starting".into(), stage: None, package: None }),
            sessions: Mutex::new(Vec::new()),
            events: EventLog::new(2000),
            lines: LineStore::new(sessions, LINES_KEPT),
            resources: Mutex::new(None),
            shutdown: AtomicBool::new(false),
            #[cfg(test)]
            phases: Mutex::new(Vec::new()),
        }
    }

    pub fn set_phase(&self, p: Phase) {
        match &p {
            Phase::Failed { error, .. } => tracing::error!("{error}"),
            Phase::Starting { step, .. } => tracing::info!("{step}"),
            other => tracing::info!(phase = ?other, "phase"),
        }
        #[cfg(test)]
        self.phases.lock().push(p.clone());
        *self.phase.lock() = p;
    }

    pub fn shutdown_requested(&self) -> bool {
        self.shutdown.load(std::sync::atomic::Ordering::SeqCst)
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

/// Answer JSON-line requests on one connection until the client hangs up.
fn serve_connection(reader: impl std::io::Read, mut writer: impl std::io::Write, state: &DaemonState) {
    use std::io::{BufRead, BufReader};
    use std::sync::atomic::Ordering;
    use tolmachuk_core::control::{Request, Response, Status};

    for line in BufReader::new(reader).lines() {
        let Ok(line) = line else { break };
        let resp = match serde_json::from_str::<Request>(&line) {
            Err(e) => Response::err(format!("bad request: {e}")),
            Ok(Request::Status) => Response {
                ok: true,
                status: Some(Status {
                    version: env!("CARGO_PKG_VERSION").into(),
                    pid: std::process::id(),
                    config_path: state.config_path.clone(),
                    phase: state.phase.lock().clone(),
                    sessions: state.sessions.lock().clone(),
                    last_event_seq: state.events.last_seq(),
                    last_line_seq: state.lines.last_seq(),
                    resources: state.resources.lock().clone(),
                }),
                ..Response::ok()
            },
            Ok(Request::Events { since }) => Response { events: state.events.since(since), ..Response::ok() },
            Ok(Request::Transcript { since }) => Response { lines: state.lines.since(since), ..Response::ok() },
            Ok(Request::Shutdown) => {
                state.shutdown.store(true, Ordering::SeqCst);
                Response::ok()
            }
        };
        let mut out = serde_json::to_string(&resp).unwrap_or_default();
        out.push('\n');
        if writer.write_all(out.as_bytes()).and_then(|_| writer.flush()).is_err() {
            break;
        }
    }
}

#[cfg(unix)]
pub fn start(cfg: &Config, state: Arc<DaemonState>) -> anyhow::Result<ServerHandle> {
    use std::os::unix::net::{UnixListener, UnixStream};

    let path = socket_path(Some(cfg));
    if path.exists() {
        if UnixStream::connect(&path).is_ok() {
            anyhow::bail!("another tolmachukd is already listening on {}", path.display());
        }
        std::fs::remove_file(&path)?; // stale socket from a crash
    }
    let listener = UnixListener::bind(&path)?;
    tracing::info!(socket = %path.display(), "control socket listening");

    std::thread::Builder::new().name("control".into()).spawn(move || {
        for conn in listener.incoming() {
            let Ok(conn) = conn else { continue };
            let Ok(writer) = conn.try_clone() else { continue };
            let state = state.clone();
            std::thread::spawn(move || serve_connection(conn, writer, &state));
        }
    })?;
    Ok(ServerHandle { path })
}

/// Named pipe server: one pipe instance per client, created in a loop. The
/// first instance is created with FILE_FLAG_FIRST_PIPE_INSTANCE, so a second
/// daemon on the same pipe name fails instead of sharing it. Remote clients
/// are rejected; the default pipe DACL lets other local users only read,
/// so only this user (and admins/SYSTEM) can send requests.
#[cfg(windows)]
pub fn start(cfg: &Config, state: Arc<DaemonState>) -> anyhow::Result<ServerHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_PIPE_CONNECTED, HANDLE, INVALID_HANDLE_VALUE};
    use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let path = socket_path(Some(cfg));
    let name = HSTRING::from(path.as_os_str());
    let create = move |first: bool| -> std::io::Result<OwnedHandle> {
        let mut mode = PIPE_ACCESS_DUPLEX;
        if first {
            mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
        }
        // SAFETY: plain Win32 call with a valid, NUL-terminated name.
        let h: HANDLE = unsafe {
            CreateNamedPipeW(
                &name,
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                64 * 1024,
                4 * 1024,
                0,
                None,
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: `h` is a fresh handle we own.
        Ok(unsafe { OwnedHandle::from_raw_handle(h.0) })
    };

    let mut next = create(true).map_err(|e| {
        anyhow::anyhow!("cannot create control pipe {} (another tolmachukd running?): {e}", path.display())
    })?;
    tracing::info!(pipe = %path.display(), "control pipe listening");

    std::thread::Builder::new().name("control".into()).spawn(move || loop {
        let pipe = next;
        // SAFETY: `pipe` is a valid pipe handle; blocking connect (no OVERLAPPED).
        let connected = match unsafe { ConnectNamedPipe(HANDLE(pipe.as_raw_handle()), None) } {
            Ok(()) => true,
            Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
        };
        // Always have the next instance ready before serving this one.
        next = match create(false) {
            Ok(h) => h,
            Err(e) => {
                tracing::error!("control pipe: cannot create another instance: {e}");
                return;
            }
        };
        if !connected {
            continue; // client vanished between open and connect; drop the instance
        }
        let file = std::fs::File::from(pipe);
        let Ok(writer) = file.try_clone() else { continue };
        let state = state.clone();
        std::thread::spawn(move || serve_connection(file, writer, &state));
    })?;
    Ok(ServerHandle { path })
}

#[cfg(not(any(unix, windows)))]
pub fn start(_cfg: &Config, _state: Arc<DaemonState>) -> anyhow::Result<ServerHandle> {
    anyhow::bail!("control socket not implemented on this platform yet")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use tolmachuk_core::control::{request, Request};

    #[test]
    fn status_and_shutdown_round_trip() {
        let name = format!("tolmachuk-test-{}", std::process::id());
        let path = if cfg!(windows) {
            PathBuf::from(format!(r"\\.\pipe\{name}"))
        } else {
            std::env::temp_dir().join(format!("{name}.sock"))
        };
        let mut cfg = Config::default();
        cfg.general.control_socket = Some(path.clone());
        let state = Arc::new(DaemonState::new(None));
        let server = start(&cfg, state.clone()).unwrap();

        // A second server on the same path is refused.
        assert!(start(&cfg, Arc::new(DaemonState::new(None))).is_err());

        for _ in 0..3 {
            let status = request(&path, &Request::Status).unwrap().status.unwrap();
            assert_eq!(status.pid, std::process::id());
        }
        assert!(!state.shutdown.load(Ordering::SeqCst));
        assert!(request(&path, &Request::Shutdown).unwrap().ok);
        assert!(state.shutdown.load(Ordering::SeqCst));
        server.close();
    }
}
