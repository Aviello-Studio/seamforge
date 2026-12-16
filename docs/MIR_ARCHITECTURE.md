# SeamForge — Pure-Rust MIR & Audio Looping Architecture

## 1. Purpose & MIT Provenance Policy

SeamForge is an MIT-licensed desktop studio for precision musical audio looping built on Tauri v2, Rust (edition 2024, MSRV 1.90), and React 19.

To keep MIT licensing straightforward and run natively without shipping neural runtimes or copyleft libraries, the audio/MIR core is written from scratch in pure Rust under three engineering constraints:

1. **Zero Copied Code:** No source code is copied 1-to-1 or adapted syntactically from external open-source repositories. External MIR projects and academic literature are studied strictly for algorithmic principles, mathematical formulations, and genre-specific failure diagnostics.
2. **Zero Copyleft or Non-Commercial Dependencies:** The DSP engine (`crates/seamforge-core/src/dsp/`) uses only standard Rust (`std`) plus `rustfft` (`6.4`, dual MIT/Apache-2.0) and optional `rayon` (`1.12`, dual MIT/Apache-2.0, gated behind the default `parallel` feature for desktop multi-threading and disabled on single-threaded `wasm32`). No GPL (`aubio`), AGPL (`Essentia`), or CC-BY-NC-SA (`madmom` neural weights) libraries or model weights are linked, bundled, or required.
3. **Own Core Architecture:** Tempo estimation, beat tracking, multi-meter bar-phase inference, feature extraction, candidate discovery, phase alignment, and adaptive seam rendering are implemented natively as SeamForge's own pure-Rust pipeline.

---

## 2. External OSS MIR Analysis Synthesis

### 2.1 Project-by-Project Algorithmic & Failure Matrix

