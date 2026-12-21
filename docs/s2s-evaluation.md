# Direct speech-to-speech or the cascade: evaluation plan

Status: decided, 2026-12-17. The daemon moves to speech → translated text
(`ast`) plus our TTS, and the cascade goes (section 5). The work is planned
in [`ast-plan.md`](ast-plan.md), and the measurements are in section 6.
Sizes as in [`simple-app-plan.md`](simple-app-plan.md): S = days, M = one to
two weeks, L = several weeks.

Tolmachuk translates with a cascade: ASR, then MT, then TTS. That means:

- three runtimes (sherpa-onnx, CTranslate2, llama.cpp);
- eleven download presets;
- VAD tuning.

Several open direct speech-to-speech (S2S) models appeared in 2026. If one of
them is easy to install, runs on an ordinary laptop and translates better
than the cascade, the cascade can go. The catalogue in Phase 1 would then
list single models instead of three roles.

This document covers:

- what a replacement must do;
- what exists today;
- how to answer the question with measurements;
- what changes in the simple-app plan.

## 1. What a replacement must do

### Gates, in order

A model that fails a gate is dropped, or waits for a port.

1. **Easy to install.** It runs inside `tolmachukd` with nothing more for the
   user to install: no Python, no CUDA, no separate server. That means one
   of these runtimes:
   - llama.cpp (GGUF; Metal, Vulkan, CPU), which we already build;
   - ONNX Runtime (CPU, CoreML, DirectML), which we already ship through
     sherpa-onnx;
   - Rust code linked in. For example candle, which runs on the CPU and
     Metal, but has no Vulkan, so Windows and Linux would use the CPU.

   MLX runs only on Apple Silicon. It counts only next to a path for
   Windows.

   A model that has only PyTorch code needs a port first. A port is usually
   L, so it counts against the model.
2. **Fits an ordinary laptop.** Both directions run in real time at the same
   time on the reference laptop (i5-1335U, 16 GB, Iris Xe) or a slightly
   stronger one. They must also run on Apple Silicon. The M4 Pro used for
   development is far stronger, so it is a check, not the bar.
3. **Better than the best cascade** for the same language pair, on the test
   in section 3, by the thresholds of step E0.

### Requirements that are not gates

- **Languages.**
  - We can judge a translation as native speakers for en ↔ ru and en ↔ uk,
    and fairly well for ru ↔ uk and en ↔ cs.
  - A model that passes the gates for other languages still goes on the
    supported list. It is judged with reference translations (FLEURS) and
    by reading its English side.
  - **One such model is enough to decide against the cascade.** If a good
    model exists for some languages today, one for en/ru/uk is likely to
    follow soon.
- **License.**
  - A license that allows commercial use is preferred.
  - A non-commercial license (CC-BY-NC, as for Seamless and Hibiki-Zero) is
    accepted when the model is clearly the best. The product would then be
    non-commercial and funded by donations. What matters most is that the
    system works and is easy to use, not commerce.
  - Limits on *where* a model may be used still matter, because they limit
    who can use Tolmachuk. LIVoice-Simul's card, for example, says it is not
    intended for use in the European Union.
- **Text in both languages.**
  - The conversation view shows each line in my language and in theirs
    (Phase 7).
  - A model that outputs only the translation needs an ASR beside it for the
    source text. That costs memory and keeps a part of the cascade.

## 2. What exists, 2026-12-17

### Direct S2S that installs easily today

