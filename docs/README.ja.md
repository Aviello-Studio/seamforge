<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**シームレスな音楽オーディオループを作るための高精度デスクトップスタジオ** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.8.3-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 6](https://img.shields.io/badge/Languages-6-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · **日本語** · [Español](README.es.md) · [Deutsch](README.de.md)

オフライン Rust DSP · ゲーム向け WAV ループタグ & イントロ+ループ書き出し · Windows / macOS / Linux · 8.34 MB ポータブル EXE

<br/>

![SeamForge Studio インターフェース](preview-studio.png)

</div>

---

## 概要

**SeamForge v0.8** は、リズム・ボーカル・オーケストラ・アンビエント音源から音楽的に自然なループ境界を自動検出し、つなぎ目のステレオ位相を精密に整合、リアルタイムのシーム・オシロスコープで視覚化しながら、元のサンプルレートのままクリーンな WAV を書き出せるデスクトップスタジオです。完全オフライン動作、追加 DLL 不要、6 言語 UI を標準搭載しています。

**Tauri v2 + Rust** で構築されており（Chromium を同梱せず OS 標準の WebView2/WebKit を利用）、Windows ポータブル版は **8.34 MB**（ZIP 版は `3.49 MB`）と軽量で、`hop = 512`（44.1 kHz で `11.6 ms`）のマルチスレッド Rust STFT パイプラインで解析を行います。

<div align="center">

![SeamForge v0.8 容量比較および Rust DSP 性能](comparison-chart.svg)

</div>

---

## 機能比較

| 項目 | **SeamForge v0.8** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **構成・サイズ** | Tauri v2 + Rust（`8.34 MB` 単体 EXE、`3.49 MB` ZIP、OS WebView2 利用、macOS / Linux 対応、MIT） | ネイティブ C++ DAW（`約 70 MB` インストール、商用ライセンス `$60` 割引 / `$225` 商用） | Python CLI / 任意 TUI（Python + NumPy/SciPy/librosa が必要、MIT） | C++ / wxWidgets（`約 120 MB` インストール、GPL） |
| **DSP 解析エンジン** | マルチスレッド Rust（`rustfft` + `rayon`）、`11.6 ms` ステップ（`hop=512`）、自動 / リズム / ボーカル / アンビエント対応 | フル機能マルチトラック DAW エンジン（FX・ReaScript・JSFX、ループ編集は手動） | Python による音楽ループ・オンセット解析（`librosa` / SciPy） | 汎用オーディオ編集（ループ点は手動探索） |
| **音楽ループ自動検出** | 最大 8 件のコンパクト候補（単一品質スコア + ボーカル切断防止 + 変拍子 `2/4`–`12/8`・自由テンポ/ビートレス対応） | DAW タイムライン・マーカー・リージョン・グリッド吸着による手動ループ編集 | 高精度な自動音楽ループ検出 | 手動選択（ビート／クロマ再帰行列のランキングなし） |
| **シーム・オシロスコープ** | ゾーン表示付きライブシームグラフ・クロスフェード曲線・折りたたみ式微調整（±1/±10 ms、最大 `1200 ms`） | 編集可能なクロスフェード曲線付きマルチトラック波形（リアルタイム終端/始端重ね合わせなし） | ターミナル CLI 中心（オシロスコープ編集 UI なし） | 波形タイムライン（リアルタイム位相重ね合わせなし） |
| **動画からの直接音声抽出** | `symphonia`（`symphonia-opus` 含む）+ WMF（Windows）/ CoreAudio `afconvert`（macOS）+ 任意 `ffmpeg` | FFmpeg / VLC / OS メディアバックエンド経由の動画・音声デコード | 音声中心の CLI（外部デコーダバックエンド依存） | 多くの動画形式には別途 FFmpeg ライブラリが必要 |
| **再生と書き出し** | ギャップレス WASAPI / CoreAudio / ALSA（`cpal`）、`16/24/32-bit float` WAV + `smpl`+`ICMT`（`LOOPSTART`）タグ + 分割 `イントロ + ループ` | マルチトラック DAW 再生と多形式レンダリング（WAV/FLAC/MP3/OGG + cue/リージョンマーカー） | Python 音声ライブラリ経由で再生・書き出し | マルチトラック編集・各種書き出し |
| **UI 言語** | 6 言語内蔵（`EN`、`RU`、`ZH`、`JA`、`ES`、`DE`） | 英語 + コミュニティ言語パック | 英語 CLI | 多言語デスクトップ UI |

---

## DSP パイプライン

```mermaid
flowchart LR
  A["音声 / 動画ファイル"] --> B["Symphonia + WMF デコード"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["12次元クロマ + オンセットフラックス"]
  D --> E["小数 BPM + Ellis DP ビート追従"]
  E --> F["再帰行列 + 対角フレーズ強調"]
  F --> G["ステレオ位相整合 (±25 ms)"]
  G --> H["上位 8 候補 + シーム・インスペクタ"]
  H --> I["16/24/32-bit WAV 書き出し"]
```

---

## 主な機能

- **リサンプリングなしのネイティブデコード（`symphonia` + Windows Media Foundation）**
  - 音声ファイルはもちろん、動画コンテナからも元のサンプルレートのまま音声トラックを直接抽出。FFmpeg バイナリは不要です。
- **マルチスレッド Rust 音楽 DSP（`rustfft` + `rayon`）**
  - 高解像度 STFT（`hop = 512`、44.1 kHz で `11.6 ms`）と無音・`NaN` 対策。
  - 12 次元対数クロマ、スペクトルフラックス、重心、RMS、音色バランスを抽出。
  - 小数 BPM 推定と Ellis（2007）動的計画法ビート追従により、長尺トラックでもビートグリッドがドリフトしません。
  - 拍子推定（`3/4`・`4/4`）と対角フレーズ強調を備えた再帰行列解析。
  - 音楽フレーズ長を保ちながら、両端を連動して `±25 ms` 範囲でステレオ位相整合。
  - 和声・フレーズ・リズム・位相の個別スコア付きで最大 8 候補を提案。
- **インタラクティブ波形エディタ & シーム・インスペクタ**
  - マウスホイール拡大縮小・水平パン・タイムルーラー・ビートグリッド対応の High-DPI Canvas 波形。
  - ループ終端・始端・合成波形をリアルタイムに重ね合わせるオシロスコープ。
  - `±1 ms` / `±10 ms` 境界微調整、ゼロクロス吸着、クロスフェード曲線切替（**Constant-Gain** / **Equal-Power**）、解析前トリミングに対応。
- **ネイティブ・ギャップレス WASAPI 再生（`cpal`）**
  - 専用リアルタイム音声スレッドによる完全ギャップレスループと 4 ms アンチクリック処理。
  - つなぎ目の即座試聴（`S` キーで終端 2.5 秒前へジャンプ）、滑らかなモニター音量調節、ミュート（`M`）。
- **スタジオ品質 WAV 書き出し（`hound`）**
  - **16-bit PCM**（決定論的 TPDF ディザリング付き）、**24-bit PCM**、**32-bit IEEE float** を元のサンプルレートのまま出力。
- **6 言語の UI を標準搭載**
  - English、Русский、简体中文、日本語、Español、Deutsch をアプリ内で即時切替可能。

---

## 対応フォーマット

| カテゴリ | 対応フォーマット | 備考 |
| :--- | :--- | :--- |
| **音声入力** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | `symphonia` + WMF により原サンプルレートでネイティブデコード |
| **動画入力** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 音声トラックを自動抽出（FFmpeg 不要） |
| **WAV 書き出し** | `16-bit PCM`（TPDF ディザ）, `24-bit PCM`, `32-bit IEEE float` | `hound` により元のサンプルレートを維持して書き出し |

---

## ダウンロード（ポータブル版）

Windows 10/11（x64）向けのポータブル実行ファイル。インストーラー・追加 DLL・外部ランタイム不要です。

1. **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)** を開きます。
2. `SeamForge-portable.zip`（`3.49 MB`）をダウンロードして任意のフォルダに展開します。
3. `SeamForge.exe`（`8.34 MB` 単体実行ファイル）を起動します。