| Project | License | Verified Core Pipeline | Observed Failure Modes |
| :--- | :--- | :--- | :--- |
| **PyMusicLooper** (`arkrow/PyMusicLooper`) | **MIT** | Mono downmix, peak normalization, `top_db=40` trim; A-weighted 128-band Mel (`fmax=8000`) + STFT chroma; `beat_track` $\cup$ `localmax(plp)`; chroma distance $\le 0.0875$ + peak power $\le 0.5\text{ dB}$; `max(lookahead, lookbehind)` 12-beat chroma cosine score. | 1) A-weighting attenuates `<100 Hz` sub-bass by 20–50 dB.<br>2) Chroma-only similarity cuts straight through changing vocal lyrics over repeating chords.<br>3) Single-frame `max(power_db)` is unstable on transients.<br>4) Fixed 12-beat constant-tempo test fails on rubato; beatless audio throws `LoopNotFoundError`.<br>5) No meter or downbeat phase model. |
| **librosa** (`librosa/librosa`) | **ISC** | Mel log-power rectified flux with Böck max-filter vibrato suppression and complex-domain phasor residual; autocorrelation tempogram with log-normal prior at `120 BPM`; Ellis (2007) DP beat tracker; Grosche & Müller (2011) Fourier tempogram PLP; 6-band spectral contrast; L1/quantized/Hann-smoothed CENS chroma; 2D median HPSS; checkerboard SSM novelty. | 1) `120 BPM` prior causes half/double-time octave flips (e.g., 174 BPM DnB $\to$ 87 BPM; 75 BPM phonk $\to$ 150 BPM).<br>2) DP beat tracker assumes global tempo without bar/downbeat or odd-meter (`5/4`, `7/8`) modeling.<br>3) PLP produces un-metered local pulse peaks and drifts on sparse ambient swells. |
| **Essentia** (`MTG/essentia`) | **AGPL-3.0** | 5 diverse ODFs (`complex`, `rms`, `melflux`, `beat_emphasis`, `infogain`); `TempoTapDegara` 6 s autocorrelation + Davies & Plumbley preference + Viterbi + HMM; `TempoTapMaxAgreement` pairwise relative phase-error mutual information gain (`[0, 5.32]`); HPCP chroma with harmonic overtone decay + global tuning estimation. | 1) AGPL-3.0 license is incompatible with MIT distribution.<br>2) Hardcodes 44.1 kHz sample rate in multi-feature tracker.<br>3) `TempoTapMaxAgreement` discards the first `5.0 s`, breaking short clips (`<6 s`).<br>4) Tracks beats without downbeats or odd-meter inference; `RhythmExtractor2013` struggles on rubato. |
| **Infinite Jukebox / forever-jukebox / Remixatron** | **MIT** / **Apache-2.0** | **InfiniteJukebox:** beat-level `overlappingSegments` distance (`1*timbre + 10*pitch + 100*dur` + `pdistance=100` on bar phase), reachability pruning.<br>**forever-jukebox:** Essentia 13-MFCC + 12-HPCP.<br>**Remixatron:** `BeatThis` ONNX downbeats + median `[MFCC(20), Chroma(12)]`, checkerboard novelty, look-ahead `A+1` vs `B+1`, bar-phase lock. | 1) `InfiniteJukebox` single-beat matching ignores vocal/lyric phrase trajectory and breaks on rubato (`durationWeight=100`) and odd meters (`time_signature=4.0`).<br>2) Local replacements depend on AGPL Essentia or `~8–85 MB` `BeatThis` ONNX weights.<br>3) Beatless tracks fail when no periodic beat grid is detected. |
| **madmom** (`CPJKU/madmom`) | **BSD** (code) / **CC BY-NC-SA 4.0** (weights) | Multi-res STFT (`1024, 2048, 4096`) + BLSTM RNN `[beat, downbeat]` activations decoded by `BarStateSpace` + `exponential_transition` Viterbi DBN supporting arbitrary `beats_per_bar`. | 1) Pre-trained RNN weights are non-commercial (`CC BY-NC-SA 4.0`).<br>2) However, the `BarStateSpace` / cyclic Viterbi bar-phase math (Krebs, Böck & Widmer, ISMIR 2015) is pure HMM inference and operates cleanly on handcrafted DSP activations. |
| **aubio** (`aubio/aubio`) | **GPL-3.0** | `hfc`, `specflux`, `kl`/`mkl` (spectral information-gain surprise), `complex`/`phase` ODFs; causal 2-state comb-filter beat tracker. | 1) GPL-3.0 license is incompatible with MIT.<br>2) Causal comb-filter beat tracking lacks lookahead smoothing on tempo drift and has no bar/meter model. |

### 2.2 Genre-by-Genre Failure Root Causes

| Genre / Scenario | Primary Failure Mechanism in Conventional Loopers | SeamForge Mitigation |
| :--- | :--- | :--- |
| **Electronic (EDM, DnB, Phonk, Techno)** | A-weighting hides 30–80 Hz sub-bass; `120 BPM` prior or unconditional `<105 BPM` 2x promotion flips 75 BPM phonk to 150 BPM or 174 BPM DnB to 87 BPM; short `<18 ms` lag windows miss one full 40 Hz cycle (25 ms). | Unweighted `20–120 Hz` sub-bass features (`4096`-pt long window), octave-disambiguated `[40, 220]` BPM comb scoring kick/snare backbeat alternation, $\pm 30\text{ ms}$ low-band NCC WSOLA lag lock + dual-band crossover. |
| **Pop / Vocal / Rap** | Chroma-only matching jumps across different lyrics on identical 4-chord progressions; naive M/S ratios fail on mono tracks (false positives on piano/guitar) and double-tracked wide vocals (false negatives); `<70 ms` crossfades clip breaths/reverb. | Multi-cue SVAD (`300–3400 Hz` sub-bass-immune ratio, vocal flatness, `80–500 Hz` autocorrelation HNR, `ΔMFCC` trajectory + context-gated consonant mask); symmetric pre+post context scoring; vocal/consonant boundary guardrail. |
| **Rock & Metal** | Distorted guitars smear 12-bin chroma; crash/ride cymbal wash saturates linear high-frequency ODFs; live drummers exhibit $\pm 3\text{--}6\text{ BPM}$ micro-drift; `ConstantGain` crossfades flam sharp drum hits. | 2D-median HPSS separating harmonic `H` from percussive `P`; distortion-rolled-off tuning-compensated CENS chroma; KL `ODF_infogain` + `ODF_complex`; adaptive DP penalty + pre-onset backtracking. |
| **Orchestral, Ambient, Acoustic, Classical** | Soft bowed/pad attacks have weak magnitude flux; vibrato triggers false onsets; solo piano/strings trigger naive center-vocal heuristics; `<68 ms` fades chop hall reverb tails. | Complex-domain phase-residual ODF + Böck max-filter vibrato suppression; pitch/motion-gated SVAD (rejecting static polyphonic chords); beatless/rubato SSM + novelty-minima cuts + `150–1200 ms` adaptive equal-power fades. |
| **Rubato / Beatless** | Hard beat-grid trackers hallucinate a `120 BPM` grid or throw errors when no periodic pulse exists. | Mutual-agreement confidence gate (`ODF` pairwise normalized MI + tempogram peak prominence) automatically routing to `ElasticRubato` or `BeatlessContinuous` continuous SSM search. |
| **Odd Meters (`3/4, 5/4, 6/8, 7/8, 11/8`)** | Hardcoded `[4, 3]` meter checks with `4/4` bias force compound/additive grooves into `3/4` or `4/4` and misalign UI barlines. | Pure-DSP cyclic bar-phase Viterbi/DBN over $M \in \{2, 3, 4, 5, 6, 7, 8, 9, 11, 12\}$ with sub-harmonic excess check and complexity penalty, exposing `downbeat_offset` and `meter_confidence`. |

