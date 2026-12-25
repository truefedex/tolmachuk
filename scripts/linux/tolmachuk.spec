# The .rpm of scripts/linux/package.sh, which passes the app_* values and has
# built and laid out the files already (app_files).
Name:           tolmachuk
Version:        %{app_version}
Release:        1
Summary:        %{app_summary}
License:        GPL-3.0-or-later AND Apache-2.0 AND MIT
URL:            %{app_url}
Packager:       %{app_packager}

# rpmbuild finds the libraries the programs are linked with. Dependencies are
# library names, not package names: those differ between Fedora and openSUSE.
# These the windows load at run time (dlopen), the same as DLOPENED in
# package.sh: change both together.
Requires:       libdbus-1.so.3()(64bit)
Requires:       libEGL.so.1()(64bit)
Requires:       libfontconfig.so.1()(64bit)
Requires:       libGL.so.1()(64bit)
Requires:       libwayland-client.so.0()(64bit)
Requires:       libwayland-cursor.so.0()(64bit)
Requires:       libwayland-egl.so.1()(64bit)
Requires:       libX11.so.6()(64bit)
Requires:       libX11-xcb.so.1()(64bit)
Requires:       libxcb.so.1()(64bit)
Requires:       libXcursor.so.1()(64bit)
Requires:       libXi.so.6()(64bit)
Requires:       libxkbcommon.so.0()(64bit)
Requires:       libxkbcommon-x11.so.0()(64bit)
Requires:       libXrandr.so.2()(64bit)
Requires:       libXrender.so.1()(64bit)
Requires:       espeak-ng
Recommends:     mesa-vulkan-drivers
Recommends:     pipewire
Recommends:     xdg-desktop-portal

# our own copies in /usr/lib/tolmachuk are nobody else's business
%global __requires_exclude ^lib(sherpa-onnx|onnxruntime).*$
%global __provides_exclude_from ^/usr/lib/tolmachuk/.*$
# the files are finished: no stripping, debug package or build-id links
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
# zstd: Fedora and openSUSE read it, whatever this machine's default is
%global _binary_payload w19T0.zstdio

%description
Tolmachuk listens, recognizes speech, translates it and speaks the
translation, all on this computer. In calls it works through two virtual
PipeWire devices, a microphone and a speaker, that any call app can use.

It downloads the models for the chosen languages on the first start. Needs a
processor with AVX2; uses the GPU through Vulkan when there is one.

%install
mkdir -p %{buildroot}
cp -a %{app_files}/. %{buildroot}/

%files
%license /usr/share/licenses/tolmachuk/LICENSE
/usr/bin/tolmachuk
/usr/bin/tolmachukd
/usr/bin/tolmachuk-gui
/usr/lib/tolmachuk
/usr/share/applications/tolmachuk.desktop
/usr/share/icons/hicolor/scalable/apps/tolmachuk.svg
