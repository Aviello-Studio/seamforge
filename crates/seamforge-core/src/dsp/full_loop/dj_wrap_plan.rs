use crate::dsp::candidates::RawCandidate;
use crate::dsp::math::fit_ols_ibi;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::seam::EvaluatedCandidate;
use crate::dsp::types::{AnalysisRegime, CrossfadeCurve};

pub(super) const DJ_WRAP_MIN_MS: f64 = 450.0;
const MAX_DJ_WRAP_SEC: f64 = 8.0;
const LOCAL_WRAP_AGREE_TOL: f64 = 0.02;
const LOCAL_WRAP_MAX_AVG_DIFF_SEC: f64 = 0.012;

/// Returns `true` when an evaluated candidate already forms a natural, phase-locked musical seam
/// so Stage 5's tight WSOLA alignment is kept instead of widening into a multi-bar DJ wrap.
pub(super) fn is_natural_seam(eval: &EvaluatedCandidate, raw: &RawCandidate) -> bool {
    raw.harmony >= 0.86
        && raw.timbre >= 0.82
        && raw.recurrence >= 0.78
        && eval.seam_metrics.energy_jump_db.abs() <= 2.5
        && eval.seam_metrics.spectral_dist <= 0.22
        && raw.mid_vocal_cut <= 0.22
        && (eval.seam_metrics.sub_bass_corr >= 0.72
            || (!raw.is_percussive && eval.raw_score >= 0.72))
}

/// Upgrades `EdgeWrap` candidates whose outro and intro differ harmonically, timbrally, or
/// dynamically from a short scissor-cut crossfade into a beat-locked DJ wrap (1-2 bars, up to
/// 8 s). Snaps start/end back onto the beat grid and derives `wrap_sec` directly from local
/// `rhythm.beat_times` so kicks lock cleanly across the wrap.
pub(super) fn promote_full_track_wrap_fade(
    eval: &mut EvaluatedCandidate,
    raw: &RawCandidate,
    rhythm: &RhythmAnalysis,
) {
    if is_natural_seam(eval, raw) {
        return;
    }

    let raw_span = (raw.end_sec - raw.start_sec).max(0.0);
    if raw_span < 3.0 {
        return;
    }
    let (wrap_sec, wrap_beats) = compute_dj_wrap_sec(raw, rhythm, raw_span);
    if wrap_sec * 1000.0 <= eval.crossfade_ms {
        return;
    }

    // Undo Stage 5 WSOLA's off-beat +/-120 ms shift so `tail_start` lands dead-on the beat grid.
    eval.start = raw.start_sec;
    eval.end = raw.end_sec;

    let wrap_ms = (wrap_sec * 1000.0).round();
    eval.crossfade_ms = wrap_ms;
    eval.curve = CrossfadeCurve::EqualPower;
    eval.loop_duration = (raw_span - wrap_ms / 1000.0).max(0.0);

    if rhythm.regime != AnalysisRegime::BeatlessContinuous && rhythm.bpm > 1.0 {
        let bar_sec = local_bar_sec(raw, rhythm, wrap_beats);
        let exact_bars = eval.loop_duration / bar_sec;
        let rounded = exact_bars.round();
        eval.bars = if rounded >= 1.0 && (exact_bars - rounded).abs() <= 0.18 {
            Some(rounded as u32)
        } else {
            None
        };
    }
    eval.seam_metrics.beat_jitter_ms =
        compute_wrap_beat_jitter_ms(raw, rhythm, wrap_beats, eval.loop_duration);

    // Rank multi-bar DJ wraps by overlap-trajectory harmony/timbre (`raw.recurrence`), vocal
    // cleanliness, wrapped 4-bar phrase alignment, and beat-grid tightness rather than Stage 5's
    // sample-level boundary score (which compares points separated by the wrap length).
    let jitter_pen =
        ((eval.seam_metrics.beat_jitter_ms as f64 - 4.0).max(0.0) / 16.0).clamp(0.0, 1.0);
    let wrapped_phrase_bonus = if eval.bars.is_some_and(|b| b >= 4 && b.is_multiple_of(4)) {
        0.04
    } else {
        0.0
    };
    let musical_compat = (0.50 * raw.harmony + 0.50 * raw.timbre).clamp(0.0, 1.0);
    let dj_score = (0.36 * raw.recurrence
        + 0.22 * raw.harmony
        + 0.18 * raw.timbre
        + 0.12 * raw.rhythm
        + 0.12 * (1.0 - eval.seam_metrics.energy_jump_db.abs() as f64 / 12.0).clamp(0.0, 1.0)
        + wrapped_phrase_bonus
        - raw.seam_penalty
        - 0.34 * raw.mid_vocal_cut
        - 0.32 * jitter_pen)
        .clamp(0.0, 1.0);
    // Keep forced DJ wraps ranked below genuine seamless musical matches when a repeating
    // long-span section exists, while preserving clean ordering among DJ-wrap candidates.
    let dj_ceiling = 0.58 + 0.20 * musical_compat;
    eval.raw_score = (0.88 * dj_score + 0.12 * eval.raw_score)
        .min(dj_ceiling)
        .clamp(0.0, 1.0);
    eval.confidence = (10.0 + eval.raw_score * 89.0).round().clamp(1.0, 99.0) as u8;
}

