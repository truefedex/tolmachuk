//! # tolmachuk-audio
//!
//! Turns [`Endpoint`]s from the config into [`AudioInput`]/[`AudioOutput`]
//! objects the pipeline can use.
//!
//! | endpoint          | Linux                          | Windows / macOS                              |
//! |-------------------|--------------------------------|----------------------------------------------|
//! | `default`, `device` | cpal (PipeWire, else ALSA)     | cpal (WASAPI / CoreAudio)                    |
//! | `virtual_mic`     | PipeWire stream, class Audio/Source | Windows: own driver `drivers/windows/tolmachuk-vad` over IOCTL (feature `windows-vmic`); macOS: cpal, plays into the output side of a loopback device (`device`; default our plug-in, `drivers/macos/tolmachuk-audio`) |
//! | `virtual_speaker` | PipeWire stream, class Audio/Sink   | Windows: WASAPI loopback of the driver's "Tolmachuk Virtual Speaker" (feature `cpal`); macOS: cpal, records the input side of a loopback device |
//! | `wav_file`, `synthetic`, `null` | everywhere          | everywhere                                    |

use anyhow::bail;
use tolmachuk_core::audio::{AudioInput, AudioOutput};
use std::sync::Arc;
use tolmachuk_core::config::{Endpoint, GeneralConfig};
use tolmachuk_core::echo::EchoBus;
use tolmachuk_core::testing::{speech_like_signal, MemoryInput};

mod file;
mod null;
mod ring;

#[cfg(feature = "cpal")]
mod device;
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire_virtual;
#[cfg(all(feature = "pipewire", feature = "cpal", target_os = "linux"))]
mod pipewire_nodes;
#[cfg(all(feature = "windows-vmic", windows))]
pub mod windows_vmic;

pub use file::{WavInput, WavOutput};
pub use null::{NullInput, NullOutput};

pub use tolmachuk_core::control::DeviceInfo;

/// Which optional backends this build contains (for `tolmachukd devices` / GUI).
pub fn backends() -> Vec<&'static str> {
    let mut v = vec!["wav_file", "synthetic", "null"];
    if cfg!(feature = "cpal") {
        v.push("cpal (default/device)");
    }
    if cfg!(all(feature = "cpal", target_os = "macos")) {
        v.push("loopback device by name (virtual_mic/virtual_speaker)");
    }
    if cfg!(all(feature = "pipewire", target_os = "linux")) {
        v.push("pipewire (virtual_mic/virtual_speaker)");
    }
    if cfg!(all(feature = "windows-vmic", windows)) {
        v.push("tolmachukvad (virtual_mic)");
    }
    if cfg!(all(feature = "cpal", windows)) {
        v.push("wasapi loopback (virtual_speaker)");
    }
    v
}

/// Whether Tolmachuk's own devices are there, for `tolmachukd devices --json`;
/// `None` when this build cannot tell (no device support for this OS).
/// `devices` is what [`list_devices`] found.
#[allow(unused_variables)]
pub fn virtual_devices(devices: &[DeviceInfo]) -> Option<tolmachuk_core::control::VirtualDevices> {
    #[allow(unused_imports)]
    use tolmachuk_core::control::{Presence, VirtualDevices};
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        return Some(VirtualDevices { mic: Presence::WhileTranslating, speaker: Presence::WhileTranslating });
    }
    #[cfg(all(feature = "cpal", target_os = "macos"))]
    {
        return Some(VirtualDevices::by_name(devices, true));
    }
    #[cfg(all(feature = "cpal", windows))]
    {
        let mut v = VirtualDevices::by_name(devices, false);
        // the microphone is fed through the driver's control device: it must
        // open and speak this build's protocol
        #[cfg(feature = "windows-vmic")]
        {
            v.mic = match windows_vmic::ControlDevice::open() {
                Ok(_) => Presence::Ready,
                Err(e) if v.mic == Presence::Ready => Presence::Broken { problem: format!("{e:#}") },
                Err(_) => Presence::Missing,
            };
        }
        return Some(v);
    }
    #[allow(unreachable_code)]
    None
}

pub fn list_devices() -> tolmachuk_core::Result<Vec<DeviceInfo>> {
    #[cfg(feature = "cpal")]
    {
        device::list()
    }
    #[cfg(not(feature = "cpal"))]
    {
        Ok(Vec::new())
    }
}

pub fn open_input(ep: &Endpoint, general: &GeneralConfig) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    let rate = general.device_sample_rate;
    Ok(match ep {
        Endpoint::WavFile { path, realtime } => Box::new(WavInput::open(path, *realtime)?),
        Endpoint::Synthetic { utterances, realtime } => Box::new(MemoryInput::new(
            16_000,
            speech_like_signal(16_000, *utterances),
            *realtime,
            format!("synthetic ({utterances} utterances)"),
        )),
        Endpoint::Null => Box::new(NullInput::new(rate)),
        Endpoint::Default | Endpoint::Device { .. } => open_device_input(ep, rate)?,
        Endpoint::VirtualSpeaker { name, description, .. } => {
            open_virtual_speaker(name, description.as_deref(), ep.macos_device(), rate)?
        }
        Endpoint::VirtualMic { .. } => bail!("virtual_mic is an output endpoint"),
    })
}

