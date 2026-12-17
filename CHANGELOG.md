# Changelog

All notable changes to SeamForge are documented in this file.

## [0.9.2] - 2026-12-16

### Added
- **Full-Track Seamless Loop mode:** loop an entire track seamlessly from start to end using two pure-Rust DSP modes — **Edge wrap** (automatic leading/trailing silence trimming, bar-locked long-span SSM + DJ-Wrap boundary discovery, phase-aligned dual-band crossfade, and optional `±2.5%` micro-tempo snap to exact bar boundaries) and **Reverb tail** (tail foldback into the track start while preserving 100% original track length).
- **2-Track DJ Transition mode (`A → B`):** Spotify-Mix inspired transition workflow with automatic structural cue discovery (outro/drop/breakdown pairing), draggable Cue Out/In markers, 2/4/8/16-bar overlaps, Camelot key detection and harmonic compatibility scoring, beat-locked tempo ramp with phase-coherent time-stretching, ITU-R BS.1770-4 integrated LUFS loudness matching with true-peak limiting, and five DJ transition styles (**Fade**, **Rise**, **Blend**, **Filter**, **Echo Out**) with real-time auditioning and WAV export.
- **Studio mode switching & keyboard polish:** top-level mode switcher (**Loop**, **Transition**) with a **Section / Full track** scope toggle in the Loops sidebar across all 8 UI languages, keyboard waveform zoom shortcuts (`+`, `-`, `0`, `Z`), and pointer-safe global `Space` playback.

### Changed & Improved
- **Core MIR vocal & legato hardening:** eliminated false vocal-cut warnings on purely instrumental leads, synths, and bowed strings while adding sustained-vowel hysteresis and wider phrase context so drawn-out legato vocals stay protected against mid-word splices.
- **Web / WASM RAM reclamation & zero-copy full trim:** Web Worker termination and `AudioContext.close()` on track clear to release linear WASM memory, 1 MiB chunked transferable PCM streaming into WASM (`begin_pcm_load` / `push_pcm_channel_chunk` / `finish_pcm_load`), zero-copy `Arc<AudioData>` reuse on full-file trims (`trim_arc_and_summarize`), immediate release of untrimmed main-thread `AudioBuffer` copies after trim commit, and immediate backing-buffer reclamation after WAV export transfer.
- **DSP, caching & frontend bundle optimizations:** switched the phase vocoder to half-size packed R2C/C2R FFTs, replaced per-sample Kaiser-sinc math with a cached `512×24` polyphase LUT, added per-track `TrackAnalysisCache` (`features`, `rhythm`, `lufs`, `peaks`) in `Session`, eliminated full-track clones in transition filtering via `Cow`, and lazy-loaded non-English locale packs plus `TransitionWorkspace`/modals (cutting the main JS bundle by ~36% and speeding up `studio_mix_e2e` 2.32× from `2.65 s` to `1.14 s`).
- **Backend & contract modularization:** split desktop IPC handlers into `src-tauri/src/commands/` (`mod.rs`, `mix_commands.rs`) and WASM bindings into `src-wasm/src/{lib,mix,upload}.rs`, expanded `ipc_contract_tests.rs` across all 25 commands and studio DTOs, and added end-to-end live verification for key detection, stretch/pitch/loudness, full-loop, and transition pipelines (`e2e/tests/studio_mix_e2e.rs`).

## [0.9.0] - 2026-12-16

### Added
- **8 UI & documentation languages:** added Korean (`ko`) and Hindi (`hi`) alongside English, Russian, Chinese, Japanese, Spanish, and German, with 100% key-parity verification and localized READMEs (`docs/README.ko.md`, `docs/README.hi.md`).
- **Region selection by drag:** dragging on the waveform outside the boundary handles selects a region (visual selection band) and commits it as the new loop on release; a plain click still moves the playhead.
- **Shortcuts dialog:** a title-bar keyboard button (and the `?` key) opens the full list of global shortcuts with localized descriptions across all 8 languages; close with `Escape`, `?`, or a backdrop click.