/// Deterministically selects the DJ-wrap bar count and approximate duration for a given span and
/// bar length so pair discovery (`score_pair.rs`) and wrap promotion (`promote_full_track_wrap_fade`)
/// always evaluate and mix the exact same overlap window across all meters and tempos.
pub(super) fn planned_dj_wrap_bars_and_sec(
    raw_span: f64,
    bar_sec: f64,
    regime: AnalysisRegime,
) -> (usize, f64) {
    let max_wrap = (raw_span * 0.22).min(MAX_DJ_WRAP_SEC);
    if regime == AnalysisRegime::BeatlessContinuous || !bar_sec.is_finite() || bar_sec <= 0.1 {
        let sec = (raw_span * 0.14).clamp(1.6f64.min(max_wrap), 4.5f64.min(max_wrap));
        return (0, sec);
    }
    let wrap_cap = (max_wrap * 1.03)
        .min(MAX_DJ_WRAP_SEC + 0.15)
        .min(raw_span * 0.40);
    if raw_span >= 12.0 && 2.0 * bar_sec >= 0.65 && 2.0 * bar_sec <= max_wrap {
        return (2, 2.0 * bar_sec);
    }
    if bar_sec >= 0.65 && bar_sec <= wrap_cap {
        return (1, bar_sec);
    }
    (0, (raw_span * 0.14).clamp(0.85f64.min(max_wrap), max_wrap))
}

fn compute_dj_wrap_sec(raw: &RawCandidate, rhythm: &RhythmAnalysis, raw_span: f64) -> (f64, usize) {
    let max_wrap = (raw_span * 0.22).min(MAX_DJ_WRAP_SEC);
    let bpb = rhythm.beats_per_bar.max(1) as usize;
    let bar_sec = if rhythm.bpm.is_finite() && rhythm.bpm > 20.0 {
        (60.0 / rhythm.bpm) * bpb as f64
    } else {
        0.0
    };
    let (target_bars, planned_sec) = planned_dj_wrap_bars_and_sec(raw_span, bar_sec, rhythm.regime);
    if target_bars == 0 {
        return (planned_sec, 0);
    }

    let wrap_cap = (max_wrap * 1.03)
        .min(MAX_DJ_WRAP_SEC + 0.15)
        .min(raw_span * 0.40);
    let target_beats = target_bars * bpb;
    let aligned =
        local_beat_wrap_sec(rhythm, raw, target_beats).unwrap_or(target_bars as f64 * bar_sec);
    if aligned >= 0.65 && aligned <= wrap_cap {
        return (aligned, target_beats);
    }
    if target_bars > 1 {
        let one_bar = local_beat_wrap_sec(rhythm, raw, bpb).unwrap_or(bar_sec);
        if one_bar >= 0.65 && one_bar <= wrap_cap {
            return (one_bar, bpb);
        }
    }
    ((raw_span * 0.14).clamp(0.85f64.min(max_wrap), max_wrap), 0)
}

