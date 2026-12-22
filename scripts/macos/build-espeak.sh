#!/bin/bash
# Builds the espeak-ng program and its data for Tolmachuk.app from the pinned
# release's source: target/espeak-ng/<version>/{bin/espeak-ng,
# share/espeak-ng-data}, and keeps the source archive beside it (the app's
# GPL notice points at it; scripts/macos/package-dmg.sh copies all of it).
#
#   scripts/macos/build-espeak.sh        # prints the folder; builds once
#
# One static program (arm64, macOS 12+), no audio output and no other
# libraries: Tolmachuk only asks it for phonemes (`espeak-ng -q --ipa`).
# It finds its data through ESPEAK_DATA_PATH, which tolmachukd sets
# (tolmachuk-sherpa/src/espeak.rs). Needs cmake and the Xcode Command Line
# Tools. Runs on macOS's bash 3.2.
set -euo pipefail

VERSION="1.52.0"
SHA256="bb4338102ff3b49a81423da8a1a158b420124b055b60fa76cfb4b18677130a23"
URL="https://github.com/espeak-ng/espeak-ng/archive/refs/tags/$VERSION.tar.gz"

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
DIR="$ROOT/target/espeak-ng/$VERSION"
ARCHIVE="$DIR/espeak-ng-$VERSION.tar.gz"
PREFIX="$DIR/prefix"

if [[ -x "$PREFIX/bin/espeak-ng" && -d "$PREFIX/share/espeak-ng-data" ]]; then
    echo "$DIR"
    exit 0
fi

mkdir -p "$DIR"
if [[ ! -f "$ARCHIVE" ]]; then
    curl -fsSL -o "$ARCHIVE.part" "$URL"
    mv "$ARCHIVE.part" "$ARCHIVE"
fi
GOT="$(shasum -a 256 "$ARCHIVE" | cut -d ' ' -f 1)"
if [[ "$GOT" != "$SHA256" ]]; then
    echo "espeak-ng-$VERSION.tar.gz: SHA-256 $GOT, expected $SHA256" >&2
    rm -f "$ARCHIVE"
    exit 1
fi

rm -rf "$DIR/src" "$DIR/build" "$PREFIX"
mkdir -p "$DIR/src"
tar -xzf "$ARCHIVE" -C "$DIR/src" --strip-components 1
# the dictionaries' compilation is long-winded: into a log, shown on failure
LOG="$DIR/build.log"
trap 'echo "espeak-ng build failed; the end of $LOG:" >&2; tail -n 40 "$LOG" >&2' ERR
OPTIONS="-DCMAKE_BUILD_TYPE=Release -DCMAKE_OSX_ARCHITECTURES=arm64 -DCMAKE_OSX_DEPLOYMENT_TARGET=12.0
 -DBUILD_SHARED_LIBS=OFF -DUSE_MBROLA=OFF -DUSE_LIBSONIC=OFF -DUSE_LIBPCAUDIO=OFF -DUSE_ASYNC=OFF
 -DUSE_KLATT=OFF -DUSE_SPEECHPLAYER=OFF -DESPEAK_BUILD_MANPAGES=OFF"
# shellcheck disable=SC2086
cmake -S "$DIR/src" -B "$DIR/build" -DCMAKE_INSTALL_PREFIX="$PREFIX" $OPTIONS > "$LOG" 2>&1
cmake --build "$DIR/build" -j "$(sysctl -n hw.ncpu)" >> "$LOG" 2>&1
cmake --install "$DIR/build" >> "$LOG" 2>&1
trap - ERR
# the license with the program, and where its source is (GPL-3.0 §6)
cp "$DIR/src/COPYING" "$DIR/COPYING"
cat > "$DIR/SOURCE.txt" <<EOF
eSpeak NG $VERSION, licensed under the GNU General Public License, version 3 or
later: see COPYING here.

Tolmachuk runs it as a separate program (Contents/MacOS/espeak-ng, its data in
Contents/Resources/espeak-ng-data) to turn text into phonemes for some voices.
Tolmachuk's own code is not linked with it.

Its complete source, as built here, unmodified:
  espeak-ng-$VERSION.tar.gz, published beside every Tolmachuk .dmg on the
  release page it comes from, and at
  $URL
  SHA-256 $SHA256

Built with CMake:
  $(echo $OPTIONS)
EOF
rm -rf "$DIR/build" "$DIR/src"

# it answers from its own data, not the build folder's
OUT="$(echo "мир" | ESPEAK_DATA_PATH="$PREFIX/share" "$PREFIX/bin/espeak-ng" -q --ipa -v ru)"
if [[ -z "$OUT" ]]; then
    echo "the espeak-ng just built gives no phonemes" >&2
    exit 1
fi
echo "$DIR"
