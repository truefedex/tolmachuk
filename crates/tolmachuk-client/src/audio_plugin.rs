//! Tolmachuk's audio plug-in on macOS ("Tolmachuk Mic", "Tolmachuk Speaker"):
//! is it installed, and installing, updating or removing it from the app.
//!
//! The plug-in (`drivers/macos/tolmachuk-audio`) ships inside the app,
//! `Tolmachuk.app/Contents/Resources/TolmachukAudio.driver`, and is installed
//! into [`INSTALLED`], which needs an administrator: macOS asks for the
//! password (`osascript … with administrator privileges`). Core Audio is then
//! restarted to load it, which stops all sound for a moment.
//!
//! What to run is plain functions ([`install_script`], [`remove_script`],
//! [`applescript`], [`state_of`], [`bundle_version`]), tested on every
//! system; only [`install`] and [`remove`] touch the computer, and only on
//! macOS.

use std::path::{Path, PathBuf};

/// The bundle's name, in the app and installed.
pub const BUNDLE: &str = "TolmachukAudio.driver";
/// Where Core Audio loads it from.
pub const INSTALLED: &str = "/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver";
/// A plug-in bundle to install instead of the app's own (development:
/// `drivers/macos/tolmachuk-audio/build/TolmachukAudio.driver`).
pub const PLUGIN_ENV: &str = "TOLMACHUK_AUDIO_PLUGIN";

/// The plug-in that comes with the app and the one installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    /// This app has no plug-in to install (not macOS, or not an app bundle):
    /// it can only be installed by hand.
    NotBundled,
    /// Not installed.
    Missing,
    /// Installed, older than the app's.
    Outdated { installed: u64, bundled: u64 },
    /// Installed, the app's version or newer.
    Current,
}

impl PluginState {
    /// Whether the app can install or update it.
    pub fn installable(&self) -> bool {
        !matches!(self, PluginState::NotBundled)
    }
}

/// Why installing or removing did not happen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginError {
    /// The person closed the password dialog.
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for PluginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PluginError::Cancelled => f.write_str("cancelled"),
            PluginError::Failed(e) => f.write_str(e),
        }
    }
}

/// The state from the two bundles' versions (`CFBundleVersion`); `None` for
/// a bundle that is not there. An installed bundle without a readable
/// version counts as the oldest.
pub fn state_of(bundled: Option<Option<u64>>, installed: Option<Option<u64>>) -> PluginState {
    let Some(bundled) = bundled else { return PluginState::NotBundled };
    match installed {
        None => PluginState::Missing,
        Some(i) => {
            let (i, b) = (i.unwrap_or(0), bundled.unwrap_or(0));
            if i < b {
                PluginState::Outdated { installed: i, bundled: b }
            } else {
                PluginState::Current
            }
        }
    }
}

/// `CFBundleVersion` of an `Info.plist` (XML), as a number.
pub fn bundle_version(info_plist: &str) -> Option<u64> {
    let after = &info_plist[info_plist.find("<key>CFBundleVersion</key>")? + "<key>CFBundleVersion</key>".len()..];
    let start = after.find("<string>")? + "<string>".len();
    let end = start + after[start..].find("</string>")?;
    after[start..end].trim().parse().ok()
}

fn version_of(bundle: &Path) -> Option<Option<u64>> {
    if !bundle.is_dir() {
        return None;
    }
    Some(std::fs::read_to_string(bundle.join("Contents/Info.plist")).ok().and_then(|t| bundle_version(&t)))
}

/// The plug-in this app installs: [`PLUGIN_ENV`], else the app bundle's
/// `Contents/Resources`. Only on macOS.
pub fn bundled() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    if let Some(p) = std::env::var_os(PLUGIN_ENV).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    let p = resources_of(&exe)?.join(BUNDLE);
    p.is_dir().then_some(p)
}

/// `Contents/Resources` of the app bundle an executable in
/// `Contents/MacOS` belongs to.
pub fn resources_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents").then(|| contents.join("Resources"))
}

/// The plug-in's state on this computer.
pub fn state() -> PluginState {
    let bundled = bundled();
    state_of(bundled.as_deref().and_then(version_of), version_of(Path::new(INSTALLED)))
}

/// A word for `sh`, in single quotes.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Copies `source` into [`INSTALLED`] (without the quarantine and other
/// extended attributes of a downloaded app), owned by root, and restarts
/// Core Audio. Run as root.
pub fn install_script(source: &Path) -> String {
    let dest = shell_quote(INSTALLED);
    format!(
        "set -e; rm -rf {dest}; mkdir -p {dir}; ditto --norsrc --noextattr --noqtn {src} {dest}; chown -R root:wheel {dest}; {restart}",
        dir = shell_quote(Path::new(INSTALLED).parent().unwrap().to_str().unwrap()),
        src = shell_quote(&source.display().to_string()),
        restart = RESTART,
    )
}

