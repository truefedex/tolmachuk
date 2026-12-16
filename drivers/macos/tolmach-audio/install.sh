#!/bin/bash
# Installs TolmachAudio.driver into /Library/Audio/Plug-Ins/HAL and restarts
# Core Audio, which adds "Tolmach Mic" and "Tolmach Speaker". Asks for an
# administrator password (sudo). Sound stops for a moment while Core Audio
# restarts.
#
#   drivers/macos/tolmach-audio/install.sh
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SRC="$HERE/build/TolmachAudio.driver"
DEST="/Library/Audio/Plug-Ins/HAL/TolmachAudio.driver"

"$HERE/build.sh"
echo "installing into $DEST (needs sudo)"
sudo rm -rf "$DEST"
sudo mkdir -p "$(dirname "$DEST")"
sudo cp -R "$SRC" "$DEST"
sudo chown -R root:wheel "$DEST"
# launchd starts coreaudiod again at once. (`launchctl kickstart` is refused
# while System Integrity Protection is on.)
sudo killall coreaudiod
echo "done: \"Tolmach Mic\" and \"Tolmach Speaker\" should now be in Sound settings"
