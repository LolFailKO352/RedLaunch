%define debug_package %{nil}
%define _build_id_links none

Name:           redlaunch
Version:        %{app_version}
Release:        1%{?dist}
Summary:        Fast, modern cross-platform Minecraft launcher written in Rust + Slint
License:        GPL-3.0-or-later
URL:            https://github.com/LolFailKO352/RedLaunch
BuildArch:      x86_64
AutoReqProv:    no
Requires:       fontconfig
Requires:       libxkbcommon
Requires:       libxcb
Requires:       mesa-libGL
Requires:       hicolor-icon-theme

%description
RedLaunch is a fast, lightweight, native Minecraft launcher written in 100% pure
Rust + Slint UI. Features isolated instances, Vanilla/Fabric/Quilt/Forge/NeoForge
loaders, Modrinth/CurseForge/FTB/ATLauncher/Technic discovery with user reviews,
built-in Mods/Resource Packs/Shaders/Worlds editor, automatic Mojang Java runtimes,
and 7 live themes.

%install
install -Dm755 "%{bin_path}" "%{buildroot}/usr/bin/redlaunch"
install -Dm644 "%{repo_root}/packaging/linux/redlaunch.desktop" "%{buildroot}/usr/share/applications/redlaunch.desktop"
install -Dm644 "%{repo_root}/crates/launcher-ui/ui/icons/logo.svg" "%{buildroot}/usr/share/icons/hicolor/scalable/apps/redlaunch.svg"
install -Dm644 "%{repo_root}/README.md" "%{buildroot}/usr/share/doc/redlaunch/README.md"

%files
/usr/bin/redlaunch
/usr/share/applications/redlaunch.desktop
/usr/share/icons/hicolor/scalable/apps/redlaunch.svg
%doc /usr/share/doc/redlaunch/README.md
