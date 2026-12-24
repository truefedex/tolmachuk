//! Physical devices through cpal (PipeWire on Linux, or ALSA where PipeWire
//! does not run or is not built in, WASAPI on Windows, CoreAudio on macOS).
//! Devices run at their native rate; the pipeline resamples.

use crate::ring::{input_ring, ring, DeviceGuard, RingInput, RingOutput};
use crate::DeviceInfo;
use anyhow::{anyhow, bail, Context};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ringbuf::traits::Consumer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tolmachuk_core::audio::{AudioInput, AudioOutput};
use tolmachuk_core::echo::EchoBus;

fn device_label(d: &cpal::Device) -> String {
    match d.description() {
        // cpal's PipeWire names for "whatever the default is"
        Ok(x) if matches!(x.name(), "default_input" | "default_output") => "default".into(),
        Ok(x) => x.name().to_string(),
        Err(_) => "<unknown>".into(),
    }
}

/// The devices as PipeWire has them, when cpal uses PipeWire (see
/// `pipewire_nodes` for why not cpal's own list).
#[cfg(all(feature = "pipewire", target_os = "linux"))]
fn pipewire_nodes(host: &cpal::Host) -> Option<tolmachuk_core::Result<Vec<crate::pipewire_nodes::Node>>> {
    (host.id() == cpal::HostId::PipeWire).then(crate::pipewire_nodes::list)
}

pub fn list() -> tolmachuk_core::Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    if let Some(nodes) = pipewire_nodes(&host) {
        return Ok(nodes?
            .into_iter()
            .map(|n| DeviceInfo {
                name: n.label,
                is_input: n.is_input,
                is_output: n.is_output,
                default_input: n.default_input,
                default_output: n.default_output,
            })
            .collect());
    }
    let def_in = host.default_input_device().map(|d| device_label(&d));
    let def_out = host.default_output_device().map(|d| device_label(&d));
    let mut out = Vec::new();
    for d in host.devices().context("enumerating devices")? {
        let name = device_label(&d);
        let is_input = d.supports_input();
        let is_output = d.supports_output();
        let default_input = is_input && Some(&name) == def_in.as_ref();
        let default_output = is_output && Some(&name) == def_out.as_ref();
        out.push(DeviceInfo { name, is_input, is_output, default_input, default_output });
    }
    Ok(out)
}

fn find(host: &cpal::Host, name: Option<&str>, input: bool) -> tolmachuk_core::Result<cpal::Device> {
    match name {
        // With no device of that direction (a Mac mini has no microphone)
        // cpal on macOS still returns one, the unknown object, which fails
        // later with an obscure OSStatus '!obj'.
        None => if input { host.default_input_device() } else { host.default_output_device() }
            .filter(|d| if input { d.supports_input() } else { d.supports_output() })
            .ok_or_else(|| match input {
                true => anyhow!("no default input device: connect a microphone, or choose an input in the settings"),
                false => anyhow!("no default output device: connect speakers or headphones, or choose an output in the settings"),
            }),
        Some(want) => find_named(host, want, input, false),
    }
}

/// The devices that can be an input (or an output), with their names.
fn candidates(host: &cpal::Host, input: bool) -> tolmachuk_core::Result<Vec<(String, cpal::Device)>> {
    let devices = host.devices()?;
    #[cfg(all(feature = "pipewire", target_os = "linux"))]
    if let Some(nodes) = pipewire_nodes(host) {
        let nodes: Vec<_> = nodes?.into_iter().filter(|n| if input { n.is_input } else { n.is_output }).collect();
        return Ok(devices
            .filter_map(|d| {
                let id = d.id().ok()?;
                let n = nodes.iter().find(|n| n.id == id.id())?;
                Some((n.label.clone(), d))
            })
            .collect());
    }
    Ok(devices
        .filter(|d| if input { d.supports_input() } else { d.supports_output() })
        .map(|d| (device_label(&d), d))
        .collect())
}

