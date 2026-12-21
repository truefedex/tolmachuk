# Moving the daemon from the cascade to speech → translated text

Status: plan, 2026-12-17. Nothing of it is built yet. Sizes as in
[`simple-app-plan.md`](simple-app-plan.md): S = days, M = one to two weeks,
L = several weeks.

## Decision

`tolmachukd` moves from the cascade (ASR → MT → TTS) to `ast` + TTS:

- one model hears the speech and gives both the source text and the
  translation;
- our TTS (Kokoro, Piper) speaks the translation, with early speech and
  catch-up as today.

The cascade's ASR and MT engines, stages, crates and presets go once the new
path works in live calls (step A6).

No direct speech-to-speech model passed the gates, so there is no S2S engine
yet. The `S2sEngine` seam stays, for the cloud service and for later models
(LFM3-Audio with its own TTS, Hibiki).

What the decision rests on (`s2s-evaluation.md`, section 6):

- 24 FLEURS sentences per direction, scored with chrF and WER, on the
  i5-1335U with Vulkan.
- No native review: the team decided that the measurements are enough. Our
  own judgement in en ↔ ru and en ↔ uk comes from live use (step A5).

| chrF (higher is better) | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| Cascade (Nemotron + TranslateGemma) | 57.8 | 55.1 | 51.6 | 49.8 |
| Gemma 4 E2B | 60.0 | 56.8 | 52.5 | 54.4 |
| Gemma 4 E4B | 61.2 | 61.8 | 56.0 | 57.1 |
| Canary-1B-v2 | 56.2 | 54.2 | 57.4 | 55.4 |

| Word error rate of the source text | ru | uk | en |
|---|---|---|---|
| Nemotron 3.5 (cascade) | 16.4% | 23.2% | 15.0% |
| Gemma 4 E2B | 8.7% | 19.8% | 11.8% |
| Gemma 4 E4B | 6.5% | 9.9% | 8.8% |
| Canary-1B-v2 | 6.8% | 13.8% | 6.4% |

## What it gives and what it costs

Gives:

- **Better recognition** in every language measured.
- **Better translation** in most directions. Into English, E2B and Canary
  are level with the cascade, within noise.
- **One runtime less.** CTranslate2, with its slow build, and quickmt go.
  sherpa-onnx stays for TTS only.
- **Fewer packages.** One model serves both directions and every pair it
  handles. The cascade needed an ASR, an MT per direction and a TTS per
  target language.
- **The source text and the translation come from the same model.** With
  Gemma they come in one answer, so `Translation.source` gets filled in.

Costs:

- **No live source text while the person speaks.**
  - Today Nemotron shows partial text as the words come.
  - With `ast`, the source line appears only after the phrase ends. Gemma
    gives it at the start of its answer, before the translation.
  - Canary needs a second pass for it: about 0.9 s more, and about 3.7 s
    when both directions are busy, because a model runs one call at a time.
  - Decided on 2026-12-17: no streaming ASR is kept for live text. A phrase
    appears when it ends.
- **Bigger downloads.**
  - Gemma 4 E2B is 4.3 GB (3.35 GB model and a 0.99 GB audio projector).
  - E4B is 6.1 GB.
  - Canary is 1.1 GB.
- **Latency on the i5-1335U.** From the end of a 9 s sentence to the whole
  translated text:
  - E2B takes 3.6–4.2 s, the same as the cascade with TranslateGemma
    (3.5–4.1 s);
  - E4B takes 6.7–7.4 s;
  - Canary takes 0.8–0.9 s.
- **Speed on the i5-1335U with both directions busy.** E2B's real-time
  factors are 0.62 and 0.71, at the 0.7 line of gate 2, without TTS. E4B
  was not run with both directions: one direction alone already takes
  0.69–0.82. Canary runs at 0.37 and 0.43.
- **Not tested yet:**
  - short replies ("Да", "Ok", "Пока!"): FLEURS sentences are 8–10 s long,
    and short replies are where quickmt failed;
  - ru ↔ uk;
  - the Mac. There the cascade runs at 0.8–1.1 s end to end, and Gemma 4
    has not run at all;
  - live calls, with VAD splits and early speech.

## Engines, in order of how sure their runtime is

### 1. Gemma 4 E2B and E4B, through llama.cpp

- Gemma 4 translates between any two of its languages. The card says "35+"
  without listing them. ru, uk, en and fr work. ru ↔ uk is not measured
  yet.
- License: Apache-2.0.
- **Runtime.** The llama.cpp bundled with `llama-cpp-sys-2` 0.1.161, which
  we already built then, has what Gemma 4 needs (A4 later moved to a newer
  one, for speed):
  - its audio encoder (`gemma4a` in `mtmd`);
  - `llama_lazy_mode` in `llama.h`.
- **`mtmd`.** `llama-cpp-2` has an `mtmd` feature with audio input
  (`MtmdBitmap::from_audio_data`). `tolmachuk-llama` does not enable it yet.
- **Lazy mode is not reachable from Rust.**
  - `llama-cpp-2` keeps its raw model params crate-private and has no setter
    for `lazy_mode`.
  - We need it: it cut E4B from 9.4 GB to 5.1 GB, and E2B from 4.2 GB to
    3.4 GB.
  - The fix is a small patch to the crate, either a `[patch]` of our own or
    an upstream pull request, or a newer release that has the setter.
- **Which model.** E2B is the default for ordinary laptops. E4B is for
  stronger machines and Apple Silicon. The computer check (simple app,
  Phase 8) chooses.

### 2. Canary-1B-v2

- The fastest and the smallest:
  - 0.9 s to the translation;
  - 2.0 GB for both directions.
- en ↔ 24 European languages. There is no ru ↔ uk, so that pair would stay
  on Gemma.
