<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Estudio de escritorio de precisión para bucles musicales sin cortes** · *por **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 8](https://img.shields.io/badge/Languages-8-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · **Español** · [Deutsch](README.de.md)

DSP multihilo en Rust · Etiquetas WAV de bucle e Intro+Bucle · Windows, macOS y Linux · EXE portátil de 8.80 MB

<br/>

![Interfaz de SeamForge Studio](preview-studio.png)

</div>

---

## Descripción general

**SeamForge v0.9.2** localiza automáticamente límites de bucle musicalmente coherentes en archivos de audio y vídeo sobre material rítmico, vocal, orquestal y ambiental, permite crear bucles continuos de pista completa, transiciones DJ de 2 pistas (`A → B`) y mashups completos (`A + B`), alinea la fase estéreo en el punto de corte, muestra el empalme en un osciloscopio en tiempo real y exporta archivos WAV limpios con marcadores de bucle para motores de videojuegos (`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`) o pistas separadas `Intro + Bucle` a la frecuencia de muestreo original exacta — 100 % sin conexión en **Windows, macOS y Linux**, con 8 idiomas de interfaz integrados.

Construido con **Tauri v2 + Rust** (aprovechando el WebView2/WebKit del sistema operativo en lugar de empaquetar Chromium), el ejecutable portátil de Windows pesa **8.80 MB** (`3.71 MB` en ZIP) y ejecuta un flujo STFT multihilo acelerado en Rust con `hop = 512` (`11.6 ms` a 44.1 kHz) que analiza 180 s de audio estéreo en `~273 ms` (`~1685 ms` en un hilo/WASM).

<div align="center">

![Comparativa de tamaño y rendimiento DSP de SeamForge v0.9.2](comparison-chart.svg)

</div>

---

## Comparativa

| Característica | **SeamForge v0.9.2** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Stack y tamaño** | Tauri v2 + Rust (`8.80 MB` EXE único, `3.71 MB` ZIP; WebView2 del SO; macOS y Linux; MIT) | DAW nativo en C++ (`~70 MB` instalado; licencia comercial: `$60` reducida / `$225` comercial) | CLI en Python / TUI opcional (requiere Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` instalado; GPL) |
| **Motor DSP** | Rust multihilo (`rustfft` + `rayon`), paso de `11.6 ms` (`hop=512`), `~273 ms` en 180 s estéreo; modos Auto / Ritmo / Vocal / Ambiente | Motor DAW multipista completo (FX, ReaScript, JSFX; edición manual de bucles) | Análisis musical de bucles y ataques en Python (`librosa` / SciPy) | Editor de audio general (búsqueda manual de bucles) |
| **Búsqueda automática de bucles** | Hasta 8 candidatos compactos (puntuación global + protección vocal + compases `2/4`–`12/8`, tempo libre y sin ritmo) | Corte manual de ondas y bucles con línea de tiempo DAW, marcadores, regiones y ajuste a cuadrícula | Sólida detección automática de bucles musicales | Selección manual (sin ranking por matriz de recurrencia) |
| **Pista completa, transiciones y mashups** | Modos integrados de **Bucle completo** (`Edge wrap` / `Reverb tail`), **Transición DJ (`A → B`)** (tonalidad Camelot, rampa de tempo, 4 estilos) y **Mashup (`A + B`)** (time-stretch/pitch-shift en fase, separación vocal DSP, BS.1770 LUFS) | Arreglo manual en línea de tiempo multipista con EQ y automatización | Enfocado en puntos de bucle de una pista | Edición multipista manual |
| **Osciloscopio de empalme** | Interfaz DAW plana de panel dividido con límites coordinados en azul/ámbar entre onda y osciloscopio, curvas de crossfade y ajuste fino plegable (±1/±10 ms, hasta `1200 ms`) | Línea de tiempo multipista con curvas de crossfade editables (sin superposición de empalme en vivo) | Flujo en terminal / CLI (sin editor visual de osciloscopio) | Línea de tiempo de onda (sin superposición de fase en vivo) |
| **Extracción directa de vídeo** | Nativa con `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + `ffmpeg` opcional | Decodificación de vídeo/audio mediante FFmpeg / VLC / backends del sistema | CLI orientado a audio (depende de decodificadores externos) | Requiere biblioteca FFmpeg opcional para la mayoría de vídeos |
| **Reproducción y exportación** | WASAPI / CoreAudio / ALSA sin pausas (`cpal`), WAV `16/24/32-bit float` + etiquetas `smpl`+`ICMT` (`LOOPSTART`) + `Intro + Bucle` separado | Reproducción DAW multipista completa y exportación multiformato (WAV/FLAC/MP3/OGG + marcadores cue/región) | Previsualización y exportación vía bibliotecas Python | Edición multipista y exportación completa |
| **Idiomas de interfaz** | 8 integrados (`EN`, `RU`, `ZH`, `JA`, `KO`, `HI`, `ES`, `DE`) | Inglés + paquetes de idioma de la comunidad | CLI en inglés | Interfaz de escritorio multilingüe |

---

## Flujo de análisis DSP

```mermaid
flowchart LR
  A["Archivo de Audio / Vídeo"] --> B["Decodificación Symphonia + Opus + WMF / CoreAudio"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma + MFCC + Actividad vocal"]
  D --> E["Régimen y compás (2/4–12/8, rubato, sin pulso)"]
  E --> F["Matriz de recurrencia + búsqueda de frases"]
  F --> G["Alineación de fase estéreo + subgraves y continuidad"]
  G --> H["Top 8 candidatos + Inspector de empalme"]
  H --> I["Exportación WAV 16/24/32-bit"]
```

---

## Características principales

- **Decodificación nativa sin remuestreo (`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`)**
  - Decodifica audio (incluido Opus en WebM/MKV/OGG) y extrae pistas de sonido directamente desde contenedores de vídeo a su frecuencia de muestreo nativa exacta, con respaldo opcional mediante `ffmpeg` del sistema para códecs poco comunes.
- **DSP musical en Rust multigénero y con detección vocal (`rustfft` + `rayon`)**
  - 4 modos de análisis (**Auto**, **Ritmo**, **Vocal**, **Ambiente**) con clasificación automática de pistas métricas, rubato y ambientales sin pulso.
  - STFT de alta resolución (`hop = 512`, `11.6 ms` a 44.1 kHz) que extrae chroma de 12 bandas, timbre MFCC, flujo espectral y análisis vocal de tono/HNR acelerado por FFT para evitar cortes en mitad de palabras, con progreso por etapas en vivo.
  - Detección de 10 compases (`2/4`, `3/4`, `4/4`, `5/4`, `6/8`, `7/8`, `8/4`, `9/8`, `11/8`, `12/8`), estimación fraccional de BPM y seguimiento de pulsos Ellis DP.
  - Ajuste conjunto de bordes con alineación de fase estéreo y comprobación de continuidad en subgraves.
  - Hasta 8 candidatos ordenados con una única puntuación de calidad y aviso **Corta la voz** cuando un punto de corte coincide con una frase cantada.
- **Modo de bucle de pista completa (Full-Track Loop)**
  - Dos modos en Rust puro: **Edge wrap** (recorte automático de silencios, ajuste óptimo de envoltura, crossfade dual-band en fase y ajuste opcional de micro-tempo `±2.5%`) y **Reverb tail** (plegado de la cola al inicio conservando el 100% de la duración original).
- **Modo de transición DJ de 2 pistas (`A → B`)**
  - Descubrimiento automático de puntos de entrada/salida, compatibilidad tonal Camelot, rampa de tempo sincronizada al pulso y 4 estilos (**Bass Swap**, **Smooth**, **Filter Sweep**, **Echo Out**).
- **Modo de mashup completo de 2 pistas (`A + B`)**
  - Análisis sincronizado al pulso de compatibilidad armónica, rítmica y espectral, time-stretching y pitch-shifting con bloqueo de fase en Rust puro, tallado DSP de voz/base con ducking vocal dinámico y nivelación ITU-R BS.1770-4 LUFS con limitador true-peak.
- **Editor de onda interactivo e Inspector de empalme en vivo**
  - Forma de onda Canvas High-DPI con zoom mediante rueda del ratón, desplazamiento horizontal, regla temporal y rejilla de pulsos adaptativa.
  - Osciloscopio del Inspector de empalme con zonas etiquetadas (**Fin del bucle**, **Inicio del bucle**, **Onda unida**), curvas de transición en vivo y un único indicador global de calidad (**Sin cortes** / **Bueno** / **Brusco**).
  - Panel desplegable **Ajuste fino** para desplazar límites (`±1 ms`, `±10 ms`), ajuste sin clics al cruce por cero, curvas de transición **Lineal** y **Suave** de hasta `1200 ms` y recorte del archivo fuente antes del análisis.
- **Reproducción nativa sin pausas (`cpal`)**
  - Hilo de audio dedicado en tiempo real sobre WASAPI / CoreAudio / ALSA con repetición continua y suavizado anticlic de 4 ms.
  - `Space` global para reproducir/pausar desde cualquier control, escucha inmediata del empalme (`S` salta 2.5 s antes del final del bucle), control suave de volumen de monitorización y silencio (`M`).
- **Exportación WAV de estudio (`hound`) con metadatos de bucle para motores de juegos**
  - **16-bit PCM** (dither TPDF determinista), **24-bit PCM** y **32-bit IEEE float** a la frecuencia de muestreo original exacta.
  - 3 modos de exportación adaptados a cada motor:
    - **Solo bucle**: un único WAV continuo con bloques RIFF `smpl` + `LIST/INFO ICMT` (`LOOPSTART`/`LOOPLENGTH`).
    - **Intro + bucle (1 archivo con marcas)**: incrusta puntos de bucle RIFF `smpl` (compatibles con Godot `AudioStreamWAV` usando `Detect From WAV`, FMOD Core API / Studio 2.04+, Wwise `Sound SFX`/Actor-Mixer y PCM sin comprimir no documentado en Unity) además de metadatos `LIST/INFO ICMT` para scripts de build y transcodificación a OGG.
    - **Intro + bucle (2 archivos)** (`-intro.wav` + `-loop.wav`): recomendado para `SoundWave` estándar de Unreal Engine, Wwise Interactive Music, clips comprimidos en Unity y flujos OGG en RPG Maker.
- **Soporte de escritorio multiplataforma (Windows, macOS y Linux)**
  - Salida de audio nativa WASAPI / CoreAudio / ALSA, respaldo CoreAudio `afconvert` en macOS y compilaciones automatizadas de CI y lanzamientos para los 3 sistemas (consulta [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).
- **8 idiomas de interfaz integrados**
  - Cambio instantáneo entre English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español y Deutsch (accesibilidad WCAG 2.2 AA).

---

## Formatos compatibles

| Categoría | Formatos | Notas |
| :--- | :--- | :--- |
| **Entrada de audio** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Decodificación nativa a frecuencia original vía `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` |
| **Entrada de vídeo** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Extracción directa de la pista de audio (con `ffmpeg` del sistema opcional para códecs poco habituales) |
| **Exportación WAV** | `16-bit PCM` (dither TPDF), `24-bit PCM`, `32-bit IEEE float` | Frecuencia original exacta mediante `hound` + metadatos de bucle RIFF `smpl` y `LIST/INFO` |

---

## Descarga

Las compilaciones listas para ejecutar en **Windows**, **macOS** y **Linux** se publican en **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**:

- **Windows 10/11 (x64 portátil):** descarga `SeamForge-portable.zip` (`3.71 MB`) o el ejecutable independiente `SeamForge.exe` (`8.80 MB`) — no requiere instalador y utiliza el entorno WebView2 integrado en Windows.
- **macOS y Linux:** descarga `.dmg` / `.app.tar.gz` (macOS) o `.AppImage` / `.deb` / `.tar.gz` (Linux) — consulta [CROSS_PLATFORM.md](CROSS_PLATFORM.md) para ver notas de cada plataforma e instrucciones de compilación.

---

## Atajos de teclado

| Atajo | Acción |
| :--- | :--- |
| `Space` | Reproducir / Pausar (funciona globalmente desde cualquier control) |
| `S` | Escuchar empalme (salta 2.5 s antes del final del bucle) |
| `M` | Silenciar / activar el audio de monitorización |
| `1–8` | Cambiar entre los candidatos de bucle encontrados |
| `Ctrl+O` (`Cmd+O`) | Abrir archivo de audio o vídeo |
| `Ctrl+S` (`Cmd+S`) | Exportar WAV sin cortes |
| `?` | Abrir / cerrar el diálogo de atajos de teclado |
| Arrastrar en la onda | Seleccionar una nueva región de bucle (un clic mueve el cursor) |
| `Rueda del ratón` / `+` `-` `0` `Z` | Acercar / alejar la forma de onda, restablecer zoom (`0`) o ajustar al bucle (`Z`) |
| `Shift + rueda` | Desplazar horizontalmente la onda con zoom |

---

## Estructura del proyecto

```text
crates/seamforge-core/
└── src/                # Motor MIR DSP compartido en Rust puro, codificador WAV/RIFF smpl y errores tipados

src-tauri/src/
├── decode/             # Decodificación Symphonia + Opus, Windows Media Foundation, macOS afconvert, ffmpeg y protección de subprocesos
├── playback/           # Hilo dedicado WASAPI / CoreAudio / ALSA (cpal), estado sin bloqueos y bucle continuo
├── runtime.rs          # AppState, ranuras de cancelación, seguimiento de decodificación y cierre limpio
├── commands/           # Manejadores IPC ligeros de Tauri v2 (bucle, pista completa, transición y mashup)
├── lib.rs              # Constructor de Tauri, ciclo de ventana y verificación de contrato Rust/TS
└── main.rs             # Punto de entrada de escritorio

src-wasm/
├── Cargo.toml          # Destino WebAssembly (wasm-bindgen + seamforge-core con rustfft wasm_simd)
└── src/                # Enlaces WASM para Web Worker sobre seamforge-core::session

src/
├── api/                # Puente IPC tipado con Tauri, errores estructurados y diálogos nativos
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar (+ pruebas DOM)
├── lib/
│   ├── i18n/           # Catálogos modulares en 8 idiomas (en, ru, zh, ja, ko, hi, es, de) + pruebas de paridad
│   └── ...             # Hooks de sesión/tema, utilidades de análisis, Canvas/DOM y pruebas unitarias
└── styles/             # Capas CSS modulares (tokens, primitives, per-panel, modals)

e2e/
├── src/
│   ├── fixtures/       # Generadores de pistas sintéticas multigénero (electrónica, voz, compases impares, ambiente)
│   └── ...             # Evaluadores objetivos de empalme y arnés de flujo E2E
└── tests/              # Autopruebas y verificación E2E en vivo del motor y todos los modos de exportación WAV

scripts/
├── package-portable.ps1 # Empaquetador de EXE portátil y ZIP para Windows
└── package-unix.sh      # Empaquetador para macOS (.dmg / .app.tar.gz) y Linux (.AppImage / .deb / .tar.gz)
```

---

## Compilar desde el código fuente

Requisitos: **Node.js 22+** y **Rust 1.90+** (en Windows 10/11: toolchain MSVC y **WebView2** preinstalado; para configurar macOS y Linux consulta [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).

```powershell
# Instalar dependencias del frontend
npm install

# Ejecutar en modo desarrollo
npm run tauri:dev

# Verificación completa: TypeScript, suite interactiva DOM + unitaria de Vitest, pruebas Cargo workspace y build del frontend
npm run check

# Verificación E2E en vivo del motor DSP multigénero y exportación WAV
cargo test -p seamforge_e2e --release --features live-seamforge

# Compilar EXE portátil autónomo y archivo ZIP (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## Licencia

Creado por **Aviello Studio**. Distribuido bajo la **[Licencia MIT](../LICENSE)**.  
Las licencias y atribuciones de bibliotecas de código abierto de terceros (incluido el aviso MPL-2.0 de `symphonia`) se detallan en [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).
