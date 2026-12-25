# Simple app: work plan

Status: proposal of 2026-12-16, checked against [`ast-plan.md`](ast-plan.md)
on 2026-12-19. Phases 1–10 are built (Phases 8–10 on 2026-12-20; Phases 6–10
tried on Windows only); the prerequisites outside the GUI are not.

Today Tolmachuk is set up by hand. Engines, sessions, endpoints and model paths
live in a TOML file. Users edit that file directly or through `tolmachuk-gui`,
which mirrors it field by field. This plan adds a second app for people who
just want to talk to someone in another language:

- They pick two languages.
- The app chooses tested models and shows what they are and how big they are.
- It downloads them and checks that the computer is fast enough.
- It writes the config, runs the daemon and shows the conversation as text.

`tolmachuk-gui` stays as the advanced editor for development and testing.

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

1. **Languages.** "I speak [Ukrainian ▾]", "They speak [English ▾]".
   - "I speak" starts with the system's language; with Ukrainian when that is
     English or not offered. "They speak" starts with English, or with
     Ukrainian for someone who speaks English.
   - The lists show only languages with a tested model set.
   - The second list shows only partners of the first.
   - An unsupported combination cannot be picked. The list says what exists
     ("For Russian: English, Ukrainian").
2. **What to translate.** *Both ways* (default), *Only what I say* (direct)
   or *Only what they say* (reverse).
3. **Where the sound goes.** Each enabled direction has *Listen to* and
   *Speak to*, with defaults and help:
   - **What I say.** Listen to *my microphone* (the system default or a
     chosen device). Speak to *the call* (Tolmachuk virtual microphone), or to
     *my speakers* in person.
   - **What they say.** Listen to *the call* (Tolmachuk virtual speaker) or a
     microphone. Speak to *my headphones* (the system default or a chosen
     device).
   - **Help text** for each operating system: which of Tolmachuk's devices
     to choose in the call app (no help per call app: see phase 9).
   - **Warnings.** Headphones: a soft hint while echo cancellation is on
     (the *Suppress echo* checkbox, on by default), the old warning when
     it is off.
     - On macOS: the microphone permission is not granted, or the Tolmachuk
       audio device is not installed.
     - On Windows: the Tolmachuk driver is missing, or a Tolmachuk device is the
       Windows default.
4. **Models.** "Tolmachuk needs these models (4.75 GB). They stay on this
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
  - *Advanced settings…*: opens `tolmachuk-gui` on the same config, with a note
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
running in the background and uses about 5.5 GB of memory and some
processor time." The choices are:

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
`tolmachuk-gui` still edits them.

## 2. Today and the gaps

| need | today | gap |
|---|---|---|
| Suggest models from languages | Phase 1 (2026-12-19): the catalogue (`config/model-catalog.toml`), `tolmachuk_core::models` with the recommender, `tolmachukd models list / languages / recommend / pin`. `catalog.rs` takes an engine's languages from its `package`, else from its model name | None for the recommender. Choosing E2B or E4B waits for the computer check (Phase 8) |
| Download with size, license, source and progress | `scripts/download-models.sh`: bash with curl, tar, bzip2 and sha256sum (Git bash on Windows). Gemma 4 is pinned to a commit and a SHA-256; for the voices the first SHA-256 seen is trusted. It uses a Linux-style folder on Windows. The catalogue pins every file: size, SHA-256, and the unpacked contents of archives | Done in Phase 2 (2026-12-19): `tolmachukd models download / verify / remove / import`, with progress, cancel and resume. The script stays until A6 |
| No config files | `Config` load/save; `tolmachuk-gui` edits every field | A generator from app settings to config |
| Start and see it working | The GUI starts `tolmachukd -c … run` with stdout discarded. The control socket opens only after every engine is loaded and every device opened. A startup error ends the process and its message is lost | Control socket first, a loading/failed state, readable errors, a log file |
| Conversation feed | The GUI keeps the last 500 events, the daemon 2000, and partial results fill both. `at_ms` counts from session start. In S2S mode `Translation.source` is empty | Utterance ids, wall-clock time, a store of final lines in the daemon with its own request |
| Me/Them labels | `langs::direction()` guesses from the input endpoint kind | `direction` on sessions and in the daemon status |
| Hardware check | Phase 8 (2026-12-20): `tolmachukd sysinfo` and `tolmachukd selftest` (all sessions, alone and at once, a verdict from `tolmachuk_core::check`), the app's *Check* step. `bench` stays for developers | Recorded test speech (synthesized until then), thresholds calibrated on the reference computers |
| Close notice | none | Close guard: Slint's `Window::on_close_requested` can keep the window open (tried in the spike) |
| macOS, the main platform | The workspace builds and its tests pass on Apple Silicon (2026-12-16). The default set (Gemma 4 E2B on Metal, Kokoro and Piper on the CPU) works in the team's live tests (2026-12-19); its latency and memory there are not measured yet. CoreML works but did not help Kokoro. `virtual_mic` / `virtual_speaker` use any loopback device by name, by default "Tolmachuk Mic" / "Tolmachuk Speaker" of our audio plug-in (`drivers/macos/tolmachuk-audio`; runs in coreaudiod and carries translations both ways between `tolmachukd` sessions, not yet tried with a real call app) | The macOS items under "Prerequisites outside the GUI" (end of section 4): a Metal build, an audio plug-in, signing, notarization and permissions |
| Text in any language | `tolmachuk-gui` (egui 0.38) has no bidi and bundles Latin, Cyrillic and Greek fonts only | The simple app uses Slint, which reorders right-to-left text and falls back to system fonts. Han text needs a font chosen by language, and right-to-left lines need right alignment set by the app (section 6, toolkit spike) |

The README table "What is real and what is stubbed" is out of date. It says
the real engines have not run. Later commits measured Gemma 4 on Vulkan, a
30-minute soak with both sessions, and live tests. The first packages are
now marked as tested; the table changes with A6, when the cascade goes.

## 3. Architecture

```
apps/tolmachuk           NEW  the simple app (binary `tolmachuk`), Slint
apps/tolmachuk-gui            the advanced editor; same purpose as today
crates/tolmachuk-client  NEW  toolkit-free code both apps share: daemon link and
                            launch, device list, models/selftest runners,
                            conversation store, app settings
crates/tolmachuk-models  NEW  download, verify, unpack, install, remove
                            (HTTP, tar/bzip2, SHA-256); started in Phase 1
                            with hashing, unpacking and `pin`
crates/tolmachuk-core         + models.rs: catalogue schema, queries, recommender
                            + setup.rs: app settings → Config
                            + additions to control.rs and event.rs
apps/tolmachukd               + `models`, `setup`, `selftest`, `sysinfo` commands,
                              startup states, log file
config/model-catalog.toml NEW  the model catalogue, compiled into tolmachuk-core
```

The rule from today stays: the GUIs hold no audio or model code. Anything
that touches models, the network or audio runs in `tolmachukd`, either as the
daemon or as a short CLI call with `--json` output, as `tolmachukd devices
--json` already does.

Files. Folders come from the `dirs` crate:

| file | where | written by |
|---|---|---|
| `app.toml`: app settings (languages, directions, devices, chosen packages) | config folder (`~/Library/Application Support/tolmachuk`, `%APPDATA%\tolmachuk`, `~/.config/tolmachuk`) | the simple app |
| `config.toml`: the daemon config | same folder (today's default path) | the generator, which keeps what it does not own: hand edits and `tolmachuk-gui` changes |
| models | local data folder (`~/Library/Application Support/tolmachuk/models`, `%LOCALAPPDATA%\tolmachuk\models`, `~/.local/share/tolmachuk/models`); `TOLMACHUK_MODELS` overrides | `tolmachukd models` |
| `tolmachukd.log`, window state | local data folder | the daemon, the app |
| the last computer check, with the packages and processor it ran on | `app.toml` | the app |

```
app.toml ── setup::generate(settings, catalogue, previous config) ──► config.toml ──► tolmachukd run
                                                                                         │
simple app ── tolmachukd models … --json   (list, download progress, remove)               │
           ── tolmachukd selftest --json   (computer check)                                 │
           ── tolmachukd devices --json                                                     │
           ◄────────── control socket: status and phase, transcript, events, shutdown ────┘
```

## 4. Phases

Each phase ends with something that can be tested on its own, mostly without
models.

### Phase 1. Model catalogue and recommender (core), M

**Done on 2026-12-19.** What follows describes what was built.

The list of supported, tested models is data: `config/model-catalog.toml`,
compiled into `tolmachuk-core` with `include_str!`. It is the one place that
says what can be installed and which languages each model handles. One
`[[package]]` per installable model (the field list is at the top of the
file):

```toml
[[package]]
id = "ast-gemma-4-e2b"               # also the preset of download-models.sh
name = "Gemma 4 E2B"
description = "Speech translation: hears a phrase and writes …"
role = "ast"                         # ast, tts or s2s
kind = "llama_ast"
source_languages = ["en", "fr", "ru", "uk"]   # ast, s2s: speech it hears
target_languages = ["en", "ru", "uk"]         # ast, s2s: what it translates into
untested_pairs = [["ru", "uk"], ["uk", "ru"]] # within those, not tested yet
quality = 1                          # higher translates better (E4B: 2)
license = "Apache-2.0"
license_url = "https://…"
attribution = "…"                    # for the Licenses page
source_url = "https://huggingface.co/…"
tested = true
ram_mb = 3600                        # one session, measured
ram_mb_per_extra_session = 630       # both directions: 4230
needs = []                           # e.g. ["espeak-ng"] for Piper
install_dir = "gemma-4-E2B-it-qat-q4_0-gguf"  # the script's folder name

[[package.files]]
url = "https://huggingface.co/…/resolve/<commit>/gemma-4-E2B_q4_0-it.gguf"
size = 3349516256
sha256 = "fa40…"

# a voice: languages = ["ru"]; its archive is unpacked, and what it unpacks
# to is pinned as the number of files, their size, and the SHA-256 of their
# SHA256SUMS-style listing:
# unpack = "tar.bz2"
# contents = { files = 359, size = 81146778, sha256 = "388b…" }

[package.engine]                     # engine section template; {dir} = install folder
model = "{dir}/gemma-4-E2B_q4_0-it.gguf"
mmproj = "{dir}/gemma-4-E2B-it-mmproj.gguf"
gpu_layers = 99
```

Changes from the first draft of this schema:

- **Languages on two sides.** Gemma hears four languages and translates into
  three, so `ast` and `s2s` packages have `source_languages` and
  `target_languages`; a TTS has `languages`.
- **Untested pairs.** ru ↔ uk is within Gemma's languages but not tested
  (`ast-plan.md`, A1). `untested_pairs` keeps it out of the simple app until
  it is, without marking the whole package untested.
- **Memory per session.** One engine serves both directions, and the second
  session costs less than the first: `ram_mb` plus
  `ram_mb_per_extra_session`. The en ↔ ru set comes to 5.5 GB, as measured
  in the soak (`ast-plan.md`, A5). The voices' share (1.27 GB together) is
  split between Kokoro and Piper by estimate.
- **`contents` as a digest.** A voice archive holds 359–377 files (mostly
  `espeak-ng-data`), so per-file hashes would fill the catalogue. One
  SHA-256 over the listing says whether a folder is intact; repairing it
  means installing the package again. The listing is what `sha256sum`
  writes, sorted by path, so it can be checked by hand.
- **`quality`** orders `ast` models for the recommender.

The catalogue:

- Pins Hugging Face URLs to a commit (`resolve/<commit>/…`), and every file
  to its size and SHA-256. GitHub release archives (the sherpa-onnx voices)
  are pinned by SHA-256 alone.
- Keeps the folder names the script uses in `install_dir`. `models pin`
  found the Kokoro and Piper ru folders that `download-models.sh` had
  unpacked on the team's laptop identical to the archives' contents, so
  existing installs will be recognized.
- Has these packages: Gemma 4 E2B and E4B (`ast`, Apache-2.0); Kokoro (en,
  Apache-2.0), Piper ru (irina) and Piper uk (TTS). Canary-1B-v2 (`ast`,
  CC-BY-4.0) comes later, once its runtime is settled (`ast-plan.md`, A7).
- Leaves out the cascade's ASR and MT models (Nemotron, Parakeet, quickmt,
  TranslateGemma): they go with it. `download-models.sh` keeps their presets
  until A6.

