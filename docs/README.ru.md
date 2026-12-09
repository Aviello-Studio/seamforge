<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**Настольная студия для создания бесшовных музыкальных аудиопетель** · *от **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.4-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

[English](../README.md) · **Русский** · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · [Español](README.es.md) · [Deutsch](README.de.md)

Офлайн многопоточный DSP на Rust · WAV-метки петли (`smpl` / `LOOPSTART`) и экспорт Intro+Loop · Windows, macOS и Linux · Portable EXE 8.37 MB (системный WebView2)

<br/>

![Интерфейс SeamForge Studio](preview-studio.png)

</div>

---

## О проекте

**SeamForge v0.8** автоматически находит музыкально согласованные границы петли в ритмичных, вокальных, оркестровых и эмбиент-треках, выравнивает стереофазу в точке склейки, показывает стык на осциллографе в реальном времени и экспортирует чистый WAV с игровыми метками повтора (`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`) или раздельными файлами `Intro + Loop` в исходной частоте дискретизации — полностью офлайн на **Windows, macOS и Linux** с 6 встроенными языками интерфейса.

Приложение собрано на **Tauri v2 + Rust** и использует системный WebView2/WebKit вместо встроенного Chromium: portable-сборка для Windows весит **8.37 MB** (`3.50 MB` в ZIP-архиве), а многопоточный Rust-конвейер работает с шагом STFT `hop = 512` (`11.6 мс` при 44.1 кГц).

<div align="center">

![SeamForge v0.8 — размер и производительность Rust DSP](comparison-chart.svg)

</div>

---

## Сравнение

| Возможность | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **Стек и размер** | Tauri v2 + Rust (`8.37 MB` EXE, `3.50 MB` ZIP; системный WebView2; macOS и Linux; MIT) | Нативная C++ DAW (`~70 MB` установка; коммерческая лицензия: `$60` льготная / `$225` коммерческая) | Python CLI / опц. TUI (нужен Python + NumPy/SciPy/librosa; MIT) | C++ / wxWidgets (`~120 MB` установка; GPL) |
| **DSP-движок** | Многопоточный Rust (`rustfft` + `rayon`), шаг `11.6 мс` (`hop=512`), режимы Авто / Ритм / Вокал / Эмбиент | Полноценный многодорожечный DAW-движок (FX, ReaScript, JSFX; ручная правка петель) | Анализ музыкальных петель на Python (`librosa` / SciPy) | Универсальный аудиоредактор (ручной поиск стыка) |
| **Автопоиск музыкальных петель** | До 8 компактных кандидатов (общая оценка качества + защита вокала + размеры `2/4`–`12/8`, свободный темп и без ритма) | Ручная нарезка петель на таймлайне с маркерами, регионами и привязкой к сетке | Сильный автоматический поиск музыкальных петель | Ручной выбор (без ранжирования по матрице рекуррентности) |
| **Осциллограф стыка** | Живой график стыка с подписями зон, кривыми кроссфейда и сворачиваемой точной подстройкой (±1/±10 мс, до `1200 мс`) | Многодорожечный таймлайн с кривыми кроссфейда клипов (без живого наложения фаз стыка) | Терминальный CLI-режим (нет визуального редактора стыка) | Временная шкала волны (нет наложения фаз стыка) |
| **Звук напрямую из видео** | Нативно через `symphonia` (`symphonia-opus`) + WMF (Windows) / CoreAudio `afconvert` (macOS) + опц. `ffmpeg` | Декодирование видео/аудио через FFmpeg / VLC / системные бэкенды | Ориентирован на аудио (зависит от внешних декодеров) | Для большинства видеоконтейнеров нужен внешний FFmpeg |
| **Воспроизведение и экспорт** | Gapless WASAPI / CoreAudio / ALSA (`cpal`), WAV `16/24/32-bit float` + метки `smpl`+`ICMT` (`LOOPSTART`) + раздельный `Интро + петля` | Многодорожечное воспроизведение DAW и рендер (WAV/FLAC/MP3/OGG + маркеры cue/регионов) | Предпрослушивание и экспорт через Python-библиотеки | Многодорожечное редактирование и экспорт |
| **Языки интерфейса** | 6 встроенных (`EN`, `RU`, `ZH`, `JA`, `ES`, `DE`) | Английский + языковые пакеты сообщества | Английский CLI | Многоязычный интерфейс |

---

## Конвейер DSP-анализа

