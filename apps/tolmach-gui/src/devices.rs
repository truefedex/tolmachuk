//! Audio device list for the "Device" endpoint picker. The GUI has no audio
//! backend of its own: it runs `tolmachd devices --json` in the background,
//! which works whether or not the daemon is running.

use eframe::egui;
use parking_lot::Mutex;
use std::sync::Arc;
use tolmach_core::control::DeviceList;

#[derive(Default)]
struct State {
    loading: bool,
    list: Option<Result<DeviceList, String>>,
}

#[derive(Clone, Default)]
pub struct DeviceCatalog {
    state: Arc<Mutex<State>>,
}

pub enum View {
    Loading,
    Failed(String),
    Ready(DeviceList),
}

impl DeviceCatalog {
    /// Current list; the first call starts loading it.
    pub fn view(&self, ctx: &egui::Context) -> View {
        let start = {
            let st = self.state.lock();
            match &st.list {
                Some(Ok(l)) if !st.loading => return View::Ready(l.clone()),
                Some(Err(e)) if !st.loading => return View::Failed(e.clone()),
                _ => !st.loading,
            }
        };
        if start {
            self.refresh(ctx);
        }
        View::Loading
    }

    pub fn refresh(&self, ctx: &egui::Context) {
        {
            let mut st = self.state.lock();
            if st.loading {
                return;
            }
            st.loading = true;
        }
        let state = self.state.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let list = load();
            let mut st = state.lock();
            st.list = Some(list);
            st.loading = false;
            drop(st);
            ctx.request_repaint();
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
        serde_json::from_slice(&out.stdout).map_err(|e| format!("unexpected output of tolmachd devices: {e}"))?;
    match &list.error {
        Some(e) if list.devices.is_empty() => Err(e.clone()),
        _ => Ok(list),
    }
}
