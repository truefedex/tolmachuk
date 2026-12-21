//! Start the app when the person signs in, hidden in the tray / menu bar.
//!
//! * Windows: a value `Tolmachuk` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
//! * macOS: a LaunchAgent, `~/Library/LaunchAgents/<LABEL>.plist`.
//! * Linux: `~/.config/autostart/tolmachuk.desktop` (XDG autostart).
//!
//! The entry runs the app's own executable with [`HIDDEN_ARG`]. What goes
//! where is plain functions ([`command_line`], [`launch_agent`],
//! [`desktop_entry`]), tested on every system; only [`set`] and
//! [`is_enabled`] touch the account.

use std::path::{Path, PathBuf};

/// The app's argument: start with the window hidden (tray / menu bar only).
pub const HIDDEN_ARG: &str = "--hidden";
/// The LaunchAgent's label (macOS) and the name of the entry elsewhere.
pub const LABEL: &str = "app.tolmachuk.Tolmachuk";
/// The value's name under the Run key (Windows).
pub const RUN_VALUE: &str = "Tolmachuk";
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// The Run value: the quoted executable and [`HIDDEN_ARG`].
pub fn command_line(exe: &Path) -> String {
    format!("\"{}\" {HIDDEN_ARG}", exe.display())
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The LaunchAgent plist (macOS).
pub fn launch_agent(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{LABEL}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>{HIDDEN_ARG}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        xml_escape(&exe.display().to_string())
    )
}

/// The XDG autostart entry (Linux).
pub fn desktop_entry(exe: &Path) -> String {
    // Exec quoting (Desktop Entry spec): the path in double quotes, with
    // `"`, `` ` ``, `$` and `\` escaped.
    let mut q = String::new();
    for c in exe.display().to_string().chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            q.push('\\');
        }
        q.push(c);
    }
    format!("[Desktop Entry]\nType=Application\nName=Tolmachuk\nExec=\"{q}\" {HIDDEN_ARG}\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n")
}

/// The file of the entry: the LaunchAgent (macOS) or the `.desktop` file
/// (Linux); `None` on Windows, where it is a registry value.
pub fn entry_file() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        dirs::home_dir().map(|h| h.join("Library/LaunchAgents").join(format!("{LABEL}.plist")))
    } else if cfg!(windows) {
        None
    } else {
        dirs::config_dir().map(|c| c.join("autostart/tolmachuk.desktop"))
    }
}

/// Whether the app starts at sign-in (an entry exists, for any executable).
pub fn is_enabled() -> bool {
    #[cfg(windows)]
    {
        registry::get().is_some()
    }
    #[cfg(not(windows))]
    {
        entry_file().is_some_and(|f| f.exists())
    }
}

/// Whether the entry runs `exe` (an older copy elsewhere is not this app).
pub fn runs(exe: &Path) -> bool {
    #[cfg(windows)]
    {
        registry::get().is_some_and(|v| v == command_line(exe))
    }
    #[cfg(not(windows))]
    {
        let Some(f) = entry_file() else { return false };
        let want = if cfg!(target_os = "macos") { launch_agent(exe) } else { desktop_entry(exe) };
        std::fs::read_to_string(f).is_ok_and(|s| s == want)
    }
}

/// Turns starting at sign-in on (for `exe`) or off.
pub fn set(on: bool, exe: &Path) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        if on {
            registry::set(&command_line(exe))
        } else {
            registry::delete()
        }
    }
    #[cfg(not(windows))]
    {
        let Some(f) = entry_file() else { anyhow::bail!("no home folder") };
        if on {
            if let Some(d) = f.parent() {
                std::fs::create_dir_all(d)?;
            }
            let text = if cfg!(target_os = "macos") { launch_agent(exe) } else { desktop_entry(exe) };
            std::fs::write(&f, text)?;
        } else if f.exists() {
            std::fs::remove_file(&f)?;
        }
        Ok(())
    }
}

#[cfg(windows)]
mod registry {
    use super::{RUN_KEY, RUN_VALUE};
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn get() -> Option<String> {
        let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
        let mut buf = vec![0u16; 2048];
        let mut bytes = (buf.len() * 2) as u32;
        // SAFETY: the strings are NUL-terminated; `bytes` is the buffer's size.
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let n = (bytes as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
    }

    pub fn set(value: &str) -> anyhow::Result<()> {
        let (key, name, v) = (wide(RUN_KEY), wide(RUN_VALUE), wide(value));
        // SAFETY: as above; the data is `v` with its NUL.
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                name.as_ptr(),
                REG_SZ,
                v.as_ptr().cast(),
                (v.len() * 2) as u32,
            )
        };
        anyhow::ensure!(r == ERROR_SUCCESS, "could not write the Run value (error {r})");
        Ok(())
    }

    pub fn delete() -> anyhow::Result<()> {
        let (key, name) = (wide(RUN_KEY), wide(RUN_VALUE));
        // SAFETY: as above.
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) };
        anyhow::ensure!(r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND, "could not remove the Run value (error {r})");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_entries_run_the_app_hidden() {
        let exe = Path::new(r"C:\Program Files\Tolmachuk\tolmachuk.exe");
        assert_eq!(command_line(exe), r#""C:\Program Files\Tolmachuk\tolmachuk.exe" --hidden"#);

        let mac = Path::new("/Applications/Tolmachuk & Co.app/Contents/MacOS/tolmachuk");
        let plist = launch_agent(mac);
        assert!(plist.contains("<string>/Applications/Tolmachuk &amp; Co.app/Contents/MacOS/tolmachuk</string>"), "{plist}");
        assert!(plist.contains("<string>--hidden</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(plist.contains(&format!("<string>{LABEL}</string>")));

        let linux = Path::new("/opt/tol$mach/tolmachuk");
        assert!(desktop_entry(linux).contains("Exec=\"/opt/tol\\$mach/tolmachuk\" --hidden\n"), "{}", desktop_entry(linux));
    }

    #[test]
    fn the_entry_file_is_per_system() {
        let f = entry_file();
        if cfg!(windows) {
            assert!(f.is_none());
        } else if cfg!(target_os = "macos") {
            assert!(f.unwrap().ends_with("Library/LaunchAgents/app.tolmachuk.Tolmachuk.plist"));
        } else {
            assert!(f.unwrap().ends_with("autostart/tolmachuk.desktop"));
        }
    }
}
