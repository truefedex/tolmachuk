# Direct speech-to-speech or the cascade: evaluation plan

Status: proposal, 2026-12-17. To do before the first package list of Phase 1
of [`simple-app-plan.md`](simple-app-plan.md). Sizes as there: S = days,
M = one to two weeks, L = several weeks.

Tolmach translates with a cascade: ASR, then MT, then TTS. That means:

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

1. **Easy to install.** It runs inside `tolmachd` with nothing more for the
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
    who can use Tolmach. LIVoice-Simul's card, for example, says it is not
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
| [Hibiki 2B and 1B](https://github.com/kyutai-labs/hibiki) (Kyutai) | fr → en | Weights CC-BY-4.0 (code MIT/Apache) | Rust `hibiki-rs` (candle; Metal, CUDA, CPU), MLX on macOS, MLX-Swift on iPhone, PyTorch. A small new project, [omni.cpp](https://github.com/Gitguy268/omni.cpp), runs Hibiki 1B through llama.cpp (`libmtmd`) | Simultaneous: it speaks while the speaker talks. The 1B is meant for devices. One direction only. The only direct S2S with a plausible path through gate 1 (whether it links into `tolmachd` is checked in E3) |

### Direct S2S that needs a port

| Model | Languages | License | Runtime today | Size |
|---|---|---|---|---|
| [Hibiki-Zero 3B](https://github.com/kyutai-labs/hibiki-zero) (Kyutai) | fr, es, pt, de → en | Weights [CC-BY-NC-SA-4.0](https://huggingface.co/kyutai/hibiki-zero-3b-pytorch-bf16) | Python, "requires an NVIDIA GPU" (8–12 GB). Community MLX ports for Apple Silicon. Same model family as Hibiki, so `hibiki-rs` may load it with changes | 3B. Kyutai say a new input language needs under 1000 h of speech |
| [LIVoice-Simul-4B](https://huggingface.co/tencent/LIVoice-Simul-4B) (Tencent, 2026-12-15) | zh, en, ja, ko (10 directions); a 0.6B sibling does zh ↔ en | Apache-2.0, but "not intended for use within the European Union". Gated, and voice cloning needs consent | Python server, "a single BF16-capable NVIDIA GPU" per session | About 6B (Thinker Qwen3.5-4B, Talker 0.47B, CosyVoice3 vocoder), 14 GB in BF16. Keeps the voice and also outputs text |
| [S3-S2ST](https://github.com/zhaoyx239/S3-S2ST) (streaming and offline) | en, zh | Code MIT; the weights' license is not stated | Linux with an NVIDIA GPU (CUDA) | 4B |
| [UniSS](https://huggingface.co/cmots/UniSS) (HKUST, Soul AI Lab) | en, zh | CC-BY-4.0 | PyTorch | 2B (built on Qwen2.5-1.5B). Keeps the voice |
| [SeamlessM4T v2](https://huggingface.co/facebook/seamless-m4t-v2-large) (Meta) | About 100 input languages; speech output in about 35, incl. ru and uk (per Meta) | CC-BY-NC-4.0 | PyTorch. Meta's C++ port (`unity.cpp`, GGML) does speech → text only, [no speech output](https://github.com/facebookresearch/seamless_communication) | 2.3B |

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
| [Gemma 4 E2B / E4B](https://huggingface.co/google/gemma-4-E4B-it) (Google) | "35+ languages"; audio languages not listed one by one | Apache-2.0 | Mainline llama.cpp `mtmd` ([#21421](https://github.com/ggml-org/llama.cpp/pull/21421)); streaming audio input since [b12237](https://github.com/ggml-org/llama.cpp/releases/tag/b12237) | Speech translation is a documented task. Audio up to 30 s. E4B is 4.5B effective, 8B with embeddings |
| [Canary-1B-v2](https://huggingface.co/nvidia/canary-1b-v2) (NVIDIA) | en ↔ 24 European languages, incl. ru, uk, cs | CC-BY-4.0 | Community ONNX ([istupakov/canary-1b-v2-onnx](https://huggingface.co/istupakov/canary-1b-v2-onnx)), CoreML, and the C++ ggml runtime [CrispASR](https://github.com/CrispStrobe/CrispASR) | Same family as Parakeet v3, which we ship. Per utterance, not streaming. The only one here with ru, uk and cs confirmed |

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
    sound. This is what `tolmachd bench` reports today as "end to end".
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

- `tolmachd bench` grows a test-set mode. It takes a list of WAV files and
  runs each through a configured session, cascade or S2S, from a `wav_file`
  endpoint. It writes one JSON line per utterance:
  - id;
  - source text;
  - translation;
  - output WAV path;
  - the latencies above;
  - memory.
- `tolmachd eval score` computes chrF++ and the ASR round trip from those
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
| **E7. Decision** | S | The results are in `docs/models.md`, the decision is made (below), and `simple-app-plan.md` Phase 1 is updated |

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

- **Rust bindings.** `tolmach-llama` uses `llama-cpp-2` 0.1.161. LFM3-Audio
  needs llama.cpp b11960 or later, and Gemma 4 streaming audio needs b12237.
  Check which llama.cpp that crate builds and whether it exposes `mtmd` and
  TTS. If not, update it or bind them ourselves.
- **Where the engine plugs in.**
  - A speech → translated text engine can be an `AsrEngine` that returns
    text in the target language, followed by a pass-through translator, with
    no new stage.
  - A separate `ast` role would be cleaner. E5 decides between the two.
- **Gemma's length limit.** Utterances are cut at 30 s.
- **Source text.** Check whether one call can return both the transcript and
  the translation, which the conversation view needs.

Notes for Hibiki (E3, E4):

- **Runtime.** `hibiki-rs` is built on candle, a fourth runtime next to
  sherpa-onnx, CTranslate2 and llama.cpp. If S2S wins, the cascade's
  runtimes go, so the count drops. E3 checks whether `hibiki-rs` (or the
  `moshi` crate) links into `tolmachd` as a library.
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

### Decision (E7)

- **Against the cascade** if one direct S2S model passes the gates for any
  pair it handles. That holds even if the pair is not one of ours, such as
  Hibiki for fr → en.
  - The catalogue and the simple app are then built around single models.
  - The cascade gets no further work.
  - Until a model for en/ru/uk exists, E7 also decides what those pairs do
    meanwhile: keep the cascade as it is, frozen, or not offer them.
- **`ast` + TTS** if a speech → translated text model wins (LFM3-Audio,
  Gemma 4 or Canary) but no direct model does. Each direction then has two
  stages, or one model in the case of LFM3-Audio. A streaming ASR may stay
  only for live source text in the conversation view.
- **The cascade stays** if nothing wins. If E2 shows that TranslateGemma is
  fast enough on the i5-1335U, CTranslate2 and quickmt can still be dropped:
  one runtime less, whatever happens with S2S.

### Phase 1

- **The catalogue stops assuming three roles.** A package's role is one of:
  - `asr`, `mt`, `tts`;
  - `ast` (speech → translated text);
  - `s2s`.

  For each direction the recommender picks the cheapest tested chain:
  - `s2s`;
  - `ast` + `tts`;
  - `asr` + `mt` + `tts`.

  The engine traits already have `S2sEngine`, and the pipeline already runs
  an S2S session (`dry-run --s2s`), so this is a small addition to Phase 1.
- **Order.** Phase 1's code can start now: the schema, the recommender and
  `models pin`. With the roles above it does not depend on the outcome. Only
  the catalogue's first package list waits for E7.