### Changed & Improved
- **Flat split-pane DAW studio UI:** redesigned the studio workspace with color-matched blue/amber Waveform <-> Seam Scope boundaries, a unified workflow dropzone, a compact loop row list, WCAG 2.2 AA focus/contrast/ARIA polish, and a responsive `980-1180px` transport bar.
- **Measured DSP & rendering acceleration:** 180 s stereo 44.1 kHz analysis runs ~1.6x faster multithreaded (`434 ms -> 273 ms`) and ~1.4x faster single-threaded/WASM (`2212 ms -> 1685 ms`) via bit-exact sliding-median L1-tiled HPSS, reusable FFT scratch buffers, symmetric flat similarity matrices, shared FFT plans, and safe SIMD-friendly accumulators; React/Canvas `requestAnimationFrame` coalescing and batched peak rendering keep waveform interaction responsive.
- **Boundary drag performance:** debounced syncs while dragging boundaries and the crossfade slider use a lightweight preview-only call (`preview_seam_params`) that computes seam metrics without a full loop render; the full render commits on pointer-up, on live playback nudges/snaps, and is guaranteed to flush before playback, seam audition, or export.

### Fixed & Hardened
- **DSP & real-time audio safety:** fixed short low-sample-rate rhythm panics and `max_crossfade_ms < 10` clamp panic; added a real-time `PlayLoop` NaN guard and bounds-safe channel reads; SPSC reclamation-ring overflow no longer frees `Arc` buffers inside the real-time callback (bounded spin, then a counted intentional leak); loop resume across a sample-rate change measures elapsed time against the old buffer's sample rate.
- **Subprocess, FFI & concurrency hardening:** hardened `ffmpeg` / `afconvert` subprocess arguments, narrowed Windows Media Foundation FFI isolation, fixed Rust/TypeScript concurrency races, and enforced strict Rust <-> TypeScript IPC contract lockstep verification.
- **Export & WAV tags:** exporting without a rendered loop now returns a `NoLoopRendered` error instead of silently exporting the whole track tagged as a loop (desktop and WASM); the `smpl` sample period rounds to the nearest integer (44.1 kHz: 22676 ns instead of 22675 ns, keeping tempo accurate for smpl-aware players); the absence of dither for 24-bit is documented in code.
- **Session & UI reliability:** staging a new file for trimming preserves the active track's rendered loop so cancelling the trim dialog leaves transport playback and export immediately usable (desktop `SessionState` and WASM); committing trim or clearing resets it; the trim modal can no longer be dismissed by stray backdrop clicks (cancel via close button or `Escape`); mute state persists in `localStorage` alongside volume.

### Changed (internal architecture)
- **Core, desktop, WASM & dependencies:** unified `[workspace.package]` and `[workspace.dependencies]` in root `Cargo.toml`; eliminated module cycles (`audio_io <-> dsp` in `seamforge-core` via `model.rs` + `dsp/{types,math}.rs`; `audio_io <-> decode` in `src-tauri`); extracted shared `seamforge_core::session::Session` (private fields, desktop + WASM parity including `preview_seam_params`); decoupled `e2e` from `src-tauri`; split `src-tauri/src/lib.rs` into `runtime.rs`, `commands.rs`, and `lib.rs` and moved `platform_decode.rs` into `decode/subprocess.rs`; deduplicated Core/Tauri/WASM internals and trimmed unused decoder/test dependencies.
- **Backend-TS contract & CI:** every IPC operation now fails loudly outside the Tauri runtime instead of silently no-oping; a cross-file Rust contract guard reads `src/api/types.ts` and `src/api/backend.ts` directly to verify every DTO field set, wire enum union, and registered Tauri command; CI runs `cargo fmt --check`, `wasm32` Clippy across all three OSes, and release tag/version parity checks; `seamforge_e2e` version is aligned with the workspace version.
- **Frontend & styles:** slimmed `App.tsx` by extracting modular hooks (`usePlaybackTransport`, `useShortcuts`, `useStatusBanner`, `useAnalysisController`, `useTrimDrag`, `useVolumeControl`, `loopSessionReducer`) and shared helpers (`src/lib/{dom,analysis,canvas}.ts`); aligned audition lead fraction (`0.45`) with the playback engine; split `workspace.css` into per-panel CSS layers (`chrome`, `layout`, `waveform`, `seam`, `sidebar`, `transport`) preserving cascade order; extracted adaptive-fade and dual-band crossfade thresholds into named constants (`FADE_CORR_*`, `DUAL_BAND_*`).

