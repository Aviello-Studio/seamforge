<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Estudio de escritorio de precisión para bucles musicales sin cortes** · *por **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.3-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **Español** · [Deutsch](README.de.md)

DSP multihilo en Rust · Etiquetas WAV de bucle e Intro+Bucle · Windows, macOS y Linux · EXE portátil de 8.34 MB

<br/>

![Interfaz de SeamForge Studio](preview-studio.png)

</div>

---

## Descripción general

**SeamForge v0.8** localiza automáticamente puntos de bucle musicalmente coherentes en pistas rítmicas, vocales, orquestales y ambientales, alinea la fase estéreo en el empalme, muestra el cruce en un osciloscopio en tiempo real y exporta archivos WAV limpios a la frecuencia de muestreo original — 100 % sin conexión, sin DLL externas y con 6 idiomas integrados.

Construido con **Tauri v2 + Rust** (aprovechando el WebView2/WebKit del sistema operativo en lugar de empaquetar Chromium), el ejecutable portátil de Windows pesa **8.34 MB** (`3.49 MB` en ZIP) y ejecuta un flujo STFT multihilo en Rust con `hop = 512` (`11.6 ms` a 44.1 kHz).

<div align="center">

![Comparativa de tamaño y rendimiento DSP de SeamForge v0.8](comparison-chart.svg)

</div>

---

## Comparativa

