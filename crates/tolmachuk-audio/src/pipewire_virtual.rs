//! Virtual audio devices on Linux via native PipeWire streams.
//!
//! A PipeWire *stream* whose `media.class` is `Audio/Source` shows up in every
//! app (and in pavucontrol / GNOME settings, through pipewire-pulse) as a
//! microphone; one with `Audio/Sink` shows up as a speaker. This is the same
//! trick `pw-loopback` uses, and needs no kernel module, no root and no
//! `pactl load-module` side effects: the devices disappear when Tolmachuk exits.
//!
//! Each device runs its own PipeWire main loop on a dedicated thread; audio is
//! exchanged with the pipeline through lock-free ring buffers.

use crate::ring::{input_ring, ring, DeviceGuard, InputProd, RingInput, RingOutput};
use anyhow::{anyhow, Context};
use pipewire as pw;
use pw::spa;
use ringbuf::traits::Consumer;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tolmachuk_core::audio::{AudioInput, AudioOutput};

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// We play into it, apps record from it.
    Mic,
    /// Apps play into it, we record from it.
    Speaker,
}

pub fn open_virtual_mic(
    name: &str,
    description: Option<&str>,
    rate: u32,
) -> tolmachuk_core::Result<Box<dyn AudioOutput>> {
    let (prod, cons) = ring(rate as usize * 60);
    let desc = description.unwrap_or("Tolmachuk virtual microphone").to_string();
    let guard = spawn(Kind::Mic, name, &desc, rate, 1, Data::Mic(cons))?;
    Ok(Box::new(RingOutput { prod, rate, label: format!("virtual mic '{name}' ({desc})"), guard, abort: Default::default() }))
}

pub fn open_virtual_speaker(
    name: &str,
    description: Option<&str>,
    rate: u32,
) -> tolmachuk_core::Result<Box<dyn AudioInput>> {
    let (prod, cons, dropped) = input_ring(rate as usize * 10);
    let desc = description.unwrap_or("Tolmachuk virtual speaker").to_string();
    // Stereo, because many call apps refuse or misbehave with mono sinks.
    let guard = spawn(Kind::Speaker, name, &desc, rate, 2, Data::Speaker(prod))?;
    Ok(Box::new(RingInput { cons, rate, label: format!("virtual speaker '{name}' ({desc})"), guard, dropped }))
}

enum Data {
    Mic(ringbuf::HeapCons<f32>),
    Speaker(InputProd),
}

struct UserData {
    data: Data,
    channels: usize,
}

fn spawn(
    kind: Kind,
    name: &str,
    desc: &str,
    rate: u32,
    channels: u32,
    data: Data,
) -> tolmachuk_core::Result<DeviceGuard> {
    let (stop_tx, stop_rx) = pw::channel::channel::<()>();
    let (init_tx, init_rx) = std::sync::mpsc::channel::<Result<(), String>>();
    let alive = Arc::new(AtomicBool::new(true));
    let alive_t = alive.clone();
    let name = name.to_string();
    let desc = desc.to_string();

    let thread = std::thread::Builder::new().name(format!("pw:{name}")).spawn(move || {
        let res = run_loop(kind, &name, &desc, rate, channels, data, stop_rx, &init_tx);
        if let Err(e) = res {
            tracing::error!(device = %name, "pipewire: {e:#}");
            let _ = init_tx.send(Err(format!("{e:#}")));
        }
        alive_t.store(false, Ordering::SeqCst);
    })?;

    match init_rx.recv() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(anyhow!("cannot create PipeWire virtual device: {e}")),
        Err(_) => return Err(anyhow!("PipeWire thread exited during start-up")),
    }
    Ok(DeviceGuard {
        alive,
        stop: Box::new(move || {
            let _ = stop_tx.send(());
        }),
        thread: Some(thread),
    })
}

