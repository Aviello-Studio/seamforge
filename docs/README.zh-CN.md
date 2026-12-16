<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**专为无缝音乐循环打造的高精度桌面音频工作室** · *由 **Aviello Studio** 打造*

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 8](https://img.shields.io/badge/Languages-8-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · **简体中文** · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

离线多线程 Rust DSP · 游戏引擎 WAV 循环标签与前奏+循环导出 · Windows / macOS / Linux · 8.80 MB 便携版 EXE

<br/>

![SeamForge Studio 界面预览](preview-studio.png)

</div>

---

## 项目简介

**SeamForge v0.9.2** 可在音频与视频文件的节奏、人声、管弦乐及氛围素材中自动定位音乐结构契合的循环边界，并支持整曲无缝循环、双轨 DJ 过渡（`A → B`）与双轨混音 Mashup（`A + B`）；在切点处对齐立体声相位，提供实时接缝示波器视图，并以原始采样率导出带有游戏引擎循环标记（`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`）的 WAV 文件或拆分的 `前奏 + 循环` 音轨——在 **Windows、macOS 与 Linux** 上完全离线运行，内置 8 种界面语言。

基于 **Tauri v2 + Rust** 构建（直接调用系统内置 WebView2/WebKit，无需打包 Chromium），Windows 便携版仅 **8.80 MB**（ZIP 压缩包 `3.71 MB`），并以 `hop = 512`（44.1 kHz 下为 `11.6 ms`）运行加速的多线程 Rust STFT 分析管线（180 秒 44.1 kHz 立体声音频多线程约 `273 ms`，单线程/WASM 约 `1685 ms`）。

<div align="center">

![SeamForge v0.9.2 体积对比与 Rust DSP 性能](comparison-chart.svg)

</div>

---

## 工具对比

| 特性 | **SeamForge v0.9.2** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **技术栈与体积** | Tauri v2 + Rust（`8.80 MB` 单文件 EXE，`3.71 MB` ZIP；系统 WebView2；macOS / Linux；MIT） | 原生 C++ DAW（约 `70 MB` 安装体积；商业授权：优惠版 `$60` / 商业版 `$225`） | Python CLI / 可选 TUI（需 Python + NumPy/SciPy/librosa；MIT） | C++ / wxWidgets（`~120 MB` 桌面安装包；GPL） |
| **DSP 分析引擎** | 多线程 Rust（`rustfft` + `rayon`），`11.6 ms` 步长（`hop=512`），180 秒立体声约 `273 ms`，自动 / 节奏 / 人声 / 氛围多流派引擎 | 完整多轨 DAW 音频引擎（实时效果器、ReaScript、JSFX；手动循环剪辑） | Python 音乐循环与起音分析（`librosa` / SciPy） | 通用音频编辑（需手动寻找循环点） |
| **自动音乐循环查找** | 最多 8 个紧凑排序候选（单一综合质量分 + 人声防切断 + 多拍号 `2/4`–`12/8` 与自由/无节拍支持） | 依托 DAW 时间轴、标记、区域与网格吸附进行手动循环剪辑 | 强大的自动音乐循环查找能力 | 手动选区（无节拍/色度自相似矩阵排名） |
| **整曲循环、DJ 过渡与混音** | 内置 **整曲循环**（`Edge wrap` / `Reverb tail`）、双轨 **DJ 过渡（`A → B`）**（Camelot 调性匹配、节拍同步变速、4 种风格）与 **双轨混音（`A + B`）**（相位锁定变速变调、纯 DSP 人声/伴奏雕刻、BS.1770 LUFS） | 通过多轨时间轴、拉伸标记与自动化手动编排 | 专注单曲循环点 | 通过多轨时间轴手动编辑 |
| **可视化接缝示波器** | 扁平分屏 DAW 界面，蓝/琥珀配色同步波形与接缝示波器边界、实时交叉淡化曲线 + 可折叠精细调节（±1/±10 ms，最长 `1200 ms`） | 多轨波形时间轴与可编辑交叉淡化曲线（无首尾接缝实时相位叠加） | 终端命令行工作流（无示波器接缝编辑器） | 波形时间轴（无实时接缝相位叠加） |
| **视频直出音频** | 原生 `symphonia`（含 `symphonia-opus`）+ WMF（Windows）/ CoreAudio `afconvert`（macOS）+ 可选 `ffmpeg` | 通过 FFmpeg / VLC / 系统媒体后端解码音视频 | 偏重音频的 CLI（依赖外部解码后端） | 多数视频容器需额外安装 FFmpeg 库 |
| **播放与导出** | 无缝 WASAPI / CoreAudio / ALSA（`cpal`），`16/24/32-bit float` WAV + `smpl`+`ICMT`（`LOOPSTART`）标签 + 拆分 `前奏 + 循环` | 完整多轨 DAW 播放与多格式渲染导出（WAV/FLAC/MP3/OGG + cue/区域标记） | 通过 Python 音频库进行预览与导出 | 完整多轨编辑与多格式导出 |
| **界面语言** | 内置 8 种（`EN`、`RU`、`ZH`、`JA`、`KO`、`HI`、`ES`、`DE`） | 英文内置 + 社区语言包 | 英文 CLI | 多语言桌面界面 |

---

## DSP 分析管线

```mermaid
flowchart LR
  A["音频 / 视频文件"] --> B["Symphonia + Opus + WMF / CoreAudio 解码"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma + MFCC + 人声活动检测"]
  D --> E["曲风状态与拍号 (2/4–12/8、自由速度、无节拍)"]
  E --> F["自相似矩阵 + 乐句搜索"]
  F --> G["立体声相位对齐 + 超低频与连续性"]
  G --> H["Top 8 候选 + 接缝检查器"]
  H --> I["16/24/32-bit WAV 导出"]
```

---

## 核心功能

- **无重采样原生解码（`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`）**
  - 按原始采样率直接解码音频（含 WebM/MKV/OGG 中的 Opus）并提取视频容器音轨；遇到少见编码时可自动调用系统可选的 `ffmpeg` 回退解码。
- **多流派且保护人声的 Rust 音乐 DSP（`rustfft` + `rayon`）**
  - 4 种分析模式（**自动**、**节奏**、**人声**、**氛围**），自动识别稳定节拍、自由速度（Rubato）与无节拍氛围音轨。
  - 高分辨率 STFT（`hop = 512`，44.1 kHz 下为 `11.6 ms`），提取 12 维色度、MFCC 音色、频谱通量，并通过 FFT 加速的全分辨率人声基频/HNR 分析防止在歌词字词中间切分，同时实时展示各阶段进度。
  - 支持 10 种拍号检测（`2/4`、`3/4`、`4/4`、`5/4`、`6/8`、`7/8`、`8/4`、`9/8`、`11/8`、`12/8`）、小数 BPM 估计与 Ellis DP 节拍跟踪。
  - 首尾边界联合精修，兼顾立体声相位对齐与超低频连续性校验。
  - 最多提供 8 个排序循环候选点，采用直观的单一循环质量评分，并在切点可能截断唱词时显示 **可能切断人声** 提示。
- **整曲无缝循环模式（Full-Track Loop）**
  - 提供两种纯 Rust 模式：**Edge wrap**（自动裁剪首尾静音、优选衔接时长、相位对齐双频段交叉淡化，并支持可选 `±2.5%` 微速吸附）与 **Reverb tail**（将尾音叠回曲首并 100% 保留原始曲长）。
- **双轨 DJ 过渡模式（`A → B`）**
  - 自动发现段落出/入点、Camelot 调性兼容评分、节拍锁定平滑变速，并提供 4 种 DJ 过渡风格（**Bass Swap**、**Smooth**、**Filter Sweep**、**Echo Out**）。
- **双轨完整混音模式（`A + B` Mashup）**
  - 节拍同步的和声/节奏/频谱混搭评分、纯 Rust 相位锁定变速与变调、纯 DSP 人声/伴奏雕刻与动态闪避，以及 ITU-R BS.1770-4 LUFS 响度匹配与真峰值限制。
- **交互式波形编辑器与实时接缝检查器**
  - High-DPI Canvas 波形视图，支持滚轮缩放、水平平移、时间标尺与自适应节拍网格叠加。
  - 带区域标注（**循环结尾**、**循环开头**、**拼接波形**）的实时接缝检查器示波器，同步绘制交叉淡化曲线并显示单一综合品质徽标（**无缝** / **良好** / **较粗糙**）。
  - 可折叠的 **微调** 面板支持毫秒级边界偏移（`±1 ms`、`±10 ms`）、无爆音过零点吸附、最长 `1200 ms` 的 **线性** / **平滑** 过渡曲线，以及分析前的源文件区间裁剪。
- **原生无缝音频播放（`cpal`）**
  - 基于 WASAPI / CoreAudio / ALSA 的独立实时音频线程，提供无缝循环监听与 4 ms 抗爆音平滑处理。
  - 全局 `Space` 播放/暂停（在任意控件焦点下均生效）、一键接缝试听（按 `S` 跳至循环结尾前 2.5 秒）、平滑监听音量调节与静音（`M`）。
- **带游戏引擎循环元数据的工作室级 WAV 导出（`hound`）**
  - 支持 **16-bit PCM**（确定性 TPDF 抖动）、**24-bit PCM** 与 **32-bit IEEE float**，严格保留原始采样率。
  - 针对主流引擎需求提供 3 种导出模式：
    - **仅循环**: 写入 RIFF `smpl` + `LIST/INFO ICMT`（`LOOPSTART`/`LOOPLENGTH`）的单文件无缝 WAV。
    - **前奏 + 循环（单文件含标签）**: 写入 RIFF `smpl` 循环点（支持开启 `Detect From WAV` 的 Godot `AudioStreamWAV`、FMOD Core API / Studio 2.04+、Wwise `Sound SFX`/Actor-Mixer，以及 Unity 未压缩 PCM 的非公开支持），并附带 `LIST/INFO ICMT` 元数据便于构建脚本读取与 OGG 转码。
    - **前奏 + 循环（2 个文件）**（`-intro.wav` + `-loop.wav`）: 推荐用于 Unreal Engine 基础 `SoundWave`、Wwise Interactive Music、Unity 压缩音频片段与 RPG Maker OGG 工作流。
- **跨平台桌面支持（Windows、macOS 与 Linux）**
  - 原生 WASAPI / CoreAudio / ALSA 音频输出、macOS CoreAudio `afconvert` 回退解码，以及覆盖三大系统的自动化 CI 与发行构建（详见 [CROSS_PLATFORM.md](CROSS_PLATFORM.md)）。
- **内置 8 种界面语言**
  - 即时切换 English、Русский、简体中文、日本語、한국어、हिन्दी、Español 与 Deutsch（符合 WCAG 2.2 AA 无障碍标准）。

---

## 支持格式

| 类别 | 支持格式 | 说明 |
| :--- | :--- | :--- |
| **音频输入** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | 通过 `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` 按原采样率原生解码 |
| **视频输入** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 自动直接提取音轨（遇到少见编码时可使用可选的系统 `ffmpeg` 回退） |
| **WAV 导出** | `16-bit PCM`（TPDF 抖动）, `24-bit PCM`, `32-bit IEEE float` | 通过 `hound` 保留原始采样率并写入 RIFF `smpl` 与 `LIST/INFO` 循环元数据 |

---

## 下载

适用于 **Windows**、**macOS** 与 **Linux** 的预编译版本发布在 **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)**：

