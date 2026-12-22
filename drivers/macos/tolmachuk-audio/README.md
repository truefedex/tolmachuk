# TolmachukAudio: macOS virtual audio devices

A Core Audio AudioServerPlugIn (a user-space driver that `coreaudiod` loads)
with two loopback devices:

| device | `tolmachukd` | the call app |
|---|---|---|
| **Tolmachuk Mic** | plays the translation into its output side (`virtual_mic`) | picks it as its microphone |
| **Tolmachuk Speaker** | records its input side (`virtual_speaker`) | plays the other side into it (its speaker or output setting) |

These are the default devices of the `virtual_mic` / `virtual_speaker`
endpoints on macOS, so the example configs need no `device = ...` with the
plug-in installed. What the call app plays into Tolmachuk Speaker is not heard
on your speakers: you hear the translation only. To hear both, make a
Multi-Output Device of your speakers and Tolmachuk Speaker in Audio MIDI Setup
and let the call app play into that.

Neither device can become the system default by itself (so system sounds and
other apps are not routed into it); you choose them in the call app.

## How it works

- `src/TolmachukAudio.c`, one C file, no dependencies beyond CoreFoundation.
  Written from Apple's `AudioServerPlugIn.h` documentation, not derived from
  BlackHole (GPL-3.0) or Apple's sample drivers.
- Each device has its own clock (from the host clock, one time stamp per
  16384 frames) and a 16384-frame ring buffer: what is written to the output
  side at sample time T is read from the input side at T and then cleared,
  so a stopped writer gives silence, not an echo of its last buffer.
- 2 channels, 32-bit float, 44.1 or 48 kHz (48 kHz by default; a sample
  rate change goes through the host as a configuration change).
- No volume or mute controls.

## Build, test, install

Needs the Xcode Command Line Tools; the scripts run on macOS's bash 3.2.

```sh
drivers/macos/tolmachuk-audio/build.sh --test   # build/TolmachukAudio.driver (arm64 + x86_64, ad hoc signed) + harness
drivers/macos/tolmachuk-audio/install.sh        # sudo: into /Library/Audio/Plug-Ins/HAL, restarts coreaudiod
drivers/macos/tolmachuk-audio/uninstall.sh      # sudo: removes it, restarts coreaudiod
```

`--test` builds `test/loopback_test.c`, which loads the bundle through
CFPlugIn the way `coreaudiod` does, acts as the host, and checks every
property, the loopback (also across the ring's wrap-around), the clock and
sample rate changes. It needs no installation.

With the plug-in installed, the real-device test plays a tone into each
device and records it back through cpal:

```sh
cargo test -p tolmachuk-audio --features cpal macos_plugin -- --ignored --nocapture
```

Restarting `coreaudiod` interrupts all sound for a moment, and apps that
were playing may need to be restarted to see the new devices.

## In the app

`scripts/macos/package-dmg.sh` puts the plug-in into
`Tolmachuk.app/Contents/Resources`, and the app installs it itself
(`tolmachuk_client::audio_plugin`): when a direction uses the call and the
device is missing, the Sound step shows "Install audio devices". macOS asks
for an administrator's password (`osascript … with administrator
privileges`); the app copies the bundle into `/Library/Audio/Plug-Ins/HAL`
without the download's quarantine, makes root its owner and restarts
`coreaudiod`, as `install.sh` does. A plug-in older than the app's
(`CFBundleVersion` in `Info.plist`: raise it with every change of the
plug-in) is offered as "Update audio devices"; Settings offer "Remove audio
devices", since moving the app to the Bin leaves the plug-in installed. To
try it from a `cargo build`, point `TOLMACHUK_AUDIO_PLUGIN` at
`build/TolmachukAudio.driver`.

## Status

- Builds without warnings; the in-process harness passes (2026-12-16, macOS
  27.2, Apple M4 Pro).
- Installed and loaded by `coreaudiod` on that Mac: both devices appear
  (2 channels, 48 kHz, transport Virtual), and the real-device test gets the
  tone back from each at full level.
- A chain through both devices with the real models works: a Russian WAV is
  translated into Tolmachuk Mic, a second `tolmachukd` session listening to
  Tolmachuk Mic (standing in for the call app) answers into Tolmachuk Speaker,
  and `them-to-me` records and translates that. Not yet tried with a real
  call app (Zoom, Meet in a browser).
- Signed ad hoc: enough for the machine it was built on. For other Macs it
  needs Developer ID signing and notarization, which
  `scripts/macos/package-dmg.sh --sign … --notarize …` does with the app.
  Not yet tried on a clean Mac.
