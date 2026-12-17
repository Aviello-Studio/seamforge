<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**シームレスな音楽ループと 2 トラック DJ トランジションのためのオフライン・デスクトップスタジオ** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · **日本語** · [한국어](README.ko.md) · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

<br/>

![SeamForge Studio インターフェース](preview-studio.png)

</div>

---

## 概要

SeamForge は音声・動画ファイルを解析して音楽的に自然なループ境界を見つけ、クリック音や低域の不自然な膨らみを抑えて繋ぎ目を整え、ゲームエンジン向けのループタグ（`smpl` + `LOOPSTART`/`LOOPLENGTH`）付き WAV を書き出します。すべての処理はローカルで 100% オフライン実行され、アップロード・テレメトリ・クラウド依存はありません。

**Tauri v2 + Rust** で構築され、Chromium を同梱せず OS 標準の WebView2/WebKit を利用するため、Windows ポータブル版は `8.83 MB`（ZIP 版 `3.74 MB`）と軽量です。macOS・Linux 向けビルドも提供しています。DSP アルゴリズムやライセンス方針の詳細は [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md) にまとめています。

## 主な機能

- **自動ループ検出。** 4 つのジャンルモード（**自動**、**リズム**、**ボーカル**、**アンビエント**）で変拍子（`2/4`–`12/8`）、ルバート、ビートレス音源に対応し、最大 8 件の候補とボーカル切断警告を表示します。
- **フルトラック・シームレスループ。** 楽曲全体を末尾から冒頭へ滑らかに循環させる **Edge wrap**（無音トリミング、繋ぎ目探索、任意の `±2.5%` 微調整テンポスナップ）と **Reverb tail**（元の曲長を 100% 保ったまま残響を冒頭へ重ねる）を搭載。
- **2 トラック DJ トランジション（`A → B`）。** Spotify Mix に着想を得たワークスペース：アウトロ／ドロップのキュー自動検出、ドラッグ可能な Cue Out/In マーカー、2/4/8/16 小節オーバーラップ、Camelot キー相性評価、ビート同期テンポランプ、ラウドネス整合、5 種のスタイル（**Fade**、**Rise**、**Blend**、**Filter**、**Echo Out**）。
- **波形エディタ＆シームオシロスコープ。** 高 DPI 波形とリアルタイム繋ぎ目オシロスコープを連動させ、`±1 / ±10 ms` 境界微調整、ゼロクロス吸着、最大 `1200 ms` のリニア／スムーズ・クロスフェード、解析前のソース・トリミングに対応。
- **ギャップレス再生＆ゲーム向け WAV 書き出し。** `S` キーでループ終了 2.5 秒前から即座に繋ぎ目を試聴でき、原音サンプルレートそのままの `16/24/32-bit` WAV を **ループのみ**、**イントロ + ループ（タグ付き 1 ファイル）**、**イントロ + ループ（2 ファイル分割）** で出力可能。
- **8 言語の UI を内蔵。** English、Русский、简体中文、日本語、한국어、हिन्दी、Español、Deutsch を即座に切り替え可能。

## 制限事項

- **書き出しは WAV のみ**（`16/24/32-bit`）。MP3 / FLAC / OGG での書き出しには非対応です。
- **汎用 DAW ではありません。** ループ作成、フルトラック循環、2 トラック移行に特化しており、自由なマルチトラック・タイムライン、VST チェーン、MIDI シーケンシングは備えていません。
- **書き出し前の試聴を推奨します。** 自動検出は最大 8 候補を提示しますが、`S` キーでの耳による確認が最終判断になります。
- **動画コンテナの読み込み**は OS のコーデックに依存し、特殊な形式ではシステム `ffmpeg` が必要な場合があります。
- **バッチ処理やプロジェクトファイル保存には未対応です。**

## 対応フォーマット

| 種別 | フォーマット | 備考 |
| :--- | :--- | :--- |
| **音声入力** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | 元のサンプルレートでネイティブ読み込み |
| **動画入力** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 音声トラックを自動抽出 |
| **WAV 書き出し** | `16-bit PCM`（TPDF ディザ）, `24-bit PCM`, `32-bit IEEE float` | 原音サンプルレート維持、`smpl` + `LIST/INFO` ループタグ付き |

ループタグ互換性：Godot（`AudioStreamWAV` の WAV 自動検出）、FMOD、Wwise、RPG Maker、Unity 非圧縮 PCM に対応。Unreal Engine の基本 `SoundWave` や Unity の圧縮クリップには分割 **イントロ + ループ（2 ファイル）** モードを使用してください。

## ダウンロード

**Windows / macOS / Linux** 向けのビルド済みバイナリは [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases) で配布しています：

- **Windows 10/11（x64 ポータブル版）：** `SeamForge.exe`（`8.83 MB`）または `SeamForge-portable.zip`（`3.74 MB`）— インストーラー不要、OS 内蔵の WebView2 を使用。
- **macOS / Linux：** `.dmg` / `.app.tar.gz`（macOS）、`.AppImage` / `.deb` / `.tar.gz`（Linux）。プラットフォーム別の案内は [CROSS_PLATFORM.md](CROSS_PLATFORM.md) を参照。

## キーボードショートカット

| ショートカット | 操作 |
| :--- | :--- |
| `Space` | 再生 / 一時停止（どの UI 要素にフォーカスがあっても動作） |
| `S` | 繋ぎ目を試聴（ループ終端の 2.5 秒前へジャンプ） |
| `M` | モニター音声のミュート切替 |
| `1–8` | ループ候補の切り替え |
| `Ctrl+O`（`Cmd+O`） | 音声・動画ファイルを開く |
| `Ctrl+S`（`Cmd+S`） | シームレス WAV を書き出す |
| `?` | ショートカット一覧ダイアログの開閉 |
| 波形上をドラッグ | 新しいループ範囲を選択（クリックで再生位置移動） |
| `マウスホイール` / `+` `-` `0` `Z` | 波形の拡大・縮小、ズーム初期化（`0`）、ループ全体表示（`Z`） |
| `Shift + ホイール` | 拡大時の波形横スクロール |

ショートカット一覧はアプリ上部のキーボードボタン、または `?` キーでも確認できます。

## ソースからビルド

必要な環境：**Node.js 22+** および **Rust 1.90+**（Windows 10/11 では MSVC ツールチェインと標準の **WebView2** が必要。macOS / Linux の手順は [CROSS_PLATFORM.md](CROSS_PLATFORM.md) を参照）。

```powershell
# フロントエンド依存関係のインストール
npm install

# 開発モードで起動
npm run tauri:dev

# 総合チェック（TypeScript、Vitest、Cargo ワークスペーステスト、フロントエンドビルド）
npm run check

# マルチジャンル DSP & WAV 書き出し E2E 検証を実行
cargo test -p seamforge_e2e --release --features live-seamforge

# ポータブル EXE と ZIP アーカイブをビルド（release/SeamForge-portable.zip）
npm run dist:portable
```

コントリビュート手順は [CONTRIBUTING.md](../CONTRIBUTING.md)、REAPER・Audacity・PyMusicLooper との比較は [COMPARISON.md](COMPARISON.md)、DSP の技術資料は [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md) をご覧ください。

## ライセンス

**Aviello Studio** 制作。**[MIT ライセンス](../LICENSE)** の下で配布されています。サードパーティ製ライブラリのライセンスは [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md) に記載しています。