- **Windows 10/11（x64 便携版）：** 下载 `SeamForge-portable.zip`（`3.71 MB`）或独立单文件 `SeamForge.exe`（`8.80 MB`）——免安装，直接使用 Windows 内置的 WebView2 运行时。
- **macOS 与 Linux：** 下载 `.dmg` / `.app.tar.gz`（macOS）或 `.AppImage` / `.deb` / `.tar.gz`（Linux）——平台运行说明与本地构建指南见 [CROSS_PLATFORM.md](CROSS_PLATFORM.md)。

---

## 快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停（任意控件焦点下全局生效） |
| `S` | 试听接缝（跳转至循环结尾前 2.5 秒） |
| `M` | 静音 / 取消监听静音 |
| `1–8` | 在排序后的循环候选点之间切换 |
| `Ctrl+O`（`Cmd+O`） | 打开音频或视频文件 |
| `Ctrl+S`（`Cmd+S`） | 导出无缝 WAV 文件 |
| `?` | 打开 / 关闭快捷键说明对话框 |
| 在波形上拖动 | 框选新的循环区间（单击定位播放头） |
| `鼠标滚轮` / `+` `-` `0` `Z` | 放大 / 缩小波形视图、重置缩放（`0`）或适配循环区（`Z`） |
| `Shift + 滚轮` | 放大状态下水平滚动波形 |

