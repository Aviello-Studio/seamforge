<div align="center">

<img src="docs/app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Find and export seamless musical loops — offline desktop studio** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](LICENSE)

**English** · [Русский](docs/README.ru.md) · [简体中文](docs/README.zh-CN.md) · [日本語](docs/README.ja.md) · [한국어](docs/README.ko.md) · [हिन्दी](docs/README.hi.md) · [Español](docs/README.es.md) · [Deutsch](docs/README.de.md)

<br/>

![SeamForge Studio Interface](docs/preview-studio.png)

</div>

---

## What it does

SeamForge analyzes an audio or video file, finds musically coherent loop boundaries (bar phase, harmonic recurrence, vocal safety), aligns stereo phase at the splice point, and renders a click-free WAV loop with game-engine loop markers (`smpl` + `LOOPSTART`/`LOOPLENGTH`). Everything runs offline on your machine — no uploads, no telemetry, no cloud.

Built on **Tauri v2 + Rust** (uses the OS WebView2/WebKit runtime instead of bundling Chromium) with a from-scratch, pure-Rust DSP engine: no neural runtimes, no copyleft dependencies, no copied code. The algorithm design, its failure-mode analysis against established MIR projects, and the licensing provenance policy are documented in **[docs/MIR_ARCHITECTURE.md](docs/MIR_ARCHITECTURE.md)**.

## How it works

```mermaid
flowchart LR
  A["Audio / Video File"] --> B["Decode at native sample rate"]
  B --> C["STFT features (hop 512)"]
  C --> D["Chroma · MFCC · vocal activity"]
  D --> E["Regime & meter (2/4–12/8, rubato, beatless)"]
  E --> F["Recurrence search + phrase candidates"]
  F --> G["Stereo phase align + seam continuity"]
  G --> H["Ranked candidates + seam inspector"]
  H --> I["WAV export with loop tags"]
```

Key design points:

- **Multi-genre analysis.** Four modes (Auto / Rhythm / Vocal / Ambient) with automatic regime classification: metered, elastic rubato, and beatless/ambient material each take different search paths. Odd meters (`2/4`–`12/8`) and fractional BPM are first-class. On 180 s stereo 44.1 kHz audio, full analysis completes in ~273 ms multithreaded (~1685 ms single-threaded/WASM).
- **Vocal cut protection.** A cascaded SVAD detector (sub-bass-immune side estimate + HNR pitch + ΔMFCC trajectory + consonant mask) keeps splices out of the middle of words, with a **Cuts vocal** warning in the UI when a candidate is risky.
- **Phase-coherent splices.** Joint boundary refinement with stereo phase alignment, plus a dual-band equal-power crossfade that keeps sub-bass (<150 Hz) on a constant-gain path to avoid low-end bumps.
- **Full-track seamless loop mode.** Loop an entire track end-to-start with two pure-Rust DSP modes: **Edge wrap** (silence trimming, wrap-duration matching, phase-aligned dual-band crossfade, optional `±2.5%` micro-tempo snap) and **Reverb tail** (tail foldback preserving 100% track length).
- **2-track DJ transitions (`A → B`).** Automatic outro/drop cue discovery, Camelot key compatibility scoring, beat-locked tempo ramp, and 4 transition styles (**Bass Swap**, **Smooth**, **Filter Sweep**, **Echo Out**).
- **Full 2-track mashups (`A + B`).** Beat-synchronous harmonic/rhythm/spectral mashability analysis, pure-Rust phase-locked time-stretching and pitch-shifting, pure-DSP vocal/backing carving with dynamic vocal ducking, and BS.1770-4 LUFS loudness matching with true-peak limiting.
- **Flat split-pane studio UI.** Top-level mode switcher (**Loop**, **Transition**, **Mashup**) with a **Section / Full track** scope toggle inside the Loops sidebar, color-matched blue/amber boundaries linking the waveform editor and live Seam Scope oscilloscope, compact ranked loop rows, WCAG 2.2 AA accessibility, and 8 built-in UI languages (`EN`, `RU`, `ZH`, `JA`, `KO`, `HI`, `ES`, `DE`).
- **Real-time audio engine.** Dedicated `cpal` output thread with lock-free state publication, gapless looping, 4 ms anti-click smoothing, and buffer reclamation kept off the real-time callback.
- **Tiered decoding.** `symphonia` (+ Opus) → platform decoder (Windows Media Foundation / macOS `afconvert`) → optional system `ffmpeg`, all at the file's native sample rate with no resampling.

