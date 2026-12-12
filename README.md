<div align="center">

<img src="docs/app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Precision desktop studio for seamless musical audio loops** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.4-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

**English** · [Русский](docs/README.ru.md) · [简体中文](docs/README.zh-CN.md) · [日本語](docs/README.ja.md) · [Español](docs/README.es.md) · [Deutsch](docs/README.de.md)

Offline multi-threaded Rust DSP · Game-ready WAV loop tags & Intro+Loop export · Windows, macOS & Linux · 8.37 MB Windows portable EXE (uses OS WebView2)

<br/>

![SeamForge Studio Interface](docs/preview-studio.png)

</div>

---

## Overview

**SeamForge v0.8** automatically discovers musically coherent loop boundaries in audio and video files across rhythmic, vocal, orchestral, and ambient material, aligns stereo phase at the splice point, renders a real-time seam oscilloscope, and exports clean WAV files with game-engine loop markers (`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`) or split `Intro + Loop` tracks at the exact original sample rate — 100% offline across **Windows, macOS, and Linux**, with 6 built-in UI languages.

Built on **Tauri v2 + Rust** (relying on the OS WebView2/WebKit runtime instead of bundling Chromium), the portable Windows build is **8.37 MB** (`3.50 MB` zipped) and runs a multi-threaded Rust STFT pipeline at `hop = 512` (`11.6 ms` at 44.1 kHz).

<div align="center">

![SeamForge v0.8 Footprint and Verified Rust DSP Performance](docs/comparison-chart.svg)

</div>

---

## Comparison

