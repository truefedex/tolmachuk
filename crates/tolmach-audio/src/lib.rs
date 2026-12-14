//! # tolmach-audio
//!
//! Turns [`Endpoint`]s from the config into [`AudioInput`]/[`AudioOutput`]
//! objects the pipeline can use.
//!
//! | endpoint          | Linux                          | Windows / macOS (planned)                    |
//! |-------------------|--------------------------------|----------------------------------------------|
//! | `default`, `device` | cpal (ALSA / PipeWire-ALSA)  | cpal (WASAPI / CoreAudio)                    |
//! | `virtual_mic`     | PipeWire stream, class Audio/Source | Windows: own driver `drivers/windows/tolmach-vad` over IOCTL (feature `windows-vmic`); macOS: AudioServerPlugIn |
//! | `virtual_speaker` | PipeWire stream, class Audio/Sink   | Windows: use `process_loopback` instead     |
//! | `process_loopback` | —                             | Windows: WASAPI process loopback (feature `process-loopback`) |
//! | `wav_file`, `synthetic`, `null` | everywhere          | everywhere                                    |

use anyhow::bail;
use tolmach_core::audio::{AudioInput, AudioOutput};
use tolmach_core::config::{Endpoint, GeneralConfig};
use tolmach_core::testing::{speech_like_signal, MemoryInput};

mod file;
mod null;
mod ring;

#[cfg(feature = "cpal")]
mod device;
#[cfg(all(feature = "pipewire", target_os = "linux"))]
mod pipewire_virtual;
#[cfg(all(feature = "process-loopback", windows))]
mod process_loopback;
#[cfg(all(feature = "windows-vmic", windows))]
pub mod windows_vmic;

pub use file::{WavInput, WavOutput};
pub use null::{NullInput, NullOutput};

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub name: String,
    pub is_input: bool,
    pub is_output: bool,
    pub is_default: bool,
}

/// Which optional backends this build contains (for `tolmachd devices` / GUI).
pub fn backends() -> Vec<&'static str> {
    let mut v = vec!["wav_file", "synthetic", "null"];
    if cfg!(feature = "cpal") {
        v.push("cpal (default/device)");
    }
    if cfg!(all(feature = "pipewire", target_os = "linux")) {
        v.push("pipewire (virtual_mic/virtual_speaker)");
    }
    if cfg!(all(feature = "windows-vmic", windows)) {
        v.push("tolmachvad (virtual_mic)");
    }
    if cfg!(all(feature = "process-loopback", windows)) {
        v.push("wasapi (process_loopback)");
    }
    v
}

pub fn list_devices() -> tolmach_core::Result<Vec<DeviceInfo>> {
    #[cfg(feature = "cpal")]
    {
        device::list()
    }
    #[cfg(not(feature = "cpal"))]
    {
        Ok(Vec::new())
    }
}

pub fn open_input(ep: &Endpoint, general: &GeneralConfig) -> tolmach_core::Result<Box<dyn AudioInput>> {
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
        Endpoint::VirtualSpeaker { name, description } => {
            open_virtual_speaker(name, description.as_deref(), rate)?
        }
        Endpoint::ProcessLoopback { process, include_tree } => open_process_loopback(process, *include_tree, rate)?,
        Endpoint::VirtualMic { .. } => bail!("virtual_mic is an output endpoint"),
    })
}

pub fn open_output(ep: &Endpoint, general: &GeneralConfig) -> tolmach_core::Result<Box<dyn AudioOutput>> {
    let rate = general.device_sample_rate;
    Ok(match ep {
        Endpoint::WavFile { path, .. } => Box::new(WavOutput::create(path, rate)?),
        Endpoint::Null => Box::new(NullOutput::new(rate)),
        Endpoint::Default | Endpoint::Device { .. } => open_device_output(ep, rate)?,
        Endpoint::VirtualMic { name, description } => open_virtual_mic(name, description.as_deref(), rate)?,
        Endpoint::VirtualSpeaker { .. } | Endpoint::ProcessLoopback { .. } | Endpoint::Synthetic { .. } => {
            bail!("{} is an input endpoint", ep.kind_str())
        }
    })
}

#[allow(unused_variables)]
fn open_device_input(ep: &Endpoint, rate: u32) -> tolmach_core::Result<Box<dyn AudioInput>> {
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
fn open_device_output(ep: &Endpoint, rate: u32) -> tolmach_core::Result<Box<dyn AudioOutput>> {
    #[cfg(feature = "cpal")]
    {
        return device::open_output(device_name(ep), rate);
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
fn open_virtual_mic(name: &str, description: Option<&str>, rate: u32) -> tolmach_core::Result<Box<dyn AudioOutput>> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        return pipewire_virtual::open_virtual_mic(name, description, rate);
    }
    #[cfg(all(feature = "windows-vmic", windows))]
    {
        return windows_vmic::open_virtual_mic(name);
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
    rate: u32,
) -> tolmach_core::Result<Box<dyn AudioInput>> {
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    {
        return pipewire_virtual::open_virtual_speaker(name, description, rate);
    }
    #[allow(unreachable_code)]
    {
        bail!("virtual devices are not available in this build/OS (Linux needs the `pipewire` feature)")
    }
}

#[allow(unused_variables)]
fn open_process_loopback(
    process: &str,
    include_tree: bool,
    rate: u32,
) -> tolmach_core::Result<Box<dyn AudioInput>> {
    #[cfg(all(feature = "process-loopback", windows))]
    {
        return process_loopback::open_input(process, include_tree, rate);
    }
    #[allow(unreachable_code)]
    {
        bail!("process_loopback needs Windows and the `process-loopback` feature")
    }
}
