# Tolmach

Offline real-time speech-to-speech translator for the desktop (prototype).

Tolmach listens to one audio source, recognizes speech, translates it and
speaks the translation into another audio sink. On Linux it creates
**virtual audio devices** in PipeWire, so any call app (Zoom, Meet in a
browser, Discord, Telegram) can use them without plugins:

* **Tolmach Mic** (`tolmach_mic`) – a virtual microphone. Pick it as the
  microphone in the call app; the other side hears your speech translated.
* **Tolmach Call Audio** (`tolmach_call`) – a virtual speaker. Route the call
  app's output to it; Tolmach translates what the other side says and plays it
  to your real headphones.

Each direction is a separate *session*; several sessions run side by side.
Everything runs locally by default. A paid cloud backend can replace any stage
for weak machines (see [docs/cloud.md](docs/cloud.md)).

> Status: a working skeleton. The pipeline, virtual devices, config, daemon,
> control socket and settings GUI work end to end with **stub engines**. The
> llama.cpp translator is wired in and builds, but has not yet been run with a
> real model. Real ASR and TTS engines are the next step.

## Quick start

```sh
# Build dependencies (Debian/Ubuntu)
sudo apt install build-essential cmake clang libclang-dev pkg-config \
    libpipewire-0.3-dev libspa-0.2-dev libasound2-dev

cargo build --release

# 1. Self-contained check: synthetic speech -> stub ASR/MT/TTS -> WAV file
./target/release/tolmachd dry-run            # writes dry-run-output.wav
./target/release/tolmachd dry-run --s2s      # same, through the direct S2S path

# 2. Real setup
./target/release/tolmachd init               # writes ~/.config/tolmach/config.toml
./target/release/tolmachd check              # validates and shows what would run
./target/release/tolmachd run                # until Ctrl+C or `tolmachd stop`
./target/release/tolmach-gui                 # settings window, start/stop, live subtitles

# Other commands
tolmachd devices      # audio backends and devices in this build
tolmachd engines      # engine kinds compiled in
tolmachd status       # ask the running daemon
tolmachd translate -e mt_llama --from uk --to en "Добрий день"
```

While `tolmachd run` is up, `pw-cli ls Node` (or `pavucontrol`, `qpwgraph`,
Helvum) shows the two virtual nodes.

## Architecture

```
            tolmach-gui (egui)          tolmachd CLI
                  │  JSON lines over a local socket  │
                  ▼                                  ▼
 ┌──────────────────────── tolmachd (daemon) ────────────────────────┐
 │  config.toml ──► EngineSet (models loaded once, shared by sessions) │
 │                                                                    │
 │  session "me-to-them"                                              │
 │   input ─► resample+VAD ─► ASR ─► MT ─► TTS ─► output              │
 │  (real mic)                                   (virtual mic)        │
 │                                                                    │
 │  session "them-to-me"                                              │
 │   input ─► resample+VAD ─► S2S (direct) ───────► output            │
 │  (virtual speaker)                          (headphones)           │
 │                                                                    │
 │  events: subtitles, latency per stage, errors ─► log + socket      │
 └────────────────────────────────────────────────────────────────────┘
```

Each stage of a session runs on its own thread, connected by bounded channels,
so a slow stage never blocks audio capture. Engines are `Send + Sync` and
loaded once; every session opens its own lightweight stream on them (its own
llama context, its own recognizer state).

### Crates

| crate | role |
|-------|------|
| `crates/tolmach-core` | No audio-backend or model code. Engine traits (`AsrEngine`, `Translator`, `TtsEngine`, `S2sEngine`), audio I/O traits, resampler, energy VAD, session pipeline, config, events, control protocol, engine registry, stub engines, test signals. |
| `crates/tolmach-audio` | Audio endpoints: PipeWire virtual mic/speaker (Linux), physical devices via cpal (all OSes), WAV files, null. Real-time callbacks talk to the pipeline through lock-free ring buffers. |
| `crates/tolmach-llama` | `kind = "llama"` translator on llama.cpp through the `llama-cpp-2` crate. |
| `crates/tolmach-cloud` | `kind = "cloud"` client for the optional paid backend (protocol only, no transport yet). |
| `apps/tolmachd` | Daemon and CLI. |
| `apps/tolmach-gui` | Settings window (eframe/egui, works on Linux, Windows, macOS). |

### Key design decisions

* **Daemon + thin GUI.** Audio and models live in `tolmachd`; the GUI only
  edits the TOML config and talks to the daemon over a local socket
  (`$XDG_RUNTIME_DIR/tolmach.sock`, JSON lines, see `tolmach_core::control`).
  The daemon can run headless (autostart, systemd user unit, tray app later),
  and the GUI toolkit can be swapped without touching the engine.
* **Engines behind traits, picked by `kind` in config.** The `Registry` maps
  `role + kind` to a factory. The open build registers `stub`, `llama` and
  `cloud`. This is the open-core seam: a closed crate (for example
  `tolmach-pro`) registers more kinds (premium voices, better models, the
  cloud transport) without forking the open code.
