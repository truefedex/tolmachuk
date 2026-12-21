//! Control protocol between the daemon (`tolmachukd`) and clients (settings GUI,
//! CLI). One JSON object per line over a local socket:
//!
//! * Linux/macOS: Unix domain socket, default `$XDG_RUNTIME_DIR/tolmachuk.sock`.
//! * Windows: a named pipe, default `\\.\pipe\tolmachuk-<user>`, same framing.
//!
//! The daemon owns audio and models; the GUI is a thin, restartable client.
//! That split keeps the GUI toolkit swappable and lets the daemon run headless
//! (autostart, tray app, or a systemd user service).

use crate::config::Direction;
use crate::event::{Event, Line};
use crate::lang::Lang;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Events with sequence number greater than `since`.
    Events { since: u64 },
    /// Conversation lines changed after `since` (`Response.lines`); 0 for
    /// the whole conversation.
    Transcript { since: u64 },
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<Line>,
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
    /// What the daemon is doing (older daemons answer only once running).
    #[serde(default)]
    pub phase: Phase,
    pub sessions: Vec<SessionStatus>,
    pub last_event_seq: u64,
    /// Of the conversation lines (`Request::Transcript`).
    #[serde(default)]
    pub last_line_seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resources: Option<Resources>,
}

/// The daemon's life: the control socket answers from the start, so a
/// client can show what is loading and why it failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Phase {
    /// `step` is for showing as it is, e.g. "Loading the translation model
    /// (Gemma 4 E2B)"; `stage` and `package` say the same for a client that
    /// words it itself.
    Starting {
        step: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage: Option<StartStage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        package: Option<String>,
    },
    #[default]
    Running,
    Stopping,
    /// Starting failed, or a session failed while running; the daemon
    /// answers this for a while, then exits.
    Failed {
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hint: Option<Hint>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StartStage {
    LoadingTranslator,
    LoadingVoice,
    LoadingEngine,
    OpeningDevices,
}

/// What the user can do about a failure: `kind` for a client that offers a
/// button ("Go to Models") or its own words, `text` to show as it is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hint {
    pub kind: HintKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HintKind {
    /// Model files are missing: download the packages.
    ModelsMissing,
    /// `espeak-ng` (needed by the Piper voices) is not installed.
    EspeakMissing,
    /// The system did not let Tolmachuk use the microphone (macOS privacy).
    MicPermission,
    /// Tolmachuk's own audio device (the macOS plug-in, the Windows driver)
    /// is not installed.
    AudioDriverMissing,
    /// A device in the settings is not there, or another program holds it.
    DeviceUnavailable,
    OutOfMemory,
}

/// The daemon process's use of the computer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Resources {
    /// Resident memory. GPU memory (Metal, Vulkan) may not be counted.
    pub rss_bytes: u64,
    /// Of one CPU thread: 400 = four threads busy.
    pub cpu_percent: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionStatus {
    pub name: String,
    pub running: bool,
    pub input: String,
    pub output: String,
    pub engines: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub direction: Option<Direction>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<Lang>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_lang: Option<Lang>,
    /// The input's level in dBFS (`tolmachuk_core::level`): the loudest of the
    /// last moments, held and falling 20 dB/s. `None` before the first audio,
    /// and from older daemons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_level_dbfs: Option<f32>,
}

/// One physical audio device, as `tolmachukd devices --json` lists it (the GUI's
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

/// Output of `tolmachukd devices --json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DeviceList {
    pub backends: Vec<String>,
    pub devices: Vec<DeviceInfo>,
    /// Set when devices could not be enumerated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether Tolmachuk's own devices are there. `None`: not known (a build
    /// without device support, an older daemon).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub virtual_devices: Option<VirtualDevices>,
}

/// Tolmachuk's virtual microphone (call apps hear the translation from it)
/// and speaker (call apps play the other side into it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDevices {
    pub mic: Presence,
    pub speaker: Presence,
}

/// Whether one of Tolmachuk's virtual devices is there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Presence {
    Ready,
    /// Not installed.
    Missing,
    /// Installed, but this `tolmachukd` cannot use it (another driver version).
    Broken { problem: String },
    /// `tolmachukd` makes it while it translates (PipeWire on Linux).
    WhileTranslating,
}

/// The name (part of it) both endpoints of the Windows driver carry
/// (`drivers/windows/tolmachuk-vad`): "Tolmachuk Virtual Microphone (Tolmachuk
/// Virtual Audio Device)". Windows may rename the first part.
pub const WINDOWS_DRIVER_DEVICE: &str = "Tolmachuk Virtual Audio Device";

