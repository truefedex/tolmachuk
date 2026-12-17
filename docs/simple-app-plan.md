# Simple app: work plan

Status: proposal, 2026-12-16. None of this is built yet.

Today Tolmach is set up by hand. Engines, sessions, endpoints and model paths
live in a TOML file. Users edit that file directly or through `tolmach-gui`,
which mirrors it field by field. This plan adds a second app for people who
just want to talk to someone in another language:

- They pick two languages.
- The app chooses tested models and shows what they are and how big they are.
- It downloads them and checks that the computer is fast enough.
- It writes the config, runs the daemon and shows the conversation as text.

`tolmach-gui` stays as the advanced editor for development and testing.

Platforms, in order of priority:

1. macOS, the main platform;
2. Windows;
3. Linux, supported but not a priority.

Where a phase differs by platform, it does macOS first. The new app is built
with Slint (section 6).

Sizes of the phases below: S = days, M = one to two weeks, L = several weeks.

Decided on 2026-12-17 ([`s2s-evaluation.md`](s2s-evaluation.md), section 5):
the daemon moves from the cascade (ASR → MT → TTS) to one model that turns
speech into translated text (`ast`), plus our TTS. The cascade goes.
[`ast-plan.md`](ast-plan.md) plans that work, and the catalogue starts with
those packages.

## 1. What the user sees

### First run

A short setup with Back and Next buttons. Every choice can be changed later in
Settings.

1. **Languages.** "I speak [Russian ▾]", "They speak [English ▾]".
   - The lists show only languages with a tested model set.
   - The second list shows only partners of the first.
   - An unsupported combination cannot be picked. The list says what exists
     ("For Russian: English, Ukrainian").
2. **What to translate.** *Both ways* (default), *Only what I say* (direct)
   or *Only what they say* (reverse).
3. **Where the sound goes.** Each enabled direction has *Listen to* and
   *Speak to*, with defaults and help:
   - **What I say.** Listen to *my microphone* (the system default or a
     chosen device). Speak to *the call* (Tolmach virtual microphone), or to
     *my speakers* in person.
   - **What they say.** Listen to *the call* (Tolmach virtual speaker) or a
     microphone. Speak to *my headphones* (the system default or a chosen
     device).
   - **Help text** for each operating system and call app (Zoom, Teams,
     Meet in a browser, Discord, Telegram): what to choose there and where
     that setting is.
   - **Warnings.** Use headphones, because there is no echo suppression.
     - On macOS: the microphone permission is not granted, or the Tolmach
       audio device is not installed.
     - On Windows: the Tolmach driver is missing, or a Tolmach device is the
       Windows default.
4. **Models.** "Tolmach needs these models (4.8 GB). They stay on this
   computer."
   - A table lists for each model: what it does (speech translation or
     voice), its name, languages, size, license (with a link) and source
     (with a link).
   - Free disk space is shown under the table.
   - *Download* starts the download. A progress view shows each model and
     the total, with speed, time left and *Cancel*. A cancelled download
     resumes next time.
5. **Computer check.** Takes about half a minute and gives the result in
   plain words:
   - "Fast enough: you hear the translation about 2 s after the speaker
     stops."
   - "Borderline: …"
   - "Too slow: try translating one direction only."

   It can be skipped and run again from Settings.
6. **Ready.** *Start translation*.

### Main window

- **Start and Stop.** One large button, with a state line under it: Stopped,
  Loading models…, Translating, or Failed (the reason and what to do).
- **Conversation** tab. It opens automatically on Start.
- **Settings** tab, one page:
  - the setup choices: languages, directions and devices;
  - *Check this computer again*;
  - *Models and storage*: installed models with their sizes; unused ones can
    be deleted;
  - *Advanced settings…*: opens `tolmach-gui` on the same config, with a note
    about which settings the app manages.
- **About**: the version, licenses of the installed models (CC-BY requires
  attribution) and the libraries used.

To change a setting while translating, click *Apply*. Translation restarts
(models reload in a few seconds) and the conversation stays.

### Conversation

- **One line per phrase**, with the time and a label and color for who spoke:
  *Me* or *Them*. (The request suggested "us"/"them"; the wording is still
  open.)
- **Language switch.** Lines are in my language by default: my lines show
  what I said (as recognized), their lines show the translation. *Show in:
  My language | Their language* flips every line: my lines then show the
  translation, theirs the original.
- **A phrase appears when the speaker stops.** Its source text comes first,
  then the translation as it is generated, greyed until it is final. There
  is no live text while the person still speaks: that would need a
  streaming ASR beside the model, and none is kept (`ast-plan.md`).
- **Unspoken phrases** are marked. A phrase was not spoken when translation
  fell too far behind.
- **Scrolling** follows the newest line unless the user scrolls up. *Jump to
  latest* goes back down.
- **Copy and save.** Text can be selected and copied. *Copy all* copies the
  whole conversation. *Save…* writes a UTF-8 `.txt` file (`[14:03:12] Me:
  …`), optionally in both languages. *Clear* empties the view.
- **Privacy.** Nothing is written to disk unless the user saves.

### Closing the window while translating

The window does not close straight away. It asks: "Translation is still
running in the background and uses about 4 GB of memory and some processor
time." The choices are:

- *Stop translation and close*;
- *Keep running*: the window closes and translation goes on. The next time
  the app opens, it finds the running daemon and shows its conversation;
- *Cancel*.

The app asks the same while a download runs ("it will resume next time").
On macOS the question also comes on *Quit* (⌘Q), not only when the window
closes.

### What stays hidden

These are never shown:

- engines, sessions, engine kinds and model paths;
- VAD, catch-up, early speech, speed, voice and threads;
- sample rate, log level and the control socket;
- the WAV, synthetic and null endpoints.

All of them stay in the config, with defaults from the model catalogue, and
`tolmach-gui` still edits them.

## 2. Today and the gaps

