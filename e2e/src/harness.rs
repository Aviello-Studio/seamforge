use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use seamforge_core::audio_io::{WavFormat, export_wav};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisMode, AnalysisRegime, AnalysisResult, CrossfadeCurve, LoopCandidate,
    RenderedLoop, SeamPreviewData, find_musical_loops_with_config, render_loop_and_preview,
    snap_to_zero_crossing,
};
use seamforge_core::model::{AudioData, path_metadata, trim_audio};

use crate::evaluators::{
    AuditExpectation, AuditProfile, SeamAuditReport, audit_rendered_loop_wav, audit_wav_file,
};
use crate::fixtures::{
    ExpectedRegime, FixtureMetadata, FixtureSpec, GeneratedFixture, WavEncoding, generate_fixture,
    read_wav,
};

static NEXT_EXPORT_ID: AtomicU64 = AtomicU64::new(1);

struct TempExportWav {
    path: PathBuf,
}

impl TempExportWav {
    fn new(tag: &str) -> Self {
        let id = NEXT_EXPORT_ID.fetch_add(1, Ordering::Relaxed);
        let safe: String = tag
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let path = std::env::temp_dir().join(format!(
            "sf_e2e_export_{}_{}_{}.wav",
            safe,
            std::process::id(),
            id
        ));
        Self { path }
    }
}

