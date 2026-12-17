<div align="center">

<img src="docs/app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Offline desktop studio for seamless musical loops and 2-track DJ transitions** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](LICENSE)

**English** · [Русский](docs/README.ru.md) · [简体中文](docs/README.zh-CN.md) · [日本語](docs/README.ja.md) · [한국어](docs/README.ko.md) · [हिन्दी](docs/README.hi.md) · [Español](docs/README.es.md) · [Deutsch](docs/README.de.md)

<br/>

![SeamForge Studio Interface](docs/preview-studio.png)

</div>

---

## What it does

SeamForge analyzes an audio or video file, finds musically coherent loop points, aligns the splice cleanly without clicks or bass bumps, and exports ready-to-use WAV files with game-engine loop markers (`smpl` + `LOOPSTART`/`LOOPLENGTH`). Everything runs 100% offline on your machine — no uploads, no telemetry, no cloud.

Built on **Tauri v2 + Rust** using the OS built-in WebView2/WebKit runtime instead of bundling Chromium, with a compact portable Windows build (`8.83 MB` EXE / `3.74 MB` ZIP) alongside macOS and Linux releases. Technical DSP details and licensing rationale live separately in [docs/MIR_ARCHITECTURE.md](docs/MIR_ARCHITECTURE.md).

## Features

- **Automatic loop detection.** Four genre modes (**Auto**, **Rhythm**, **Vocal**, **Ambient**) supporting odd meters (`2/4`–`12/8`), free-tempo rubato, and beatless ambient tracks, returning up to 8 ranked candidates with vocal-cut warnings.
- **Full-track seamless loop.** Loop an entire track end-to-start with **Edge wrap** (silence trimming, wrap-point matching, optional `±2.5%` micro-tempo snap) or **Reverb tail** (tail foldback preserving 100% original length).
- **2-track DJ transitions (`A → B`).** Spotify-Mix inspired workspace with automatic outro/drop cue discovery, draggable Cue Out/In markers, 2/4/8/16-bar overlaps, Camelot key compatibility, beat-locked tempo ramp, loudness matching, and 5 styles (**Fade**, **Rise**, **Blend**, **Filter**, **Echo Out**).
- **Interactive waveform & Seam Scope.** High-DPI waveform editor linked to a live seam oscilloscope with `±1 / ±10 ms` boundary nudging, zero-crossing snap, linear/smooth crossfades up to `1200 ms`, and pre-analysis source trimming.
- **Gapless playback & game-ready WAV export.** Instant seam audition (`S` jumps 2.5 s before the splice) and native-sample-rate `16/24/32-bit` WAV export in **Loop only**, **Intro + Loop (1 tagged file)**, or **Intro + Loop (2 files)** modes.
- **8 built-in UI languages.** Instant switching across English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español, and Deutsch.

## Limitations

- **WAV export only** (`16/24/32-bit`). No MP3, FLAC, or OGG export.
- **Focused studio workflow, not a full DAW.** Designed for seamless loops, full-track wraps, and 2-track transitions — no arbitrary multi-track timelines, VST chains, or MIDI sequencing.
- **Always audition before exporting.** Automatic search returns up to 8 ranked candidates, but listening to the splice with `S` remains the final check.
- **Video containers** rely on system codecs; uncommon formats may require system `ffmpeg`.
- **No batch processing or saved project files yet.**

## Supported formats

| Category | Formats | Notes |
| :--- | :--- | :--- |
| **Audio input** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decoded natively at the original sample rate |
| **Video input** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Automatic audio-track extraction |
| **WAV export** | `16-bit PCM` (TPDF dither), `24-bit PCM`, `32-bit IEEE float` | Exact original sample rate; `smpl` + `LIST/INFO` loop metadata |

Loop-tag compatibility: Godot (`AudioStreamWAV` detect-from-WAV), FMOD, Wwise, RPG Maker, and Unity uncompressed PCM; for Unreal Engine basic `SoundWave` and compressed Unity clips use the split **Intro + Loop (2 files)** mode.

## Download

Pre-built **Windows / macOS / Linux** binaries are published on [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases):

- **Windows 10/11 (x64 Portable):** `SeamForge.exe` (`8.83 MB`) or `SeamForge-portable.zip` (`3.74 MB`) — no installer required, uses built-in WebView2.
- **macOS & Linux:** `.dmg` / `.app.tar.gz` (macOS) and `.AppImage` / `.deb` / `.tar.gz` (Linux). Platform notes: [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md).

## Keyboard shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Space` | Play / Pause (works globally from any control) |
| `S` | Audition seam (jump 2.5 s before loop end) |
| `M` | Mute / Unmute monitoring audio |
| `1–8` | Switch between ranked loop candidates |
| `Ctrl+O` (`Cmd+O`) | Open audio or video file |
| `Ctrl+S` (`Cmd+S`) | Export seamless WAV |
| `?` | Open / close keyboard shortcuts dialog |
| Drag on waveform | Select a new loop region (plain click seeks) |
| `Mouse Wheel` / `+` `-` `0` `Z` | Zoom waveform in / out, reset zoom (`0`), or fit loop (`Z`) |
| `Shift + Wheel` | Scroll waveform horizontally while zoomed |

All shortcuts are also listed in-app via the keyboard button in the title bar or by pressing `?`.

## Build from source

Prerequisites: **Node.js 22+** and **Rust 1.90+** (on Windows 10/11: MSVC toolchain and built-in **WebView2**; for macOS and Linux setup see [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md)).

```powershell
# Install frontend dependencies
npm install

# Run in development mode
npm run tauri:dev

# Run full verification (TypeScript, Vitest, Cargo workspace tests, frontend build)
npm run check

# Run live multi-genre DSP and WAV export E2E verification
cargo test -p seamforge_e2e --release --features live-seamforge

# Build standalone portable EXE and ZIP archive (release/SeamForge-portable.zip)
npm run dist:portable
```

See [CONTRIBUTING.md](CONTRIBUTING.md) for the contribution workflow, [docs/COMPARISON.md](docs/COMPARISON.md) for comparisons with REAPER, Audacity, and PyMusicLooper, and [docs/MIR_ARCHITECTURE.md](docs/MIR_ARCHITECTURE.md) for technical DSP documentation.

## License

Created by **Aviello Studio**. Licensed under the **[MIT License](LICENSE)**. Third-party licenses are documented in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