| need | today | gap |
|---|---|---|
| Suggest models from languages | `catalog.rs` gets the languages of an engine already in the config, from its model name | No list of installable packages, no recommender |
| Download with size, license, source and progress | `scripts/download-models.sh`: bash with curl, tar, bzip2 and sha256sum (Git bash on Windows). Sizes are estimates, missing for en-uk/uk-en. The first SHA-256 seen from `resolve/main` is trusted. It uses a Linux-style folder on Windows | Rust downloader with pinned sizes, SHA-256 and Hugging Face revisions, progress, cancel and resume |
| No config files | `Config` load/save; `tolmach-gui` edits every field | A generator from app settings to config |
| Start and see it working | The GUI starts `tolmachd -c … run` with stdout discarded. The control socket opens only after every engine is loaded and every device opened. A startup error ends the process and its message is lost | Control socket first, a loading/failed state, readable errors, a log file |
| Conversation feed | The GUI keeps the last 500 events, the daemon 2000, and partial results fill both. `at_ms` counts from session start. In S2S mode `Translation.source` is empty | Utterance ids, wall-clock time, a store of final lines in the daemon with its own request |
| Me/Them labels | `langs::direction()` guesses from the input endpoint kind | `direction` on sessions and in the daemon status |
| Hardware check | `tolmachd bench` measures one ASR→MT→TTS or `ast`→TTS session. It needs `--wav`, or `--say` with a TTS that speaks the source language, and there is none when only one direction is set up | `tolmachd selftest --json`: all sessions, bundled inputs, a verdict |
| Close notice | none | Close guard: Slint's `Window::on_close_requested` can keep the window open (tried in the spike) |
| macOS, the main platform | The workspace builds and its tests pass on Apple Silicon (2026-12-16). The default models (Nemotron, quickmt, Kokoro, Piper) run there on the CPU: 0.8–1.1 s end to end on an M4 Pro, 2.6 GB for both sessions (`docs/models.md`). CoreML works but did not help them. llama.cpp runs TranslateGemma on Metal (0.4 s a sentence). `virtual_mic` / `virtual_speaker` use any loopback device by name, by default "Tolmach Mic" / "Tolmach Speaker" of our audio plug-in (`drivers/macos/tolmach-audio`; runs in coreaudiod and carries translations both ways between `tolmachd` sessions, not yet tried with a real call app) | The macOS items under "Prerequisites outside the GUI" (end of section 4): a Metal build, an audio plug-in, signing, notarization and permissions |
| Text in any language | `tolmach-gui` (egui 0.38) has no bidi and bundles Latin, Cyrillic and Greek fonts only | The simple app uses Slint, which reorders right-to-left text and falls back to system fonts. Han text needs a font chosen by language, and right-to-left lines need right alignment set by the app (section 6, toolkit spike) |

The README table "What is real and what is stubbed" is out of date. It says
the real engines have not run. Later commits measured TranslateGemma on
Vulkan and a 5-minute talk with both sessions. Update the table when the
first packages are marked as tested.

## 3. Architecture

```
apps/tolmach           NEW  the simple app (binary `tolmach`), Slint
apps/tolmach-gui            the advanced editor; same purpose as today
crates/tolmach-client  NEW  toolkit-free code both apps share: daemon link and
                            launch, device list, models/selftest runners,
                            conversation store, app settings
crates/tolmach-models  NEW  download, verify, unpack, install, remove
                            (HTTP, tar/bzip2, SHA-256)
crates/tolmach-core         + models.rs: catalogue schema, queries, recommender
                            + setup.rs: app settings → Config
                            + additions to control.rs and event.rs
apps/tolmachd               + `models`, `setup`, `selftest`, `sysinfo` commands,
                              startup states, log file
config/model-catalog.toml NEW  the model catalogue, compiled into tolmach-core
```

The rule from today stays: the GUIs hold no audio or model code. Anything
that touches models, the network or audio runs in `tolmachd`, either as the
daemon or as a short CLI call with `--json` output, as `tolmachd devices
--json` already does.

Files. Folders come from the `dirs` crate:

| file | where | written by |
|---|---|---|
| `app.toml`: app settings (languages, directions, devices, chosen packages) | config folder (`~/Library/Application Support/tolmach`, `%APPDATA%\tolmach`, `~/.config/tolmach`) | the simple app |
| `config.toml`: the daemon config | same folder (today's default path) | the generator, which keeps what it does not own: hand edits and `tolmach-gui` changes |
| models | local data folder (`~/Library/Application Support/tolmach/models`, `%LOCALAPPDATA%\tolmach\models`, `~/.local/share/tolmach/models`); `TOLMACH_MODELS` overrides | `tolmachd models` |
| `tolmachd.log`, last computer check result, window state | local data folder | the daemon, the app |

```
app.toml ── setup::generate(settings, catalogue, previous config) ──► config.toml ──► tolmachd run
                                                                                         │
simple app ── tolmachd models … --json   (list, download progress, remove)               │
           ── tolmachd selftest --json   (computer check)                                 │
           ── tolmachd devices --json                                                     │
           ◄────────── control socket: status and phase, transcript, events, shutdown ────┘
```

## 4. Phases

Each phase ends with something that can be tested on its own, mostly without
models.

### Phase 1. Model catalogue and recommender (core), M

The list of supported, tested models becomes data. It is the one place that
says what can be installed and which languages each model handles.

`config/model-catalog.toml` is compiled into `tolmach-core` with
`include_str!`, like the example config. It has one `[[package]]` per
installable model:

```toml
[[package]]
id = "ast-gemma-4-e2b"
name = "Gemma 4 E2B (speech → translated text)"
role = "ast"
kind = "llama_ast"
languages = ["en", "ru", "uk"]     # … every language it is tested on
license = "Apache-2.0"
license_url = "https://…"
attribution = "…"                  # for the Licenses page; required for CC-BY
source_url = "https://huggingface.co/…"
tested = true                      # the simple app offers tested packages only
ram_mb = 0                         # resident memory while running, measured
needs = []                         # programs that must exist, e.g. ["espeak-ng"] for Piper
install_dir = "gemma-4-e2b"

[[package.files]]
url = "https://huggingface.co/…/resolve/<commit>/gemma-4-E2B_q4_0-it.gguf"
size = 0                           # exact bytes
sha256 = "…"
# unpack = "tar.bz2"               # for archives, such as the sherpa-onnx TTS voices

[[package.files]]
url = "https://huggingface.co/…/resolve/<commit>/gemma-4-E2B-it-mmproj.gguf"
size = 0
sha256 = "…"

# [package.contents]               # for archives: unpacked files and their SHA-256, written by `models pin`

[package.engine]                   # engine section template; {dir} = install folder
model = "{dir}/gemma-4-E2B_q4_0-it.gguf"
mmproj = "{dir}/gemma-4-E2B-it-mmproj.gguf"
lazy = true
```

The catalogue:

- Pins Hugging Face URLs to a commit (`resolve/<commit>/…`), not `main`.
- Pins two kinds of SHA-256. Downloads are checked against the archive's or
  file's hash. The unpacked files are checked against `contents`, because
  archives are deleted after unpacking: `download-models.sh` already does
  this, and so will the installer.
- Keeps the folder names the script uses in `install_dir`, so models that
  `download-models.sh` already fetched are recognized once their files match
  `contents`.
- Starts with these packages:
  - Gemma 4 E2B and E4B (`ast`, Apache-2.0);
  - Kokoro, and Piper for ru and uk (TTS);
  - Canary-1B-v2 (`ast`, CC-BY-4.0) later, once its runtime is settled
    (`ast-plan.md`, A7).
- The ASR and MT models that `download-models.sh` fetches today (Nemotron,
  Parakeet, quickmt, TranslateGemma) are not in it: they go with the
  cascade.

`tolmach_core::models`:

- parses the catalogue and looks packages up, e.g. `packages_for(role,
  lang)`;
- lists the languages the simple app can offer: `my_languages()` and
  `partners(mine, directions)`;
- `recommend(mine, theirs, directions) -> Result<ModelSet, Unsupported>`:
  - For each direction it picks the cheapest tested chain: one `s2s`
    package, or an `ast` package (speech → translated text) and a TTS for
    the target language. `role` is one of `ast`, `tts` and `s2s`
    (`ast-plan.md`).
  - One `ast` package that serves both directions is preferred.
  - It chooses between a larger and a smaller `ast` model (Gemma 4 E4B or
    E2B) from the computer check, when there is one.
  - It uses tested packages only, and prefers the fewest and smallest
    downloads.
  - It returns the total size, the RAM estimate and the programs needed.
  - `Unsupported` says what is missing ("no tested translation Russian →
    Japanese").

`catalog.rs` takes language sets from the catalogue. An engine with
`package = "<id>"` gets that package's languages. The model-name table stays
as the fallback for hand-written configs (or is built from the catalogue).

A maintainer tool fills in sizes and checksums. `tolmachd models pin`
downloads each file once and writes its size and SHA-256, unpacks archives,
and writes `contents`.

A package is marked `tested = true` only once all of this is done:

- its license is checked;
- its files are pinned;
- `tolmachd selftest` has passed on the reference laptop (i5-1335U, Iris Xe);
- it has been used in a live call for each of its language pairs;
- its entry in `docs/models.md` is written.

Tests (no models):

- The catalogue parses and ids are unique. Every tested package has a size,
  SHA-256, license and source.
- For every package, the engine section built from its template gives
  `engine_languages` equal to its declared languages. This keeps
  `catalog.rs` and the catalogue in agreement.
- Recommender:
  - en↔ru gives one `ast` package and 2 TTS.
  - "Only what I say" drops the other direction's TTS.
  - An unsupported pair returns `Unsupported`.
  - The partner lists are right.
- The table in `docs/models.md` lists the same packages, or is generated from
  the catalogue.

### Phase 2. Model manager, M/L

`crates/tolmach-models`, and these `tolmachd` commands:

```
tolmachd models list [--json]            catalogue, what is installed, sizes
tolmachd models download ID… [--json]    progress as JSON lines
tolmachd models verify ID…               check the installed files against `contents` (repair)
tolmachd models remove ID…
tolmachd models import PATH              install from a folder or archive copied by hand (offline computers)
```

Downloading:

- HTTPS only (rustls; `ureq` is already in the lock file). It honors the
  system proxy, retries, and resumes through a `.part` file and HTTP `Range`.
- Before downloading it checks that free space covers the download plus the
  unpacked size. If not, it stops with a clear error.

Installing:

- Each file is checked against its pinned SHA-256.
- Archives are unpacked into a temporary folder next to the target. An entry
  that would land outside that folder (an absolute path, `..`, a link) makes
  the whole archive fail.
- The folder is then renamed into place, so a package is either installed or
  absent, never half there. A small `.tolmach-package` file records its id
  and version.

Control and output:

- **Cancel.** The GUI kills the child process. The `.part` file stays for the
  next run. A lock file allows one download at a time.
- **Mirrors.** The `TOLMACH_SHERPA_BASE` and `TOLMACH_HF_BASE` overrides stay,
  so tests can point at a local server.
- **JSON progress lines**, e.g.
  `{"event":"progress","package":"…","file":"…","done":123,"total":456}`,
  then `installed` or `error` with a message.

The script and the old folder:

- `download-models.sh` becomes a thin wrapper around `tolmachd models
  download`, or goes away; the README and docs follow.
- On macOS and Windows the default folder moves from today's
  `~/.local/share/tolmach/models` to the system's own place:
  `~/Library/Application Support/tolmach/models` on macOS,
  `%LOCALAPPDATA%\tolmach\models` on Windows. `list` also looks in the old
  folder and offers to move what it finds.

Tests (no network). A local HTTP server inside the test (std `TcpListener`
is enough) serves tiny files and a tiny tar.bz2. They cover:

- progress and success;
- a wrong checksum;
- resuming after a broken connection;
- a malicious archive, refused;
- too little disk space (injected);
- cancel, which leaves the `.part` file.

### Phase 3. Settings → config generator, M

`tolmach_core::setup`:

```rust
pub struct AppSettings {
    pub my_language: Lang,
    pub their_language: Lang,
    pub directions: Directions,       // Both | MineOnly | TheirsOnly
    pub outgoing: Route,              // listen: Endpoint, speak: Endpoint
    pub incoming: Route,
    pub packages: Option<ModelSet>,   // None = the recommended set
}

pub fn generate(s: &AppSettings, cat: &Catalogue, models_dir: &Path, previous: Option<&Config>) -> Result<Config>;
/// None: the config is not one the generator can represent.
pub fn read_back(cfg: &Config, cat: &Catalogue) -> Option<AppSettings>;
```

What it writes:

- One session per chosen direction: `me-to-them`, `them-to-me`, or both. An
  unused direction gets no session and no engines. `Config::validate()`
  checks every session, enabled or not, and that direction's models may not
  be downloaded, so a disabled session pointing at missing engines would fail
  validation. Its devices stay in `app.toml`. Turning a direction off and on
  again resets that direction's hidden tuning to the defaults.
- Engines built from the package templates, with absolute paths (no `~`:
  `expand_tilde` only handles a leading `~/`) and `package = "<id>"`.
- Thread counts from the number of CPU cores, shared among the engines that
  run at the same time.

What it owns, and what it keeps:

- It owns which sessions exist, their names, languages, endpoints and engine
  references, and the engines it creates.
- It keeps everything else from `previous`: VAD, catch-up, early speech,
  speed, voice, extra engine parameters such as `threads`, and `[general]`.
  Tuning done in `tolmach-gui` therefore survives a change of language.

Other changes:

- `SessionConfig` gets an optional `direction = "outgoing" | "incoming"`, so
  clients label lines without guessing. `langs::direction()` becomes the
  fallback.
- `tolmachd setup --mine ru --theirs en [--only mine|theirs] [--print]`
  writes the config with the same function. It gives a CLI path to a working
  setup and a way to try the generator by hand.

Hand edits:

- The app records the SHA-256 of the config it wrote in `app.toml`. If the
  file has changed since, the app says so and offers *Keep my changes* (it
  then edits only what it owns) or *Reset*.
- If `read_back` fails, for example on a hand-written config with three
  sessions, Settings becomes read-only and says "Customized in Advanced
  settings". *Reset to automatic setup* keeps the old file as
  `config.toml.bak`. Start, Stop and the conversation still work.

Tests (no models):

- Generated configs pass `validate()` and have no `language_problems` for
  every tested pair and every choice of directions.
- Generating twice gives the same config.
- Tuning is kept across a change of language.
- `read_back(generate(s)) == s`, except for the devices of an unused
  direction, which only `app.toml` keeps. `read_back` takes the directions
  from the sessions that exist. A foreign config gives `None`.

### Phase 4. Daemon and protocol for a friendly client, M

All changes are additions with `serde(default)`, so existing clients keep
working.

1. **Visible startup, quick stop.**
   - The control socket starts first, then the engines load, then the devices
     open.
   - `Status.phase` is one of:
     - `starting { step }`, e.g. "Loading the translation model (Gemma 4
       E2B)";
     - `running`;
     - `stopping`;
     - `failed { error, hint }`.
   - After a fatal startup error the daemon keeps answering `failed` for a
     short time (e.g. 30 s), then exits.
   - Common failures get a `hint` the app can show as it is:
     - model files missing (go to Models);
     - `espeak-ng` not found;
     - microphone permission denied (macOS: System Settings › Privacy &
       Security › Microphone);
     - Tolmach audio device missing (the macOS plug-in or the Windows
       driver);
     - device not found or busy;
     - out of memory.
   - `tolmachd run --log-file PATH`, rotated by size. The app always passes
     it, so nothing is lost when stderr goes nowhere.
   - The log file never contains what was said. `print_event` (heard and
     translated text) keeps writing to stdout only, and text-bearing
     `tracing` lines, such as the one in `mt_stage` (later in the `ast`
     stage), stay at debug level.
     The app runs the daemon at info level.
   - **Stop is immediate.** Today stopping waits up to 30 s for buffered
     virtual-mic audio to play out when nothing reads it (README, Known
     limitations), and that is the normal case after a call ends. A stop
     the user asks for drops queued output; draining stays for file inputs
     and `dry-run`. Stop, *Apply* and *Stop translation and close* rely on
     this.
2. **Conversation data.**
   - `Event.time_ms` (wall clock) next to `at_ms`.
   - `utterance: u64` on `Transcript`, `Translation`, `Speaking` and
     `Skipped`. Partials, the final line and its translation are tied by
     this id, not by order.
   - In the S2S path, `Translation.source` gets the final transcript of the
     same utterance, as the `ast` stage already does (`ast-plan.md`, A2).
   - The daemon keeps a store of final lines, separate from the 2000-event
     ring, capped at about 20 000 lines. Each line is `Line { seq, session,
     direction, utterance, time_ms, source_lang, target_lang, source,
     translation, spoken }`, served by `Request::Transcript { since }`. An
     app that is reopened gets the whole conversation.
3. **Session details.** `SessionStatus` gains `direction`, `source_lang` and
   `target_lang`.
4. **Resource use.** `Status.resources` reports the daemon's memory (RSS) and
   CPU through `sysinfo`. The close question and a small indicator use it.
5. **Input levels.** The recent peak per session (dBFS) in `SessionStatus`,
   for "we hear you" meters. This can wait until Phase 9.

Tests (stub engines):

- A control-server test goes through every phase, including `failed`
  (caused by a bogus engine kind).
- Events in the old JSON shape still parse.
- The line store fills correctly in a dry run.
- S2S lines have a source.

### Phase 5. Shared client crate, S/M

- Move `DaemonLink`, `background_command` and `daemon_executable`
  (`daemon.rs`) and `DeviceCatalog` (`devices.rs`) out of `tolmach-gui` into
  `crates/tolmach-client`. `tolmach-gui` uses them and behaves as before.
- Add to the client:
  - `launch` with `--log-file` and the app's config;
  - `restart`: shut down, wait until the old daemon has exited and its
    socket or pipe stops answering, then launch. A second daemon is refused
    while the first still holds the pipe (`FILE_FLAG_FIRST_PIPE_INSTANCE`)
    or answers on the socket;
  - reading the new `phase`;
  - `Conversation`: merges `Transcript` responses and partial events into
    lines. It keeps lines across daemon restarts within one app run and
    detects a new daemon by its pid;
  - `ModelsRunner` and `SelftestRunner`: spawn `tolmachd … --json`, parse its
    lines, cancel;
  - loading and saving `AppSettings`;
  - `text`: for each language, the font family to ask for (Chinese,
    Japanese and Korean need their own, per OS) and its direction. The
    simple app needs both (Phase 7).
- The crate stays free of any toolkit. Each app keeps its own UI helpers:
  egui ones in `tolmach-gui`, Slint ones in `tolmach`.
- `tolmach-gui`:
  - shows the new phase and errors;
  - shows a banner when the config is managed by the app: "Languages, models
    and devices are set in Tolmach; other changes here are kept."

Tests:

- The conversation builder, fed recorded event sequences: `ast` and S2S,
  partials replaced, events arriving out of order, a daemon restart.
- Parsing of the JSON progress lines.

### Phase 6. The simple app: setup, start and stop, close guard, L

`apps/tolmach`, binary `tolmach`, built on Slint (see Decisions). It starts
the `tolmachd` found next to its own executable.

First step: build and run the `spikes/slint` prototype on a Mac (Apple
Silicon). It builds there, and its snapshots (`SPIKE_SHOT`) show the Text test
page correct with the macOS font names (Phase 7). Still to check in a real
window:
- the default renderer (femtovg on OpenGL, which Apple has deprecated) draws
  sharply on Retina screens. If not, try Slint's Skia renderer on Metal;
- closing the window *and* Quit (⌘Q, the app menu) both reach the close
  guard. winit's default Quit may end the app without asking;
- the app menu and a native menu bar (Slint's `MenuBar`) look right;
- `rfd` opens the native save panel.

The same check on Linux (fontconfig, Wayland and X11, the portal dialog)
comes later, before Linux packages.

On launch:

- No `app.toml` → setup.
- A daemon already running → attach to it and show it. If it runs another
  config (`Status.config_path`, e.g. one started from `tolmach-gui` or the
  CLI), say so and offer to restart it with the app's settings.
- A config from an earlier hand setup → the choice described in Phase 3.

Setup steps are the ones in section 1. They use:

- `models::my_languages`, `partners` and `recommend`;
- `tolmachd devices --json`;
- `tolmachd models list` and `download --json`;
- the static check (Phase 8a), before the download.

Main window:

- Start and Stop, with the phase text, and errors with their hints.
- The Settings page, with *Apply* (restarts translation if it is running).
- Models and storage.
- *Advanced settings…*, which launches `tolmach-gui -c <config>`.

Close guard:

```rust
ui.window().on_close_requested(move || {
    let ui = weak.unwrap();
    if ui.get_translating() && !ui.get_closing() {
        ui.set_ask_close(true); // shows the modal
        slint::CloseRequestResponse::KeepWindowShown
    } else {
        slint::CloseRequestResponse::HideWindow
    }
});
```

The modal offers *Stop translation and close*, *Keep running* and *Cancel*,
plus "Don't ask again". The choice is stored in `app.toml`. The same guard
covers a download in progress. The spike's version of this works (tried on
Windows). On macOS it must also catch Quit (see the first step).

Also in this phase:

- Every user-facing string is kept in one place, ready for translation
  (Phase 10).
- A dev catalogue for testing the whole flow offline. `TOLMACH_CATALOG=path`
  loads a catalogue whose packages are `stub` engines with tiny files from a
  local folder. Setup, download, check, start and conversation then run in
  seconds.

Tests:

- App-state logic in plain Rust: which step comes next, what *Apply* does.
- Optionally, snapshots of the setup steps with `Window::take_snapshot`, as
  the spike's `SPIKE_SHOT` mode takes them.

### Phase 7. Conversation view, M

Lines and display:

- Lines come from `tolmach-client::Conversation`. Each has a label and color
  for its direction, the time, and the text in the chosen language.
- The *My language* / *Their language* switch.
- The line being spoken is greyed.
- Phrases that were not spoken are marked.
- While one of my lines waits for its translation, "their language" view
  shows the original, greyed.

Scrolling: a `ListView`, which creates only the rows on screen. In the spike,
5,000 lines cost about 1% of one core while translating. It sticks to the
bottom while the user is at the bottom (`changed content-height` in the
spike), and there is a *Jump to latest* button.

Copy and save:

- Each line is a read-only `TextInput`: part of a line can be selected and
  copied. A selection cannot span lines in Slint; for that there is *Copy
  all* and *Save…*. A control that selects across lines is not planned.
- *Copy all* through the clipboard (`arboard`, as in the spike).
- *Save…* through `rfd`: the native save panel on macOS and dialog on
  Windows, the portal or GTK on Linux. The file is UTF-8, its default name
  is `Tolmach 2026-12-16 14-03.txt`, and both languages are optional.
- *Clear*, after a confirmation.

The view opens on Start.

Fonts and direction. Slint 1.19 lays out text with parley and finds system
fonts with fontique. In the spike this covered Cyrillic, Greek, Georgian,
Korean, Japanese, Hindi and Thai with nothing added. Two things need the
line's language (`source_lang` / `target_lang`, through `tolmach-client::text`):

- **Han characters.** With the default fallback, two characters of a Chinese
  sentence were missing (们, 见): the fallback font had no simplified forms.
  Setting `font-family` by language fixed it. Fonts by platform:
  - macOS: "PingFang SC" for Chinese, "Hiragino Sans" for Japanese, "Apple
    SD Gothic Neo" for Korean. Tried in the spike's snapshots. On macOS the
    default fallback already had every Chinese character; the font is still
    chosen by language so that Han text in Japanese gets a Japanese face.
  - Windows: "Microsoft YaHei UI", "Yu Gothic UI" and "Malgun Gothic". Tried.
  - Linux: Noto CJK through fontconfig, later.
- **Right-to-left lines.** Arabic, Hebrew and Persian were shaped and
  ordered correctly, but left-aligned. `horizontal-alignment: start` did not
  help in 1.19: it does not follow the text's own direction. The app sets
  `right` for right-to-left languages, which worked.

Each language goes into the simple app only after the spike's Text test page
shows it correctly on macOS and Windows (and on Linux before Linux packages).

Tests:

- Line formatting and the saved file format.
- The language switch: my line shows source or translation, their line shows
  translation or source.

### Phase 8. Computer check, M

**a) Static, before download.** `tolmachd sysinfo --json`, or `sysinfo` in
`tolmach-client`, reports:

- RAM, total and free;
- CPU cores and model;
- free disk space in the models folder;
- the GPU:
  - on macOS, the Apple Silicon chip (Metal), whose memory is shared with the
    CPU;
  - on Windows and Linux, whether a GPU with Vulkan is present.

These are compared with the model set's `ram_mb` and size. Too little disk
space blocks the download; too little RAM gives a warning.

The check also looks for the programs the packages list in `needs`, such as
`espeak-ng`. A missing one is reported before the download, with how to get
it. This is the readiness check the prerequisites refer to; Phase 4's
startup hint covers the same failure at run time.

**b) Measured, after download.** `tolmachd selftest --json`:

- loads the generated config's engines once, as `run` would, both
  directions together (they share the CPU at run time);
- **Speech → translated text:** real-time factor, and the time from the end
  of speech to the first piece of translation and to the whole of it. It
  runs on bundled test speech: a few seconds per supported source language,
  recorded by us so we own the rights. Timing depends little on the
  language, so any clip can stand in;
- **TTS:** first audio and real-time factor on built-in sentences in each
  target language;
- runs the directions at the same time, for the worst case;
- prints progress lines, then a report.

The measuring code in `bench.rs` is split into functions that `bench` and
`selftest` share. `bench` stays for developers.

**c) Verdict in `tolmach-core`.** In one place, so the CLI and the app agree:
pass, borderline or fail.

