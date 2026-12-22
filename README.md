# RedLaunch

A fast, modern, native cross-platform Minecraft launcher written in **100% pure Rust** with a **Slint** UI (no Electron, no WebView), inspired by **Prism Launcher** and **ATLauncher**.

## Downloads

Grab the latest native installer or portable archive from **[GitHub Releases](https://github.com/LolFailKO352/RedLaunch/releases)**:

| Platform | Installer (Recommended) | Portable |
|---|---|---|
| **Windows (x64)** | `RedLaunch-*-windows-x86_64-setup.exe` (CZ/EN wizard) | `RedLaunch-*-windows-x86_64-portable.zip` |
| **Fedora / Nobara / RHEL / openSUSE** | `RedLaunch-*-linux-x86_64.rpm` (`sudo dnf install ./RedLaunch-*.rpm`) | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **Ubuntu / Debian / Mint** | `RedLaunch-*-linux-amd64.deb` (`sudo apt install ./RedLaunch-*.deb`) | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **Arch / Manjaro / CachyOS** | `packaging/aur/redlaunch-bin/PKGBUILD` (`makepkg -si`) | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **macOS (Apple Silicon)** | `RedLaunch-*-macos-arm64.dmg` | `RedLaunch-*-macos-arm64.tar.gz` |
| **macOS (Intel)** | `RedLaunch-*-macos-x86_64.dmg` | `RedLaunch-*-macos-x86_64.tar.gz` |

## Features

- **Native Rust + Slint UI**: Instant startup, tiny memory footprint (~10 MB download), fully responsive from compact (`720×520`) to ultrawide displays.
- **7 Live Themes & Personalization**: Crimson Dark, OLED Black, Emerald Craft, Nord Frost, Catppuccin Mocha, Sunset Amber, and Daylight Clean + 8 accent colors + Cozy/Compact cards + Sharp/Rounded/Soft corners + adaptive sidebar.
- **Isolated Instances**: Prism-style per-instance `.minecraft` folders, groups, RAM/Java/JVM overrides, duplicate & delete.
- **Built-in Content Editor**: Edit installed instances and modpacks — enable/disable, remove, open folders, and 1-click install **Mods**, **Resource Packs**, **Shader Packs**, and **Worlds**.
- **Mod Loaders**: Vanilla, **Fabric**, **Quilt**, **Forge**, **NeoForge**, and **LiteLoader**.
- **Discover & User Reviews**: Browse and install from **Modrinth**, **CurseForge**, **FTB**, **ATLauncher**, and **Technic** with live icons and 1–5 ★ user reviews.
- **Automatic Mojang Java Runtimes**: Automatically detects system Java or downloads & SHA-1 verifies official Mojang Java runtimes (Java 8 / 17 / 21 / 25) per Minecraft version.
- **Built-in Updater**: Checks GitHub Releases (automatically on startup or on-demand in Settings), downloads the matching native installer with SHA-256 verification, and launches it cleanly.
- **Accounts**: Offline profiles + 1-click browser Microsoft OAuth2 sign-in *(note: official Microsoft login awaits Mojang AppID allowlist approval via `aka.ms/mce-reviewappid`)*.

## Building from Source

### Prerequisites
- Rust stable toolchain (`rustup`)
- **Windows**: Visual Studio C++ Build Tools (MSVC)
- **Linux**: `libfontconfig1-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libgl1-mesa-dev`, `pkg-config`
- **macOS**: Xcode Command Line Tools

```bash
cargo run --release -p launcher-ui
```

## Workspace Layout

- `crates/launcher-core` — Platform-agnostic Rust engine (instances, auth, Mojang downloader/launcher, Java runtime manager, mod loaders, providers, reviews)
- `crates/launcher-ui` — Native Slint desktop application
- `packaging/` — Windows Inno Setup (`.iss`), Linux `.desktop` & Fedora `.spec`, and Arch `PKGBUILD`
