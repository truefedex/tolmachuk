//! One app per user: a second start asks the running app to show its window
//! and quits.
//!
//! The running app listens on a pipe (Windows) or a socket (elsewhere) named
//! after the daemon's (`control::default_socket_path`, so `TOLMACHUK_SOCKET`
//! keeps a test app apart from the one in use), with `-app` added. A second
//! start connects, sends `show` (or `hello` when started hidden, which shows
//! nothing), waits for `ok` and quits.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// What [`claim`] found.
pub enum Instance {
    /// This is the only one: keep the listener while the app runs.
    First(Listener),
    /// Another one runs and has been told; quit.
    Running,
}

/// Listens for later starts. `take_show` says whether one asked for the
/// window since the last call.
pub struct Listener {
    show: Arc<AtomicBool>,
    #[allow(dead_code)]
    path: PathBuf,
}

impl Listener {
    pub fn take_show(&self) -> bool {
        self.show.swap(false, Ordering::SeqCst)
    }
}

#[cfg(unix)]
impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The app's pipe or socket, beside the daemon's `daemon`:
/// `\\.\pipe\tolmachuk-me` → `\\.\pipe\tolmachuk-me-app`,
/// `/run/user/1000/tolmachuk.sock` → `/run/user/1000/tolmachuk-app.sock`.
pub fn path_beside(daemon: &Path) -> PathBuf {
    let s = daemon.to_string_lossy();
    PathBuf::from(match s.strip_suffix(".sock") {
        Some(stem) => format!("{stem}-app.sock"),
        None => format!("{s}-app"),
    })
}

/// Become the one app at `path`, or tell the running one (`show`: to show
/// its window). An error means neither worked: start anyway.
pub fn claim(path: &Path, show: bool) -> anyhow::Result<Instance> {
    if let Some(l) = listen(path)? {
        return Ok(Instance::First(l));
    }
    tell(path, if show { "show" } else { "hello" })?;
    Ok(Instance::Running)
}

/// Tells the running app; its `ok` is the proof it is alive.
fn tell(path: &Path, what: &str) -> anyhow::Result<()> {
    let stream = connect(path)?;
    #[cfg(windows)]
    allow_foreground();
    let mut w = stream.try_clone()?;
    w.write_all(format!("{what}\n").as_bytes())?;
    w.flush()?;
    let mut answer = String::new();
    BufReader::new(stream).read_line(&mut answer)?;
    anyhow::ensure!(answer.trim() == "ok", "the running app did not answer");
    Ok(())
}

/// One connection: read a line, flag `show`, answer `ok`.
fn serve(stream: impl std::io::Read, mut writer: impl Write, flag: &AtomicBool) {
    let mut line = String::new();
    if BufReader::new(std::io::Read::take(stream, 64)).read_line(&mut line).is_err() {
        return;
    }
    if line.trim() == "show" {
        flag.store(true, Ordering::SeqCst);
    }
    let _ = writer.write_all(b"ok\n");
    let _ = writer.flush();
}

/// The running app may come to the front: Windows lets only the process the
/// user just started do that, so this one hands its right on.
#[cfg(windows)]
fn allow_foreground() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, ASFW_ANY};
    // SAFETY: plain Win32 call without pointers.
    unsafe { AllowSetForegroundWindow(ASFW_ANY) };
}

