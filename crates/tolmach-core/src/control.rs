//! Control protocol between the daemon (`tolmachd`) and clients (settings GUI,
//! CLI). One JSON object per line over a local socket:
//!
//! * Linux/macOS: Unix domain socket, default `$XDG_RUNTIME_DIR/tolmach.sock`.
//! * Windows: a named pipe, default `\\.\pipe\tolmach-<user>`, same framing.
//!
//! The daemon owns audio and models; the GUI is a thin, restartable client.
//! That split keeps the GUI toolkit swappable and lets the daemon run headless
//! (autostart, tray app, or a systemd user service).

use crate::event::Event;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Events with sequence number greater than `since`.
    Events { since: u64 },
    /// Stop all sessions and exit.
    Shutdown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Response {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
}

impl Response {
    pub fn ok() -> Self {
        Self { ok: true, ..Default::default() }
    }
    pub fn err(msg: impl Into<String>) -> Self {
        Self { ok: false, error: Some(msg.into()), ..Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Status {
    pub version: String,
    pub pid: u32,
    pub config_path: Option<PathBuf>,
    pub sessions: Vec<SessionStatus>,
    pub last_event_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStatus {
    pub name: String,
    pub running: bool,
    pub input: String,
    pub output: String,
    pub engines: String,
}

/// One physical audio device, as `tolmachd devices --json` lists it (the GUI's
/// device picker reads that, so the GUI itself needs no audio backend).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub name: String,
    pub is_input: bool,
    pub is_output: bool,
    #[serde(default)]
    pub default_input: bool,
    #[serde(default)]
    pub default_output: bool,
}

/// Output of `tolmachd devices --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DeviceList {
    pub backends: Vec<String>,
    pub devices: Vec<DeviceInfo>,
    /// Set when devices could not be enumerated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Platform default socket path (on Windows a named pipe path).
pub fn default_socket_path() -> PathBuf {
    #[cfg(windows)]
    {
        // Pipe names are machine-wide: one per user, so two users' daemons
        // do not collide.
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let user: String = user.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        PathBuf::from(format!(r"\\.\pipe\tolmach-{user}"))
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = dirs::runtime_dir() {
            return dir.join("tolmach.sock");
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
        std::env::temp_dir().join(format!("tolmach-{user}.sock"))
    }
}

/// Send one request and read one response (blocking, with a short timeout).
pub fn request(path: &std::path::Path, req: &Request) -> crate::Result<Response> {
    use std::io::{BufRead, BufReader, Write};

    let mut stream = connect(path)?;
    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp)?;
    if resp.is_empty() {
        anyhow::bail!("daemon closed the connection without answering");
    }
    Ok(serde_json::from_str(&resp)?)
}

#[cfg(unix)]
fn connect(path: &std::path::Path) -> crate::Result<std::os::unix::net::UnixStream> {
    use std::time::Duration;
    let stream = std::os::unix::net::UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    Ok(stream)
}

/// Opens the daemon's named pipe. The daemon answers at once, so there is no
/// read timeout; while all pipe instances are busy (ERROR_PIPE_BUSY) retry
/// for up to 3 s.
#[cfg(windows)]
fn connect(path: &std::path::Path) -> crate::Result<std::fs::File> {
    use std::time::{Duration, Instant};
    const ERROR_PIPE_BUSY: i32 = 231;
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(path) {
            Ok(f) => return Ok(f),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn connect(_path: &std::path::Path) -> crate::Result<std::fs::File> {
    anyhow::bail!("control socket is not implemented on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_format() {
        assert_eq!(serde_json::to_string(&Request::Status).unwrap(), r#"{"cmd":"status"}"#);
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"events","since":5}"#).unwrap(),
            Request::Events { since: 5 }
        );
        let r: Response = serde_json::from_str(r#"{"ok":false,"error":"x"}"#).unwrap();
        assert_eq!(r, Response::err("x"));
    }
}
