<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Präzisions-Desktop-Studio für nahtlose musikalische Audio-Loops** · *von **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 8](https://img.shields.io/badge/Languages-8-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · **Deutsch**

Offline-Rust-DSP · Game-Engine WAV-Loop-Tags & Intro+Loop-Export · Windows, macOS & Linux · 8.80 MB Windows-EXE

<br/>

![SeamForge Studio Oberfläche](preview-studio.png)

</div>

---

## Überblick

**SeamForge v0.9.2** findet automatisch musikalisch stimmige Loop-Grenzen in Audio- und Videodateien über rhythmische, vokale, orchestrale und Ambient-Aufnahmen hinweg, unterstützt nahtlose Voll-Track-Loops, 2-Track-DJ-Übergänge (`A → B`) sowie 2-Track-Mashups (`A + B`), richtet die Stereophase am Übergang präzise aus, zeigt die Schnittstelle live im Oszilloskop und exportiert saubere WAV-Dateien mit Game-Engine-Loop-Marken (`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`) oder getrennten `Intro + Loop`-Spuren in exakter Original-Abtastrate — 100 % offline unter **Windows, macOS und Linux** mit 8 integrierten UI-Sprachen.

Aufgebaut auf **Tauri v2 + Rust** (nutzt das systemeigene WebView2/WebKit statt Chromium mitzuliefern) wiegt der portable Windows-Build nur **8.80 MB** (`3.71 MB` als ZIP) und verarbeitet Audio über eine beschleunigte multithreaded Rust-STFT-Pipeline mit `hop = 512` (`11.6 ms` bei 44.1 kHz): 180 s Stereo-Audio bei 44.1 kHz werden multithreaded in `~273 ms` analysiert (`~1685 ms` Single-Thread/WASM).

<div align="center">

![SeamForge v0.9.2 Größen- und Rust-DSP-Übersicht](comparison-chart.svg)

</div>

---

## Vergleich

| Funktion | **SeamForge v0.9.2** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack & Größe** | Tauri v2 + Rust (`8.80 MB` Einzel-EXE, `3.71 MB` ZIP; OS WebView2; macOS & Linux; MIT) | Native C++-DAW (`~70 MB` installiert; kommerzielle Lizenz: `$60` ermäßigt / `$225` kommerziell) | Python-CLI / opt. TUI (erfordert Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` Desktop-Installation; GPL) |
| **DSP-Analyse-Engine** | Multithreaded Rust (`rustfft` + `rayon`), `11.6 ms` Hop (`hop=512`), `~273 ms` für 180 s Stereo; Auto / Rhythmus / Vokal / Ambient-Engine | Vollständige Mehrspur-DAW-Engine (FX, ReaScript, JSFX; manuelle Loop-Bearbeitung) | Python-Musikanalyse für Loops & Onsets (`librosa` / SciPy) | Allgemeiner Audioeditor (manuelle Loop-Suche) |
| **Auto-Loop-Erkennung** | Bis zu 8 kompakte Kandidaten (Gesamtwert + Vokalschutz + Taktarten `2/4`–`12/8`, Rubato & beatlos) | Manuelles Schneiden mit DAW-Timeline, Markern, Regionen & Raster-Einrastung | Starke automatische musikalische Loop-Erkennung | Manuelle Auswahl (kein Beat-/Chroma-Rekurrenz-Ranking) |
| **Voll-Track-Loop, Übergänge & Mashups** | Integrierter **Voll-Track-Loop** (`Edge wrap` / `Reverb tail`), 2-Track-**DJ-Übergang (`A → B`)** (Camelot-Tonart, Tempo-Rampe, 4 Stile) und **Mashup (`A + B`)** (phasenstarres Stretch/Pitch, reines DSP-Vokal-Carving, BS.1770 LUFS) | Manuelles Arrangement über Mehrspur-Timeline, EQ & Automation | Fokus auf Einzeltrack-Loop-Punkte | Manuelle Mehrspur-Bearbeitung |
| **Naht-Oszilloskop** | Flache Split-Pane-DAW-Oberfläche mit farbcodierten Grenzen (Blau/Bernstein) zwischen Wellenform & Oszilloskop, Live-Crossfade-Kurven & einklappbarem Feintuning (±1/±10 ms, bis `1200 ms`) | Mehrspur-Timeline mit bearbeitbaren Item-Crossfade-Kurven (kein Live-Naht-Overlay) | Terminal-/CLI-Workflow (kein visuelles Oszilloskop) | Wellenform-Timeline (kein Live-Phasen-Overlay) |
| **Direkter Video-Import** | Nativ via `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + opt. `ffmpeg` | Video-/Audio-Dekodierung über FFmpeg / VLC / OS-Backends | Audio-fokussierte CLI (nutzt externe Decoder-Backends) | Erfordert optionale FFmpeg-Bibliothek für die meisten Videos |
| **Wiedergabe & Export** | Gapless WASAPI / CoreAudio / ALSA (`cpal`), `16/24/32-bit float` WAV + `smpl`+`ICMT`-Tags (`LOOPSTART`) + getrenntes `Intro + Loop` | Vollständige Mehrspur-Wiedergabe & Multi-Format-Rendering (WAV/FLAC/MP3/OGG + Cue-/Regionsmarker) | Vorschau & Export über Python-Audiobibliotheken | Vollständige Mehrspurbearbeitung & Export |
| **UI-Sprachen** | 8 integriert (`EN`, `RU`, `ZH`, `JA`, `KO`, `HI`, `ES`, `DE`) | Englisch + Community-Sprachpakete | Englische CLI | Mehrsprachige Desktop-UI |

---

## DSP-Pipeline

```mermaid
flowchart LR
  A["Audio- / Videodatei"] --> B["Symphonia + Opus + WMF / CoreAudio Decode"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma + MFCC + Gesangsaktivität"]
  D --> E["Regime & Taktart (2/4–12/8, Rubato, beatlos)"]
  E --> F["Rekurrenzmatrix + Phrasensuche"]
  F --> G["Stereophasen-Abgleich + Sub-Bass & Glätte"]
  G --> H["Top 8 Kandidaten + Übergangs-Inspektor"]
  H --> I["16/24/32-bit WAV-Export"]
```

---

## Hauptfunktionen

- **Natives Dekodieren ohne Resampling (`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`)**
  - Dekodiert Audiodateien (einschließlich Opus in WebM/MKV/OGG) und extrahiert Tonspuren direkt aus Videocontainern in ihrer exakten Original-Abtastrate, mit optionalem System-`ffmpeg`-Fallback für exotische Codecs.
- **Genreübergreifende & gesangsbewusste Rust-Musik-DSP (`rustfft` + `rayon`)**
  - 4 Analysemodi (**Auto**, **Rhythmus**, **Vokal**, **Ambient**) mit automatischer Erkennung von taktgebundenen, Rubato- und beatlosen/Ambient-Tracks.
  - Hochauflösende STFT (`hop = 512`, `11.6 ms` bei 44.1 kHz) für 12-Band-Chroma, MFCC-Klangfarbe, Spectral Flux sowie FFT-beschleunigte Gesangstonhöhen- und HNR-Analyse zum Schutz vor Schnitten mitten im Wort samt Live-Fortschrittsanzeige.
  - Erkennung von 10 Taktarten (`2/4`, `3/4`, `4/4`, `5/4`, `6/8`, `7/8`, `8/4`, `9/8`, `11/8`, `12/8`), fraktionale BPM-Schätzung und Ellis-DP-Beat-Tracking.
  - Gemeinsame Grenzverfeinerung mit Stereophasen-Abgleich und Sub-Bass-Kontinuitätsprüfung.
  - Bis zu 8 sortierte Loop-Kandidaten mit einer kompakten Qualitätsbewertung und gezieltem Hinweis **Schneidet Gesang**, falls ein Schnitt in eine Gesangslinie fällt.
- **Nahtloser Voll-Track-Loop-Modus (Full-Track Loop)**
  - Zwei reine Rust-DSP-Modi: **Edge wrap** (automatisches Trimmen von Rand-Stille, optimale Übergangslänge, phasenabgeglichenes Dual-Band-Crossfade und optionales `±2.5%` Mikro-Tempo-Snap) sowie **Reverb tail** (Hallfahne in den Spuranfang zurückgefaltet bei 100% Original-Tracklänge).
- **2-Track-DJ-Übergangsmodus (`A → B`)**
  - Automatische Outro-/Drop-Cue-Erkennung, Camelot-Tonart-Kompatibilität, beat-synchronisierte Tempo-Rampe und 4 DJ-Übergangsstile (**Bass Swap**, **Smooth**, **Filter Sweep**, **Echo Out**).
- **2-Track-Mashup-Modus (`A + B`)**
  - Beat-synchrone harmonische, rhythmische und spektrale Mashability-Analyse, phasenstarres Time-Stretching & Pitch-Shifting in reinem Rust, reines DSP-Gesangs-/Backing-Carving mit dynamischem Vocal-Ducking sowie ITU-R BS.1770-4 LUFS-Lautheitsanpassung mit True-Peak-Limiter.
- **Interaktiver Wellenform-Editor & Live-Übergangs-Inspektor**
  - High-DPI-Canvas-Wellenform mit Mausrad-Zoom, horizontalem Verschieben, Zeitleiste und adaptivem Beat-Raster.
  - Echtzeit-Oszilloskop mit Zonenbeschriftung (**Loop-Ende**, **Loop-Anfang**, **Ergebnis**), Live-Crossfade-Kurven und kombinierter Qualitätsanzeige (**Nahtlos** / **Gut** / **Rau**).
  - Einklappbare **Feinjustierung** zum Verschieben der Grenzen (`±1 ms`, `±10 ms`), knackfreies Einrasten am Nulldurchgang, **Linear**- und **Sanft**-Übergangskurven bis `1200 ms` sowie Zuschnitt der Quelldatei vor der Analyse.
- **Lückenlose native Audio-Wiedergabe (`cpal`)**
  - Dedizierter Echtzeit-Audiothread über WASAPI / CoreAudio / ALSA mit nahtloser Schleife und 4 ms Anti-Klick-Glättung.
  - Globale Wiedergabe/Pause per `Space` aus jedem Bedienelement, sofortiges Vorhören des Übergangs (`S` springt 2.5 s vor das Loop-Ende), sanfte Abhörlautstärke und Stummschaltung (`M`).
- **Studio-WAV-Export (`hound`) mit Loop-Metadaten für Game-Engines**
  - **16-bit PCM** (deterministisches TPDF-Dithering), **24-bit PCM** und **32-bit IEEE float** in exakter Original-Abtastrate.
  - 3 Exportmodi passend zur Ziel-Engine:
    - **Nur Loop**: einzelne nahtlose WAV-Datei mit RIFF `smpl` + `LIST/INFO ICMT` (`LOOPSTART`/`LOOPLENGTH`).
    - **Intro + Loop (1 Datei mit Marken)**: bettet RIFF-`smpl`-Looppunkte ein (unterstützt von Godot `AudioStreamWAV` mit `Detect From WAV`, FMOD Core API / Studio 2.04+, Wwise `Sound SFX`/Actor-Mixer sowie undokumentiert bei unkomprimiertem Unity-PCM) plus `LIST/INFO ICMT`-Metadaten für Build-Skripte und OGG-Transkodierung.
    - **Intro + Loop (2 Dateien)** (`-intro.wav` + `-loop.wav`): empfohlen für einfaches `SoundWave` in Unreal Engine, Wwise Interactive Music, komprimierte Unity-Clips und OGG-Workflows im RPG Maker.
- **Plattformübergreifend für Windows, macOS & Linux**
  - Native Audioausgabe über WASAPI / CoreAudio / ALSA, macOS-CoreAudio-Fallback via `afconvert` sowie automatisierte CI- und Release-Builds für alle drei Systeme (siehe [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).
- **8 integrierte UI-Sprachen**
  - Direktes Umschalten zwischen English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español und Deutsch (WCAG 2.2 AA Barrierefreiheit).

---

## Unterstützte Formate

| Kategorie | Formate | Hinweis |
| :--- | :--- | :--- |
| **Audio-Eingabe** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Nativ in Original-Abtastrate via `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` |
| **Video-Eingabe** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Direkte Extraktion der Tonspur (optionaler System-`ffmpeg`-Fallback für seltene Codecs) |
| **WAV-Export** | `16-bit PCM` (TPDF-Dither), `24-bit PCM`, `32-bit IEEE float` | Exakte Original-Abtastrate via `hound` + RIFF `smpl` & `LIST/INFO`-Loop-Metadaten |

---

## Download

Fertige Builds für **Windows**, **macOS** und **Linux** stehen unter **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)** bereit:

- **Windows 10/11 (x64 Portable):** `SeamForge-portable.zip` (`3.71 MB`) oder die einzelne Datei `SeamForge.exe` (`8.80 MB`) herunterladen — kein Installer erforderlich, nutzt die in Windows enthaltene WebView2-Laufzeit.
- **macOS & Linux:** `.dmg` / `.app.tar.gz` (macOS) bzw. `.AppImage` / `.deb` / `.tar.gz` (Linux) — Hinweise zur Plattformeinrichtung und zum Selbstbauen stehen in [CROSS_PLATFORM.md](CROSS_PLATFORM.md).

---

## Tastenkürzel

| Tastenkürzel | Aktion |
| :--- | :--- |
| `Space` | Wiedergabe / Pause (global aus jedem Bedienelement) |
| `S` | Übergang vorhören (Sprung 2.5 s vor das Loop-Ende) |
| `M` | Abhörton stummschalten / aktivieren |
| `1–8` | Zwischen den gefundenen Loop-Kandidaten wechseln |
| `Ctrl+O` (`Cmd+O`) | Audio- oder Videodatei öffnen |
| `Ctrl+S` (`Cmd+S`) | Nahtlose WAV-Datei exportieren |
| `?` | Tastenkürzel-Dialog öffnen / schließen |
| Auf Wellenform ziehen | Neuen Loop-Bereich auswählen (einfacher Klick setzt Playhead) |
| `Mausrad` / `+` `-` `0` `Z` | Wellenform vergrößern / verkleinern, Zoom zurücksetzen (`0`) oder Loop einpassen (`Z`) |
| `Shift + Mausrad` | Bei aktivem Zoom horizontal scrollen |

---

## Projektstruktur

```text
crates/seamforge-core/
└── src/                # Gemeinsame Pure-Rust-MIR-DSP-Engine, WAV/RIFF-smpl-Encoder & typisierte Fehler

src-tauri/src/
├── decode/             # Symphonia + Opus, Windows Media Foundation, macOS afconvert, ffmpeg & Subprozess-Schutz
├── playback/           # Dedizierter WASAPI / CoreAudio / ALSA-Thread (cpal), Lock-Free-Status, Gapless-Loop
├── runtime.rs          # AppState, Abbruch-Slots, Decode-Worker-Verwaltung & sauberes Beenden
├── commands/           # Schlanke Tauri-v2-IPC-Befehlshandler (Loop, Voll-Track, Übergang & Mashup)
├── lib.rs              # Tauri-Builder, Fenster-Lebenszyklus & dateiübergreifende Rust/TS-Vertragsprüfung
└── main.rs             # Desktop-Einstiegspunkt

src-wasm/
├── Cargo.toml          # WebAssembly-Target (wasm-bindgen + seamforge-core mit rustfft wasm_simd)
└── src/                # Web-Worker-WASM-Bindings über seamforge-core::session

src/
├── api/                # Typisierte Tauri-IPC-Brücke, strukturierte Fehlerauswertung & Dateidialoge
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar (+ DOM-Tests)
├── lib/
│   ├── i18n/           # Modulare 8-Sprachen-Kataloge (en, ru, zh, ja, ko, hi, es, de) + Paritätstests
│   └── ...             # Session-/Theme-Hooks, Analyse-, Canvas-/DOM-Hilfsfunktionen & Unit-Tests
└── styles/             # Modulare CSS-Schichten (tokens, primitives, per-panel, modals)

e2e/
├── src/
│   ├── fixtures/       # Synthetische Multi-Genre-Audiogeneratoren (Elektronik, Gesang, ungerade Takte, Ambient)
│   └── ...             # Objektive Naht-Metriken & End-to-End-Test-Harness
└── tests/              # Selbsttests sowie Live-E2E-Prüfung von DSP-Engine und allen WAV-Exportmodi

scripts/
├── package-portable.ps1 # Windows-Paketierung für portable EXE & ZIP
└── package-unix.sh      # macOS- (.dmg / .app.tar.gz) & Linux-Paketierung (.AppImage / .deb / .tar.gz)
```

---

## Aus dem Quellcode bauen

Voraussetzungen: **Node.js 22+** und **Rust 1.90+** (unter Windows 10/11 mit MSVC-Toolchain und vorinstalliertem **WebView2**; Anleitungen für macOS und Linux siehe [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).

```powershell
# Frontend-Abhängigkeiten installieren
npm install

# Im Entwicklungsmodus starten
npm run tauri:dev

# Vollständige Prüfung: TypeScript, interaktive Vitest-DOM- & Unit-Tests, Cargo-Workspace-Tests und Frontend-Build
npm run check

# Live-End-to-End-Prüfung für Multi-Genre-DSP und WAV-Exportmodi
cargo test -p seamforge_e2e --release --features live-seamforge

# Eigenständige portable EXE und ZIP-Archiv erstellen (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## Lizenz

Entwickelt von **Aviello Studio**. Lizenziert unter der **[MIT-Lizenz](../LICENSE)**.  
Lizenzen und Hinweise zu verwendeten Open-Source-Bibliotheken (einschließlich des MPL-2.0-Hinweises für `symphonia`) sind in [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) aufgeführt.
