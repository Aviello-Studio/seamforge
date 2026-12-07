<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Präzisions-Desktop-Studio für nahtlose musikalische Audio-Loops** · *von **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.3-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [Español](README.es.md) · **Deutsch**

Offline-Rust-DSP · Game-Engine WAV-Loop-Tags & Intro+Loop-Export · Windows, macOS & Linux · 8.34 MB Windows-EXE

<br/>

![SeamForge Studio Oberfläche](preview-studio.png)

</div>

---

## Überblick

**SeamForge v0.8** findet automatisch musikalisch stimmige Loop-Grenzen in rhythmischen, vokalen, orchestralen und Ambient-Aufnahmen, richtet die Stereophase am Übergang präzise aus, visualisiert die Schnittstelle live im Oszilloskop und exportiert saubere WAV-Dateien in exakter Original-Abtastrate — 100 % offline, ohne externe DLLs und mit 6 integrierten UI-Sprachen.

Aufgebaut auf **Tauri v2 + Rust** (nutzt das systemeigene WebView2/WebKit statt Chromium mitzuliefern) wiegt der portable Windows-Build nur **8.34 MB** (`3.49 MB` als ZIP) und verarbeitet Audio über eine multithreaded Rust-STFT-Pipeline mit `hop = 512` (`11.6 ms` bei 44.1 kHz).

<div align="center">

![SeamForge v0.8 Größen- und Rust-DSP-Übersicht](comparison-chart.svg)

</div>

---

## Vergleich