- License: CC-BY-4.0.
- **Its runtime is not settled.** Three routes:
  - **transcribe.cpp** (MIT): a prebuilt library with its own ggml. The
    risk is two copies of ggml in one process, next to our statically linked
    llama.cpp. Windows keeps DLL symbols apart; macOS and Linux may not.
  - **sherpa-onnx**: it runs the smaller Canary-180M-flash. Whether its
    loader takes a 1B-v2 export is not checked. If it does, Canary needs no
    new runtime at all.
  - **ONNX Runtime directly**, with the community ONNX export.

## Steps

| Step | Size | Done when |
|---|---|---|
| **A1. Short replies, ru ↔ uk and the Mac** | S | Gemma 4 E2B and E4B, and Canary, run on three sets. First, our short replies in en, ru and uk ("Да", "Привет!", "Пока!", "Ok", numbers, names, times). Second, FLEURS ru ↔ uk. Third, the FLEURS sets on the M4 Pro (Metal). Failures are written down, with a fix to try: the prompt, a minimum length, or a list of fixed phrases |
| **A2. The `ast` role in `tolmachuk-core`** | S/M | Dry runs and the pipeline tests pass with a stub `ast` engine (details below) |
| **A3. The Gemma 4 engine** | M | `bench` through the `ast` path gives the section 6 numbers again on the i5 for E2B and E4B, within noise, with lazy mode on |
| **A4. Config, tools and downloads** | S/M | Someone can set up the `ast` path with the tools we have today: `check`, `engines`, `bench`, `tolmachuk-gui`, the example configs and `download-models.sh` |
| **A5. Live calls** | S | Both directions run with TTS in a real call for 30 minutes or more, on the Mac (Metal) and on Windows (Vulkan). We judge en ↔ ru and en ↔ uk by ear, and prefer the result to the cascade. Memory with TTS is within 6 GB |
| **A6. The cascade goes** | S/M | The ASR and MT code, crates and presets are removed (list below). The docs describe the `ast` path |
| **A7. Canary-1B-v2** | S to check, M to add | A short link test of each route on macOS and Windows, then an engine on the route that passes. It is the fast option for en ↔ X on weak computers |

Order:

- **A1 runs alongside A2 and A3, and blocks only A6.** The rewrite starts
  now.
- **A1's tools.**
  - The section 6 scripts are kept outside the repository, beside the
    results, in `C:\projects\phlox\ext\e4\scripts` on the Windows laptop.
    They drive `llama-server` and the transcribe.cpp Python binding.
  - They have the temporary folder they ran from written into them.
  - Their memory readings are Windows-only.
  - On the Mac, they need those parts ported, or the run waits for `bench`
    with the `ast` path (A4).
- **If a check fails, the cascade stays for that case.** A1 or A5 may show
  the `ast` path worse than the cascade for a language pair or a platform.
  - Then A6 waits for that case until a fix works: the prompt, a minimum
    length, fixed phrases, or E4B instead of E2B.
  - If E2B with TTS on the i5 goes over a real-time factor of 0.7 or over
    6 GB, the simple app offers one direction only on such computers. Once
    A7 lands, Canary is the other way out.

### A2. The `ast` role

Done on 2026-12-17: the trait, the role, the `ast` session field, the stage,
a stub engine, `tolmachukd dry-run --ast`, and a third mode in `tolmachuk-gui`.

- **Trait.** `AstEngine` (`Send + Sync`) gives the sample rate and opens a
  per-session `AstSession`.
  - `AstSession::translate(audio, on_partial)` takes one utterance and
    returns the source text and the translation.
  - `on_partial` receives the source text, then the translation as it
    grows.
- **Wiring.**
  - `EngineRole::Ast` and `Registry::register_ast`.
  - `ast = "<engine id>"` in a session.
  - `Processor::Ast { ast, tts }` beside `Cascade` and `Direct`, until A6
    removes `Cascade`.
- **The `ast` stage** replaces `asr_stage` and `mt_stage`:
  - It collects the utterance's audio between the VAD's start and end, then
    makes one call.
  - It emits `Transcript` (final only) and `Translation` with its `source`.
  - It sends `ToSpeak` pieces to the TTS stage. The early-speech chunking
    and the length ratio move out of `mt_stage` into a helper both stages
    use, so `tts_stage`, catch-up and playback stay as they are.
  - It reports `ast` latency: from the end of speech to the first piece of
    translation, and to the whole of it.
- **Capture and VAD stay.** `max_utterance_ms` is 8 s, well under Gemma's
  30 s limit. A5 tunes the splits for a model that does not stream.
- **Both directions share one engine**, each with its own session. One
  Canary model for both directions beat two models: 2.0 GB against 3.2 GB,
  at almost the same speed.

### A3. The Gemma 4 engine

- A new kind in `tolmachuk-llama`, `llama_ast`, with `model`, `mmproj`,
  `gpu_layers` and `lazy = true` in its config.
- It uses the speech-translation prompt from the model card:
  - the audio goes after the text;
  - thinking is off;
  - it parses the answer as it streams: the source text, a newline,
    `"{Target}: "`, then the translation.
- Pieces of the translation go out as they are generated, so early speech
  works as it does with TranslateGemma today.
- Utterances are cut at 30 s.
- One loaded model, with one context per session.
- **Check that two sessions can share one `MtmdContext`** (the audio
  projector).
  - The 3.8 GB measured for both directions came from `llama-server`, which
    drives a single one from one loop.
  - If two threads cannot share it, there are two ways out: a lock around
    audio encoding, or a second projector at about 1 GB more.
- A real-model test marked `#[ignore]`, gated on an environment variable, as
  the other engines have.
- **Decide whether a call can be stopped partway.** `AstSession::translate`
  runs to the end, so stopping a session or *Apply* waits for it: up to about
  7 s with E4B on the i5 (`mt_stage` has the same gap today, about 3 s).
  Letting `on_partial` return "stop" is cheap while no real engine implements
  the trait, and costs a change to every engine later.

**Done on 2026-12-17** in `crates/tolmachuk-llama/src/ast.rs`:

- **Config.** `model`, `mmproj`, `gpu_layers`, `lazy` (default on), and
  `threads`, `context_size`, `batch_size`, `max_tokens`, `prompt`.