---

## 3. Modularization Summary (`v0.6` `src-tauri/src/dsp.rs` → `dsp/`)

During modularization of the initial monolithic `src-tauri/src/dsp.rs`, each early stage was evaluated and either refined or replaced:

| Initial `dsp.rs` Component | Decision | Rationale |
| :--- | :--- | :--- |
| **3-stage seam alignment** (sub-ms lag lock, pre-boundary quiet-pocket shift, pre-transient fade placement & final-slice `actual_corr`) | **Keep & Refine** | Eliminates 11.6 ms hop quantization and keeps kick attacks punchy; extended from `17.4 ms` / `68 ms` cap to `±30 ms` low-band WSOLA + `10–1200 ms` dual-band adaptive rendering. |
| **`adaptive_onset_envelope`** (local-mean subtraction + p99 normalization) & **unweighted `sub_bass_db`** | **Keep & Refine** | Prevents EDM risers/cymbal crashes from squashing beats and distinguishes drops from buildups; upgraded with centered `4096`-pt long window for `<120 Hz` resolution. |
| **Duration-bucket stratified pooling** | **Keep & Refine** | Prevents long loops from crowding out clean shorter loops; preserved in `candidates.rs` and extended for beatless/short-loop fairness. |
| **Naive M/S + 2x-STFT vocal detector** (`side_buf` full FFT, hardcoded `0.75` mono prior, uncalibrated `0.025` RMS floor) | **Replace** | Wasted STFT CPU on an unconditional second complex FFT on every frame, false-triggered on center piano/synths, missed wide double-tracked vocals, and suffered sub-bass masking. Replaced by a cascaded `300–3400 Hz` biquad pair (`10 MACs/sample`) side estimator + conditional Side FFT only on voiced stereo frames + 3-invariant formant SVAD + consonant/breath mask. |
| **Single `128 BPM` prior + unconditional `<105 BPM` 2x promotion** | **Replace** | Doubled 75 BPM phonk/trap and capped out at 200 BPM. Replaced by 6-ODF committee + `[40, 220]` BPM flat-plateau prior + backbeat/sub-bass alternation octave disambiguation. |
| **`detect_meter_and_downbeat` (`[4, 3]` with `+0.03` 4/4 bias)** | **Replace** | Ignored `2/4, 5/4, 6/8, 7/8, 9/8, 11/8, 12/8` and hid `downbeat_offset`. Replaced by multi-meter bar-phase Viterbi/DBN + exposed `downbeat_offset` & `meter_confidence`. |
| **Rigid `120 BPM` silent fallback + mono non-DC-removed `snap_to_zero_crossing`** | **Replace** | Replaced by `AnalysisRegime` gate + DC-removed preconditioning, strided beatless SSM, and DC-removed stereo-aware zero-crossing snap. |

