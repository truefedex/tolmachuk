#!/usr/bin/env bash
# Download the models used by config/models.example.toml.
#
#   scripts/download-models.sh                 # the default set (English <-> Russian)
#   scripts/download-models.sh ast-gemma-4-e4b tts-piper-uk
#   scripts/download-models.sh --list
#   TOLMACHUK_MODELS=/data/models scripts/download-models.sh
#
# Models go to $TOLMACHUK_MODELS (default ~/.local/share/tolmachuk/models), one
# directory per model. Already present models are skipped. Each downloaded
# file's SHA-256 is written to SHA256SUMS in that directory the first time and
# checked on later downloads, so a changed upstream file is noticed.
#
# Licenses (all allow commercial use; see docs/models.md for the attribution
# each one asks for):
#   Gemma 4 E2B / E4B      Apache-2.0
#   Nemotron 3.5 ASR       NVIDIA Open Model License (OpenMDW)
#   Parakeet TDT 0.6B v3   CC-BY-4.0
#   Kokoro 82M             Apache-2.0
#   Piper voices           per voice MODEL_CARD (irina: see card)
#   quickmt                CC-BY-4.0
#
#   TranslateGemma 4B      Gemma Terms of Use: commercial use allowed; shipping
#                          it has conditions (docs/models.md, "Attribution")
set -euo pipefail

DIR="${TOLMACHUK_MODELS:-$HOME/.local/share/tolmachuk/models}"
# Mirrors can be set with TOLMACHUK_SHERPA_BASE / TOLMACHUK_HF_BASE.
SHERPA="${TOLMACHUK_SHERPA_BASE:-https://github.com/k2-fsa/sherpa-onnx/releases/download}"
HF="${TOLMACHUK_HF_BASE:-https://huggingface.co}"
QUICKMT_FILES=(model.bin config.json source_vocabulary.json target_vocabulary.json src.spm.model tgt.spm.model)

# desc MODEL: one-line description (a function, not an associative array:
# macOS ships bash 3.2, which has no `declare -A`).
desc() {
  case "$1" in
    ast-gemma-4-e2b) echo "Gemma 4 E2B QAT q4_0 + audio projector: speech -> translated text, llama.cpp (~4.3 GB)" ;;
    ast-gemma-4-e4b) echo "Gemma 4 E4B QAT q4_0 + audio projector: better, about twice as slow (~6.1 GB)" ;;
    asr-nemotron)    echo "Nemotron 3.5 ASR streaming 0.6B int8, ~40 languages, live partials (~700 MB)" ;;
    asr-nemotron-en) echo "Nemotron speech streaming 0.6B int8, English only (~700 MB)" ;;
    asr-parakeet)    echo "Parakeet TDT 0.6B v3 int8, 25 European languages, whole-utterance (~650 MB)" ;;
    tts-kokoro)      echo "Kokoro 82M multi-language v1.0 (English, Chinese), 24 kHz (~330 MB)" ;;
    tts-piper-ru)    echo "Piper ru_RU irina medium (Russian), needs espeak-ng installed (~65 MB)" ;;
    tts-piper-uk)    echo "Piper uk_UA ukrainian_tts medium (Ukrainian), needs espeak-ng (~75 MB)" ;;
    mt-en-ru)        echo "quickmt English -> Russian, CTranslate2 (~400 MB)" ;;
    mt-ru-en)        echo "quickmt Russian -> English, CTranslate2 (~410 MB)" ;;
    mt-en-uk)        echo "quickmt English -> Ukrainian, CTranslate2" ;;
    mt-uk-en)        echo "quickmt Ukrainian -> English, CTranslate2" ;;
    mt-translategemma) echo "TranslateGemma 4B Q4_K_M GGUF, llama.cpp, any pair, GPU helps; Gemma terms (~2.5 GB)" ;;
    *) return 1 ;;
  esac
}
ORDER=(ast-gemma-4-e2b ast-gemma-4-e4b asr-nemotron asr-nemotron-en asr-parakeet tts-kokoro tts-piper-ru tts-piper-uk mt-en-ru mt-ru-en mt-en-uk mt-uk-en mt-translategemma)
DEFAULT=(ast-gemma-4-e2b tts-kokoro tts-piper-ru)

need() { command -v "$1" >/dev/null 2>&1 || { echo "error: '$1' is required" >&2; exit 1; }; }

# fetch URL DEST [SHA256]: resumable download through a .part file, then
# SHA-256 bookkeeping. With SHA256 (a pinned file) the download must match it.
fetch() {
  local url="$1" dest="$2" pinned="${3:-}" name sum known
  name="${dest#"$DIR"/}"; name="${name%.tmp}"   # e.g. quickmt-en-ru/model.bin
  echo "  downloading $url"
  curl -fL --retry 3 --continue-at - -o "$dest.part" "$url"
  mv "$dest.part" "$dest"
  sum="$(sha256sum "$dest" | cut -d' ' -f1)"
  known="$(awk -v n="$name" '$2 == n { print $1 }' "$DIR/SHA256SUMS" 2>/dev/null || true)"
  if [[ -n "$pinned" && "$sum" != "$pinned" ]]; then
    echo "error: $name has SHA-256 $sum, expected $pinned (pinned in this script)." >&2
    rm -f "$dest"
    exit 1
  fi
  if [[ -z "$known" ]]; then
    echo "$sum  $name" >>"$DIR/SHA256SUMS"
  elif [[ "$known" != "$sum" ]]; then
    echo "error: $name has SHA-256 $sum, expected $known (from $DIR/SHA256SUMS)." >&2
    echo "       Upstream changed the file, or the download is damaged. Delete the line to accept it." >&2
    rm -f "$dest"
    exit 1
  fi
}