- **Prompt.** The model card's prompt in Gemma 4's chat format, written by
  the engine: llama.cpp's built-in chat templates do not know Gemma 4's
  `<|turn>` tokens. It is the same text `llama-server` b13413 makes from the
  measured requests (checked with its `/apply-template`). The answer is
  parsed as it streams, and a half-written `"English:"` never shows up in the
  source text.
- **Lazy mode.** `llama-cpp-2` cannot set it, so the engine loads the model
  through `llama-cpp-sys-2` and wraps it in `LlamaModel`. Both crates are
  pinned exactly (to `=0.1.161`, and since A4 to a llama-cpp-rs commit),
  because this relies on `LlamaModel`'s layout.
- **The shared projector.** llama.cpp cannot encode audio on one
  `MtmdContext` from two threads (`llama-cpp-2` takes it `&mut`). So there is
  one projector per engine behind a lock, held while a session evaluates its
  prompt and audio, not while it generates. No second projector.
- **Stopping partway.** Yes: `on_partial` returns `ControlFlow`, `ast_stage`
  returns `Break` once the session is stopping, and the engine stops at the
  next token. A stop now waits for at most the prompt evaluation.
  - The price: on the `ast` path a stop drops the utterance being
    translated, and any queued behind it. Only what already reached TTS is
    still spoken. The cascade translates and speaks everything it heard, so
    *Apply* can now lose the last phrase.
- Each utterance is heard on its own: no history, and the KV cache is cleared
  each time, except the instruction before the audio (since A4). Audio over
  30 s is cut there, with a warning.

Measured on the i5-1335U (Vulkan, Iris Xe, `gpu_layers = 99`) with FLEURS
clip 1510: ru, 12.4 s, and en, 7.1 s. The engine uses the llama.cpp bundled
in `llama-cpp-sys-2` 0.1.161 (ggml 0.26.0); section 6 used the b13413
release.

| | E2B | E4B |
|---|---|---|
| Text against `llama-server` b13413 | ru → en: one word differs ("Он" for "ООН"); en → ru: the same transcript, the translation worded a little differently | the same, both directions |
| ru clip, one direction | 4.4–4.5 s (`llama-server`: 3.8 s) | |
| Both clips, one by one / at the same time | 8.5 s / 8.1 s | 15.9 s / 14.5 s |
| Peak working set / private, one direction | 3.62 / 4.05 GB; without lazy mode 5.41 / 5.84 GB | |
| The same, both directions on one engine | 4.29 / 4.81 GB | 6.19 / 6.74 GB |

- Two sessions at the same time give the same text as one after the other.
  They are not faster than one by one: the GPU is the limit.
- E2B's differences come from the different llama.cpp build; E4B matches
  word for word, so the prompt and the parser are right.
  - A4 showed the cause of the "Он" was how the prompt was evaluated:
    with the instruction evaluated apart from the audio, as `llama-server`
    does with its cached prefix, E2B hears "ООН" on the GPU too.
- Two directions take more memory here than on `llama-server` with `-np 2`
  (3.8 GB for E2B), probably because each session has its own context and
  compute buffers.
- **The first utterance after a new build took 22 s**, against 4.5 s once
  the GPU driver had compiled and cached its shaders. A warm-up at load
  would hide that on the first start of the app (A5).
- **No layers on the GPU** (`gpu_layers = 0`, the default; Vulkan build):
  E2B took 7.1 s for the ru clip, 3.75 GB, and heard "ООН" as
  `llama-server` did. So the one-word difference on the GPU is numeric.
- **In a session** (`real_ast_in_a_session`: VAD, the `ast` stage, a stub
  TTS) with E2B on the 12.7 s uk clip:
  - the VAD made two utterances of it;
  - the source text grew token by token, as a subtitle;
  - the first piece of translation went to TTS at 2.5 s, before the whole
    answer at 2.8 s.
- **A3's "done when" waits for A4.** It asks for `bench` through the `ast`
  path, and `bench` learns that path in A4. One clip per model is not that
  check. A4 ran it: nearly the same text, 13–23% slower on the bundled
  llama.cpp, and as fast as section 6 on a newer one (see A4).
- Not checked yet: the Mac, a build without Vulkan, clips near 30 s.

### A4. Config, tools and downloads

A2 already did some of this: `tolmachuk-gui` has a third session mode (speech
to translated text, then TTS) with an `ast` engine picker, `tolmachukd check`
shows `ast` sessions, `tolmachukd engines` lists `ast` kinds, and
`tolmachukd dry-run --ast` runs the path with a stub. `bench` still refuses
`ast` sessions.

- `catalog.rs` knows Gemma 4's languages. The card says "35+" without a
  list, so the catalogue lists the languages we have tested. A config can
  add more with `languages = [...]`.
- `bench` measures the `ast` path: the time to the first piece of
  translation, to the whole translation, then TTS. Then it gives A3's check:
  the section 6 numbers again for E2B and E4B.
- `tolmachuk-gui` edits `ast` engines and sessions.
- `config/models.example.toml` uses the `ast` path.
- `download-models.sh` gets presets `ast-gemma-4-e2b` and `ast-gemma-4-e4b`,
  pinned to a commit and a SHA-256.
- `docs/models.md` gets the Gemma 4 entries, with the section 6 numbers.

**Done on 2026-12-17:**

