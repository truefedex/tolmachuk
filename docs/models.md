# Models

Tolmach runs open models locally. `scripts/download-models.sh` fetches the
set below into `~/.local/share/tolmach/models` (override with
`TOLMACH_MODELS`), and `config/models.example.toml` wires them into an
English ↔ Russian setup. `scripts/download-models.sh --list` shows every
preset.

| preset | role | model | runtime | languages | license |
|--------|------|-------|---------|-----------|---------|
| `asr-nemotron` | ASR, streaming | Nemotron 3.5 ASR Streaming 0.6B (int8, 560 ms chunks) | sherpa-onnx `sherpa_online` | ~40, incl. en, ru, uk; language per session or auto | NVIDIA Open Model License (OpenMDW); check the model card |
| `asr-nemotron-en` | ASR, streaming | Nemotron speech streaming 0.6B, English | `sherpa_online` | en | same |
| `asr-parakeet` | ASR, per utterance | Parakeet TDT 0.6B v3 (int8) | `sherpa_offline` | 25 European, incl. ru, uk; auto-detects | CC-BY-4.0 (attribution) |
| `mt-en-ru`, `mt-ru-en`, `mt-en-uk`, `mt-uk-en` | MT | quickmt | CTranslate2 `ct2` | one direction per model | CC-BY-4.0 (attribution) |
| `tts-kokoro` | TTS | Kokoro 82M multi-lang v1.0, 54 speakers, 24 kHz | `sherpa_tts`, `model_type = "kokoro"` | en, zh | Apache-2.0 |
| `tts-piper-ru` | TTS | Piper ru_RU irina medium | `sherpa_tts`, `model_type = "vits"` + espeak-ng | ru | see `MODEL_CARD` in the archive |
| `tts-piper-uk` | TTS | Piper uk_UA ukrainian_tts medium | same | uk | see `MODEL_CARD` |

`tolmachd engines` shows which languages each configured engine handles,
and `tolmachd check` and the GUI warn when a session's language is not one
of them. The languages come from this catalogue (models are recognized by
their file or directory name, see `tolmach-core/src/catalog.rs`), from the
language pair of a CTranslate2 model, or are "any" for LLM translators.
For a model the catalogue does not know, state them in its engine section:
`languages = ["de", "fr"]` (ASR: recognized; TTS: spoken) or
`source_languages` / `target_languages` (MT).

Piper voices are trained on different datasets, and a few datasets have
non-commercial terms. Read each voice's `MODEL_CARD` before shipping it.

Libraries: sherpa-onnx (Apache-2.0), ONNX Runtime (MIT), CTranslate2 and
ct2rs (MIT), SentencePiece (Apache-2.0). `espeak-ng` (GPL-3.0) is only run as
a separate program for Piper phonemes and is not linked into Tolmach.

## Attribution

CC-BY-4.0 models (quickmt, Parakeet) require credit in the product, e.g. an
"About / Licenses" page listing the model name, authors, license and link.

## Choosing

* **Live subtitles and lowest delay**: Nemotron streaming. Text appears while
  the person speaks, and only the last ~0.5 s of audio is left to decode when
  they stop.
* **Accuracy on European languages**: Parakeet v3. It decodes the whole
  utterance after the speaker stops, so the delay grows with utterance length;
  `partial_every_ms = 1000` re-decodes during speech for subtitles at extra
  CPU cost.
* **MT**: quickmt models are small Transformers, fast on CPU in int8. For
  better quality on hard text use `kind = "llama"` with a GGUF translation
  model (slower).
* **TTS**: Kokoro sounds most natural for English. Piper voices are light and
  exist for many languages, including Russian and Ukrainian.

## Measuring on your computer

```sh
tolmachd bench --say "Привет! Как у тебя дела сегодня?"           # first enabled session
tolmachd bench -s them-to-me --say "Hello, how are you today?"
tolmachd bench --wav my-voice.wav --runs 10 --save-dir /tmp/bench  # your own recording
tolmachd bench --json ... > results.json
```