/// A device whose name is `want` (ignoring case), else one whose name
/// contains it. `unique`: several partial matches are an error instead of
/// taking the first, e.g. "BlackHole" with both "BlackHole 2ch" and
/// "BlackHole 16ch" installed.
fn find_named(host: &cpal::Host, want: &str, input: bool, unique: bool) -> tolmachuk_core::Result<cpal::Device> {
    let want = want.trim().to_lowercase();
    let mut partial = Vec::new();
    for (label, d) in candidates(host, input)? {
        if label.to_lowercase() == want {
            return Ok(d);
        }
        if label.to_lowercase().contains(&want) {
            partial.push((label, d));
        }
    }
    match partial.len() {
        0 => bail!("no audio device matching {want:?} (see `tolmachukd devices`)"),
        1 => Ok(partial.pop().unwrap().1),
        _ if !unique => Ok(partial.swap_remove(0).1),
        _ => {
            let names: Vec<_> = partial.iter().map(|(n, _)| format!("{n:?}")).collect();
            bail!("{want:?} matches several audio devices ({}); give the full name", names.join(", "))
        }
    }
}

/// Runs `build` on a dedicated thread (cpal streams are not `Send` on every
/// platform) and keeps the stream alive until the guard is dropped.
fn run_device<T: Send + 'static>(
    label: String,
    build: impl FnOnce(Arc<AtomicBool>) -> tolmachuk_core::Result<(cpal::Stream, T)> + Send + 'static,
) -> tolmachuk_core::Result<(T, DeviceGuard)> {
    let alive = Arc::new(AtomicBool::new(true));
    let stop = Arc::new(AtomicBool::new(false));
    let (init_tx, init_rx) = std::sync::mpsc::channel();
    let (alive_t, stop_t) = (alive.clone(), stop.clone());
    let thread = std::thread::Builder::new().name(format!("cpal:{label}")).spawn(move || {
        match build(alive_t.clone()) {
            Ok((stream, value)) => {
                let _ = init_tx.send(Ok(value));
                while !stop_t.load(Ordering::SeqCst) && alive_t.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(50));
                }
                // cpal's PipeWire streams report their own end as a lost
                // device: `err_fn` ignores what comes after this
                alive_t.store(false, Ordering::SeqCst);
                drop(stream);
            }
            Err(e) => {
                let _ = init_tx.send(Err(e));
            }
        }
        alive_t.store(false, Ordering::SeqCst);
    })?;
    let value = init_rx.recv().map_err(|_| anyhow!("device thread exited"))??;
    let guard = DeviceGuard {
        alive,
        stop: Box::new(move || stop.store(true, Ordering::SeqCst)),
        thread: Some(thread),
    };
    Ok((value, guard))
}

fn err_fn(alive: Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    move |e| {
        if !alive.load(Ordering::SeqCst) {
            return;
        }
        // the stream has moved to the new default device by itself
        if matches!(e.kind(), cpal::ErrorKind::DeviceChanged) {
            tracing::info!("audio device: {e}");
            return;
        }
        tracing::warn!("audio device error: {e}");
        if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable) {
            alive.store(false, Ordering::SeqCst);
        }
    }
}

pub fn open_input(name: Option<&str>, _preferred_rate: u32) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    open_input_with(name, false)
}

/// Records the input side of a loopback device (macOS `virtual_speaker`).
/// The name must pick one device.
#[cfg(target_os = "macos")]
pub fn open_loopback_device_input(name: &str) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    open_input_with(Some(name), true)
}

/// Plays into the output side of a loopback device (macOS `virtual_mic`).
#[cfg(target_os = "macos")]
pub fn open_loopback_device_output(name: &str) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    // never an echo reference: this goes into the call, not into the room
    open_output_with(Some(name), true, None)
}