- **`bench`** measures `ast` sessions. One `AstSession` serves every input,
  as live. Per input it records when the source text began, when the
  translation began, when its first piece for early speech was complete
  (the session's `early_speech`), the whole call and its real-time factor,
  then TTS. End-to-end counts to the first piece. The cascade's JSON keeps
  its shape.
- **Catalogue.** `gemma-4-e2b` and `gemma-4-e4b` in the model's file name
  give the tested languages: speech in en, fr, ru, uk; translation into en,
  ru, uk. `llama_ast` cannot detect the source language (its prompt names
  it), so `check` and the GUI now flag `source_lang = "auto"` on an `ast`
  engine, and `llama_ast` refuses it.
- **Downloads.** `ast-gemma-4-e2b` (4.3 GB) and `ast-gemma-4-e4b` (6.1 GB):
  Google's QAT q4_0 GGUF and audio projector, pinned to a commit and SHA-256.
  The hashes match Hugging Face and the files measured here; the URLs were
  checked, but the files were not downloaded again through the script. The
  default set is now E2B, Kokoro and Piper ru (4.7 GB).
- **`config/models.example.toml`** uses Gemma 4 E2B for both sessions, with
  E4B as a second engine section. The ASR and MT engines left it now rather
  than in A6, so the default download no longer fetches them.
- **GUI.** The engine page lists `llama_ast`'s keys. Sessions and the engine
  picker came in A2; languages and the `auto` warning come from the
  catalogue.
- **Engine changes found by the check:**
  - The instruction before the audio stays in the KV cache, as
    `llama-server` keeps a common prefix: 0.2 s less per phrase on E2B.
    `real_ast_prompt_parts_tokenize_as_the_whole` checks that the two parts
    give the same tokens as the whole prompt.
  - The sliding-window layers keep only their window (`swa_full = false`),
    as `llama-server` does: E2B's two directions take 4.19 GB (peak working
    set; private 4.70 GB) instead of 4.29 GB.
  - A debug log gives the time to tokenize, to evaluate the prompt and to
    generate (`--log tolmachuk_llama=debug`).

**A3's check**: `bench` on the 24 FLEURS sentences per direction of section
6, stub TTS, Vulkan on the Iris Xe, `gpu_layers = 99`, lazy mode on.
Section 6's numbers come from `llama-server` b13413. This first run used
`llama-cpp-sys-2` 0.1.161 (llama.cpp `d812350`); the run on a newer
llama.cpp is below.

| | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| E2B, median until the whole translation: `bench` / section 6 | 4.74 / 4.04 s | 4.99 / 4.20 s | 4.39 / 3.58 s | 4.64 / 3.86 s |
| E2B, real-time factor | 0.46 / 0.38 | 0.52 / 0.43 | 0.51 / 0.42 | 0.54 / 0.44 |
| E2B, the same translation / source text as section 6 | 22 / 23 of 24 | 21 / 23 | 21 / 24 | 22 / 22 |
| E2B, first piece for TTS / source text begins | 3.68 / 1.45 s | 4.15 / 1.49 s | 3.30 / 1.44 s | 3.48 / 1.45 s |
| E4B, median until the whole translation | 8.32 / 7.35 s | 8.35 / 7.35 s | 7.60 / 6.71 s | 8.27 / 7.31 s |
| E4B, real-time factor | 0.80 / 0.69 | 0.88 / 0.77 | 0.88 / 0.76 | 0.94 / 0.82 |
| E4B, the same translation / source text | 23 / 23 of 24 | 23 / 21 | 24 / 23 | 24 / 24 |
| E4B, first piece for TTS / source text begins | 6.50 / 2.45 s | 6.86 / 2.48 s | 5.64 / 2.45 s | 6.11 / 2.44 s |

- **The text is close; the speed is not.**
  - E4B: 94 of 96 translations are identical to section 6's.
  - E2B: 86 of 96. The other ten differ by a word or a clause, and none is
    cut short. A few are worse, such as "Сто восемьдесят тарелок" for 108
    plates (en → ru 1532), and a few are better.
  - The source texts: 92 of 96 identical for E2B, 91 for E4B.
  - Speed: E2B is 17–23% slower than section 6, E4B 13–14%. That is not
    noise.
- **Why.** Not our settings: 10 threads instead of 12, and lazy mode off,
  changed nothing (E2B ru → en: 4.81 and 4.96 s). Our batch of 512 against
  the server's 2048 does not matter either: a 12 s sentence is 318 new
  positions, one batch either way. On
  sentence 1510, evaluating the prompt and audio took 1455 ms against
  1096 ms, and each generated token 52 ms against 48. `llama-cpp-sys-2`
  0.1.161, the newest release (2026-11-03), bundles llama.cpp `d812350` of
  2026-10-05: 1,984 commits before b13413, many of them Vulkan speed-ups.
  The gap was most likely that version. The upgrade below confirmed it.
- **To close it**: a newer llama.cpp under `llama-cpp-2`. Done the same
  day, below.
- **Early speech helps.** The first piece of E2B's translation is ready
  3.3–4.2 s after the end of speech, about 1 s before the whole of it, and
  TTS starts on it then.
- **The example config itself**, Gemma paths aside, with real voices:
  `check` and `engines` show both sessions and Gemma's languages. `bench`
  ran two FLEURS sentences and a `--say` phrase per direction, 3 runs:
  - ru → en: Piper's "Привет! Как у тебя дела сегодня?" was heard right
    and translated "Hi. How are you today?". First translated sound 4.1 s
    after the end of speech (median; Kokoro's first audio 0.85 s).
  - en → ru: Kokoro's "Hello, how are you today?" became "Здравствуйте,
    как у вас дела сегодня?". First sound 3.5 s (Piper's first audio
    0.38 s).
  - Kokoro still skips English words missing from its lexicon
    ("countries", "reflects"): the known problem under "Later".

**A newer llama.cpp (2026-12-17).** No crates.io release has a newer
llama.cpp than 0.1.161's. So `llama-cpp-2` and `llama-cpp-sys-2` now come
from the llama-cpp-rs git repository, pinned to commit `e01797f` of
2026-12-16 (0.1.162). It bundles llama.cpp `1579b02` of 2026-12-04 (v1.1.1),
436 commits after b13413.

- **What changed in our code:** one renamed method
  (`get_audio_sample_rate` → `audio_sample_rate`).
- **The lazy-mode load still holds.** `LlamaModel` and its `Ptr` are still
  `#[repr(transparent)]` over `NonNull<llama_model>`, and `llama.h` still
  has `LLAMA_LAZY_MODE_ON`.
- **The first build fetches llama.cpp's whole git history** as the
  submodule: about 450 MB, 45 minutes on this connection. Then it is
  cached.

