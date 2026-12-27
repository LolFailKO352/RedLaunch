<div align="center">
  <img src="crates/launcher-ui/ui/icons/logo.svg" alt="RedLaunch Logo" width="96" height="96" />
  <h1>RedLaunch</h1>
  <p><strong>A blazing-fast, modern, open-source Minecraft launcher written in 100% pure Rust &amp; Slint.</strong></p>

  <p>
    <a href="https://github.com/LolFailKO352/RedLaunch/releases/latest">
      <img src="https://img.shields.io/github/v/release/LolFailKO352/RedLaunch?style=for-the-badge&color=ef4444" alt="Latest Release" />
    </a>
    <a href="https://github.com/LolFailKO352/RedLaunch/actions/workflows/ci.yml">
      <img src="https://img.shields.io/github/actions/workflow/status/LolFailKO352/RedLaunch/ci.yml?style=for-the-badge&label=CI" alt="Build Status" />
    </a>
    <a href="https://github.com/LolFailKO352/RedLaunch/blob/main/Cargo.toml">
      <img src="https://img.shields.io/badge/Made%20with-Rust%20%2B%20Slint-f97316?style=for-the-badge" alt="Rust + Slint" />
    </a>
    <a href="https://github.com/LolFailKO352/RedLaunch">
      <img src="https://img.shields.io/badge/License-GPL--3.0--or--later-10b981?style=for-the-badge" alt="License" />
    </a>
    <a href="https://github.com/sponsors/LolFailKO352">
      <img src="https://img.shields.io/badge/Sponsor-GitHub%20Sponsors-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white" alt="GitHub Sponsors" />
    </a>
  </p>

  <p>
    <a href="#-downloads--installation">Downloads</a> •
    <a href="#-features">Features</a> •
    <a href="#-themes--personalization">Themes</a> •
    <a href="#-portable-mode">Portable Mode</a> •
    <a href="#-building-from-source">Build from Source</a> •
    <a href="#-support--sponsor">Sponsor</a>
  </p>
</div>

---

## Why RedLaunch?

Inspired by **Prism Launcher** and **ATLauncher**, **RedLaunch** is built from the ground up in **pure Rust** with a native **Slint** UI — no Electron, no Chromium, no bloated WebView runtime.

- **Instant startup & tiny footprint** (~9–11 MB native installer across Windows, Linux, and macOS).
- **Zero manual Java setup** — automatically downloads & SHA-1 verifies official Mojang Java runtimes (`Java 8 / 17 / 21 / 25`) for whichever Minecraft version you launch.
- **Make it yours** — 7 built-in live themes, 8 accent colors, Cozy/Compact layouts, corner styles, and a fully responsive UI from `720×520` windows up to ultrawide monitors.

---

## ✨ Features

### 📦 Isolated Instances & Mod Loaders
- Dedicated `.minecraft` directory per instance so modpacks and configs never collide.
- Full support for **Vanilla**, **Fabric**, **Quilt**, **Forge**, **NeoForge** (with built-in installer processor runner), and **LiteLoader**.
- Per-instance **RAM**, **Java path**, **JVM arguments**, **Mod Loader switcher**, groups, quick search/filter, duplicate, **Export Backup (`.zip`)**, **Import** (RedLaunch `.zip`, Modrinth `.mrpack`, CurseForge `.zip`), and double-click to launch.
- Live stdout/stderr **Game Console** right inside the launcher (with zero separate black console windows on Windows) + instant **Kill Game** button.

### 🧩 Built-in Instance & Modpack Content Editor
- Edit any installed instance or modpack directly inside RedLaunch:
  - **Mods**, **Resource Packs**, **Shader Packs**, and **Worlds**
  - Toggle items on/off (`.disabled`), remove files, open subfolders, or jump straight to 1-click install.

### 🔍 Discover Modpacks & Mods + User Reviews
- Browse and 1-click install from **5 major platforms**:
  - **Modrinth** (`.mrpack` modpacks, mods, resource packs, shaders)
  - **CurseForge** (with optional proxy support & blocked-mod browser helper)
  - **FTB (Feed The Beast)**
  - **ATLauncher**
  - **Technic**
- Rich **Details & User Reviews** drawer with live thumbnails, download stats, supported versions, and 1–5 ★ user ratings & comments.

### ☕ Automatic Mojang Java Runtimes
- Automatically detects system Java installations and, when a Minecraft version requires a specific Java runtime (`Java 8`, `17`, `21`, or `25`), automatically downloads and SHA-1 verifies the official Mojang runtime into RedLaunch's managed runtimes folder.

### 🔄 Built-in Updater
- Automatic startup update checks (toggleable) and manual **Check for Updates** right inside **Settings**.
- Automatically matches your exact OS & CPU architecture (`.exe` setup, `.rpm`, `.deb`, `.dmg`, or `.tar.gz`), verifies the **SHA-256** checksum against `SHA256SUMS.txt`, and launches the installer cleanly.

### 👤 Accounts
- **Offline Accounts** — local / LAN play with standard Minecraft UUID v3.
- **Microsoft Accounts** — official Mojang-approved 1-click browser OAuth 2.0 loopback sign-in (Xbox Live → XSTS → Minecraft Services + automatic token refresh). Works out of the box!

