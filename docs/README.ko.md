<div align="center">

<img src="app-icon.svg" alt="SeamForge" width="104" height="104" />

# SeamForge

**끊김 없는 음악 루프를 찾고 내보내는 오프라인 데스크톱 스튜디오** · *by **Aviello Studio***

[![CI](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml/badge.svg)](https://github.com/Aviello-Studio/seamforge/actions/workflows/ci.yml)
[![Release](https://img.shields.io/badge/Release-v0.9.2-e59a3c.svg)](https://github.com/Aviello-Studio/seamforge/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-5da3e0.svg)](../LICENSE)

[English](../README.md) · [Русский](README.ru.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja.md) · **한국어** · [हिन्दी](README.hi.md) · [Español](README.es.md) · [Deutsch](README.de.md)

<br/>

![SeamForge Studio 인터페이스](preview-studio.png)

</div>

---

## 무엇을 할 수 있나요?

SeamForge는 오디오 또는 비디오 파일을 분석해 음악적으로 자연스러운 루프 경계(마디 위상, 화성 반복, 보컬 보호)를 찾고, 이음새 지점의 스테레오 위상을 정렬한 뒤, 게임 엔진 루프 마커(`smpl` + `LOOPSTART`/`LOOPLENGTH`)가 담긴 클릭 없는 WAV 루프를 렌더링합니다. 모든 처리는 사용자 PC에서 100% 오프라인으로 실행됩니다 — 업로드, 텔레메트리, 클라우드 의존성이 전혀 없습니다.

**Tauri v2 + Rust** 기반으로 구축되어 Chromium을 번들링하지 않고 OS 내장 WebView2/WebKit 런타임을 사용하며, 순수 Rust로 처음부터 작성한 DSP 엔진을 탑재했습니다(신경망 런타임 없음, 카피레프트 의존성 없음). 알고리즘 설계, 기존 MIR 도구 대비 실패 모드 분석, 라이선스 출처 정책은 **[docs/MIR_ARCHITECTURE.md](MIR_ARCHITECTURE.md)**에 정리되어 있습니다.

## 동작 방식

```mermaid
flowchart LR
  A["오디오 / 비디오 파일"] --> B["원본 샘플레이트로 디코딩"]
  B --> C["STFT 특징 추출 (hop 512)"]
  C --> D["Chroma · MFCC · 보컬 활동"]
  D --> E["리듬 유형 & 박자 (2/4–12/8, 루바토, 무박자)"]
  E --> F["재귀 행렬 탐색 + 프레이즈 후보"]
  F --> G["스테레오 위상 정렬 + 이음새 연속성"]
  G --> H["상위 후보 목록 + 이음새 인스펙터"]
  H --> I["루프 태그 포함 WAV 내보내기"]
```

핵심 설계 포인트:

- **멀티 장르 분석.** 4가지 모드(자동 / 리듬 / 보컬 / 앰비언트)와 자동 유형 분류를 지원하며, 정박자·유연한 루바토·무박자/앰비언트 소재마다 서로 다른 탐색 경로를 사용합니다. 변박(`2/4`–`12/8`)과 소수점 BPM을 기본 지원하며, 180초 스테레오 44.1 kHz 음원의 전체 분석을 멀티스레드 약 273 ms(싱글스레드/WASM 약 1685 ms)에 완료합니다.
- **보컬 절단 방지.** 다단계 SVAD 감지기(서브베이스 면역 사이드 추정 + HNR 피치 + ΔMFCC 궤적 + 자음 마스크)가 가사 단어 중간에서 끊기지 않도록 보호하며, 위험한 후보는 UI에서 **보컬 절단 위험** 경고로 알려줍니다.
- **위상 정합 이음새.** 스테레오 위상 정렬을 동반한 양쪽 경계 공동 미세 조정과, 저역대(<150 Hz)를 일정 이득(constant-gain) 경로로 유지해 저음 튐을 방지하는 듀얼 밴드 등전력(equal-power) 크로스페이드를 제공합니다.
- **전체 트랙 심리스 루프 모드.** 순수 Rust DSP 기반 **Edge wrap**(앞뒤 무음 트리밍, 최적 랩 구간 매칭, 위상 정합 듀얼 밴드 크로스페이드, 선택적 `±2.5%` 미세 템포 스냅)과 **Reverb tail**(원본 길이를 100% 유지하며 잔향을 트랙 시작부에 폴드백) 두 가지 모드를 제공합니다.
- **2트랙 DJ 트랜지션(`A → B`).** 아웃트로/드롭 큐 자동 탐색, Camelot 키 호환성 평가, 비트 동기화 템포 램프, 4가지 DJ 스타일(**Bass Swap**, **Smooth**, **Filter Sweep**, **Echo Out**)을 지원합니다.
- **2트랙 풀 매시업(`A + B`).** 비트 동기화 화성·리듬·스펙트럼 매시업 적합도 분석, 순수 Rust 위상 잠금 타임스트레치/피치시프트, 순수 DSP 보컬/반주 분리 및 다이내믹 보컬 더킹, ITU-R BS.1770-4 LUFS 라우드니스 매칭 및 트루피크 리미터를 탑재했습니다.
- **플랫 분할 화면 스튜디오 UI.** 상단 모드 전환기(**Loop**, **Transition**, **Mashup**) 및 루프 사이드바의 **Section / Full track** 범위 전환, 파형 편집기와 실시간 이음새 오실로스코프의 파랑/호박색 경계 매칭, 컴팩트한 후보 목록, WCAG 2.2 AA 접근성, 8개 내장 UI 언어(`EN`, `RU`, `ZH`, `JA`, `KO`, `HI`, `ES`, `DE`)를 제공합니다.
- **실시간 오디오 엔진.** 락프리 상태 게시, 갭리스 루프 재생, 4 ms 클릭 방지 스무딩, 실시간 콜백 외부 버퍼 회수를 갖춘 전용 `cpal` 출력 스레드로 동작합니다.
- **단계별 디코딩.** `symphonia`(+ Opus) → 플랫폼 디코더(Windows Media Foundation / macOS `afconvert`) → 선택적 시스템 `ffmpeg` 순으로 리샘플링 없이 파일의 원본 샘플레이트 그대로 디코딩합니다.

## 제한 사항

현재 버전에서 미리 알아두면 좋은 범위와 한계입니다:

- **WAV 내보내기 전용** (16/24/32-bit). MP3/FLAC/OGG 인코딩은 지원하지 않습니다.
- **범용 DAW가 아닙니다.** 심리스 루프, 전체 트랙 루프, 2트랙 DJ 트랜지션, 2트랙 매시업에 특화되어 있으며 임의의 멀티트랙 타임라인, VST 플러그인 체인, MIDI 시퀀싱은 제공하지 않습니다.
- **휴리스틱 기반 탐지.** 최대 8개의 정렬된 후보를 제안하므로 내보내기 전 항상 이음새를 직접 들어보는 것을 권장합니다. 극단적인 루바토나 성긴 앰비언트는 비트 그리드 대신 유형 게이팅에 의존합니다.
- **고전 DSP 비트 트래킹 및 분리** (Ellis DP, HPSS, REPET-SIM). 라이선스 단순성, 경량 바이너리, 오프라인 결정론을 위해 신경망 대신 고전 DSP 방식을 의도적으로 채택했습니다.
- **비디오 디코딩**은 플랫폼 코덱에 의존하며, 희귀 컨테이너는 시스템 `ffmpeg`가 필요할 수 있습니다.
- **단일 트랙 및 2트랙 스튜디오 워크플로.** 일괄 처리나 프로젝트 파일 저장 기능은 아직 제공하지 않습니다.
- WebAssembly 엔진(`src-wasm`)은 CI에서 함께 검증되며, 웹 빌드는 이 저장소와 별도로 배포됩니다.

## 지원 포맷

| 구분 | 포맷 | 비고 |
| :--- | :--- | :--- |
| **오디오 입력** | `WAV`, `FLAC`, `MP3`, `OGG`, `M4A`, `AAC`, `AIFF` (`AIF`), `Opus`, `WMA` | 원본 샘플레이트 그대로 네이티브 디코딩 |
| **비디오 입력** | `MP4`, `MOV`, `MKV`, `WebM`, `AVI`, `WMV`, `M4V`, `3GP`, `MPEG` (`MPG`) | 오디오 트랙 자동 추출 |
| **WAV 내보내기** | `16-bit PCM` (TPDF 디더링), `24-bit PCM`, `32-bit IEEE float` | 정확한 원본 샘플레이트 유지, `smpl` + `LIST/INFO` 루프 메타데이터 포함 |

루프 태그 호환성: Godot(`AudioStreamWAV` WAV 자동 감지), FMOD, Wwise, RPG Maker, Unity 비압축 PCM을 지원합니다. Unreal Engine 기본 `SoundWave`와 Unity 압축 클립에는 분할 **인트로 + 루프 (2개 파일)** 모드를 사용하세요.

## 다운로드

**Windows / macOS / Linux**용 사전 빌드 바이너리는 [GitHub Releases](https://github.com/Aviello-Studio/seamforge/releases)에서 다운로드할 수 있습니다. Windows 포터블 빌드는 내장 WebView2 런타임을 사용하는 약 8.8 MB 단일 EXE(`3.71 MB` ZIP) 파일입니다. 플랫폼별 안내: [docs/CROSS_PLATFORM.md](CROSS_PLATFORM.md).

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

## 프로젝트 구조

```text
crates/seamforge-core/
└── src/                # 순수 Rust 데이터 모델, MIR DSP 엔진, WAV/RIFF 루프 태그 인코더, 공용 Session, 타입 오류

src-tauri/src/
├── decode/             # Symphonia + Opus, Windows Media Foundation, macOS afconvert, ffmpeg 및 서브프로세스 보호
├── playback/           # 전용 실시간 오디오 스레드 (cpal), 락프리 상태 동기화, 갭리스 루프
├── runtime.rs          # AppState, 분석 취소 슬롯, 디코드 워커 추적 및 안전한 종료
├── commands/           # 경량 Tauri v2 IPC 커맨드 핸들러 (루프, 전체 트랙, 트랜지션, 매시업)
├── lib.rs              # Tauri 빌더, 창 수명 주기 및 Rust/TS IPC 계약 교차 검증
└── main.rs             # 데스크톱 진입점

src-wasm/
├── Cargo.toml          # WebAssembly 타깃 (wasm-bindgen + rustfft wasm_simd 기반 seamforge-core)
└── src/                # 공용 seamforge-core::session 위 Web Worker WASM 바인딩

src/
├── api/                # 타입 안전 Tauri IPC 브리지, 구조화 오류 파서 및 네이티브 파일 대화상자
├── components/         # WaveformCanvas, SeamInspector, CandidateSidebar, TransportBar, ExportControls, TrimModal, ShortcutsDialog, TitleBar (+ DOM 테스트)
├── lib/
│   ├── i18n/           # 모듈형 8개 언어 사전 (en, ru, zh, ja, ko, hi, es, de) + 키 일치성 테스트
│   └── ...             # 세션, 트랜스포트, 단축키 및 상태 훅, 분석 헬퍼, Canvas/DOM 유틸리티 및 테스트
└── styles/             # 모듈형 CSS 레이어 (tokens, primitives, 패널별 스타일, modals)

e2e/
├── src/
│   ├── fixtures/       # 합성 멀티 장르 오디오 생성기 (일렉트로닉, 보컬, 변박, 앰비언트)
│   └── ...             # 객관적 이음새 평가 지표 및 E2E 워크플로 하네스
└── tests/              # 하네스 자체 테스트, 실엔진 및 전체 모드 WAV 내보내기 검증

scripts/
├── package-portable.ps1 # Windows 포터블 EXE 및 ZIP 패키저
└── package-unix.sh      # macOS (.dmg / .app.tar.gz) 및 Linux (.AppImage / .deb / .tar.gz) 패키저
```

## 소스에서 빌드하기

필수 환경: **Node.js 22+** 및 **Rust 1.90+** (Windows 10/11에서는 MSVC 툴체인과 내장 **WebView2** 필요; macOS 및 Linux 설정은 [docs/CROSS_PLATFORM.md](CROSS_PLATFORM.md) 참고).

```powershell
# 프런트엔드 의존성 설치
npm install

# 개발 모드로 실행
npm run tauri:dev

# 전체 검증 실행: TypeScript, Vitest DOM + 유닛 테스트, Cargo 워크스페이스 테스트, 프런트엔드 빌드
npm run check

# 멀티 장르 DSP 및 WAV 내보내기 실시간 E2E 검증 실행
cargo test -p seamforge_e2e --release --features live-seamforge

# 독립 실행형 포터블 EXE 및 ZIP 아카이브 빌드 (release/SeamForge-portable.zip)
npm run dist:portable
```

기여 절차는 [CONTRIBUTING.md](../CONTRIBUTING.md)에서, REAPER·Audacity·PyMusicLooper와의 비교는 [docs/COMPARISON.md](COMPARISON.md)에서 확인할 수 있습니다.

## 라이선스

**Aviello Studio** 제작. **[MIT 라이선스](../LICENSE)**에 따라 배포됩니다. 서드파티 오픈소스 라이선스는 [THIRD_PARTY_LICENSES.md](../THIRD_PARTY_LICENSES.md)에 명시되어 있습니다.
