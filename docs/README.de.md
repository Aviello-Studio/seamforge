<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Offline-Desktop-Studio für nahtlose musikalische Loops und 2-Track-DJ-Übergänge** · *von **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · **Deutsch**

<br/>

![SeamForge Studio Oberfläche](preview-studio.png)

</div>

---

## Überblick

SeamForge analysiert eine Audio- oder Videodatei, findet musikalisch stimmige Loop-Grenzen, gleicht die Schnittstelle sauber ohne Knackser oder Bass-Sprünge an und exportiert einsatzbereite WAV-Dateien mit Game-Engine-Loop-Marken (`smpl` + `LOOPSTART`/`LOOPLENGTH`). Alles läuft 100 % offline auf deinem Rechner — ohne Uploads, Telemetrie oder Cloud.

Aufgebaut auf **Tauri v2 + Rust** mit dem systemeigenen WebView2/WebKit statt gebündeltem Chromium, als kompakter portabler Windows-Build (`8.83 MB` EXE / `3.74 MB` ZIP) neben macOS- und Linux-Releases. Technische DSP-Details und die Lizenzpolitik sind separat in [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md) dokumentiert.

## Funktionen

- **Automatische Loop-Erkennung.** Vier Genre-Modi (**Auto**, **Rhythmus**, **Vokal**, **Ambient**) für ungerade Taktarten (`2/4`–`12/8`), freies Tempo (Rubato) und beatlose Ambient-Tracks — mit bis zu 8 sortierten Kandidaten und Gesangsschnitt-Warnungen.
- **Nahtloser Voll-Track-Loop.** Schließt einen kompletten Track nahtlos von Ende zu Anfang mit **Edge wrap** (Stille-Trimmung, Übergangssuche, optionales `±2.5%` Mikro-Tempo-Snap) oder **Reverb tail** (Hallfahne in den Anfang gefaltet bei 100 % Original-Tracklänge).
- **2-Track-DJ-Übergänge (`A → B`).** Von Spotify Mix inspirierter Arbeitsbereich mit automatischer Outro-/Drop-Cue-Erkennung, verschiebbaren Cue-Out-/Cue-In-Marken, 2/4/8/16-Takt-Überlappungen, Camelot-Tonart-Kompatibilität, beat-synchronisierter Tempo-Rampe, Lautheitsanpassung und 5 Stilen (**Fade**, **Rise**, **Blend**, **Filter**, **Echo Out**).
- **Interaktive Wellenform & Naht-Oszilloskop.** High-DPI-Wellenform-Editor gekoppelt an ein Live-Oszilloskop mit `±1 / ±10 ms` Feinanpassung, Nulldurchgang-Snap, linearen/sanften Crossfades bis `1200 ms` und Zuschnitt vor der Analyse.
- **Lückenlose Wiedergabe & Game-Engine-WAV-Export.** Sofortiges Vorhören der Naht (`S` springt 2.5 s vor das Loop-Ende) sowie `16/24/32-bit`-WAV-Export in Original-Abtastrate als **Nur Loop**, **Intro + Loop (1 Datei mit Marken)** oder **Intro + Loop (2 Dateien)**.
- **8 integrierte UI-Sprachen.** Direktes Umschalten zwischen English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español und Deutsch.

## Einschränkungen

- **Nur WAV-Export** (`16/24/32-bit`). Kein Export als MP3, FLAC oder OGG.
- **Fokussiertes Studio, keine universelle DAW.** Ausgelegt auf nahtlose Loops, Voll-Track-Loops und 2-Track-Übergänge — keine beliebigen Mehrspur-Timelines, VST-Ketten oder MIDI-Sequenzierung.
- **Vor dem Export immer gegenhören.** Die automatische Suche liefert bis zu 8 Kandidaten, doch das Vorhören mit `S` bleibt die finale Prüfung.
- **Videocontainer** hängen von System-Codecs ab; exotische Formate erfordern ggf. ein installiertes `ffmpeg`.
- **Noch keine Stapelverarbeitung oder speicherbare Projektdateien.**

