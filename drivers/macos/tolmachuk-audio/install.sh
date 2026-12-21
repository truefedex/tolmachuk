#!/bin/bash
# Installs TolmachukAudio.driver into /Library/Audio/Plug-Ins/HAL and restarts
# Core Audio, which adds "Tolmachuk Mic" and "Tolmachuk Speaker". Asks for an
# administrator password (sudo). Sound stops for a moment while Core Audio
# restarts.
#
#   drivers/macos/tolmachuk-audio/install.sh
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
SRC="$HERE/build/TolmachukAudio.driver"
DEST="/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver"

"$HERE/build.sh"
echo "installing into $DEST (needs sudo)"
sudo rm -rf "$DEST"
sudo mkdir -p "$(dirname "$DEST")"
sudo cp -R "$SRC" "$DEST"
sudo chown -R root:wheel "$DEST"
# launchd starts coreaudiod again at once. (`launchctl kickstart` is refused
# while System Integrity Protection is on.)
sudo killall coreaudiod
echo "done: \"Tolmachuk Mic\" and \"Tolmachuk Speaker\" should now be in Sound settings"