# sherpa ARCHIVE_STEM RELEASE_TAG: download and unpack a sherpa-onnx release archive.
sherpa() {
  local stem="$1" tag="$2"
  if [[ -d "$DIR/$stem" ]]; then echo "  $stem already present"; return; fi
  fetch "$SHERPA/$tag/$stem.tar.bz2" "$DIR/$stem.tar.bz2"
  tar -xjf "$DIR/$stem.tar.bz2" -C "$DIR"
  rm -f "$DIR/$stem.tar.bz2"
}

# quickmt PAIR: download a quickmt CTranslate2 model from Hugging Face.
quickmt() {
  local repo="quickmt-$1" f
  if [[ -f "$DIR/$repo/model.bin" ]]; then echo "  $repo already present"; return; fi
  mkdir -p "$DIR/$repo"
  for f in "${QUICKMT_FILES[@]}"; do
    [[ -f "$DIR/$repo/$f" ]] && continue
    fetch "$HF/quickmt/$repo/resolve/main/$f" "$DIR/$repo/$f.tmp"
    mv "$DIR/$repo/$f.tmp" "$DIR/$repo/$f"
  done
}

# hf_file REPO REVISION FILE SHA256 DIRNAME: one file from a Hugging Face repo,
# pinned to a commit and checked against its SHA-256.
hf_file() {
  local repo="$1" rev="$2" file="$3" sha="$4" dir="$5"
  if [[ -f "$DIR/$dir/$file" ]]; then echo "  $dir/$file already present"; return; fi
  mkdir -p "$DIR/$dir"
  fetch "$HF/$repo/resolve/$rev/$file" "$DIR/$dir/$file.tmp" "$sha"
  mv "$DIR/$dir/$file.tmp" "$DIR/$dir/$file"
}

# gemma4 SIZE REVISION MODEL_SHA256 MMPROJ_SHA256: Google's QAT q4_0 GGUF of
# Gemma 4 E2B or E4B and its audio (and image) projector, one directory.
gemma4() {
  local repo="google/gemma-4-$1-it-qat-q4_0-gguf"
  hf_file "$repo" "$2" "gemma-4-$1_q4_0-it.gguf" "$3" "${repo#google/}"
  hf_file "$repo" "$2" "gemma-4-$1-it-mmproj.gguf" "$4" "${repo#google/}"
}

get() {
  echo "$1: $(desc "$1" || true)"
  case "$1" in
    ast-gemma-4-e2b) gemma4 E2B 675cff42a74c774d6cb76f76d8eacb49b48c9b93 \
                       fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634 \
                       021059cce659fe7f9170d5599761d7bbaf644b798dab9503aca30dc43e6beb14 ;;
    ast-gemma-4-e4b) gemma4 E4B 4b4a2c1d584be7264f87aac328a1bc739ce81b6c \
                       676c35070db6dbe52f93e9c864ee0fba4eddea94b9c875d9cb10daff453fbaee \
                       7498a37cb619e55f2fcf87eb931f56e99389ed6d432e4c5c66110694c0d65578 ;;
    asr-nemotron)    sherpa sherpa-onnx-nemotron-3.5-asr-streaming-0.6b-560ms-int8-2026-06-11 asr-models ;;
    asr-nemotron-en) sherpa sherpa-onnx-nemotron-speech-streaming-en-0.6b-560ms-int8-2026-04-25 asr-models ;;
    asr-parakeet)    sherpa sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8 asr-models ;;
    tts-kokoro)      sherpa kokoro-multi-lang-v1_0 tts-models ;;
    tts-piper-ru)    sherpa vits-piper-ru_RU-irina-medium tts-models ;;
    tts-piper-uk)    sherpa vits-piper-uk_UA-ukrainian_tts-medium tts-models ;;
    mt-translategemma) hf_file mradermacher/translategemma-4b-it-GGUF d37868f759d2f817a43d28dd80cf9f982ffa62fd \
                         translategemma-4b-it.Q4_K_M.gguf 81200d03e843d2ec1ece6eeafe7d13cb6e5211e1fcd336ade55790b683a08330 \
                         translategemma-4b-it ;;
    mt-*)            quickmt "${1#mt-}" ;;
    *) echo "unknown model '$1' (see --list)" >&2; exit 1 ;;
  esac
}

if [[ "${1:-}" == "--list" || "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
  echo "Models (default set: ${DEFAULT[*]}):"
  for m in "${ORDER[@]}"; do printf '  %-18s %s\n' "$m" "$(desc "$m")"; done
  echo "Target directory: $DIR"
  exit 0
fi

need curl; need tar; need sha256sum; need bzip2
mkdir -p "$DIR"
models=("$@")
[[ ${#models[@]} -eq 0 ]] && models=("${DEFAULT[@]}")
for m in "${models[@]}"; do get "$m"; done
echo "Done. Models are in $DIR"
if [[ " ${models[*]} " == *" tts-piper-"* ]] && ! command -v espeak-ng >/dev/null; then
  echo "Note: Piper voices need espeak-ng for phonemes: 'brew install espeak-ng' (macOS), 'sudo apt install espeak-ng' (Debian/Ubuntu)."
fi