fn local_beat_wrap_sec(
    rhythm: &RhythmAnalysis,
    raw: &RawCandidate,
    wrap_beats: usize,
) -> Option<f64> {
    let (Some(sb), Some(eb)) = (raw.start_beat, raw.end_beat) else {
        return None;
    };
    if wrap_beats == 0 || eb <= sb || eb >= rhythm.beat_times.len() || eb - sb <= wrap_beats * 2 {
        return None;
    }
    let tail_w = rhythm.beat_times[eb] - rhythm.beat_times[eb - wrap_beats];
    let head_w = rhythm.beat_times[sb + wrap_beats] - rhythm.beat_times[sb];
    if !tail_w.is_finite() || tail_w <= 0.0 {
        return None;
    }
    if head_w.is_finite()
        && head_w > 0.0
        && (head_w - tail_w).abs() / tail_w <= LOCAL_WRAP_AGREE_TOL
        && (head_w - tail_w).abs() <= LOCAL_WRAP_MAX_AVG_DIFF_SEC
    {
        Some(0.5 * (tail_w + head_w))
    } else {
        Some(tail_w)
    }
}

fn local_bar_sec(raw: &RawCandidate, rhythm: &RhythmAnalysis, wrap_beats: usize) -> f64 {
    let bpb = rhythm.beats_per_bar.max(1) as f64;
    if let (Some(sb), Some(eb)) = (raw.start_beat, raw.end_beat)
        && eb > sb
        && eb < rhythm.beat_times.len()
    {
        let end_b = if wrap_beats > 0 && eb > sb + wrap_beats {
            eb - wrap_beats
        } else {
            eb
        };
        let span = rhythm.beat_times[end_b] - rhythm.beat_times[sb];
        if span.is_finite() && span > 0.0 {
            return (span / (end_b - sb) as f64) * bpb;
        }
    }
    (60.0 / rhythm.bpm.max(20.0)) * bpb
}

fn compute_wrap_beat_jitter_ms(
    raw: &RawCandidate,
    rhythm: &RhythmAnalysis,
    wrap_beats: usize,
    loop_duration: f64,
) -> f32 {
    if raw.regime == AnalysisRegime::BeatlessContinuous
        || !loop_duration.is_finite()
        || loop_duration <= 0.0
    {
        return 0.0;
    }
    let bpm_ibi = if rhythm.bpm.is_finite() && rhythm.bpm > 1.0 {
        60.0 / rhythm.bpm.max(30.0)
    } else {
        0.5
    };
    let ref_ibi = match (raw.start_beat, raw.end_beat) {
        (Some(sb), Some(eb)) if eb > sb && eb < rhythm.beat_times.len() => {
            let end_b = if wrap_beats > 0 && eb > sb + wrap_beats {
                eb - wrap_beats
            } else {
                eb
            };
            let beats = &rhythm.beat_times[sb..=end_b];
            if beats.iter().all(|v| v.is_finite()) {
                let m = end_b - sb;
                let span_dur = (beats[m] - beats[0]).max(1e-4);
                fit_ols_ibi(beats, span_dur / m as f64)
            } else {
                bpm_ibi
            }
        }
        _ => bpm_ibi,
    };
    let n_beats = (loop_duration / ref_ibi).round().max(1.0);
    let dur_err = (loop_duration - n_beats * ref_ibi).abs();
    (dur_err * 1000.0) as f32
}
