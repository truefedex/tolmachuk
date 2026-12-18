# Moving the daemon from the cascade to speech → translated text

Status: plan, 2026-12-17. Nothing of it is built yet. Sizes as in
[`simple-app-plan.md`](simple-app-plan.md): S = days, M = one to two weeks,
L = several weeks.

## Decision

`tolmachd` moves from the cascade (ASR → MT → TTS) to `ast` + TTS:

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
  (`MtmdBitmap::from_audio_data`). `tolmach-llama` does not enable it yet.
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
| **A2. The `ast` role in `tolmach-core`** | S/M | Dry runs and the pipeline tests pass with a stub `ast` engine (details below) |
| **A3. The Gemma 4 engine** | M | `bench` through the `ast` path gives the section 6 numbers again on the i5 for E2B and E4B, within noise, with lazy mode on |
| **A4. Config, tools and downloads** | S/M | Someone can set up the `ast` path with the tools we have today: `check`, `engines`, `bench`, `tolmach-gui`, the example configs and `download-models.sh` |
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
a stub engine, `tolmachd dry-run --ast`, and a third mode in `tolmach-gui`.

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

- A new kind in `tolmach-llama`, `llama_ast`, with `model`, `mmproj`,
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

**Done on 2026-12-17** in `crates/tolmach-llama/src/ast.rs`:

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

A2 already did some of this: `tolmach-gui` has a third session mode (speech
to translated text, then TTS) with an `ast` engine picker, `tolmachd check`
shows `ast` sessions, `tolmachd engines` lists `ast` kinds, and
`tolmachd dry-run --ast` runs the path with a stub. `bench` still refuses
`ast` sessions.

- `catalog.rs` knows Gemma 4's languages. The card says "35+" without a
  list, so the catalogue lists the languages we have tested. A config can
  add more with `languages = [...]`.
- `bench` measures the `ast` path: the time to the first piece of
  translation, to the whole translation, then TTS. Then it gives A3's check:
  the section 6 numbers again for E2B and E4B.
- `tolmach-gui` edits `ast` engines and sessions.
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
    generate (`--log tolmach_llama=debug`).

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

### A6. What goes

- **Core:**
  - the `AsrEngine` and `Translator` traits;
  - `asr_stage` and `mt_stage`, and `Processor::Cascade`;
  - the `asr` and `mt` config fields and registry roles.
- **Crates:**
  - `tolmach-ct2`, the whole crate, with its CTranslate2 build;
  - the ASR modules of `tolmach-sherpa` (`online.rs`, `offline.rs`).
    `tts.rs` and `espeak.rs` stay;
  - the MT kind of `tolmach-llama` (TranslateGemma).
- **Models and presets:** Nemotron, Parakeet, quickmt and TranslateGemma, in
  `download-models.sh`, `catalog.rs`, the example configs and the tests.
- **Tools:** the ASR and MT parts of `bench`, `check` and `tolmach-gui`.
- **`tolmachd translate`** (text only) uses an MT engine today. Gemma 4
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
- **E2B or E4B on a given computer.** The computer check decides; A5 gives
  its thresholds on the Mac and the i5.