## Unterstützte Formate

| Kategorie | Formate | Hinweis |
| :--- | :--- | :--- |
| **Audio-Eingabe** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Nativ in Original-Abtastrate dekodiert |
| **Video-Eingabe** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Automatische Extraktion der Tonspur |
| **WAV-Export** | `16-bit PCM` (TPDF-Dither), `24-bit PCM`, `32-bit IEEE float` | Exakte Original-Abtastrate; `smpl` + `LIST/INFO`-Loop-Metadaten |

Loop-Tag-Kompatibilität: Godot (`AudioStreamWAV` aus WAV erkennen), FMOD, Wwise, RPG Maker und unkomprimiertes Unity-PCM; für einfaches `SoundWave` in Unreal Engine sowie komprimierte Unity-Clips nutze den Modus **Intro + Loop (2 Dateien)**.

## Download

Fertige Builds für **Windows / macOS / Linux** stehen unter [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases) bereit:

- **Windows 10/11 (x64 Portable):** `SeamForge.exe` (`8.83 MB`) oder `SeamForge-portable.zip` (`3.74 MB`) — kein Installer nötig, nutzt eingebautes WebView2.
- **macOS & Linux:** `.dmg` / `.app.tar.gz` (macOS) und `.AppImage` / `.deb` / `.tar.gz` (Linux). Plattformhinweise: [CROSS_PLATFORM.md](CROSS_PLATFORM.md).

## Tastenkürzel

| Tastenkürzel | Aktion |
| :--- | :--- |
| `Space` | Wiedergabe / Pause (global aus jedem Bedienelement) |
| `S` | Übergang vorhören (Sprung 2.5 s vor das Loop-Ende) |
| `M` | Abhörton stummschalten / aktivieren |
| `1–8` | Zwischen den Loop-Kandidaten wechseln |
| `Ctrl+O` (`Cmd+O`) | Audio- oder Videodatei öffnen |
| `Ctrl+S` (`Cmd+S`) | Nahtlose WAV-Datei exportieren |
| `?` | Tastenkürzel-Dialog öffnen / schließen |
| Auf Wellenform ziehen | Neuen Loop-Bereich auswählen (einfacher Klick setzt Playhead) |
| `Mausrad` / `+` `-` `0` `Z` | Wellenform zoomen, Zoom zurücksetzen (`0`) oder Loop einpassen (`Z`) |
| `Shift + Mausrad` | Bei aktivem Zoom horizontal scrollen |

Alle Tastenkürzel lassen sich auch direkt in der App über die Tastatur-Schaltfläche in der Titelleiste oder per `?` öffnen.

## Aus dem Quellcode bauen

Voraussetzungen: **Node.js 22+** und **Rust 1.90+** (unter Windows 10/11 mit MSVC-Toolchain und eingebautem **WebView2**; Einrichtung für macOS und Linux siehe [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).

```powershell
# Frontend-Abhängigkeiten installieren
npm install

# Im Entwicklungsmodus starten
npm run tauri:dev

# Vollständige Prüfung (TypeScript, Vitest, Cargo-Workspace-Tests, Frontend-Build)
npm run check

# Multi-Genre-DSP- und WAV-Export-E2E-Prüfung ausführen
cargo test -p seamforge_e2e --release --features live-seamforge

# Eigenständige portable EXE und ZIP-Archiv erstellen (release/SeamForge-portable.zip)
npm run dist:portable
```

Hinweise zum Mitwirken stehen in [CONTRIBUTING.md](../CONTRIBUTING.md), der Vergleich mit REAPER, Audacity und PyMusicLooper in [COMPARISON.md](COMPARISON.md) und die technische DSP-Dokumentation in [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md).

## Lizenz

Entwickelt von **Aviello Studio**. Lizenziert unter der **[MIT-Lizenz](../LICENSE)**. Drittanbieter-Lizenzen sind in [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) aufgeführt.