---

## 🎨 Themes & Personalization

Customize everything live in **Settings & Themes** (no restart required):
- **7 Built-in Themes:** *Crimson Dark*, *OLED Black*, *Emerald Craft*, *Nord Frost*, *Catppuccin Mocha*, *Sunset Amber*, and *Daylight Clean* (light mode).
- **8 Accent Colors:** *Theme Default*, *Crimson*, *Emerald*, *Ocean*, *Violet*, *Amber*, *Rose*, and *Cyan*.
- **Layout & Comfort:** *Cozy* vs *Compact* instance cards, *Sharp / Rounded / Soft* corners, *Auto / Expanded / Icon Rail* sidebar, and customizable home welcome banner.

---

## 📥 Downloads & Installation

Download the latest native installer or portable archive from **[GitHub Releases](https://github.com/LolFailKO352/RedLaunch/releases/latest)**:

| Platform | Recommended Installer | Portable Archive |
|---|---|---|
| **Windows (x64)** | `RedLaunch-*-windows-x86_64-setup.exe` *(CZ/EN wizard, Start Menu, Desktop shortcut, Uninstaller)* | `RedLaunch-*-windows-x86_64-portable.zip` |
| **Fedora / Nobara / RHEL / openSUSE** | `RedLaunch-*-linux-x86_64.rpm` | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **Ubuntu / Debian / Linux Mint** | `RedLaunch-*-linux-amd64.deb` | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **Arch / Manjaro / CachyOS** | Build from [`packaging/aur/redlaunch-bin`](packaging/aur/redlaunch-bin) | `RedLaunch-*-linux-x86_64-portable.tar.gz` |
| **macOS (Apple Silicon M1–M4)** | `RedLaunch-*-macos-arm64.dmg` | `RedLaunch-*-macos-arm64.tar.gz` |
| **macOS (Intel)** | `RedLaunch-*-macos-x86_64.dmg` | `RedLaunch-*-macos-x86_64.tar.gz` |

### Quick Install Commands (Linux)

**Fedora / Nobara / RHEL:**
```bash
sudo dnf install ./RedLaunch-*-linux-x86_64.rpm
```

**Ubuntu / Debian / Mint:**
```bash
sudo apt install ./RedLaunch-*-linux-amd64.deb
```

**Arch Linux (via `PKGBUILD`):**
```bash
git clone https://github.com/LolFailKO352/RedLaunch.git
cd RedLaunch/packaging/aur/redlaunch-bin
makepkg -si
```

> **macOS Note:** Since macOS builds are currently unsigned, if Gatekeeper warns on first launch, right-click `RedLaunch.app` → **Open** (or run `xattr -cr /Applications/RedLaunch.app`).

---

## 🎒 Portable Mode

Want to keep all instances, accounts, settings, and Java runtimes on a USB drive or inside a single folder?
Simply create an empty file named **`portable.txt`** next to the `RedLaunch` executable — RedLaunch will store everything in a local `./data` folder automatically.

---

## 🛠️ Building from Source

### Prerequisites
- **Rust** stable toolchain ([rustup.rs](https://rustup.rs/))
- **Windows:** Visual Studio C++ Build Tools (MSVC)
- **Linux (Debian/Ubuntu):**
  ```bash
  sudo apt install libfontconfig1-dev libxkbcommon-dev libwayland-dev \
    libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev pkg-config
  ```
- **Linux (Fedora):**
  ```bash
  sudo dnf install fontconfig-devel libxkbcommon-devel wayland-devel \
    libxcb-devel mesa-libGL-devel pkgconf-pkg-config
  ```
- **macOS:** Xcode Command Line Tools (`xcode-select --install`)

### Build & Run
```bash
git clone https://github.com/LolFailKO352/RedLaunch.git
cd RedLaunch
cargo test
cargo run --release -p launcher-ui
```

---

## 🗂️ Project Structure

```text
RedLaunch/
├── crates/
│   ├── launcher-core/   # Platform-agnostic Rust engine (instances, Mojang downloader/launcher,
│   │                    # managed Java runtimes, loaders, mod/modpack providers, auth, reviews, updater)
│   └── launcher-ui/     # Native Slint desktop UI, vector SVG icons, Windows PE icon embedding
├── packaging/
│   ├── icons/           # Multi-resolution Windows .ico & 1024px macOS icon source
│   ├── windows/         # Inno Setup installer script (redlaunch.iss)
│   ├── linux/           # Freedesktop .desktop entry & Fedora .spec
│   └── aur/             # Arch Linux PKGBUILD & .SRCINFO
└── .github/workflows/   # Cross-platform CI & automated Release pipeline (Win / Linux / macOS)
```

---

## 💖 Support & Sponsor

If you enjoy **RedLaunch** and want to support its ongoing development, consider becoming a sponsor on GitHub:

[![Sponsor LolFailKO352 on GitHub](https://img.shields.io/badge/Sponsor-GitHub%20Sponsors-ea4aaa?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/LolFailKO352)

---

## 📄 License

Licensed under **GPL-3.0-or-later**.
Minecraft is a trademark of Mojang AB / Microsoft Corporation. RedLaunch is an independent, community-built open-source project and is not affiliated with Mojang or Microsoft.
