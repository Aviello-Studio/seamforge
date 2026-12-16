use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{ExtractedFeatures, NUM_MELS};
use crate::dsp::types::AnalysisRegime;
use crate::model::finite_or_zero;

pub(super) fn compute_seam_spectral_dist(
    feat: &ExtractedFeatures,
    start_sec: f64,
    end_sec: f64,
    fallback_dist: f32,
) -> f32 {
    let n = feat.frames.len();
    if n < 4 || feat.frames_per_sec <= 0.0 {
        return fallback_dist;
    }
    let fps = feat.frames_per_sec;
    let fi_start = ((start_sec * fps).round() as usize).min(n - 1);
    let fi_end = ((end_sec * fps).round() as usize).min(n - 1);
    let win = ((0.080 * fps).round() as usize).clamp(1, 8);

    let avg_mel = |lo: usize, hi: usize| -> [f64; NUM_MELS] {
        let mut acc = [0.0f64; NUM_MELS];
        let count = (hi - lo).max(1) as f64;
        for f in &feat.frames[lo..hi] {
            for (dst, &val) in acc.iter_mut().zip(f.mel_log.iter()) {
                *dst += val as f64;
            }
        }
        for v in &mut acc {
            *v /= count;
        }
        acc
    };

    let pre_back = (win / 2).min(fi_end).min(fi_start);
    let pre_fwd = (win - win / 2).min(n - fi_end).min(n - fi_start);
    let (pre_lo, pre_hi, post_lo, post_hi) = if pre_back + pre_fwd >= 1 {
        (
            fi_end - pre_back,
            fi_end + pre_fwd,
            fi_start - pre_back,
            fi_start + pre_fwd,
        )
    } else {
        let pre_lo = fi_end.saturating_sub(win);
        let pre_hi = fi_end.max(pre_lo + 1).min(n);
        let post_lo = fi_start.min(n - 1);
        let post_hi = (fi_start + win).max(post_lo + 1).min(n);
        (pre_lo, pre_hi, post_lo, post_hi)
    };

    let a = avg_mel(pre_lo, pre_hi);
    let b = avg_mel(post_lo, post_hi);

    // Shift log-mel to non-negative relative profile before cosine distance.
    let mut min_v = f64::INFINITY;
    for (&va, &vb) in a.iter().zip(b.iter()) {
        min_v = min_v.min(va).min(vb);
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for (&raw_a, &raw_b) in a.iter().zip(b.iter()) {
        let va = (raw_a - min_v).max(0.0);
        let vb = (raw_b - min_v).max(0.0);
        dot += va * vb;
        na += va * va;
        nb += vb * vb;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-9 {
        let mel_dist = (1.0 - (dot / denom).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        (0.65 * mel_dist + 0.35 * fallback_dist as f64).clamp(0.0, 1.0) as f32
    } else {
        fallback_dist
    }
}

pub(super) fn compute_beat_jitter_ms(
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    loop_duration: f64,
) -> f32 {
    if raw.regime == AnalysisRegime::BeatlessContinuous
        || !loop_duration.is_finite()
        || loop_duration <= 0.0
    {
        return 0.0;
    }

    let bpm_ibi_raw = if bpm.is_finite() && bpm > 1.0 {
        60.0 / bpm.max(30.0)
    } else {
        0.5
    };

    let (ref_ibi, boundary_phase_err_sec) = match (raw.start_beat, raw.end_beat) {
        (Some(sb), Some(eb))
            if eb > sb
                && eb < beat_times.len()
                && beat_times[sb..=eb].iter().all(|v| v.is_finite()) =>
        {
            let m = eb - sb;
            let span_dur = (beat_times[eb] - beat_times[sb]).max(1e-4);
            let span_ibi = (span_dur / m as f64).max(0.1);

            // Fit an OLS linear beat grid across [sb..=eb] so zero-mean inner-beat onset scatter cancels.
            let slope_ibi = if m >= 4 {
                let count = (m + 1) as f64;
                let mean_k = 0.5 * m as f64;
                let mean_t = beat_times[sb..=eb].iter().sum::<f64>() / count;
                let mut num = 0.0f64;
                let mut den = 0.0f64;
                for (idx, &t) in beat_times[sb..=eb].iter().enumerate() {
                    let dk = idx as f64 - mean_k;
                    num += dk * (t - mean_t);
                    den += dk * dk;
                }
                if den > 1e-12 {
                    (num / den).max(0.1)
                } else {
                    span_ibi
                }
            } else {
                span_ibi
            };

            let bpm_aligned = [0.5 * bpm_ibi_raw, bpm_ibi_raw, 2.0 * bpm_ibi_raw]
                .into_iter()
                .min_by(|a, b| (a - slope_ibi).abs().total_cmp(&(b - slope_ibi).abs()))
                .unwrap_or(bpm_ibi_raw);
            let ref_p = if m < 4 && (span_ibi - bpm_aligned).abs() / bpm_aligned.max(0.1) < 0.05 {
                0.5 * (span_ibi + bpm_aligned)
            } else {
                slope_ibi
            };

            let span_err = (span_dur - m as f64 * ref_p).abs();
            (ref_p, span_err)
        }
        _ => (bpm_ibi_raw, 0.0),
    };

    if ref_ibi <= 1e-4 || !ref_ibi.is_finite() {
        return 0.0;
    }

    let n_beats = (loop_duration / ref_ibi).round().max(1.0);
    let dur_err_sec = (loop_duration - n_beats * ref_ibi).abs();
    ((dur_err_sec.max(boundary_phase_err_sec)) * 1000.0) as f32
}

pub(super) fn compute_seam_energy_jump_db(
    channels: &[Vec<f32>],
    sr: f64,
    tail_center: usize,
    head_center: usize,
) -> f32 {
    if channels.is_empty() || channels[0].is_empty() {
        return 0.0;
    }
    let total = channels[0].len();
    let win = ((0.050 * sr).round() as usize).max(16);
    let back = (win / 2).min(tail_center).min(head_center);
    let fwd = (win - win / 2)
        .min(total.saturating_sub(tail_center))
        .min(total.saturating_sub(head_center));
    if back + fwd == 0 {
        return 0.0;
    }
    let pre_lo = tail_center - back;
    let pre_hi = tail_center + fwd;
    let post_lo = head_center - back;
    let post_hi = head_center + fwd;

    let rms_db = |lo: usize, hi: usize| -> f64 {
        let mut sq = 0.0f64;
        let mut cnt = 0usize;
        for ch in channels {
            let slice = &ch[lo..hi];
            if slice.is_empty() {
                continue;
            }
            let mean =
                slice.iter().map(|&s| finite_or_zero(s) as f64).sum::<f64>() / slice.len() as f64;
            for &s in slice {
                let d = finite_or_zero(s) as f64 - mean;
                sq += d * d;
                cnt += 1;
            }
        }
        let rms = (sq / cnt.max(1) as f64).sqrt();
        if rms > 1e-6 {
            20.0 * rms.log10()
        } else {
            -120.0
        }
    };

    (rms_db(pre_lo, pre_hi) - rms_db(post_lo, post_hi)).abs() as f32
}

pub(super) fn round3(v: f64) -> f64 {
    if v.is_finite() {
        (v.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}