## Limitations

Honest boundaries of the current version — worth knowing before you rely on it:

- **WAV export only** (16/24/32-bit). No MP3/FLAC/OGG rendering.
- **Not a general-purpose DAW.** Editing is focused on seamless loops, full-track wraps, 2-track DJ transitions, and 2-track mashups — no arbitrary multi-track timelines, VST plugin chains, or MIDI sequencing.
- **Heuristic detection.** Up to 8 ranked candidates; always audition the seam before exporting. Extreme rubato or sparse ambient material relies on regime gating rather than a beat grid.
- **Classic DSP beat tracking & separation** (Ellis DP, HPSS, REPET-SIM), not neural — deliberate, for license simplicity, small binary size, and offline determinism.
- **Video decoding** depends on platform codecs; exotic containers may need system `ffmpeg`.
- **Single-track & 2-track studio workflows.** No batch processing or saved project files yet.
- A WebAssembly engine (`src-wasm`) exists and is CI-checked; the web build ships separately from this repository.

## Supported formats

| Category | Formats | Notes |
| :--- | :--- | :--- |
| **Audio input** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decoded natively at the original sample rate |
| **Video input** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Automatic audio-track extraction |
| **WAV export** | `16-bit PCM` (TPDF dither), `24-bit PCM`, `32-bit IEEE float` | Exact original sample rate; `smpl` + `LIST/INFO` loop metadata |

Loop-tag compatibility: Godot (`AudioStreamWAV` detect-from-WAV), FMOD, Wwise, RPG Maker, and Unity uncompressed PCM; for Unreal Engine basic `SoundWave` and compressed Unity clips use the split **Intro + Loop (2 files)** mode.

## Download

Pre-built **Windows / macOS / Linux** binaries are published on [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases). The portable Windows build is a single ~8.8 MB EXE (`3.71 MB` ZIP) that uses the built-in WebView2 runtime. Platform notes: [docs/CROSS_PLATFORM.md](docs/CROSS_PLATFORM.md).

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

## Project structure

```text
crates/seamforge-core/
└── src/                # Pure-Rust model, MIR DSP engine, WAV/RIFF loop-tag encoder, shared Session, typed errors

src-tauri/src/
├── decode/             # Symphonia + Opus, Windows Media Foundation, macOS afconvert, ffmpeg & subprocess guards
├── playback/           # Dedicated real-time audio thread (cpal), lock-free state, gapless loop
├── runtime.rs          # AppState, cancellation slots, decode worker tracking & graceful shutdown
├── commands/           # Thin Tauri v2 IPC command handlers (loop, full-loop, transition & mashup)
├── lib.rs              # Tauri builder, window lifecycle & cross-file Rust/TS contract guard
└── main.rs             # Desktop entry point

src-wasm/
├── Cargo.toml          # WebAssembly target (wasm-bindgen + seamforge-core with rustfft wasm_simd)
└── src/                # Web Worker WASM bindings over shared seamforge-core::session

src/
├── api/                # Typed Tauri IPC bridge, structured error parser & native file dialogs
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransitionWorkspace, MashupWorkspace, MixDeckPanel, MixSidebarShell, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar (+ DOM tests)
├── lib/
│   ├── i18n/           # Modular 8-language catalogs (en, ru, zh, ja, ko, hi, es, de) + parity tests
│   └── ...             # Session, transport, shortcuts & status hooks, analysis helpers, Canvas/DOM utilities & tests
└── styles/             # Modular CSS layers (tokens, primitives, per-panel, modals)

e2e/
├── src/
│   ├── fixtures/       # Synthetic multi-genre audio generators (electronic, vocal, odd-meter, ambient)
│   └── ...             # Objective seam evaluators & end-to-end workflow harness
└── tests/              # Harness self-tests and live engine & all-mode WAV export verification

scripts/
├── package-portable.ps1 # Windows portable EXE & ZIP packager
└── package-unix.sh      # macOS (.dmg / .app.tar.gz) & Linux (.AppImage / .deb / .tar.gz) packager
```

## Build from source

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

See [CONTRIBUTING.md](CONTRIBUTING.md) for the contribution workflow and [docs/COMPARISON.md](docs/COMPARISON.md) for how SeamForge relates to REAPER, Audacity, and PyMusicLooper.

## License

Created by **Aviello Studio**. Licensed under the **[MIT License](LICENSE)**. Third-party licenses are documented in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md).