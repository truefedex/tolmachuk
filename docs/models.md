# Models

Tolmachuk runs open models locally. `scripts/download-models.sh` fetches the
set below into `~/.local/share/tolmachuk/models` (override with
`TOLMACHUK_MODELS`), and `config/models.example.toml` wires them into an
English ↔ Russian setup. `scripts/download-models.sh --list` shows every
preset.

| preset | role | model | runtime | languages | license |
|--------|------|-------|---------|-----------|---------|
| `ast-gemma-4-e2b` | speech → translated text | Gemma 4 E2B, Google's QAT q4_0 GGUF + audio projector (pinned) | llama.cpp `llama_ast` | tested: speech in en, fr, ru, uk; translation into en, ru, uk (the card says 35+) | Apache-2.0 |
| `ast-gemma-4-e4b` | same | Gemma 4 E4B, the same files | same | same | Apache-2.0 |
| `asr-nemotron` | ASR, streaming | Nemotron 3.5 ASR Streaming 0.6B (int8, 560 ms chunks) | sherpa-onnx `sherpa_online` | ~40, incl. en, ru, uk; language per session or auto | NVIDIA Open Model License (OpenMDW); check the model card |
| `asr-nemotron-en` | ASR, streaming | Nemotron speech streaming 0.6B, English | `sherpa_online` | en | same |
| `asr-parakeet` | ASR, per utterance | Parakeet TDT 0.6B v3 (int8) | `sherpa_offline` | 25 European, incl. ru, uk; auto-detects | CC-BY-4.0 (attribution) |
| `mt-en-ru`, `mt-ru-en`, `mt-en-uk`, `mt-uk-en` | MT | quickmt | CTranslate2 `ct2` | one direction per model | CC-BY-4.0 (attribution) |
| `mt-translategemma` | MT | TranslateGemma 4B, Q4_K_M GGUF (mradermacher build, pinned) | llama.cpp `llama` | any pair | Gemma Terms of Use: commercial use allowed, with conditions (below) |
| `tts-kokoro` | TTS | Kokoro 82M multi-lang v1.0, 54 speakers, 24 kHz | `sherpa_tts`, `model_type = "kokoro"` | en, zh | Apache-2.0 |
| `tts-piper-ru` | TTS | Piper ru_RU irina medium | `sherpa_tts`, `model_type = "vits"` + espeak-ng | ru | see `MODEL_CARD` in the archive |
| `tts-piper-uk` | TTS | Piper uk_UA ukrainian_tts medium | same | uk | see `MODEL_CARD` |
| `tts-piper-ar` | TTS | Piper ar_JO-kareem-medium | same as `tts-piper-ru` | ar | not stated in the card; see `MODEL_CARD` |
| `tts-piper-ca` | TTS | Piper ca_ES-upc_ona-medium | same as `tts-piper-ru` | ca | CC-BY-SA-3.0-ES; see `MODEL_CARD` |
| `tts-piper-cs` | TTS | Piper cs_CZ-jirka-medium | same as `tts-piper-ru` | cs | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-cy` | TTS | Piper cy_GB-bu_tts-medium | same as `tts-piper-ru` | cy | CC-BY; see `MODEL_CARD` |
| `tts-piper-da` | TTS | Piper da_DK-talesyntese-medium | same as `tts-piper-ru` | da | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-de` | TTS | Piper de_DE-thorsten-medium | same as `tts-piper-ru` | de | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-el` | TTS | Piper el_GR-rapunzelina-low | same as `tts-piper-ru` | el | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-es` | TTS | Piper es_ES-davefx-medium | same as `tts-piper-ru` | es | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-eu` | TTS | Piper eu_ES-maider-medium | same as `tts-piper-ru` | eu | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-fa` | TTS | Piper fa_IR-amir-medium | same as `tts-piper-ru` | fa | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-fi` | TTS | Piper fi_FI-harri-medium | same as `tts-piper-ru` | fi | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-fr` | TTS | Piper fr_FR-siwis-medium | same as `tts-piper-ru` | fr | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-hi` | TTS | Piper hi_IN-rohan-medium | same as `tts-piper-ru` | hi | IndicTTS license; see `MODEL_CARD` |
| `tts-piper-hu` | TTS | Piper hu_HU-anna-medium | same as `tts-piper-ru` | hu | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-id` | TTS | Piper id_ID-news_tts-medium | same as `tts-piper-ru` | id | CC-BY-NC-SA-4.0 (non-commercial); see `MODEL_CARD` |
| `tts-piper-is` | TTS | Piper is_IS-ugla-medium | same as `tts-piper-ru` | is | not stated in the card; see `MODEL_CARD` |
| `tts-piper-it` | TTS | Piper it_IT-paola-medium | same as `tts-piper-ru` | it | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-ka` | TTS | Piper ka_GE-natia-medium | same as `tts-piper-ru` | ka | not stated in the card; see `MODEL_CARD` |
| `tts-piper-kk` | TTS | Piper kk_KZ-issai-high | same as `tts-piper-ru` | kk | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-ku` | TTS | Piper ku_TR-berfin_renas-medium | same as `tts-piper-ru` | ku | CC-BY-NC-4.0 (non-commercial); see `MODEL_CARD` |
| `tts-piper-lb` | TTS | Piper lb_LU-marylux-medium | same as `tts-piper-ru` | lb | CC-BY-NC-SA-4.0 (non-commercial); see `MODEL_CARD` |
| `tts-piper-lt` | TTS | Piper lt_LT-reginute1-medium | same as `tts-piper-ru` | lt | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-lv` | TTS | Piper lv_LV-aivars-medium | same as `tts-piper-ru` | lv | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-ml` | TTS | Piper ml_IN-meera-medium | same as `tts-piper-ru` | ml | not stated in the card; see `MODEL_CARD` |
| `tts-piper-nb` | TTS | Piper no_NO-talesyntese-medium | same as `tts-piper-ru` | nb | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-ne` | TTS | Piper ne_NP-chitwan-medium | same as `tts-piper-ru` | ne | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-nl` | TTS | Piper nl_NL-ronnie-medium | same as `tts-piper-ru` | nl | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-pl` | TTS | Piper pl_PL-gosia-medium | same as `tts-piper-ru` | pl | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-pt` | TTS | Piper pt_BR-faber-medium | same as `tts-piper-ru` | pt | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-ro` | TTS | Piper ro_RO-mihai-medium | same as `tts-piper-ru` | ro | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-sk` | TTS | Piper sk_SK-lili-medium | same as `tts-piper-ru` | sk | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-sl` | TTS | Piper sl_SI-artur-medium | same as `tts-piper-ru` | sl | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-sq` | TTS | Piper sq_AL-edon-medium | same as `tts-piper-ru` | sq | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-sr` | TTS | Piper sr_RS-serbski_institut-medium | same as `tts-piper-ru` | sr | CC-BY-NC-SA-4.0 (non-commercial); see `MODEL_CARD` |
| `tts-piper-sv` | TTS | Piper sv_SE-nst-medium | same as `tts-piper-ru` | sv | CC0-1.0; see `MODEL_CARD` |
| `tts-piper-sw` | TTS | Piper sw_CD-lanfrica-medium | same as `tts-piper-ru` | sw | not stated in the card; see `MODEL_CARD` |
| `tts-piper-tr` | TTS | Piper tr_TR-dfki-medium | same as `tts-piper-ru` | tr | CC-BY-NC-SA-4.0 (non-commercial); see `MODEL_CARD` |
| `tts-piper-ur` | TTS | Piper ur_PK-fasih-medium | same as `tts-piper-ru` | ur | MIT; see `MODEL_CARD` |
| `tts-piper-vi` | TTS | Piper vi_VN-vais1000-medium | same as `tts-piper-ru` | vi | CC-BY-4.0; see `MODEL_CARD` |
| `tts-piper-zh` | TTS | Piper zh_CN-chaowen-medium | same as `tts-piper-ru` | zh | CC0-1.0; see `MODEL_CARD` |

The packages Tolmachuk can install are also listed, pinned to exact sizes and
SHA-256, in `config/model-catalog.toml` (`tolmachukd models list`);
`tolmachukd models recommend --mine ru --theirs en` shows the set for a pair,
and `tolmachukd models download --mine ru --theirs en` installs it (or name
packages: `tolmachukd models download tts-piper-uk`), resuming an interrupted
download. It installs into the system's own folder:
`~/Library/Application Support/tolmachuk/models` on macOS,
`%LOCALAPPDATA%\tolmachuk\models` on Windows, `~/.local/share/tolmachuk/models`
on Linux (`TOLMACHUK_MODELS` overrides it); models the script put into
`~/.local/share/tolmachuk/models` are found there too. The example config
still points at the script's folder: set `TOLMACHUK_MODELS` to it to keep one
folder for both.
The cascade's ASR and MT presets are not in it: they go with the cascade.

`tolmachukd engines` shows which languages each configured engine handles,
and `tolmachukd check` and the GUI warn when a session's language is not one
of them. The languages come from this catalogue (models are recognized by
their file or directory name, see `tolmachuk-core/src/catalog.rs`), from the
language pair of a CTranslate2 model, or are "any" for LLM translators.
Gemma 4 lists only the languages we have tested. For more, or for a model
the catalogue does not know, state them in its engine section:
`languages = ["de", "fr"]` (ASR: recognized; TTS: spoken; MT and speech →
translated text: both sides) or `source_languages` / `target_languages`.
Gemma 4 needs the source language named (`source_lang = "auto"` is not
supported): its prompt says which language it hears.

Piper voices are trained on different datasets, and a few datasets have
non-commercial terms. Read each voice's `MODEL_CARD` before shipping it.

The voices after `tts-piper-uk` are untested: one per language that has a
Piper voice, so that the simple app can offer every language Gemma 4 might
handle (its card gives no list). Their archives are pinned by the SHA-256
GitHub publishes, not downloaded; nobody has heard them, and Gemma has not
been tried in their languages. `id`, `ku`, `lb`, `sr` and `tr` have
non-commercial terms.

Libraries: sherpa-onnx (Apache-2.0), ONNX Runtime (MIT), CTranslate2 and
ct2rs (MIT), SentencePiece (Apache-2.0). `espeak-ng` (GPL-3.0) is only run as
a separate program for Piper phonemes and is not linked into Tolmachuk.

## Attribution

CC-BY-4.0 models (quickmt, Parakeet) require credit in the product, e.g. an
"About / Licenses" page listing the model name, authors, license and link.

Gemma 4 E2B and E4B are under Apache-2.0, not the Gemma Terms of Use below:
ship the license text with the model and keep its notices.

TranslateGemma is under the [Gemma Terms of Use](https://gemma.ai/resources/terms)
(read 2026-12-16, version of 2026-04-01; the Terms Appendix lists
TranslateGemma). Commercial use is allowed. A quantized GGUF is a "Model
Derivative", and making it available to users (bundled, or downloaded by
the app) means following section 3.1:

1. Put the use restrictions of section 3.2 (the
   [Prohibited Use Policy](https://gemma.ai/resources/prohibited-use/)) into
   our user agreement as an enforceable provision, and tell users they are
   subject to them.
2. Give users a copy of the Gemma Terms of Use.
3. Mark files we modified with a prominent notice (a quantization we make
   ourselves counts).
4. Ship a `NOTICE` text file containing exactly: "Gemma is provided under
   and subject to the Gemma Terms of Use found at gemma.ai/resources/terms"

Also: our own use must follow the Prohibited Use Policy (relevant to a
translator: no claims of professional, e.g. medical or legal,
interpretation quality); Google may restrict use it believes violates the
terms and, on termination, copies must be deleted (4.5); no use of Google's
trademarks or implied endorsement (4.2). Google claims no rights in the
translations (3.3). Check the terms again before each release: the policy
can be updated.

## Choosing

* **Speech → translated text** (`ast`, the default in
  `config/models.example.toml`): Gemma 4 hears a whole phrase and answers
  with what was said and its translation, so it replaces ASR and MT. E2B
  runs on an ordinary laptop's GPU; E4B makes fewer mistakes and is about
  twice as slow. Numbers below and in `docs/s2s-evaluation.md`, section 6.
  The source text is shown once the phrase has ended, not while the person
  speaks.
* **Live subtitles and lowest delay**: Nemotron streaming. Text appears while
  the person speaks, and only the last ~0.5 s of audio is left to decode when
  they stop.
* **Accuracy on European languages**: Parakeet v3. It decodes the whole
  utterance after the speaker stops, so the delay grows with utterance length;
  `partial_every_ms = 1000` re-decodes during speech for subtitles at extra
  CPU cost.
* **MT**: quickmt models are small Transformers, fast on CPU in int8, but
  ru → en invents words on one-word replies (below). TranslateGemma 4B
  (`kind = "llama"`, `mt_gemma` in the cascade example before A4) translates short replies and
  longer speech better, for about 0.35 s more per utterance on a GPU and
  2.5 GB more memory.
* **TTS**: Kokoro sounds most natural for English. Piper voices are light and
  exist for many languages, including Russian and Ukrainian.

## Measuring on your computer

```sh
tolmachukd bench --say "Привет! Как у тебя дела сегодня?"           # first enabled session
tolmachukd bench -s them-to-me --say "Hello, how are you today?"
tolmachukd bench --wav my-voice.wav --runs 10 --save-dir /tmp/bench  # your own recording
tolmachukd bench --json ... > results.json
tolmachukd bench --wav long.wav --vad    # speech -> translated text: cut by the VAD, as live
```

`--say` speaks the phrase with a TTS engine of the other session (one that
speaks this session's source language), or with `--say-engine ID`. A real
recording (`--wav`, one utterance per file, any rate) is a fairer ASR test.
With `--vad` (speech → translated text sessions), the session's VAD cuts
each input as it would live and the pieces are translated one by one; the
times are then the last piece's, what is left once the speaker stops.

The table shows median, p90 and max over the runs. For an ASR → MT → TTS
session:

* **ASR real-time factor**: compute time ÷ audio length while streaming. Must
  be below 1.0 to keep up; below 0.3 leaves room for the other engines.
* **ASR first text at**: how far into the audio the first partial appeared.
* **ASR finalize**: decoding left after the speaker stops.
* **MT first sentence / whole utterance**.
* **TTS first audio**: delay before the first sound of the translation.
* **END-TO-END**: VAD silence wait (`hangover_ms`) + ASR finalize + MT + TTS
  first audio, i.e. from the moment the speaker stops to the first
  translated sound. Device buffering adds a few tens of ms.

For a speech → translated text session, the engine hears each input in one
call from the end of speech, as it does live:

* **AST source text first**: when the source text began to appear.
* **AST translation first**: when the translation began.
* **AST first piece for TTS**: when the first piece that early speech
  (`[sessions.early_speech]`) hands to TTS was complete.
* **AST whole utterance** and **real-time factor**: the whole call, and that
  over the audio length. A line below the table gives it over all inputs.
* **END-TO-END**: VAD silence wait + AST first piece + TTS first audio.
  Compare AST whole utterance with a cascade's ASR finalize + MT.

### Measured: Apple M4 Pro (12 cores, macOS), 2026-12-16

CPU only, `config/models.example.toml` as it was before A4 (the cascade), release build, macOS voices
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

* **Kokoro's lexicon lacks many words, and sherpa-onnx skips those without
  a sound**: every number ("10:30", "250"), names, abbreviations ("API"),
  and plain forms such as "minutes", "that's", "results". `tolmachukd` fills
  the gaps for English (`crates/tolmachuk-sherpa/src/english.rs`): numbers as
  words, endings (-s, -'s, -ed, -ing) on words of the lexicon, abbreviations
  letter by letter, everything else through `espeak-ng`. espeak-ng stays
  optional for English: without it unknown names are spelled out. Checked by
  recognizing Kokoro's speech with Nemotron (`real_kokoro_says_every_word`).

TranslateGemma 4B Q4_K_M on the same Mac (`mt_gemma`, chat template):

| | quickmt | TranslateGemma, Metal | TranslateGemma, CPU |
|---|---|---|---|
| MT first sentence / whole utterance | 25 / 70 ms | 110 / 400 ms | 240 / 550 ms |
| ru → en session, end to end (Kokoro 4 threads) | 860 ms | 1100 ms | 1250 ms |
| Load | 0.3 s | 0.3 s (first launch ever: +2.9 s to compile Metal shaders, then cached by macOS) | 1.6 s |
| Memory | 0.8 GB | +2.5 GB of shared GPU memory | +2.9 GB |

It had none of quickmt's invented words: "Привет!" → "Hello!", "Да." →
"Yes.", "Пока!" → "Bye!", "Хорошо. До встречи" → "Okay. See you.". On
longer speech it kept parts quickmt dropped ("…in Zoom to discuss the
project"). The official TranslateGemma prompt (`prompt_mode = "raw"`)
was no better than the chat template here and misread a time once.
Both sessions can share the one engine.

### Measured: Gemma 4 on an i5-1335U (Windows, Vulkan on Iris Xe), 2026-12-17

`tolmachukd bench` with `ast` sessions on 24 FLEURS sentences per direction
(3–17 s, median 8–10 s), `gpu_layers = 99`, lazy mode on, stub TTS. Times
from the end of speech, medians over the four directions ru → en, uk → en,
en → ru, en → uk:

| | E2B | E4B |
|---|---|---|
| Source text begins | 0.7 s | 1.5–1.6 s |
| First piece of translation for TTS | 2.6–3.3 s | 4.7–5.7 s |
| Whole translation | 3.6–4.2 s | 6.6–7.2 s |
| Real-time factor | 0.37–0.45 | 0.68–0.80 |
| Peak working set, both directions on one engine | 4.2 GB | 6.0 GB |

With `config/models.example.toml` and real voices (E2B, two sentences and a
`--say` phrase per direction), the first translated sound came 3.5 s after
the end of speech for ru → en (Kokoro's first audio: 0.94 s) and 3.0 s for
en → ru (Piper: 0.22 s), VAD wait included.

That is as fast as `llama-server` b13413 on the same sentences. The
translation is the same as the server's for 85 of 96 (E2B) and 94 of 96
(E4B); the rest differ by a word, a name or a clause. This needs the
llama.cpp of December 2026, so `tolmachuk-llama` takes `llama-cpp-2` from git:
with the 0.1.161 release, two months older, it was 13–23% slower
(`docs/ast-plan.md`, A4). Quality against the cascade:
`docs/s2s-evaluation.md`, section 6.

With real voices (Kokoro and Piper) and both directions running for 30
minutes (`docs/ast-plan.md`, A5), E2B took 5.5 GB (peak working set; 6.2 GB
private) and kept up: the first translated sound came 2.7–3.1 s after the
end of speech (median, waits behind earlier speech included), with no drift
and nothing skipped. E4B took 6.9 GB, more than this laptop's 6 GB budget.

## GPU

GPU support is vendor-neutral: no CUDA-only paths.

* llama.cpp (`kind = "llama"`) on macOS: built with Metal by default, no
  feature needed; set `gpu_layers = 99`.
* llama.cpp (`kind = "llama"`) elsewhere: build with `--features vulkan` (any modern
  NVIDIA, AMD or Intel GPU; needs the Vulkan SDK at build time) and set
  `gpu_layers = 99` to put the whole model on the GPU.
  * Windows: `.\scripts\build-vulkan.ps1` builds it and copies it into
    `target\release` next to `tolmachuk-gui`. A plain `cargo build` fails there:
    llama.cpp's shader generator is a nested CMake project whose MSBuild paths
    exceed 260 characters, so the script builds with Ninja from a Visual Studio
    developer shell into a short path (`target` mapped to `T:` with `subst`,
    output in `target\vk`). A later plain `cargo build --release` puts a
    non-Vulkan `tolmachukd` back into `target\release`.
* sherpa-onnx (ASR, TTS): on Windows and Linux its releases have CPU and CUDA
  libraries only; a GPU needs sherpa-onnx built with ONNX Runtime's DirectML
  provider, then `provider = "directml"`. The macOS release already includes
  ONNX Runtime's CoreML provider, and `provider = "coreml"` works as is, but
  on an M4 Pro it did not help these models: Nemotron (int8) loaded in
  1.7 s instead of 0.5 s and ran slower (real-time factor 0.10 instead of
  0.07), and Kokoro ran as fast as on the CPU. Keep `cpu` on macOS.
* CTranslate2 (quickmt): CPU only (its GPU backend is CUDA).