## [0.8.4] - 2026-12-09

### Changed & Fixed
- **Unified Cargo workspace and `seamforge-core` crate:** the shared pure-Rust crate `crates/seamforge-core` now backs the desktop app, WebAssembly (`wasm32` with SIMD128 via the root `.cargo/config.toml`), and the E2E stand; WAV recording with RIFF `smpl` + `LIST/INFO ICMT` tags and single-pass loop-render-plus-preview (`render_loop_and_preview`) unified.
- **Background IPC and real-time audio safety:** heavy operations (`apply_trim`, `update_loop_params` with `render_seq` race protection, `export_loop`) moved off the window main thread into a background pool; retired audio buffer `Arc` reclamation moved out of the real-time `cpal` callback into background disposal; guaranteed non-blocking window start, modularized `decode/` and `playback/`, and guaranteed `Drop` cleanup of decoder temp files on exit.
- **DSP selection accuracy and studio UI:** fixed cross-bucket NMS candidate selection on long tracks (`> 60 s`), removed unused intermediate buffers (`-34.6 MB`), preserved the vocal-cut warning while tuning crossfade duration/curve and `<= 40 ms` boundary nudges, aligned the Hann crossfade rendering in the seam oscilloscope, fixed seeking and focus retention in `TrimModal`/`ConfirmDialog`, and extracted modular `src/lib/i18n/` and `src/styles/`.
- **Test coverage and CI:** expanded Rust unit tests (`seamforge-core`, `seamforge`, `seamforge-wasm`), added interactive DOM tests on `happy-dom` + `@testing-library/react`, end-to-end E2E coverage of all `export_loop_audio` modes, mandatory live E2E runs (`--features live-seamforge`) and `clippy -D warnings` in CI.

## [0.8.3] - 2026-12-08

### Changed & Improved
- **Studio interface:** reworked and decluttered the metrics panel, compactly collapsed seam fine-tune controls, improved the dark console surfaces, aligned the sidebar refresh button, and refined the adaptive breakpoint (`≤960px`).
- **Legible seam oscilloscope:** added clear zone labels (*Loop end* / *Crossfade* / *Loop start*), live crossfade guide areas, and a continuous blended waveform at the splice.
- **Playback and backend state:** playback position publication moved to a lock-free seqlock with audio-device error surfacing; unified session state, bounded timeouts for external decoders (`ffmpeg`, `afconvert`), typed IPC errors, and shared ASCII progress-stage keys across all 6 locales.

## [0.8.2] - 2026-12-07

### Changed & Optimized
- **DSP rhythm/seam analysis:** simplified feature extraction (`features.rs`), rhythm analysis (`rhythm.rs`), candidate discovery and merging (`candidates.rs`), and stereo phase/splice refinement (`seam.rs`) while preserving mathematical exactness.
- **Backend, I/O, and playback:** de-duplicated decoding and WAV writing (`audio_io.rs`), `cpal` stream output (`playback.rs`), IPC state locking (`lib.rs`), and the release workflow matrix; Rust error messages unified.
- **Frontend and bundle:** extracted shared Canvas/DOM utilities (`canvas.ts`, `dom.ts`) and the volume component (`VolumeControl.tsx`); simplified state management, editors, and CSS, shrinking the final web bundle.
- **WebAssembly (WASM SIMD128):** integrated `src-wasm` with `rustfft` (`wasm_simd`) and a `rayon-shim`, synchronized with the main Rust DSP engine.

