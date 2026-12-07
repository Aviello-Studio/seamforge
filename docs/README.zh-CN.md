<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**专为无缝音乐循环打造的高精度桌面音频工作室** · *由 **Aviello Studio** 打造*

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.3-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · **简体中文** · [日本語](README.ja.md) · [Español](README.es.md) · [Deutsch](README.de.md)

离线多线程 Rust DSP · 游戏引擎 WAV 循环标签与前奏+循环导出 · Windows / macOS / Linux · 8.34 MB 便携版 EXE

<br/>

![SeamForge Studio 界面预览](preview-studio.png)

</div>

---

## 项目简介

**SeamForge v0.8** 能够自动在节奏、人声、管弦乐与氛围音轨中定位音乐结构契合的循环切点，在接缝处自动对齐立体声相位，提供实时接缝示波器叠加视图，并以原始采样率无损导出干净的 WAV 文件——完全离线运行，零外部 DLL 依赖，内置 6 种界面语言。

基于 **Tauri v2 + Rust** 构建（直接调用系统内置 WebView2/WebKit，无需打包 Chromium），Windows 便携版仅 **8.34 MB**（ZIP 压缩包 `3.49 MB`），并以 `hop = 512`（44.1 kHz 下为 `11.6 ms`）运行多线程 Rust STFT 分析管线。

<div align="center">

![SeamForge v0.8 体积对比与 Rust DSP 性能](comparison-chart.svg)

</div>

---

## 工具对比

| 特性 | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **技术栈与体积** | Tauri v2 + Rust（`8.34 MB` 单文件 EXE，`3.49 MB` ZIP；系统 WebView2；macOS / Linux；MIT） | 原生 C++ DAW（约 `70 MB` 安装体积；商业授权：优惠版 `$60` / 商业版 `$225`） | Python CLI / 可选 TUI（需 Python + NumPy/SciPy/librosa；MIT） | C++ / wxWidgets（`~120 MB` 桌面安装包；GPL） |
| **DSP 分析引擎** | 多线程 Rust（`rustfft` + `rayon`），`11.6 ms` 步长（`hop=512`），自动 / 节奏 / 人声 / 氛围多流派引擎 | 完整多轨 DAW 音频引擎（实时效果器、ReaScript、JSFX；手动循环剪辑） | Python 音乐循环与起音分析（`librosa` / SciPy） | 通用音频编辑（需手动寻找循环点） |
| **自动音乐循环查找** | 最多 8 个紧凑排序候选（单一综合质量分 + 人声防切断 + 多拍号 `2/4`–`12/8` 与自由/无节拍支持） | 依托 DAW 时间轴、标记、区域与网格吸附进行手动循环剪辑 | 强大的自动音乐循环查找能力 | 手动选区（无节拍/色度自相似矩阵排名） |
| **可视化接缝示波器** | 带区域标注的实时接缝波形图与交叉淡化曲线 + 可折叠精细调节（±1/±10 ms，最长 `1200 ms`） | 多轨波形时间轴与可编辑交叉淡化曲线（无首尾接缝实时相位叠加） | 终端命令行工作流（无示波器接缝编辑器） | 波形时间轴（无实时接缝相位叠加） |
| **视频直出音频** | 原生 `symphonia`（含 `symphonia-opus`）+ WMF（Windows）/ CoreAudio `afconvert`（macOS）+ 可选 `ffmpeg` | 通过 FFmpeg / VLC / 系统媒体后端解码音视频 | 偏重音频的 CLI（依赖外部解码后端） | 多数视频容器需额外安装 FFmpeg 库 |
| **播放与导出** | 无缝 WASAPI / CoreAudio / ALSA（`cpal`），`16/24/32-bit float` WAV + `smpl`+`ICMT`（`LOOPSTART`）标签 + 拆分 `前奏 + 循环` | 完整多轨 DAW 播放与多格式渲染导出（WAV/FLAC/MP3/OGG + cue/区域标记） | 通过 Python 音频库进行预览与导出 | 完整多轨编辑与多格式导出 |
| **界面语言** | 内置 6 种（`EN`、`RU`、`ZH`、`JA`、`ES`、`DE`） | 英文内置 + 社区语言包 | 英文 CLI | 多语言桌面界面 |

---

## DSP 分析管线

```mermaid
flowchart LR
  A["音频 / 视频文件"] --> B["Symphonia + WMF 原生解码"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["12 维色度 Chroma + 频谱通量"]
  D --> E["小数 BPM + Ellis DP 节拍跟踪"]
  E --> F["自相似矩阵 + 对角乐句增强"]
  F --> G["立体声相位对齐 (±25 ms)"]
  G --> H["Top 8 候选 + 接缝示波器"]
  H --> I["16/24/32-bit WAV 导出"]
```

---

## 核心功能

