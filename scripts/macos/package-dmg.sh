#!/bin/bash
# Builds Tolmachuk.app and Tolmachuk-<version>.dmg (Apple Silicon).
#
#   scripts/macos/package-dmg.sh [--skip-build] [--sign IDENTITY] [--notarize PROFILE] [--out DIR]
#
# The app holds tolmachuk, tolmachukd, tolmachuk-gui and the sherpa-onnx and
# ONNX Runtime libraries in Contents/MacOS (tolmachukd finds them through its
# @loader_path rpath), and the audio plug-in in
# Contents/Resources/TolmachukAudio.driver, which the app installs itself
# (tolmachuk_client::audio_plugin) when "Tolmachuk Mic" or "Tolmachuk
# Speaker" is needed. espeak-ng (GPL-3.0, for the Piper voices) is built from
# its source by scripts/macos/build-espeak.sh: the program in Contents/MacOS,
# its data in Contents/Resources/espeak-ng-data, its license and where its
# source is in Contents/Resources/espeak-ng; the source archive goes beside
# the .dmg, to be published with it. Tolmachuk's own license (GPL-3.0-or-later)
# is Contents/Resources/LICENSE.
#
#   --sign IDENTITY    a "Developer ID Application: …" identity in the keychain
#                      (or $TOLMACHUK_SIGN_ID). Without one everything is
#                      signed ad hoc: enough for this Mac, refused by
#                      Gatekeeper on others.
#   --notarize PROFILE notarize and staple the .dmg with the notarytool
#                      keychain profile PROFILE (or $TOLMACHUK_NOTARY_PROFILE),
#                      made once with
#                      `xcrun notarytool store-credentials PROFILE --apple-id … --team-id …`.
#                      Without a profile, $TOLMACHUK_NOTARY_APPLE_ID,
#                      $TOLMACHUK_NOTARY_PASSWORD (an app-specific password)
#                      and $TOLMACHUK_NOTARY_TEAM_ID do the same (CI).
#                      Needs --sign.
#   --skip-build       package what target/release already holds.
#   --out DIR          where the .app and .dmg go (default target/dist).
#
# Needs the Xcode Command Line Tools. Runs on macOS's bash 3.2.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SIGN_ID="${TOLMACHUK_SIGN_ID:-}"
NOTARY="${TOLMACHUK_NOTARY_PROFILE:-}"
BUILD=1
OUT="$ROOT/target/dist"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --sign) SIGN_ID="$2"; shift 2 ;;
        --notarize) NOTARY="$2"; shift 2 ;;
        --skip-build) BUILD=0; shift ;;
        --out) OUT="$2"; shift 2 ;;
        -h|--help) sed -n '2,33p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
# notarytool's credentials (an empty array is an error under `set -u` in bash 3.2)
NOTARIZE=0
if [[ -n "$NOTARY" ]]; then
    NOTARIZE=1
    NOTARY_AUTH=(--keychain-profile "$NOTARY")
elif [[ -n "${TOLMACHUK_NOTARY_APPLE_ID:-}" ]]; then
    NOTARIZE=1
    NOTARY_AUTH=(--apple-id "$TOLMACHUK_NOTARY_APPLE_ID" --password "${TOLMACHUK_NOTARY_PASSWORD:?TOLMACHUK_NOTARY_PASSWORD is not set}"
        --team-id "${TOLMACHUK_NOTARY_TEAM_ID:?TOLMACHUK_NOTARY_TEAM_ID is not set}")
fi
if [[ "$NOTARIZE" == 1 && -z "$SIGN_ID" ]]; then
    echo "notarizing needs --sign (a Developer ID Application identity)" >&2
    exit 2
fi
if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "this script runs on macOS" >&2
    exit 2
fi

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
REL="$ROOT/target/release"
APP="$OUT/Tolmachuk.app"
DMG="$OUT/Tolmachuk-$VERSION.dmg"
ENTITLEMENTS="$ROOT/scripts/macos/entitlements.plist"
DRIVER_DIR="$ROOT/drivers/macos/tolmachuk-audio"
BINARIES="tolmachuk tolmachukd tolmachuk-gui"
LIBS="libsherpa-onnx-c-api.dylib libonnxruntime.dylib"

# --- build ---------------------------------------------------------------
if [[ "$BUILD" == 1 ]]; then
    (cd "$ROOT" && cargo build --release -p tolmachuk -p tolmachukd -p tolmachuk-gui)