## [0.8.1] - 2026-12-01

### Performance
- Replaced the direct $O(W^2)$ pitch and HNR autocorrelation in `features.rs` with exact full-resolution FFT autocorrelation (Wiener–Khinchin) at 44.1/48 kHz without decimation, verified by tests to be mathematically equivalent.
- Precomputed spectral bin ranges (24 bands, spectral contrast, formants, tuning histogram), moved HPSS onto stack buffers and a flat layout, and reused `FftPlanner` during candidate refinement.
- Speeded up seam correlation (`pearson_and_rms`) with a single-pass SIMD-friendly computation plus an exact fallback pass for DC/non-finite values.
- Added smooth progress updates on heavy analysis stages (STFT, HPSS, SVAD, and stereo phase alignment).

## [0.8.0] - 2026-12-01

### Added
- Standard game-engine WAV loop tags (`smpl` + `LIST/INFO ICMT` with `LOOPSTART`/`LOOPLENGTH`) for Godot, Unity, Unreal Engine, FMOD, Wwise, and RPG Maker.
- Three export modes: **Loop only**, **Intro + Loop (1 tagged WAV)** with exact junction continuity, and **Intro + Loop (2 files)** (`<stem>-intro.wav` + `<stem>-loop.wav`).
- A new studio export-options menu with plain-language descriptions, intro/loop duration badges, and a `16 / 24 / 32-bit float` toggle across all 6 languages.
- Cross-platform **macOS** and **Linux** support: CoreAudio `afconvert` fallback decoding, extended `cpal` formats (8/16/24/32/64-bit, multi-channel mapping), macOS `Cmd` hints, 3-OS CI/release workflows, and `docs/CROSS_PLATFORM.md`.

## [0.7.0] - 2026-11-30

### Added
- Multi-genre, vocal-aware DSP engine (4 modes: **Auto**, **Rhythm**, **Vocal**, **Ambient**; meters `2/4`–`12/8`, rubato, and beatless ambient; SVAD protection against cutting words; dual-band sub-bass crossfade).
- Native Opus support (`symphonia-opus`), extended Windows Media Foundation PCM fallback, and optional `ffmpeg` for rare codecs.
- 6 built-in languages (`EN`, `RU`, `ZH`, `JA`, `ES`, `DE`), a global `Space` Play/Pause key, and simplified musical candidate ratings (**Melody**, **Rhythm**, **Sound**, **Splice**).

## [0.6.0] - 2026-11-24

### Added
- First desktop studio release on **Tauri v2 + Rust** (~6.9 MB standalone EXE / ~2.9 MB portable ZIP).
- Native audio decoding (`symphonia`) and automatic audio-track extraction from video containers (`MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG`) via `symphonia` + Windows Media Foundation without FFmpeg and without resampling the source file.
- Multi-threaded Rust DSP analyzer (`rustfft` + `rayon`): STFT (`hop = 512`), 12-bin chroma, fractional BPM with parabolic interpolation, drift-free Ellis DP beat tracking, meter detection (`3/4`, `4/4`), recurrence matrix, and ±25 ms stereo phase alignment.
- Interactive high-DPI canvas waveform editor with zoom, panning, time ruler, beat grid, and draggable loop boundaries/regions.
- **Seam inspector** with an overlay oscilloscope of loop end, loop start, and the blended splice, ±1/±10 ms nudging, zero-crossing snapping, and crossfade curve selection (**Constant-Gain** / **Equal-Power**).
- Native gapless WASAPI player (`cpal`) with seam audition (`S`), monitoring volume, and Mute (`M`).
- Studio WAV export (`hound`): **16-bit PCM (TPDF dithering)**, **24-bit PCM**, and **32-bit float** at the original sample rate.
- A Clear button and drag-and-drop replacement of the open file behind a confirmation dialog.