/// Removes [`INSTALLED`] and restarts Core Audio. Run as root.
pub fn remove_script() -> String {
    format!("set -e; rm -rf {}; {RESTART}", shell_quote(INSTALLED))
}

/// launchd starts coreaudiod again at once (`launchctl kickstart` is refused
/// while System Integrity Protection is on).
const RESTART: &str = "killall coreaudiod || true";

fn applescript_string(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The AppleScript that runs `script` as root after macOS asks for an
/// administrator's password with `prompt`.
pub fn applescript(script: &str, prompt: &str) -> String {
    format!(
        "do shell script {} with prompt {} with administrator privileges",
        applescript_string(script),
        applescript_string(prompt)
    )
}

/// Runs `script` as root; blocks until the person answered the password
/// dialog and the script ended.
fn run_as_admin(script: &str, prompt: &str) -> Result<(), PluginError> {
    if !cfg!(target_os = "macos") {
        return Err(PluginError::Failed("the audio plug-in is for macOS".into()));
    }
    let out = std::process::Command::new("/usr/bin/osascript")
        .arg("-e")
        .arg(applescript(script, prompt))
        .output()
        .map_err(|e| PluginError::Failed(format!("osascript: {e}")))?;
    if out.status.success() {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    // "execution error: User canceled. (-128)"
    if err.contains("(-128)") {
        Err(PluginError::Cancelled)
    } else {
        Err(PluginError::Failed(err))
    }
}

/// Installs (or updates) the app's plug-in; `prompt` is the line macOS
/// shows in the password dialog. Waits a moment for Core Audio to come back.
pub fn install(prompt: &str) -> Result<(), PluginError> {
    let source = bundled().ok_or_else(|| PluginError::Failed("this Tolmachuk has no audio plug-in to install".into()))?;
    run_as_admin(&install_script(&source), prompt)?;
    settle();
    Ok(())
}

/// Removes the installed plug-in.
pub fn remove(prompt: &str) -> Result<(), PluginError> {
    run_as_admin(&remove_script(), prompt)?;
    settle();
    Ok(())
}

/// Core Audio lists the devices again a moment after it restarts.
fn settle() {
    std::thread::sleep(std::time::Duration::from_secs(2));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states() {
        use PluginState::*;
        assert_eq!(state_of(None, Some(Some(1))), NotBundled);
        assert_eq!(state_of(Some(Some(2)), None), Missing);
        assert_eq!(state_of(Some(Some(2)), Some(Some(1))), Outdated { installed: 1, bundled: 2 });
        assert_eq!(state_of(Some(Some(2)), Some(Some(2))), Current);
        // one built by hand from a newer source
        assert_eq!(state_of(Some(Some(2)), Some(Some(3))), Current);
        // no version: the oldest
        assert_eq!(state_of(Some(Some(1)), Some(None)), Outdated { installed: 0, bundled: 1 });
        assert_eq!(state_of(Some(None), Some(None)), Current);
        assert!(!NotBundled.installable() && Missing.installable());
    }

    #[test]
    fn version_from_the_plist() {
        let plist = include_str!("../../../drivers/macos/tolmachuk-audio/Info.plist");
        assert!(bundle_version(plist).is_some_and(|v| v >= 1));
        assert_eq!(bundle_version("<key>CFBundleVersion</key>\n\t<string> 12 </string>"), Some(12));
        assert_eq!(bundle_version("<key>CFBundleShortVersionString</key><string>1</string>"), None);
        assert_eq!(bundle_version("<key>CFBundleVersion</key><string>1.2</string>"), None);
    }

    #[test]
    fn resources_of_an_app() {
        let exe = Path::new("/Applications/Tolmachuk.app/Contents/MacOS/tolmachuk");
        assert_eq!(resources_of(exe), Some(PathBuf::from("/Applications/Tolmachuk.app/Contents/Resources")));
        assert_eq!(resources_of(Path::new("/repo/target/release/tolmachuk")), None);
    }

    #[test]
    fn scripts_quote_their_paths() {
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        let s = install_script(Path::new("/Volumes/My \"App\"/Tolmachuk's.app/Contents/Resources/TolmachukAudio.driver"));
        assert_eq!(
            s,
            "set -e; rm -rf '/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver'; mkdir -p '/Library/Audio/Plug-Ins/HAL'; \
             ditto --norsrc --noextattr --noqtn '/Volumes/My \"App\"/Tolmachuk'\\''s.app/Contents/Resources/TolmachukAudio.driver' \
             '/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver'; chown -R root:wheel '/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver'; \
             killall coreaudiod || true"
        );
        assert!(remove_script().starts_with("set -e; rm -rf '/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver'; killall"));
        // AppleScript strings: backslashes and quotes escaped
        assert_eq!(
            applescript(r#"echo "a\b""#, "Tolmachuk wants to install"),
            r#"do shell script "echo \"a\\b\"" with prompt "Tolmachuk wants to install" with administrator privileges"#
        );
    }
}