/// Starts listening; `None` when another app has the name.
#[cfg(windows)]
fn listen(path: &Path) -> anyhow::Result<Option<Listener>> {
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE,
        PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    let name: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let create = move |first: bool| -> std::io::Result<OwnedHandle> {
        let mode = PIPE_ACCESS_DUPLEX | if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { 0 };
        // SAFETY: a NUL-terminated name and no security attributes.
        let h = unsafe {
            CreateNamedPipeW(
                name.as_ptr(),
                mode,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                PIPE_UNLIMITED_INSTANCES,
                256,
                256,
                0,
                std::ptr::null(),
            )
        };
        if h == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: a fresh handle owned from here on.
        Ok(unsafe { OwnedHandle::from_raw_handle(h) })
    };
    let mut next = match create(true) {
        Ok(h) => h,
        Err(e) => {
            // the first instance exists: another app has it
            let taken = [ERROR_ACCESS_DENIED, ERROR_PIPE_BUSY].map(|c| c as i32);
            if e.raw_os_error().is_some_and(|c| taken.contains(&c)) {
                return Ok(None);
            }
            return Err(e.into());
        }
    };
    let show = Arc::new(AtomicBool::new(false));
    let flag = show.clone();
    std::thread::Builder::new().name("single-instance".into()).spawn(move || loop {
        let pipe = next;
        // SAFETY: a valid pipe handle; a blocking connect.
        let ok = unsafe { ConnectNamedPipe(pipe.as_raw_handle(), std::ptr::null_mut()) } != 0
            || std::io::Error::last_os_error().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32);
        next = match create(false) {
            Ok(h) => h,
            Err(_) => return,
        };
        if ok {
            let file = std::fs::File::from(pipe);
            let flag = flag.clone();
            // its own thread: a client that says nothing holds up no one
            std::thread::spawn(move || {
                if let Ok(w) = file.try_clone() {
                    serve(file, w, &flag);
                }
            });
        }
    })?;
    Ok(Some(Listener { show, path: path.to_owned() }))
}

#[cfg(windows)]
fn connect(path: &Path) -> anyhow::Result<std::fs::File> {
    use std::time::Instant;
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

/// Starts listening; `None` when another app answers there. A socket file
/// nobody answers on is left from a crash: it is replaced.
#[cfg(unix)]
fn listen(path: &Path) -> anyhow::Result<Option<Listener>> {
    use std::os::unix::net::{UnixListener, UnixStream};
    let listener = match UnixListener::bind(path) {
        Ok(l) => l,
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            if UnixStream::connect(path).is_ok() {
                return Ok(None);
            }
            std::fs::remove_file(path)?;
            UnixListener::bind(path)?
        }
        Err(e) => return Err(e.into()),
    };
    let show = Arc::new(AtomicBool::new(false));
    let flag = show.clone();
    std::thread::Builder::new().name("single-instance".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            if let Ok(w) = stream.try_clone() {
                serve(stream, w, &flag);
            }
        }
    })?;
    Ok(Some(Listener { show, path: path.to_owned() }))
}

#[cfg(unix)]
fn connect(path: &Path) -> anyhow::Result<std::os::unix::net::UnixStream> {
    let s = std::os::unix::net::UnixStream::connect(path)?;
    s.set_read_timeout(Some(Duration::from_secs(3)))?;
    Ok(s)
}

#[cfg(not(any(unix, windows)))]
fn listen(_path: &Path) -> anyhow::Result<Option<Listener>> {
    anyhow::bail!("not implemented on this platform")
}

#[cfg(not(any(unix, windows)))]
fn connect(_path: &Path) -> anyhow::Result<std::fs::File> {
    anyhow::bail!("not implemented on this platform")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_name_is_beside_the_daemons() {
        assert_eq!(path_beside(Path::new(r"\\.\pipe\tolmachuk-me")), PathBuf::from(r"\\.\pipe\tolmachuk-me-app"));
        assert_eq!(
            path_beside(Path::new("/run/user/1000/tolmachuk.sock")),
            PathBuf::from("/run/user/1000/tolmachuk-app.sock")
        );
    }

    #[test]
    fn a_second_start_shows_the_first() {
        let path = if cfg!(windows) {
            PathBuf::from(format!(r"\\.\pipe\tolmachuk-single-test-{}", std::process::id()))
        } else {
            std::env::temp_dir().join(format!("tolmachuk-single-test-{}.sock", std::process::id()))
        };
        let Instance::First(first) = claim(&path, true).unwrap() else { panic!("nobody else has it") };
        assert!(!first.take_show());
        // started hidden: told, but nothing to show
        assert!(matches!(claim(&path, false).unwrap(), Instance::Running));
        assert!(!first.take_show());
        assert!(matches!(claim(&path, true).unwrap(), Instance::Running));
        assert!(first.take_show());
        assert!(!first.take_show());
    }
}
