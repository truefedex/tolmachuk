#!/bin/bash
# Removes TolmachukAudio.driver and restarts Core Audio. Needs sudo.
set -euo pipefail

DEST="/Library/Audio/Plug-Ins/HAL/TolmachukAudio.driver"
if [[ ! -e "$DEST" ]]; then
    echo "not installed ($DEST)"
    exit 0
fi
sudo rm -rf "$DEST"
# launchd starts coreaudiod again at once. (`launchctl kickstart` is refused
# while System Integrity Protection is on.)
sudo killall coreaudiod
echo "removed $DEST"
