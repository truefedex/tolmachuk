//! `tolmachuk-client` starting, watching and restarting a real `tolmachukd`
//! (stub engines, null endpoints, a control socket of its own).

use std::path::PathBuf;
use std::time::{Duration, Instant};
use tolmachuk_client::daemon::{DaemonLink, LaunchOptions};
use tolmachuk_core::control::{self, Phase, Request};

fn socket(tag: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!(r"\\.\pipe\tolmachuk-test-{tag}-{}", std::process::id()))
    } else {
        std::env::temp_dir().join(format!("tolmachuk-test-{tag}-{}.sock", std::process::id()))
    }
}

fn wait_for(link: &DaemonLink, what: &str, timeout: Duration, ok: impl Fn(&DaemonLink) -> bool) {
    let t0 = Instant::now();
    loop {
        link.poll_once();
        if ok(link) {
            return;
        }
        let v = link.view();
        assert!(
            t0.elapsed() < timeout,
            "{what}: status {:?}, error {:?}, exited {:?}",
            v.status.as_ref().map(|s| &s.phase),
            v.last_error,
            v.exited
        );
        drop(v);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn running_pid(link: &DaemonLink) -> Option<u32> {
    let v = link.view();
    v.status.as_ref().filter(|s| s.phase == Phase::Running).map(|s| s.pid)
}

#[test]
fn launch_restart_and_stop() {
    let dir = std::env::temp_dir().join(format!("tolmachuk-restart-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sock = socket("restart");
    let config = dir.join("config.toml");
    std::fs::write(
        &config,
        format!(
            r#"
[general]
control_socket = {sock:?}

[engines.asr]
role = "asr"
kind = "stub"
[engines.mt]
role = "mt"
kind = "stub"
[engines.tts]
role = "tts"
kind = "stub"

[[sessions]]
name = "me-to-them"
source_lang = "uk"
target_lang = "en"
direction = "outgoing"
input = {{ kind = "null" }}
output = {{ kind = "null" }}
asr = "asr"
mt = "mt"
tts = "tts"
"#,
            sock = sock.display().to_string()
        ),
    )
    .unwrap();
    let log = dir.join("tolmachukd.log");
    let opts = LaunchOptions {
        exe: PathBuf::from(env!("CARGO_BIN_EXE_tolmachukd")),
        config: config.clone(),
        log_file: Some(log.clone()),
        capture_output: None,
    };
    let link = DaemonLink::new(sock.clone());
    // stops a daemon a failed assertion leaves behind
    struct StopOnDrop(PathBuf);
    impl Drop for StopOnDrop {
        fn drop(&mut self) {
            let _ = control::request(&self.0, &Request::Shutdown);
        }
    }
    let _guard = StopOnDrop(sock.clone());
    let first = link.launch(&opts).unwrap();
    wait_for(&link, "first start", Duration::from_secs(20), |l| running_pid(l) == Some(first));
    {
        let v = link.view();
        let s = &v.status.as_ref().unwrap().sessions[0];
        assert_eq!(s.source_lang.as_ref().map(|l| l.as_str()), Some("uk"));
    }

    // a second daemon on the same socket gives up at once
    let second = link.launch(&opts).unwrap();
    wait_for(&link, "second refused", Duration::from_secs(10), |l| l.view().exited.is_some());
    assert_ne!(second, first);
    assert!(link.view().exited.as_deref().unwrap().contains("code 1"), "{:?}", link.view().exited);
    assert_eq!(running_pid(&link), Some(first), "the first keeps running");

    // restart: the old one is gone before the new one starts
    let third = link.restart_blocking(&opts, Duration::from_secs(30)).unwrap();
    assert_ne!(third, first);
    wait_for(&link, "restart", Duration::from_secs(20), |l| running_pid(l) == Some(third));

    // stop
    control::request(&sock, &Request::Shutdown).unwrap();
    wait_for(&link, "stop", Duration::from_secs(10), |l| !l.child_running() && l.view().status.is_none());
    assert_eq!(link.view().exited.as_deref(), Some("tolmachukd exited"), "a stop exits with 0");
    let text = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(text.contains("control"), "the log file is written: {text}");
    let _ = std::fs::remove_dir_all(&dir);
}