fn open_input_with(name: Option<&str>, unique: bool) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    let name = name.map(str::to_string);
    let label = name.clone().unwrap_or_else(|| "default".into());
    open_capture(label, "input", move |host| {
        let dev = match name.as_deref() {
            Some(n) => find_named(host, n, true, unique)?,
            None => find(host, None, true)?,
        };
        let cfg = dev.default_input_config()?;
        Ok((dev, cfg))
    })
}

/// Name (part of) of the render endpoint of our Windows driver
/// (drivers/windows/tolmachuk-vad): apps play into it, we record it back.
#[cfg(windows)]
pub const WINDOWS_VIRTUAL_SPEAKER: &str = "Tolmachuk Virtual Audio Device";

/// Records what apps play into an output device (WASAPI loopback: cpal turns
/// an input stream on an output device into a loopback stream).
#[cfg(windows)]
pub fn open_loopback_input(name: &str, _preferred_rate: u32) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    let want = name.to_string();
    open_capture(format!("loopback:{want}"), "loopback of", move |host| {
        let dev = find(host, Some(&want), false).map_err(|_| {
            anyhow!(
                "no output device matching {want:?}: is the Tolmachuk virtual audio driver installed? \
                 (drivers/windows/tolmachuk-vad/README.md)"
            )
        })?;
        let cfg = dev.default_output_config()?;
        Ok((dev, cfg))
    })
}

fn open_capture(
    label: String,
    what: &'static str,
    select: impl FnOnce(&cpal::Host) -> tolmachuk_core::Result<(cpal::Device, cpal::SupportedStreamConfig)> + Send + 'static,
) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    let ((cons, dropped, rate, desc), guard) = run_device(label, move |alive| {
        let host = cpal::default_host();
        let (dev, cfg) = select(&host)?;
        let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
        let (mut prod, cons, dropped) = input_ring(rate as usize * 10);
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_input_stream::<f32, _, _>(
                cfg.config(),
                move |data, _| {
                    for f in data.chunks_exact(ch) {
                        prod.push(f.iter().sum::<f32>() / ch as f32);
                    }
                },
                err_fn(alive),
                None,
            )?,
            cpal::SampleFormat::I16 => dev.build_input_stream::<i16, _, _>(
                cfg.config(),
                move |data, _| {
                    for f in data.chunks_exact(ch) {
                        let s: f32 = f.iter().map(|&v| v as f32 / 32768.0).sum();
                        prod.push(s / ch as f32);
                    }
                },
                err_fn(alive),
                None,
            )?,
            other => bail!("unsupported input sample format {other:?}"),
        };
        stream.play()?;
        Ok((stream, (cons, dropped, rate, format!("{what} '{}' @{rate} Hz", device_label(&dev)))))
    })?;
    Ok(Box::new(RingInput { cons, rate, label: desc, guard, dropped }))
}

/// `echo`: every sample the device is given, silence included, also goes
/// to this bus, as the reference for echo cancellation. Only for speakers
/// in a room.
pub fn open_output(
    name: Option<&str>,
    _preferred_rate: u32,
    echo: Option<Arc<EchoBus>>,
) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    open_output_with(name, false, echo)
}