`tolmachuk_core::models`:

- `Catalogue::builtin()`, `parse` (with structural checks), `get(id)`,
  `packages_for(role, lang)`, `languages()`.
- `Package::engine_config(dir)`: the engine section from the template, with
  `package = "<id>"`.
- `my_languages(opts)`: the languages with a partner for at least one choice
  of directions. `partners(mine, directions, opts)` and
  `directions_for(mine, theirs, opts)` then narrow the choice. The setup
  asks for the languages before the directions, so "I speak" lists French:
  Gemma hears it, but translates only into en, ru and uk, so French works
  for *Only what I say* (and as their language, for *Only what they say*).
- `recommend(mine, theirs, directions, opts) -> Result<ModelSet,
  Unsupported>`:
  - For each direction the chains that work: one `s2s` package, or an `ast`
    package and a TTS for the target language.
  - Among the combinations it takes, in order: the fewest translation models
    (one `ast` serving both directions), the smallest download, the least
    memory. `opts.prefer_quality` puts the best translation first: Gemma 4
    E4B instead of E2B, once the computer check (Phase 8) says the computer
    is fast enough. `opts.include_untested` also allows untested packages
    and pairs.
  - `ModelSet`: the chains, the package ids, download and installed bytes,
    the memory estimate, the programs needed, and whether all of it is
    tested.
  - `Unsupported` says what is missing: "no tested translation Russian →
    Japanese", "no tested voice for Ukrainian", or the same language twice.

`catalog.rs` takes language sets from the catalogue: an engine with
`package = "<id>"` gets that package's languages. The model-name table stays
as the fallback for hand-written configs; a test keeps the two in agreement.

`tolmachukd models` (`apps/tolmachukd/src/models_cmd.rs`):

```
tolmachukd models list [--json]                     the catalogue
tolmachukd models languages [--mine ru] [--untested] [--json]
tolmachukd models recommend --mine ru --theirs en [--only mine|theirs]
                          [--quality] [--untested] [--json]
tolmachukd models pin [ID…] [--local DIR]… [--force] [--download] [--catalog PATH]
```

`models pin` is the maintainer tool. It fills in sizes, SHA-256 and
`contents`, and edits the file in place (`toml_edit`), so comments stay.
For each file it takes the bytes from, in order:

- a local models folder (`--local`), e.g. the one the script fills;
- for a Hugging Face file, the size and SHA-256 its server reports
  (`X-Linked-Size`, `X-Linked-ETag`), unless `--download`. A local copy is
  checked against them too;
- a download, deleted afterwards. Archives are always unpacked into a
  temporary folder; all their entries must lie under `install_dir`.

A SHA-256 already in the catalogue must match, unless `--force`. Its
hashing, unpacking and downloading live in `crates/tolmachuk-models`, which
Phase 2 grows into the installer.

**Tested.** The first draft asked for `tolmachukd selftest` on the reference
laptop before a package could be marked tested, and that command does not
exist yet (Phase 8). Until it does, a package is marked `tested = true` once:

- its license is read (and any problem written down);
- its files are pinned;
- it has been used in a live call for each of its language pairs;
- its entry in `docs/models.md` is written.

`selftest` joins the list with Phase 8. On 2026-12-19:

| package | tested | why |
|---|---|---|
| `ast-gemma-4-e2b` | yes, but not ru ↔ uk | live tests on Windows and macOS (en ↔ ru) |
| `ast-gemma-4-e4b` | no | not in a live call; 6.9 GB with both voices on the i5 |
| `tts-kokoro` | yes | the en ↔ ru live tests |
| `tts-piper-ru` | yes | the same; **its license is not known** (below) |
| `tts-piper-uk` | no | not in a live call |

So today the simple app could offer ru ↔ en both ways, and Ukrainian and
French only one way, from them: Ukrainian into English, French into English
or Russian. Nothing else. Once en ↔ uk has a call,
`tts-piper-uk` is marked tested.

**More languages, untested (2026-12-21).** At the team's request the app
also offers every language that Gemma 4 and a Piper voice both claim,
without testing them. Gemma's card says "35+ languages" without a list, so
every language with a Piper voice counts: 40 more voices, one per language
(`tts-piper-<code>`), and Gemma's `untested_languages`. The app offers them
(`RecommendOptions::OFFERED`), marks each untested language "not tested" in
the lists, and warns under the languages when the chosen pair is untested.
Among the packages that fit, the recommender still picks tested ones first.
The voices are pinned by the SHA-256 GitHub publishes for each archive,
without downloading them: their unpacked files are not pinned, so the
installer records them in the folder's marker after checking the archive.
Each archive was checked to start downloading; none was installed or heard.
Five of them have non-commercial terms (id, ku, lb, sr, tr: CC-BY-NC), and
several give no license in their card's summary: read each `MODEL_CARD`
before shipping. The computer check's test sentences in these languages
are machine-written and unchecked.

**Piper ru's license.** The voice's `MODEL_CARD` gives its dataset
(RHVoice's irina) as "License: Unknown", and it was fine-tuned from a Hi-Fi
TTS voice (CC-BY-4.0). It is fine for our tests, but before shipping the
voice that has to be cleared up, or the voice replaced by another Russian
one with a known license. Piper uk's dataset is CC0.

Tests (no models, no network):

- The catalogue parses; every tested package is pinned and has a license,
  a source and a memory estimate.
- Each package's engine section has exactly its languages with `package`,
  and the model-name table allows all of them without it.
- `docs/models.md` has a row for every package (the cascade's rows stay
  until A6).
- The recommender, on a fixture catalogue: en ↔ ru gives one `ast` package
  and two voices; one direction drops the other voice; quality picks the
  larger model; unsupported pairs name what is missing; an untested pair is
  refused unless allowed; an `s2s` package serves one direction; the partner
  lists. On the real catalogue: ru ↔ en gives the default set at 5.2–5.8 GB.
- `tolmachuk-models`: contents match `sha256sum` of the listing; an archive
  entry with `..` is refused; `pin` keeps comments, changes nothing the
  second time, refuses a changed file unless forced, and refuses an archive
  that unpacks outside its folder. All from local files.

### Phase 2. Model manager, M/L

**Done on 2026-12-19.** What follows describes what was built.

`crates/tolmachuk-models` (`install.rs`, `fetch.rs`, `sys.rs`), and these
`tolmachukd` commands (`apps/tolmachukd/src/models_cmd.rs`):

```
tolmachukd models list [--json]                 the catalogue, what is installed and where, free space
tolmachukd models download ID… [--reinstall] [--json]   or --mine ru --theirs en [--only mine|theirs]: the recommended set
tolmachukd models verify ID… [--json]           hash the installed files against the catalogue
tolmachukd models remove ID… [--force] [--legacy]
tolmachukd models import PATH [ID…] [--json]    from files copied by hand (offline computers)
```

The JSON shapes are serde types in `tolmachuk_core::models`, for the client
crate (Phase 5): `ModelList` (`list --json`: the models folder, the legacy
folder, free bytes, and each package with its `InstalledPackage` status) and
`ModelsEvent` (one per line: `start`, `skipped`, `progress`, `verifying`,
`unpacking`, `installed`, `error`, `done`). Progress lines come at most every
250 ms per file. An error is an `error` line and exit code 1.

The models folder:

- **Where.** `TOLMACHUK_MODELS`, else the system's own place:
  `~/Library/Application Support/tolmachuk/models` on macOS,
  `%LOCALAPPDATA%\tolmachuk\models` on Windows, `~/.local/share/tolmachuk/models`
  on Linux (`default_models_dir()`).
- **Layout.** One folder per package (`install_dir`) with a
  `.tolmachuk-package` marker: its id and the pinned SHA-256 of the files it
  came from. `.downloads/<sha256>.part` holds interrupted downloads, named
  by the file's SHA-256 so a changed catalogue never resumes the wrong bytes.
  `.tmp-<id>/` is a package being checked; `.tolmachuk-lock` is the lock.
- **States** (`list`, cheap: sizes only, no hashing): `installed` (marker and
  hashes match the catalogue), `unverified` (no marker, files of the pinned
  sizes), `outdated` (marked, but the catalogue now pins other files),
  `incomplete`, `absent` (with the bytes of a partial download).
- **The script's folder.** `download-models.sh` and
  `config/models.example.toml` still use `~/.local/share/tolmachuk/models` on
  every system. That folder is searched too (`legacy_models_dir()`): what
  the script installed counts as `unverified`, is usable, and is not
  downloaded again. `verify` hashes it and, when it matches, writes the
  marker. Nothing is moved: several GB of the user's files are moved only
  when asked, so the offer to move them belongs to the app (Phase 6), if
  anywhere. The generator (Phase 3) writes absolute paths, so it works with
  either folder.

Downloading:

- **HTTPS only** (rustls through `ureq`), except plain HTTP to this computer
  (tests, a local mirror). Redirects are followed by hand, so every hop is
  checked and keeps the `Range` header. Hugging Face and GitHub both
  redirect to a CDN, and both answer a range with 206 there (checked with
  curl).
- **Resume.** A `.part` file is continued with HTTP `Range`: 206 appends,
  200 starts again, 416 drops the `.part`. A broken connection is resumed
  up to 5 times, waiting 2 s, then 4 s, and so on.
- **Proxy.** `HTTPS_PROXY`, `HTTP_PROXY` and `ALL_PROXY` are used. The
  system proxy settings of Windows and macOS are **not** read; that would
  need platform code (to do if users need it).
- **Disk space.** Before the first byte it checks that free space covers
  what is left to download plus what archives unpack to, and stops with "not
  enough disk space in …: X needed, Y free" if not.

Installing:

- Each file's SHA-256 and size are checked once it is complete. A mismatch
  deletes the `.part` and stops.
- Archives are unpacked into `.tmp-<id>/` in the models folder (same
  volume). An entry that would land outside it (an absolute path, `..`) or
  a link makes the whole archive fail. The unpacked files must match
  `contents`. Plain files are moved there from `.downloads`.
- The marker is written, then the folder is renamed into place (retried for
  a few seconds on Windows, where a virus scanner may hold a new file). A
  package is either installed or absent. A run killed partway leaves
  `.tmp-*`, which the next run removes.
- An archive must be its package's only file (checked by the catalogue), so
  `contents` always describes the whole folder.

Control:

- **Cancel.** The GUI kills the child process. The `.part` file stays for
  the next run. The lock is the operating system's (`flock` on macOS and
  Linux, an unshared open on Windows), so it goes with the killed process;
  a second download into the same folder fails at once with a clear message.