| Característica | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack y tamaño** | Tauri v2 + Rust (`8.34 MB` EXE único, `3.49 MB` ZIP; WebView2 del SO; macOS y Linux; MIT) | DAW nativo en C++ (`~70 MB` instalado; licencia comercial: `$60` reducida / `$225` comercial) | CLI en Python / TUI opcional (requiere Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` instalado; GPL) |
| **Motor DSP** | Rust multihilo (`rustfft` + `rayon`), paso de `11.6 ms` (`hop=512`), modos Auto / Ritmo / Vocal / Ambiente | Motor DAW multipista completo (FX, ReaScript, JSFX; edición manual de bucles) | Análisis musical de bucles y ataques en Python (`librosa` / SciPy) | Editor de audio general (búsqueda manual de bucles) |
| **Búsqueda automática de bucles** | Hasta 8 candidatos compactos (puntuación global + protección vocal + compases `2/4`–`12/8`, tempo libre y sin ritmo) | Corte manual de ondas y bucles con línea de tiempo DAW, marcadores, regiones y ajuste a cuadrícula | Sólida detección automática de bucles musicales | Selección manual (sin ranking por matriz de recurrencia) |
| **Osciloscopio de empalme** | Gráfico de empalme en vivo con zonas etiquetadas, curvas de crossfade y ajuste fino plegable (±1/±10 ms, hasta `1200 ms`) | Línea de tiempo multipista con curvas de crossfade editables (sin superposición de empalme en vivo) | Flujo en terminal / CLI (sin editor visual de osciloscopio) | Línea de tiempo de onda (sin superposición de fase en vivo) |
| **Extracción directa de vídeo** | Nativa con `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + `ffmpeg` opcional | Decodificación de vídeo/audio mediante FFmpeg / VLC / backends del sistema | CLI orientado a audio (depende de decodificadores externos) | Requiere biblioteca FFmpeg opcional para la mayoría de vídeos |
| **Reproducción y exportación** | WASAPI / CoreAudio / ALSA sin pausas (`cpal`), WAV `16/24/32-bit float` + etiquetas `smpl`+`ICMT` (`LOOPSTART`) + `Intro + Bucle` separado | Reproducción DAW multipista completa y exportación multiformato (WAV/FLAC/MP3/OGG + marcadores cue/región) | Previsualización y exportación vía bibliotecas Python | Edición multipista y exportación completa |
| **Idiomas de interfaz** | 6 integrados (`EN`, `RU`, `ZH`, `JA`, `ES`, `DE`) | Inglés + paquetes de idioma de la comunidad | CLI en inglés | Interfaz de escritorio multilingüe |

---

## Flujo de análisis DSP

```mermaid
flowchart LR
  A["Archivo Audio / Vídeo"] --> B["Decodificación Symphonia + WMF"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma 12 bandas + Flujo"]
  D --> E["BPM fraccional + Ellis DP"]
  E --> F["Matriz de recurrencia"]
  F --> G["Alineación fase estéreo (±25 ms)"]
  G --> H["Top 8 candidatos + Inspector"]
  H --> I["Exportación WAV 16/24/32-bit"]
```

---

## Características principales

- **Decodificación nativa sin remuestreo (`symphonia` + Windows Media Foundation)**
  - Decodifica audio y extrae pistas de audio directamente desde contenedores de vídeo a su frecuencia de muestreo original — sin binarios de FFmpeg.
- **DSP musical multihilo en Rust (`rustfft` + `rayon`)**
  - STFT de alta resolución (`hop = 512`, `11.6 ms` a 44.1 kHz) con protección frente a silencios y `NaN`.
  - Chroma logarítmico de 12 bandas, flujo espectral, centroide, energía RMS y balance tímbrico.
  - Estimación fraccional de BPM + seguimiento de pulsos por programación dinámica Ellis (2007) sin deriva en pistas largas.
  - Detección de compás (`3/4`, `4/4`) y matriz de recurrencia con refuerzo diagonal de frases repetidas.
  - Ajuste conjunto de límites (`±25 ms`) con alineación de fase estéreo que preserva la duración exacta de la frase musical.
  - Hasta 8 candidatos ordenados con desglose de Armonía, Frase, Ritmo y Fase.
- **Editor de onda interactivo e Inspector de empalme**
  - Forma de onda Canvas High-DPI con zoom por rueda, desplazamiento horizontal, regla de tiempo y cuadrícula de pulsos.
  - Osciloscopio en tiempo real que superpone el final del bucle, el inicio y el empalme resultante.
  - Ajuste fino de límites (`±1 ms`, `±10 ms`), acoplamiento a cruce por cero, curva de crossfade seleccionable (**Constant-Gain** o **Equal-Power**) y recorte previo al análisis.
- **Reproductor nativo WASAPI sin cortes (`cpal`)**
  - Hilo de audio dedicado en tiempo real con bucle continuo y suavizado anticlic de 4 ms.
  - Escucha rápida del empalme (`S` salta 2.5 s antes del final del bucle), volumen de monitoreo suave y Silencio (`M`).
- **Exportación WAV de estudio (`hound`)**
  - **16-bit PCM** (con tramado TPDF determinista), **24-bit PCM** y **32-bit IEEE float** a la frecuencia de muestreo original exacta.
- **6 idiomas integrados**
  - Cambio instantáneo entre English, Русский, 简体中文, 日本語, Español y Deutsch.

---

## Formatos compatibles

| Categoría | Formatos | Notas |
| :--- | :--- | :--- |
| **Entrada de audio** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decodificación nativa a frecuencia original con `symphonia` + WMF |
| **Entrada de vídeo** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Extracción directa de la pista de audio — sin FFmpeg |
| **Exportación WAV** | `16-bit PCM` (dither TPDF), `24-bit PCM`, `32-bit IEEE float` | Frecuencia de muestreo original exacta mediante `hound` |

---

## Descarga (Portátil)

Compilación portátil lista para Windows 10/11 (x64) — sin instalador, sin DLL adicionales y sin entornos externos:

1. Abre **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**.
2. Descarga `SeamForge-portable.zip` (`3.49 MB`) y extráelo en cualquier carpeta.
3. Ejecuta `SeamForge.exe` (ejecutable autónomo de `8.34 MB`).

---

## Atajos de teclado

| Atajo | Acción |
| :--- | :--- |
| `Space` | Reproducir / Pausar |
| `S` | Audicionar empalme (salta 2.5 s antes del final del bucle) |
| `M` | Silenciar / Activar audio de monitoreo |
| `1–8` | Cambiar entre los candidatos de bucle encontrados |
| `Ctrl+O` | Abrir archivo de audio o vídeo |
| `Ctrl+S` | Exportar WAV sin cortes |
| `Rueda del ratón` | Acercar / alejar la forma de onda |
| `Shift + rueda` | Desplazamiento horizontal con zoom |

---

## Estructura del proyecto

```text
src-tauri/src/
├── audio_io.rs   # Decodificación Symphonia + Opus + Windows Media Foundation, recorte, picos y exportación WAV
├── dsp/          # Motor MIR modular: características, ritmo/compás, búsqueda de candidatos y empalme
├── playback.rs   # Hilo WASAPI dedicado (cpal), bucle sin cortes, ganancia suave, anticlic
├── error.rs      # Errores tipados de la aplicación
├── lib.rs        # Comandos IPC de Tauri v2, cancelación de análisis y cierre seguro
└── main.rs       # Punto de entrada de escritorio en Windows

src/
├── api/          # Puente IPC tipado con Tauri y diálogos nativos del sistema
├── components/   # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar
└── lib/          # i18n en 6 idiomas, utilidades de formato y pruebas unitarias
```

---

## Compilar desde el código fuente

Requisitos: **Windows 10/11**, **Node.js 20+**, **Rust 1.90+ (MSVC)** y **WebView2** (incluido en Windows 10/11).

```powershell
# Instalar dependencias del frontend
npm install

# Ejecutar en modo desarrollo
npm run tauri:dev

# Verificación completa: TypeScript, Vitest, pruebas de Cargo y build del frontend
npm run check

# Compilar EXE portátil autónomo y archivo ZIP (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## Licencia

Creado por **Aviello Studio**. Distribuido bajo la **[Licencia MIT](../LICENSE)**.  
Las licencias y atribuciones de bibliotecas de código abierto de terceros (incluido el aviso MPL-2.0 de `symphonia`) se encuentran en [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).