The same check, same settings:

| | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| E2B, median until the whole translation: `bench` / section 6 | 3.81 / 4.04 s | 4.15 / 4.20 s | 3.59 / 3.58 s | 3.85 / 3.86 s |
| E2B, real-time factor | 0.37 / 0.38 | 0.42 / 0.43 | 0.41 / 0.42 | 0.45 / 0.44 |
| E2B, the same translation / source text as section 6 | 23 / 24 of 24 | 20 / 20 | 20 / 23 | 22 / 22 |
| E2B, first piece for TTS / source text begins | 2.83 / 0.70 s | 3.26 / 0.69 s | 2.56 / 0.72 s | 2.73 / 0.73 s |
| E4B, median until the whole translation | 7.24 / 7.35 s | 7.21 / 7.35 s | 6.61 / 6.71 s | 7.07 / 7.31 s |
| E4B, real-time factor | 0.68 / 0.69 | 0.76 / 0.77 | 0.76 / 0.76 | 0.80 / 0.82 |
| E4B, the same translation / source text | 23 / 23 of 24 | 23 / 22 | 24 / 23 | 24 / 24 |
| E4B, first piece for TTS / source text begins | 5.35 / 1.57 s | 5.73 / 1.60 s | 4.74 / 1.55 s | 5.10 / 1.52 s |

- **Speed.** The gap is gone: both models are now as fast as section 6,
  within run-to-run noise (E2B from 0.3% slower to 6% faster, E4B 1–3%
  faster). So the gap was the
  llama.cpp version; the bindings commit changed with it.
  - The source text now begins 0.7 s after the end of speech on E2B (was
    1.45 s), and 1.55 s on E4B (was 2.45 s).
  - The first piece for TTS is ready 0.75–0.9 s earlier on E2B, and
    0.9–1.15 s earlier on E4B.
- **Text.**
  - E4B: 94 of 96 translations and 92 of 96 source texts are identical to
    section 6's.
  - E2B: 85 of 96 translations and 89 of 96 source texts. None is cut
    short; the rest differ by a word, a name or a spelling. A few are worse:
    - en → ru 1521: "sad light" for "sunlight", so "Грустное свет";
    - en → uk 1618: "Mount Hercules", which was not said;
    - en → ru 1532: still "Сто восемьдесят".
  - This llama.cpp is not the b13413 of section 6 either, so word-for-word
    identity is no longer expected.
- **Memory** (peak working set / private):
  - E2B, one direction: 3.60 / 3.86 GB;
  - E2B, both directions: 4.23 / 4.58 GB;
  - E4B, both directions: 5.96 / 6.36 GB.
- **Both directions on one engine** (`real_ast_two_sessions_at_once`), one
  by one / at the same time:
  - E2B: 7.2 / 6.6 s (was 8.6 / 7.9 s);
  - E4B: 12.3 / 11.5 s (A3: 15.9 / 14.5 s).
- **The first utterance after the new build took 25.8 s.** The GPU driver
  compiled the new shaders, as in A3.
- **In a session** (`real_ast_in_a_session`, E2B, the uk clip), the first
  piece of translation went to TTS at 2.06 s (A3: 2.5 s).
- **The example config with real voices** (the same inputs as above): the first
  translated sound came after 3.5 s for ru → en (was 4.1 s) and 3.0 s for
  en → ru (was 3.5 s), medians.
- All tests pass: the workspace tests, the ignored real tests for E2B and
  E4B, and TranslateGemma's `translate_with_real_model`.
- Not checked: the Mac (Metal) and Linux builds on this commit.
- **Back to crates.io** once a release bundles a llama.cpp this new.

### A5. Live calls

**Status (2026-12-18): the machine side is done on the Windows laptop; the
calls are not.** The "done when" asks for real calls on the Mac and on
Windows, judged by ear, and a comparison with the cascade. That is still to
do, so A5 stays open. The runbook is at the end of this section.

What changed in the code:

- **Warm-up** (`warm_up = true`, the default): each session hears 3 s of
  silence as soon as it starts.
  - The first phrase (E2B, the ru clip, 3 runs each) took 3.63 / 3.63 /
    3.91 s with it and 3.88 / 3.89 / 3.90 s without. Two runs gained about
    0.25 s, one nothing. Later phrases, memory and load time are the same.
  - Not checked: the 22–26 s first phrase after a new build or driver (A3,
    A4). That is the driver compiling shaders, and repeating it means
    clearing the driver's shader cache. The warm-up runs the same kernels,
    so that wait should move to it.
  - A first version warmed up once at load, on a context of its own: no
    gain, and 1.2 s more load. A session's own warm-up also puts the
    instruction in that session's cache.
  - It also tells the engine what this session says to silence (see
    "Noise").
- **The no-speech guard** (see "Noise").
- **`bench --vad`** cuts each input with the session's VAD, as live, and
  translates the pieces one by one. The text is all pieces joined; the
  times are the last piece's.
- **`wav_file` outputs with `realtime = true`** stand in for a speaker. The
  session times playback as for a device (the backlog, catch-up), and the
  file is written on the clock, with silence between phrases. With realtime
  inputs too, a call can be replayed from two files with no sound card.
- **The example config** gets the v1 splits below for its `ast` sessions.
  The default `VadConfig` stays the cascade's until A6.

**VAD splits.** Gemma hears each phrase on its own, so where the VAD cuts
matters more than for the cascade. E2B, `bench --vad`, section 6's 24
FLEURS sentences per direction, levels normalized (see "Quiet input"). All
variants end a phrase after a 450 ms pause (`hangover_ms`):

| | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| chrF, whole sentences (no VAD) | 60.4 | 57.7 | 52.8 | 54.1 |
| v0, the cascade's: split after 4 s at a 200 ms pause, cut at 8 s | 57.5 | 53.1 | 49.2 | 51.2 |
| v1: split after 8 s at a 300 ms pause, cut at 15 s | 59.0 | 55.5 | 51.8 | 53.0 |
| v2: no early split, cut at 25 s | 59.0 | 55.4 | 51.7 | 53.0 |
| Until the whole translation, after the speaker stops (median): whole / v0 / v1 / v2 | 3.82 / 2.20 / 3.33 / 3.35 s | 4.09 / 2.22 / 3.00 / 3.45 s | 3.70 / 2.78 / 3.06 / 3.06 s | 4.15 / 2.91 / 3.35 / 3.29 s |