/// `echo`: for speakers (`default`, `device`), what they play also goes to
/// this bus, for echo cancellation (`tolmachuk_core::echo`). Ignored for
/// other endpoints: a virtual mic plays into the call, not into the room.
pub fn open_output(
    ep: &Endpoint,
    general: &GeneralConfig,
    echo: Option<&Arc<EchoBus>>,
) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    let rate = general.device_sample_rate;
    Ok(match ep {
        Endpoint::WavFile { path, realtime } => Box::new(WavOutput::create(path, rate, *realtime)?),
        Endpoint::Null => Box::new(NullOutput::new(rate)),
        Endpoint::Default | Endpoint::Device { .. } => open_device_output(ep, rate, echo.cloned())?,
        Endpoint::VirtualMic { name, description, .. } => {
            open_virtual_mic(name, description.as_deref(), ep.macos_device(), rate)?
        }
        Endpoint::VirtualSpeaker { .. } | Endpoint::Synthetic { .. } => {
            bail!("{} is an input endpoint", ep.kind_str())
        }
    })
}

#[allow(unused_variables)]
fn open_device_input(ep: &Endpoint, rate: u32) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    #[cfg(feature = "cpal")]
    {
        return device::open_input(device_name(ep), rate);
    }
    #[allow(unreachable_code)]
    {
        bail!("this build has no physical device support (enable the `cpal` feature)")
    }
}

#[allow(unused_variables)]
fn open_device_output(ep: &Endpoint, rate: u32, echo: Option<Arc<EchoBus>>) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    #[cfg(feature = "cpal")]
    {
        return device::open_output(device_name(ep), rate, echo);
    }
    #[allow(unreachable_code)]
    {
        bail!("this build has no physical device support (enable the `cpal` feature)")
    }
}

#[cfg(feature = "cpal")]
fn device_name(ep: &Endpoint) -> Option<&str> {
    match ep {
        Endpoint::Device { name } => Some(name.as_str()),
        _ => None,
    }
}

#[allow(unused_variables)]
fn open_virtual_mic(
    name: &str,
    description: Option<&str>,
    macos_device: Option<&str>,
    rate: u32,
) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        return pipewire_virtual::open_virtual_mic(name, description, rate);
    }
    #[cfg(all(feature = "windows-vmic", windows))]
    {
        return windows_vmic::open_virtual_mic(name);
    }
    #[cfg(all(feature = "cpal", target_os = "macos"))]
    {
        let dev = macos_device.unwrap_or(tolmachuk_core::config::MACOS_VIRTUAL_MIC_DEVICE);
        return device::open_loopback_device_output(dev).map_err(|e| macos_hint(e, "virtual_mic", dev));
    }
    #[allow(unreachable_code)]
    {
        bail!("virtual_mic is not available in this build/OS (Linux needs the `pipewire` feature, Windows `windows-vmic`)")
    }
}

#[allow(unused_variables)]
fn open_virtual_speaker(
    name: &str,
    description: Option<&str>,
    macos_device: Option<&str>,
    rate: u32,
) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        return pipewire_virtual::open_virtual_speaker(name, description, rate);
    }
    #[cfg(all(feature = "cpal", windows))]
    {
        return device::open_loopback_input(device::WINDOWS_VIRTUAL_SPEAKER, rate);
    }
    #[cfg(all(feature = "cpal", target_os = "macos"))]
    {
        let dev = macos_device.unwrap_or(tolmachuk_core::config::MACOS_VIRTUAL_SPEAKER_DEVICE);
        return device::open_loopback_device_input(dev).map_err(|e| macos_hint(e, "virtual_speaker", dev));
    }
    #[allow(unreachable_code)]
    {
        bail!("virtual_speaker is not available in this build/OS (Linux needs the `pipewire` feature, Windows `cpal`)")
    }
}

/// macOS: what to do when the loopback device of a virtual endpoint is
/// missing.
#[cfg(all(feature = "cpal", target_os = "macos"))]
fn macos_hint(e: anyhow::Error, kind: &str, dev: &str) -> anyhow::Error {
    let plugin = dev == tolmachuk_core::config::MACOS_VIRTUAL_MIC_DEVICE
        || dev == tolmachuk_core::config::MACOS_VIRTUAL_SPEAKER_DEVICE;
    if plugin {
        e.context(format!(
            "{kind} uses the {dev:?} device of the Tolmachuk audio plug-in, which is not installed: \
             run drivers/macos/tolmachuk-audio/install.sh, or set `device = \"...\"` in the endpoint \
             to another loopback device (a different one for each direction)"
        ))
    } else {
        e.context(format!("{kind}: loopback device {dev:?}"))
    }
}