- It judges the real-time factor of the `ast` model with both directions
  running (below 0.7, as in `s2s-evaluation.md`) and the estimated
  end-to-end delay.
- The same numbers choose between a larger and a smaller model, e.g. Gemma 4
  E4B or E2B.
- The thresholds are calibrated and recorded on reference computers: an
  Apple Silicon Mac first, then the Windows laptop.

**d) In the app.**

- It runs the check only while translation is stopped, and stops
  translation first after asking.
- It caches the result per set of packages and CPU.
- On a fail it suggests:
  - translating one direction only;
  - closing other programs;
  - a lighter model set, when the catalogue has one;
  - later, a GPU or the cloud.

Tests: `selftest` with stub engines (fast, repeatable), and the verdict
table.

### Phase 9. Audio routing help and checks, M

Help texts are stored as data, one per operating system and call app. They
appear under *Listen to* and *Speak to* and cover:

- Zoom;
- Microsoft Teams;
- Google Meet in Chrome or Edge (reload the page to see a new device);
- Discord;
- Telegram;
- WhatsApp.

Per operating system:

- **macOS.**
  - Detect the Tolmach audio plug-in in the device list ("Tolmach Mic",
    "Tolmach Speaker"), and say how to install it when it is missing; until
    it is installed only in-person use works. A user with another loopback
    device (BlackHole) can pick it per direction.
  - Explain choosing "Tolmach Mic" as the microphone in the call app, and the
    call's output for *Listen to the call*: the virtual speaker, or a
    Core Audio tap (see the prerequisites).
  - Explain the microphone permission: System Settings › Privacy & Security
    › Microphone.