- **v1 is chosen.** It costs 1.0–2.2 chrF points against whole sentences,
  v0 2.9–4.6. It is as good as v2 and still cuts a speaker who never pauses.
- **Pieces per sentence**, mean: v0 1.8–1.9 (up to 4), v1 and v2 1.3–1.4.
  More pieces leave less to translate once the speaker stops, so v0 is the
  fastest, at the cost of the context.
- **ru → en had 4 sentences with a noise piece** before the speech, which
  Gemma answered "Когда" / "When" (see "Noise"). These runs were before the
  guard; the ru → en numbers are without those pieces, as the guard now
  drops them. With them, chrF was at most 0.1 lower.
- **The loss left is mostly the 450 ms pause.** A short sentence with
  pauses still falls apart: in the soak, "It is Martelly's fifth CEP in
  four years" became three pieces, each misheard ("И из Мартелис", "Chef",
  "see eep in four years"). A longer `hangover_ms` was not tried; it is a
  knob for the calls.
- **The whole real-time factor**: whole sentences 0.37–0.45, v0 0.42–0.55,
  v1 0.41–0.47.

**Quiet input: a risk for the calls.** Many FLEURS clips are quiet at their
original levels: their loud frames (95th percentile) are at −48 to
−56 dBFS, under the VAD's `min_level_dbfs` of −45.
- The VAD found no speech at all in 13 of 24 en clips, 7 uk and 2 ru.
  Gemma hears them fine when fed whole.
- A quiet far end on `them-to-me`, or a quiet mic, would vanish the same
  way. Check the levels first in a call; `min_level_dbfs = -55` is the
  knob.
- So the table above uses copies normalized to −20 dBFS (95th percentile).
  The runs at the original levels measure the VAD's threshold, not the
  splits.

