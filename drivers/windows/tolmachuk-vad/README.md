# TolmachukVAD: Windows virtual audio driver

The Windows counterpart of the PipeWire `tolmachuk_mic` node: a root-enumerated
WaveRT/PortCls driver that exposes

| endpoint | direction | purpose |
|---|---|---|
| **Tolmachuk Virtual Microphone** | capture | call apps (Zoom, Meet in Chrome, Discord) select it as their mic and hear the translation |
| **Tolmachuk Virtual Speaker** | render (line output) | the call app / browser plays the other side here; `tolmachukd` records it back, the user hears only the translation |

Hardware ID: `ROOT\TolmachukVAD`, service `TolmachukVAD`, binary `TolmachukVAD.sys`.

The speaker is a sink: audio played into it goes nowhere (so the original is not heard)
and `tolmachukd` records it through standard WASAPI loopback (`virtual_speaker` endpoint,
`crates/tolmachuk-audio/src/device.rs`). The user points the call app at it once in
Settings > System > Sound > Volume mixer (app output device).

Endpoint names come from the topology bridge pins' Name GUIDs, registered per device under
`HKR\MediaCategories` in the INF. The speaker's bridge pin is a `KSNODETYPE_LINE_CONNECTOR`:
with `KSNODETYPE_SPEAKER` Windows 11 kept calling it "Speakers" (observed). Windows also tends
to make newly installed endpoints the default devices: switch back in Sound settings.

## Status: skeleton

- Based on Microsoft's [`audio/simpleaudiosample`](https://github.com/microsoft/Windows-driver-samples/tree/main/audio/simpleaudiosample)
  (a trimmed SYSVAD: one speaker, one mic, no APO/Bluetooth/USB sideband code),
  commit `bc620750290b6bd463a8168ade5e54255ab9cac7`. Builds cleanly (Debug and Release
  x64) against WDK 26100.6584 / SDK 26100 with the SDK pinned in `Directory.Build.props`;
  InfVerif passes. The whole driver, our changes included, is MS-PL (the rest of
  Tolmachuk is GPL-3.0-or-later): see `LICENSE-MS-PL.txt`;
  Microsoft's notices in the sources are kept.
- Changed vs. upstream: product names, hardware ID, service and binary names, INF converted
  from UTF-16 to ASCII, endpoint names, the IOCTL feed below (replaces the sample's sine
  test tone). C++ class names (`CMiniport*SimpleAudioSample`) are left
  as in upstream so upstream fixes still merge cleanly.
- **Microphone feed (IOCTL).** The driver creates a control device `\\.\TolmachukVAD`
  (`Source/Main/tolmachukctl.cpp`, protocol in `Source/Inc/tolmachuk_ioctl.h`): user mode
  writes int16 mono 48 kHz PCM with `IOCTL_TOLMACHUK_WRITE_PCM` into a 1 s kernel ring that
  the capture stream drains (duplicated to both channels, 32-bit). Empty ring = silence.
  While no app records from the mic, writes are accepted and dropped, so latency does not
  pile up. `IOCTL_TOLMACHUK_GET_STATUS` reports fill, whether capture is running, under- and
  overruns; `IOCTL_TOLMACHUK_RESET` drops the queue. Access: SYSTEM, Administrators and
  interactive users. On the Rust side `virtual_mic` (feature `windows-vmic`,
  `crates/tolmachuk-audio/src/windows_vmic.rs`) keeps ~100 ms queued in the driver.
- Render data is discarded in the driver (`DoNotCreateDataFiles` defaults to 1, so the
  sample's "save render to WAV" path stays off); WASAPI loopback still sees it.

## Build

```powershell
.\build.ps1                    # Debug x64 -> x64\Debug\package\{TolmachukVAD.sys,.inf,.cat}
.\build.ps1 -Configuration Release
```

Needs VS 2022 (Desktop C++ workload, *MSVC Spectre-mitigated libs*, the *Windows Driver
Kit* component) and Windows SDK + WDK **10.0.26100** (the WDK 28000 line needs VS 2026).
The build test-signs the package with a per-user `WDKTestCert` certificate in the user
certificate store. That changes nothing system-wide.

## Installing on a dev machine

`install.ps1` / `uninstall.ps1` (elevated) do steps 2-3 below and their undo; `install.ps1`
updates the driver in place when the device already exists.

The steps below change boot configuration and add a kernel driver. Before you run them:
create a system restore point, and if BitLocker is on, have the recovery key at hand
(changing boot options triggers BitLocker recovery). Secure Boot must be off for
`testsigning` to take effect.

1. `bcdedit /set testsigning on`, then reboot.
2. Trust the test certificate (LocalMachine `Root` + `TrustedPublisher`).
3. `devcon install TolmachukVAD.inf ROOT\TolmachukVAD` (devcon ships with the WDK `Tools`
   directory), or `pnputil /add-driver TolmachukVAD.inf /install` plus creating the root device.

To remove it: `devcon remove ROOT\TolmachukVAD`, `pnputil /delete-driver oemNN.inf /uninstall`,
`bcdedit /set testsigning off`.