#[allow(clippy::too_many_arguments)]
fn run_loop(
    kind: Kind,
    name: &str,
    desc: &str,
    rate: u32,
    channels: u32,
    data: Data,
    stop_rx: pw::channel::Receiver<()>,
    init_tx: &std::sync::mpsc::Sender<Result<(), String>>,
) -> tolmachuk_core::Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("creating main loop")?;
    let context = pw::context::ContextRc::new(&mainloop, None).context("creating context")?;
    let core = context.connect_rc(None).context("connecting to the PipeWire daemon (is it running?)")?;

    let mut props = pw::properties::PropertiesBox::new();
    props.insert(*pw::keys::MEDIA_TYPE, "Audio");
    props.insert(*pw::keys::MEDIA_CATEGORY, if kind == Kind::Mic { "Playback" } else { "Capture" });
    props.insert(*pw::keys::MEDIA_ROLE, "Communication");
    props.insert(*pw::keys::MEDIA_CLASS, if kind == Kind::Mic { "Audio/Source" } else { "Audio/Sink" });
    props.insert(*pw::keys::NODE_NAME, name);
    props.insert(*pw::keys::NODE_DESCRIPTION, desc);
    props.insert(*pw::keys::APP_NAME, "Tolmachuk");
    // ~20 ms quantum: low latency without stressing the graph.
    props.insert(*pw::keys::NODE_LATENCY, format!("{}/{}", rate / 50, rate));

    let stream = pw::stream::StreamBox::new(&core, name, props).context("creating stream")?;

    let _listener = stream
        .add_local_listener_with_user_data(UserData { data, channels: channels as usize })
        .state_changed({
            let name = name.to_string();
            move |_, _, old, new| tracing::debug!(device = %name, "pipewire state {old:?} -> {new:?}")
        })
        .process(|stream, ud| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            let datas = buffer.datas_mut();
            let Some(d) = datas.first_mut() else { return };
            let ch = ud.channels.max(1);
            let stride = std::mem::size_of::<f32>() * ch;
            match &mut ud.data {
                Data::Mic(cons) => {
                    let Some(bytes) = d.data() else { return };
                    let frames = bytes.len() / stride;
                    for f in 0..frames {
                        let s = cons.try_pop().unwrap_or(0.0); // silence on underrun
                        let b = s.to_le_bytes();
                        for c in 0..ch {
                            let o = f * stride + c * 4;
                            bytes[o..o + 4].copy_from_slice(&b);
                        }
                    }
                    let chunk = d.chunk_mut();
                    *chunk.offset_mut() = 0;
                    *chunk.stride_mut() = stride as _;
                    *chunk.size_mut() = (frames * stride) as _;
                }
                Data::Speaker(prod) => {
                    let size = d.chunk().size() as usize;
                    let offset = d.chunk().offset() as usize;
                    let Some(bytes) = d.data() else { return };
                    let end = (offset + size).min(bytes.len());
                    let bytes = &bytes[offset.min(end)..end];
                    let inv = 1.0 / ch as f32;
                    for frame in bytes.chunks_exact(stride) {
                        let mut acc = 0.0;
                        for c in 0..ch {
                            let o = c * 4;
                            acc += f32::from_le_bytes([frame[o], frame[o + 1], frame[o + 2], frame[o + 3]]);
                        }
                        // drop (and count) samples if the pipeline is not keeping up
                        prod.push(acc * inv);
                    }
                }
            }
        })
        .register()
        .context("registering stream listener")?;

    let format = audio_format_pod(rate, channels)?;
    let mut params = [spa::pod::Pod::from_bytes(&format).ok_or_else(|| anyhow!("bad format pod"))?];
    let direction = if kind == Kind::Mic { spa::utils::Direction::Output } else { spa::utils::Direction::Input };
    stream
        .connect(
            direction,
            None,
            pw::stream::StreamFlags::AUTOCONNECT
                | pw::stream::StreamFlags::MAP_BUFFERS
                | pw::stream::StreamFlags::RT_PROCESS,
            &mut params,
        )
        .context("connecting stream")?;

    let _stop = stop_rx.attach(mainloop.loop_(), {
        let ml = mainloop.clone();
        move |()| ml.quit()
    });

    tracing::info!(device = %name, class = if kind == Kind::Mic { "Audio/Source" } else { "Audio/Sink" }, rate, channels, "virtual device created");
    let _ = init_tx.send(Ok(()));
    mainloop.run();
    tracing::info!(device = %name, "virtual device removed");
    Ok(())
}

fn audio_format_pod(rate: u32, channels: u32) -> tolmachuk_core::Result<Vec<u8>> {
    let mut info = spa::param::audio::AudioInfoRaw::new();
    info.set_format(spa::param::audio::AudioFormat::F32LE);
    info.set_rate(rate);
    info.set_channels(channels);
    let mut position = [0; spa::param::audio::MAX_CHANNELS];
    if channels == 1 {
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_MONO;
    } else {
        position[0] = spa::sys::SPA_AUDIO_CHANNEL_FL;
        position[1] = spa::sys::SPA_AUDIO_CHANNEL_FR;
    }
    info.set_position(position);
    let bytes = spa::pod::serialize::PodSerializer::serialize(
        std::io::Cursor::new(Vec::new()),
        &spa::pod::Value::Object(spa::pod::Object {
            type_: spa::sys::SPA_TYPE_OBJECT_Format,
            id: spa::sys::SPA_PARAM_EnumFormat,
            properties: info.into(),
        }),
    )
    .map_err(|e| anyhow!("serializing format: {e:?}"))?
    .0
    .into_inner();
    Ok(bytes)
}