- **Mirrors.** `TOLMACHUK_HF_BASE` and `TOLMACHUK_SHERPA_BASE`, as in the
  script. Only the CLI reads them; tests pass them in.
- **Verify and repair.** `verify` hashes every file. A match writes the
  marker; a mismatch removes a marker that no longer holds, and
  `download --reinstall` installs the package again (sizes alone cannot
  show a damaged file, so `download` skips anything that looks installed).
- **Remove** deletes only `<models folder>/<install_dir>` and the package's
  `.part` files. The script's folder only with `--legacy`, which the app
  never passes: configs written by hand point there. A folder without our
  marker is deleted only if its files are the package's, or with `--force`.
  A file in use (a running daemon on Windows) gives "is tolmachukd running?".
  If installing fails after the downloads were checked, they go back to
  `.downloads` for the next try.
- **Import** copies, never moves: a downloaded file, a folder of them (also
  under `<install_dir>/`), or an unpacked package folder, which must match
  `contents`. Then it installs as a download would.

`download-models.sh` stays as it is until A6. It still has the cascade's
presets, which are not in the catalogue, and the A5 runbook uses it. Once
A6 removes them, it becomes a wrapper around `tolmachukd models download` or
goes; the README and docs follow.

Tested by hand on Windows (2026-12-19), in a scratch models folder: Piper
uk killed at 52 of 80 MB and run again downloaded the remaining 25.6 MB
from GitHub, checked and installed; Piper ru copied from the script's
folder showed as `unverified`, `verify` marked it `installed`; `remove`
deleted both. The script's own folder was only read.

Not run on macOS or Linux yet. Their lock and free-space code (`flock`,
`statvfs` in `sys.rs`) compiles for `aarch64-apple-darwin` and
`x86_64-unknown-linux-gnu`; `cargo test -p tolmachuk-models` on the Mac is the
first check there.

Tests (no network). A local HTTP server inside the test
(`testserver.rs`, std `TcpListener`) serves files with `Range`, redirects,
and can drop a connection partway. They cover:

- progress and success, through a redirect, for plain files and an archive;
  a second run downloads nothing;
- resuming after a broken connection (the server sees `Range: bytes=N-`);
- cancel, which leaves the `.part` file, and the next run resumes it;
- a wrong checksum: nothing installed, the `.part` deleted;
- a malicious archive, refused, nothing left behind;
- too little disk space (injected): no request made;
- `verify` adopting a folder the script filled; `remove` leaving the
  script's folder alone without `--legacy` and a foreign folder without
  `--force`; `verify` finding a flipped byte and `--reinstall` repairing it;
  `outdated` after the catalogue changes;
- `import` from copied files, an unpacked folder and a single archive;
- one lock at a time.

### Phase 3. Settings → config generator, M

**Done on 2026-12-19.** What follows describes what was built.

`tolmachuk_core::setup` (`crates/tolmachuk-core/src/setup.rs`):

```rust
pub struct AppSettings {
    pub my_language: Lang,
    pub their_language: Lang,
    pub directions: Directions,           // Both | MineOnly | TheirsOnly
    pub outgoing: Route,                  // listen: Endpoint, speak: Endpoint
    pub incoming: Route,
    pub packages: Option<Vec<ChainPlan>>, // None = the recommended set
}
pub struct Machine<'a> {
    pub dir_of: &'a dyn Fn(&Package) -> PathBuf, // where a package is (or will be)
    pub cores: usize,
}

pub fn generate(s: &AppSettings, cat: &Catalogue, m: &Machine, previous: Option<&Config>) -> Result<Config>;
/// None: the config is not one the generator can represent.
pub fn read_back(cfg: &Config, cat: &Catalogue) -> Option<AppSettings>;
```

Two changes from the first sketch:

- **`packages` holds the choice, not a `ModelSet`.** A `ModelSet` carries
  sizes and memory, which change with the catalogue; comparing it would make
  a recommended setup look hand-picked after an update.
  `Catalogue::model_set(chains)` gives the numbers.
- **A folder per package instead of one `models_dir`.** Packages the script
  installed stay in its folder (Phase 2), so `tolmachukd setup` asks the
  installer where each one is (`Installer::status`), else the models folder.
  The core stays free of disk code and the tests of the machine: `cores`
  comes in too.

What it writes:

- One session per chosen direction: `me-to-them`, `them-to-me`, or both,
  with `direction = "outgoing" | "incoming"`. An unused direction gets no
  session and no engines (`Config::validate()` checks disabled sessions too).
  Turning a direction off and on again resets its tuning to the defaults.
- Engine ids as in `config/models.example.toml`: `ast` (or `s2s`) for the
  translator, `tts_<language>` for each voice; a package id only if two
  translators of one role are in use. Each engine is its package's template
  with absolute paths, one kind of separator, and `package = "<id>"`.
  `read_back` goes by `package`, not by id.
- Endpoints as in the example: my default microphone → `virtual_mic`
  `tolmachuk_mic`; `virtual_speaker` `tolmachuk_call` → my default output.
- A fresh `ast` session gets the A5 VAD values (hangover 450, split after
  8000 / pause 300, phrases up to 15000 ms), not `VadConfig::default()`,
  which is the cascade's.
- Threads: the voices get their templates' values (the A5 config's) while
  they fit in two thirds of the CPU threads; otherwise the largest gives way
  first. The translator gets the rest, at least 1 each. 12 threads: Kokoro
  4, Piper 2, Gemma 6; 8 threads: 3, 2, 3. A5 left Gemma all threads; with
  `gpu_layers = 99` fewer should not matter, but this is not measured.
- It then runs `validate()` and `language_problems`, and fails on either.

What it owns, and what it keeps:

- It owns which sessions exist, their names, directions, languages,
  endpoints and engine references, `enabled` (always true), and in the
  engines it creates the template's keys, `package` and `threads`. Threads
  are recomputed each time, so going from two directions to one gives the
  remaining engines more.
- It keeps the rest from `previous`: `[general]`; each session's VAD,
  catch-up, early speech and speed (matched by `direction`, else by name);
  `voice` while the voice package stays the same; other keys of an engine
  whose id and package stay the same (`max_tokens`, `languages`, ...); and
  engines without a `package` key, which are someone else's (unused ones are
  not loaded). Its own engines that are no longer used go.

`read_back` accepts one or two enabled sessions named and directed as above,
each `ast` + `tts` or `s2s`, every engine naming a catalogue package of its
role and kind, the two directions agreeing on the languages, and a choice
the generator accepts. Anything else is `None`: a cascade, three sessions,
a disabled session, the hand-written example (no `package` keys). The route
of a missing direction is the default; `packages` is `None` when it is what
`recommend` picks now.

`tolmachukd setup --mine ru --theirs en [--only mine|theirs] [--quality]
[--untested] [--print] [--force]` (`apps/tolmachukd/src/setup_cmd.rs`) writes
the config at `-c` or the default path:

- An existing config it can read back is the `previous`: tuning and devices
  are kept.
