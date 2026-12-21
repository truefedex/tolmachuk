#!/bin/bash
# Builds build/TolmachukAudio.driver (universal: arm64 + x86_64), signs it
# ad hoc, and with --test also runs the in-process test harness.
#
#   drivers/macos/tolmachuk-audio/build.sh [--test]
#
# Needs the Xcode Command Line Tools. Runs on macOS's bash 3.2.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
OUT="$HERE/build"
BUNDLE="$OUT/TolmachukAudio.driver"
ARCHS="-arch arm64 -arch x86_64"
CFLAGS="-O2 -Wall -Wextra -Werror -mmacosx-version-min=11.0 -fvisibility=hidden"

rm -rf "$BUNDLE"
mkdir -p "$BUNDLE/Contents/MacOS"
cp "$HERE/Info.plist" "$BUNDLE/Contents/Info.plist"
# shellcheck disable=SC2086
clang $ARCHS $CFLAGS -bundle -framework CoreFoundation \
    -o "$BUNDLE/Contents/MacOS/TolmachukAudio" "$HERE/src/TolmachukAudio.c"
plutil -lint "$BUNDLE/Contents/Info.plist" >/dev/null
codesign --force --sign - "$BUNDLE"
echo "built $BUNDLE"

if [[ "${1:-}" == "--test" ]]; then
    # shellcheck disable=SC2086
    clang -O1 -g -Wall -Wextra -Werror -framework CoreFoundation \
        -o "$OUT/loopback_test" "$HERE/test/loopback_test.c"
    "$OUT/loopback_test" "$BUNDLE"
fi
