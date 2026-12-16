<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**シームレスな音楽オーディオループを作るための高精度デスクトップスタジオ** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)
![Platform: Windows · macOS · Linux](https://img.shields.io/badge/Platform-Windows%20%C2%B7%20macOS%20%C2%B7%20Linux-272b33.svg)
![Stack: Tauri v2 + Rust](https://img.shields.io/badge/Stack-Tauri%20v2%20%2B%20Rust-191c21.svg)
![Languages: 8](https://img.shields.io/badge/Languages-8-4ecb8d.svg)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · **日本語** · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

オフライン Rust DSP · ゲーム向け WAV ループタグ & イントロ+ループ書き出し · Windows / macOS / Linux · 8.80 MB ポータブル EXE

<br/>

![SeamForge Studio インターフェース](preview-studio.png)

</div>

---

## 概要

**SeamForge v0.9.2** は、音声・動画ファイル内のリズム・ボーカル・オーケストラ・アンビエント音源から音楽的に自然なループ境界を自動検出し、フル曲シームレスループ、2 曲 DJ トランジション（`A → B`）、2 曲マッシュアップ（`A + B`）までサポートします。継ぎ目のステレオ位相を精密に整合し、リアルタイムオシロスコープで確認しながら、ゲームエンジン向けループマーカー（`smpl` + `LIST/INFO ICMT` `LOOPSTART`/`LOOPLENGTH`）や `イントロ + ループ` 分割 WAV を元のサンプルレートのまま書き出せるデスクトップスタジオです。**Windows・macOS・Linux** で完全オフライン動作し、8 言語 UI を標準搭載しています。

**Tauri v2 + Rust** で構築されており（Chromium を同梱せず OS 標準の WebView2/WebKit を利用）、Windows ポータブル版は **8.80 MB**（ZIP 版は `3.71 MB`）と軽量で、高速化された `hop = 512`（44.1 kHz で `11.6 ms`）のマルチスレッド Rust STFT パイプラインは 180 秒のステレオ 44.1 kHz 音源を約 `273 ms`（シングルスレッド/WASM で約 `1685 ms`）で解析します。

<div align="center">

![SeamForge v0.9.2 容量比較および Rust DSP 性能](comparison-chart.svg)

</div>

---

## 機能比較

| 項目 | **SeamForge v0.9.2** | REAPER | PyMusicLooper | Audacity |
| :--- | :--- | :--- | :--- | :--- |
| **構成・サイズ** | Tauri v2 + Rust（`8.80 MB` 単体 EXE、`3.71 MB` ZIP、OS WebView2 利用、macOS / Linux 対応、MIT） | ネイティブ C++ DAW（`約 70 MB` インストール、商用ライセンス `$60` 割引 / `$225` 商用） | Python CLI / 任意 TUI（Python + NumPy/SciPy/librosa が必要、MIT） | C++ / wxWidgets（`約 120 MB` インストール、GPL） |
| **DSP 解析エンジン** | マルチスレッド Rust（`rustfft` + `rayon`）、`11.6 ms` ステップ（`hop=512`）、180 秒ステレオ約 `273 ms`、自動 / リズム / ボーカル / アンビエント対応 | フル機能マルチトラック DAW エンジン（FX・ReaScript・JSFX、ループ編集は手動） | Python による音楽ループ・オンセット解析（`librosa` / SciPy） | 汎用オーディオ編集（ループ点は手動探索） |
| **音楽ループ自動検出** | 最大 8 件のコンパクト候補（単一品質スコア + ボーカル切断防止 + 変拍子 `2/4`–`12/8`・自由テンポ/ビートレス対応） | DAW タイムライン・マーカー・リージョン・グリッド吸着による手動ループ編集 | 高精度な自動音楽ループ検出 | 手動選択（ビート／クロマ再帰行列のランキングなし） |
| **フル曲ループ・DJ 遷移・マッシュアップ** | 内蔵 **フル曲ループ**（`Edge wrap` / `Reverb tail`）、2 曲 **DJ トランジション（`A → B`）**（Camelot キー照合・ビート同期テンポランプ・4 スタイル）、**マッシュアップ（`A + B`）**（位相ロック伸縮/ピッチ、純 DSP ボーカル分離、BS.1770 LUFS） | マルチトラック・タイムラインとオートメーションによる手動構成 | 単曲ループ検出に特化 | マルチトラックでの手動編集 |
| **シーム・オシロスコープ** | フラットな分割 DAW UI（波形とシームスコープを青・アンバーで対応付け）、ライブクロスフェード曲線・折りたたみ式微調整（±1/±10 ms、最大 `1200 ms`） | 編集可能なクロスフェード曲線付きマルチトラック波形（リアルタイム終端/始端重ね合わせなし） | ターミナル CLI 中心（オシロスコープ編集 UI なし） | 波形タイムライン（リアルタイム位相重ね合わせなし） |
| **動画からの直接音声抽出** | `symphonia`（`symphonia-opus` 含む）+ WMF（Windows）/ CoreAudio `afconvert`（macOS）+ 任意 `ffmpeg` | FFmpeg / VLC / OS メディアバックエンド経由の動画・音声デコード | 音声中心の CLI（外部デコーダバックエンド依存） | 多くの動画形式には別途 FFmpeg ライブラリが必要 |
| **再生と書き出し** | ギャップレス WASAPI / CoreAudio / ALSA（`cpal`）、`16/24/32-bit float` WAV + `smpl`+`ICMT`（`LOOPSTART`）タグ + 分割 `イントロ + ループ` | マルチトラック DAW 再生と多形式レンダリング（WAV/FLAC/MP3/OGG + cue/リージョンマーカー） | Python 音声ライブラリ経由で再生・書き出し | マルチトラック編集・各種書き出し |
| **UI 言語** | 8 言語内蔵（`EN`、`RU`、`ZH`、`JA`、`KO`、`HI`、`ES`、`DE`） | 英語 + コミュニティ言語パック | 英語 CLI | 多言語デスクトップ UI |

---

## DSP パイプライン

```mermaid
flowchart LR
  A["音声 / 動画ファイル"] --> B["Symphonia + Opus + WMF / CoreAudio デコード"]
  B --> C["STFT (hop 512, 11.6 ms)"]
  C --> D["Chroma + MFCC + ボーカル検出"]
  D --> E["レジーム & 拍子 (2/4–12/8, ルバート, ビートレス)"]
  E --> F["再帰行列 + フレーズ探索"]
  F --> G["ステレオ位相整合 + サブベース & 連続性"]
  G --> H["上位 8 候補 + 継ぎ目インスペクター"]
  H --> I["16/24/32-bit WAV 書き出し"]
```

---

## 主な機能

- **リサンプリングなしのネイティブデコード（`symphonia` + `symphonia-opus` + Windows Media Foundation / CoreAudio `afconvert`）**
  - 音声ファイル（WebM/MKV/OGG 内の Opus を含む）を元のサンプルレートのままデコードし、動画コンテナからも音声トラックを直接抽出します。特殊なコーデックには任意のシステム `ffmpeg` フォールバックも利用できます。
- **マルチジャンル & ボーカル保護対応 Rust 音楽 DSP（`rustfft` + `rayon`）**
  - 4 つの解析モード（**自動**、**リズム**、**ボーカル**、**アンビエント**）を備え、一定テンポ・自由テンポ（ルバート）・ビートレス音源を自動判別します。
  - 高解像度 STFT（`hop = 512`、44.1 kHz で `11.6 ms`）により 12 次元クロマ、MFCC 音色、スペクトルフラックスに加え、歌詞の途中切断を防ぐ FFT 高速ボーカルピッチ／HNR 解析をステージ進捗表示付きで実行します。
  - 10 種類の拍子検出（`2/4`、`3/4`、`4/4`、`5/4`、`6/8`、`7/8`、`8/4`、`9/8`、`11/8`、`12/8`）、小数 BPM 推定、Ellis DP ビートトラッキングを搭載。
  - 両端の連動微調整とステレオ位相整合・サブベース連続性チェックを同時に行います。
  - 単一のループ品質スコアと、歌詞を横切るリスクがある場合の **ボーカル切断** 警告バッジを備えた最大 8 件の候補を提示します。
- **フル曲シームレスループモード（Full-Track Loop）**
  - 2 種類の純 Rust モードを搭載：**Edge wrap**（前後無音トリム、最適なラップ長選定、位相整合デュアルバンド・クロスフェード、任意の `±2.5%` 微小テンポ吸着）と **Reverb tail**（末尾の残響を先頭へ折り返し、元の曲長を 100% 維持）。
- **2 曲 DJ トランジションモード（`A → B`）**
  - アウトロ／ドロップの構造キュー自動検出、Camelot キー相性評価、ビート同期テンポランプ、4 種の DJ スタイル（**Bass Swap**、**Smooth**、**Filter Sweep**、**Echo Out**）に対応。
- **2 曲フルマッシュアップモード（`A + B`）**
  - ビート同期の和声・リズム・スペクトル適合度解析、純 Rust 位相ロック・タイムストレッチ／ピッチシフト、純 DSP ボーカル／伴奏カービングとダイナミック・ダッキング、ITU-R BS.1770-4 LUFS ラウドネス整合とトゥルーピーク・リミッティングを搭載。
- **インタラクティブ波形エディタ & ライブ継ぎ目インスペクター**
  - マウスホイール拡大縮小・水平パン・タイムルーラー・適応型拍グリッドを備えた High-DPI Canvas 波形。
  - ゾーンラベル（**ループ終端**、**ループ先頭**、**結合波**）とライブクロスフェードカーブ、単一の総合品質バッジ（**シームレス** / **良好** / **粗い**）を表示するリアルタイムオシロスコープ。
  - 折りたたみ式の **微調整** パネルによる境界移動（`±1 ms`、`±10 ms`）、クリック音を防ぐゼロクロス吸着、最大 `1200 ms` の **リニア** / **スムーズ** クロスフェードカーブ、解析前のソース範囲トリミングに対応。
- **ネイティブ・ギャップレス再生（`cpal`）**
  - WASAPI / CoreAudio / ALSA の専用リアルタイム音声スレッドによるシームレスループと 4 ms アンチクリック処理。
  - どの操作中でも効くグローバル `Space` 再生／一時停止、継ぎ目試聴（`S` キーで終端 2.5 秒前へジャンプ）、滑らかなモニター音量調節、ミュート（`M`）。
- **ゲームエンジン向けループメタデータ対応 WAV 書き出し（`hound`）**
  - **16-bit PCM**（決定論的 TPDF ディザリング）、**24-bit PCM**、**32-bit IEEE float** を元のサンプルレートのまま出力。
  - エンジンの仕様に合わせた 3 つの書き出しモード：
    - **ループのみ**: RIFF `smpl` + `LIST/INFO ICMT`（`LOOPSTART`/`LOOPLENGTH`）を付与した単一シームレス WAV。
    - **イントロ + ループ（タグ付き 1 ファイル）**: RIFF `smpl` ループ点（Godot `AudioStreamWAV` の `Detect From WAV`、FMOD Core API / Studio 2.04+、Wwise `Sound SFX`/Actor-Mixer、および Unity 非圧縮 PCM の非公開仕様に対応）と、ビルドスクリプトや OGG 変換向けの `LIST/INFO ICMT` メタデータを埋め込みます。
    - **イントロ + ループ（2 ファイル分割）**（`-intro.wav` + `-loop.wav`）: Unreal Engine の標準 `SoundWave`、Wwise Interactive Music、Unity 圧縮クリップ、RPG ツクール系の OGG ワークフローに推奨。
- **クロスプラットフォーム対応（Windows・macOS・Linux）**
  - WASAPI / CoreAudio / ALSA ネイティブ音声出力、macOS 標準 `afconvert` フォールバック、3 OS 自動 CI・リリースビルドに対応（詳細は [CROSS_PLATFORM.md](CROSS_PLATFORM.md)）。
- **8 言語の UI を標準搭載**
  - English、Русский、简体中文、日本語、한국어、हिन्दी、Español、Deutsch をアプリ内で即時切替可能（WCAG 2.2 AA アクセシビリティ対応）。

---

## 対応フォーマット

| カテゴリ | 対応フォーマット | 備考 |
| :--- | :--- | :--- |
| **音声入力** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | `symphonia` + `symphonia-opus` + WMF / macOS `afconvert` により原サンプルレートでデコード |
| **動画入力** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 音声トラックを直接抽出（特殊なコーデックには任意のシステム `ffmpeg` を利用可能） |
| **WAV 書き出し** | `16-bit PCM`（TPDF ディザ）, `24-bit PCM`, `32-bit IEEE float` | `hound` による原サンプルレート出力 + RIFF `smpl` & `LIST/INFO` ループメタデータ |

---

## ダウンロード

**Windows**・**macOS**・**Linux** 向けのビルド済みパッケージは **[GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)** で配布しています：

- **Windows 10/11（x64 ポータブル版）:** `SeamForge-portable.zip`（`3.71 MB`）または単体実行ファイル `SeamForge.exe`（`8.80 MB`）をダウンロード — インストーラー不要で、OS 標準の WebView2 ランタイムを使用します。
- **macOS & Linux:** `.dmg` / `.app.tar.gz`（macOS）または `.AppImage` / `.deb` / `.tar.gz`（Linux）をダウンロード — 各 OS での実行メモやビルド手順は [CROSS_PLATFORM.md](CROSS_PLATFORM.md) を参照してください。

---

## キーボードショートカット

| キー | 動作 |
| :--- | :--- |
| `Space` | 再生 / 一時停止（フォーカス位置を問わずグローバル動作） |
| `S` | 継ぎ目を試聴（ループ終端の 2.5 秒前へ移動） |
| `M` | モニター音声のミュート / 解除 |
| `1–8` | 検出されたループ候補を切り替え |
| `Ctrl+O`（`Cmd+O`） | 音声または動画ファイルを開く |
| `Ctrl+S`（`Cmd+S`） | シームレス WAV を書き出し |
| `?` | ショートカット一覧ダイアログを開く / 閉じる |
| 波形上をドラッグ | 新しいループ範囲を選択（単クリックでシーク） |
| `マウスホイール` / `+` `-` `0` `Z` | 波形の拡大・縮小、ズームリセット（`0`）、ループ範囲フィット（`Z`） |
| `Shift + ホイール` | 拡大時の水平スクロール |

---

## プロジェクト構成

```text
crates/seamforge-core/
└── src/                # 共通 Pure-Rust MIR DSP エンジン、WAV/RIFF smpl エンコーダ & 型付きエラー

src-tauri/src/
├── decode/             # Symphonia + Opus、Windows Media Foundation、macOS afconvert、ffmpeg & サブプロセス保護
├── playback/           # 専用 WASAPI / CoreAudio / ALSA スレッド（cpal）、ロックフリー状態同期、ギャップレス再生
├── runtime.rs          # AppState、解析キャンセル、デコードワーカー管理 & 安全な終了処理
├── commands/           # 薄い Tauri v2 IPC コマンドハンドラ（ループ・フル曲・遷移・マッシュアップ）
├── lib.rs              # Tauri ビルダー、ウィンドウ制御 & クロスファイル Rust/TS 契約検証
└── main.rs             # デスクトップエントリポイント

src-wasm/
├── Cargo.toml          # WebAssembly ターゲット（wasm-bindgen + seamforge-core / rustfft wasm_simd）
└── src/                # seamforge-core::session を用いた Web Worker 用 WASM バインディング

src/
├── api/                # 型付き Tauri IPC ブリッジ、構造化エラー解析 & ネイティブファイルダイアログ
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar（+ DOM テスト）
├── lib/
│   ├── i18n/           # 8言語の分割翻訳カタログ（en, ru, zh, ja, ko, hi, es, de）+ キー整合性テスト
│   └── ...             # セッション/テーマフック、解析ヘルパー、Canvas/DOM ユーティリティ & ユニットテスト
└── styles/             # モジュール分割 CSS レイヤー（tokens, primitives, per-panel, modals）

e2e/
├── src/
│   ├── fixtures/       # マルチジャンル合成音源ジェネレータ（エレクトロニック、ボーカル、変拍子、アンビエント）
│   └── ...             # 客観的シーム評価指標 & E2E テストハーネス
└── tests/              # ハーネス自己検証および実エンジン・全 WAV 書き出しモードのライブ E2E 検証

scripts/
├── package-portable.ps1 # Windows ポータブル EXE & ZIP パッケージ生成スクリプト
└── package-unix.sh      # macOS（.dmg / .app.tar.gz）& Linux（.AppImage / .deb / .tar.gz）パッケージ生成スクリプト
```

---

## ソースからのビルド

必要な環境：**Node.js 22+** および **Rust 1.90+**（Windows 10/11 では MSVC ツールチェーンと標準搭載の **WebView2**。macOS / Linux のセットアップ手順は [CROSS_PLATFORM.md](CROSS_PLATFORM.md) を参照してください）。

```powershell
# フロントエンド依存関係のインストール
npm install

# 開発モードで起動
npm run tauri:dev

# 総合チェック（TypeScript、Vitest インタラクティブ DOM + ユニットテスト、Cargo ワークスペーステスト、フロントエンドビルド）
npm run check

# マルチジャンル DSP・全 WAV 書き出しモードのライブ E2E 検証
cargo test -p seamforge_e2e --release --features live-seamforge

# ポータブル単体 EXE と ZIP アーカイブをビルド（release/SeamForge-portable.zip）
npm run dist:portable
```

---

## ライセンス

**Aviello Studio** によって開発され、**[MIT License](../LICENSE)** の下で配布されています。  
サードパーティ製オープンソースライブラリのライセンス情報（`symphonia` の MPL-2.0 通知を含む）は [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) をご覧ください。