**Soak: both directions with real TTS for 30 minutes**, on the i5 (Vulkan,
Iris Xe). `tolmachukd run` ran the example config, each session reading a WAV
in real time and writing one.
- **The input**: a made-up conversation of the FLEURS sentences
  (normalized), ru on one side and en on the other, taking turns with 1–2 s
  gaps.
  - Every 6th turn is a short reply ("Да", "OK", "Thanks!", "Two
    thirty.").
  - Every 8th round the two speakers overlap by 2 s. In 3 of the 30-minute
    run's 11 such rounds the phrase before was a reply shorter than 2 s, so
    those 3 did not have both talking at once.
  - Every 10th round has 3.5 s of clicks and hiss alone on each side.
- **Two 30-minute E2B runs** on that input. The first found the noise
  problem below. Its daemon had been built before timed outputs were added:
  its output files came out 495 and 690 s long, and no wait behind earlier
  speech was logged. The final run has the guard and outputs timed as
  speakers. The numbers are the final run's.
- **Latency** from the end of speech to the first translated sound, median /
  p90 / max:
  - ru → en (Kokoro): 3.08 / 4.49 / 9.03 s;
  - en → ru (Piper): 2.67 / 4.56 / 9.35 s.
  - That includes waiting behind the session's own earlier speech: none at
    the median, 1.3 s and 2.4 s at p90, 3.4 s and 7.2 s at most. Without
    it, the medians are 2.95 and 2.26 s.
  - Each 10 minutes had about the same medians: 3.05 / 3.16 / 3.05 s and
    2.50 / 2.95 / 2.50 s. Nothing drifted.
  - The translation began 1.68 s (ru) and 1.54 s (en) after the end of
    speech (median). TTS's first audio: Kokoro 0.90 s, Piper 0.26 s.
  - The first run, with no waits counted, had 2.85 / 4.02 / 6.05 s and
    2.28 / 3.47 / 5.19 s.
- **Nothing lost or skipped**: no `input lost`, no skips with catch-up on,
  no errors. The output files are as long as the run (1783 and 1794 s).
  The CPU was at 9% of 12 threads on average.
- **Memory** (peak working set / private): 5.50 / 6.15 GB, the same in both
  runs.
  - E2B with both voices is within 6 GB by working set, the measure used so
    far in this plan, and just over it by private memory.
  - Private memory grew in two steps, 5.72 → 5.85 → 6.13 GB, at 145 s and
    640 s in both runs. Each came when both sides were heard at once for
    the first and second time (the overlaps at 140 s and 633 s). Then it
    stayed flat for 19 minutes, through six more overlaps. Buffers growing
    to their largest use, not a leak.
- **E4B, 10 minutes**, the same kind of input, outputs timed as speakers:
  - first translated sound, median / p90 / max: ru → en 5.06 / 6.43 /
    7.87 s, en → ru 4.40 / 7.42 / 10.45 s;
  - waits behind earlier speech: p90 0.12 s (ru → en) and 2.69 s (en → ru),
    longest 1.9 s and 5.6 s. No skips. The output files are as long as the
    run, so the timing worked;
  - memory 6.94 / 7.52 GB: **over 6 GB with TTS.** On the i5, E2B is the
    model for both directions.

**Noise: Gemma recites its instruction.** The soak found it.
- **All 16 stretches of clicks and hiss were translated and spoken.**
  - The English session answered with its instruction, "When formatting
    the answer, first output the transcription in English, …". Piper then
    read it out in Russian.
  - The Russian session said "Когда", the instruction's first word, and
    Kokoro said "When" to the other side. A Ukrainian session says "Коли".
  - It happened 16 more times, on short noises at the start of four of the
    ru recordings that the VAD cut as phrases of their own.
- **It is not the made-up noise.** The warm-up's 3 s of zeros gets the same
  answer, so any false start of the VAD does it: a breath, a cough, a
  keyboard. E4B does the same.
- **The guard** sits in the engine, so `bench` measures it too. It drops
  an answer before any of its translation is passed on, and stops
  generating it, when:
  - the source text repeats at least three three-word runs of the
    instruction, most of its words the instruction's. This is checked as
    the text grows, so it stops after a few words; or
  - the complete source text is word for word what this session said to
    its warm-up silence. That also drops a real phrase that is only that
    word ("Когда?" alone). Without the warm-up, only the first rule
    applies.
  - It catches only the recited instruction. Another answer to noise gets
    through: in a real test, a noise at the end of a clip made louder by
    normalizing became "Легко." → "Easy.".
  - In the soaks, every `heard:` line that shares no word with what was
    said around it is either the recited instruction or real speech
    misheard or cut short ("Chef", "Scoliosis", "Супергигант", "Доброе
    утро"). None is another answer to noise.
  - A dropped phrase leaves nothing on screen: `tolmachuk-gui` and
    `tolmachukd run` show only the final source text.
- **Checked first on the saved answers**, with no GPU: it catches all 16
  noise answers and the 16 other "Когда", and drops none of the real
  phrases (the answers to the 96 FLEURS sentences, the soak's 244). The
  instruction rule, checked on every prefix of those real phrases, never
  trips early either.
- **The final 30-minute run, with the guard**: nothing was said for any of
  the 16 noise stretches. The guard dropped 32 answers: the 16 noise ones
  and 16 "Когда" on noises at the start of recordings. No real phrase was
  dropped, short replies included.
  - The warm-ups took 1.1 s (en) and 1.3 s (ru), in the background. A
    phrase in that time waits for them. Before the warm-up stopped at the
    first recited words, the English one took 3.3 s.
- **The real tests pass with the guard** (E2B, the ru and en clips at their
  original levels and normalized). Both directions on one engine, one by
  one / at the same time: 8.2 / 6.6 s (A4: 7.2 / 6.6 s). The test speaks
  right after the sessions start, so its first phrase waits for a warm-up.

**Short replies** (E2B, the soak):
- en → ru were all right: Yes → Да, OK → Хорошо, Thanks! → Спасибо, Bye! →
  Пока, Sure → Конечно, Hello? → Здравствуйте, Sounds good → Звучит хорошо,
  No → Нет, Really? → Правда?, Got it → Понял, See you tomorrow → До
  завтра. "Two thirty." became "2:30", which Piper has to read.
- ru → en: Да → Yes, Хорошо → Okay, Спасибо → Thank you, Пока → Bye,
  Конечно → Of course, Здравствуйте → Hello, Звучит хорошо → Sounds good,
  Понял → Understood.
  - Wrong: "До завтра" was heard as "Доброе утро" (Good morning), and
    "Действительно" as "Это действительно" (It is really).
  - Two Russian replies were bad input, not misheard. They were made by
    translating Kokoro's English through Gemma, so "Half past two" became
    "Час два", and "No", heard as "Now", became "Теперь".
- The replies are synthetic and clean: Piper's voice in Russian, Windows'
  Zira in English. Real people's short replies are for the calls.

**Outages.** The power and the internet went off at 09:32–09:35 (on battery
09:32:49–09:35:14, the laptop in Modern Standby 09:32:51–09:34:21).
- That hit two runs at the original levels, v1 en → uk and v2 ru → en.
  They were run again on mains. Nothing above comes from the first runs.
- During the soaks, on mains, the laptop was in Modern Standby (the screen
  asleep) at 10:21:59–10:27:47 and 10:42:50–11:31:37. The runs went on
  without a gap, and their 10-minute medians do not change across it.

**First live test (2026-12-19, Windows, E2B, Chrome).** About 4 minutes:
the tester spoke Russian, and the other side was an English video played
into the call. The log is the only record.
- ru → en: 4 phrases, all right, end to end 1.5–2.8 s. The guard dropped
  4 answers to noise («Когда»); nothing went into the call.
- en → ru: the VAD found no pause in the video (music, or speech without
  breaks), so every piece was cut at `max_speech_ms`, 15 s, mid-word. In 4
  of 7 pieces Gemma wrote the source text again after `Russian:`, then
  `Russian:` once more and the translation. One piece had only the copy,
  and the Russian voice read the English. The copies doubled the answers
  (up to 272 tokens), so the session fell behind: end to end 6 s at first,
  25 s at the end. The soaks had no such copy (0 of 151 en → ru answers),
  their pieces ending at pauses.
- Fix: the engine holds a translation back while it repeats the source
  text and passes on only what follows the repeated marker; a copy alone
  is no translation (module docs of `ast.rs`). The time the copy takes is
  not saved. Saving it needs the generation to skip the copy, for example
  by feeding the copied text in as a batch.
- Memory 5.5 GB, as in the soak.
- Next: a call with a real person, whose speech has pauses.

**Runbook for the calls.**

- **A call:**
  - two people, one speaking ru or uk, the other en, for 30 minutes or
    more;
  - an ordinary conversation, with short replies, numbers and names,
    sometimes talking at once, and some noise (typing, a cough).
- **On the Mac (Metal):**
  1. `git pull`, then `cargo build --release -p tolmachukd -p tolmachuk-gui`.
     The first build at the new `llama-cpp-2` pin fetches llama.cpp's
     history, about 450 MB. Metal is on by default. This pin has not been
     built on the Mac yet.
  2. Models: `scripts/download-models.sh`, then `scripts/download-models.sh
     ast-gemma-4-e4b tts-piper-uk`. Piper needs `brew install espeak-ng`.
  3. The real tests first (commands in `CLAUDE.md`): `real_ast` with E2B,
     then E4B, `TOLMACHUK_TEST_GPU_LAYERS=99`. Note their times.
  4. The audio plug-in, `drivers/macos/tolmachuk-audio` (`build.sh --test`,
     `install.sh`). `virtual_mic` and `virtual_speaker` in the config are
     its "Tolmachuk Mic" and "Tolmachuk Speaker". In the call app, the mic is
     "Tolmachuk Mic" and the speaker "Tolmachuk Speaker".
- **On Windows (Vulkan):**
  1. `scripts/build-vulkan.ps1` (Vulkan SDK, VS 2022 and LLVM).
  2. The audio driver, `drivers/windows/tolmachuk-vad` (`build.ps1`). It is
     installed on the team's laptop. In the call app, the mic is "Tolmachuk
     Virtual Microphone" and the speaker "Tolmachuk Virtual Speaker".
- **On both:**
  - **The config.** `tolmachukd` and `tolmachuk-gui` read the default path
    unless given `-c`: `~/Library/Application Support/tolmachuk/config.toml`
    on macOS, `%APPDATA%\tolmachuk\config.toml` on Windows. A config from
    before A4 there is a cascade; with no file, `tolmachuk-gui` shows the
    stub example, also a cascade. Keep the old file for the comparison
    and copy `config/models.example.toml` in its place, or load it in
    `tolmachuk-gui` (the path, then Load, then Save). `tolmachukd check` shows
    `ast=…` for each session.
  - **For en ↔ uk**, in both sessions write `uk` for `ru`, and in
    `them-to-me` `tts = "tts_uk"`.
  - You hear the other side's translation on the default output.
  - Run `tolmachukd -c <config> --log info,tolmachukd=debug,tolmachuk_llama=debug
    run > call.log 2> call.err` in a terminal. `tolmachuk-gui` shows the
    subtitles of that daemon too; a daemon it starts itself keeps no
    log.
  - Before the call, `tolmachukd -c <config> bench --say "…"` once per
    session checks the models and voices.
  - Note memory every 30 s. On the Mac:
    `while sleep 30; do date +%T; ps -o rss= -p $(pgrep -x tolmachukd); done > call.mem`
    (kB). On Windows, the working set and private bytes of `tolmachukd`.
  - Speak first and check that every phrase gets a `heard:` line. If
    phrases are missing, lower `min_level_dbfs` to −55.
  - Read the `warmed up … silence="…"` lines in `call.err`: what each
    session says to silence. Here that was "Когда" and the start of the
    instruction. If it is a real reply ("Да", "Спасибо"), that reply will
    be dropped whenever it is said alone: write it down.
  - E2B first. E4B on the Mac; on the i5 it is over the memory budget.
- **The cascade, to compare.** Use the same people and topic, and the old
  config if there is one. Otherwise `git show
  078430d:config/models.example.toml > cascade.toml` is the last example
  with the cascade (Nemotron 3.5 and TranslateGemma). It needs
  `scripts/download-models.sh asr-nemotron mt-translategemma`. It still
  passes `check`. For uk, change the languages and the voice.
- **Write down for each call** the platform, model, pair and minutes, then:
  - **by ear**: is each side understood; what went wrong (meaning, names,
    numbers, short replies); how the delay feels; anything spoken that
    nobody said;
  - **from the log**: the `heard:` lines, `skipped`, `WARNING: input lost`,
    the "(of which … waiting)" lines, the end-to-end latencies, the "heard
    no speech" lines in `call.err` (the guard), and the memory peak;
  - **which is better**, `ast` or the cascade, per pair.
- **Knobs to try** if needed:
  - `hangover_ms` above 450: fewer phrases split mid-sentence, a slower
    start;
  - `min_level_dbfs` for quiet input;
  - `catch_up` if a side falls behind.

### A6. What goes

- **Core:**
  - the `AsrEngine` and `Translator` traits;
  - `asr_stage` and `mt_stage`, and `Processor::Cascade`;
  - the `asr` and `mt` config fields and registry roles.
- **Crates:**
  - `tolmachuk-ct2`, the whole crate, with its CTranslate2 build;
  - the ASR modules of `tolmachuk-sherpa` (`online.rs`, `offline.rs`).
    `tts.rs` and `espeak.rs` stay;
  - the MT kind of `tolmachuk-llama` (TranslateGemma).
- **Models and presets:** Nemotron, Parakeet, quickmt and TranslateGemma, in
  `download-models.sh`, `catalog.rs`, the example configs and the tests.
- **Tools:** the ASR and MT parts of `bench`, `check` and `tolmachuk-gui`.
- **`tolmachukd translate`** (text only) uses an MT engine today. Gemma 4
  also translates text, so the `ast` engine can get a text mode, or the
  command goes. Decide in A6.
- **Old configs.** A config with `asr`/`mt` sessions fails `check` with a
  message that says what to write instead. The project is a prototype, so
  there is no automatic migration.
- **Docs, together with the code:**
  - the README's "What is real and what is stubbed" table, crates table and
    Quick start;
  - the Architecture section of `CLAUDE.md`;
  - `docs/models.md`.

  They describe the code as it is, so they change only when it does.

No streaming ASR stays for live text (decided 2026-12-17), so Nemotron and
`online.rs` go too.

### Later

- **Feeding the audio as it comes.** llama.cpp has streaming audio input for
  Gemma 4 since b12237. With it, the audio would be encoded while the
  person still speaks, and only the text would be left after they stop.
  The llama.cpp bundled since A4 has it, and `llama-cpp-sys-2` declares it
  (`mtmd_audio_stream_*`). `llama-cpp-2` does not wrap it yet. Measure it
  first.
- **Kokoro's missing words.** Kokoro skips English words that are missing
  from its lexicon (`s2s-evaluation.md`, section 6). That matters for every
  path. The fix is planned on its own.

## Decided

- **No live source text while the person speaks** (2026-12-17).
  - The line appears when the phrase ends. That means one model and the
    least memory.
  - The other option was a streaming ASR (Nemotron 3.5) for subtitles only.
    It would have kept sherpa's ASR code and one more model.

## Open questions

- **ru ↔ uk.** Only Gemma can do it. A1 measures it.
- **E2B or E4B on a given computer.** The computer check decides. On the
  i5, E4B with both directions and TTS takes 6.9 GB (A5), so E2B there. The
  Mac's threshold comes from its calls.
