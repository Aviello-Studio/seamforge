<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Estudio de escritorio sin conexión para bucles musicales continuos y transiciones DJ de 2 pistas** · *por **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · **Español** · [Deutsch](README.de.md)

<br/>

![Interfaz de SeamForge Studio](preview-studio.png)

</div>

---

## Qué hace

SeamForge analiza un archivo de audio o vídeo, encuentra puntos de bucle musicalmente coherentes, alinea el empalme sin clics ni saltos de graves y exporta archivos WAV listos para usar con etiquetas de bucle para motores de videojuegos (`smpl` + `LOOPSTART`/`LOOPLENGTH`). Todo se ejecuta 100 % sin conexión en tu equipo — sin subidas, telemetría ni nube.

Construido con **Tauri v2 + Rust** aprovechando el WebView2/WebKit integrado del sistema operativo en lugar de empaquetar Chromium, con un ejecutable portátil ligero para Windows (`8.83 MB` EXE / `3.74 MB` ZIP) junto con versiones para macOS y Linux. Los detalles técnicos del DSP y la política de licencias se documentan aparte en [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md).

## Funciones

- **Detección automática de bucles.** Cuatro modos de género (**Auto**, **Ritmo**, **Voz**, **Ambient**) compatibles con compases irregulares (`2/4`–`12/8`), tempo libre (rubato) y pistas sin pulso, devolviendo hasta 8 candidatos ordenados con avisos de corte vocal.
- **Bucle continuo de pista completa.** Enlaza una pista entera de principio a fin con **Edge wrap** (recorte de silencios, búsqueda de empalme, ajuste opcional de micro-tempo `±2.5%`) o **Reverb tail** (superposición de la cola manteniendo el 100 % de la duración original).
- **Transiciones DJ de 2 pistas (`A → B`).** Espacio de trabajo inspirado en Spotify Mix con detección automática de puntos de entrada/salida, marcadores Cue Out/In arrastrables, solapamientos de 2/4/8/16 compases, compatibilidad tonal Camelot, rampa de tempo sincronizada al pulso, nivelación de sonoridad y 5 estilos (**Fade**, **Rise**, **Blend**, **Filter**, **Echo Out**).
- **Editor de onda y osciloscopio de empalme.** Editor de forma de onda High-DPI conectado a un osciloscopio en vivo con ajuste fino de bordes (`±1 / ±10 ms`), encaje en cruce por cero, fundidos lineales o suaves hasta `1200 ms` y recorte previo al análisis.
- **Reproducción sin cortes y exportación WAV para juegos.** Escucha instantánea del empalme (`S` salta 2.5 s antes del final del bucle) y exportación WAV `16/24/32-bit` a la frecuencia original en modos **Solo bucle**, **Intro + Bucle (1 archivo etiquetado)** o **Intro + Bucle (2 archivos)**.
- **8 idiomas de interfaz integrados.** Cambio instantáneo entre English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español y Deutsch.

## Limitaciones

- **Solo exportación WAV** (`16/24/32-bit`). No exporta a MP3, FLAC ni OGG.
- **Flujo enfocado, no un DAW general.** Diseñado para bucles continuos, bucles de pista completa y transiciones de 2 pistas — sin líneas de tiempo multipista arbitrarias, cadenas VST ni secuenciación MIDI.
- **Escucha siempre antes de exportar.** La búsqueda automática ofrece hasta 8 candidatos, pero audicionar el empalme con `S` sigue siendo la comprobación definitiva.
- **Los contenedores de vídeo** dependen de los códecs del sistema; los formatos poco comunes pueden requerir `ffmpeg`.
- **Todavía sin procesamiento por lotes ni archivos de proyecto guardados.**

## Formatos compatibles

| Categoría | Formatos | Notas |
| :--- | :--- | :--- |
| **Entrada de audio** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decodificación nativa a la frecuencia original |
| **Entrada de vídeo** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Extracción automática de la pista de audio |
| **Exportación WAV** | `16-bit PCM` (dither TPDF), `24-bit PCM`, `32-bit IEEE float` | Frecuencia original exacta; metadatos de bucle `smpl` + `LIST/INFO` |

Compatibilidad de etiquetas de bucle: Godot (`AudioStreamWAV` detectar desde WAV), FMOD, Wwise, RPG Maker y PCM sin comprimir en Unity; para `SoundWave` básico en Unreal Engine y clips comprimidos de Unity utiliza el modo dividido **Intro + Bucle (2 archivos)**.

## Descargar

Los binarios precompilados para **Windows / macOS / Linux** están publicados en [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases):

- **Windows 10/11 (x64 portátil):** `SeamForge.exe` (`8.83 MB`) o `SeamForge-portable.zip` (`3.74 MB`) — sin instalador, utiliza el WebView2 integrado.
- **macOS y Linux:** `.dmg` / `.app.tar.gz` (macOS) y `.AppImage` / `.deb` / `.tar.gz` (Linux). Notas de plataforma: [CROSS_PLATFORM.md](CROSS_PLATFORM.md).

## Atajos de teclado

| Atajo | Acción |
| :--- | :--- |
| `Space` | Reproducir / Pausar (funciona globalmente desde cualquier control) |
| `S` | Audicionar empalme (salta 2.5 s antes del final del bucle) |
| `M` | Silenciar / Activar audio de monitorización |
| `1–8` | Cambiar entre los candidatos de bucle |
| `Ctrl+O` (`Cmd+O`) | Abrir archivo de audio o vídeo |
| `Ctrl+S` (`Cmd+S`) | Exportar WAV continuo |
| `?` | Abrir / cerrar el diálogo de atajos |
| Arrastrar sobre la onda | Seleccionar una nueva región de bucle (clic simple mueve el cursor) |
| `Rueda del ratón` / `+` `-` `0` `Z` | Acercar / alejar la onda, restablecer zoom (`0`) o ajustar al bucle (`Z`) |
| `Shift + rueda` | Desplazar horizontalmente con zoom activo |

Todos los atajos también pueden consultarse en la aplicación mediante el botón de teclado de la barra superior o pulsando `?`.

## Compilar desde el código fuente

Requisitos: **Node.js 22+** y **Rust 1.90+** (en Windows 10/11: toolchain MSVC y **WebView2** integrado; para macOS y Linux consulta [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).

```powershell
# Instalar dependencias del frontend
npm install

# Ejecutar en modo desarrollo
npm run tauri:dev

# Ejecutar verificación completa (TypeScript, Vitest, tests del workspace Cargo, build del frontend)
npm run check

# Ejecutar verificación E2E multigenre de DSP y exportación WAV
cargo test -p seamforge_e2e --release --features live-seamforge

# Compilar EXE portátil independiente y archivo ZIP (release/SeamForge-portable.zip)
npm run dist:portable
```

Consulta [CONTRIBUTING.md](../CONTRIBUTING.md) para contribuir, [COMPARISON.md](COMPARISON.md) para la comparativa con REAPER, Audacity y PyMusicLooper, y [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md) para la documentación técnica de DSP.

## Licencia

Creado por **Aviello Studio**. Distribuido bajo la **[Licencia MIT](../LICENSE)**. Las licencias de terceros están documentadas en [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).
