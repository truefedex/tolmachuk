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
  we already build, has what Gemma 4 needs:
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
  translation, to the whole translation, then TTS.
- `tolmach-gui` edits `ast` engines and sessions.
- `config/models.example.toml` uses the `ast` path.
- `download-models.sh` gets presets `ast-gemma-4-e2b` and `ast-gemma-4-e4b`,
  pinned to a commit and a SHA-256.
- `docs/models.md` gets the Gemma 4 entries, with the section 6 numbers.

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
  Check whether the bundled llama.cpp has it, then measure.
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