- **Windows.**
  - Detect the driver (`\\.\TolmachVAD` opens, or the device list shows it)
    and say what to do when it is missing.
  - Warn when a Tolmach device is the Windows default input or output (from
    the `DeviceList` default flags).
  - Explain how to set an app's output: Settings › System › Sound › Volume
    mixer.
- **Linux** (later). The virtual devices exist only while translation runs.
  The app says: "Start translation, then choose Tolmach Mic in the call app."

Level meters for each direction while translating ("we hear you", "the
call's sound reaches Tolmach"), from the Phase 4 input levels.

Not handled: both directions in person with one microphone, because both
directions would hear everything. In person the app offers one direction at
a time, or two microphones.

### Phase 10. Polish, S or M each

- **About and Licenses page.**
  - Installed models with license, link and attribution (required for
    CC-BY models such as Canary-1B-v2). Gemma 4 is Apache-2.0.
  - Libraries: sherpa-onnx, ONNX Runtime, llama.cpp, and espeak-ng with its
    source offer.
  - Slint's `AboutSlint` widget. This is required: it is the attribution
    the Slint Royalty-free License asks for (section 6).
- **App translation.** English first, then Ukrainian and Russian.
- **Menu bar icon on macOS, tray icon on Windows** (`tray-icon` crate), so
  *Keep running* has a visible place; an autostart option (a login item on
  macOS).
- **Model and voice choice** per slot, e.g. "more accurate, but needs a
  stronger computer".
- **Models on another drive.**

### Prerequisites outside the GUI

An average user's install also needs these. No GUI work replaces them. macOS
comes first.

- **macOS build and GPU.** Build and run `tolmachd` with every engine on
  Apple Silicon:
  - llama.cpp on Metal: built by default on Apple (llama.cpp's CMake turns
    it on; `tolmach-llama`'s `metal` feature changes nothing), used when an
    engine sets `gpu_layers`. It ran TranslateGemma 4B at 0.4 s a sentence
    on an M4 Pro, against 0.55 s on its CPU (`docs/models.md`). Gemma 4
    E2B and E4B are still to be measured there (`ast-plan.md`, A1);
  - sherpa-onnx with the CoreML provider: already in the macOS release
    libraries; no faster than the CPU for Kokoro, so the CPU stays the
    default.

  Then measure with `tolmachd bench`. Already working: the build on Apple
  Silicon (Command Line Tools, Homebrew `rustup cmake pkg-config
  espeak-ng`), the `@loader_path` rpath for the sherpa-onnx dylibs, Core
  Audio devices through cpal, the control socket in `$TMPDIR`, and
  espeak-ng found in Homebrew's folders when an app started from Finder has
  no Homebrew `PATH`.
- **macOS virtual audio devices.**
  - "Tolmach Mic" and "Tolmach Speaker" come from our own AudioServerPlugIn,
    `drivers/macos/tolmach-audio`: a user-space Core Audio driver with two
    loopback devices, written from Apple's headers (BlackHole is GPL-3.0).
    It runs in coreaudiod on the development Mac (ad hoc signed, installed
    with `install.sh`), passes the real-device tone test, and carries
    translations both ways between `tolmachd` sessions. Still to do: a live
    call in Zoom and in a browser.
  - The daemon side is done: the virtual endpoints play into / record from a
    loopback device by name (`device`, default the plug-in's two names), and
    `tolmachd check` refuses one device for both directions.
  - It is installed into `/Library/Audio/Plug-Ins/HAL`, which needs an
    administrator, and Core Audio then reloads it. For users: a signed and
    notarized `.pkg` (next item).
  - For *Listen to the call*, Core Audio process taps (macOS 14.2 and later)
    could record the call app's output without a virtual speaker. To
    evaluate.
- **macOS signing, notarization and permissions.**
  - Developer ID signing and notarization for the app, `tolmachd` and the
    plug-in.
  - The hardened runtime, with the audio-input entitlement.
  - `NSMicrophoneUsageDescription` in the app's `Info.plist`.
  - `tolmachd` lives inside the app bundle. Check that the microphone
    permission granted to the app covers the daemon it starts.
- **Windows driver signing.** The driver is test-signed and needs Windows test
  mode. Average users need a production-signed driver (attestation signing
  through the Microsoft Partner Center, which needs an EV certificate). They
  also need an installer that adds the driver without making Tolmach devices
  the defaults.
- **espeak-ng** for Piper voices, on every platform. Either bundle it as a
  separate program (GPL-3.0: ship its license and a source offer, never link
  it) or install it as a component. The app's readiness check reports
  whether it is there.
- **Installers and packages** with `tolmach`, `tolmachd`, `tolmach-gui` and
  the sherpa-onnx and ONNX Runtime libraries:
  - macOS: `Tolmach.app` in a `.dmg`, plus a `.pkg` for the audio plug-in,
    which needs an administrator;
  - Windows: MSI or MSIX, code-signed for SmartScreen;
  - Linux, later: .deb or Flatpak.
- **Updates** of the app and, later, of the catalogue (a signed catalogue
  file).

## 5. Milestones

| milestone | phases | result |
|---|---|---|
| M0 Daemon on speech → translated text | `ast-plan.md`, A1–A6 | `tolmachd` translates with Gemma 4 and our TTS in live calls on macOS and Windows, and the cascade is gone. Phase 1's schema, recommender and `models pin` can be built alongside it |
| M1 No hand-written config | 1, 2, 3 | `tolmachd models download` and `tolmachd setup --mine ru --theirs en` give a working setup on macOS and Windows, without bash or editing TOML |
| M2 Friendly daemon | 4, 5 | Loading and failed states, readable errors, a conversation store; `tolmach-gui` on the shared client |
| M3 Simple app, first version | 6, 7 | Setup, download, Start and Stop, the conversation, the close guard |
| M4 Ready for non-developers | 8, 9, 10 and the prerequisites | Computer check, routing help, Licenses page, installer |

## 6. Decisions

| question | recommendation | alternative |
|---|---|---|
| Separate app or a mode | A separate binary, `tolmach`. `tolmach-gui` stays and opens from Settings › Advanced | One binary with a hidden advanced mode |
| Toolkit | **Slint 1.19**, decided, under the Slint Royalty-free License 2.0 (below). Its text layout handles right-to-left languages, which egui's cannot. Memory is the same and CPU about the same | egui 0.38 was the alternative: MIT/Apache, the toolkit of `tolmach-gui`, half the binary size, a faster first frame, but no bidi. Tauri was ruled out |
| Who downloads | A `tolmachd models … --json` child process, as with `devices --json`. It works without the GUI and keeps HTTP and archive code out of it | A downloader crate linked into the GUI: progress in-process, no child to manage |
| Where settings live | `app.toml`, plus a pure generator that writes today's `config.toml` and keeps what it does not own. A hash detects hand edits | The app writes its own `app-config.toml`; the CLI then needs `-c` |
| Model list | Compiled into the binary; the simple app offers tested packages only | A remote, signed catalogue (updates without a release), later |
| Unsupported pair | Not offered; the picker lists the pairs that exist | Offer an LLM translator as "experimental": any pair, slower, a GPU helps |
| Closing while translating | Ask every time; "Keep running" is remembered only if the user ticks "Don't ask again" | Stop the daemon when the app closes |
| Line labels | Me / Them | us / them (the request's example), or names |
| Saving the conversation | Only on *Save…* | An autosave option, off by default |

### Toolkit spike

`spikes/` holds two throwaway prototypes, `spikes/slint` and `spikes/egui`.
They have the same screens and fake data: the live conversation with the
language switch, the model download page, a page with the same sentence in
11 scripts, and the close prompt. `spikes/README.md` says how to run them and
how the numbers were taken. Measured on Windows 11, on an Intel Iris Xe
laptop, with release builds. On macOS only the snapshots are taken so far
(Phase 6 starts there); the numbers are not measured yet.

| | Slint 1.19 (femtovg, OpenGL) | egui 0.38 (eframe, glow) |
|---|---|---|
| Release binary | 16.9 MB | 8.2 MB |
| Memory: private / working set, 4 lines | 45 / 101 MB | 45 / 92 MB |
| Same, 5,000 lines | 53 / 110 MB | 53 / 101 MB |
| First frame (warm start) | 258 ms | 114 ms |
| Add 5,000 lines, until drawn | 20 ms | 16 ms |
| Switch language with 5,000 lines | 7 ms | 16 ms |
| CPU while translating, 4 lines | 0.3% of one core | 1.2–2.0% |
| CPU while translating, 5,000 lines | 1.1% | 1.6–2.0% with visible rows only; 22% when every row is laid out each frame |
| Cyrillic, Greek, Georgian, Korean, Japanese, Hindi, Thai | correct | correct with `system_fonts` |
| Chinese | 2 characters missing until the font is chosen by language | mixes two fonts (a Japanese face, plus another for simplified characters) until the font is chosen by language |
| Arabic, Hebrew, Persian | correct once the app right-aligns them | wrong: words run left to right, Persian digits out of order |
| Selection across lines | no; within one line only | per egui's docs, yes among the rows drawn (not tried) |

Notes:

- Both toolkits need the font chosen by language for Han text. That is why
  Phase 5 has `tolmach-client::text`.
- egui's memory above is without the per-language fonts. The prototype reads
  those files whole (47 MB for three), which raised its private memory to
  90–99 MB. Mapping the files instead is untried.
- The "first frame" and "until drawn" numbers are taken differently in the
  two apps. Slint's come from its rendering notifier; egui's are the start of
  the next frame. Read them as "both are instant".
- Tried on screen: the close prompt, in Slint only. Not tried in either app:
  *Download*, *Copy all*, *Save…*, and selecting across lines in egui.
- Tauri 2 was built and measured too, then ruled out. Its numbers are not
  kept here.

License: decided. The simple app uses Slint under the Slint Royalty-free
License 2.0, which covers desktop apps but not embedded systems. It asks for
attribution: the `AboutSlint` widget in the app (on the About and Licenses
page, Phase 10) or a Slint badge on the download page. The other options were
GPL-3.0, which does not fit a closed core, and a commercial license.

## 7. Risks

- **macOS is the main platform and the least ready.**
  - Slint has been tried on a Mac only in snapshots; Phase 6 starts there.
  - Gemma 4 has not run on the Mac yet (`ast-plan.md`, A1). The TTS runs
    on its CPU. Phase 8 thresholds are calibrated there.
  - Our audio plug-in runs on the development Mac but has not been in a
    real call yet, nor on a clean Mac with a signed installer.
  - Signing, notarization and the microphone permission need an Apple
    Developer account and testing on a clean Mac.
- **Linux comes last.** Slint on Linux is untried too; Linux packages wait
  until macOS and Windows work.
- **Text display.** Han text needs a font picked by language, and
  right-to-left lines need alignment set by the app. Check each language on
  real text, on macOS and Windows, before offering it.
- **Slint's license covers desktop apps only.** Shipping Tolmach on an
  embedded device would need a commercial Slint license.
- **Two GUIs on one config file.** Handled by owned fields plus the hash, but
  this needs tests and a clear banner.
- **Model URLs move** (GitHub releases renamed, Hugging Face files replaced).
  Pinned revisions and checksums fail loudly, `models pin` pins again, and
  the mirror override helps.
- **Large downloads on slow connections.** Resume, sizes shown up front, and
  an import path for computers without internet.
- **Model licenses.** Each package's license is checked before it is marked
  as tested; Piper voices each have their own MODEL_CARD. Gemma 4 is
  Apache-2.0. The Gemma Terms of Use, which bind the product through
  TranslateGemma, go with the cascade.
- **Speech → translated text is new in the daemon.** Short replies, ru ↔ uk,
  the Mac and live calls are not tested yet (`ast-plan.md`, A1 and A5).
  The source text appears only when a phrase ends.
- **Startup time.** Models take seconds to load. Without the Phase 4
  progress, users will click Start again.
- **Echo.** There is no echo suppression (README, Next steps), so the
  headphones warning stays until there is.

## 8. Docs to update along the way

- `README.md`: the "What is real" table, Quick start (`tolmach`, `tolmachd
  setup`, `tolmachd models`), the crates table. A macOS section (build,
  Metal, the audio plug-in, permissions) goes before the Linux and Windows
  ones, in the platform order.
- `docs/models.md`: generated from the catalogue, or checked against it by a
  test; the new models folder on Windows.
- `CLAUDE.md`: the new crates; new model families go into
  `config/model-catalog.toml`; the simple app (Slint) and `tolmach-gui`
  (egui) share `tolmach-client`, which stays free of both toolkits. The
  platform order: macOS, then Windows, then Linux.
- With the code of `ast-plan.md`:
  - the README and `CLAUDE.md` describe the `ast` path instead of the
    cascade: architecture, crates, engine kinds and build notes
    (CTranslate2 goes);
  - `docs/models.md` gets Gemma 4 and loses the ASR and MT models;
  - the example configs and `download-models.sh` follow.