fi
"$DRIVER_DIR/build.sh"
ESPEAK="$("$ROOT/scripts/macos/build-espeak.sh")"
for f in $BINARIES $LIBS; do
    [[ -f "$REL/$f" ]] || { echo "missing $REL/$f (build first, or drop --skip-build)" >&2; exit 1; }
done

# --- the app bundle ------------------------------------------------------
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
for f in $BINARIES $LIBS; do
    cp "$REL/$f" "$APP/Contents/MacOS/"
done
# ditto: the bundle as it is (its signature included, re-signed below)
ditto "$DRIVER_DIR/build/TolmachukAudio.driver" "$APP/Contents/Resources/TolmachukAudio.driver"
# tolmachukd finds espeak-ng beside itself and gives it ESPEAK_DATA_PATH
cp "$ESPEAK/prefix/bin/espeak-ng" "$APP/Contents/MacOS/"
ditto "$ESPEAK/prefix/share/espeak-ng-data" "$APP/Contents/Resources/espeak-ng-data"
mkdir -p "$APP/Contents/Resources/espeak-ng"
cp "$ROOT/LICENSE" "$APP/Contents/Resources/LICENSE"
cp "$ESPEAK/COPYING" "$ESPEAK/SOURCE.txt" "$APP/Contents/Resources/espeak-ng/"

# The identifier is the LaunchAgent label of tolmachuk_client::autostart.
cat > "$APP/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>Tolmachuk</string>
	<key>CFBundleExecutable</key>
	<string>tolmachuk</string>
	<key>CFBundleIdentifier</key>
	<string>app.tolmachuk.Tolmachuk</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>Tolmachuk</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>$VERSION</string>
	<key>CFBundleVersion</key>
	<string>$VERSION</string>
	<key>LSApplicationCategoryType</key>
	<string>public.app-category.productivity</string>
	<key>LSMinimumSystemVersion</key>
	<string>12.0</string>
	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSMicrophoneUsageDescription</key>
	<string>Tolmachuk listens to your microphone to translate what you say.</string>
</dict>
</plist>
EOF
plutil -lint "$APP/Contents/Info.plist" >/dev/null

# --- signing, inside out -------------------------------------------------
if [[ -n "$SIGN_ID" ]]; then
    SIGN=(codesign --force --timestamp --options runtime --sign "$SIGN_ID")
else
    # no hardened runtime: its library validation refuses ad hoc libraries
    # (they have no Team ID), so tolmachukd could not load sherpa-onnx
    echo "no --sign identity: signing ad hoc (this Mac only)"
    SIGN=(codesign --force --sign -)
fi
for f in $LIBS; do
    "${SIGN[@]}" "$APP/Contents/MacOS/$f"
done
"${SIGN[@]}" "$APP/Contents/Resources/TolmachukAudio.driver"
"${SIGN[@]}" "$APP/Contents/MacOS/espeak-ng"
for f in tolmachukd tolmachuk-gui; do
    "${SIGN[@]}" --entitlements "$ENTITLEMENTS" "$APP/Contents/MacOS/$f"
done
"${SIGN[@]}" --entitlements "$ENTITLEMENTS" "$APP"
codesign --verify --deep --strict "$APP"
echo "built $APP"

# --- the disk image ------------------------------------------------------
STAGE="$(mktemp -d "${TMPDIR:-/tmp}/tolmachuk-dmg.XXXXXX")"
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP" "$STAGE/Tolmachuk.app"
ln -s /Applications "$STAGE/Applications"
rm -f "$DMG"
# hdiutil now and then fails with "Resource busy" (CI machines): try again
for try in 1 2 3; do
    if hdiutil create -quiet -volname "Tolmachuk" -srcfolder "$STAGE" -fs HFS+ -format UDZO -ov "$DMG"; then
        break
    fi
    [[ "$try" == 3 ]] && exit 1
    sleep 5
done
if [[ -n "$SIGN_ID" ]]; then
    codesign --force --timestamp --sign "$SIGN_ID" "$DMG"
fi

if [[ "$NOTARIZE" == 1 ]]; then
    # the notary service checks every signature inside and records the app
    # too; stapling puts its ticket into the .dmg for Macs that are offline
    xcrun notarytool submit "$DMG" "${NOTARY_AUTH[@]}" --wait
    xcrun stapler staple "$DMG"
    spctl --assess --type open --context context:primary-signature --verbose "$DMG"
fi
cp "$ESPEAK"/espeak-ng-*.tar.gz "$OUT/"
echo "built $DMG"