- **无重采样原生解码（`symphonia` + Windows Media Foundation）**
  - 按原始采样率直接解码音频并提取视频容器中的音轨，无需任何 FFmpeg 二进制文件。
- **多线程 Rust 音乐 DSP 引擎（`rustfft` + `rayon`）**
  - 高精度 STFT（`hop = 512`，44.1 kHz 下为 `11.6 ms`），内置静音与 `NaN` 保护。
  - 12 维对数色度（Chroma）、频谱通量、频谱质心、RMS 能量与音色平衡特征提取。
  - 小数级 BPM 检测 + Ellis（2007）动态规划节拍跟踪，长音轨无节拍漂移。
  - 拍号检测（`3/4`、`4/4`）与对角乐句增强的自相似矩阵。
  - 联合边界微调（`±25 ms`）与立体声相位对齐，严格保持乐句时长不变。
  - 最多生成 8 个排序候选点，提供和声、乐句、节奏与相位分项评分。
- **交互式波形编辑器与实时接缝检查器**
  - High-DPI Canvas 波形视图，支持滚轮缩放、水平拖拽平移、时间标尺与节拍网格。
  - 实时接缝示波器，同屏叠加循环尾部、循环头部与最终交叉淡化波形。
  - 精准微调边界（`±1 ms`、`±10 ms`）、过零点吸附、可选交叉淡化曲线（**Constant-Gain** 或 **Equal-Power**），支持分析前预裁剪。
- **原生无缝 WASAPI 播放器（`cpal`）**
  - 独立实时音频线程，实现无缝循环播放与 4 ms 抗爆音平滑过渡。
  - 一键试听接缝（按 `S` 跳转至循环结束前 2.5 秒）、平滑监听音量调节与静音（`M`）。
- **工作室级 WAV 导出（`hound`）**
  - 支持 **16-bit PCM**（确定性 TPDF 抖动）、**24-bit PCM** 与 **32-bit IEEE float**，完全保留原始采样率。
- **内置 6 种界面语言**
  - 一键切换 English、Русский、简体中文、日本語、Español 与 Deutsch。

---

## 支持格式

| 类别 | 支持格式 | 说明 |
| :--- | :--- | :--- |
| **音频输入** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | 通过 `symphonia` + WMF 按原采样率原生解码 |
| **视频输入** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 自动直接提取音轨，无需 FFmpeg |
| **WAV 导出** | `16-bit PCM`（TPDF 抖动）, `24-bit PCM`, `32-bit IEEE float` | 通过 `hound` 按原始采样率精准导出 |

---

## 下载（便携版）

开箱即用的 Windows 10/11（x64）绿色便携版——免安装、无额外 DLL、无需外部运行时：

1. 前往 **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)** 页面。
2. 下载 `SeamForge-portable.zip`（`3.49 MB`）并解压至任意目录。
3. 直接运行 `SeamForge.exe`（`8.34 MB` 单文件可执行程序）。

---

## 快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停 |
| `S` | 试听接缝（跳转至循环结束前 2.5 秒） |
| `M` | 静音 / 取消监听静音 |
| `1–8` | 切换不同的循环候选点 |
| `Ctrl+O` | 打开音频或视频文件 |
| `Ctrl+S` | 导出无缝 WAV 文件 |
| `鼠标滚轮` | 缩放波形视图 |
| `Shift + 滚轮` | 放大状态下水平滚动波形 |

---

## 项目结构

```text
src-tauri/src/
├── audio_io.rs   # Symphonia + Opus + Windows Media Foundation 解码、裁剪、波形峰值、WAV 导出
├── dsp/          # 模块化 MIR 引擎：特征提取、节奏/拍号、候选搜索、接缝精修
├── playback.rs   # 独立 WASAPI 线程（cpal）、无缝循环、平滑增益、抗爆音过渡
├── error.rs      # 类型化应用错误处理
├── lib.rs        # Tauri v2 IPC 命令、分析取消与优雅退出
└── main.rs       # Windows 桌面端入口

src/
├── api/          # 类型化 Tauri IPC 桥接与系统文件对话框
├── components/   # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar
└── lib/          # 6 语言 i18n、时间/采样率/文件名格式化工具及单元测试
```

---

## 从源码构建

环境要求：**Windows 10/11**、**Node.js 20+**、**Rust 1.90+（MSVC）** 以及 **WebView2**（Windows 10/11 已内置）。

```powershell
# 安装前端依赖
npm install

# 启动开发模式
npm run tauri:dev

# 运行完整验证：TypeScript、Vitest、Cargo 测试与前端构建
npm run check

# 构建单文件便携 EXE 与 ZIP 压缩包（release/SeamForge-portable.zip）
npm run dist:portable
```

---

## 开源协议

由 **Aviello Studio** 开发，基于 **[MIT License](../LICENSE)** 开源。  
第三方开源库及其许可声明（包含 `symphonia` 的 MPL-2.0 声明）请参阅 [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)。
