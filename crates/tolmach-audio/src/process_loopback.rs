//! Capture one application's audio on Windows (e.g. the other side of a
//! Google Meet call in Chrome) through WASAPI *process loopback*
//! (`AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK`, Windows 10 2004+).
//!
//! No driver is involved: the audio engine hands us a copy of what the target
//! process tree renders, whatever device it plays to. The Tolmach virtual
//! audio driver (`drivers/windows/tolmach-vad`) is only needed for the other
//! direction, the virtual microphone.
//!
//! The audio engine converts to the format we ask for (mono f32 at `rate`),
//! so no downmix/resample happens here.

use crate::ring::{ring, DeviceGuard, RingInput};
use anyhow::{anyhow, bail, Context};
use ringbuf::traits::Producer;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tolmach_core::audio::AudioInput;
use wasapi::{AudioClient, Direction, SampleType, StreamMode, WaveFormat};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};

#[derive(Debug, Clone)]
struct ProcInfo {
    pid: u32,
    parent: u32,
    exe: String,
}

fn processes() -> tolmach_core::Result<Vec<ProcInfo>> {
    let mut out = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).context("CreateToolhelp32Snapshot")?;
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            out.push(ProcInfo {
                pid: e.th32ProcessID,
                parent: e.th32ParentProcessID,
                exe: String::from_utf16_lossy(&e.szExeFile[..len]),
            });
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    Ok(out)
}

/// Resolves `process` (a PID, or an exe name such as `chrome.exe`, case
/// insensitive, `.exe` optional) to the PID whose process tree to capture.
///
/// Browsers play audio from a child process (Chrome's audio service), so for a
/// name we pick the *root* of the tree: a matching process whose parent is not
/// itself a match. Capturing that root with `include_tree` covers the child.
pub fn resolve_target(process: &str) -> tolmach_core::Result<(u32, String)> {
    let procs = processes()?;
    if let Ok(pid) = process.trim().parse::<u32>() {
        let p = procs.iter().find(|p| p.pid == pid).ok_or_else(|| anyhow!("no process with PID {pid}"))?;
        return Ok((pid, p.exe.clone()));
    }
    let mut want = process.trim().to_lowercase();
    if !want.ends_with(".exe") {
        want.push_str(".exe");
    }
    let matches = |p: &ProcInfo| p.exe.to_lowercase() == want;
    let candidates: Vec<&ProcInfo> = procs.iter().filter(|p| matches(p)).collect();
    if candidates.is_empty() {
        bail!("no running process named {want:?} (start the app first, or give a PID)");
    }
    let roots: Vec<&&ProcInfo> = candidates
        .iter()
        .filter(|p| !procs.iter().any(|q| q.pid == p.parent && matches(q)))
        .collect();
    let root = roots.first().copied().copied().unwrap_or(candidates[0]);
    if roots.len() > 1 {
        tracing::warn!(
            "{} separate {want} process trees; capturing PID {} (pass `process = \"<pid>\"` to pick another)",
            roots.len(),
            root.pid
        );
    }
    Ok((root.pid, root.exe.clone()))
}

pub fn open_input(process: &str, include_tree: bool, rate: u32) -> tolmach_core::Result<Box<dyn AudioInput>> {
    let (pid, exe) = resolve_target(process)?;
    let label = format!("process loopback '{exe}' (PID {pid}) @{rate} Hz");
    let alive = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let (mut prod, cons) = ring(rate as usize * 10);
    let (init_tx, init_rx) = std::sync::mpsc::channel::<tolmach_core::Result<()>>();
    let (alive_t, stop_t) = (alive.clone(), stop.clone());

    let thread = std::thread::Builder::new().name(format!("loopback:{pid}")).spawn(move || {
        let mut run = || -> tolmach_core::Result<()> {
            // COM must be initialised on the thread that owns the client.
            wasapi::initialize_mta().ok().context("CoInitializeEx")?;
            let format = WaveFormat::new(32, 32, SampleType::Float, rate as usize, 1, None);
            let mut client = AudioClient::new_application_loopback_client(pid, include_tree)
                .map_err(|e| anyhow!("activating process loopback for PID {pid}: {e} (needs Windows 10 2004 or newer)"))?;
            let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 0 };
            client.initialize_client(&format, Direction::Capture, mode, None)?;
            let event = client.set_get_eventhandle()?;
            let capture = client.get_audiocaptureclient()?;
            client.start_stream()?;
            let _ = init_tx.send(Ok(()));

            let mut bytes: VecDeque<u8> = VecDeque::new();
            while !stop_t.load(Ordering::SeqCst) {
                // The loopback stream only signals while the target renders; a
                // silent app is normal, so a timeout just means "nothing yet".
                if event.wait_for_event(200).is_err() {
                    continue;
                }
                while capture.get_next_packet_size()?.unwrap_or(0) > 0 {
                    capture.read_from_device_to_deque(&mut bytes)?;
                }
                let whole = bytes.len() / 4 * 4;
                for s in bytes.drain(..whole).collect::<Vec<u8>>().chunks_exact(4) {
                    // Pipeline stalled: drop samples rather than block.
                    let _ = prod.try_push(f32::from_le_bytes([s[0], s[1], s[2], s[3]]));
                }
            }
            client.stop_stream()?;
            Ok(())
        };
        if let Err(e) = run() {
            tracing::warn!("process loopback for PID {pid} stopped: {e:#}");
            let _ = init_tx.send(Err(e));
        }
        alive_t.store(false, Ordering::SeqCst);
    })?;

    init_rx.recv().map_err(|_| anyhow!("loopback thread exited"))??;
    let guard = DeviceGuard {
        alive,
        stop: Box::new(move || stop.store(true, Ordering::SeqCst)),
        thread: Some(thread),
    };
    Ok(Box::new(RingInput { cons, rate, label, guard }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use tolmach_core::audio::ReadResult;

    #[test]
    fn resolves_own_process_by_pid() {
        let me = std::process::id();
        let (pid, exe) = resolve_target(&me.to_string()).unwrap();
        assert_eq!(pid, me);
        assert!(!exe.is_empty());
    }

    /// Play something in the target app, then:
    /// `TOLMACH_TEST_LOOPBACK=chrome.exe cargo test -p tolmach-audio --features process-loopback loopback -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_process_loopback() {
        let process = std::env::var("TOLMACH_TEST_LOOPBACK").expect("set TOLMACH_TEST_LOOPBACK to an exe name or PID");
        let mut input = open_input(&process, true, 16_000).unwrap();
        println!("{}", input.describe());
        let (mut n, mut peak) = (0usize, 0f32);
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let ReadResult::Audio(chunk) = input.read(Duration::from_millis(100)).unwrap() {
                n += chunk.samples.len();
                peak = chunk.samples.iter().fold(peak, |p, s| p.max(s.abs()));
            }
        }
        println!("{n} samples in 3 s, peak {peak:.3}");
        assert!(n > 0, "no audio from {process} (is it playing something?)");
    }
}
