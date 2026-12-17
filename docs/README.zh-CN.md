<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**面向无缝音乐循环与双轨 DJ 过渡的离线桌面音频工作室** · *由 **Aviello Studio** 打造*

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · **简体中文** · [日本語](README.ja.md) · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

<br/>

![SeamForge Studio 界面](preview-studio.png)

</div>

---

## 简介

SeamForge 可分析音频或视频文件，自动寻找音乐上自然连贯的循环边界，实现无爆音、无低频突变的平滑衔接，并导出带有游戏引擎循环标记（`smpl` + `LOOPSTART`/`LOOPLENGTH`）的 WAV 文件。所有处理均在本地 100% 离线运行——无上传、无遥测、无云端依赖。

应用基于 **Tauri v2 + Rust** 构建，直接复用系统自带的 WebView2/WebKit 而非捆绑 Chromium，Windows 便携版仅 `8.83 MB`（ZIP 压缩包 `3.74 MB`），同时提供 macOS 与 Linux 版本。关于 DSP 算法细节与许可说明，请参阅 [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md)。

## 主要功能

- **自动循环检测。** 四种曲风模式（**自动**、**节奏**、**人声**、**氛围**），支持奇数拍（`2/4`–`12/8`）、自由速度和无节拍氛围音轨，返回最多 8 个排序候选并提示人声切断风险。
- **整曲无缝循环。** 将整首曲目从尾到头无缝衔接，提供 **Edge wrap**（自动裁剪静音、匹配衔接点、可选 `±2.5%` 微调速度对齐）和 **Reverb tail**（保留 100% 原始长度并将尾音回叠至开头）两种模式。
- **双轨 DJ 过渡（`A → B`）。** 灵感源自 Spotify Mix 的过渡工作区：自动发现出/入点、可拖拽 Cue Out/In 标记、2/4/8/16 小节重叠、Camelot 调性兼容评分、节拍锁定平滑变速、响度匹配，以及 5 种过渡风格（**Fade**、**Rise**、**Blend**、**Filter**、**Echo Out**）。
- **交互式波形与接缝示波器。** 高 DPI 波形编辑器联动实时接缝示波器，支持 `±1 / ±10 ms` 边界微调、过零点吸附、最长 `1200 ms` 线性/平滑淡入淡出及分析前裁剪。
- **无缝播放与游戏就绪 WAV 导出。** 即时接缝试听（按 `S` 跳至循环结束前 2.5 秒），支持原采样率 `16/24/32-bit` WAV 导出：**仅循环**、**前奏 + 循环（单文件含标签）**或**前奏 + 循环（双文件）**。
- **内置 8 种界面语言。** 即时切换 English、Русский、简体中文、日本語、한국어、हिन्दी、Español 和 Deutsch。

## 局限性

- **仅支持 WAV 导出**（`16/24/32-bit`），不支持导出 MP3、FLAC 或 OGG。
- **专注特定场景，非通用 DAW。** 面向无缝循环、整曲循环与双轨过渡，不提供任意多轨时间轴、VST 插件链或 MIDI 编排。
- **导出前请务必试听。** 自动检测最多返回 8 个候选，但按 `S` 试听接缝仍是最终确认标准。
- **视频容器解码**依赖系统编解码器，冷门格式可能需要系统安装 `ffmpeg`。
- **暂不支持批处理或保存工程文件。**

## 支持格式

| 类别 | 格式 | 说明 |
| :--- | :--- | :--- |
| **音频输入** | `WAV`、`FLAC`、`MP3`、`OGG`、`M4A`、`AAC`、`AIFF`（`AIF`）、`Opus`、`WMA` | 按原始采样率原生解码 |
| **视频输入** | `MP4`、`MOV`、`MKV`、`WebM`、`AVI`、`WMV`、`M4V`、`3GP`、`MPEG`（`MPG`） | 自动提取音频轨道 |
| **WAV 导出** | `16-bit PCM`（TPDF 抖动）、`24-bit PCM`、`32-bit IEEE float` | 保持精确原始采样率；写入 `smpl` + `LIST/INFO` 循环元数据 |

循环标签兼容性：支持 Godot（`AudioStreamWAV` Detect From WAV）、FMOD、Wwise、RPG Maker 及 Unity 未压缩 PCM；对于 Unreal Engine 基础 `SoundWave` 与 Unity 压缩音频，请使用拆分 **前奏 + 循环（2 个文件）** 模式。

## 下载

**Windows / macOS / Linux** 预编译版本发布在 [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)：

- **Windows 10/11（x64 便携版）：** `SeamForge.exe`（`8.83 MB`）或 `SeamForge-portable.zip`（`3.74 MB`）——免安装，使用系统内置 WebView2。
- **macOS 与 Linux：** `.dmg` / `.app.tar.gz`（macOS）与 `.AppImage` / `.deb` / `.tar.gz`（Linux）。平台说明见 [CROSS_PLATFORM.md](CROSS_PLATFORM.md)。

## 快捷键

| 快捷键 | 功能 |
| :--- | :--- |
| `Space` | 播放 / 暂停（任意控件下全局生效） |
| `S` | 试听接缝（跳转至循环结束前 2.5 秒） |
| `M` | 静音 / 取消静音监听音频 |
| `1–8` | 在排序后的循环候选间切换 |
| `Ctrl+O`（`Cmd+O`） | 打开音频或视频文件 |
| `Ctrl+S`（`Cmd+S`） | 导出无缝 WAV 文件 |
| `?` | 打开 / 关闭快捷键对话框 |
| 在波形上拖拽 | 选择新的循环区域（单击定位播放头） |
| `鼠标滚轮` / `+` `-` `0` `Z` | 放大 / 缩小波形、重置缩放（`0`）或适配循环（`Z`） |
| `Shift + 滚轮` | 放大状态下横向滚动波形 |

应用内也可点击标题栏键盘图标或按 `?` 查看全部快捷键。

## 从源码构建

环境要求：**Node.js 22+** 与 **Rust 1.90+**（Windows 10/11 需 MSVC 工具链及内置 **WebView2**；macOS 与 Linux 配置见 [CROSS_PLATFORM.md](CROSS_PLATFORM.md)）。

```powershell
# 安装前端依赖
npm install

# 启动开发模式
npm run tauri:dev

# 运行完整验证（TypeScript、Vitest、Cargo 工作区测试、前端构建）
npm run check

# 运行多曲风 DSP 与 WAV 导出端到端测试
cargo test -p seamforge_e2e --release --features live-seamforge

# 构建独立便携 EXE 与 ZIP 归档（release/SeamForge-portable.zip）
npm run dist:portable
```

贡献流程请参阅 [CONTRIBUTING.md](../CONTRIBUTING.md)，与 REAPER、Audacity、PyMusicLooper 的对比请参阅 [COMPARISON.md](COMPARISON.md)，DSP 技术文档请参阅 [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md)。

## 许可证

由 **Aviello Studio** 创建，基于 **[MIT 许可证](../LICENSE)** 开源。第三方组件许可证详见 [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)。