- One it cannot read back is refused; `--force` keeps it as `<config>.bak`
  and starts from the defaults (the app's *Reset to automatic setup*).
- It lists the packages not installed yet with the `tolmachukd models
  download` line, programs needed (`espeak-ng`), and untested choices.

Tried by hand on Windows (2026-12-19) with `-c` in a scratch folder: ru/en
found Kokoro and Piper ru in the script's folder and pointed Gemma at
`%LOCALAPPDATA%`; `tolmachukd check` accepted the file; a hand-set
`hangover_ms` survived a switch to uk/en; the example config was refused,
and `--force` kept it as `.bak`.

Hand edits in the app (built in Phase 6): the app records the SHA-256 of
the config it wrote in `app.toml`. If the file has changed since, it offers
*Keep my changes* (generate with that file as `previous`) or *Reset*. If
`read_back` fails, Settings becomes read-only and says "Customized in
Advanced settings"; *Reset to automatic setup* is `--force`.

`tolmachuk-gui` labels lines by `direction` when a session has it
(`langs::direction()`, falling back to the endpoints).

Tests (no models), in `setup.rs`:

- every pair and choice of directions the catalogue offers: `validate()`
  passes, no `language_problems`, `read_back(generate(s)) == s`, and
  generating again from the result (or from nothing) gives the same config;
- ru/en has the example's engine ids, endpoints and VAD, absolute paths and
  the thread split; two cores give every engine one thread;
- one direction: one session, only its engines;
- tuning survives ru/en → uk/en (session values, an English voice, extra
  engine keys, a foreign engine), template keys are reset, the unused voice
  goes, and a direction turned off and on gets the defaults;
- devices and a chosen E4B set read back; an unused direction's devices
  come back as the defaults;
- wrong choices (a Russian voice for English, the same language twice) are
  errors; foreign configs give `None`;
- Windows paths keep one separator.

### Phase 4. Daemon and protocol for a friendly client, M

**Done on 2026-12-19;** input levels (item 5) were added in Phase 9. What follows describes what was built. All protocol changes are
additions with `serde(default)`: older clients keep working, and newer
clients read older daemons (tests parse the old JSON shapes).

1. **Visible startup, quick stop** (`apps/tolmachukd/src/daemon.rs`).
   - The control socket starts first. A second daemon on the same socket
     now fails at once ("another tolmachukd running?") instead of loading the
     models again.
   - Then the engines load one by one, then the devices open.
     `Status.phase` (`tolmachuk_core::control::Phase`, tagged by `state`):
     - `starting { step, stage, package }`: `step` to show as it is ("Loading
       the translation model (Gemma 4 E2B)", "Loading the voice (Kokoro
       82M)", "Opening the audio devices"); `stage` (`loading_translator`,
       `loading_voice`, `loading_engine`, `opening_devices`) and the package
       id for a client that words it itself;
     - `running`; `stopping`;
     - `failed { error, hint }`, answered for 30 s (`RunOptions::fail_linger`)
       or until a client sends `shutdown`, then the daemon exits with the
       error. Also when a session fails while running (a device unplugged).
   - A shutdown during loading takes effect after the engine being loaded.
   - **Hints** (`apps/tolmachukd/src/hints.rs`): `{ kind, text }`, `kind` one of
     `models_missing`, `espeak_missing`, `mic_permission`,
     `audio_driver_missing`, `device_unavailable`, `out_of_memory`.
     - Model files are checked before an engine loads: `model`, `mmproj`
       and `model_dir` when absolute, and the files named inside an existing
       `model_dir`. The hint names the package (`tolmachukd models download
       <id>`). A native library is never asked to open a missing file, so it
       cannot abort the process before `failed` is served.
     - The others are recognized in the error chain (texts of
       `tolmachuk-audio`, `espeak.rs`, allocation failures). Unit tests cover
       synthetic chains; only `models_missing` was seen in a real run. The
       macOS microphone-permission text is a guess until tried on the Mac.
   - `tolmachukd run --log-file PATH`: the log goes to stderr and to the
     file, rotated at 5 MB with one old file (`PATH.1`), no colour codes.
   - The log never holds what was said: subtitles go to stdout only, and the
     three `llama_ast` warnings that carried the model's answer now log it
     at debug level (the warning stays at warn). The pipeline's "behind,
     skipping" and "translation changed" were already debug.
   - **For Phase 6:** the app must pass `--log-file` and send the daemon's
     stdout to null. `tolmachuk-gui` (the advanced GUI) still writes stdout
     and stderr to `tolmachukd.log` beside the config, subtitles included, as
     a debugging aid.
   - **Stop is immediate.** `SessionHandle::abort()` (the daemon's stop):
     every stage drops what is queued, and the output gets an abort flag
     (`AudioOutput::set_abort`) that `RingOutput::write` and `finish` check,
     so a virtual mic nobody reads no longer holds the stop for 30 s. A WAV
     output is still completed. A stage that fails only because its
     neighbour quit (TTS sending to a playback stage that is gone) is not an
     error after an abort, so a stop ends as "stopped" and exit code 0. An input that ends (a file,
     `dry-run`) still has everything said. If sessions have not ended 3 s
     after a stop, the daemon exits anyway.
2. **Conversation data.**
   - `Event.time_ms` (wall clock, ms since the Unix epoch) next to `at_ms`.
   - `utterance: u64` on `Transcript`, `Translation`, `Speaking` and
     `Skipped`. The cascade's id comes from the ASR stage (each final text
     ends one, even several in one VAD segment); `ast` counts every phrase
     it hears, also one with nothing to say; S2S counts VAD segments.
   - S2S `Translation.source` is the final source text of the same
     utterance.
   - `tolmachuk_core::event::LineStore`, 20 000 lines, fed by the daemon's
     event thread: a line per utterance once its final source text or
     translation arrives. `Line { seq, session, direction, utterance,
     time_ms, source_lang, target_lang, source, translation, spoken }`;
     `time_ms` is when it was first heard and does not change.
     **A line changes after it appears** (its translation, then `spoken`),
     and every change gives it a new `seq`: `Request::Transcript { since }`
     returns the lines changed since, and a client replaces the line of the
     same session and utterance. `Status.last_line_seq` says when to ask.
3. **Session details.** `SessionStatus` gains `direction` (the session's,
   else guessed from its input: `SessionConfig::direction_or_guess`, which
   `tolmachuk-gui` uses too), `source_lang` and `target_lang`.
4. **Resource use.** `Status.resources { rss_bytes, cpu_percent }`, sampled
   once a second with `sysinfo` (process features only); `cpu_percent` is
   of one thread (400 = four busy). RSS may not count GPU memory (Metal,
   Vulkan's shared memory on Iris Xe): compare with Activity Monitor or Task
   Manager on the first real run.
5. **Input levels** (Phase 9): `SessionStatus.input_level_dbfs`, see
   Phase 9.

`tolmachuk-gui` shows the phase in its status line (starting with its step,
failed with the hint).

Tried by hand on Windows (2026-12-19), with the scratch config of Phase 3
and its own pipe: `status` answered `failed` with the `models_missing` hint
naming `ast-gemma-4-e2b` (Gemma was not in the models folder), RSS 15 MB; a
second `run` on the same pipe failed at once; `stop` ended it; the log file
had the steps and the error. No session has yet run on real models with
this daemon.

Tests:

- `daemon.rs`, a control-server test through `starting` (translator, then
  devices), `running` and `stopping`, with a stop under 2 s; a bogus engine
  kind → `failed` with the error, no hint, exit on `shutdown`; a missing
  model file → `models_missing` naming the package, and the step naming
  Gemma 4 E2B.
- the line store fills in a dry run of each chain: three lines with source,
  translation, languages and ids 0–2 (so S2S lines have a source);
- `pipeline.rs`: every chain ties transcript, translation and speech by
  `utterance`; an abort ends a session stuck on an output nobody plays in
  under a second, as "stopped";
- events and a status in the old JSON shape still parse; the phase JSON;
- `LineStore` updates, early `Speaking`, the cap; hints; log rotation.

### Phase 5. Shared client crate, S/M

**Done on 2026-12-19.** What follows describes what was built.
`crates/tolmachuk-client` depends on `tolmachuk-core`, serde, toml, dirs,
parking_lot and sha2 only: no toolkit, no `tolmachuk-models`, no audio.

- `daemon`: `DaemonLink`, `background_command` and `daemon_executable`, moved
  from `tolmachuk-gui`.
  - The poller also asks for changed lines (`Request::Transcript`, when
    `Status.last_line_seq` moved) and feeds the view's `Conversation`.
    `DaemonView::phase()` reads the new phase.
  - `launch(&LaunchOptions)` keeps the `Child`. A daemon it started that
    exits shows as `exited` ("tolmachukd exited with code 1": another daemon
    holds the socket, a bad config) instead of a silent "not running"; on
    unix this also reaps it.
  - `LaunchOptions::with_log_file(config)` is the simple app's: `--log-file`
    in the local data folder (`tolmachukd.log`), stdout and stderr to null, as
    the Phase 4 privacy note asks. `LaunchOptions::capture_beside(config)` is
    `tolmachuk-gui`'s and keeps today's behaviour (everything in
    `tolmachukd.log` beside the config, subtitles included).
  - `restart_blocking(opts, timeout)` (and `restart`, on a thread): shutdown,
    wait until the socket or pipe no longer answers and the child has
    exited, then launch. A daemon still loading an engine stops after it,
    hence the 40 s `restart` allows.
- `devices`: `DeviceCatalog`, moved; it takes a repaint callback instead of
  an `egui::Context` (`DeviceCatalog::new(|| ctx.request_repaint())`), and
  its view is `DevicesView`.
- `conversation::Conversation`, pure (no sockets):
  `observe_status`, `observe_lines`, `observe_events`, `lines()` (in the
  order heard), `revision()`, `clear()`.
  - The daemon's lines win. Partial events fill only a part of a line the
    daemon has no text for yet and never overwrite it, so the order of the
    two polls does not matter.
  - A new pid starts a new epoch: lines are keyed by (epoch, session,
    utterance) and kept across restarts within one run of the app. The
    events the daemon had before the client connected are history and
    ignored (the lines carry it).
  - A partial that never became a line (`ast` heard a phrase with nothing to
    say) is dropped when its session moves on to a later utterance or stops.
    A line with a source and no translation is kept.
  - At most 5 000 lines.
  - Not handled: a partial translation of a phrase that ends with nothing
    to say stays on a line whose source is final. Revisit with Gemma.
- `runner`: `JsonRunner<E>` spawns `tolmachukd … --json`, parses each line,
  drains stderr on its own thread (keeping the last 20 lines), and can be
  cancelled (kills the child; a download resumes later). The outcome is
  `Done`, `Failed(message)` (the last `error` event, else the end of stderr,
  else the exit code) or `Cancelled`.
  - `Models { exe }`: `list()` (one JSON document, not lines), `verify()`,
    `remove()`, `download(ids)` and `import(path)` (both `ModelsRunner`).
    `Verified` moved from `tolmachuk-models` into `tolmachuk_core::models` for
    this.
  - `SelftestRunner` (Phase 8) is `JsonRunner` over
    `tolmachuk_core::check::SelftestEvent`; `Models::selftest(config)` starts
    it and `Models::sysinfo()` reads `tolmachukd sysinfo --json`.
- `settings::AppFile`: `app.toml` beside the config, `{ config_hash,
  settings: AppSettings }`, every field optional, written atomically.
  `config_hash()` (SHA-256 of the config's text) is for Phase 6's hand-edit
  check. `managed_by_app(app, cfg, catalogue)`: `app.toml` has settings and
  the config reads back to the same languages and directions.
- `text`: `style(lang)` → script, direction, and font families to try in
  order.
  - Chinese goes by script, then region: `zh`, `zh-Hans`, `zh-CN` →
    Simplified; `zh-Hant`, `zh-TW`, `zh-HK`, `yue` → Traditional. Japanese
    and Korean have their own; anything else uses the default font.
  - Right to left: `ar`, `he`, `fa`, `ur` and others, or an `Arab`/`Hebr`
    script subtag.
  - Windows names were checked against `C:\Windows\Fonts` (Microsoft
    YaHei, JhengHei, Yu Gothic, Malgun Gothic). macOS (PingFang, Hiragino,
    Apple SD Gothic Neo) and Linux (Noto Sans CJK) names are unchecked.
- `tolmachuk-gui` uses the crate and behaves as before.
  - It shows the phase (Phase 4) and why a daemon it started exited.
  - It shows the banner "Languages, models and devices are set in Tolmachuk;
    other changes here are kept." when `managed_by_app`. Nothing writes
    `app.toml` before Phase 6, so the banner cannot appear yet.

Tests:

- `Conversation`, fed sequences recorded from stub sessions of each chain
  (cascade, `ast`, S2S) run in the test, with lines from a `LineStore`:
  - lines first and events first give the same three lines;
  - partials grow, then the daemon's line replaces them, also against a
    late partial;
  - orphan partials are dropped; a line without translation is kept;
  - a restarted daemon (new pid) adds its lines after the old ones, and its
    replayed history is ignored.
- `runner`: the JSON lines of `models download --json` (`start`,
  `skipped`, `progress`, `verifying`, `unpacking`, `installed`, `done`, and
  a `start` with no packages, an `error`, a line that is not JSON), checked
  against what `ModelsEvent` serializes to; the failure message.
- `app.toml` round trip; `managed_by_app`; fonts and direction; every
  catalogue language uses the default font, left to right.
- `apps/tolmachukd/tests/restart.rs`, with the real `tolmachukd` (stub engines,
  null endpoints, its own pipe or socket): launch until `running`; a second
  launch exits with code 1 while the first keeps running; `restart` gives a
  new pid; a stop exits with 0; the log file is written. Run on Windows
  only; on unix `control_server` connects to an existing socket first and
  refuses when it answers (removing it only when stale), so the same is
  expected there.
- `tolmachukd run` now also logs a fatal error before exiting, so an app that
  sends stderr to null finds why in the log file.

### Phase 6. The simple app: setup, start and stop, close guard, L

**Built on 2026-12-19 and tried on Windows only.** The Mac checks below
and the static check (Phase 8a) are still to do. What follows describes
what was built.

`apps/tolmachuk`, binary `tolmachuk`, built on Slint 1.19 (see Decisions). It
starts the `tolmachukd` found next to its own executable, and *Advanced
settings…* starts `tolmachuk-gui -c <config>` from the same folder. In a
release build it is a Windows GUI program (no console).

- `src/flow.rs`: the app's decisions in plain Rust, with tests. It decides
  what to show on launch, the setup steps and when each can be left, what
  *Apply* and the close button do, the device choices, and the state line.
- `src/strings.rs`: the texts built in Rust. Texts in `ui/app.slint` are
  marked `@tr(...)`, so both are ready for translation (Phase 10).
- `src/main.rs`: the `App` state and the wiring. A 250 ms timer polls the
  daemon link, the device list and the download.

On launch (`flow::launch`):

- `app.toml` has settings → the main window.
- `app.toml` records that the hand config was kept → the main window
  (Settings read-only).
- No config → setup.
- A config that `read_back` understands → its settings are adopted and
  saved in `app.toml`, then the main window.
- A config made by hand → a choice: *Set up automatically* (the file is
  kept as `config.toml.bak`) or *Keep my settings*.
- A daemon already running is attached to and shown. If it runs another
  config (`Status.config_path`), a banner says so and offers *Restart with
  my settings*.

Setup: a welcome (what the app does, with a picture), then Languages,
Directions, Sound, Models, Ready. The Sound step offers
"The call (Tolmachuk virtual …)", "My … (system default)" and the system's
devices (names containing "tolmachuk" are left out). A chosen device that is
missing shows as "(not connected)". The Models step lists the packages
(role, name, languages, size, licence and source links) with free disk
space, downloads them through `tolmachukd models download --json` with a
bar per package, and Next waits until all are installed. The last button,
*Start translation*, writes the config and `app.toml`, then starts the
daemon.

Main window: Start/Stop with a coloured dot, the phase text and its hint
(errors in red with their hint). Three tabs:

- *Conversation*: see Phase 7.
- *Settings*: the setup pages in one page. *Apply* is active only when
  something changed and every model it needs is installed (a config
  naming missing models would only fail to start). The Models block, with
  *Download*, then shows above the buttons. *Apply* saves, then restarts
  translation if it is running. If the config was edited since the app wrote it, *Apply* asks
  *Keep my changes* or *Reset*. If the config cannot be read back, the
  page is read-only and says "customized in Advanced settings". *Reset to
  automatic setup* and *Advanced settings…* are below it. *Models and storage* lists the
  installed packages, marks those in use, and can delete the others.
- *About*: version, the models' attributions, and Slint's `AboutSlint`.

Close guard (`flow::close`): when translation runs, closing asks *Stop
translation and close*, *Keep running* or *Cancel*, with "Don't ask
again". The answer is stored in `app.toml` (`close_while_translating`).
During a download it always asks (*Stop the download and close* or
*Cancel*), with no "Don't ask again". *Keep running* leaves the daemon
running. The next launch attaches to it.

Config files (`tolmachuk_client::settings`):

- `write_config` generates the config (`setup::generate`, with the old
  file as `previous` when *Keep my changes*, otherwise a `.bak` copy
  first), writes it atomically and returns its SHA-256 for `app.toml`.
- `config_state`: Missing, Ours (the hash matches), Edited, or Foreign.
- `setup::CONFIG_HEADER`, `config_text` and `backup_path` moved from
  `tolmachukd setup` into core so the app writes the same file.

For development and tests:

- **Dev catalogue.** `TOLMACHUK_CATALOG=config/dev-catalog/catalog.toml`
  replaces the built-in catalogue. Its packages are `stub` engines with
  tiny files under `config/dev-catalog/files`. URLs are `file://{here}/…`
  (`{here}` is the catalogue's folder, and only a dev catalogue may use
  `file://`). Setup, download, start and stop then run in seconds.
- **`TOLMACHUK_SOCKET`** replaces the default control socket (a config's
  `control_socket` still wins). A second app and daemon can then run
  beside the ones in use.
- **`TOLMACHUK_SHOT=<folder>`** writes PNG snapshots of the setup steps, the
  main tabs, a failed start, the close guard and the hand-config choice,
  then exits.

Tried on Windows, with the dev catalogue, a scratch config,
`TOLMACHUK_MODELS` and `TOLMACHUK_SOCKET`: setup (only what I say), download,
start, the close guard with *Keep running* and with *Stop translation and
close*, a new launch that attached to the running daemon, Stop, closing
without a question, and *Apply* turning on when a choice changes. Built
but not yet tried by hand: *Apply* restarting a running daemon, the *Keep
my changes* / *Reset* question after a hand edit, the download variant of
the close guard, and the *Restart with my settings* banner.

Still to do:

- On a Mac (Apple Silicon): check that the default renderer (femtovg on
  OpenGL) is sharp on Retina screens, or try Skia on Metal. Check that ⌘Q
  and the app menu's Quit reach the close guard (winit's default Quit may
  not). Check the app menu and a native `MenuBar`, and that `rfd` opens
  the save panel (not used yet). Linux (fontconfig, Wayland, X11, the
  portal dialog) comes before Linux packages.
- The static check (Phase 8a) before the download. Today the Models step
  shows only the free disk space.

Tests: `flow.rs` (launch, steps, partners, *Apply*, the close guard,
device choices, the state line), `strings.rs` (sizes, labels),
`settings.rs` (`write_config` keeps or resets, `app.toml` round trip), and
`models.rs` (the dev catalogue loads, its files match, ru/en picks the stub,
and the normal parser refuses `file://`).

### Phase 7. Conversation view, M

**Built on 2026-12-19 and tried on Windows only.** What follows describes
what was built.

The rules are in `apps/tolmachuk/src/transcript.rs`, plain Rust with tests.
`row(line, show, tz)` gives what the view shows for one
`tolmachuk-client::ConvLine`:

- **Who and when.** *Me* (blue) for an outgoing session, *Them* (green)
  for an incoming one. A line without a direction (an older daemon, a
  hand-written session) counts as mine only in the session named
  `me-to-them`. The time is local, `14:03:12` (`chrono`).
- **The language switch**, *Show in: My language | Their language*. In my
  language, my lines show what I said and theirs their translation. In
  theirs, it is the other way round.
- **Greyed text.** Text the daemon has not finalized yet is greyed. While
  a phrase waits for its translation, the view that wants the translation
  shows the original, greyed. S2S gives no source text, so its
  translation stands in for it.
- **Unspoken phrases.** The daemon now marks a line `skipped` when
  translation fell too far behind and a part was not spoken
  (`EventKind::Skipped`; a new `Line` field with `serde(default)`, left
  out of the JSON when false; `LineStore` and `Conversation` keep it).
  The view adds "Not spoken: the translation fell too far behind", or
  "Partly spoken" when another part was spoken.
- **Font and direction** come from the text's language through
  `tolmachuk-client::text::style`: the first font family for Chinese,
  Japanese and Korean, and right alignment for right-to-left languages.
  This was tried in the spike, not with real lines in the app: the
  catalogue has no such language yet.

The view (`ui/app.slint`):

- A `ListView`, one rounded row per phrase. The text is a read-only
  `TextInput`, so part of a line can be selected and copied. A selection
  across lines is not possible: that is what *Copy all* is for.
- One `VecModel` for the app's life, changed in place (`sync_rows`). A
  new revision of the conversation replaces only the rows that changed,
  adds new ones at the end and drops those the cap removed from the
  front. A line on screen, and a selection in it, is not rebuilt when
  another line changes (partial translations change the last line
  several times a second).
- It sticks to the bottom while the user is there. Once they scroll up,
  *Jump to latest* appears.
- *Copy all* (`arboard`) and *Save…* (`rfd`, the system's save dialog;
  the file is UTF-8, its default name `Tolmachuk 2026-12-16 14-03.txt`)
  write `to_text`:
  `[14:03:12] Me: …`, one line per finished phrase, in the language the
  switch shows, marked `[not spoken]` or `[partly spoken]`. A phrase with
  no translation, asked for in the translation's language, is written as
  said and marked `[not translated]`. With *Both
  languages* ticked, the other language follows in brackets on the next
  line. Phrases still being heard are left out.
- *Clear* asks first. It empties the view only. Lines cleared stay away
  even when the daemon changes them afterwards (their final translation,
  `spoken`) or a late partial arrives: `Conversation` remembers, per
  session and daemon run, the last utterance cleared. The daemon keeps
  its lines, so the next launch of the app (attaching to a running
  daemon) shows them again.
- *Save…* opens the dialog without holding the app's state: the dialog
  runs its own event loop, and the app's timer keeps running in it.
- The tab opens on Start. Lines stay after Stop and across restarts
  within one run of the app.

Tried on Windows with a hand-written scratch config (synthetic speech in
real time, stub `ast`, no output), which also tried *Keep my settings* on
launch:

- lines arrive live;
- the switch flips them;
- the list follows the newest line;
- Clear asks, empties the view, and new lines keep coming;
- Clear during a run leaves only phrases heard after it;
- the lines stay after Stop.

Not tried by hand: *Copy all*, *Save…* (they would have used the user's
clipboard and opened a dialog over their work; `to_text` and the file
name are tested) and selecting text in a line while new lines arrive
(the computer-use tools cannot drag in a background window). `TOLMACHUK_SHOT` adds snapshots of both views (with
made-up lines: a phrase waiting for its translation, one not spoken) and
of the Clear question.

Still to do:

- On a Mac: the save panel (`rfd`), the clipboard, and the CJK fonts with
  real lines.
- On Linux, before Linux packages: Noto CJK through fontconfig, and the
  portal or GTK dialog.
- Each new language goes into the app only after the spike's Text test
  page shows it correctly on macOS and Windows.

Tests:

- `transcript.rs`:
  - the switch, for both kinds of line;
  - greyed text: waiting, partial, S2S;
  - who said it when a line has no direction;
  - the marks;
  - times in two time zones, and the file name;
  - the text file, with and without *Both languages*.
- `event.rs`: `skipped` from a `Skipped` event, before or after its
  line, and the JSON without it.
- `conversation.rs`: `skipped` from the line or the event, and a later
  line does not clear it; cleared lines stay away after later changes
  and partials, while new phrases and a new daemon's lines show.
- `main.rs`: `sync_rows` keeps rows in place (growth, the cap, a line
  gone from the middle, clearing).

### Phase 8. Computer check, M

**Built on 2026-12-20 and tried on Windows only.** What follows describes
what was built.

**a) Static, before the download.** `tolmachukd sysinfo [--json]`
(`tolmachuk_core::check::SysInfo`, `Models::sysinfo()` in `tolmachuk-client`)
reports:

- memory, total and free, and the processor with its cores (the
  `sysinfo` crate);
- the GPUs this build of `tolmachukd` can run models on: llama.cpp's own
  device list (`tolmachuk_llama::gpu_devices`, through
  `llama_cpp_2::list_llama_ggml_backend_devices`), with the backend
  (Vulkan, Metal), memory and whether it shares the computer's memory. A
  build without llama.cpp says "not known": a Vulkan loader on the system
  proves nothing about the build;
- free space in the models folder;
- every program a package needs, found or not. `check::find_program`
  looks for it the way the engine runs it (`PATH`, `.exe` on Windows,
  then Homebrew's folders on macOS, where an app started from Finder has
  no Homebrew on its `PATH`); `espeak.rs` now uses the same function.

`check::static_check(set, space, sys)` compares that with the model set:
too little disk space for what is still to install (downloads plus what
archives unpack to, `Package::space_to_install`) blocks *Download*; more
memory than the computer has, or than is free now, is a warning; a
missing program is reported with how to get it (`check::how_to_get`). The
app shows these under the model table, on the Models step and in
Settings. Phase 4's startup hint covers the same failures at run time.

**b) Measured, after the download.** `tolmachukd selftest [--json]
[--runs 2] [--warmup 1]`:

- loads the config's engines once, as `run` does, and opens no audio
  device and no control socket;
- measures each enabled session on its own (warm-up passes first), then all
  of them at the same time on threads, as when both people speak;
- uses `bench`'s measuring: `engines_of`, `load_engines`, `hearing`,
  `spoken` and `measure` moved into shared functions (`bench --say`
  printed the same output before and after, apart from the timings);
- per session it reports the real-time factor of the hearing stage (the
  `ast` model, or ASR plus MT), the median delay from the end of speech to
  the first translated sound (VAD silence wait + first piece + TTS first
  audio), the TTS numbers, and what it heard and translated;
- a direct S2S session is reported as not measured, and so is a session
  whose test speech gave no translation: an empty result would look fast;
- prints progress lines and a report (`SelftestEvent`: `loading`,
  `measuring`, `report`, `error`).

Test speech, in order: a recording `<lang>.wav` in `TOLMACHUK_TEST_SPEECH`
or in `test-speech` beside the executable; a built-in sentence
(`check::test_sentence`, every voice language in the catalogue has one, a
test checks) spoken by a voice of the config that speaks the session's
language (in a two-way setup, the other direction's voice); else, in a
one-way setup whose only voice speaks the target language, a stand-in:
the target language's sentence, which the model translates the other way
while that voice says the target sentence. The first version told the
model the stand-in was in the source language; Gemma then repeated it
and the direction came out as "not measured", which a real one-way run
showed. **The recordings are still to
make**: a few seconds per language, recorded by us so we own them. Until
then the speech is synthesized, which suits the timing but is cleaner
than a real microphone.

**c) Verdict in `tolmachuk-core`.** `check::verdict(results, lighter)` gives
pass, borderline, fail, or *not measured* (never a pass), the reasons as
data, and suggestions:

