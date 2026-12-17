<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**끊김 없는 음악 루프와 2트랙 DJ 트랜지션을 위한 오프라인 데스크톱 스튜디오** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **한국어** · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

<br/>

![SeamForge Studio 인터페이스](preview-studio.png)

</div>

---

## 소개

SeamForge는 오디오 또는 비디오 파일을 분석해 음악적으로 자연스러운 루프 구간을 찾고, 클릭음이나 저음 튐 없이 이음새를 정렬한 뒤, 게임 엔진 루프 마커(`smpl` + `LOOPSTART`/`LOOPLENGTH`)가 포함된 WAV 파일을 내보냅니다. 모든 처리는 사용자 PC에서 100% 오프라인으로 실행됩니다 — 업로드, 텔레메트리, 클라우드 의존성이 없습니다.

**Tauri v2 + Rust** 기반으로 Chromium을 번들링하지 않고 OS 내장 WebView2/WebKit 런타임을 사용하며, Windows 포터블 빌드(`8.83 MB` EXE / `3.74 MB` ZIP)와 함께 macOS·Linux 릴리스를 제공합니다. DSP 알고리즘과 라이선스 정책에 대한 기술 문서는 [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md)에 별도로 정리되어 있습니다.

## 주요 기능

- **자동 루프 탐지.** 4가지 장르 모드(**자동**, **리듬**, **보컬**, **앰비언트**)로 변박(`2/4`–`12/8`), 자유 템포 루바토, 무박자 앰비언트 트랙을 지원하며, 최대 8개의 정렬된 후보와 보컬 절단 위험 경고를 제공합니다.
- **전체 트랙 심리스 루프.** 트랙 끝과 시작을 자연스럽게 잇는 **Edge wrap**(무음 트리밍, 최적 연결 지점 탐색, 선택적 `±2.5%` 미세 템포 스냅) 및 **Reverb tail**(원본 길이를 100% 유지한 채 잔향을 시작부에 폴드백) 모드를 지원합니다.
- **2트랙 DJ 트랜지션(`A → B`).** Spotify Mix에서 영감을 받은 작업 공간: 아웃트로/드롭 큐 자동 탐색, 드래그 가능한 Cue Out/In 마커, 2/4/8/16마디 오버랩, Camelot 키 호환성 평가, 비트 동기화 템포 램프, 라우드니스 매칭, 5가지 스타일(**Fade**, **Rise**, **Blend**, **Filter**, **Echo Out**).
- **대화형 파형 및 이음새 오실로스코프.** 고해상도 파형 편집기와 실시간 이음새 오실로스코프를 연동해 `±1 / ±10 ms` 경계 미세 조정, 제로 크로싱 스냅, 최대 `1200 ms` 선형/부드러운 크로스페이드, 분석 전 원본 트리밍을 지원합니다.
- **갭리스 재생 및 게임용 WAV 내보내기.** `S` 키로 루프 끝 2.5초 전부터 즉시 이음새를 미리 듣고, 원본 샘플레이트 그대로 `16/24/32-bit` WAV를 **루프만**, **인트로 + 루프 (태그 1개 파일)**, **인트로 + 루프 (2개 파일)** 모드로 내보낼 수 있습니다.
- **8개 UI 언어 내장.** English, Русский, 简体中文, 日本語, 한국어, हिन्दी, Español, Deutsch를 즉시 전환할 수 있습니다.

## 제한 사항

- **WAV 내보내기 전용**(`16/24/32-bit`). MP3, FLAC, OGG 내보내기는 지원하지 않습니다.
- **범용 DAW가 아닙니다.** 심리스 루프, 전체 트랙 루프, 2트랙 트랜지션에 집중되어 있으며 임의의 멀티트랙 타임라인, VST 체인, MIDI 시퀀싱은 제공하지 않습니다.
- **내보내기 전 항상 미리듣기를 권장합니다.** 자동 탐색이 최대 8개 후보를 제안하지만 `S` 키로 직접 이음새를 확인하는 것이 최종 검증입니다.
- **비디오 컨테이너**는 시스템 코덱에 의존하며 희귀 포맷은 시스템 `ffmpeg`가 필요할 수 있습니다.
- **일괄 처리 및 프로젝트 파일 저장은 아직 지원하지 않습니다.**

