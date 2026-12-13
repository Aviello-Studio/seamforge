# Cross-Platform Build & Packaging Guide

SeamForge builds natively for **Windows**, **macOS**, and **Linux** using Tauri v2, Rust, and React.

## Platform Matrix

| Platform | WebView | Audio Playback (`cpal`) | Native Decode Pipeline | Release Artifacts |
| :--- | :--- | :--- | :--- | :--- |
| **Windows 10/11 (x64)** | WebView2 (preinstalled) | WASAPI | `symphonia` + `symphonia-opus` → Windows Media Foundation → optional `ffmpeg` | `SeamForge.exe`, `SeamForge-portable.zip` (CI release) |
| **macOS 11+ (Apple Silicon; Intel builds from source)** | WKWebView (built-in) | CoreAudio | `symphonia` + `symphonia-opus` → CoreAudio `afconvert` → optional `ffmpeg` | `SeamForge-macos-arm64.dmg`, `SeamForge-macos-arm64.app.tar.gz` (CI release) |
| **Linux (x64; arm64 builds from source)** | WebKitGTK 4.1 | ALSA (works with PipeWire via `pipewire-alsa` and PulseAudio via ALSA bridge) | `symphonia` + `symphonia-opus` → optional `ffmpeg` | `SeamForge-linux-x64.AppImage`, `SeamForge-linux-x64.deb`, `SeamForge-linux-x64.tar.gz` (CI release) |

### Decoding & Playback Notes

- **Zero-resampling decode:** Tier 1 (`symphonia` + `symphonia-opus`) decodes `WAV`, `FLAC`, `MP3`, `OGG`, `Opus`, `AIFF`, `AAC`/`M4A`, and compatible containers at their native sample rate across all three operating systems.
- **OS-native Tier 2 decode:** Windows uses Media Foundation; macOS uses the built-in `/usr/bin/afconvert` (CoreAudio) to transcode `M4A`, `ALAC`, `CAF`, `MOV`, and `MP4` audio tracks to 32-bit float WAV without Homebrew or extra installs.
- **Optional `ffmpeg` Tier 3 fallback:** If `ffmpeg` is available on `PATH`, SeamForge automatically uses it for uncommon video/audio codecs (such as `AVI`, `WMV`, or proprietary streams).
- **Audio output:** `cpal` supports 8/16/24/32/64-bit integer and 32/64-bit float output devices, automatically downmixes stereo to mono headsets, and leaves extra channels silent on multi-channel studio interfaces.

---

## Prerequisites & Build Instructions

Common requirements on all platforms:
- **Node.js 22+** (`npm`)
- **Rust 1.90+** (`rustup` stable toolchain)

### Windows 10/11

1. Install **Visual Studio Build Tools** (Desktop development with C++ / MSVC) and **Rust (`x86_64-pc-windows-msvc`)**. WebView2 is preinstalled on Windows 10/11.
2. Build and verify:

```powershell
npm ci
npm run check
npm run dist:portable
```

Artifacts are written to `release/SeamForge-portable/SeamForge.exe` and `release/SeamForge-portable.zip`.

### macOS (Apple Silicon & Intel)

1. Install Xcode Command Line Tools:

```bash
xcode-select --install
```

2. Build, test, and package `.dmg` + `.app.tar.gz`:

```bash
npm ci
npm run check
bash scripts/package-unix.sh
```

> **Note on unsigned local/CI builds:** macOS Gatekeeper may quarantine unsigned `.app` bundles downloaded from the internet. Users can allow a local/unsigned build with:
> `xattr -cr /Applications/SeamForge.app`

Optional extra codec support: `brew install ffmpeg`.

### Linux

Install the Tauri v2 (WebKitGTK 4.1) and ALSA development headers for your distribution, then run `npm ci`, `npm run check`, and `bash scripts/package-unix.sh`.

#### Ubuntu / Debian (22.04+)

```bash
sudo apt-get update
sudo apt-get install -y \
  libwebkit2gtk-4.1-dev \
  build-essential \
  curl \
  wget \
  file \
  libxdo-dev \
  libssl-dev \
  libayatana-appindicator3-dev \
  librsvg2-dev \
  libasound2-dev \
  pkg-config \
  patchelf
```

Optional video/codec fallback: `sudo apt-get install -y ffmpeg`.

#### Fedora

```bash
sudo dnf install -y \
  webkit2gtk4.1-devel \
  openssl-devel \
  curl \
  wget \
  file \
  libappindicator-gtk3-devel \
  librsvg2-devel \
  alsa-lib-devel \
  libxdo-devel \
  patchelf \
  pkg-config
```

Optional video/codec fallback: `sudo dnf install -y ffmpeg` (via RPM Fusion).

#### Arch Linux

```bash
sudo pacman -S --needed \
  webkit2gtk-4.1 \
  base-devel \
  curl \
  wget \
  file \
  openssl \
  libappindicator-gtk3 \
  librsvg \
  alsa-lib \
  xdotool \
  patchelf \
  pkgconf
```

Optional video/codec fallback: `sudo pacman -S --needed ffmpeg`.

#### Linux Audio Runtime

- **PipeWire (modern Ubuntu, Fedora, Arch):** Ensure `pipewire-alsa` is installed so ALSA `default` routes cleanly through PipeWire.
- **PulseAudio:** Ensure `alsa-plugins` / `libasound2-plugins` is installed.
- **AppImage in headless/container environments:** `scripts/package-unix.sh` defaults `APPIMAGE_EXTRACT_AND_RUN=1` so packaging succeeds without FUSE.

#### Build & Package on Linux

```bash
npm ci
npm run check
bash scripts/package-unix.sh
```

Artifacts are written to `release/`:
- `SeamForge-linux-<arch>.AppImage`
- `SeamForge-linux-<arch>.deb`
- `SeamForge-linux-<arch>.tar.gz` (standalone binary + license files)

---

## CI & Release Workflows

- **Continuous Integration (`.github/workflows/ci.yml`):** Runs in parallel on `windows-latest`, `macos-latest`, and `ubuntu-22.04`:
  - `npm run check` (`tsc --noEmit`, `vitest run`, `cargo test --workspace`, `vite build`)
  - `cargo fmt --all -- --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo clippy -p seamforge_e2e --all-targets --features live-seamforge -- -D warnings`
  - `cargo test -p seamforge_e2e --release --features live-seamforge` (full live E2E genre, vocal, meter, and WAV export suite)
  - On all 3 OSes: `cargo clippy -p seamforge-wasm --target wasm32-unknown-unknown -- -D warnings` (inherits `-C target-feature=+simd128` from `.cargo/config.toml`)
  - Dedicated `audit` job on `ubuntu-22.04` running `cargo audit`
- **Multi-OS Releases (`.github/workflows/release.yml`):** Triggered automatically on `v*` tag pushes or manually via `workflow_dispatch`. Builds Windows portable artifacts (`scripts/package-portable.ps1`) and macOS/Linux bundles (`scripts/package-unix.sh`), verifies every required platform asset (`SeamForge.exe`, `.zip`, `.dmg`, `.app.tar.gz`, `.AppImage`, `.deb`, `.tar.gz`), and publishes them to GitHub Releases on tag pushes.