- the speed that counts is the one with every direction running (both
  people may talk at once); the delay is the one of each direction alone
  (one person at a time, as in most conversations), so the headline does
  not promise the worst case;
- real-time factor 1.0 or more fails (it falls further and further
  behind); 0.7 or more is borderline (the gate of `s2s-evaluation.md`);
- a delay over 5 s from the end of speech to the sound is borderline. That
  threshold is provisional, chosen here: it is to be calibrated on the
  reference computers (an Apple Silicon Mac, then the i5 laptop);
- suggestions: one direction only, when a direction alone passes; closing
  other programs; a lighter model set, when the catalogue has a package
  of the same role for the same languages that needs less memory
  (`lighter_available`; there is none today, since E2B is the lightest).
  A GPU or the cloud come later.

The words are the clients' (`print_report` in `tolmachukd`, `strings.rs` in
the app). Choosing E4B over E2B from these numbers is not built: it needs
E4B measured the same way first.

**d) In the app.**

- A setup step *Check* between *Models* and *Ready*, with *Check now*;
  *Next* reads *Skip* until there is a result. In Settings, *Check this
  computer again*.
- The check runs on the settings being edited: the app writes them to
  `computer-check.toml` beside the config (the same generator) and removes
  it when the check ends. A config written by hand is checked as it is.
- It runs only with every model installed and no download running. While
  translation runs it asks first, stops translation, and starts once the
  daemon is gone. *Start translation* is disabled while it runs.
- Progress bar and the phase in words; *Cancel* kills it. Closing the
  window cancels it too: nobody would see the result, and it would keep
  the processor busy unseen.
- The result is kept in `app.toml` (`computer_check`) with the packages
  and processor it ran on (`check_key`); another model set or computer
  shows "Not checked yet."
- `TOLMACHUK_SHOT` adds the check step, made-up pass, borderline and fail
  results, a check running, and the Models step with warnings.

**Measured on the i5-1335U** (Windows, Iris Xe through Vulkan, on mains
power, no power events), the user's ru ↔ en config with Gemma 4 E2B,
Kokoro (en) and Piper (ru), on the built-in sentences (about 5 s each):

| | real-time factor | sound after speech ends |
|---|---|---|
| ru → en alone | 0.51–0.52 | 3.1–3.5 s |
| en → ru alone | 0.57–0.58 | 2.7–2.8 s |
| ru → en, both at once | 0.88–0.94 | 6.6–7.2 s |
| en → ru, both at once | 0.97–1.00 | 6.2–6.7 s |
| ru → en only (a one-way set, stand-in speech) | 0.59 | 3.8 s |

