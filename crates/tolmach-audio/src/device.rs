//! Physical devices through cpal (ALSA or PipeWire-ALSA on Linux, WASAPI on
//! Windows, CoreAudio on macOS). Devices run at their native rate; the
//! pipeline resamples.

use crate::ring::{ring, DeviceGuard, RingInput, RingOutput};
use crate::DeviceInfo;
use anyhow::{anyhow, bail, Context};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use ringbuf::traits::{Consumer, Producer};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tolmach_core::audio::{AudioInput, AudioOutput};

fn device_label(d: &cpal::Device) -> String {
    d.description().map(|x| x.name().to_string()).unwrap_or_else(|_| "<unknown>".into())
}

pub fn list() -> tolmach_core::Result<Vec<DeviceInfo>> {
    let host = cpal::default_host();
    let def_in = host.default_input_device().map(|d| device_label(&d));
    let def_out = host.default_output_device().map(|d| device_label(&d));
    let mut out = Vec::new();
    for d in host.devices().context("enumerating devices")? {
        let name = device_label(&d);
        let is_input = d.supports_input();
        let is_output = d.supports_output();
        let is_default = Some(&name) == def_in.as_ref() || Some(&name) == def_out.as_ref();
        out.push(DeviceInfo { name, is_input, is_output, is_default });
    }
    Ok(out)
}

fn find(host: &cpal::Host, name: Option<&str>, input: bool) -> tolmach_core::Result<cpal::Device> {
    match name {
        None => if input { host.default_input_device() } else { host.default_output_device() }
            .ok_or_else(|| anyhow!("no default {} device", if input { "input" } else { "output" })),
        Some(want) => {
            let want = want.to_lowercase();
            host.devices()?
                .filter(|d| if input { d.supports_input() } else { d.supports_output() })
                .find(|d| device_label(d).to_lowercase().contains(&want))
                .ok_or_else(|| anyhow!("no audio device matching {want:?} (see `tolmachd devices`)"))
        }
    }
}

/// Runs `build` on a dedicated thread (cpal streams are not `Send` on every
/// platform) and keeps the stream alive until the guard is dropped.
fn run_device<T: Send + 'static>(
    label: String,
    build: impl FnOnce(Arc<AtomicBool>) -> tolmach_core::Result<(cpal::Stream, T)> + Send + 'static,
) -> tolmach_core::Result<(T, DeviceGuard)> {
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
        tracing::warn!("audio device error: {e}");
        if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable) {
            alive.store(false, Ordering::SeqCst);
        }
    }
}

pub fn open_input(name: Option<&str>, _preferred_rate: u32) -> tolmach_core::Result<Box<dyn AudioInput>> {
    let name = name.map(str::to_string);
    let label = name.clone().unwrap_or_else(|| "default".into());
    let ((cons, rate, desc), guard) = run_device(label, move |alive| {
        let host = cpal::default_host();
        let dev = find(&host, name.as_deref(), true)?;
        let cfg = dev.default_input_config()?;
        let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
        let (mut prod, cons) = ring(rate as usize * 10);
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_input_stream::<f32, _, _>(
                cfg.config(),
                move |data, _| {
                    for f in data.chunks_exact(ch) {
                        let _ = prod.try_push(f.iter().sum::<f32>() / ch as f32);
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
                        let _ = prod.try_push(s / ch as f32);
                    }
                },
                err_fn(alive),
                None,
            )?,
            other => bail!("unsupported input sample format {other:?}"),
        };
        stream.play()?;
        Ok((stream, (cons, rate, format!("input '{}' @{rate} Hz", device_label(&dev)))))
    })?;
    Ok(Box::new(RingInput { cons, rate, label: desc, guard }))
}

pub fn open_output(name: Option<&str>, _preferred_rate: u32) -> tolmach_core::Result<Box<dyn AudioOutput>> {
    let name = name.map(str::to_string);
    let label = name.clone().unwrap_or_else(|| "default".into());
    let ((prod, rate, desc), guard) = run_device(label, move |alive| {
        let host = cpal::default_host();
        let dev = find(&host, name.as_deref(), false)?;
        let cfg = dev.default_output_config()?;
        let (rate, ch) = (cfg.sample_rate(), cfg.channels() as usize);
        let (prod, mut cons) = ring(rate as usize * 60);
        let stream = match cfg.sample_format() {
            cpal::SampleFormat::F32 => dev.build_output_stream::<f32, _, _>(
                cfg.config(),
                move |data: &mut [f32], _| {
                    for f in data.chunks_exact_mut(ch) {
                        f.fill(cons.try_pop().unwrap_or(0.0));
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
    Ok(Box::new(RingOutput { prod, rate, label: desc, guard }))
}
