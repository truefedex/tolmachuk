# Tolmachuk

Offline real-time speech-to-speech translator for the desktop (prototype).

Tolmachuk listens to one audio source, recognizes speech, translates it and
speaks the translation into another audio sink. On Linux it creates
**virtual audio devices** in PipeWire, so any call app (Zoom, Meet in a
browser, Discord, Telegram) can use them without plugins:

* **Tolmachuk Mic** (`tolmachuk_mic`) – a virtual microphone. Pick it as the
  microphone in the call app; the other side hears your speech translated.
* **Tolmachuk Call Audio** (`tolmachuk_call`) – a virtual speaker. Route the call
  app's output to it; Tolmachuk translates what the other side says and plays it
  to your real headphones.

Each direction is a separate *session*; several sessions run side by side.
Everything runs locally by default. An optional cloud backend can replace any stage
for weak machines (see [docs/cloud.md](docs/cloud.md)).

> Status: a working skeleton. The pipeline, virtual devices, config, daemon,
> control socket and settings GUI work end to end with **stub engines**. The
> llama.cpp translator is wired in and builds, but has not yet been run with a
> real model. Real ASR and TTS engines are the next step.

## Quick start

### macOS (Apple Silicon)

macOS is the main platform of the planned simple app, but it is the newest
port: everything builds and the tests pass, and there are **no virtual audio
devices yet** (the Tolmachuk audio plug-in is planned), so only in-person use
works: the real microphone in, the speakers or headphones out.