| Capability | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack & Footprint** | Tauri v2 + Rust (`8.37 MB` Windows EXE, `3.50 MB` ZIP; uses OS WebView2; macOS & Linux; MIT) | C++ native DAW (`~70 MB` installed; commercial license: `$60` discounted / `$225` commercial) | Python CLI / optional TUI (requires Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` desktop install; GPL) |
| **DSP Analysis Engine** | Multi-threaded Rust (`rustfft` + `rayon`), `11.6 ms` hop (`hop=512`), multi-genre Auto / Rhythm / Vocal / Ambient engine | Full DAW multi-track audio engine (FX, ReaScript, JSFX; manual loop editing) | Python music loop & onset analysis (`librosa` / SciPy) | General-purpose audio editing (manual loop hunting) |
| **Auto Musical Loop Finder** | Up to 8 compact ranked candidates (single quality score + vocal cut protection + odd meters `2/4`–`12/8` & rubato/beatless support) | Manual waveform/loop cutting with DAW timeline, markers, regions & grid snap | Strong automated musical loop discovery | Manual selection (no beat/chroma recurrence loop ranking) |
| **Visual Seam Oscilloscope** | Live zone-labeled seam graph with live crossfade curves & collapsible Fine-tune (`±1/±10 ms` nudge, up to `1200 ms` fade) | Multi-track timeline with editable item crossfade curves (no live end/start seam overlay) | Terminal / CLI workflow (no oscilloscope seam editor) | Waveform timeline (no live seam phase overlay) |
| **Direct Video-to-Audio** | Native via `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + optional `ffmpeg` | Video/audio decoding via FFmpeg / VLC / OS backends | Audio-focused CLI (relies on external decoder backends) | Requires optional FFmpeg library for most video containers |
| **Playback & Export** | Gapless WASAPI / CoreAudio / ALSA (`cpal`), `16/24/32-bit float` WAV + `smpl`+`ICMT` (`LOOPSTART`) tags + split `Intro + Loop` | Full multi-track DAW playback & multi-format rendering (WAV/FLAC/MP3/OGG + cue/region markers) | Loop preview & multi-format export via Python audio libs | Full multi-track editing & export |
| **UI Languages** | 6 built-in (`EN`, `RU`, `ZH`, `JA`, `ES`, `DE`) | English + community language packs | English CLI | Multilingual desktop UI |

---

## DSP Pipeline

```mermaid
flowchart LR
  A["Audio / Video File"] --> B["Symphonia + Opus + WMF / CoreAudio Decode"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma + MFCC + Vocal Activity"]
  D --> E["Regime & Meter (2/4–12/8, Rubato, Beatless)"]
  E --> F["Recurrence Matrix + Phrase Search"]
  F --> G["Stereo Phase Align + Sub-Bass & Continuity"]
  G --> H["Top 8 Candidates + Seam Inspector"]
  H --> I["16/24/32-bit WAV Export"]
```

---

## Key Features

- **Native Decoding Without Resampling (`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`)**
  - Decodes audio (including Opus in WebM/MKV/OGG) and extracts audio tracks directly from video containers at their exact native sample rate, with optional system `ffmpeg` fallback for uncommon codecs.
- **Multi-Genre & Vocal-Aware Rust Musical DSP (`rustfft` + `rayon`)**
  - 4 analysis modes (**Auto**, **Rhythm**, **Vocal**, **Ambient**) with automatic detection of metered, rubato, and beatless/ambient tracks.
  - High-resolution STFT (`hop = 512`, `11.6 ms` at 44.1 kHz) extracting 12-bin chroma, MFCC timbre, spectral flux, and FFT-accelerated full-resolution vocal pitch/HNR analysis for mid-word cut protection with live stage progress.
  - Multi-meter detection across 10 time signatures (`2/4`, `3/4`, `4/4`, `5/4`, `6/8`, `7/8`, `8/4`, `9/8`, `11/8`, `12/8`), fractional BPM estimation, and Ellis DP beat tracking.
  - Joint boundary refinement with stereo phase alignment and sub-bass continuity checks.
  - Up to 8 ranked loop candidates with a single loop quality score and a conditional **Cuts vocal** warning when a splice risks clipping lyrics.
- **Interactive Waveform Editor & Live Seam Inspector**
  - High-DPI Canvas waveform with mouse-wheel zoom, horizontal panning, time ruler, and adaptive beat grid overlay.
  - Real-time zone-labeled Seam Inspector oscilloscope overlaying loop end, loop start, and joined output with live crossfade curves and a single combined quality badge (**Seamless** / **Good** / **Rough**).
  - Collapsible **Fine-tune** controls for boundary nudging (`±1 ms`, `±10 ms`), click-free zero-crossing snap, **Linear** / **Smooth** crossfade curves up to `1200 ms`, and pre-analysis source trimming.
- **Native Gapless Audio Playback (`cpal`)**
  - Dedicated real-time WASAPI / CoreAudio / ALSA audio thread with seamless looping and 4 ms anti-click smoothing.
  - Global `Space` play/pause, instant seam audition (`S` jumps 2.5 s before the splice), smooth monitoring volume, and Mute (`M`).
- **Studio WAV Export (`hound`) with Game-Engine Loop Metadata**
  - **16-bit PCM** (deterministic TPDF dithering), **24-bit PCM**, and **32-bit IEEE float** at the exact original sample rate.
  - 3 export modes matched to engine requirements:
    - **Loop only**: single seamless WAV with RIFF `smpl` + `LIST/INFO ICMT` (`LOOPSTART`/`LOOPLENGTH`).
    - **Intro + Loop (1 tagged file)**: embeds RIFF `smpl` loop points (supported by Godot `AudioStreamWAV` with `Detect From WAV`, FMOD Core API / Studio 2.04+, Wwise `Sound SFX`/Actor-Mixer, and undocumented Unity uncompressed PCM) plus `LIST/INFO ICMT` metadata for build scripts and OGG transcoding.
    - **Intro + Loop (2 separate files)** (`-intro.wav` + `-loop.wav`): recommended for Unreal Engine basic `SoundWave`, Wwise Interactive Music, compressed Unity clips, and RPG Maker OGG workflows.
- **Cross-Platform Desktop Support (Windows, macOS & Linux)**
  - Native WASAPI / CoreAudio / ALSA audio output, macOS CoreAudio `afconvert` fallback, and automated 3-OS CI & release builds (see [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md)).
- **6 Built-in UI Languages**
  - Instant switching between English, Русский, 简体中文, 日本語, Español, and Deutsch.

---

## Supported Formats

| Category | Formats | Notes |
| :--- | :--- | :--- |
| **Audio Input** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decoded natively at original sample rate via `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` |
| **Video Input** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Automatic direct audio track extraction (optional system `ffmpeg` fallback for exotic codecs) |
| **WAV Export** | `16-bit PCM` (TPDF dither), `24-bit PCM`, `32-bit IEEE float` | Exact original sample rate via `hound` + RIFF `smpl` & `LIST/INFO` loop metadata |

---

## Download

Ready-to-run builds for **Windows**, **macOS**, and **Linux** are published on **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**:

- **Windows 10/11 (x64 Portable):** download `SeamForge-portable.zip` (`3.50 MB`) or standalone `SeamForge.exe` (`8.37 MB`) — portable executable with no installer; uses the built-in Windows WebView2 runtime.
- **macOS & Linux:** download `.dmg` / `.app.tar.gz` (macOS) or `.AppImage` / `.deb` / `.tar.gz` (Linux) — see [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md) for platform notes and build instructions.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Space` | Play / Pause (works globally from any control) |
| `S` | Audition seam (jump 2.5 s before loop end) |
| `M` | Mute / Unmute monitoring audio |
| `1–8` | Switch between ranked loop candidates |
| `Ctrl+O` | Open audio or video file |
| `Ctrl+S` | Export seamless WAV |
| `Mouse Wheel` | Zoom waveform in / out |
| `Shift + Wheel` | Scroll waveform horizontally while zoomed |
| Drag on waveform | Select a new loop region (plain click seeks) |

All shortcuts are listed in-app via the keyboard button in the title bar.

---

## Project Structure

```text
crates/seamforge-core/
└── src/                # Shared pure-Rust MIR DSP engine, WAV/RIFF smpl encoder & typed errors

src-tauri/src/
├── decode/             # Symphonia + Opus, Windows Media Foundation, macOS afconvert & ffmpeg decode
├── playback/           # Dedicated WASAPI / CoreAudio / ALSA thread (cpal), lock-free state, gapless loop
├── platform_decode.rs  # Subprocess timeout runner & RAII temp-file guard
├── audio_io.rs         # Desktop audio I/O re-exports & decode roundtrip verification
├── lib.rs              # Tauri v2 IPC commands, session lifecycle, cancellation, graceful shutdown
└── main.rs             # Desktop entry point

src-wasm/
├── Cargo.toml          # WebAssembly target (wasm-bindgen + seamforge-core with rustfft wasm_simd)
└── src/                # Web Worker WASM bindings & in-memory loop export over seamforge-core

src/
├── api/                # Typed Tauri IPC bridge, structured error parser & native file dialogs
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar (+ DOM tests)
├── lib/
│   ├── i18n/           # Modular 6-language catalogs (en, ru, zh, ja, es, de) + parity tests
│   └── ...             # Session/theme hooks, analysis helpers, Canvas/DOM utilities & unit tests
└── styles/             # Modular CSS layers (tokens, primitives, workspace, modals)

e2e/
├── src/
│   ├── fixtures/       # Synthetic multi-genre audio generators (electronic, vocal, odd-meter, ambient)
│   └── ...             # Objective seam evaluators & end-to-end workflow harness
└── tests/              # Harness self-tests and live engine & all-mode WAV export verification

scripts/
├── package-portable.ps1 # Windows portable EXE & ZIP packager
└── package-unix.sh      # macOS (.dmg / .app.tar.gz) & Linux (.AppImage / .deb / .tar.gz) packager
```

---

## Build from Source

Prerequisites: **Node.js 22+** and **Rust 1.90+** (on Windows 10/11: MSVC toolchain and built-in **WebView2**; for macOS and Linux setup see [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md)).

```powershell
# Install frontend dependencies
npm install

# Run in development mode
npm run tauri:dev

# Run full verification: TypeScript, interactive Vitest DOM + unit suite, Cargo workspace tests, and frontend build
npm run check

# Run live multi-genre DSP and WAV export end-to-end verification
cargo test -p seamforge_e2e --release --features live-seamforge

# Build standalone portable EXE and ZIP archive (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## License

Created by **Aviello Studio**. Licensed under the **[MIT License](LICENSE)**.  
Third-party open-source licenses and attributions (including the MPL-2.0 notice for `symphonia`) are listed in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).
