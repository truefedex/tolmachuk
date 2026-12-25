#!/bin/bash
# Builds the Linux packages (x86_64): tolmachuk_<version>_amd64.deb and
# tolmachuk-<version>-1.x86_64.rpm.
#
#   scripts/linux/package.sh [--no-vulkan] [--skip-build] [--out DIR]
#
# Both hold the same files: tolmachuk, tolmachukd, tolmachuk-gui and the
# sherpa-onnx and ONNX Runtime libraries in /usr/lib/tolmachuk (tolmachukd
# finds the libraries through its $ORIGIN rpath, the programs find each other
# there), links to the programs in /usr/bin, a menu entry and an icon.
# espeak-ng (GPL-3.0, for the Piper voices) is not inside: the packages depend
# on the distribution's own.
#
#   --no-vulkan   build tolmachukd without GPU support. The catalogue's models
#                 are meant for a GPU: not for a release.
#   --skip-build  package what target/release already holds.
#   --out DIR     where the packages go (default target/dist).
#
# A package runs on systems with the build machine's glibc or a newer one, so
# releases are built on Ubuntu 24.04 (.github/workflows/release.yml): that
# covers Ubuntu 24.04, Debian 13, Fedora 40 and newer. llama.cpp is built for
# processors with AVX2.
#
# Needs the build dependencies in README.md, and dpkg-dev, rpm, and for Vulkan
# glslc, libvulkan-dev and spirv-headers.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
HERE="$ROOT/scripts/linux"
BUILD=1
VULKAN=1
OUT="$ROOT/target/dist"

while [[ $# -gt 0 ]]; do
    case "$1" in
        --no-vulkan) VULKAN=0; shift ;;
        --skip-build) BUILD=0; shift ;;
        --out) OUT="$2"; shift 2 ;;
        -h|--help) sed -n '2,26p' "$0"; exit 0 ;;
        *) echo "unknown argument: $1" >&2; exit 2 ;;
    esac
done
if [[ "$(uname -sm)" != "Linux x86_64" ]]; then
    echo "this script runs on x86_64 Linux" >&2
    exit 2
fi
TOOLS="dpkg-deb dpkg-shlibdeps rpmbuild strip"
[[ "$BUILD" == 1 && "$VULKAN" == 1 ]] && TOOLS="$TOOLS glslc"
for t in $TOOLS; do
    command -v "$t" > /dev/null || { echo "missing $t (see the top of $0)" >&2; exit 1; }
done

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
# 0.2.0-beta.1 comes before 0.2.0: both formats write that with a tilde
PKG_VERSION="${VERSION//-/\~}"
REL="$ROOT/target/release"
BINARIES="tolmachuk tolmachukd tolmachuk-gui"
LIBS="libsherpa-onnx-c-api.so libonnxruntime.so"
URL="https://github.com/truefedex/tolmachuk"
MAINTAINER="Fedir Tsapana <truefedex@users.noreply.github.com>"
SUMMARY="Offline real-time speech-to-speech translator"

# --- build ---------------------------------------------------------------
if [[ "$BUILD" == 1 ]]; then
    FEATURES=()
    [[ "$VULKAN" == 1 ]] && FEATURES=(--features tolmachukd/vulkan)
    # with SOURCE_DATE_EPOCH set llama.cpp turns AVX and AVX2 off
    (cd "$ROOT" && env -u SOURCE_DATE_EPOCH cargo build --release --locked \
        -p tolmachuk -p tolmachukd -p tolmachuk-gui ${FEATURES[@]+"${FEATURES[@]}"})
fi
for f in $BINARIES $LIBS; do
    [[ -f "$REL/$f" ]] || { echo "missing $REL/$f (build first, or drop --skip-build)" >&2; exit 1; }
done

# --- the files of both packages ------------------------------------------
WORK="$(mktemp -d "${TMPDIR:-/tmp}/tolmachuk-package.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"
FILES="$WORK/files"
APP="$FILES/usr/lib/tolmachuk"
umask 022
mkdir -p "$APP" "$FILES/usr/bin"
for f in $BINARIES; do
    install -m 755 "$REL/$f" "$APP/$f"
    strip --strip-unneeded "$APP/$f"
    ln -s "../lib/tolmachuk/$f" "$FILES/usr/bin/$f"
done
for f in $LIBS; do
    install -m 644 "$REL/$f" "$APP/$f"