| Funktion | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack & Größe** | Tauri v2 + Rust (`8.34 MB` Einzel-EXE, `3.49 MB` ZIP; OS WebView2; macOS & Linux; MIT) | Native C++-DAW (`~70 MB` installiert; kommerzielle Lizenz: `$60` ermäßigt / `$225` kommerziell) | Python-CLI / opt. TUI (erfordert Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` Desktop-Installation; GPL) |
| **DSP-Analyse-Engine** | Multithreaded Rust (`rustfft` + `rayon`), `11.6 ms` Hop (`hop=512`), Auto / Rhythmus / Vokal / Ambient-Engine | Vollständige Mehrspur-DAW-Engine (FX, ReaScript, JSFX; manuelle Loop-Bearbeitung) | Python-Musikanalyse für Loops & Onsets (`librosa` / SciPy) | Allgemeiner Audioeditor (manuelle Loop-Suche) |
| **Auto-Loop-Erkennung** | Bis zu 8 kompakte Kandidaten (Gesamtwert + Vokalschutz + Taktarten `2/4`–`12/8`, Rubato & beatlos) | Manuelles Schneiden mit DAW-Timeline, Markern, Regionen & Raster-Einrastung | Starke automatische musikalische Loop-Erkennung | Manuelle Auswahl (kein Beat-/Chroma-Rekurrenz-Ranking) |
| **Naht-Oszilloskop** | Live-Nahtgraph mit Zonenbeschriftung, Crossfade-Kurven & einklappbarem Feintuning (±1/±10 ms, bis `1200 ms`) | Mehrspur-Timeline mit bearbeitbaren Item-Crossfade-Kurven (kein Live-Naht-Overlay) | Terminal-/CLI-Workflow (kein visuelles Oszilloskop) | Wellenform-Timeline (kein Live-Phasen-Overlay) |
| **Direkter Video-Import** | Nativ via `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + opt. `ffmpeg` | Video-/Audio-Dekodierung über FFmpeg / VLC / OS-Backends | Audio-fokussierte CLI (nutzt externe Decoder-Backends) | Erfordert optionale FFmpeg-Bibliothek für die meisten Videos |
| **Wiedergabe & Export** | Gapless WASAPI / CoreAudio / ALSA (`cpal`), `16/24/32-bit float` WAV + `smpl`+`ICMT`-Tags (`LOOPSTART`) + getrenntes `Intro + Loop` | Vollständige Mehrspur-Wiedergabe & Multi-Format-Rendering (WAV/FLAC/MP3/OGG + Cue-/Regionsmarker) | Vorschau & Export über Python-Audiobibliotheken | Vollständige Mehrspurbearbeitung & Export |
| **UI-Sprachen** | 6 integriert (`EN`, `RU`, `ZH`, `JA`, `ES`, `DE`) | Englisch + Community-Sprachpakete | Englische CLI | Mehrsprachige Desktop-UI |

---

## DSP-Pipeline

```mermaid
flowchart LR
  A["Audio / Video-Datei"] --> B["Symphonia + WMF Decode"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["12-Band Chroma + Onset Flux"]
  D --> E["Fraktionales BPM + Ellis DP"]
  E --> F["Rekurrenzmatrix + Diagonal-Boost"]
  F --> G["Stereophasen-Abgleich (±25 ms)"]
  G --> H["Top 8 Kandidaten + Inspektor"]
  H --> I["16/24/32-bit WAV-Export"]
```

---

## Hauptfunktionen

- **Natives Dekodieren ohne Resampling (`symphonia` + Windows Media Foundation)**
  - Dekodiert Audio und extrahiert Tonspuren direkt aus Videocontainern in exakter Original-Abtastrate — ganz ohne FFmpeg.
- **Multithreaded Rust-Musik-DSP (`rustfft` + `rayon`)**
  - Hochauflösende STFT (`hop = 512`, `11.6 ms` bei 44.1 kHz) mit Stille- und `NaN`-Schutz.
  - 12-Band-Log-Chroma, Spectral Flux, Centroid, RMS-Energie und Klangfarben-Balance.
  - Fraktionale BPM-Schätzung + Ellis (2007) Dynamic-Programming-Beat-Tracking ohne Drift bei langen Titeln.
  - Taktart-Erkennung (`3/4`, `4/4`) und Rekurrenzmatrix mit diagonaler Phrasenverstärkung.
  - Gemeinsame Grenzfeinjustierung (`±25 ms`) mit Stereophasen-Abgleich bei exakt erhaltener Phrasenlänge.
  - Bis zu 8 gereihte Kandidaten mit Einzelwerten für Harmonie, Phrase, Rhythmus und Phase.
- **Interaktiver Wellenform-Editor & Live-Naht-Inspektor**
  - High-DPI-Canvas-Wellenform mit Mausrad-Zoom, horizontalem Panning, Zeitleiste und Beat-Raster.
  - Live-Oszilloskop zur Überlagerung von Loop-Ende, Loop-Anfang und überblendetem Übergang.
  - Präzises Verschieben (`±1 ms`, `±10 ms`), Nulldurchgangs-Einrastung, wählbare Crossfade-Kurve (**Constant-Gain** oder **Equal-Power**) sowie Vorab-Zuschnitt.
- **Nativer Gapless-WASAPI-Player (`cpal`)**
  - Dedizierter Echtzeit-Audiothread mit lückenloser Schleife und 4 ms Anti-Klick-Glättung.
  - Sofortiges Vorhören des Übergangs (`S` springt 2.5 s vor das Loop-Ende), sanfte Monitoring-Lautstärke und Stummschaltung (`M`).
- **Studio-WAV-Export (`hound`)**
  - **16-bit PCM** (mit deterministischem TPDF-Dithering), **24-bit PCM** und **32-bit IEEE float** in exakter Original-Abtastrate.
- **6 integrierte UI-Sprachen**
  - Sofortiges Umschalten zwischen English, Русский, 简体中文, 日本語, Español und Deutsch.

---

## Unterstützte Formate

| Kategorie | Formate | Hinweis |
| :--- | :--- | :--- |
| **Audio-Eingabe** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Nativ in Original-Abtastrate via `symphonia` + WMF |
| **Video-Eingabe** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Direkte Audioextraktion ohne FFmpeg |
| **WAV-Export** | `16-bit PCM` (TPDF-Dither), `24-bit PCM`, `32-bit IEEE float` | Exakte Original-Abtastrate via `hound` |

---

## Download (Portable)

Sofort einsatzbereiter Windows 10/11 (x64) Portable-Build — kein Installer, keine zusätzlichen DLLs, keine externe Runtime:

1. Öffne **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**.
2. Lade `SeamForge-portable.zip` (`3.49 MB`) herunter und entpacke das Archiv.
3. Starte `SeamForge.exe` (`8.34 MB` eigenständige Programmdatei).

---

## Tastenkürzel

| Tastenkürzel | Aktion |
| :--- | :--- |
| `Space` | Wiedergabe / Pause |
| `S` | Übergang vorhören (Sprung 2.5 s vor Loop-Ende) |
| `M` | Monitoring stummschalten / aktivieren |
| `1–8` | Zwischen gefundenen Loop-Kandidaten wechseln |
| `Ctrl+O` | Audio- oder Videodatei öffnen |
| `Ctrl+S` | Nahtlose WAV-Datei exportieren |
| `Mausrad` | Wellenform vergrößern / verkleinern |
| `Shift + Mausrad` | Horizontal scrollen bei Zoom |

---

## Projektstruktur

```text
src-tauri/src/
├── audio_io.rs   # Symphonia + Opus + Windows Media Foundation Decode, Trim, Peaks, WAV-Export
├── dsp/          # Modulare MIR-Engine: Features, Rhythmus/Takt, Kandidatensuche, Übergangs-Abgleich
├── playback.rs   # Dedizierter WASAPI-Thread (cpal), Gapless-Loop, sanfte Lautstärke, Anti-Klick
├── error.rs      # Typisierte Anwendungsfehler
├── lib.rs        # Tauri-v2-IPC-Befehle, Analyse-Abbruch, sauberes Beenden
└── main.rs       # Windows-Desktop-Einstiegspunkt

src/
├── api/          # Typisierte Tauri-IPC-Brücke und native Dateidialoge
├── components/   # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar
└── lib/          # 6-Sprachen-i18n, Formatierungs-Hilfsfunktionen & Unit-Tests
```

---

## Aus dem Quellcode bauen

Voraussetzungen: **Windows 10/11**, **Node.js 20+**, **Rust 1.90+ (MSVC)** und **WebView2** (in Windows 10/11 vorinstalliert).

```powershell
# Frontend-Abhängigkeiten installieren
npm install

# Im Entwicklungsmodus starten
npm run tauri:dev

# Vollständige Prüfung: TypeScript, Vitest, Cargo-Tests und Frontend-Build
npm run check

# Eigenständige portable EXE und ZIP-Archiv erstellen (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## Lizenz

Entwickelt von **Aviello Studio**. Lizenziert unter der **[MIT-Lizenz](../LICENSE)**.  
Lizenzen und Hinweise zu verwendeten Open-Source-Bibliotheken (einschließlich des MPL-2.0-Hinweises für `symphonia`) sind in [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) aufgeführt.