1. Tools (once): the Xcode Command Line Tools (`xcode-select --install`; a full
   Xcode is not needed) and [Homebrew](https://brew.sh):

   ```sh
   brew install rustup cmake pkg-config espeak-ng
   rustup default stable
   # rustup from Homebrew is keg-only: put it on PATH (e.g. in ~/.zprofile)
   export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"
   ```

   `libclang` for the llama.cpp bindings comes with the Command Line Tools.

2. Build and check:

   ```sh
   cargo build --release -p tolmachukd -p tolmachuk-gui   # first build: a few minutes, plus a one-time fetch (below)
   cargo test --workspace
   ./target/release/tolmachukd dry-run                  # stubs only: writes dry-run-output.wav
   ./target/release/tolmachukd devices                  # Core Audio devices through cpal
   ```

   The first build fetches the llama.cpp bindings from git, with llama.cpp's
   whole history as a submodule: about 450 MB, once (no crates.io release
   has a llama.cpp new enough for Gemma 4's speed; `docs/ast-plan.md`, A4).

   The build puts `libsherpa-onnx-c-api.dylib` and `libonnxruntime.dylib` next
   to `tolmachukd`, which finds them there (`@loader_path` rpath). llama.cpp is
   built with Metal on macOS without any feature; set `gpu_layers` in a
   `llama` engine to use it. The default models run on the CPU here (CoreML
   did not help them); numbers for an M4 Pro are in
   [docs/models.md](docs/models.md).

3. Models: `scripts/download-models.sh` works as on Linux (into
   `~/.local/share/tolmachuk/models` for now). The config goes to
   `~/Library/Application Support/tolmachuk/config.toml`, and the control socket
   is `$TMPDIR/tolmachuk-<user>.sock`.

   `config/models.example.toml` routes through virtual devices. On macOS
   these are loopback devices chosen by name: `tolmachukd` plays the
   translation into the output side of one (the call app picks it as its
   microphone) and records the call from the input side of another (the call
   app plays into it). Our audio plug-in adds the two default ones, "Tolmachuk
   Mic" and "Tolmachuk Speaker"
   ([drivers/macos/tolmachuk-audio](drivers/macos/tolmachuk-audio/README.md)):

   ```sh
   drivers/macos/tolmachuk-audio/install.sh   # builds it, asks for an administrator password
   ```

   In the call app choose "Tolmachuk Mic" as the microphone and "Tolmachuk
   Speaker" as the speaker. To hear the call yourself as well, make a
   Multi-Output Device of your speakers and Tolmachuk Speaker in Audio MIDI
   Setup and let the call app play into it.

   Any other loopback device works too, e.g. BlackHole (GPL-3.0, fine as a
   separately installed tool, not something we ship): `brew install --cask
   blackhole-2ch blackhole-16ch`, then `device = "BlackHole 2ch"` in the
   `virtual_mic` endpoint and `device = "BlackHole 16ch"` in the
   `virtual_speaker` one. `tolmachukd check` refuses one device for both
   directions (the translation would loop back).

   For in-person use without a loopback device, translate one direction at a
   time with one microphone: in `me-to-them` set `output = { kind =
   "default" }` and put `enabled = false` in `them-to-me` (or the other way
   round: `them-to-me` with `input = { kind = "default" }`, `me-to-them`
   disabled).

4. The first run that opens the microphone asks for the Microphone permission
   (System Settings › Privacy & Security › Microphone). It is granted to the
   app that started `tolmachukd`: Terminal, your IDE, or `tolmachuk-gui`'s
   parent.

### Linux

Packages for x86_64 are on the [releases page](https://github.com/truefedex/tolmachuk/releases):
a `.deb` (Ubuntu 24.04, Debian 13 and newer) and an `.rpm` (Fedora 40 and
newer). They need a processor with AVX2 and use the GPU through Vulkan.

```sh
sudo apt install ./tolmachuk_*_amd64.deb      # Debian, Ubuntu
sudo dnf install ./tolmachuk-*.x86_64.rpm     # Fedora
```

`scripts/linux/package.sh` builds both (its header says what it needs). A
package made on your own machine runs on systems with the same glibc or a
newer one.

From source:

```sh
# Build dependencies (Debian/Ubuntu)
sudo apt install build-essential cmake clang libclang-dev pkg-config \
    libpipewire-0.3-dev libspa-0.2-dev libasound2-dev

cargo build --release      # the first build also fetches llama.cpp's git history (~450 MB)
# (libfontconfig, for the simple app, is loaded at run time: no -dev package needed)

# 1. Self-contained check: synthetic speech -> stub ASR/MT/TTS -> WAV file
./target/release/tolmachukd dry-run            # writes dry-run-output.wav
./target/release/tolmachukd dry-run --s2s      # same, through the direct S2S path
./target/release/tolmachukd dry-run --ast      # same, through speech -> translated text (ast), then TTS

# 2. Real models (English <-> Russian, ~4.7 GB; see docs/models.md)
sudo apt install espeak-ng                   # phonemes for Piper voices
scripts/download-models.sh                   # into ~/.local/share/tolmachuk/models
mkdir -p ~/.config/tolmachuk && cp config/models.example.toml ~/.config/tolmachuk/config.toml
./target/release/tolmachukd bench --say "Привет! Как у тебя дела сегодня?"   # latency on this PC

# 3. Run it
./target/release/tolmachukd init               # (or) writes the stub config to ~/.config/tolmachuk/config.toml
./target/release/tolmachukd check              # validates and shows what would run
./target/release/tolmachukd run                # until Ctrl+C or `tolmachukd stop`
./target/release/tolmachuk-gui                 # settings window, start/stop, live subtitles

# Other commands
tolmachukd devices      # audio backends and devices in this build (--json for scripts and the GUI)
tolmachukd echo-test    # play test speech to the speakers: how much echo cancellation removes
tolmachukd engines      # engine kinds compiled in, languages of the configured engines
tolmachukd status       # ask the running daemon
tolmachukd translate -e mt_ru_en --from ru --to en "Добрый день"
tolmachukd bench --wav me.wav --runs 10   # measure a session on your own recording
```

While `tolmachukd run` is up, `pw-cli ls Node` (or `pavucontrol`, `qpwgraph`,
Helvum) shows the two virtual nodes.

### Windows (in progress)

On Windows the virtual devices come from our own audio driver
([drivers/windows/tolmachuk-vad](drivers/windows/tolmachuk-vad/README.md)):
**Tolmachuk Virtual Microphone** (the call app's mic: your translated speech) and
**Tolmachuk Virtual Speaker** (the call app's output: Tolmachuk translates it and
plays the translation to your real headphones; the original is not heard).
Commands below are for PowerShell, from the repository root.

1. Tools (once): Visual Studio 2022 with "Desktop development with C++" and the
   Windows Driver Kit component, Windows SDK and WDK 10.0.26100, Rust (MSVC),
   [Git for Windows](https://git-scm.com/download/win) (its bash runs the model
   download script), LLVM (`libclang` for llama.cpp bindings) and eSpeak NG
   (phonemes for Piper voices):

   ```powershell
   winget install LLVM.LLVM eSpeak-NG.eSpeak-NG
   $env:LIBCLANG_PATH = "C:\Program Files\LLVM\bin"   # or set it once in System > Environment Variables
   ```

2. Build. `.cargo/config.toml` links the static MSVC runtime, which
   CTranslate2, llama.cpp and the prebuilt sherpa-onnx libraries need; the
   first build takes a while, and fetches llama.cpp's git history once
   (about 450 MB).

   ```powershell
   cargo build --release -p tolmachukd -p tolmachuk-gui
   .\target\release\tolmachukd dry-run          # stubs only: writes dry-run-output.wav
   ```

   Keep `onnxruntime.dll` and `sherpa-onnx-c-api.dll` next to `tolmachukd.exe`
   (the build puts them there).

3. Driver: test-signed for now, so Windows must be in test mode. Follow
   [drivers/windows/tolmachuk-vad/README.md](drivers/windows/tolmachuk-vad/README.md)
   (`bcdedit /set testsigning on`, reboot, `build.ps1`, `install.ps1` as
   administrator). Installing it may make the Tolmachuk devices the Windows
   defaults: in Settings > System > Sound set your **real** microphone and
   speakers/headphones back as default, otherwise Tolmachuk records its own output.

4. Models (~4.7 GB, English <-> Russian). Use Git's bash, not `bash` from
   PowerShell (that can be WSL, which would put the models into the Linux home):

   ```powershell
   & "C:\Program Files\Git\bin\bash.exe" scripts/download-models.sh   # into %USERPROFILE%\.local\share\tolmachuk\models
   ```

5. Config and run. The default config path is `%APPDATA%\tolmachuk\config.toml`;
   `config/models.example.toml` works on Windows as is (the `name` of virtual
   devices is ignored there: there is one fixed mic and speaker).

   ```powershell
   mkdir $env:APPDATA\tolmachuk -Force; copy config\models.example.toml $env:APPDATA\tolmachuk\config.toml
   .\target\release\tolmachukd check
   .\target\release\tolmachukd bench --say "Привет! Как у тебя дела сегодня?"
   .\target\release\tolmachukd run             # stop with Ctrl+C or `tolmachukd stop`
   .\target\release\tolmachuk-gui              # settings, start/stop, live subtitles
   ```

6. In the call app (or Chrome for Meet) choose **Tolmachuk Virtual Microphone** as
   the microphone. Send the app's sound to **Tolmachuk Virtual Speaker**: Settings >
   System > Sound > Volume mixer, the app's output device (Windows remembers it).
   Speakers work too: Tolmachuk removes the translation it plays from your real
   microphone (echo cancellation, `[sessions.echo]`; `tolmachukd echo-test`
   shows how much it removes on your computer). Headphones still sound
   cleanest.

The daemon and the GUI talk over a named pipe, `\\.\pipe\tolmachuk-<user>`
(the Windows counterpart of the Unix socket).

## Architecture

```
            tolmachuk-gui (egui)          tolmachukd CLI
                  │  JSON lines over a local socket  │
                  ▼                                  ▼
 ┌──────────────────────── tolmachukd (daemon) ────────────────────────┐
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
| `crates/tolmachuk-core` | No audio-backend or model code. Engine traits (`AsrEngine`, `Translator`, `AstEngine`, `TtsEngine`, `S2sEngine`), audio I/O traits, resampler, energy VAD, session pipeline, config, events, control protocol, engine registry, stub engines, test signals. |
| `crates/tolmachuk-models` | Installs, verifies and removes the catalogue's packages (`config/model-catalog.toml`): HTTPS download with resume, SHA-256 checks, safe unpacking, atomic install; `tolmachukd models pin` fills in sizes and hashes. |
| `crates/tolmachuk-audio` | Audio endpoints: PipeWire virtual mic/speaker (Linux), physical devices via cpal (all OSes), WAV files, null. Real-time callbacks talk to the pipeline through lock-free ring buffers. |
| `crates/tolmachuk-llama` | On llama.cpp through the `llama-cpp-2` crate: `kind = "llama_ast"`, speech straight to translated text (Gemma 4), and the `kind = "llama"` translator. |
| `crates/tolmachuk-sherpa` | `sherpa_online` / `sherpa_offline` ASR and `sherpa_tts` TTS on sherpa-onnx (ONNX Runtime); `espeak-ng` phonemizer as a child process. |
| `crates/tolmachuk-ct2` | `kind = "ct2"` translator on CTranslate2 (quickmt, Opus-MT). |
| `crates/tolmachuk-aec` | Echo cancellation: WebRTC's AEC3 through the pure-Rust `sonora` crate (BSD-3-Clause), behind `tolmachuk_core::echo::EchoCanceller`. |
| `crates/tolmachuk-cloud` | `kind = "cloud"` client for the optional cloud backend (protocol only, no transport yet). |
| `apps/tolmachukd` | Daemon and CLI, including `tolmachukd bench` (latency of a session's engines on this computer) and the computer check: `tolmachukd sysinfo` (memory, GPU, disk, programs) and `tolmachukd selftest` (every enabled session on test speech, alone and all at once, then a verdict). |
| `crates/tolmachuk-client` | What the GUIs share, free of any toolkit: the link to the daemon (status, events, conversation lines), launching and restarting `tolmachukd`, the device list, `tolmachukd models … --json` runners, the simple app's `app.toml`, autostart at sign-in, fonts and writing direction per language. |
| `apps/tolmachuk` | The simple app (Slint, work in progress, see `docs/simple-app-plan.md`): setup (languages, directions, sound with a hint for the call app's devices and checks of Tolmachuk's devices, models, a computer check), start and stop with input level meters, the conversation (in either language, copy, save), settings, a close guard, an About page with licenses, a tray icon (Windows, macOS) and autostart (`--hidden` starts it in the tray), one app per user (a second start shows the first one's window), a model choice per slot, a models folder on another drive (passed to `tolmachukd` as `TOLMACHUK_MODELS_CHOSEN`). Texts in English, Ukrainian, Russian, Czech, Polish, German, French and Spanish (`apps/tolmachuk/translations/*/LC_MESSAGES/tolmachuk.po`; `TOLMACHUK_LANG=en|uk|ru|cs|pl|de|fr|es` overrides the choice). For a quick try without real models: `TOLMACHUK_CATALOG=config/dev-catalog/catalog.toml` (stub packages from local files) with a scratch `-c` config, `TOLMACHUK_MODELS` and `TOLMACHUK_SOCKET`. |
| `apps/tolmachuk-gui` | Settings window (eframe/egui, works on Linux, Windows, macOS). |

### Key design decisions

* **Daemon + thin GUI.** Audio and models live in `tolmachukd`; the GUI only
  edits the TOML config and talks to the daemon over a local socket
  (`$XDG_RUNTIME_DIR/tolmachuk.sock`; on Windows the named pipe
  `\\.\pipe\tolmachuk-<user>`; JSON lines, see `tolmachuk_core::control`).
  The daemon can run headless (autostart, systemd user unit, tray app later),
  and the GUI toolkit can be swapped without touching the engine.
* **Engines behind traits, picked by `kind` in config.** The `Registry` maps
  `role + kind` to a factory. A build registers `stub`, `llama`, `cloud`
  and the others its cargo features turn on. A new engine is a new crate that
  registers its kind; the core does not change.
* **Cascade and direct S2S side by side.** A session uses either
  `asr + mt + tts` or one `s2s` engine. Any stage can be local or cloud.
* **Languages are checked, not guessed.** `tolmachuk_core::catalog` knows
  which languages each engine handles (a catalogue of known models, a
  CTranslate2 model's pair, "any" for LLMs, or `languages = [...]` in the
  engine section); `tolmachukd engines` lists them, `tolmachukd check` and the
  GUI warn about a session language an engine does not handle. The GUI
  picks languages from a searchable list, the ones the session's engines
  handle first, and sets both directions of a call at once ("I speak /
  They speak").
* **Streaming from the start.** ASR emits partial transcripts, MT streams
  tokens, TTS writes audio as it is synthesized. A translation goes to TTS in pieces
  while the rest is still being generated: at sentence ends, at commas, or
  after a few words (`[sessions.early_speech]`), since recognized speech
  rarely has punctuation. A long
  phrase ends at a breath-length pause (`split_after_ms`, `split_pause_ms`),
  so a speaker who barely pauses is translated in pieces of a few seconds.
  Partial results already go to the event stream (subtitles); latency is
  measured per stage
  (`asr_finalize`, `mt`, `ast_first`, `ast`, `tts_first_audio`, `processing`,
  `playback_wait`, `end_to_end`). `end_to_end` is the time until the translation is *heard*:
  on live outputs a phrase may wait behind earlier translated speech
  (`playback_wait`).
* **Keeping up.** A translation can take longer to say than the original
  (Russian is about 1.4x English), so during a monologue the queue of
  translated speech grows. Each session plans the speed over everything
  queued, including the expected rest of translations still being
  generated, so that each translation follows the original at the
  original's pace, one phrase behind: a monologue is spoken at one steady
  speed (translation length over original length), up to 4x, a reply
  after a pause at 1x. Speech is time-stretched without changing pitch
  (`stretch.rs`, WSOLA). The session `speed` works the same way; TTS engines always speak
  at their natural pace (their own speed controls stop helping near 2x).
  Skipping phrases far behind (subtitles only) is optional
  (`[sessions.catch_up]`). Audio a live input had to drop because the
  session fell behind is reported (`input lost N ms`).
* **Echo cancellation against what Tolmachuk plays.** A session that
  listens to a microphone while some session plays to speakers would
  translate Tolmachuk's own voice. The output device's callback copies every
  sample it plays (silence too) to an echo bus (`tolmachuk_core::echo`); the
  capture stage of a microphone session resamples it to 16 kHz and runs
  WebRTC's AEC3 (`tolmachuk-aec`, pure Rust) with that reference, then the
  VAD. The reference is taken in the callback, not where the pipeline
  writes, because a device buffer may hold seconds of speech ahead of what
  is heard. While Tolmachuk plays, a phrase must also be `guard_db` louder
  to start (more in the first seconds, while AEC3 learns the room). Only
  Tolmachuk's own sound is removed: the call's original played through
  speakers, or other programs, are not. On by default (`[sessions.echo]
  cancel`); `tolmachukd echo-test` measures it on a real computer.
* **Virtual devices are native PipeWire streams** (`media.class =
  Audio/Source` / `Audio/Sink`), not PulseAudio null-sink modules: they appear
  when the daemon starts and disappear when it stops, need no root and no
  config files, and work with both PipeWire and PulseAudio clients.
* **Model choice is config.** Model paths, prompts, threads, GPU offload are
  engine parameters in `config.toml`. Models whose license allows
  commercial use are preferred; a non-commercial one is acceptable when it
  is clearly the best (`docs/s2s-evaluation.md`).

### Configuration

See [config/tolmachuk.example.toml](config/tolmachuk.example.toml). In short:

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
output = { kind = "virtual_mic", name = "tolmachuk_mic" }
asr = "asr_main"
mt  = "mt_llama"
tts = "tts_main"
```

Endpoint kinds: `default`, `device` (by name), `virtual_mic`,
`virtual_speaker`, `wav_file`, `synthetic`, `null`. On macOS the virtual
ones take `device = "<loopback device name>"` (default "Tolmachuk Mic" /
"Tolmachuk Speaker", from our plug-in); Linux and Windows ignore it.

## What is real and what is stubbed

| part | state |
|------|-------|
| Pipeline, threading, graceful stop, events, latency | working, unit-tested |
| Energy VAD with adaptive noise floor, resampler | working, simple (to be replaced by Silero VAD) |
| Echo cancellation (`tolmachuk-aec`: WebRTC AEC3 in pure Rust, reference from the output device callback) | implemented; on a simulated room (80 ms, reflections, clock drift) it removes 34 dB and no phrase starts from the echo, speech over it still does; `tolmachukd echo-test` for real hardware; not yet tried in a live call |
| PipeWire virtual mic and speaker | working; checked on a headless PipeWire that the nodes appear with the right class |
| Physical devices (cpal; on Linux its PipeWire host, ALSA where PipeWire does not run) | working; on Linux a real microphone and a PipeWire sink picked by name were run live, and both directions at once with the real cascade models through the virtual devices |
| Config, validation, control socket, CLI | working |
| Settings GUI | working: sessions, engines, endpoints, VAD, start/stop daemon, live subtitles |
| llama.cpp translator | implemented (chat template or raw prompt, KV prefix reuse, history); builds and unit tests pass; not yet run on a real GGUF model |
| Speech to translated text (`llama_ast`: Gemma 4 E2B/E4B on llama.cpp) | implemented; run on real weights (Windows, Vulkan on Iris Xe), also in a session with early speech; on 96 sentences the same translation as `llama-server` for 85 (E2B) and 94 (E4B), and as fast (with `llama-cpp-2` from git, for a llama.cpp of December 2026); lazy loading, both directions on one model; 30 minutes of two-way conversation from files with real TTS (E2B, 5.5 GB); answers that recite the prompt (Gemma's answer to noise) are dropped; not yet in a live call; see docs/ast-plan.md |
| Streaming ASR (`sherpa_online`: Nemotron 3.5 ASR Streaming, Zipformer, ...) | implemented on sherpa-onnx; run on real weights (Nemotron 3.5, ru and en, macOS): real-time factor 0.07 on an M4 Pro; see docs/models.md |
| Utterance ASR (`sherpa_offline`: Parakeet TDT v3, Whisper, SenseVoice, ...) | implemented; same state |
| TTS (`sherpa_tts`: Kokoro, Piper via an `espeak-ng` process, Matcha, Kitten) | implemented, sentence-by-sentence streaming; Kokoro (en) and Piper irina (ru) run on real weights (macOS) |
| Translation (`ct2`: quickmt, Opus-MT on CTranslate2) | implemented, sentence-by-sentence partials; quickmt en↔ru run on real weights (macOS); ru→en invents words on one-word phrases (docs/models.md) |
| `tolmachukd bench` latency measurement | working: cascade and `ast` sessions (`--vad` cuts inputs as live); the `ast` path run on Gemma 4 E2B/E4B (Windows, Vulkan), see docs/ast-plan.md |
| Computer check (`tolmachukd sysinfo`, `tolmachukd selftest`, the app's *Check* step) | working: run on Gemma 4 E2B with Kokoro and Piper on the i5 (Windows, Vulkan): borderline with both directions at once; thresholds provisional, test speech synthesized until recordings exist (docs/simple-app-plan.md, Phase 8) |
| Audio routing help (driver check in `tolmachukd devices`, warnings and call-app help on the app's Sound step, input level meters) | working on Windows with the driver installed; the help texts are not yet tried in the call apps; macOS and Linux branches unit-tested only (docs/simple-app-plan.md, Phase 9) |
| Model downloader with checksums (`scripts/download-models.sh`) | working (checked against a local mirror); the Gemma 4 presets are pinned to a commit and SHA-256, checked against Hugging Face but not downloaded through the script |
| Cloud | config and protocol only |

To test engines with real models (after `scripts/download-models.sh`):

```sh
M=~/.local/share/tolmachuk/models
TOLMACHUK_TEST_GGUF=/path/model.gguf cargo test -p tolmachuk-llama translate_with_real_model -- --ignored
TOLMACHUK_TEST_AST_MODEL=gemma-4-E2B_q4_0-it.gguf TOLMACHUK_TEST_AST_MMPROJ=gemma-4-E2B-it-mmproj.gguf \
  TOLMACHUK_TEST_WAV=speech.wav TOLMACHUK_TEST_LANG=ru TOLMACHUK_TEST_GPU_LAYERS=99 \
  cargo test -p tolmachuk-llama real_ast_hears -- --ignored --nocapture
TOLMACHUK_TEST_CT2=$M/quickmt-en-ru cargo test -p tolmachuk-ct2 -- --ignored --nocapture
TOLMACHUK_TEST_ONLINE_ASR=$M/sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11 \
  TOLMACHUK_TEST_WAV=speech.wav TOLMACHUK_TEST_LANG=ru cargo test -p tolmachuk-sherpa online -- --ignored --nocapture
TOLMACHUK_TEST_PIPER=$M/vits-piper-ru_RU-irina-medium TOLMACHUK_TEST_PIPER_LANG=ru \
  cargo test -p tolmachuk-sherpa real_piper -- --ignored --nocapture
```

## Building

* Rust 1.91+ (`sonora`, the echo canceller, needs it; developed with 1.100).
* `tolmachuk-llama` builds llama.cpp from source: needs `cmake`, a C++ compiler
  and `libclang` (bindgen). First build takes a few minutes.
* `tolmachuk-ct2` builds CTranslate2 from source (cmake, C++17); the first
  build takes several minutes.
* `tolmachuk-sherpa` downloads prebuilt sherpa-onnx + ONNX Runtime libraries
  from the sherpa-onnx GitHub releases during the build and copies them next
  to the binary (found through an `$ORIGIN` run path; `@loader_path` on
  macOS). Offline builds: set `SHERPA_ONNX_LIB_DIR` to a directory with
  `libsherpa-onnx-c-api.so` and `libonnxruntime.so` (`.dylib` on macOS; for
  example from `pip install sherpa-onnx-core`).
  Ship those two libraries with the binary.
* Piper voices need the `espeak-ng` program at run time (GPL-3.0; Tolmachuk
  runs it as a separate process and does not link it).
* Features of `tolmachukd`: `llama`, `sherpa`, `ct2`, `cpal`, `pipewire`,
  `aec` (all default), `sherpa-static` (link sherpa-onnx statically instead
  of `sherpa`),
  `vulkan` (GPU offload for llama.cpp; see "GPU" in `docs/models.md`; on
  Windows build it with `scripts\build-vulkan.ps1`). Example:
  `cargo build --release -p tolmachukd --features vulkan`. Without features
  (`--no-default-features`) it builds with stubs and WAV files only, which is
  handy for CI and for other platforms before their audio backend exists.
* `cargo test --workspace` runs everything that needs no models or audio
  hardware.

## Next steps

1. Run the real-model engines on a desktop (`scripts/download-models.sh`,
   the ignored tests above, `tolmachukd bench`) and fix what real weights
   reveal; tune `hangover_ms`, beam size and threads from the numbers.
2. Start TTS on the MT partial (first sentence) instead of the whole
   translation, and translate committed ASR segments before the utterance
   ends, to cut the end-to-end delay further.
3. **Silero VAD** (ONNX) instead of the energy VAD. Echo cancellation is in
   (removes only Tolmachuk's own sound); try it in live calls and tune
   `guard_db` from `tolmachukd echo-test`.
4. GPU, vendor-neutral: llama.cpp through Vulkan works (see `docs/models.md`);
   sherpa-onnx with DirectML/CoreML still to build; measure on a mid-range GPU.
5. Windows (branch `feature/windows-vmic`, in progress): our own WaveRT driver
   in `drivers/windows/tolmachuk-vad` (from Microsoft's simpleaudiosample) adds
   "Tolmachuk Virtual Microphone" (`tolmachukd` feeds it over IOCTL) and "Tolmachuk
   Virtual Speaker" (the call app plays into it, `tolmachukd` records it with
   WASAPI loopback). Both tested with test tones, not yet on a live call. macOS: our own AudioServerPlugIn in
   `drivers/macos/tolmachuk-audio` ("Tolmachuk Mic", "Tolmachuk Speaker") runs in coreaudiod and carries
   translations both ways between `tolmachukd` sessions; not yet tried with a real call app.
6. The cloud transport; packaging (Flatpak,
   .deb, MSI); tray icon; autostart.

## Known limitations

* A session whose input ends by itself (a WAV file) still waits up to 30 s for
  audio buffered in a virtual mic nobody reads to play out. A stop
  (`tolmachukd stop`, Ctrl+C, the GUI) drops it and is immediate.

## Licensing

Copyright (C) 2026 Fedir Tsapana

Tolmachuk is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License as published by the Free Software
Foundation, either version 3 of the License, or (at your option) any later
version (`GPL-3.0-or-later`). It comes with no warranty. See
[LICENSE](LICENSE).

In short: anyone may use, change and share Tolmachuk, and whoever distributes a
changed version must give its source under the same license. Tolmachuk is free of
charge and lives on [donations](https://donatello.to/truefedex).

Not under the GPL:

* **The Windows audio driver**, `drivers/windows/tolmachuk-vad`, is based on a
  Microsoft sample and is under the Microsoft Public License
  ([LICENSE-MS-PL.txt](drivers/windows/tolmachuk-vad/LICENSE-MS-PL.txt)). It is a
  separate program: `tolmachukd` only talks to it through the system. Do not
  copy code between it and the rest of the project.
* **Models and voices** are downloaded separately, each under its own license
  ([docs/models.md](docs/models.md)). Some voices do not allow commercial use,
  and for some the license is not known.

Libraries keep their own licenses, listed on the app's About page. Slint is used
under its GPL-3.0 option.