`--say` speaks the phrase with a TTS engine of the other session (one that
speaks this session's source language), or with `--say-engine ID`. A real
recording (`--wav`, one utterance per file, any rate) is a fairer ASR test.

The table shows median, p90 and max over the runs:

* **ASR real-time factor**: compute time ÷ audio length while streaming. Must
  be below 1.0 to keep up; below 0.3 leaves room for the other engines.
* **ASR first text at**: how far into the audio the first partial appeared.
* **ASR finalize**: decoding left after the speaker stops.
* **MT first sentence / whole utterance**.
* **TTS first audio**: delay before the first sound of the translation.
* **END-TO-END**: VAD silence wait (`hangover_ms`) + ASR finalize + MT + TTS
  first audio, i.e. from the moment the speaker stops to the first
  translated sound. Device buffering adds a few tens of ms.

### Measured: Apple M4 Pro (12 cores, macOS), 2026-12-16

CPU only, `config/models.example.toml`, release build, macOS voices
(`say`) as input, 5 runs. All engines load in about 1.7 s; both sessions
running take 2.6 GB of memory.

| | ru → en (Nemotron, quickmt, Kokoro) | en → ru (Nemotron, quickmt, Piper) |
|---|---|---|
| ASR real-time factor | 0.07 | 0.07 |
| ASR finalize | 70 ms | 70 ms |
| MT, one sentence | 46 ms | 63 ms |
| TTS first audio | 1000 ms (2 threads), 570 ms (4), 350 ms (8) | 240 ms |
| End to end | 1570 ms (2 threads), 1140 ms (4), 920 ms (8) | 830 ms |

Kokoro is the slowest stage, so the example config gives it 4 threads.

Found with real weights (same on every platform):

* **Nemotron needs lead-in after each utterance.** The ASR stream is reset
  between utterances; a lone short word ("Да") came out empty with 200–300
  ms of audio before it and was recognized from 400 ms. The VAD's
  `pre_roll_ms` default is therefore 400. Very short English words ("Hi!",
  "No." from a synthetic voice) were not recognized even with 1 s.
* **quickmt ru → en invents words on very short phrases**: "Привет!" →
  "Hello! I am very happy!", "Да" → "Do you know", "Пока!" → "Bye bye!
  bye". Beam size, compute type (float32 too) and the source `</s>` (quickmt's
  own code adds it, as we do) do not change it. en → ru short phrases were
  fine. Longer sentences translate well in both directions.

## GPU

GPU support is vendor-neutral: no CUDA-only paths.

* llama.cpp (`kind = "llama"`) on macOS: built with Metal by default, no
  feature needed; set `gpu_layers = 99`.
* llama.cpp (`kind = "llama"`) elsewhere: build with `--features vulkan` (any modern
  NVIDIA, AMD or Intel GPU; needs the Vulkan SDK at build time) and set
  `gpu_layers = 99` to put the whole model on the GPU.
  * Windows: `.\scripts\build-vulkan.ps1` builds it and copies it into
    `target\release` next to `tolmach-gui`. A plain `cargo build` fails there:
    llama.cpp's shader generator is a nested CMake project whose MSBuild paths
    exceed 260 characters, so the script builds with Ninja from a Visual Studio
    developer shell into a short path (`target` mapped to `T:` with `subst`,
    output in `target\vk`). A later plain `cargo build --release` puts a
    non-Vulkan `tolmachd` back into `target\release`.
* sherpa-onnx (ASR, TTS): on Windows and Linux its releases have CPU and CUDA
  libraries only; a GPU needs sherpa-onnx built with ONNX Runtime's DirectML
  provider, then `provider = "directml"`. The macOS release already includes
  ONNX Runtime's CoreML provider, and `provider = "coreml"` works as is, but
  on an M4 Pro it did not help these models: Nemotron (int8) loaded in
  1.7 s instead of 0.5 s and ran slower (real-time factor 0.10 instead of
  0.07), and Kokoro ran as fast as on the CPU. Keep `cpu` on macOS.
* CTranslate2 (quickmt): CPU only (its GPU backend is CUDA).