Both translations were right ("Good afternoon. I would like to discuss
the delivery time and price of the second order."). Verdict: borderline,
with "one direction only" offered. en → ru with both at once is right at
the fail line (0.99–1.00), so on this laptop the verdict can flip between
borderline and too slow from one run to the next. The one-way set (only
Kokoro, no Russian voice) passes, so "one direction only" is real advice
here. Both at once is slower than the 0.37
and 0.43 of `s2s-evaluation.md`: there the sentences were longer and no
TTS ran beside the model; here both voices synthesize on the processor
while the two `ast` sessions share the GPU. Which of these costs most is
not measured yet. One laptop is a data point, not a calibration.

The whole two-way check took 65–87 s, the one-way one 43 s, not the half minute planned: about 14 s to
load and to synthesize the test speech, then 4–8 s a pass, mostly the full
synthesis of the translation. The app says "about a minute".

Tried:

- `tolmachukd sysinfo` and `selftest` on the real config above, four times,
  and once on a one-way copy of it;
- `selftest` on a config that `tolmachukd setup` wrote from the dev
  catalogue's stub packages (the same generator the app uses);
- the app's screens through `TOLMACHUK_SHOT`.

Not tried: pressing *Check now* in the app. The Tolmachuk window came to the
front, and background control stops then. The stop-translation question,
Cancel, the progress bar with a real run and the kept result are untried
by hand.

Still to do:

- the recorded test speech;
- calibrating the thresholds on a Mac, then on the i5;
- measuring E4B the same way, then choosing between E2B and E4B from the
  numbers;
- a shorter check: fewer passes, or TTS measured on the first piece only.

Tests:

- `check.rs`: the verdict table; *both at once* counts; *one direction*
  offered only when one passes alone; what was not measured never passes;
  the static check; JSON round trips; a test sentence for every voice; a
  lighter set.
- `selftest.rs` with stub engines: both directions alone and together, a
  cascade, a direct S2S session not measured, an empty translation not
  counted.
- `runner.rs`: `selftest --json` lines parse. `settings.rs`: a report in
  `app.toml` survives TOML; the key changes with packages or processor.
- `flow.rs`: when a check may start; the new step. `strings.rs`: the
  verdict and warning texts.

### Phase 9. Audio routing help and checks, M

**Built on 2026-12-20; tried on Windows only.** What follows describes what
was built.

**Input levels** (left over from Phase 4):

- `tolmachuk_core::level`: `PeakMeter` holds the loudest chunk's RMS level
  and lets it fall 20 dB/s. A client that asks twice a second still sees
  a syllable said in between. The floor is -100 dBFS, never `-inf`, which
  JSON cannot carry.
- The capture stage measures every chunk it reads, before resampling, and
  falls while the device delivers nothing.
  `SessionHandle::input_level_dbfs()`; the daemon copies it into
  `SessionStatus.input_level_dbfs` every 50 ms. Older daemons leave it
  out (a test parses the old shape).
- Tried: a scratch daemon on its own pipe, `synthetic` input and `null`
  output, reported about -16 dBFS while the test speech played and fell
  towards -33 in its pauses.

**Tolmachuk's devices** in `tolmachukd devices [--json]`:
`DeviceList.virtual_devices { mic, speaker }`, each `ready`, `missing`,
`broken { problem }` or `while_translating`; `None` when the build cannot
tell (no device support, an older daemon), and then the app warns of
nothing.

- **Windows.** Both endpoints of the driver carry "Tolmachuk Virtual Audio
  Device" in their name (`VirtualDevices::by_name`, told apart by
  input/output: Windows may rename the first part). The microphone must
  also open `\\.\TolmachukVAD` and speak this build's protocol, else
  `broken` with the reason ("reinstall the driver").
- **macOS.** The plug-in's devices by their exact names, "Tolmachuk Mic" and
  "Tolmachuk Speaker". Not tried: unit tests only.
- **Linux.** `while_translating`: PipeWire makes them while the daemon
  runs.
- Tried on this computer, where the driver is installed: both `ready`.
- Opening `\\.\TolmachukVAD` for the check is harmless while a daemon feeds
  the driver: the control device is not exclusive, and opening and
  closing a handle does nothing in the driver (`tolmachukctl.cpp`).

**Checks** (`flow::route_notes`, the operating system passed in, so all three
are tested on Windows), shown on the Sound step and in Settings above the
device choices:

- the call is chosen but Tolmachuk's device is missing: say which way stops
  working, how to install it, and that in-person use works until then;
  the choices are not changed. "How to install" names the source folder
  (`drivers/windows/tolmachuk-vad`, `drivers/macos/tolmachuk-audio`) for now:
  a placeholder until the installer (a prerequisite, M4) ships the driver;
- the device is there but cannot be used (`broken`), with the reason;
- Linux: the devices appear while translating ("start translation, then
  choose “Tolmachuk Mic (translated)” in the call app");
- a choice is "the system default" while the system's default device is
  Tolmachuk's own: Tolmachuk would hear itself, or speak into the call. This
  is a loop, not a cosmetic issue, and is checked on every system;
- on Windows also a Tolmachuk device as the system default when no choice
  uses it (Windows makes newly installed devices the default): other
  programs hear nothing, or play where nobody hears. On macOS a Tolmachuk
  default can be on purpose (an app with no speaker setting), so it is
  not reported;
- **both directions listen to the same microphone** (the defaults, or the
  default and the same device by name): each would translate everything
  said; translate one direction at a time, or use a second microphone.
  This is the "not handled" case of the original plan, now reported.

**Where the devices go in the call app** (`src/routing.rs`): one general
hint per device, with that system's names of Tolmachuk's devices.

- Under *What I say*: in the call app's audio settings, choose Tolmachuk's
  microphone. Under *What they say*: choose Tolmachuk's speaker. On Windows
  the speaker hint adds *Settings › System › Sound › Volume mixer* for an
  app without its own speaker setting.
- On macOS such an app needs the Mac's output set to Tolmachuk Speaker, so
  the hint also says to choose your headphones in *Speak to*. Otherwise
  the default-device check above fires.
- On macOS, *What I say* also explains the microphone permission (System
  Settings › Privacy & Security › Microphone).
- **No help per call app (removed 2026-12-21).** A *Call app* choice
  (Zoom, Teams, Meet, Discord, Telegram, WhatsApp) with a text for each
  looked redundant in the team's tests: the general hint says the same.

**Level meters** on the main screen while translating (`flow::meters`), one
per running session:

- *What you say* shows "We hear you";
- *What they say* shows "The call's sound reaches Tolmachuk", or "We hear
  them" when it listens to a microphone;
- each shows "Quiet" below the VAD's default threshold (-45 dBFS). The
  generator does not write `min_level_dbfs`, so the meter and the VAD
  agree, except in a config where it was changed by hand;
- the bar spans -60 to 0 dBFS and moves smoothly between the 2 Hz
  updates.

Other changes:

- The Sound step scrolls.
- `TOLMACHUK_SHOT` adds the Sound step with made-up warnings and the main
  screen with meters.
- The snapshots of the real Sound step (devices of this computer) show the
  help and no warnings, as expected.

Not tried:

- the meters in the live window with a real microphone;
- a missing or old driver on a real computer (only unit tests and made-up
  snapshots);
- anything on macOS or Linux.

Tests:

- `level.rs`: dBFS, hold and fall.
- `control.rs`: the old JSON shapes; matching by name on Windows and on
  macOS.
- `flow.rs`: route notes for a missing, broken or Linux device, only for
  directions in use; Tolmachuk as the default for a choice and for the
  system (Windows only); one microphone for both directions; meters.
- `routing.rs`: every app has both texts for every system, with no
  placeholder left.
- `strings.rs`: the note texts.

### Phase 10. Polish, S or M each

**Built on 2026-12-20; tried on Windows only.** Summary of what was built
(the plan follows it):

- **About**: installed models with license and source links, libraries
  from `apps/tolmachuk/data/libraries.toml` (`src/credits.rs`), Slint's
  `AboutSlint`, and since 2026-12-22 Tolmachuk's own license (GPL-3.0-or-later)
  with a link to its source. Still
  for the installer: the Rust crates' MIT/Apache notices, and eSpeak NG's
  source offer if it is bundled.
- **App translation**: English, Ukrainian, Russian, Czech, Polish,
  German, French, Spanish. Slint's bundled
  translations from `apps/tolmachuk/translations/<lang>/LC_MESSAGES/tolmachuk.po`
  serve both `@tr` and the Rust texts (`src/i18n.rs`, `tr`/`trf` with named
  placeholders, a decimal comma outside English). The choice is in
  Settings › Language (`app.toml` `ui_language`), else `TOLMACHUK_LANG`, else
  the system's language. A test checks that every text has all
  translations with the same placeholders. The uk, ru, cs, pl, de, fr and es texts
  are a machine-written first draft, not yet reviewed. Daemon error texts
  stay English.
- **Tray icon** on Windows and macOS (`src/tray.rs`, `tray-icon`): Show,
  Stop, Quit; the icon shows when translation runs. Closing the window
  hides it only when translation keeps running, autostart is on, or the
  person chose Settings › "Keep Tolmachuk in the tray when I close the
  window" (`app.toml` `keep_in_tray`; `flow::after_close`), else the app
  quits. Not on Linux.
- **Autostart** (`tolmachuk_client::autostart`): the Run key on Windows, a
  LaunchAgent on macOS, an XDG autostart entry on Linux, each starting
  `tolmachuk --hidden`. Not turned on in a live test.
- **Model choice per slot** where the catalogue has two or more
  (`Catalogue::alternatives`, `flow::package_choices`); a choice equal to
  the recommendation is not kept.
- **Models on another drive**: Settings › Models folder (`app.toml`
  `models_dir`), passed to `tolmachukd` as `TOLMACHUK_MODELS_CHOSEN`. The
  system folder is still searched, so installed models stay usable.
  `TOLMACHUK_MODELS` still overrides both and means that folder alone.
- The conversation's export buttons moved below the list, so the window
  fits its minimum width in every language.
- **One app per user** (`tolmachuk_client::single`): the app listens on a
  pipe or socket named after the daemon's with `-app` added (so
  `TOLMACHUK_SOCKET` keeps a test app apart). A second start tells the first
  to show its window and quits; one started `--hidden` (autostart) quits
  without showing anything. On Windows the second start lets the first come
  to the front (`AllowSetForegroundWindow`). Tried on Windows: a minimized
  window was restored and brought in front of another app. On Unix a
  socket left by a crash is replaced. Not tried on macOS.

- **About and Licenses page.**
  - Installed models with license, link and attribution (required for
    CC-BY models such as Canary-1B-v2). Gemma 4 is Apache-2.0.
  - Libraries: sherpa-onnx, ONNX Runtime, llama.cpp, and espeak-ng with its
    source offer.
  - Slint's `AboutSlint` widget (not required under the GPL, section 6).
- **App translation.** English first, then Ukrainian, Russian, Czech, Polish,
  German, French and Spanish.
- **Menu bar icon on macOS, tray icon on Windows** (`tray-icon` crate), so
  *Keep running* has a visible place; an autostart option (a login item on
  macOS).