done
install -D -m 644 "$HERE/tolmachuk.desktop" "$FILES/usr/share/applications/tolmachuk.desktop"
install -D -m 644 "$HERE/tolmachuk.svg" "$FILES/usr/share/icons/hicolor/scalable/apps/tolmachuk.svg"

# --- .deb ----------------------------------------------------------------
# Libraries the programs are linked with: dpkg-shlibdeps finds their packages.
# The windows load theirs at run time (dlopen), so those are listed here, and
# as sonames in tolmachuk.spec: change both together.
DLOPENED="libdbus-1-3, libegl1, libfontconfig1, libgl1, libwayland-client0, libwayland-cursor0, libwayland-egl1"
DLOPENED="$DLOPENED, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2, libxrender1"
DEB="$WORK/deb"
cp -a "$FILES" "$DEB"
mkdir -p "$DEB/DEBIAN" "$DEB/usr/share/doc/tolmachuk" "$WORK/shlibdeps/debian"
cat > "$DEB/usr/share/doc/tolmachuk/copyright" <<COPYRIGHT
Tolmachuk $VERSION
$URL

Copyright (C) 2026 Fedir Tsapana
License: GPL-3.0-or-later, see /usr/share/common-licenses/GPL-3

The package also holds, in /usr/lib/tolmachuk:
  libsherpa-onnx-c-api.so  sherpa-onnx, Apache-2.0
                           https://github.com/k2-fsa/sherpa-onnx
  libonnxruntime.so        ONNX Runtime, MIT
                           https://github.com/microsoft/onnxruntime
The libraries built into the programs, with their licenses, are listed on
Tolmachuk's About page.
COPYRIGHT
printf 'Source: tolmachuk\n\nPackage: tolmachuk\nArchitecture: amd64\n' > "$WORK/shlibdeps/debian/control"
LINKED="$(cd "$WORK/shlibdeps" && dpkg-shlibdeps -O -S"$DEB" -l"$DEB/usr/lib/tolmachuk" \
    "$DEB"/usr/lib/tolmachuk/* | sed -n 's/^shlibs:Depends=//p')"
[[ -n "$LINKED" ]] || { echo "dpkg-shlibdeps found no dependencies" >&2; exit 1; }
cat > "$DEB/DEBIAN/control" <<CONTROL
Package: tolmachuk
Version: $PKG_VERSION
Architecture: amd64
Maintainer: $MAINTAINER
Installed-Size: $(du -sk --exclude=DEBIAN "$DEB" | cut -f 1)
Depends: $LINKED, espeak-ng, $DLOPENED
Recommends: mesa-vulkan-drivers | vulkan-icd, pipewire, xdg-desktop-portal
Section: sound
Priority: optional
Homepage: $URL
Description: $SUMMARY
 Tolmachuk listens, recognizes speech, translates it and speaks the
 translation, all on this computer. In calls it works through two virtual
 PipeWire devices, a microphone and a speaker, that any call app can use.
 .
 It downloads the models for the chosen languages on the first start. Needs a
 processor with AVX2; uses the GPU through Vulkan when there is one.
CONTROL
DEB_FILE="$OUT/tolmachuk_${PKG_VERSION}_amd64.deb"
# xz: every dpkg reads it
dpkg-deb --root-owner-group -Zxz --build "$DEB" "$DEB_FILE" > /dev/null
echo "built $DEB_FILE"

# --- .rpm ----------------------------------------------------------------
RPM_ROOT="$WORK/rpm-files"
cp -a "$FILES" "$RPM_ROOT"
install -D -m 644 "$ROOT/LICENSE" "$RPM_ROOT/usr/share/licenses/tolmachuk/LICENSE"
rpmbuild -bb --quiet --target x86_64 \
    --define "_topdir $WORK/rpmbuild" \
    --define "_dbpath $WORK/rpmdb" \
    --define "_rpmdir $WORK/rpms" \
    --define "app_version $PKG_VERSION" \
    --define "app_files $RPM_ROOT" \
    --define "app_url $URL" \
    --define "app_packager $MAINTAINER" \
    --define "app_summary $SUMMARY" \
    "$HERE/tolmachuk.spec"
RPM_FILE="$OUT/tolmachuk-$PKG_VERSION-1.x86_64.rpm"
cp "$WORK/rpms/x86_64/tolmachuk-$PKG_VERSION-1.x86_64.rpm" "$RPM_FILE"
echo "built $RPM_FILE"
