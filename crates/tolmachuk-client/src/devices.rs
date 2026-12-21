//! Audio device list for device pickers. The apps have no audio backend of
//! their own: this runs `tolmachukd devices --json` in the background, which
//! works whether or not the daemon is running.

use parking_lot::Mutex;
use std::sync::Arc;
use tolmachuk_core::control::DeviceList;

#[derive(Default)]
struct State {
    loading: bool,
    list: Option<Result<DeviceList, String>>,
}

#[derive(Clone)]
pub struct DeviceCatalog {
    state: Arc<Mutex<State>>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

pub enum DevicesView {
    Loading,
    Failed(String),
    Ready(DeviceList),
}

impl DeviceCatalog {
    /// `repaint` is called (on another thread) when the list has loaded.
    pub fn new(repaint: impl Fn() + Send + Sync + 'static) -> Self {
        Self { state: Arc::default(), repaint: Arc::new(repaint) }
    }

    /// Current list; the first call starts loading it.
    pub fn view(&self) -> DevicesView {
        let start = {
            let st = self.state.lock();
            match &st.list {
                Some(Ok(l)) if !st.loading => return DevicesView::Ready(l.clone()),
                Some(Err(e)) if !st.loading => return DevicesView::Failed(e.clone()),
                _ => !st.loading,
            }
        };
        if start {
            self.refresh();
        }
        DevicesView::Loading
    }

    pub fn refresh(&self) {
        {
            let mut st = self.state.lock();
            if st.loading {
                return;
            }
            st.loading = true;
        }
        let state = self.state.clone();
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let list = load();
            let mut st = state.lock();
            st.list = Some(list);
            st.loading = false;
            drop(st);
            repaint();
        });
    }
}

fn load() -> Result<DeviceList, String> {
    let exe = crate::daemon::daemon_executable();
    let out = crate::daemon::background_command(&exe)
        .args(["devices", "--json"])
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} devices failed: {}",
            exe.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let list: DeviceList =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("unexpected output of tolmachukd devices: {e}"))?;
    match &list.error {
        Some(e) if list.devices.is_empty() => Err(e.clone()),
        _ => Ok(list),
    }
}