## 지원 포맷

| 구분 | 포맷 | 비고 |
| :--- | :--- | :--- |
| **오디오 입력** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | 원본 샘플레이트 그대로 네이티브 디코딩 |
| **비디오 입력** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 오디오 트랙 자동 추출 |
| **WAV 내보내기** | `16-bit PCM` (TPDF 디더링), `24-bit PCM`, `32-bit IEEE float` | 정확한 원본 샘플레이트 유지, `smpl` + `LIST/INFO` 루프 메타데이터 포함 |

루프 태그 호환성: Godot(`AudioStreamWAV` WAV 자동 감지), FMOD, Wwise, RPG Maker, Unity 비압축 PCM을 지원합니다. Unreal Engine 기본 `SoundWave`와 Unity 압축 클립에는 분할 **인트로 + 루프 (2개 파일)** 모드를 사용하세요.

## 다운로드

**Windows / macOS / Linux**용 사전 빌드 바이너리는 [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)에서 다운로드할 수 있습니다:

- **Windows 10/11 (x64 포터블):** `SeamForge.exe` (`8.83 MB`) 또는 `SeamForge-portable.zip` (`3.74 MB`) — 설치 불필요, OS 내장 WebView2 사용.
- **macOS & Linux:** `.dmg` / `.app.tar.gz` (macOS), `.AppImage` / `.deb` / `.tar.gz` (Linux). 플랫폼별 안내: [CROSS_PLATFORM.md](CROSS_PLATFORM.md).

## 키보드 단축키

| 단축키 | 동작 |
| :--- | :--- |
| `Space` | 재생 / 일시 정지 (어느 컨트롤에 포커스가 있어도 전역 동작) |
| `S` | 이음새 미리듣기 (루프 끝 2.5초 전으로 이동) |
| `M` | 모니터링 오디오 음소거 / 해제 |
| `1–8` | 추천 루프 후보 간 전환 |
| `Ctrl+O` (`Cmd+O`) | 오디오 또는 비디오 파일 열기 |
| `Ctrl+S` (`Cmd+S`) | 끊김 없는 WAV 내보내기 |
| `?` | 키보드 단축키 대화상자 열기 / 닫기 |
| 파형 위 드래그 | 새 루프 구간 선택 (단순 클릭은 재생 위치 이동) |
| `마우스 휠` / `+` `-` `0` `Z` | 파형 확대 / 축소, 줌 초기화(`0`), 루프 맞춤(`Z`) |
| `Shift + 휠` | 확대 상태에서 파형 가로 스크롤 |

모든 단축키는 앱 상단 제목 표시줄의 키보드 버튼을 누르거나 `?` 키를 눌러 언제든 확인할 수 있습니다.

## 소스에서 빌드하기

필수 환경: **Node.js 22+** 및 **Rust 1.90+** (Windows 10/11에서는 MSVC 툴체인과 내장 **WebView2** 필요; macOS 및 Linux 설정은 [CROSS_PLATFORM.md](CROSS_PLATFORM.md) 참고).

```powershell
# 프런트엔드 의존성 설치
npm install

# 개발 모드로 실행
npm run tauri:dev

# 전체 검증 실행 (TypeScript, Vitest, Cargo 워크스페이스 테스트, 프런트엔드 빌드)
npm run check

# 멀티 장르 DSP 및 WAV 내보내기 E2E 검증 실행
cargo test -p seamforge_e2e --release --features live-seamforge

# 독립 실행형 포터블 EXE 및 ZIP 아카이브 빌드 (release/SeamForge-portable.zip)
npm run dist:portable
```

기여 절차는 [CONTRIBUTING.md](../CONTRIBUTING.md), REAPER·Audacity·PyMusicLooper와의 비교는 [COMPARISON.md](COMPARISON.md), DSP 기술 문서는 [MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md)에서 확인할 수 있습니다.

## 라이선스

**Aviello Studio** 제작. **[MIT 라이선스](../LICENSE)**에 따라 배포됩니다. 서드파티 오픈소스 라이선스는 [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)에 명시되어 있습니다.
