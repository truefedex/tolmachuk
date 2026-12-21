//! Where Tolmach's devices go in a call app: their names on each system,
//! and one general hint for each.

use crate::i18n::trf;
use tolmach_client::text::Os;

/// Tolmach's microphone and speaker as the call app lists them.
pub fn device_names(os: Os) -> (&'static str, &'static str) {
    match os {
        Os::Windows => ("Tolmach Virtual Microphone", "Tolmach Virtual Speaker"),
        Os::MacOs => (tolmach_core::config::MACOS_VIRTUAL_MIC_DEVICE, tolmach_core::config::MACOS_VIRTUAL_SPEAKER_DEVICE),
        Os::Linux => (tolmach_core::setup::VIRTUAL_MIC_DESCRIPTION, tolmach_core::setup::VIRTUAL_SPEAKER_DESCRIPTION),
    }
}

/// Choosing Tolmach's microphone in a call app.
pub fn mic_help(os: Os) -> String {
    let (mic, _) = device_names(os);
    trf("In the call app's audio settings, choose “{mic}” as the microphone.", &[("mic", mic)])
}

/// Choosing Tolmach's speaker in a call app.
pub fn speaker_help(os: Os) -> String {
    let (_, speaker) = device_names(os);
    let s = &[("speaker", speaker)];
    match os {
        Os::Windows => trf(
            "In the call app's audio settings, choose “{speaker}” as the speaker. If it has none: Settings › System › Sound › Volume mixer, set the app's output device to “{speaker}”.",
            s,
        ),
        Os::MacOs => trf(
            "In the call app's audio settings, choose “{speaker}” as the speaker. If it has none, make “{speaker}” the Mac's output while you call (Control Center › Sound), and choose your headphones in Speak to below.",
            s,
        ),
        Os::Linux => trf("In the call app's audio settings, choose “{speaker}” as the speaker.", s),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hints_name_the_devices_of_the_system() {
        assert!(mic_help(Os::Windows).contains("“Tolmach Virtual Microphone”"));
        assert!(speaker_help(Os::MacOs).contains("“Tolmach Speaker”"));
        assert!(speaker_help(Os::Windows).contains("Volume mixer"));
        for os in [Os::Windows, Os::MacOs, Os::Linux] {
            assert!(!mic_help(os).contains('{') && !speaker_help(os).contains('{'), "{os:?}");
        }
    }
}