---

## 项目结构

```text
crates/seamforge-core/
└── src/                # 共享纯 Rust MIR DSP 引擎、WAV/RIFF smpl 编码器与类型化错误定义

src-tauri/src/
├── decode/             # Symphonia + Opus、Windows Media Foundation、macOS afconvert、ffmpeg 与子进程防护
├── playback/           # 独立 WASAPI / CoreAudio / ALSA 音频线程（cpal）、无锁状态同步、无缝循环
├── runtime.rs          # AppState、取消槽、解码任务追踪与优雅退出
├── commands/           # 轻量 Tauri v2 IPC 命令处理器（循环、整曲、过渡与混音）
├── lib.rs              # Tauri 构建器、窗口生命周期与跨文件 Rust/TS 契约校验
└── main.rs             # 桌面端程序入口

src-wasm/
├── Cargo.toml          # WebAssembly 构建目标（wasm-bindgen + seamforge-core / rustfft wasm_simd）
└── src/                # 基于 seamforge-core::session 的 Web Worker WASM 绑定

src/
├── api/                # 类型化 Tauri IPC 桥接、结构化错误解析与系统原生文件对话框
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar（含 DOM 测试）
├── lib/
│   ├── i18n/           # 模块化 8 语言词典（en, ru, zh, ja, ko, hi, es, de）+ 键值一致性测试
│   └── ...             # 会话/主题 Hook、分析辅助函数、Canvas/DOM 工具与单元测试
└── styles/             # 模块化 CSS 分层（tokens, primitives, per-panel, modals）

e2e/
├── src/
│   ├── fixtures/       # 多流派合成测试音源生成器（电子、人声、奇数拍号、氛围）
│   └── ...             # 客观接缝评估指标与端到端测试驱动框架
└── tests/              # 基础设施自检及实时引擎与全部 WAV 导出模式端到端验证

scripts/
├── package-portable.ps1 # Windows 便携版 EXE 与 ZIP 打包脚本
└── package-unix.sh      # macOS（.dmg / .app.tar.gz）与 Linux（.AppImage / .deb / .tar.gz）打包脚本
```

---

## 从源码构建

环境要求：**Node.js 22+** 与 **Rust 1.90+**（Windows 10/11 需 MSVC 工具链及系统内置 **WebView2**；macOS 与 Linux 环境配置请参阅 [CROSS_PLATFORM.md](CROSS_PLATFORM.md)）。

```powershell
# 安装前端依赖
npm install

# 启动开发模式
npm run tauri:dev

# 运行完整验证：TypeScript、Vitest 交互式 DOM 与单元测试、Cargo 工作区测试与前端构建
npm run check

# 运行多流派 DSP 与全模式 WAV 导出实时端到端验证
cargo test -p seamforge_e2e --release --features live-seamforge

# 构建单文件便携 EXE 与 ZIP 压缩包（release/SeamForge-portable.zip）
npm run dist:portable
```

---

## 开源协议

由 **Aviello Studio** 开发，基于 **[MIT License](../LICENSE)** 开源。  
第三方开源库及其许可声明（包含 `symphonia` 的 MPL-2.0 声明）请参阅 [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)。