impl Drop for TempExportWav {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[derive(Debug, Clone)]
pub struct RunOptions {
    pub config: AnalysisConfig,
    pub trim_range: Option<(f64, f64)>,
    pub candidate_index: usize,
    pub snap_start: bool,
    pub snap_end: bool,
    pub override_crossfade_ms: Option<f64>,
    pub override_curve: Option<CrossfadeCurve>,
    pub export_format: WavFormat,
    pub audit_profile_override: Option<AuditProfile>,
    pub expected_beats_per_bar_override: Option<Option<u32>>,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            config: AnalysisConfig {
                mode: AnalysisMode::Auto,
                max_crossfade_ms: None,
                min_loop_sec: None,
            },
            trim_range: None,
            candidate_index: 0,
            snap_start: false,
            snap_end: false,
            override_crossfade_ms: None,
            override_curve: None,
            export_format: WavFormat::Pcm24,
            audit_profile_override: None,
            expected_beats_per_bar_override: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LiveWorkflowReport {
    pub meta: FixtureMetadata,
    pub analysis: AnalysisResult,
    pub selected_candidate: LoopCandidate,
    pub effective_start: f64,
    pub effective_end: f64,
    pub effective_crossfade_ms: f64,
    pub effective_curve: CrossfadeCurve,
    pub preview: SeamPreviewData,
    pub rendered: RenderedLoop,
    pub memory_audit: SeamAuditReport,
    pub exported_wav_audit: SeamAuditReport,
    pub forbidden_cut_hits: Vec<(f64, f64)>,
    pub trim_offset_sec: f64,
}

pub fn default_audit_profile(spec: FixtureSpec, meta: &FixtureMetadata) -> AuditProfile {
    match spec {
        FixtureSpec::OrchestralStringsBrass | FixtureSpec::AmbientPads30s => {
            AuditProfile::AmbientOrchestral
        }
        FixtureSpec::RubatoPiano | FixtureSpec::BeatlessDrone => AuditProfile::RubatoBeatless,
        _ => match meta.expected_regime {
            ExpectedRegime::BeatlessContinuous | ExpectedRegime::ElasticRubato => {
                AuditProfile::RubatoBeatless
            }
            ExpectedRegime::Metered => AuditProfile::Rhythmic,
        },
    }
}

pub fn is_unpulsed_swell_fixture(spec: FixtureSpec) -> bool {
    matches!(spec, FixtureSpec::OrchestralStringsBrass)
}

pub fn build_audit_expectation(
    spec: FixtureSpec,
    meta: &FixtureMetadata,
    fade_samples: usize,
    opts: &RunOptions,
) -> AuditExpectation {
    let profile = opts
        .audit_profile_override
        .unwrap_or_else(|| default_audit_profile(spec, meta));
    let mut exp = AuditExpectation::new(profile);
    exp.fade_samples_hint = Some(fade_samples);
    let is_unpulsed = is_unpulsed_swell_fixture(spec);
    exp.expected_bpm = if is_unpulsed { None } else { meta.planted_bpm };
    exp.expected_beats_per_bar = if is_unpulsed {
        None
    } else {
        match opts.expected_beats_per_bar_override {
            Some(v) => v,
            None => match spec {
                // Short clips target sub-bar or 1-bar periods without multi-bar phase alignment.
                FixtureSpec::Short2_4s | FixtureSpec::Short4_5s => None,
                _ => meta.planted_beats_per_bar,
            },
        }
    };
    exp
}

pub fn hits_forbidden_cut_windows(
    start_sec: f64,
    end_sec: f64,
    duration_sec: f64,
    windows: &[(f64, f64)],
) -> Vec<(f64, f64)> {
    windows
        .iter()
        .copied()
        .filter(|&(lo, hi)| {
            let in_win = |t: f64| {
                let ge_lo = if lo <= 1e-6 { t >= lo } else { t > lo };
                let le_hi = if hi >= duration_sec - 1e-6 {
                    t <= hi
                } else {
                    t < hi
                };
                ge_lo && le_hi
            };
            in_win(start_sec) || in_win(end_sec)
        })
        .collect()
}

pub fn regime_matches(actual: AnalysisRegime, expected: ExpectedRegime) -> bool {
    matches!(
        (actual, expected),
        (AnalysisRegime::Metered, ExpectedRegime::Metered)
            | (AnalysisRegime::ElasticRubato, ExpectedRegime::ElasticRubato)
            | (
                AnalysisRegime::BeatlessContinuous,
                ExpectedRegime::BeatlessContinuous
            )
    )
}

pub fn bpm_matches(actual_bpm: f64, meta: &FixtureMetadata) -> bool {
    let Some(planted) = meta.planted_bpm else {
        return true;
    };
    let tol = meta.bpm_tolerance.max(1.5);
    if (actual_bpm - planted).abs() <= tol {
        return true;
    }
    if meta.allow_half_double_bpm {
        if (actual_bpm - planted * 2.0).abs() <= tol * 2.0 {
            return true;
        }
        if (actual_bpm - planted * 0.5).abs() <= tol {
            return true;
        }
    }
    false
}

pub fn load_wav_audio_data(path: &Path) -> Result<AudioData, String> {
    let decoded =
        read_wav(path).map_err(|e| format!("read_wav failed for {}: {e}", path.display()))?;
    let (file_name, file_path, format_label) = path_metadata(path, "fixture.wav", "WAV");
    Ok(AudioData {
        channels: decoded.channels,
        sample_rate: decoded.sample_rate,
        duration: decoded.duration_sec,
        file_name,
        file_path,
        bit_depth: Some(u32::from(decoded.bits_per_sample)),
        format_label,
    })
}

pub fn decode_and_maybe_trim(
    fx: &GeneratedFixture,
    trim_range: Option<(f64, f64)>,
) -> Result<(AudioData, f64), String> {
    let decoded = load_wav_audio_data(fx.wav.path())
        .map_err(|e| format!("load_wav_audio_data failed for {}: {e}", fx.meta.id))?;
    if let Some((t0, t1)) = trim_range {
        let trimmed = trim_audio(&decoded, t0, t1)
            .map_err(|e| format!("trim_audio({t0}, {t1}) failed for {}: {e}", fx.meta.id))?;
        Ok((trimmed, t0))
    } else {
        Ok((decoded, 0.0))
    }
}

pub fn run_fixture_workflow(
    spec: FixtureSpec,
    sample_rate: u32,
    encoding: WavEncoding,
    seed: u64,
    opts: &RunOptions,
) -> Result<LiveWorkflowReport, String> {
    let fx = generate_fixture(spec, sample_rate, encoding, seed)
        .map_err(|e| format!("generate_fixture({spec:?}) failed: {e}"))?;
    run_generated_fixture_workflow(spec, &fx, opts)
}

pub fn run_generated_fixture_workflow(
    spec: FixtureSpec,
    fx: &GeneratedFixture,
    opts: &RunOptions,
) -> Result<LiveWorkflowReport, String> {
    let (audio, trim_offset_sec) = decode_and_maybe_trim(fx, opts.trim_range)?;
    let cancel = AtomicBool::new(false);
    let analysis = find_musical_loops_with_config(&audio, &opts.config, &cancel, &|_, _| {})
        .map_err(|e| {
            format!(
                "find_musical_loops_with_config failed for {}: {e}",
                fx.meta.id
            )
        })?;

    let cand = analysis
        .candidates
        .get(opts.candidate_index)
        .or_else(|| analysis.candidates.first())
        .cloned()
        .ok_or_else(|| format!("no candidates returned for {}", fx.meta.id))?;

    let effective_start = if opts.snap_start {
        snap_to_zero_crossing(&audio.channels, audio.sample_rate, cand.start)
    } else {
        cand.start
    };
    let effective_end = if opts.snap_end {
        snap_to_zero_crossing(&audio.channels, audio.sample_rate, cand.end)
    } else {
        cand.end
    };
    let effective_crossfade_ms = opts.override_crossfade_ms.unwrap_or(cand.crossfade_ms);
    let effective_curve = opts.override_curve.unwrap_or(cand.curve);

    let (rendered, preview) = render_loop_and_preview(
        &audio.channels,
        audio.sample_rate,
        effective_start,
        effective_end,
        effective_crossfade_ms,
        effective_curve,
    )
    .map_err(|e| format!("render_loop_and_preview failed for {}: {e}", fx.meta.id))?;

    let exp = build_audit_expectation(spec, &fx.meta, rendered.fade_samples, opts);
    let memory_audit = audit_rendered_loop_wav(&rendered.channels, rendered.sample_rate, &exp);

    let temp_export = TempExportWav::new(fx.meta.id);
    export_wav(
        &temp_export.path,
        &rendered.channels,
        rendered.sample_rate,
        opts.export_format,
    )
    .map_err(|e| format!("export_wav failed for {}: {e}", fx.meta.id))?;

    let exported_wav_audit = audit_wav_file(&temp_export.path, &exp)
        .map_err(|e| format!("audit_wav_file failed for {}: {e}", fx.meta.id))?;

    let orig_start = effective_start + trim_offset_sec;
    let orig_end = effective_end + trim_offset_sec;
    let forbidden_cut_hits = hits_forbidden_cut_windows(
        orig_start,
        orig_end,
        fx.meta.duration_sec,
        &fx.meta.forbidden_cut_windows,
    );

    Ok(LiveWorkflowReport {
        meta: fx.meta.clone(),
        analysis,
        selected_candidate: cand,
        effective_start,
        effective_end,
        effective_crossfade_ms,
        effective_curve,
        preview,
        rendered,
        memory_audit,
        exported_wav_audit,
        forbidden_cut_hits,
        trim_offset_sec,
    })
}

pub fn format_diagnostic_report(rep: &LiveWorkflowReport) -> String {
    let mut s = String::new();
    let c = &rep.selected_candidate;
    let sm = &c.seam_metrics;
    let ea = &rep.exported_wav_audit;
    let _ = writeln!(
        s,
        "[{}] regime={:?} (exp={:?}) bpm={:.2} (exp={:?}, conf={:.2}) bpb={} (exp={:?}, mconf={:.2}) db_off={} cands={}",
        rep.meta.id,
        rep.analysis.regime,
        rep.meta.expected_regime,
        rep.analysis.bpm,
        rep.meta.planted_bpm,
        rep.analysis.bpm_confidence,
        rep.analysis.beats_per_bar,
        rep.meta.planted_beats_per_bar,
        rep.analysis.meter_confidence,
        rep.analysis.downbeat_offset,
        rep.analysis.candidates.len()
    );
    let _ = writeln!(
        s,
        "  cand#{} start={:.4}s end={:.4}s dur={:.4}s conf={} bars={:?} bar_phase={} xfade={:.1}ms curve={:?}",
        c.id,
        rep.effective_start + rep.trim_offset_sec,
        rep.effective_end + rep.trim_offset_sec,
        rep.rendered.duration,
        c.confidence,
        c.bars,
        c.bar_phase,
        rep.effective_crossfade_ms,
        rep.effective_curve
    );
    let _ = writeln!(
        s,
        "  SeamMetrics: sub_corr={:.3} ejump={:.2}dB spec_dist={:.3} voc_risk={:.3} jitter={:.2}ms bar_err={} | preview_corr={:.3} cont={:.3}",
        sm.sub_bass_corr,
        sm.energy_jump_db,
        sm.spectral_dist,
        sm.vocal_cut_risk,
        sm.beat_jitter_ms,
        sm.bar_phase_err,
        rep.preview.phase_correlation,
        rep.preview.seam_continuity
    );
    let _ = writeln!(
        s,
        "  Audit(passed={}): sub_present={} wrap_coh={:.3} dip={:.2}dB | rms25={:.2}dB rms100={:.2}dB | voc_spec={:.2}dB full_spec={:.2}dB | wrap_step={:.4} spike={:.2} dc_step={:.4} g_dc={:.4} | beat_err={:?}ms bar_err={:?} acf={:.3} | forbidden_hits={:?}",
        ea.passed,
        ea.sub_bass.sub_bass_present,
        ea.sub_bass.wrap_phase_coherence,
        ea.sub_bass.cancellation_dip_db,
        ea.rms_jump.jump_25ms_db,
        ea.rms_jump.jump_100ms_db,
        ea.spectral.vocal_shape_db,
        ea.spectral.full_shape_db,
        ea.click_dc.wrap_step,
        ea.click_dc.step_spike_ratio,
        ea.click_dc.seam_dc_step,
        ea.click_dc.global_dc,
        ea.periodicity.beat_phase_err_ms,
        ea.periodicity.bar_phase_err_beats,
        ea.periodicity.circular_onset_acf,
        rep.forbidden_cut_hits
    );
    if !ea.failures.is_empty() {
        let _ = writeln!(s, "  Audit failures: {:?}", ea.failures);
    }
    s
}