---

## 4. Six-Stage Pure-Rust Architecture & Module Layout

```
crates/seamforge-core/src/dsp/
├── mod.rs          # Public contracts, backward-compatible API, 6-stage orchestrator
├── types.rs        # Shared DSP wire DTOs and metrics
├── math.rs         # Shared numeric/correlation helpers
├── biquad.rs       # Shared zero-allocation second-order IIR biquad filters
├── features/       # Stage 1: Preconditioning, Multi-res STFT, HPSS, CENS, MFCC+Δ, Contrast, SVAD
├── rhythm/         # Stage 2: 6 ODFs, Octave-aware Tempo, Parallel DP Beats, Regime Gate, Bar-Phase DBN
├── candidates/     # Stage 3–4: Dual-Regime Candidate Discovery, Vocal Guardrail, Symmetric Context Ranking
├── seam/           # Stage 5–6: Sub-Band WSOLA Lag Lock, Dual-Band Adaptive Rendering, Zero-Crossing, SeamMetrics
├── key/            # Musical key detection (Krumhansl/Temperley/Sha'ath profiles) & Camelot wheel scoring
├── stretch/        # Phase-locked STFT time-stretching & pitch-shifting (no external GPL/commercial DSP)
├── loudness/       # ITU-R BS.1770-4 K-weighted integrated LUFS measurement & true-peak limiting
├── full_loop/      # Full-track seamless looping (Edge wrap + micro-tempo snap, Reverb tail foldback)
├── transition/     # 2-track DJ transitions (A -> B): cue discovery, Camelot/tempo ramp, 4 transition styles
├── separation/     # Pure-DSP vocal/backing carving (Center/Side + HPSS + REPET-SIM) & vocal ducking
└── mashup/         # Full 2-track mashups (A + B): beat-sync mashability, harmonic/tempo align, LUFS mixdown
```

### Stage Summary
1. **Stage 1 (`dsp/features/`):**
   - Sanitizes input, performs RMS-preserving ITU-style surround/stereo fold-down (`mono`, `side`), two-stage DC removal (mean subtraction + 15 Hz 1st-order HPF), and computes cascaded vocal-bandpass biquad pairs (`10 MACs/sample` each: `260–3400 Hz` `mono_vocal_bp` and `300–3400 Hz` `side_vocal_bp`) with Parseval side-band power, running a conditional Side FFT only on voiced stereo frames with strong side-band HNR (`hnr_side >= 0.46` and `p_side_voc_norm > 0.20 * p_voc_norm`).
   - Runs packed real-to-complex FFTs (`rustfft`, parallelized via `rayon`) at dual centered sample-rate-invariant resolutions (`2048`/`4096` at `<=48 kHz`, `4096`/`8192` at `88.2–96 kHz`, `8192`/`16384` at `176.4–192 kHz`) to extract unweighted 4-band energy (`20–120 Hz`, `120–400 Hz`, `300–3400 Hz`, `>3400 Hz`), `40`-band Mel log-energies, `16` MFCCs + 5-frame `ΔMFCC`, `6`-band Spectral Contrast, and a `216`-bin `36`-bpo log-frequency grid.
   - Applies 2D-median HPSS (`H` and `P`), estimates global tuning deviation (`A4 = 440 Hz ± 50 cents`), computes harmonic-reinforced 12-bin CENS chroma from `H`, and evaluates a **3-invariant F0-decoupled vocal-tract formant modulation SVAD** ($\min(D_{\text{freq}}, D_{\text{idx}}, D_{\text{band}})$ after `±85 ms` Hann vibrato smoothing, vocal-band-only pluck-decay masking, windowed monophonic HNR gating, and conditional Parseval stereo-side harmonic recombination, with `c_f0_mod` strictly as a `0.85 + 0.15 * c_f0_mod` amplifier) alongside vocal-context-gated `consonant_mask`.