impl VirtualDevices {
    /// From the device list alone: on Windows the driver's endpoints, on
    /// macOS the audio plug-in's devices (exact names; each is both an input
    /// and an output).
    pub fn by_name(devices: &[DeviceInfo], macos: bool) -> Self {
        let has = |found: bool| if found { Presence::Ready } else { Presence::Missing };
        if macos {
            let named = |n: &str| devices.iter().any(|d| d.name == n);
            VirtualDevices {
                mic: has(named(crate::config::MACOS_VIRTUAL_MIC_DEVICE)),
                speaker: has(named(crate::config::MACOS_VIRTUAL_SPEAKER_DEVICE)),
            }
        } else {
            let driver = |input: bool| {
                devices
                    .iter()
                    .any(|d| d.name.contains(WINDOWS_DRIVER_DEVICE) && if input { d.is_input } else { d.is_output })
            };
            VirtualDevices { mic: has(driver(true)), speaker: has(driver(false)) }
        }
    }
}

/// Platform default socket path (on Windows a named pipe path).
/// `TOLMACHUK_SOCKET` overrides it (development: a second app and daemon
/// beside the ones in use); a config's `control_socket` overrides both.
pub fn default_socket_path() -> PathBuf {
    if let Some(p) = std::env::var_os("TOLMACHUK_SOCKET").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    #[cfg(windows)]
    {
        // Pipe names are machine-wide: one per user, so two users' daemons
        // do not collide.
        let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".into());
        let user: String = user.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).collect();
        PathBuf::from(format!(r"\\.\pipe\tolmachuk-{user}"))
    }
    #[cfg(not(windows))]
    {
        if let Some(dir) = dirs::runtime_dir() {
            return dir.join("tolmachuk.sock");
        }
        let user = std::env::var("USER").unwrap_or_else(|_| "user".into());
        std::env::temp_dir().join(format!("tolmachuk-{user}.sock"))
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
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"transcript","since":0}"#).unwrap(),
            Request::Transcript { since: 0 }
        );
    }

    #[test]
    fn phases_on_the_wire() {
        let p = Phase::Failed {
            error: "no file".into(),
            hint: Some(Hint { kind: HintKind::ModelsMissing, text: "Download".into() }),
        };
        let j = serde_json::to_string(&p).unwrap();
        assert_eq!(j, r#"{"state":"failed","error":"no file","hint":{"kind":"models_missing","text":"Download"}}"#);
        assert_eq!(serde_json::from_str::<Phase>(&j).unwrap(), p);
        let j = serde_json::to_string(&Phase::Starting {
            step: "Loading".into(),
            stage: Some(StartStage::LoadingVoice),
            package: None,
        })
        .unwrap();
        assert_eq!(j, r#"{"state":"starting","step":"Loading","stage":"loading_voice"}"#);
    }

    #[test]
    fn status_of_an_older_daemon_parses() {
        let old = r#"{"ok":true,"status":{"version":"0.1.0","pid":4,"config_path":null,"sessions":[
            {"name":"a","running":true,"input":"mic","output":"vmic","engines":"x"}],"last_event_seq":9}}"#;
        let r: Response = serde_json::from_str(old).unwrap();
        let s = r.status.unwrap();
        assert_eq!((s.phase, s.last_line_seq, s.resources), (Phase::Running, 0, None));
        assert_eq!(s.sessions[0].direction, None);
        assert_eq!(s.sessions[0].input_level_dbfs, None);
        let list: DeviceList = serde_json::from_str(r#"{"backends":[],"devices":[]}"#).unwrap();
        assert_eq!(list.virtual_devices, None);
    }

    #[test]
    fn virtual_devices_by_name() {
        let dev = |name: &str, input: bool, output: bool| DeviceInfo {
            name: name.into(),
            is_input: input,
            is_output: output,
            default_input: false,
            default_output: false,
        };
        let windows = [
            dev("Speakers (Realtek)", false, true),
            dev("Tolmachuk Virtual Speaker (Tolmachuk Virtual Audio Device)", false, true),
        ];
        let v = VirtualDevices::by_name(&windows, false);
        assert_eq!((v.mic, v.speaker), (Presence::Missing, Presence::Ready));
        let mac = [dev("Tolmachuk Mic", true, true), dev("Tolmachuk Speaker", true, true), dev("MacBook Pro Microphone", true, false)];
        let v = VirtualDevices::by_name(&mac, true);
        assert_eq!((v.mic, v.speaker), (Presence::Ready, Presence::Ready));
        assert_eq!(VirtualDevices::by_name(&mac[2..], true).mic, Presence::Missing);
        let j = serde_json::to_string(&Presence::Broken { problem: "v2".into() }).unwrap();
        assert_eq!(j, r#"{"state":"broken","problem":"v2"}"#);
    }
}
