# RedLaunch

A fast, native, cross-platform Minecraft launcher written in **100% Rust** with a **Slint** GUI, inspired by **Prism Launcher** and **ATLauncher**.

## Features (Phase 1 MVP & Architecture)

- **Native Cross-Platform UI (Slint)**: Windows, Linux, and macOS — single native binary, no WebView/Electron.
- **Isolated Instances**: Prism-style per-instance `.minecraft` folders, `instance.toml` metadata, groups, RAM settings, custom JVM flags, and per-instance Java selection.
- **Automatic Java Detection**: Scans standard install locations on Windows, Linux, and macOS and parses exact Java major versions.
- **Account Management**:
  - **Offline mode** (local play/testing with standard offline UUID v3)
  - **Microsoft OAuth Device-Code flow** (MS OAuth -> Xbox Live -> XSTS -> Minecraft Services -> Profile + token refresh)
- **Minecraft Downloader & Launcher**:
  - Live Mojang Piston-Meta v2 version manifest (Releases & Snapshots)
  - Parallel SHA-1 verified library & asset downloads with live UI progress
  - Native library extraction & OS/arch rule evaluation
  - Live game stdout/stderr console viewer + Kill process button
- **Mod Loaders**:
  - **Vanilla**, **Fabric** (live `meta.fabricmc.net` profiles), **Quilt** (live `meta.quiltmc.org` profiles)
  - Modular loader architecture ready for **Forge**, **NeoForge**, and **LiteLoader**
- **Mod & Modpack Providers**:
  - **Modrinth** (live mod & modpack search, 1-click mod install, `.mrpack` modpack installer)
  - **CurseForge** (API v1 search client with user API key in settings)
  - **FTB** (`api.modpacks.ch` public search & manifest client)
  - **ATLauncher** (public packs manifest search client)
  - **Technic** (Platform API search client)

## Building

### Prerequisites
- Rust stable toolchain (`rustup`)
- **Windows**: Visual Studio C++ Build Tools (MSVC)
- **Linux**: `libfontconfig1-dev`, `libxkbcommon-dev`, `libwayland-dev`, `libxcb-shape0-dev`, `libxcb-xfixes0-dev`, `libgl1-mesa-dev`
- **macOS**: Xcode Command Line Tools

```bash
cargo run --release -p launcher-ui
```

## Workspace Layout

- `crates/launcher-core` — Platform-agnostic Rust engine (instances, auth, Mojang downloader/launcher, Java detector, loaders, mod/modpack providers)
- `crates/launcher-ui` — Native Slint desktop application