2. **Stage 2 (`dsp/rhythm/`):**
   - Integrates physical-time `25 ms` onset attack windows across 6 adaptively normalized ODFs in parallel (`ODF_mel`, `ODF_complex`, `ODF_low`, `ODF_infogain`, `<400 Hz` `ODF_drum`, and `>3.4 kHz` `ODF_hat`), eliminating hi-hat leakage into drum/body channels and preserving hop-invariant flux across `8–192 kHz`.
   - Estimates tempo over `[40, 220]` BPM using a `C^1`-smooth log-Gaussian plateau prior, fast-range (`>=110 BPM`) seeding, and continuous `smoothstep` pulse-coverage scoring (`drum_cov`, `parity_min`, `hat_only_frac`, `mid_drum_cov`, `tri_pen`) with zero hard BPM cliffs.
   - Runs 4 parallel adaptive DP beat trackers, measures pairwise circular phase-error mutual information (`min(1.5, 0.1 * dur)` adaptive trim with 2:1 sub-harmonic lock handling), applies continuous `±120 ms` median-subtracted physical impulse/crest gating (`g_phys`) + hop-aware `rubato_cv_thresh`, and routes into `AnalysisRegime::{Metered, ElasticRubato, BeatlessContinuous}` respecting `AnalysisMode` hints.
   - Evaluates a pure-DSP harmonic-debiased Bar-Phase Viterbi/DBN across $M \in \{2, 3, 4, 5, 6, 7, 8, 9, 11, 12\}$ beats/bar using interior-beat `mod_gated_zscore` channels (`meter_low`, `odf_drum`, `d_nov`, `d_harm`), rhythm/harmonic ACF + L1 bar recurrence (excluding raw chroma-cosine inflation), and `u_downbeat = 0.58*u_low + 0.34*u_harm + 0.08*u_drum` downbeat voting, emitting `beats_per_bar`, `downbeat_offset`, and `meter_confidence`.
3. **Stage 3–4 (`dsp/candidates/`):**
   - *Metered / ElasticRubato:* Bar-phase-locked pairs with pre-onset valley backtracking and vocal/consonant boundary guardrail (allowing exact vocal hooks via symmetric `±0.85 s` MFCC + `ΔMFCC` + pitch match).
   - *BeatlessContinuous:* Strided time-delay-embedded multi-feature SSM with diagonal path enhancement and novelty-minima stationary region selection.
   - Symmetric pre+post context scoring and stratified duration-bucket pooling.
4. **Stage 5–6 (`dsp/seam/`):**
   - `±30 ms` low-band (`20–120 Hz`) + broadband NCC WSOLA lag lock, pre-boundary quiet-pocket refinement, and rendered-seam analytic phase-coherence verification.
   - Zero-phase `150 Hz` LR4 dual-band adaptive crossfade rendering (`10–40 ms` percussive to `150–1200 ms` ambient/orchestral) and DC-removed stereo-aware `snap_to_zero_crossing`.
   - Objective `SeamMetrics` telemetry on every candidate (with OLS beat-grid jitter fit and non-finite sample sanitization).

---

## 5. Objective `SeamMetrics` Acceptance Standard & Verification

Every `LoopCandidate` exposes `SeamMetrics`:

| Field | Definition | Target Acceptance Standard |
| :--- | :--- | :--- |
| `sub_bass_corr` (`f32`) | Normalized cross-correlation of `20–120 Hz` sub-bass waveform across the seam (`[-1, 1]`) | `>= 0.85` on steady sub-bass / electronic loops |
| `energy_jump_db` (`f32`) | Absolute RMS dB step across `50 ms` pre/post seam boundary (`>= 0`) | `<= 1.5 dB` (`<= 1.0 dB` on stationary / metered loops) |
| `spectral_dist` (`f32`) | Cosine distance of Mel/timbral envelope across the seam (`[0, 1]`) | `<= 0.18` on matched sections |
| `vocal_cut_risk` (`f32`) | Seam-boundary SVAD / consonant cut risk (`[0, 1]`) | `<= 0.25` when cutting outside verified identical vocal hooks |
| `beat_jitter_ms` (`f32`) | Inter-beat interval discontinuity across the loop wrap in ms | `<= 25 ms` (or `<= 5%` of IBI) in `Metered` mode |
| `bar_phase_err` (`u32`) | Bar-phase index difference `(end_phase - start_phase).rem_euclid(beats_per_bar)` | `0` in `Metered` mode |