* **Cascade and direct S2S side by side.** A session uses either
  `asr + mt + tts` or one `s2s` engine. Any stage can be local or cloud.
* **Streaming from the start.** ASR emits partial transcripts, MT streams
  tokens, TTS writes audio as it is synthesized. Partial results already go to
  the event stream (subtitles); latency is measured per stage
  (`asr_finalize`, `mt`, `tts_first_audio`, `end_to_end`).
* **Virtual devices are native PipeWire streams** (`media.class =
  Audio/Source` / `Audio/Sink`), not PulseAudio null-sink modules: they appear
  when the daemon starts and disappear when it stops, need no root and no
  config files, and work with both PipeWire and PulseAudio clients.
* **Model choice is config.** Model paths, prompts, threads, GPU offload are
  engine parameters in `config.toml`. Only models whose license allows
  commercial use should be suggested by default (separate research task).

### Configuration

See [config/tolmach.example.toml](config/tolmach.example.toml). In short:

```toml
[engines.mt_llama]
role = "mt"
kind = "llama"
model = "~/models/translator.gguf"
gpu_layers = 0

[[sessions]]
name = "me-to-them"
source_lang = "uk"
target_lang = "en"
input  = { kind = "default" }
output = { kind = "virtual_mic", name = "tolmach_mic" }
asr = "asr_main"
mt  = "mt_llama"
tts = "tts_main"
```

Endpoint kinds: `default`, `device` (by name), `virtual_mic`,
`virtual_speaker`, `wav_file`, `synthetic`, `null`.

## What is real and what is stubbed

| part | state |
|------|-------|
| Pipeline, threading, graceful stop, events, latency | working, unit-tested |
| Energy VAD with adaptive noise floor, resampler | working, simple (to be replaced by Silero VAD) |
| PipeWire virtual mic and speaker | working; checked on a headless PipeWire that the nodes appear with the right class |
| Physical devices (cpal) | working, not tested against real hardware here |
| Config, validation, control socket, CLI | working |
| Settings GUI | working: sessions, engines, endpoints, VAD, start/stop daemon, live subtitles |
| llama.cpp translator | implemented (chat template or raw prompt, KV prefix reuse, history); builds and unit tests pass; not yet run on a real GGUF model |
| ASR, TTS | **stubs** (scripted transcript, tone "speech") |
| Cloud | config and protocol only |

To test the translator with a real model:

```sh
TOLMACH_TEST_GGUF=/path/model.gguf cargo test -p tolmach-llama -- --ignored
```

## Building

* Rust 1.80+ (developed with 1.97).
* `tolmach-llama` builds llama.cpp from source: needs `cmake`, a C++ compiler
  and `libclang` (bindgen). First build takes a few minutes.
* Features of `tolmachd`: `llama`, `cpal`, `pipewire` (all default),
  `cuda`, `vulkan` (GPU offload for llama.cpp). Example:
  `cargo build --release -p tolmachd --features vulkan`. Without features
  (`--no-default-features`) it builds with stubs and WAV files only, which is
  handy for CI and for other platforms before their audio backend exists.
* `cargo test --workspace` runs everything that needs no models or audio
  hardware.

## Next steps

1. **ASR**: streaming recognizer behind `AsrEngine`. Candidates: sherpa-onnx
   (streaming Zipformer, Apache-2.0, good Rust bindings) or whisper.cpp via
   `whisper-rs` (not truly streaming; also note it bundles its own ggml, which
   can clash with llama.cpp's when linked into one binary, so build it as a
   shared lib or use one ggml).
2. **TTS**: Piper or Kokoro via ONNX Runtime / sherpa-onnx, streaming by
   sentence.
3. **Silero VAD** (ONNX) instead of the energy VAD; echo suppression for the
   "them-to-me" direction so Tolmach does not translate its own voice.
4. Pick commercial-use models and measure end-to-end latency on a mid-range
   CPU and GPU; add a model downloader with checksums.
5. Windows: virtual devices need a driver (VB-CABLE-style or a signed
   AudioDriverKit-like WDM driver); first version can ask the user to install
   a free virtual cable and use `device` endpoints. Control socket over a named
   pipe. macOS: an AudioServerPlugIn (BlackHole-style) for virtual devices.
6. Closed `tolmach-pro` crate and the cloud transport; packaging (Flatpak,
   .deb, MSI); tray icon; autostart.

## Known limitations

* When nothing reads the virtual mic, stopping a session waits up to 30 s for
  the buffered audio to play out.
* The GUI device field is free text (see `tolmachd devices`); a device picker
  needs the daemon to report devices over the socket.
* The control socket is Unix-only for now.

## Licensing

Not decided yet. Plan: open core, with the core, daemon, GUI and cloud client
open source, and premium engines, voices and the cloud service closed. Check
each model's license before shipping it by default.