| Model | Languages | License | Runtime | Notes |
|---|---|---|---|---|
| [Hibiki 2B and 1B](https://github.com/kyutai-labs/hibiki) (Kyutai) | fr → en | Weights CC-BY-4.0 (code MIT/Apache) | Rust `hibiki-rs` (candle; Metal, CUDA, CPU), MLX on macOS, MLX-Swift on iPhone, PyTorch. A small new project, [omni.cpp](https://github.com/Gitguy268/omni.cpp), runs Hibiki 1B through llama.cpp (`libmtmd`) | Simultaneous: it speaks while the speaker talks. The 1B is meant for devices. One direction only. The only direct S2S with a plausible path through gate 1 (whether it links into `tolmachukd` is checked in E3) |

### Direct S2S that needs a port

| Model | Languages | License | Runtime today | Size |
|---|---|---|---|---|
| [Hibiki-Zero 3B](https://github.com/kyutai-labs/hibiki-zero) (Kyutai) | fr, es, pt, de → en | Weights [CC-BY-NC-SA-4.0](https://huggingface.co/kyutai/hibiki-zero-3b-pytorch-bf16) | Python, "requires an NVIDIA GPU" (8–12 GB). Community MLX ports for Apple Silicon. Same model family as Hibiki, so `hibiki-rs` may load it with changes | 3B. Kyutai say a new input language needs under 1000 h of speech |
| [LIVoice-Simul-4B](https://huggingface.co/tencent/LIVoice-Simul-4B) (Tencent, 2026-12-15) | zh, en, ja, ko (10 directions); a 0.6B sibling does zh ↔ en | Apache-2.0, but "not intended for use within the European Union". Gated, and voice cloning needs consent | Python server, "a single BF16-capable NVIDIA GPU" per session | About 6B (Thinker Qwen3.5-4B, Talker 0.47B, CosyVoice3 vocoder), 14 GB in BF16. Keeps the voice and also outputs text |
| [S3-S2ST](https://github.com/zhaoyx239/S3-S2ST) (streaming and offline) | en, zh | Code MIT; the weights' license is not stated | Linux with an NVIDIA GPU (CUDA) | 4B |
| [UniSS](https://huggingface.co/cmots/UniSS) (HKUST, Soul AI Lab) | en, zh | CC-BY-4.0 | PyTorch | 2B (built on Qwen2.5-1.5B). Keeps the voice |
| [SeamlessM4T v2](https://huggingface.co/facebook/seamless-m4t-v2-large) (Meta) | About 100 input languages; speech output in about 35, incl. ru and uk (per Meta) | CC-BY-NC-4.0 | PyTorch. Meta's C++ port ([`unity.cpp`](https://github.com/facebookresearch/seamless_communication/tree/main/ggml), GGML) does speech → text only, and only for v1: v2's speech encoder needs Shaw attention, which it lacks (section 6) | 2.3B |

### Out for size, or not a translator

- **[Hy-SimulMT-30B-A3B](https://github.com/Tencent-Hunyuan/Hy-SimulMT)**
  (zh ↔ en):
  - outputs text only, so speech needs a separate TTS;
  - 57 GiB in BF16;
  - llama.cpp support is in an unmerged PR.
- **[Qwen3-Omni-30B-A3B](https://github.com/QwenLM/Qwen3-Omni)**
  (Apache-2.0):
  - a voice assistant, not a translator;
  - speaks ru but not uk;
  - 30B, more than the 16 GB laptop can hold;
  - its speech output runs locally only in experimental llama.cpp forks.
- **Haru-4B**: a dialogue model, not a translator.

### Speech → translated text (ASR and MT in one model, TTS stays)

These run in llama.cpp or ONNX Runtime, both of which we already ship.

| Model | Languages | License | Runtime | Notes |
|---|---|---|---|---|
| [LFM3-Audio-2B](https://huggingface.co/LiquidAI/LFM3-Audio-2B) (Liquid AI) | ar, da, de, el, en, fi, fr, he, it, ja, ko, nl, pl, pt, es, sv, tr, zh. No ru, uk or cs | LFM Open License v1.0 (commercial use free under a revenue threshold, reportedly $10M) | Mainline llama.cpp since b11960 ([#31257](https://github.com/ggml-org/llama.cpp/pull/31257)); also ONNX and MLX | Speech → translated text, *and* TTS in the same model: a 1.1 GB GGUF (Q4_K_M) plus its audio projector (`mmproj`) could cover all three stages. TTS defaults to English; other output languages are listed but not shown. Voice chat is English only |
| [Gemma 4 E2B / E4B](https://huggingface.co/google/gemma-4-E4B-it) (Google) | "35+ languages"; audio languages not listed one by one. ru, uk, en and fr work (E5 run, section 6) | Apache-2.0 | Mainline llama.cpp `mtmd` ([#21421](https://github.com/ggml-org/llama.cpp/pull/21421)); streaming audio input since [b12237](https://github.com/ggml-org/llama.cpp/releases/tag/b12237) | Speech translation is a documented task. Audio up to 30 s. E4B is 4.5B effective, 8B with embeddings |
| [Canary-1B-v2](https://huggingface.co/nvidia/canary-1b-v2) (NVIDIA) | en ↔ 24 European languages, incl. ru, uk, cs | CC-BY-4.0 | Community ONNX ([istupakov/canary-1b-v2-onnx](https://huggingface.co/istupakov/canary-1b-v2-onnx)), CoreML, and ggml: [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) (MIT, the runtime of the Handy app, prebuilt with Vulkan for Windows and Linux and Metal for macOS; GGUF 0.7–1.1 GB) and [CrispASR](https://github.com/CrispStrobe/CrispASR). sherpa-onnx has only the smaller Canary-180M-flash | Same family as Parakeet v3, which we ship. Per utterance, not streaming. One pass gives either the transcript or the translation, not both. Published FLEURS WER: ru 7.8%, uk 10.6%, en 4.5%. The only one here with ru, uk and cs confirmed |

### What this means

- **Only Hibiki can be tested as a direct S2S model in our setting today.**
  It does fr → en only. The other direct models need a port first, and
  most of them are zh/en. The models with ru and uk are Seamless and
  Qwen3-Omni, and both are out on gate 1 or 2.
- **fr → en is a fair test of the idea.** Our cascade also does fr → en:
  Nemotron hears French, TranslateGemma translates any pair, and Kokoro
  speaks English. So "is a direct model better than our cascade?" can be
  answered on the same audio with real numbers. We read the English output,
  and FLEURS has the reference translations.
- **An independent benchmark points the same way.**
  [COMPASS](https://arxiv.org/abs/2606.03241) covered 1,248 model–language
  configurations, cascades and end-to-end systems:
  - translation quality was close between the two;
  - cascades did better on timing and on keeping the speaker's voice;
  - end-to-end systems produced more natural speech.

## 3. The test

### 3.1 Test set

- **FLEURS** (CC-BY-4.0).
  - The same sentences are read in each language, so every recording has a
    reference translation.
  - About 100 sentences each for ru, uk, cs, en and fr. Other languages are
    added for a model that needs them.
- **Our own recordings of conversation in en, ru, uk and cs:**
  - short replies that broke quickmt ("Да", "Привет!", "Пока!", "Ok"), plus
    numbers, names and times;
  - two or three monologues of one to two minutes;
  - a laptop microphone in a room with noise.

  References for these are written by hand.
- Recordings stay outside the repository, because of their size and the
  people's voices. The repository keeps the list, the references and the
  FLEURS ids.

### 3.2 Measures

All systems are measured the same way.

- **Translation quality.**
  - chrF++ against the reference, computed in Rust, with no Python needed.
  - A blind score from 1 to 5, given by us. For pairs we know natively, the
    score covers about 40 utterances per direction. For other pairs, only
    the English side is scored.
  - Invented content and omissions are counted separately, along with
    failures on short replies.
- **Latency per utterance.**
  - `L_stop`: from the end of the source speech to the first translated
    sound. This is what `tolmachukd bench` reports today as "end to end".
  - `L_end`: from the end of the source speech to the end of the translated
    audio.
  - For simultaneous models (Hibiki), also the lag while the speaker is
    still talking. Here they can be ahead of the cascade, which waits for the
    end of the phrase.
  - Published numbers such as StreamLAAL measure something else. All systems
    are compared on our own measures.
- **Speech.**
  - Intelligibility: the output audio goes through Nemotron, and its text is
    compared with the translation (WER).
  - Naturalness: a score from 1 to 5.
- **Resources.** Peak memory, load time, real-time factor and CPU/GPU load,
  on the i5-1335U and the M4 Pro.

### 3.3 Harness

- `tolmachukd bench` grows a test-set mode. It takes a list of WAV files and
  runs each through a configured session, cascade or S2S, from a `wav_file`
  endpoint. It writes one JSON line per utterance:
  - id;
  - source text;
  - translation;
  - output WAV path;
  - the latencies above;
  - memory.
- `tolmachukd eval score` computes chrF++ and the ASR round trip from those
  lines.
- A model without a Rust engine yet is run with its own tool and writes the
  same lines, so all the numbers line up:
  - `hibiki-rs`;
  - `llama-mtmd-cli`;
  - llama.cpp's `llama-tts`;
  - a reference Python script on whatever hardware it needs.

The harness stays useful after this decision. Phase 1 marks a package
`tested = true` only after a `selftest` and live calls, and this test set
makes that repeatable.

## 4. Steps

| Step | Size | Done when |
|---|---|---|
| **E0. Thresholds** | S | The thresholds below are written down, and so is who scores which pair |
| **E1. Test set and harness** | M | FLEURS and our recordings are fetched. `bench` writes JSON lines, and `eval score` scores them |
| **E2. Baseline** | S | The best cascade is measured on the i5-1335U and the M4 Pro: Nemotron + TranslateGemma + Kokoro/Piper for en ↔ ru, en ↔ uk and fr → en, and the same with quickmt where it exists |
| **E3. Hibiki vs the cascade, fr → en** | S | Hibiki 1B and 2B run through `hibiki-rs` (Metal on the Mac, CPU on the i5) on the same audio as E2, and are scored. This is the direct answer to "is S2S better than our cascade" |
| **E4. Hibiki-Zero** | S to check, M to port | Check whether `hibiki-rs` loads it (same family). If not, score it through a community MLX port on the Mac first, then decide on a port. Its license is non-commercial, which is acceptable if it is clearly better |
| **E5. Speech → translated text** | S each, M for an engine | LFM3-Audio-2B (llama.cpp, with its own TTS), Gemma 4 E2B/E4B (llama.cpp) and Canary-1B-v2 (ONNX), on the same test set |
| **E6. Models that need a port** | L, only if triggered | Only if E3/E4 show that direct S2S is clearly better, and a model with a port would add languages we need (LIVoice-Simul, Seamless, UniSS, S3-S2ST). Its reference code is run on rented hardware, scored by the same harness, and the port is estimated |
| **E7. Decision** | S | Done, 2026-12-17: `ast` + TTS (section 5). `simple-app-plan.md` is updated. The results go into `docs/models.md` with the engine (`ast-plan.md`, A4) |

Proposed thresholds for E0, so that "better" is decided before the numbers
come in:

- **Quality:** the score is higher than the cascade's on the same pair, with
  no more failures on short replies.
- **Latency:** `L_stop` is at most the cascade's plus 300 ms, on the same
  machine. For a simultaneous model, lower lag while the speaker talks may
  make up for a slightly later end.
- **Memory:** both directions together use at most 6 GB on the 16 GB laptop.
  Today the cascade with TranslateGemma uses about 5.5 GB on the Mac.
- **Speed:** with both directions running, the real-time factor of each is
  below 0.7 (some headroom) on the i5-1335U or a slightly stronger laptop.
  On the M4 Pro it only has to run.

Notes for the llama.cpp steps (E5):

- **Rust bindings.** `tolmachuk-llama` uses `llama-cpp-2` 0.1.161. LFM3-Audio
  needs llama.cpp b11960 or later, and Gemma 4 streaming audio needs b12237.
  Check which llama.cpp that crate builds and whether it exposes `mtmd` and
  TTS. If not, update it or bind them ourselves.
  - Checked for Gemma 4: the bundled llama.cpp has its audio encoder and
    lazy mode, and the crate has an `mtmd` feature, but it does not expose
    lazy mode (`ast-plan.md`, engine 1).
  - Since `ast-plan.md` A4, `tolmachuk-llama` takes the crate from git
    (llama.cpp of 2026-12-04): 0.1.161's llama.cpp was 13–23% slower with
    Gemma 4.
- **Where the engine plugs in.** Decided: a separate `ast` role
  (`ast-plan.md`, A2). The other option was an `AsrEngine` that returns
  text in the target language, followed by a pass-through translator. With
  MT gone it makes no sense.
- **Gemma's length limit.** Utterances are cut at 30 s.
- **Source text.** Check whether one call can return both the transcript and
  the translation, which the conversation view needs.
  - Answered in section 6: Gemma 4 gives both in one answer, while Canary
    needs two passes.

Notes for Hibiki (E3, E4):

- **Runtime.** `hibiki-rs` is built on candle, a fourth runtime next to
  sherpa-onnx, CTranslate2 and llama.cpp. If S2S wins, the cascade's
  runtimes go, so the count drops. E3 checks whether `hibiki-rs` (or the
  `moshi` crate) links into `tolmachukd` as a library.
- **No Vulkan.** candle has no Vulkan backend, so on Windows and Linux it
  runs on the CPU. The i5 numbers in E3 show whether that is enough.
- **llama.cpp instead.** omni.cpp says it runs Hibiki 1B through llama.cpp.
  If that holds, there is no fourth runtime, and Windows gets Vulkan. It is a
  tiny project, so E3 checks this claim and does not rely on it.

Run the survey in section 2 again:

- before the catalogue's package list is frozen;
- after that, every three months or so, or whenever a new candidate appears.

Things to watch:

- new input languages for Hibiki-Zero (Kyutai say one needs under 1000 h of
  speech);
- more languages in LIVoice-Simul, and any ports of it;
- llama.cpp gaining S2S models;
- Qwen and Gemma omni models gaining speech output in ru and uk.

## 5. Decision and what changes in the simple-app plan

### Decision (E7), made 2026-12-17: `ast` + TTS

- **The daemon moves to speech → translated text.** One model gives the
  source text and the translation, and our TTS speaks it. The cascade's ASR
  and MT go once the new path works in live calls. The work is planned in
  [`ast-plan.md`](ast-plan.md).
- **Why.**
  - Gemma 4 E4B and Canary-1B-v2 translate better than the cascade on
    FLEURS. Into ru and uk they lead by 4–7 chrF points.
  - E2B is level with the cascade or better.
  - All three recognise speech better than Nemotron.
  - On gate 2 (the i5-1335U):
    - Canary passes easily;
    - E2B is at the line, with real-time factors of 0.62 and 0.71;
    - E4B was not run with both directions; one direction alone already
      takes 0.69–0.82, so it is for stronger computers.
  - Gemma runs in the llama.cpp we already build.
- **On what.** chrF and WER on 24 FLEURS sentences per direction (section
  6). Gate 3 was meant to be decided by native review, which was not done.
  The team decided that the measurements are enough, and our own judgement
  comes from live use (`ast-plan.md`, A5).
- **Still to check before the cascade goes** (`ast-plan.md`, A1 and A5):
  - short replies;
  - ru ↔ uk;
  - the Mac;
  - live calls with VAD splits and early speech.
- **No direct S2S model passed.**
  - Hibiki is fr → en only and failed gate 2 on the i5.
  - LFM3-Audio has no ru or uk.
  - The others need a port.
  - The `S2sEngine` seam stays, and the survey in section 2 is run again as
    planned.
- **No streaming ASR stays for live source text** (decided the same day).
  The conversation view shows a phrase when it ends.

The options were:

- against the cascade, if a direct S2S model passed the gates;
- `ast` + TTS, if a speech → translated text model won;
- keeping the cascade, if nothing won.

### Phase 1

- **The catalogue's roles are `ast`, `tts` and `s2s`.**
- **For each direction the recommender picks** one `s2s` package, or an
  `ast` package and a TTS. One `ast` package serving both directions is
  preferred.
- **The first package list:**
  - Gemma 4 E2B and E4B;
  - Kokoro, and Piper for ru and uk;
  - Canary-1B-v2 later, once its runtime is settled.

## 6. Results

### E3, first run: i5-1335U, 2026-12-17

A smoke test, not the quality verdict:

- The input was Kyutai's own demo clip (`sample_fr_hibiki_crepes.mp3`): 56 s,
  one speaker, a crêpe recipe. It probably favors Hibiki, and it has no
  reference translation. The fair quality test needs the E1 test set.
- Both systems got the same WAV. The cascade ran with `tolmachukd run` from a
  `wav_file` input in real time.
- Hibiki ran with `hibiki-rs gen --cpu`, Kyutai's code unchanged. On
  Windows it needs `CMAKE_POLICY_VERSION_MINIMUM=3.5` to build: the
  `sentencepiece-sys` crate's CMake file is too old for CMake 4.
- Hibiki 2B was not tried. On the CPU, candle loads the bf16 weights as f32:
  6.2 GB becomes about 12.4 GB, which this 16 GB laptop cannot hold. It
  stays for the Mac, where Metal keeps bf16.

| | Cascade: Nemotron (CPU) + TranslateGemma 4B (Iris Xe, Vulkan) + Kokoro (CPU) | Hibiki 1B: `hibiki-rs`, candle, CPU, f32 |
|---|---|---|
| Keeps up with speech | No. Delay from the end of a phrase to its translation grew from 1.6 s (first phrase) to 24.6 s (end of the clip). Single phrases are fast enough, a monologue is not | No. 608 ms per 80 ms step, 7.6 times slower than real time: the 56 s clip took 431 s |
| Peak memory | 5.0 GB | 9.3 GB working set, 9.0 GB private. More than was free (7 GB), so Windows paged |
| Load | About 9 s | 12.5 s |
| Translation | Fluent. ASR errors carried through: "il vous faudra de la farine" heard as "il vous fera…", so "he will give you some flour"; the list "eggs, milk, sugar" was lost. Kokoro silently skipped "pancakes", a word missing from its lexicon (`OOV word skipped`) | Fluent and complete at first: it kept the whole list of ingredients. It degraded near the end ("a hot pancook", "a small layer of bread", "when the all about the pancake turns into a clear red"). The last sentence is missing, because output stops when the input ends |

What it shows:

- **Hibiki installs as promised.** One Rust binary, no Python, the weights
  from Hugging Face. Gate 1 passes for running it; linking it into
  `tolmachukd` is still to check.
- **Gate 2 fails as it stands.** Each 80 ms step reads every weight. In f32
  that is about 7 GB per step, more than this laptop's memory can deliver in
  80 ms, so the run is bound by memory bandwidth, not by the code. 8-bit
  weights (about 1.9 GB) or 4-bit ones would fit the budget in principle.
  - The `moshi` crate loads quantized `.gguf` weights (`load_lm_model`), but
    Kyutai publish none for Hibiki, so making a q8 GGUF is the next check.
  - The other routes are llama.cpp (omni.cpp) and the Mac (Metal, bf16).
- **The cascade does not keep up on this laptop either.** On a continuous
  monologue it falls behind; single-phrase `bench` numbers did not show
  this. Which stage limits it is still to measure. TranslateGemma takes 1–2 s
  a sentence on the Iris Xe, and Kokoro and Nemotron share the CPU.
- **Kokoro drops words that are not in its lexicon** instead of spelling
  them through espeak. This is a cascade bug to fix whatever the outcome.

### SeamlessM4T v2 through unity.cpp, 2026-12-17

The idea was to run v2's speech → text through `unity.cpp`, then speak the
text with our TTS. It does not work without a port.

- **What `unity.cpp` covers.** It is in `seamless_communication/ggml` and
  runs speech → text, ASR and text → text for v1 models.
  - Meta host converted files for v1 only, in f32: large is 11.5 GB, medium
    6.9 GB.
  - The converter (`ggml_convert.py`) needs fairseq2 0.2, which runs only on
    Linux. Users would get a converted file, so this does not affect gate 1.
- **Why v2 does not run.**
  - v2's speech encoder is `conformer_shaw`: Shaw relative position
    attention (`rel_k_embed`, positions clipped to −64…+8, no relative
    values).
  - `unity.cpp`'s conformer implements only v1's relative attention
    (Transformer-XL style: `r_proj`, `u_bias`, `v_bias`), and the converter
    has no case for Shaw. A converted v2 file would fail at the first encoder
    layer.
- **The port.**
  - Add Shaw attention to `fairseq2.cpp`: clip the relative positions, look
    up `rel_k_embed`, and add q·rel_kᵀ to the attention scores. Then check
    it layer by layer against the PyTorch model. Size: S/M.
  - The ggml in `unity.cpp` is a 2023 fork. It has CPU (with OpenBLAS),
    CUDA, Metal and OpenCL, but no Vulkan.
  - It would clash with llama.cpp's ggml in one binary, so it would run as a
    separate program, as espeak-ng does.

### LFM3-Audio-2B, first run: i5-1335U, 2026-12-17

- **Setup.**
  - Official llama.cpp build b13413 for Windows with Vulkan (`llama-server`,
    all layers on the Iris Xe).
  - `LFM3-Audio-2B-Q4_K_M.gguf` (1.1 GB) and `mmproj-LFM3-Audio-2B-Q8_0.gguf`
    (0.3 GB).
- **Input.** The same French clip, cut at pauses into 12 phrases of 1–8 s,
  as our VAD would. Each phrase was sent whole to the OpenAI-style API:
  `input_audio` for speech, `/v1/audio/speech` for TTS.
- **Prompts.** The model card's own system prompts, temperature 0.
- **License.** LFM Open License v1.0: commercial use is free below $10M
  annual revenue.

| | Time per phrase (1–8 s of speech) | Translation |
|---|---|---|
| **Speech → English text in one step** (`Translate the following speech from French to English in text form.`) | 0.9–3.4 s | Poor. "Nous allons préparer des crêpes" came out as "We are going to prepare scripts", "une pincée de sel" as "a baking sponge", and "Faites cuire les crêpes dans une poêle chaude…" as "Pour cream in a warm cloth…". Q8_0 made the same mistakes, so the cause is the model, not the quantization |
| **French ASR** (`Perform ASR in French.`) | 0.5–2.3 s | Very good, better than Nemotron on this clip: "une pincée de sel, du sucre", "la pâte doit être assez fluide", "la crêpe est prête". It shared one of Nemotron's errors ("il vous fera" for "il vous faudra") |
| **Then French text → English** (`Translate the following French text into English.`) | 0.5–1.6 s | Good, close to TranslateGemma: "Cook the crepes in a hot skillet, pour a small ladle of batter into the skillet…". One mistranslation, "Posé sur le feu" → "Placed on the fire" |
| **Then LFM3's own TTS** (English, female voice) | 1.1–1.3 times the length of the speech it makes. 54 s of speech took 63 s | Clear voice |

- **Memory.** The server peaked at 2.7 GB.
- **Load.** About 9 s, plus about 10 s for the first request, which
  compiles the Vulkan shaders.

What it shows:

- **One model can do the whole cascade.** One 1.4 GB pair of files does ASR,
  then text translation, then TTS, through mainline llama.cpp, which we
  already build. That is gate 1, and it would replace three runtimes with
  one.
- **Its quality comes from that chain, not from its one-step speech
  translation.** The documented "speech → text in another language" mode
  was much worse on this clip than ASR followed by text translation with the
  same model.
- **On this laptop it does not keep up as one sequential chain.** The
  phrases run from 3.0 s to 55.6 s of the clip, 52.6 s in all, 48.6 s of it
  speech. For them:
  - ASR took 14 s;
  - translation took 11 s;
  - TTS took 63 s.

  That is about 1.7 times real time. TTS alone is slower than real time, so
  gate 2 fails here as it stands. Things to try:
  - streaming TTS (it can start speaking before synthesis ends);
  - keeping Kokoro or Piper for speech;
  - the Mac.
- **Languages.** No ru, uk or cs, so we cannot judge it as native speakers.
  Next, the E1 test set with FLEURS references would score its de/fr/es/pl ↔ en
  against the cascade.

### Gemma 4 E2B and E4B, first run: i5-1335U, 2026-12-17

- **Setup.**
  - The same llama.cpp build (b13413, Vulkan, all layers on the Iris Xe).
  - Google's QAT q4_0 GGUF files, Apache-2.0:
    - E2B: 3.35 GB, plus a 0.99 GB `mmproj`;
    - E4B: 5.15 GB, plus a 0.99 GB `mmproj`.
- **Prompt.** The model card's speech translation prompt, temperature 0,
  thinking off. One call returns the transcript, a newline, then
  `English: ` and the translation, so the conversation view gets both
  texts. All 216 answers (108 per model) came in that format.
- **Inputs.**
  - The same 12 French phrases as LFM3-Audio.
  - 24 sentences from the FLEURS dev set (CC-BY-4.0) that exist in ru, uk
    and en, one speaker each, 3–17 s long. FLEURS has the same sentences in
    every language, so the other language's text is the reference. Four
    directions: ru → en, uk → en, en → ru, en → uk.
- **Cascade baseline.** `tolmachukd bench` with our engines on the same
  clips: Nemotron 3.5 streaming, TranslateGemma 4B on the Iris Xe, then
  Kokoro (en) or Piper (ru voice). Each clip is one utterance.
- **Score.** chrF2, written for this test because sacrebleu is not
  installed. It uses the same formula, but treat it as a rough number: 24
  sentences per direction, so gaps of 1–2 points are noise. Side by side
  tables of source, reference, cascade, E2B and E4B were made for native
  review, which decides gate 3.

Translation quality, chrF against FLEURS (higher is better):

| | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| Cascade (Nemotron + TranslateGemma) | 57.8 | 55.1 | 51.6 | 49.8 |
| Gemma 4 E2B | 60.0 | 56.8 | 52.5 | 54.4 |
| Gemma 4 E4B | **61.2** | **61.8** | **56.0** | **57.1** |

Recognition, word error rate of the transcript (lower is better):

| | ru | uk | en |
|---|---|---|---|
| Nemotron 3.5 (cascade) | 16.4% | 23.2% | 15.0% |
| Gemma 4 E2B | 8.7% | 19.8% | 11.8% |
| Gemma 4 E4B | **6.5%** | **9.9%** | **8.8%** |

Speed and memory:

| | Cascade | Gemma 4 E2B | Gemma 4 E4B |
|---|---|---|---|
| End of speech → translated text, FLEURS, median (sentences of 8–10 s) | 3.5–4.1 s: ASR 0.3–0.4 s, then TranslateGemma 3.0–3.6 s | 3.6–4.2 s | 6.7–7.4 s |
| Real-time factor, one direction, FLEURS | | 0.38–0.44 | 0.69–0.82 |
| Real-time factor, ru → en and en → ru at once on one server (`-np 2`), both speaking all the time | | 0.62 and 0.71; 3.8 GB | |
| French phrases (1–8 s): time per phrase | | 0.8–3.7 s; 6.9 s for the 8.3 s phrase | 1.9–8.1 s |
| French phrases: total for 48.6 s of speech | | 27–31 s (RTF 0.56–0.64) | 49–50 s (RTF 1.0) |
| Peak working set, default loading | 5.0 GB (E3) | 4.2 GB | 9.4 GB |
| Peak working set, `--lazy-mode on` | | **3.4 GB** | **5.1 GB** |
| Load | about 9 s | 7 s | 9 s |

- **Memory.**
  - Gemma 4's E models carry large per-layer embedding tables.
  - With `--lazy-mode on`, llama.cpp reads their rows from disk when it
    needs them instead of keeping them in memory. The text and the speed
    stayed the same, and E4B dropped from 9.4 GB to 5.1 GB.
  - Loading without mmap (`--load-mode none`) gave 7.3 GB.
  - Our llama.cpp engine needs the same option.
  - The lazy runs had the model file in the disk cache. Reading those rows
    from a cold disk may be slower.
  - These figures are for Gemma alone. TTS (Kokoro or Piper) and a second
    direction come on top. The second direction added 0.4 GB on E2B.
  - On the Iris Xe, Vulkan memory is shared system memory. In the
    two-direction run, Windows' "GPU Process Memory, Shared Usage" counter
    peaked at 3.1 GB, against 4.05 GB of private bytes, so it seems to be
    counted inside them.
- **What `bench` measures.**
  - Each sentence is one utterance, and the time is until the whole
    translation is ready.
  - Live, the VAD splits speech at 4 s pauses, so both systems get shorter
    pieces.
  - Live, early speech starts TTS from the first words of a streamed
    translation. Gemma's translation streams too, after the transcript, so
    it can feed the same early speech.
  - A fair live comparison is `tolmachukd run` on a `wav_file`, as in E3, once
    Gemma is an engine.
- **Contention.** Part of the cascade's uk → en run overlapped with loading
  E2B, so its times there may be a little high.

The French clip:

- Both Gemmas got "il vous faudra" right, where Nemotron and LFM3 both
  heard "il vous fera".
- Both heard "les œufs" as "les eaux" and translated "the waters". LFM3
  got that word right.
- E2B's English is close to TranslateGemma's: "For this, you will need
  flour, eggs, milk, a pinch of salt, sugar and butter."

A cascade bug found on the way:

- In the 48 English sentences, sherpa-onnx logged 70 words as out of
  vocabulary, and Kokoro skipped them. They were common words: "countries",
  "animals", "created", "begins". Before, only "pancakes" was known.
- Most are inflected forms that `lexicon-us-en.txt` lacks.
- A few, such as "men", are in the lexicon, so the lookup misses words too.
- Our Kokoro config reads English from the lexicon only (`phonemizer =
  "none"`). The model folder also ships `espeak-ng-data`. A fallback to
  espeak-ng for unknown words, run as a child process as for Piper, is the
  likely fix.
- Until then, any chain that speaks English with Kokoro drops such words,
  Gemma's included.

What it shows:

- **E2B is on par with the cascade, with one model instead of two.**
  - It would replace Nemotron and TranslateGemma.
  - Its chrF is on par for ru → en, uk → en and en → ru (+0.9 to +2.2,
    within noise). It is ahead for en → uk (+4.6).
  - Its recognition errors are fewer in every language.
  - It makes its own bad mistakes:
    - "The satellite in space" became "The sunlight in space", and the
      Ukrainian followed.
    - "It is Martelly's fifth CEP" came out as "Він буде головним CEP".
  - In `bench`, text comes about as soon as the cascade's: about 4 s after
    a 9 s sentence.
  - It takes 3.4 GB.
  - Gate 1 passes. Native review decides gate 3.
  - Gate 2 is at the line. With both directions speaking all the time on
    one server, the real-time factors were 0.62 and 0.71, without TTS. In a
    real call people take turns, so it is rarely that busy.
- **E4B is the clear quality leader: it translates and recognises best of
  everything tested so far, Ukrainian included.** Canary-1B-v2, tested
  after it, recognises English better and translates into ru and uk as
  well (see its section).
  - Its chrF is 3.4–7.3 above the cascade's.
  - It makes less than half Nemotron's errors on uk.
  - With lazy loading it takes 5.1 GB for one direction, without TTS. That
    is too close to 6 GB to leave room for TTS and the other direction.
  - On the Iris Xe it is too slow: about 7 s after a 9 s sentence, and a
    real-time factor of 1.0 on short phrases.
  - It is the one to try on the Mac and on a discrete GPU.
- **Not streaming.**
  - Gemma hears a phrase only after it ends, so the wait grows with phrase
    length: 6.9 s for an 8.3 s phrase.
  - The cascade's ASR streams, but its MT also waits for the end of the
    phrase, so in these numbers the two are even.
  - Things to try:
    - shorter phrases (our VAD can split at 4 s);
    - llama.cpp's streaming audio input (b12237);
    - stopping after the transcript line to show it early.
- **The transcript comes first.** Generation time includes the transcript.
  A prompt that asks only for the translation would be faster, but the
  conversation view would lose the source text.
- **Next:**
  - native review of the side by side tables (en ↔ ru, en ↔ uk);
  - a live run with VAD splits and early speech;
  - the Mac;
  - fixing Kokoro's lexicon misses, which matter for every option.

### Canary-1B-v2, first run: i5-1335U, 2026-12-17

- **Setup.**
  - transcribe.cpp 0.6.0 (MIT), its prebuilt Windows library with Vulkan,
    called through its Python binding.
  - `canary-1b-v2-Q8_0.gguf`, 1.14 GB, CC-BY-4.0, from
    `handy-computer/canary-1b-v2-gguf`. Greedy decoding.
- **Two passes per clip.** `transcribe` gives the source text and
  `translate` gives the target text. The model cannot give both in one pass,
  so both were timed.
- **Inputs.** The same 12 French phrases and the same 24 FLEURS sentences
  in the four directions as for Gemma 4.

Translation quality, chrF against FLEURS (higher is better; gaps of 1–2
points are noise):

| | ru → en | uk → en | en → ru | en → uk |
|---|---|---|---|---|
| Cascade (Nemotron + TranslateGemma) | 57.8 | 55.1 | 51.6 | 49.8 |
| Gemma 4 E2B | 60.0 | 56.8 | 52.5 | 54.4 |
| Gemma 4 E4B | **61.2** | **61.8** | 56.0 | **57.1** |
| Canary-1B-v2 | 56.2 | 54.2 | **57.4** | 55.4 |

Recognition, word error rate of the transcript (lower is better):

| | ru | uk | en |
|---|---|---|---|
| Nemotron 3.5 (cascade) | 16.4% | 23.2% | 15.0% |
| Gemma 4 E2B | 8.7% | 19.8% | 11.8% |
| Gemma 4 E4B | **6.5%** | **9.9%** | 8.8% |
| Canary-1B-v2 | 6.8% | 13.8% | **6.4%** |

Speed and memory:

| | Cascade | Gemma 4 E2B | Gemma 4 E4B | Canary-1B-v2 |
|---|---|---|---|---|
| End of speech → translated text, FLEURS, median (sentences of 8–10 s) | 3.5–4.1 s | 3.6–4.2 s | 6.7–7.4 s | **0.82–0.93 s**; 1.7–1.8 s with the transcript pass as well |
| Real-time factor, one direction, FLEURS | | 0.38–0.44 | 0.69–0.82 | **0.19–0.21** with both passes |
| Real-time factor, ru → en and en → ru at once, both speaking all the time | | 0.62 and 0.71 (one server, `-np 2`) | | **0.37 and 0.43** (one model, two sessions) |
| French phrases (48.6 s of speech), Vulkan | | 27–31 s (RTF 0.56–0.64) | 49–50 s (RTF 1.0) | both passes: 0.75–2.1 s per phrase; 14.6 s (RTF 0.30) |
| French phrases, CPU only | | | | both passes: 0.64–3.6 s per phrase; 21.0 s (RTF 0.43) |
| Peak working set, one direction | 5.0 GB (E3) | 3.4 GB (lazy) | 5.1 GB (lazy) | **1.7 GB** on Vulkan, 1.6 GB on CPU |
| Peak working set, both directions at once | | 3.8 GB (lazy) | | **2.0 GB** |

- **Memory** was measured in a second run. Its text matched the first run:
  59 of 60 translations were the same word for word.
  - One direction on Vulkan: peak working set 1.74 GB, private bytes
    2.07 GB. The "GPU Process Memory, Shared Usage" counter peaked at
    1.28 GB. As with Gemma, it seems to be counted inside the private
    bytes.
  - One direction on CPU: 1.62 GB working set, 0.90 GB private. The model
    file is mapped from disk, so it counts in the working set but not in
    the private bytes.
  - Both directions at once, one model with two sessions: 1.96 GB working
    set, 2.29 GB private, GPU shared 1.46 GB. The second direction adds
    about 0.2 GB.
  - Two models, one per direction: 3.17 GB working set, 3.84 GB private,
    and hardly faster (RTF 0.35 and 0.40). The GPU, not the shared model,
    seems to be the limit, so one shared model is the better choice.
  - These figures include the Python interpreter that drove the run (tens
    of MB). TTS comes on top, as for Gemma.
- **Both directions at once.**
  - transcribe.cpp runs one compute call at a time per model, so the
    sessions of one model wait for each other.
  - With both people speaking all the time and both passes per clip, text
    came 3.7–3.8 s after the end of a sentence (median; at most 6.1 s),
    instead of 1.7–1.8 s. That is the cascade's latency for one direction.
  - With the source text from our streaming ASR, Canary would only
    translate and the two directions would wait less for each other. That
    case was not measured.
  - In a real call people seldom speak at the same time, so this is the
    worst case.

The French clip:

- The translate pass got "il vous faudra" right ("For this, you will need
  flour…"). The transcript pass heard "il vous fera", as Nemotron and LFM3
  did.
- The two passes are independent, so the source text shown and the
  translation can disagree.
- Its errors:
  - "saladier" left in French;
  - "pâte" as "paste";
  - "la crêpe est prête" as "the pan is ready";
  - "roux clair" as "bright red".

Errors into English from Ukrainian:

- "супутник" (both satellite and companion) became "companion";
- a "WiFi door bell" became "making a call to the door with Wi-Fi".

What it shows:

- **By far the fastest.**
  - Text comes about 0.9 s after a 9 s sentence, about four times sooner
    than the cascade or E2B.
  - Both passes together run at a real-time factor of 0.2 on the Iris Xe.
    Both directions at once, with both people speaking all the time, run
    at 0.37 and 0.43 on one model.
  - On the CPU alone, one direction runs at 0.43.
- **By far the smallest.** Both directions at once take 2.0 GB, against
  3.8 GB for E2B. Both figures are without TTS.
- **Quality depends on the direction.**
  - Into Russian and Ukrainian it is level with E4B, the best, and 5.6–5.8
    points above the cascade.
  - Into English it is at the cascade's level, within noise.
- **Recognition.**
  - It recognises English best of all.
  - In Russian it is close to E4B.
  - In Ukrainian it falls between E4B and E2B.
  - It beats Nemotron in all three.
- **Source text costs a second pass.** That makes 1.8 s instead of 0.9 s.
  The other way: keep a streaming ASR for the live source text, as now, and
  let Canary only translate.
- **Only en ↔ X.** There is no ru ↔ uk.
- **Not streaming.** It translates one utterance at a time.
- **Gate 1 needs a check.**
  - transcribe.cpp ships as a prebuilt library (`transcribe.dll` with its
    own ggml DLLs, Vulkan or Metal) behind a C API.
  - Check whether it loads beside our statically linked llama.cpp, and
    whether one more native dependency is acceptable.
  - Second route: the ONNX export through ONNX Runtime, which we already
    ship.
  - Third route, to verify: sherpa-onnx already runs NeMo Canary
    (Canary-180M-flash). If its loader takes a 1B-v2 export made with
    sherpa's export script, Canary needs no new runtime at all.
- **Gate 2 passes.**
  - Speed passes easily: 0.37 and 0.43 with both directions busy, against
    the 0.7 limit.
  - Both directions take 2.0 GB of the 6 GB budget. TTS memory was not
    measured with it, but should fit in the rest.
  - When both people speak at once, each waits for the other's calls: text
    comes about 3.7 s after a sentence instead of 1.8 s, with both passes.
    That counts against the latency threshold of gate 3.
- **Gate 3.** Native review decides.
- **Next:**
  - native review of the side by side tables, which now have a Canary
    column;
  - try a chain where Canary translates into ru/uk and a Gemma model
    translates into en;
  - check how transcribe.cpp would link into `tolmachukd`.