### Verification Commands
All Rust unit tests, TypeScript typechecking, Vitest suites, and production Vite bundle must pass via:
```powershell
npm run check
```
which executes `tsc --noEmit`, `vitest run`, `cargo test --workspace`, and `vite build`.

Full multi-genre DSP, vocal guardrail, odd-meter, and WAV export E2E verification runs via:
```powershell
cargo test -p seamforge_e2e --release --features live-seamforge
```

---

## 6. Studio Mix & Full-Loop Modules (`v0.9.2`)

Version `0.9.2` extends `crates/seamforge-core/src/dsp/` with seven pure-Rust MIT modules built on the same zero-copied-code, zero-copyleft, zero-neural-runtime foundation (`std` + `rustfft` + optional `rayon`):

| Module | Role | Algorithmic Foundation (Zero Copied Code) |
| :--- | :--- | :--- |
| **`key/`** | Tonic/mode detection, Camelot wheel code (`1A`–`12B`), and harmonic compatibility scoring across pitch transpositions. | Weighted pitch-class profile correlation (Krumhansl-Kessler / Temperley / Sha'ath EDMA) over tuning-compensated CENS chroma, plus circular Camelot distance. |
| **`stretch/`** | Phase-coherent audio time-stretching and pitch-shifting (including time-varying tempo ramps). | Identity phase-locked STFT phase vocoder with spectral peak phase locking (informed by Laroche & Dolson and Geraint Luff's ADC'22 spectral phase-locking principles). |
| **`loudness/`** | Integrated loudness matching and oversampled true-peak ceiling protection for transitions and mashups. | ITU-R BS.1770-4 K-weighting biquad cascade, 400 ms gated loudness integration (`-70 LKFS` absolute / `-10 LU` relative gates), and lookahead true-peak limiting. |
| **`full_loop/`** | Seamless end-to-start looping of an entire track via **Edge wrap** (silence trim, wrap-duration optimization, optional `±2.5%` micro-tempo snap) or **Reverb tail** (tail foldback preserving 100% track length). | Reuses SeamForge's sub-band WSOLA lag lock, dual-band `<150 Hz` LR4 crossfade, and `stretch/` for bounded micro-tempo snapping. |
| **`transition/`** | 2-track DJ transitions (`A → B`) with automatic outro/drop cue discovery, beat-locked tempo ramp, and 4 mix styles (**Bass Swap**, **Smooth**, **Filter Sweep**, **Echo Out**). | Structural novelty/energy phrase cueing and DJ cue compatibility informed by Vande Veire & De Bie (*AutoDJ*), combined with LR4/biquad crossover automation and tempo-synced stereo feedback delay. |
| **`separation/`** | Pure-DSP vocal/backing spectral carving and sidechain vocal ducking for 2-track mashups without shipping multi-hundred-MB neural separation models. | Center/Side spatial extraction combined with FitzGerald's median Harmonic-Percussive Source Separation (HPSS) and Rafii & Pardo's REPET-SIM repeating-background similarity masking. |
| **`mashup/`** | Full 2-track mashup discovery and rendering (`A + B`) across beat-synchronous alignments and semitone shifts. | Beat-synchronous harmonic, rhythmic, and spectral balance mashability scoring informed by Davies et al. (*AutoMashUpper*), paired with `stretch/`, `separation/`, dynamic vocal ducking, and `loudness/` BS.1770-4 mixdown. |

Core SVAD vocal protection in `dsp/features/` and `dsp/candidates/` was also hardened in `v0.9.2` to reject purely instrumental tonal leads (synths, guitars, bowed strings) while adding sustained-vowel hysteresis and wider phrase context for drawn-out legato vocals.
