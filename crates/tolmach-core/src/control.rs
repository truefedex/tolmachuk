//! Control protocol between the daemon (`tolmachd`) and clients (settings GUI,
//! CLI). One JSON object per line over a local socket:
//!
//! * Linux/macOS: Unix domain socket, default `$XDG_RUNTIME_DIR/tolmach.sock`.
//! * Windows (later): a named pipe `\\.\pipe\tolmach` with the same framing.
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

/// Platform default socket path.
pub fn default_socket_path() -> PathBuf {
    if let Some(dir) = dirs::runtime_dir() {
        return dir.join("tolmach.sock");
    }
    let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
    std::env::temp_dir().join(format!("tolmach-{user}.sock"))
}

/// Send one request and read one response (blocking, with a short timeout).
#[cfg(unix)]
pub fn request(path: &std::path::Path, req: &Request) -> crate::Result<Response> {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let mut stream = UnixStream::connect(path)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    let mut line = serde_json::to_string(req)?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp)?;
    Ok(serde_json::from_str(&resp)?)
}

#[cfg(not(unix))]
pub fn request(_path: &std::path::Path, _req: &Request) -> crate::Result<Response> {
    anyhow::bail!("control socket is not implemented on this platform yet (planned: named pipe)")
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
