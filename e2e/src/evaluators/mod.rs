mod continuity;
mod filters;
mod rhythmic;
mod spectral;
mod sub_bass;
mod types;

use std::path::Path;

use crate::fixtures::read_wav;

pub use continuity::{measure_click_and_dc, measure_periodicity_alignment};
pub use rhythmic::measure_spectral_distance;
use rhythmic::{DirectSeamMetrics, RhythmicRefQuery, rhythmic_downbeat_reference_metrics};
pub use sub_bass::{
    measure_rms_jump_db, measure_sub_bass_continuity, measure_sub_bass_slice_correlation,
};
pub use types::{
    AuditExpectation, AuditProfile, AuditThresholds, ClickAndDcMetrics, PeriodicityMetrics,
    RmsJumpMetrics, SeamAuditReport, SpectralDistanceMetrics, SubBassContinuityMetrics,
};

pub fn audit_rendered_loop_wav(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expectation: &AuditExpectation,
) -> SeamAuditReport {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 {
        n as f64 / sample_rate as f64
    } else {
        0.0
    };
    let mut failures = Vec::new();

    let empty_or_zero_sr = channels.is_empty() || n == 0 || sample_rate == 0;
    let diff_lengths = channels.iter().any(|c| c.len() != n);
    let non_finite = channels.iter().any(|c| c.iter().any(|s| !s.is_finite()));

    if empty_or_zero_sr {
        failures.push("empty audio buffer or zero sample rate".to_string());
    }
    if diff_lengths {
        failures.push("channel lengths differ".to_string());
    }
    if non_finite {
        failures.push("non-finite samples detected (NaN/Inf)".to_string());
    }
    if duration_sec < expectation.min_duration_sec {
        failures.push(format!(
            "duration {:.3}s < min_duration_sec {:.3}s",
            duration_sec, expectation.min_duration_sec
        ));
    }

    if empty_or_zero_sr || diff_lengths || non_finite {
        let safe_dur = if duration_sec.is_finite() {
            duration_sec
        } else {
            0.0
        };
        return SeamAuditReport {
            passed: false,
            failures,
            sub_bass: SubBassContinuityMetrics {
                sub_bass_present: false,
                wrap_phase_coherence: 0.0,
                cancellation_dip_db: 0.0,
                ref_sub_rms: 0.0,
                min_fade_sub_rms: 0.0,
            },
            rms_jump: RmsJumpMetrics {
                jump_25ms_db: 0.0,
                jump_100ms_db: 0.0,
                pre_dbfs: -100.0,
                post_dbfs: -100.0,
            },
            spectral: SpectralDistanceMetrics {
                vocal_shape_db: 0.0,
                vocal_raw_db: 0.0,
                vocal_cosine_dist: 0.0,
                full_shape_db: 0.0,
                full_raw_db: 0.0,
                full_cosine_dist: 0.0,
            },
            click_dc: ClickAndDcMetrics {
                wrap_step: 0.0,
                internal_max_step: 0.0,
                step_spike_ratio: 1.0,
                accel_jump: 0.0,
                global_dc: 0.0,
                seam_dc_step: 0.0,
            },
            periodicity: PeriodicityMetrics {
                duration_sec: safe_dur,
                beat_phase_err_ms: None,
                bar_phase_err_beats: None,
                circular_onset_acf: 0.0,
                best_acf_bpm: 0.0,
            },
            duration_sec: safe_dur,
            sample_rate,
            channel_count: channels.len(),
        };
    }

    let sub_bass =
        measure_sub_bass_continuity(channels, sample_rate, expectation.fade_samples_hint);
    let rms_jump = measure_rms_jump_db(channels, sample_rate);
    let spectral = measure_spectral_distance(channels, sample_rate);
    let click_dc = measure_click_and_dc(channels, sample_rate);
    let periodicity = measure_periodicity_alignment(
        channels,
        sample_rate,
        expectation.expected_bpm,
        expectation.expected_beats_per_bar,
    );

    let t = &expectation.thresholds;
    if sub_bass.sub_bass_present {
        if sub_bass.wrap_phase_coherence < t.min_sub_bass_wrap_coherence {
            failures.push(format!(
                "sub_bass wrap_phase_coherence {:.3} < {:.3}",
                sub_bass.wrap_phase_coherence, t.min_sub_bass_wrap_coherence
            ));
        }
        if sub_bass.cancellation_dip_db > t.max_sub_bass_dip_db {
            failures.push(format!(
                "sub_bass cancellation_dip_db {:.2} dB > {:.2} dB",
                sub_bass.cancellation_dip_db, t.max_sub_bass_dip_db
            ));
        }
    }

    let valid_bpm = expectation
        .expected_bpm
        .filter(|b| b.is_finite() && *b > 0.0);
    let direct_metrics = DirectSeamMetrics {
        rms_100_db: rms_jump.jump_100ms_db,
        vocal_shape_db: spectral.vocal_shape_db,
        full_shape_db: spectral.full_shape_db,
    };
    let (eff_rms_100, eff_voc_shape, eff_full_shape) = if expectation.profile
        == AuditProfile::Rhythmic
        && let Some(bpm) = valid_bpm
    {
        rhythmic_downbeat_reference_metrics(RhythmicRefQuery {
            channels,
            sample_rate,
            bpm,
            beats_per_bar: expectation.expected_beats_per_bar,
            fade_samples_hint: expectation.fade_samples_hint,
            max_rms_jump_100ms_db: t.max_rms_jump_100ms_db,
            direct: direct_metrics,
        })
    } else {
        (
            direct_metrics.rms_100_db,
            direct_metrics.vocal_shape_db,
            direct_metrics.full_shape_db,
        )
    };

    if let Some(max_25) = t.max_rms_jump_25ms_db
        && rms_jump.jump_25ms_db > max_25
    {
        failures.push(format!(
            "rms jump_25ms_db {:.2} dB > {:.2} dB",
            rms_jump.jump_25ms_db, max_25
        ));
    }
    if eff_rms_100 > t.max_rms_jump_100ms_db {
        failures.push(format!(
            "rms jump_100ms_db {:.2} dB > {:.2} dB",
            eff_rms_100, t.max_rms_jump_100ms_db
        ));
    }

    if eff_voc_shape > t.max_vocal_spectral_db {
        failures.push(format!(
            "vocal_shape_db {:.2} dB > {:.2} dB",
            eff_voc_shape, t.max_vocal_spectral_db
        ));
    }
    if eff_full_shape > t.max_full_spectral_db {
        failures.push(format!(
            "full_shape_db {:.2} dB > {:.2} dB",
            eff_full_shape, t.max_full_spectral_db
        ));
    }

    if click_dc.wrap_step > t.max_wrap_step_abs {
        failures.push(format!(
            "click wrap_step {:.4} > {:.4}",
            click_dc.wrap_step, t.max_wrap_step_abs
        ));
    }
    if click_dc.wrap_step > 0.015 && click_dc.step_spike_ratio > t.max_step_spike_ratio {
        failures.push(format!(
            "click step_spike_ratio {:.2} > {:.2}",
            click_dc.step_spike_ratio, t.max_step_spike_ratio
        ));
    }
    if click_dc.seam_dc_step > t.max_seam_dc_step {
        failures.push(format!(
            "seam_dc_step {:.4} > {:.4}",
            click_dc.seam_dc_step, t.max_seam_dc_step
        ));
    }
    if click_dc.global_dc > t.max_global_dc {
        failures.push(format!(
            "global_dc {:.4} > {:.4}",
            click_dc.global_dc, t.max_global_dc
        ));
    }

    if let (Some(err_ms), Some(max_ms)) = (periodicity.beat_phase_err_ms, t.max_beat_phase_err_ms)
        && err_ms > max_ms
    {
        failures.push(format!(
            "beat_phase_err_ms {:.2} ms > {:.2} ms",
            err_ms, max_ms
        ));
    }
    if let (Some(err_beats), Some(max_beats)) =
        (periodicity.bar_phase_err_beats, t.max_bar_phase_err_beats)
        && err_beats > max_beats
    {
        failures.push(format!(
            "bar_phase_err_beats {:.3} > {:.3}",
            err_beats, max_beats
        ));
    }
    if let Some(min_acf) = t.min_circular_onset_acf
        && valid_bpm.is_some()
        && periodicity.circular_onset_acf < min_acf
    {
        failures.push(format!(
            "circular_onset_acf {:.3} < {:.3}",
            periodicity.circular_onset_acf, min_acf
        ));
    }

    SeamAuditReport {
        passed: failures.is_empty(),
        failures,
        sub_bass,
        rms_jump,
        spectral,
        click_dc,
        periodicity,
        duration_sec,
        sample_rate,
        channel_count: channels.len(),
    }
}

pub fn audit_wav_file(
    path: &Path,
    expectation: &AuditExpectation,
) -> Result<SeamAuditReport, String> {
    let decoded = read_wav(path).map_err(|e| e.to_string())?;
    Ok(audit_rendered_loop_wav(
        &decoded.channels,
        decoded.sample_rate,
        expectation,
    ))
}