```mermaid
flowchart LR
  A["Аудио / Видеофайл"] --> B["Декодирование Symphonia + Opus + WMF / CoreAudio"]
  B --> C["STFT (hop 512, 11.6 мс)"]
  C --> D["Chroma + MFCC + Активность вокала"]
  D --> E["Режим и метр (2/4–12/8, свободный темп, без ритма)"]
  E --> F["Матрица рекуррентности + поиск фраз"]
  F --> G["Подгонка стереофазы + суб-бас и плавность"]
  G --> H["Топ-8 кандидатов + Инспектор стыка"]
  H --> I["Экспорт WAV 16/24/32-bit"]
```

---

## Ключевые возможности

- **Нативное декодирование без ресэмплинга (`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`)**
  - Декодирует аудио (включая Opus в WebM/MKV/OGG) и извлекает звук напрямую из видеоконтейнеров в исходной частоте дискретизации — с опциональным фолбэком на системный `ffmpeg` для редких кодеков.
- **Многожанровый и вокально-чувствительный DSP на Rust (`rustfft` + `rayon`)**
  - 4 режима анализа (**Авто**, **Ритм**, **Вокал**, **Эмбиент**) с автоматическим распознаванием чёткого ритма, свободного темпа и безударного эмбиента.
  - Высокоточный STFT (`hop = 512`, `11.6 мс` при 44.1 кГц): 12-полосная chroma, MFCC-тембр, спектральный флюкс и ускоренный FFT-анализ вокала в полном разрешении для защиты слов от разреза с плавным отображением прогресса.
  - Определение 10 тактовых размеров (`2/4`, `3/4`, `4/4`, `5/4`, `6/8`, `7/8`, `8/4`, `9/8`, `11/8`, `12/8`), дробный BPM и отслеживание долей Ellis DP.
  - Совместное уточнение границ с выравниванием стереофазы и контролем суб-баса и плавности перехода.
  - До 8 ранжированных кандидатов с единой оценкой качества петли и предупреждением **Задевает вокал**, если граница попадает на слово.
- **Интерактивный редактор волны и Инспектор стыка**
  - High-DPI Canvas-волна с масштабированием колесом мыши, панорамированием, линейкой времени и адаптивной сеткой долей.
  - Осциллограф стыка в реальном времени с подписями зон (**Конец петли**, **Начало петли**, **Итог**), живыми кривыми кроссфейда и единым индикатором качества (**Бесшовный** / **Хороший** / **Грубый**).
  - Сворачиваемая панель **Точная настройка** для подгонки границ (`±1 мс`, `±10 мс`), выравнивание по тихой точке без щелчка, **Линейный** и **Плавный** тип склейки с переходом до `1200 мс` и предварительная обрезка исходника.
- **Нативный gapless-плеер (`cpal`)**
  - Выделенный аудиопоток реального времени (WASAPI / CoreAudio / ALSA) с бесшовным зацикливанием и 4 мс анти-клик сглаживанием.
  - Глобальный `Space` для Play/Pause из любого элемента, мгновенная проверка стыка (`S` — за 2.5 с до склейки), плавная громкость и Mute (`M`).
- **Студийный экспорт WAV (`hound`) с игровыми метками петли**
  - **16-bit PCM** (с детерминированным TPDF-дизерингом), **24-bit PCM** и **32-bit IEEE float** в исходной частоте дискретизации.
  - 3 режима экспорта под требования игровых движков:
    - **Только петля**: единый бесшовный WAV с чанками RIFF `smpl` и `LIST/INFO ICMT` (`LOOPSTART`/`LOOPLENGTH`).
    - **Вступление + петля (1 файл с метками)**: чанк `smpl` поддерживается в Godot (`AudioStreamWAV` с `Detect From WAV`), FMOD Core API / Studio 2.04+, Wwise `Sound SFX`/Actor-Mixer и недокументированно для несжатого PCM в Unity; тег `LIST/INFO ICMT` предназначен для скриптов и транскодирования в OGG.
    - **Вступление + петля (2 файла)** (`-intro.wav` + `-loop.wav`): для базового `SoundWave` в Unreal Engine, Wwise Interactive Music, сжатых клипов Unity и OGG-комментариев в RPG Maker.
