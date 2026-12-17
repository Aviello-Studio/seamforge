# SeamForge — comparison with established tools

Qualitative and measured reference for how SeamForge relates to the tools people actually use. Numbers are **version- and machine-specific**: DSP timings were measured on v0.9.0 and Windows portable footprint on v0.9.2 in the author's environment; re-verify before reusing elsewhere.

| Capability | **SeamForge v0.9.2** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack & footprint** | Tauri v2 + Rust; portable Windows EXE `8.83 MB` (`3.74 MB` ZIP), uses OS WebView2; macOS & Linux; MIT | C++ native DAW (~70 MB installed); commercial license ($60 discounted / $225 commercial per the official REAPER site) | Python CLI / optional TUI (requires Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (~120 MB desktop install; GPL) |
| **DSP analysis engine** | Multi-threaded Rust (`rustfft` + `rayon`), `hop = 512` (~11.6 ms at 44.1 kHz), ~273 ms multithreaded (~1685 ms single-threaded/WASM) on 180 s stereo 44.1 kHz audio; Auto / Rhythm / Vocal / Ambient engine | Full DAW multi-track audio engine (FX, ReaScript, JSFX; manual loop editing) | Python music loop & onset analysis (`librosa` / SciPy) | General-purpose audio editing (manual loop hunting) |
| **Auto musical loop finder** | Up to 8 ranked candidates (single quality score + vocal cut protection + odd meters `2/4`–`12/8` & rubato/beatless support) | Manual waveform/loop cutting with DAW timeline, markers, regions & grid snap | Strong automated musical loop discovery | Manual selection (no beat/chroma recurrence loop ranking) |
| **Full-track loop & DJ transitions** | Built-in **Full Loop** (`Edge wrap` / `Reverb tail`) and 2-track **DJ Transition (`A → B`)** (draggable Cue Out/In, 2/4/8/16-bar overlaps, Camelot key, tempo ramp, BS.1770 LUFS, 4 styles) | Manual arrangement via multi-track timeline, stretch markers, EQ & automation | Focused on single-track loop points | Manual arrangement & effects on multi-track timeline |
| **Visual seam editing** | Flat split-pane DAW studio UI with color-matched blue/amber Waveform <-> Seam Scope boundaries, live crossfade curves & collapsible fine-tune (`±1/±10 ms` nudge, up to `1200 ms` fade) | Multi-track timeline with editable item crossfade curves (no live end/start seam overlay) | Terminal / CLI workflow (no seam editor) | Waveform timeline (no live seam phase overlay) |
| **Direct video-to-audio** | Native via `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + optional `ffmpeg` | Video/audio decoding via FFmpeg / VLC / OS backends | Audio-focused CLI (relies on external decoder backends) | Requires optional FFmpeg library for most video containers |
| **Playback & export** | Gapless WASAPI / CoreAudio / ALSA (`cpal`); 16/24/32-bit float WAV + `smpl`/`ICMT` loop tags + split Intro + Loop | Full multi-track DAW playback & multi-format rendering (WAV/FLAC/MP3/OGG + cue/region markers) | Loop preview & multi-format export via Python audio libs | Full multi-track editing & export |
| **UI languages** | 8 built-in (`EN`, `RU`, `ZH`, `JA`, `KO`, `HI`, `ES`, `DE`) | English + community language packs | English CLI | Multilingual desktop UI |

## Notes and caveats

- **Footprint numbers** (`8.83 MB` / `3.74 MB`) describe the v0.9.2 portable Windows artifact; bundle size changes with dependencies and toolchain. The footprint chart in [comparison-chart.svg](comparison-chart.svg) visualizes the same measurements.
- **REAPER licensing** figures follow the official REAPER site at the time of writing; licenses and prices change — verify before citing.
- **REAPER and Audacity are general-purpose audio tools** rather than loop-dedicated engines; PyMusicLooper is a loop-dedicated CLI/TUI tool. The comparison is directional rather than a benchmark.
- SeamForge's algorithm choices (why pure Rust, what fails in chroma-only matchers, how each genre is handled) are documented in [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md).