- **Model and voice choice** per slot, e.g. "more accurate, but needs a
  stronger computer".
- **Models on another drive.**

### Prerequisites outside the GUI

An average user's install also needs these. No GUI work replaces them. macOS
comes first.

- **macOS build and GPU.** Build and run `tolmachukd` with every engine on
  Apple Silicon:
  - llama.cpp on Metal: built by default on Apple (llama.cpp's CMake turns
    it on; `tolmachuk-llama`'s `metal` feature changes nothing), used when an
    engine sets `gpu_layers`. It ran TranslateGemma 4B at 0.4 s a sentence
    on an M4 Pro, against 0.55 s on its CPU (`docs/models.md`). Gemma 4
    E2B runs there in the team's live tests (2026-12-19); E2B and E4B are
    still to be measured (`ast-plan.md`, A1);
  - sherpa-onnx with the CoreML provider: already in the macOS release
    libraries; no faster than the CPU for Kokoro, so the CPU stays the
    default.

  Then measure with `tolmachukd bench`. Already working: the build on Apple
  Silicon (Command Line Tools, Homebrew `rustup cmake pkg-config
  espeak-ng`), the `@loader_path` rpath for the sherpa-onnx dylibs, Core
  Audio devices through cpal, the control socket in `$TMPDIR`, and
  espeak-ng found in Homebrew's folders when an app started from Finder has
  no Homebrew `PATH`.
- **macOS virtual audio devices.**
  - "Tolmachuk Mic" and "Tolmachuk Speaker" come from our own AudioServerPlugIn,
    `drivers/macos/tolmachuk-audio`: a user-space Core Audio driver with two
    loopback devices, written from Apple's headers (BlackHole is GPL-3.0).
    It runs in coreaudiod on the development Mac (ad hoc signed, installed
    with `install.sh`), passes the real-device tone test, and carries
    translations both ways between `tolmachukd` sessions. Still to do: a live
    call in Zoom and in a browser.
  - The daemon side is done: the virtual endpoints play into / record from a
    loopback device by name (`device`, default the plug-in's two names), and
    `tolmachukd check` refuses one device for both directions.
  - It is installed into `/Library/Audio/Plug-Ins/HAL`, which needs an
    administrator, and Core Audio then reloads it. For users the app does it
    (2026-12-22): the plug-in ships in `Tolmachuk.app/Contents/Resources`,
    and the Sound step offers "Install audio devices" (or "Update") when the
    call is chosen and the device is missing; macOS asks for the password.
    Settings offer "Remove audio devices". Not yet tried with a real
    password dialog on a clean Mac.
  - For *Listen to the call*, Core Audio process taps (macOS 14.2 and later)
    could record the call app's output without a virtual speaker. To
    evaluate.
- **macOS signing, notarization and permissions.**
  - Developer ID signing and notarization for the app, `tolmachukd` and the
    plug-in.
  - The hardened runtime, with the audio-input entitlement.
  - `NSMicrophoneUsageDescription` in the app's `Info.plist`.
  - `tolmachukd` lives inside the app bundle. Check that the microphone
    permission granted to the app covers the daemon it starts.
- **Windows driver signing.** The driver is test-signed and needs Windows test
  mode. Average users need a production-signed driver (attestation signing
  through the Microsoft Partner Center, which needs an EV certificate). They
  also need an installer that adds the driver without making Tolmachuk devices
  the defaults.
- **espeak-ng** for Piper voices, on every platform. Either bundle it as a
  separate program (GPL-3.0: ship its license and a source offer, never link
  it) or install it as a component. The app's readiness check reports
  whether it is there. macOS (2026-12-22): bundled. `scripts/macos/build-espeak.sh`
  builds 1.52.0 from its pinned source (static, no audio output); the app
  holds the program in `Contents/MacOS`, its data in
  `Contents/Resources/espeak-ng-data` (`ESPEAK_DATA_PATH`, set by
  `espeak.rs`), its license and source note in `Contents/Resources/espeak-ng`;
  the source archive is published with every `.dmg`. Linux (2026-12-25): the
  packages depend on the distribution's `espeak-ng`. Windows: to do.
- **Installers and packages** with `tolmachuk`, `tolmachukd`, `tolmachuk-gui` and
  the sherpa-onnx and ONNX Runtime libraries:
  - macOS: `Tolmachuk.app` in a `.dmg`, built, signed and notarized by
    `scripts/macos/package-dmg.sh` (Apple Silicon only); the app installs the
    audio plug-in itself, so there is no `.pkg`. Still to do: an app icon,
    the DMG window's layout;
  - Windows: MSI or MSIX, code-signed for SmartScreen;
  - Linux: a `.deb` and an `.rpm` (x86_64, with Vulkan), built by
    `scripts/linux/package.sh`. Still to do: package repositories or a
    Flatpak, so that updates arrive by themselves.
- **Updates** of the app and, later, of the catalogue (a signed catalogue
  file).

## 5. Milestones

| milestone | phases | result |
|---|---|---|
| M0 Daemon on speech → translated text | `ast-plan.md`, A1–A6 | `tolmachukd` translates with Gemma 4 and our TTS in live calls on macOS and Windows, and the cascade is gone. Phase 1's schema, recommender and `models pin` were built alongside it (2026-12-19) |
| M1 No hand-written config | 1, 2, 3 (done 2026-12-19; not tried on macOS) | `tolmachukd models download` and `tolmachukd setup --mine ru --theirs en` give a working setup on macOS and Windows, without bash or editing TOML |
| M2 Friendly daemon | 4, 5 | Loading and failed states, readable errors, a conversation store; `tolmachuk-gui` on the shared client |
| M3 Simple app, first version | 6, 7 | Setup, download, Start and Stop, the conversation, the close guard |
| M4 Ready for non-developers | 8, 9, 10 and the prerequisites | Computer check, routing help, Licenses page, installer |

## 6. Decisions

| question | recommendation | alternative |
|---|---|---|
| Separate app or a mode | A separate binary, `tolmachuk`. `tolmachuk-gui` stays and opens from Settings › Advanced | One binary with a hidden advanced mode |
| Toolkit | **Slint 1.19**, decided, under its GPL-3.0 option (below). Its text layout handles right-to-left languages, which egui's cannot. Memory is the same and CPU about the same | egui 0.38 was the alternative: MIT/Apache, the toolkit of `tolmachuk-gui`, half the binary size, a faster first frame, but no bidi. Tauri was ruled out |
| Who downloads | A `tolmachukd models … --json` child process, as with `devices --json`. It works without the GUI and keeps HTTP and archive code out of it | A downloader crate linked into the GUI: progress in-process, no child to manage |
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
  Phase 5 has `tolmachuk-client::text`.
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

License: decided. Tolmachuk is GPL-3.0-or-later (2026-12-22), so the simple app
uses Slint under its GPL-3.0 option, which has no limit on embedded systems and
needs no `AboutSlint` widget (kept as a courtesy). Until then it was the Slint
Royalty-free License 2.0.

## 7. Risks

- **macOS is the main platform and the least ready.**
  - Slint has been tried on a Mac only in snapshots; Phase 6 starts there.
  - Gemma 4 E2B runs on the Mac in live tests (2026-12-19), but its
    latency and memory there are not measured (`ast-plan.md`, A1). The TTS
    runs on its CPU. Phase 8 thresholds are calibrated there.
  - Our audio plug-in runs on the development Mac but has not been in a
    real call yet, nor on a clean Mac with a signed installer.
  - Signing, notarization and the microphone permission need an Apple
    Developer account and testing on a clean Mac.
- **Linux comes last.** Slint on Linux is untried too; Linux packages wait
  until macOS and Windows work.
- **Text display.** Han text needs a font picked by language, and
  right-to-left lines need alignment set by the app. Check each language on
  real text, on macOS and Windows, before offering it.
- **Two GUIs on one config file.** Handled by owned fields plus the hash, but
  this needs tests and a clear banner.
- **Model URLs move** (GitHub releases renamed, Hugging Face files replaced).
  Pinned revisions and checksums fail loudly, `models pin` pins again, and
  the mirror override helps.
- **Large downloads on slow connections.** Resume, sizes shown up front, and
  an import path for computers without internet.
- **Model licenses.** Each package's license is checked before it is marked
  as tested; Piper voices each have their own MODEL_CARD. Gemma 4 is
  Apache-2.0. The Russian voice (Piper irina) has a dataset of unknown
  license (Phase 1): clear it up or replace the voice before shipping. The Gemma Terms of Use, which bind the product through
  TranslateGemma, go with the cascade.
- **Speech → translated text is new in the daemon.** Live tests on Windows
  and macOS work well (2026-12-19), and synthetic short replies passed the
  soak. ru ↔ uk, real people's short replies and 30-minute calls are not
  tested yet (`ast-plan.md`, A1 and A5). The source text appears only when
  a phrase ends.
- **Startup time.** Models take seconds to load. Without the Phase 4
  progress, users will click Start again.
- **Echo.** Echo cancellation removes Tolmachuk's own sound from the
  microphone (`tolmachuk-aec`, on by default); the call's original or other
  programs played through speakers are not removed. Not yet tried in a
  live call: until it is, the hint still recommends headphones.

## 8. Docs to update along the way

- `README.md`: the "What is real" table, Quick start (`tolmachuk`, `tolmachukd
  setup`, `tolmachukd models`), the crates table. A macOS section (build,
  Metal, the audio plug-in, permissions) goes before the Linux and Windows
  ones, in the platform order.
- `docs/models.md`: a test checks that it has a row for every package (done
  in Phase 1); the new models folder on Windows.
- `CLAUDE.md`: the new crates; new model families go into
  `config/model-catalog.toml`; the simple app (Slint) and `tolmachuk-gui`
  (egui) share `tolmachuk-client`, which stays free of both toolkits. The
  platform order: macOS, then Windows, then Linux.
- With the code of `ast-plan.md`:
  - the README and `CLAUDE.md` describe the `ast` path instead of the
    cascade: architecture, crates, engine kinds and build notes
    (CTranslate2 goes);
  - `docs/models.md` gets Gemma 4 and loses the ASR and MT models;
  - the example configs and `download-models.sh` follow.
