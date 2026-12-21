# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

Tolmachuk is an offline, real-time speech-to-speech translator (Rust workspace, prototype). A daemon (`tolmachukd`) captures audio, runs ASR → MT → TTS (or one direct S2S engine) and plays the result into an output; on Linux it creates PipeWire virtual devices (`tolmachuk_mic`, `tolmachuk_call`) that call apps can use. README.md has the full design notes and a "What is real and what is stubbed" table — check it before assuming an engine has been run on real weights.

## Commands

```sh
cargo build --release                        # full build (first build compiles llama.cpp and CTranslate2: slow)
cargo build -p tolmachukd --no-default-features   # stubs + WAV only: fast, no C++/PipeWire deps
cargo test --workspace                       # all tests that need no models or audio hardware
cargo test -p tolmachuk-core pipeline          # one crate / filter by test name
cargo run -p tolmachukd -- dry-run             # synthetic input -> stub engines -> dry-run-output.wav
cargo run -p tolmachukd -- dry-run --s2s       # same through the direct S2S path
cargo run -p tolmachukd -- dry-run --ast       # same through speech -> translated text (ast) + TTS
cargo run -p tolmachukd -- check -c <config>   # validate a config and show what would run
cargo run -p tolmachukd -- echo-test           # plays test speech to the speakers: how much echo cancellation removes
```

Other `tolmachukd` subcommands: `init`, `run`, `stop`, `status`, `devices`, `engines`, `translate`, `bench` (per-stage latency on this machine), `setup --mine ru --theirs en` (writes the config from the catalogue, `tolmachuk_core::setup`; keeps tuning on a rerun), `sysinfo` and `selftest` (the computer check: memory, GPU, disk, programs; then every enabled session measured alone and all at once, with a verdict from `tolmachuk_core::check`).

`tolmachukd models list | languages | recommend | download | verify | remove | import | pin` manages the model catalogue (`config/model-catalog.toml`). Packages install into the system's own folder (`~/Library/Application Support/tolmachuk/models` on macOS, `%LOCALAPPDATA%\tolmachuk\models` on Windows, `~/.local/share/tolmachuk/models` on Linux; `TOLMACHUK_MODELS` overrides it); the script's `~/.local/share/tolmachuk/models` is searched too.

Real-model tests are `#[ignore]` and gated on env vars pointing at model dirs (models fetched by `scripts/download-models.sh` into `~/.local/share/tolmachuk/models`, catalogue in `docs/models.md`):

```sh
TOLMACHUK_TEST_GGUF=/path/model.gguf cargo test -p tolmachuk-llama translate_with_real_model -- --ignored
TOLMACHUK_TEST_AST_MODEL=<model.gguf> TOLMACHUK_TEST_AST_MMPROJ=<mmproj.gguf> TOLMACHUK_TEST_WAV=speech.wav TOLMACHUK_TEST_LANG=ru TOLMACHUK_TEST_GPU_LAYERS=99 cargo test -p tolmachuk-llama real_ast -- --ignored --nocapture   # real_ast_two_sessions_at_once also needs TOLMACHUK_TEST_WAV2 (speech in TOLMACHUK_TEST_TARGET, default en)
TOLMACHUK_TEST_CT2=$M/quickmt-en-ru cargo test -p tolmachuk-ct2 -- --ignored --nocapture
TOLMACHUK_TEST_ONLINE_ASR=<dir> TOLMACHUK_TEST_WAV=speech.wav TOLMACHUK_TEST_LANG=ru cargo test -p tolmachuk-sherpa online -- --ignored --nocapture
TOLMACHUK_TEST_PIPER=<dir> TOLMACHUK_TEST_PIPER_LANG=ru cargo test -p tolmachuk-sherpa real_piper -- --ignored --nocapture
```

## Build notes