fn open_output_with(
    name: Option<&str>,
    unique: bool,
    echo: Option<Arc<EchoBus>>,
) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    let name = name.map(str::to_string);
    let label = name.clone().unwrap_or_else(|| "default".into());
    let ((prod, rate, desc), guard) = run_device(label, move |alive| {
        let host = cpal::default_host();
        let dev = match name.as_deref() {
            Some(n) => find_named(&host, n, false, unique)?,
            None => find(&host, None, false)?,
        };
        let cfg = dev.default_output_config()?;
        let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
        let mut echo = echo.map(|bus| bus.add_source(rate));
        let (prod, mut cons) = ring(rate as usize * 60);
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream::<f32, _, _>(
                cfg.config(),
                move |data: &mut [f32], _| {
                    for f in data.chunks_exact_mut(ch) {
                        let s = cons.try_pop().unwrap_or(0.0);
                        f.fill(s);
                        if let Some(e) = echo.as_mut() {
                            e.push(s);
                        }
                    }
                },
                err_fn(alive),
                None,
            )?,
            cpal::SampleFormat::I16 => dev.build_output_stream::<i16, _, _>(
                cfg.config(),
                move |data: &mut [i16], _| {
                    for f in data.chunks_exact_mut(ch) {
                        let s = cons.try_pop().unwrap_or(0.0).clamp(-1.0, 1.0);
                        f.fill((s * 32767.0) as i16);
                        if let Some(e) = echo.as_mut() {
                            e.push(s);
                        }
                    }
                },
                err_fn(alive),
                None,
            )?,
            other => bail!("unsupported output sample format {other:?}"),
        };
        stream.play()?;
        Ok((stream, (prod, rate, format!("output '{}' @{rate} Hz", device_label(&dev)))))
    })?;
    Ok(Box::new(RingOutput { prod, rate, label: desc, guard, abort: Default::default() }))
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    use std::time::Instant;
    use tolmachuk_core::audio::ReadResult;

    /// Plays 2 s of a 440 Hz tone into `output` and checks that `input`
    /// records it back.
    fn tone_comes_back(mut output: Box<dyn AudioOutput>, mut input: Box<dyn AudioInput>) {
        println!("{} -> {}", output.describe(), input.describe());
        let rate = output.sample_rate();
        let tone: Vec<f32> = (0..rate * 2)
            .map(|i| 0.3 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate as f32).sin())
            .collect();
        output.write(&tone).unwrap();

        let (mut n, mut peak, mut crossings, mut prev) = (0usize, 0f32, 0usize, 0f32);
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let ReadResult::Audio(chunk) = input.read(Duration::from_millis(100)).unwrap() {
                for &s in &chunk.samples {
                    if s.abs() > 0.01 {
                        n += 1;
                        if (s > 0.0) != (prev > 0.0) {
                            crossings += 1;
                        }
                        prev = s;
                    }
                    peak = peak.max(s.abs());
                }
            }
        }
        let hz = crossings as f32 / 2.0 / (n as f32 / input.sample_rate() as f32);
        println!("{n} non-silent samples, peak {peak:.3}, ~{hz:.0} Hz");
        assert!(n as u32 > input.sample_rate(), "expected over 1 s of tone back");
        assert!((peak - 0.3).abs() < 0.05, "peak {peak}");
        assert!((hz - 440.0).abs() < 20.0, "frequency {hz}");
    }

    /// Needs the installed driver. Plays a 440 Hz tone into "Tolmachuk Virtual
    /// Speaker" and records it back through WASAPI loopback:
    /// `cargo test -p tolmachuk-audio --features cpal virtual_speaker -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn real_virtual_speaker_loopback() {
        let input = open_loopback_input(WINDOWS_VIRTUAL_SPEAKER, 48_000).unwrap();
        let output = open_output(Some(WINDOWS_VIRTUAL_SPEAKER), 48_000, None).unwrap();
        tone_comes_back(output, input);
    }

    /// Needs the installed plug-in (drivers/macos/tolmachuk-audio/install.sh).
    /// Plays a tone into the output side of "Tolmachuk Mic" and of "Tolmachuk
    /// Speaker" and records each back from its input side:
    /// `cargo test -p tolmachuk-audio --features cpal macos_plugin -- --ignored --nocapture`
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn real_macos_plugin_loopback() {
        use tolmachuk_core::config::{MACOS_VIRTUAL_MIC_DEVICE, MACOS_VIRTUAL_SPEAKER_DEVICE};
        for dev in [MACOS_VIRTUAL_MIC_DEVICE, MACOS_VIRTUAL_SPEAKER_DEVICE] {
            let input = open_loopback_device_input(dev).unwrap();
            let output = open_loopback_device_output(dev).unwrap();
            tone_comes_back(output, input);
        }
    }
}
