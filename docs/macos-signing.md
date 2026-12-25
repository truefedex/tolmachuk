# Signing and notarizing the macOS app

`scripts/macos/package-dmg.sh` builds `Tolmachuk.app` and `Tolmachuk-<version>.dmg`
for Apple Silicon. It signs everything inside out (the sherpa-onnx and ONNX
Runtime libraries, the audio plug-in, espeak-ng, `tolmachukd`, `tolmachuk-gui`,
the app, then the `.dmg`) with the hardened runtime and a secure time stamp, and has
Apple notarize the `.dmg` and staples the ticket to it. The app installs the
audio plug-in itself (`tolmachuk_client::audio_plugin`), so there is no
`.pkg` and no Developer ID Installer certificate.

What it needs:

- a **Developer ID Application** certificate with its private key, in a
  keychain (it signs code distributed outside the App Store);
- for notarization, the Apple ID of the developer account, an
  **app-specific password** for it, and the **Team ID** (the ten characters
  in brackets in the certificate's name).

## On a Mac

```sh
scripts/macos/package-dmg.sh --sign "Developer ID Application: <name> (<TEAM ID>)"
xcrun notarytool store-credentials tolmachuk-notary --apple-id <Apple ID> --team-id <TEAM ID>   # once; asks for the app-specific password
scripts/macos/package-dmg.sh --sign "Developer ID Application: <name> (<TEAM ID>)" --notarize tolmachuk-notary
```

`security find-identity -v -p codesigning` lists the identities the keychain
holds.

## On GitHub

`.github/workflows/release.yml` runs the script on an Apple Silicon runner,
beside the Linux packages' build, by hand (Actions › Release › Run workflow)
or for a tag `v<version>` (the workspace version in `Cargo.toml`), which also
uploads the `.dmg` and the Linux packages to one draft release once both
builds are done. The release's description comes from
`docs/releases/v<version>.md`, which must be committed before the tag. Each
run keeps the `.dmg` as the artifact `Tolmachuk-macos-arm64`.
Both carry `espeak-ng-<version>.tar.gz` too: the source of the espeak-ng in
the app, which the GPL asks to publish with it; keep it on every release
that has a `.dmg`.

Repository secrets (Settings › Secrets and variables › Actions › New
repository secret):

| secret | what |
|---|---|
| `MACOS_CERTIFICATE_P12` | the `.p12` file of the Developer ID Application certificate and its private key, in base64: `base64 -i <file>.p12 \| pbcopy` |
| `MACOS_CERTIFICATE_PASSWORD` | the password the `.p12` was exported with |
| `APPLE_ID` | the developer account's Apple ID (an e-mail address) |
| `APPLE_APP_SPECIFIC_PASSWORD` | an app-specific password of that Apple ID: account.apple.com › Sign-In and Security › App-Specific Passwords |
| `APPLE_TEAM_ID` | the Team ID, e.g. the `K2Z4Z46R2U` of "Developer ID Application: … (K2Z4Z46R2U)" |

Without `MACOS_CERTIFICATE_P12` the run still builds a `.dmg`, signed ad hoc
and not notarized; without `APPLE_ID` it signs but does not notarize.

A `.p12` comes from Keychain Access: My Certificates › the Developer ID
Application certificate (with the key under it) › Export… › Personal
Information Exchange (.p12), with a password.

The workflow puts the certificate into a keychain of its own for the run and
deletes it at the end. Anyone who can change workflows in the repository can
use these secrets: keep write access to people you trust, and revoke the
certificate (developer.apple.com › Certificates) and the app-specific password
if they leak.

## Checking a build

```sh
codesign --verify --deep --strict --verbose=2 Tolmachuk.app
spctl --assess --type execute -vv Tolmachuk.app          # "accepted, source=Notarized Developer ID"
spctl --assess --type open --context context:primary-signature -vv Tolmachuk-<version>.dmg
xcrun stapler validate Tolmachuk-<version>.dmg
```

A rejected notarization: `xcrun notarytool log <submission id> …` says why.