---

## キーボードショートカット

| キー | 動作 |
| :--- | :--- |
| `Space` | 再生 / 一時停止 |
| `S` | シーム試聴（ループ終端の 2.5 秒前へ移動） |
| `M` | モニター音声のミュート切替 |
| `1–8` | 検出されたループ候補を切り替え |
| `Ctrl+O` | 音声または動画ファイルを開く |
| `Ctrl+S` | シームレス WAV を書き出し |
| `マウスホイール` | 波形の拡大・縮小 |
| `Shift + ホイール` | 拡大時の水平スクロール |

---

## プロジェクト構成

```text
src-tauri/src/
├── audio_io.rs   # Symphonia + Opus + Windows Media Foundation デコード、トリム、ピーク生成、WAV 書き出し
├── dsp/          # モジュール化 MIR エンジン：特徴抽出・リズム/拍子・候補探索・継ぎ目精調整
├── playback.rs   # 専用 WASAPI スレッド（cpal）、ギャップレス再生、滑らかな音量制御、アンチクリック
├── error.rs      # 型付きアプリケーションエラー
├── lib.rs        # Tauri v2 IPC コマンド、解析キャンセル、安全な終了処理
└── main.rs       # Windows デスクトップエントリポイント

src/
├── api/          # 型付き Tauri IPC ブリッジと OS ファイルダイアログ
├── components/   # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, TrimModal, TitleBar
└── lib/          # 6言語 i18n、時間・サンプルレート・ファイル名整形ユーティリティとテスト
```

---

## ソースからのビルド

必要な環境：**Windows 10/11**、**Node.js 20+**、**Rust 1.90+（MSVC）**、**WebView2**（Windows 10/11 に標準搭載）。

```powershell
# フロントエンド依存関係のインストール
npm install

# 開発モードで起動
npm run tauri:dev

# 総合チェック（TypeScript、Vitest、Cargo テスト、フロントエンドビルド）
npm run check

# ポータブル単体 EXE と ZIP アーカイブをビルド（release/SeamForge-portable.zip）
npm run dist:portable
```

---

## ライセンス

**Aviello Studio** によって開発され、**[MIT License](../LICENSE)** の下で配布されています。  
サードパーティ製オープンソースライブラリのライセンス情報（`symphonia` の MPL-2.0 通知を含む）は [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) をご覧ください。