- System deps (Debian/Ubuntu): `build-essential cmake clang libclang-dev pkg-config libpipewire-0.3-dev libspa-0.2-dev libasound2-dev`; `espeak-ng` at run time for Piper voices (run as a child process, never linked — it is GPL).
- macOS (Apple Silicon; the main platform of the planned simple app): Xcode Command Line Tools + Homebrew `rustup cmake pkg-config espeak-ng`. rustup from Homebrew is keg-only: `export PATH="/opt/homebrew/opt/rustup/bin:$HOME/.cargo/bin:$PATH"`. llama.cpp builds with Metal on Apple by default (the `metal` feature of `tolmachuk-llama` is a no-op there). Virtual devices on macOS come from our audio plug-in (`drivers/macos/tolmachuk-audio`, see Architecture); without it only `default`/`device` endpoints work. Platform order: macOS, then Windows, then Linux. Scripts must run on macOS's bash 3.2 (no `declare -A`, no `${x,,}`).
- `tolmachuk-llama` takes `llama-cpp-2`/`llama-cpp-sys-2` from the llama-cpp-rs git repository, pinned to a commit (crates.io's 0.1.161 bundles a llama.cpp 13–23% slower with Gemma 4). The first fetch clones llama.cpp's whole history as a submodule, about 450 MB. `ast.rs` relies on `LlamaModel`'s layout: check it before moving the pin.
- `tolmachuk-sherpa` downloads prebuilt sherpa-onnx + ONNX Runtime during the build. Offline: set `SHERPA_ONNX_LIB_DIR` to a dir containing `libsherpa-onnx-c-api.so` and `libonnxruntime.so`. With the shared `sherpa` feature, `apps/tolmachukd/build.rs` adds an `$ORIGIN` rpath so the binary finds those libs beside itself.
- `tolmachukd` features: `llama`, `sherpa`, `ct2`, `cpal`, `pipewire`, `windows-vmic` (default; the last two are no-ops off their OS); `sherpa-static`, `vulkan` opt-in. GPU support must be vendor-neutral (Vulkan, DirectML, Metal/CoreML): no CUDA-only paths.

## Architecture

- **`tolmachuk-core`** holds everything platform- and runtime-independent: engine traits (`AsrEngine`/`AsrStream`, `Translator`/`TranslatorSession`, `AstEngine`/`AstSession`, `TtsEngine`/`TtsSession`, `S2sEngine`/`S2sStream` in `engine.rs`), audio endpoint traits + resampler, energy VAD, the session pipeline, TOML config, events, the control protocol, stub engines and test signals. It must not depend on any OS audio API or ML runtime.
- **Engines are picked by `kind` in config via `Registry`** (`registry.rs`, `role + kind` → factory). Each engine crate exposes `pub fn register(&mut Registry)`; `apps/tolmachukd/src/main.rs` calls them behind cargo features. Adding an engine = new crate (or module) implementing the traits + a `register` call there. This is the intended open-core seam (a closed crate can register more kinds).
- **Engines are `Send + Sync`, loaded once into an `EngineSet`** and shared by all sessions; each session opens its own per-stream state (llama context, recognizer state, etc.) through the `*Stream`/`*Session` traits.
- **Pipeline** (`pipeline.rs`, `spawn_session`): each stage (capture, then asr + mt + tts, ast + tts or s2s, then playback; the session's `chain()` picks which) is its own named thread connected by bounded crossbeam channels, plus a supervisor thread. Stages emit partial results and per-stage latency (`asr_finalize`, `mt`, `ast_first`, `ast`, `tts_first_audio`, `end_to_end`) as `Event`s. Audio real-time callbacks in `tolmachuk-audio` talk to the pipeline via lock-free ring buffers — never block in them.
- **Daemon + thin GUI**: `tolmachuk-gui` (eframe/egui) only edits the TOML config and talks to the daemon over a Unix socket (`$XDG_RUNTIME_DIR/tolmachuk.sock`) or, on Windows, a named pipe (`\\.\pipe\tolmachuk-<user>`), JSON lines, `tolmachuk_core::control`; it launches `tolmachukd` found next to its own executable. Keep audio/model logic out of the GUI. What the GUIs share (daemon link and launch, conversation, device list, `tolmachukd … --json` runners, `app.toml`) lives in `tolmachuk-client`, which must not depend on any GUI toolkit. The simple app is `apps/tolmachuk` (Slint): decisions in `src/flow.rs` and the conversation's display and text file in `src/transcript.rs` (plain Rust, tested), texts in `src/strings.rs` and `@tr` in `ui/app.slint`, translated in `translations/{uk,ru}/LC_MESSAGES/tolmachuk.po` (Slint's bundled translations serve the Rust texts too, through `src/i18n.rs`; a test fails when a text has no translation, so add one to both files with every new text; `TOLMACHUK_LANG=en|uk|ru` picks the language), libraries for the About page in `data/libraries.toml`. A models folder chosen in the app reaches `tolmachukd` as `TOLMACHUK_MODELS_CHOSEN` (the system folder is still searched; `TOLMACHUK_MODELS` overrides both). Autostart (`tolmachuk_client::autostart`) starts `tolmachuk --hidden`, in the tray. To try it without models or touching your own config and daemon: `TOLMACHUK_CATALOG=config/dev-catalog/catalog.toml TOLMACHUK_MODELS=<scratch> TOLMACHUK_SOCKET=<scratch pipe or socket> tolmachuk -c <scratch config>`; `TOLMACHUK_SHOT=<dir>` writes PNG snapshots of its screens and exits.
- **Windows**: the virtual mic is our own WaveRT driver in `drivers/windows/tolmachuk-vad` (C++/WDK, built with its `build.ps1`, VS 2022 + WDK 26100). `tolmachukd` feeds it over IOCTL on `\\.\TolmachukVAD` (`tolmachuk_ioctl.h` <-> `tolmachuk-audio/src/windows_vmic.rs`: change both together). The driver's "Tolmachuk Virtual Speaker" is the Windows `virtual_speaker`: `tolmachukd` records it with WASAPI loopback through cpal.
- **Echo cancellation** (`tolmachuk_core::echo`, `[sessions.echo]`): the cpal output callback of a `default`/`device` output copies every sample it plays to an `EchoBus` (never a virtual mic: that goes into the call); a session that listens to a microphone runs `CaptureChain` (16 kHz, `EchoCanceller`, a VAD guard while Tolmachuk plays). The canceller is WebRTC AEC3 from the pure-Rust `sonora` crate in `crates/tolmachuk-aec` (feature `aec` of `tolmachukd`); `tolmachukd echo-test` measures it on real hardware.
- **Virtual devices** are native PipeWire streams (`media.class = Audio/Source` / `Audio/Sink`) in `tolmachuk-audio/src/pipewire_virtual.rs`, not PulseAudio null-sink modules. On macOS they are loopback devices opened by name through cpal (endpoint `device`, default "Tolmachuk Mic"/"Tolmachuk Speaker"); one device must not serve both directions (`Config::validate`).
- **macOS**: those two devices come from our AudioServerPlugIn in `drivers/macos/tolmachuk-audio` (one C file, built with its `build.sh --test`, installed with `install.sh`, needs sudo). Write it from Apple's headers: never copy BlackHole (GPL) code. Device names are shared with `MACOS_VIRTUAL_*_DEVICE` in `tolmachuk-core/src/config.rs`: change both together.
- Endpoint kinds in config: `default`, `device`, `virtual_mic`, `virtual_speaker`, `wav_file`, `synthetic`, `null`. Example configs: `config/tolmachuk.example.toml` (stubs), `config/models.example.toml` (real models), `config/dry-run.toml`.
- `tolmachuk-cloud` is protocol/config only — no transport yet.
- **Model catalogue** (`config/model-catalog.toml`, compiled in; `tolmachuk_core::models`): packages pinned to exact sizes and SHA-256, the recommender (languages → package set), and the JSON types `tolmachukd models` prints. `tolmachuk-models` downloads, verifies, installs and removes them (resume, atomic rename, `.tolmachuk-package` marker). After changing a package's URL run `tolmachukd models pin <id>`; every package id needs a row in `docs/models.md` (a test checks).
- Which languages an engine handles is decided in `tolmachuk-core/src/catalog.rs` from its config alone (known model names, a ct2 pair, `languages = [...]`), so the GUI can use it without loading models. A newly supported model family goes into that catalogue, and into `docs/models.md`.

## Conventions

- Model choice, in order: it installs with nothing extra for the user (llama.cpp, ONNX Runtime or Rust in `tolmachukd`; no Python, no CUDA), it runs on an ordinary laptop (i5-1335U, 16 GB), and it translates well. Prefer licenses that allow commercial use, but a non-commercial model is acceptable when it is clearly the best: the product can become non-commercial (donations). Say which it is when suggesting one. See `docs/s2s-evaluation.md`.
- Licensing of the project itself is undecided (open core planned), so don't add license headers/fields.