- **Кроссплатформенная поддержка Windows, macOS и Linux**
  - Нативный вывод звука WASAPI / CoreAudio / ALSA, системный `afconvert` на macOS и автоматические релизные сборки для 3 ОС (подробнее — [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).
- **6 встроенных языков интерфейса**
  - Мгновенное переключение: English, Русский, 简体中文, 日本語, Español и Deutsch.

---

## Поддерживаемые форматы

| Категория | Форматы | Примечание |
| :--- | :--- | :--- |
| **Аудио (вход)** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | Нативное декодирование в исходной частоте через `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` |
| **Видео (вход)** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | Автоматическое извлечение аудиодорожки (опциональный системный `ffmpeg` для экзотических кодеков) |
| **Экспорт WAV** | `16-bit PCM` (TPDF-дизеринг), `24-bit PCM`, `32-bit IEEE float` | Исходная частота (`hound`) + RIFF `smpl` и `LIST/INFO` метки петли |

---

## Скачать

Готовые сборки для **Windows**, **macOS** и **Linux** публикуются в **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**:

- **Windows 10/11 (x64 Portable):** `SeamForge-portable.zip` (`3.50 MB`) или автономный `SeamForge.exe` (`8.37 MB`) — без установщика; использует встроенный в Windows компонент WebView2.
- **macOS и Linux:** `.dmg` / `.app.tar.gz` (macOS) и `.AppImage` / `.deb` / `.tar.gz` (Linux) — подробности в [CROSS_PLATFORM.md](CROSS_PLATFORM.md).

---

## Горячие клавиши

| Клавиша | Действие |
| :--- | :--- |
| `Space` | Воспроизведение / пауза (работает глобально независимо от фокуса) |
| `S` | Прослушать стык (переход за 2.5 с до склейки) |
| `M` | Выключить / включить звук мониторинга |
| `1–8` | Переключение между найденными кандидатами |
| `Ctrl+O` | Открыть аудио- или видеофайл |
| `Ctrl+S` | Экспортировать бесшовный WAV |
| `Колесо мыши` | Масштабирование волновой формы |
| `Shift + колесо` | Горизонтальная прокрутка при увеличении |

---

## Структура проекта

```text
crates/seamforge-core/
└── src/                # Общий pure-Rust MIR DSP-движок, запись WAV/RIFF smpl и типизированные ошибки

src-tauri/src/
├── decode/             # Декодирование Symphonia + Opus, Windows Media Foundation, macOS afconvert и ffmpeg
├── playback/           # Выделенный поток WASAPI / CoreAudio / ALSA (cpal), lock-free состояние, gapless loop
├── platform_decode.rs  # Таймауты дочерних процессов и RAII-удаление временных файлов
├── audio_io.rs         # Реэкспорт аудио-модуля и проверка сквозного декодирования WAV
├── lib.rs              # Tauri v2 IPC-команды, жизненный цикл сессии, отмена анализа, корректное завершение
└── main.rs             # Точка входа настольного приложения

src-wasm/
├── Cargo.toml          # Сборка WebAssembly (wasm-bindgen + seamforge-core с rustfft wasm_simd)
└── src/                # Привязки WASM для Web Worker и экспорт WAV в память поверх seamforge-core

src/
├── api/                # Типизированный мост к Tauri IPC, разбор ошибок и системные диалоги
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar (+ DOM-тесты)
├── lib/
│   ├── i18n/           # Модульные словари 6 локалей (en, ru, zh, ja, es, de) + проверка полноты ключей
│   └── ...             # Хуки сессии и темы, утилиты анализа, Canvas/DOM и unit-тесты
└── styles/             # Модульные CSS-слои (tokens, primitives, workspace, modals)

e2e/
├── src/
│   ├── fixtures/       # Генераторы синтетических мультижанровых треков (ритм, вокал, нечётные метры, эмбиент)
│   └── ...             # Объективные метрики стыка и сквозной E2E-стенд
└── tests/              # Самопроверка стенда и живые E2E-тесты движка и всех режимов экспорта WAV

scripts/
├── package-portable.ps1 # Упаковка portable EXE и ZIP для Windows
└── package-unix.sh      # Сборка пакетов macOS (.dmg / .app.tar.gz) и Linux (.AppImage / .deb / .tar.gz)
```

---

## Сборка из исходников

Требования: **Node.js 22+** и **Rust 1.90+** (на Windows 10/11 — компилятор MSVC и встроенный **WebView2**; инструкции для macOS и Linux — в [CROSS_PLATFORM.md](CROSS_PLATFORM.md)).

```powershell
# Установка зависимостей фронтенда
npm install

# Запуск в режиме разработки
npm run tauri:dev

# Полная проверка: TypeScript, интерактивные DOM + unit-тесты Vitest, Cargo workspace tests и сборка фронтенда
npm run check

# Сквозная E2E-проверка мультижанрового DSP и всех режимов экспорта WAV
cargo test -p seamforge_e2e --release --features live-seamforge

# Сборка автономного EXE и ZIP-архива (release/SeamForge-portable.zip)
npm run dist:portable
```

---

## Лицензия

Создано в **Aviello Studio**. Проект распространяется под лицензией **[MIT](../LICENSE)**.  
Список сторонних open-source библиотек и их лицензий (включая уведомление MPL-2.0 для `symphonia`) находится в [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md).
