use super::types::MIN_TAIL_MS;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::math::quantile_in_place;
use crate::model::finite_or_zero;

const ACTIVE_RMS_THRESH_DB: f64 = -50.0;
const ACTIVE_WIN_SEC: f64 = 0.020;

#[derive(Debug, Clone, Copy)]
pub(super) struct BodyBounds {
    pub body_start: f64,
    pub body_end: f64,
    pub p85_rms_db: f32,
}

/// Scans 20 ms RMS windows above `-50 dBFS` to locate active audio bounds `[start, end]`.
pub(crate) fn detect_active_bounds(channels: &[Vec<f32>], sample_rate: u32) -> (f64, f64) {
    let total_frames = channels.first().map_or(0, Vec::len);
    if channels.is_empty() || total_frames == 0 || sample_rate == 0 {
        return (0.0, 0.0);
    }
    let sr = sample_rate as f64;
    let duration = total_frames as f64 / sr;
    let win_len = (sr * ACTIVE_WIN_SEC).round().max(1.0) as usize;
    let num_windows = total_frames.div_ceil(win_len);
    let thresh_sq = 10.0f64.powf(ACTIVE_RMS_THRESH_DB / 10.0);
    let inv_ch = 1.0 / channels.len() as f64;

    let mut first_active: Option<usize> = None;
    let mut last_active: Option<usize> = None;

    for w in 0..num_windows {
        let start = w * win_len;
        let end = (start + win_len).min(total_frames);
        let sum_sq: f64 = channels
            .iter()
            .flat_map(|ch| &ch[start..end])
            .map(|&s| {
                let v = finite_or_zero(s) as f64;
                v * v
            })
            .sum();
        if (sum_sq * inv_ch / (end - start) as f64) >= thresh_sq {
            first_active.get_or_insert(w);
            last_active = Some(w);
        }
    }

    let (Some(first_w), Some(last_w)) = (first_active, last_active) else {
        return (0.0, duration);
    };
    let a_start = (first_w * win_len) as f64 / sr;
    let a_end = (((last_w + 1) * win_len).min(total_frames)) as f64 / sr;
    if a_end - a_start < 0.2 {
        (0.0, duration)
    } else {
        (a_start.clamp(0.0, duration), a_end.clamp(a_start, duration))
    }
}

/// Locates sustained musical body bounds `[body_start, body_end]` excluding quiet fade-ins and
/// decaying reverb/outro tails, together with the 85th-percentile active RMS reference.
pub(super) fn estimate_musical_body_bounds(
    feat: &ExtractedFeatures,
    active_start: f64,
    active_end: f64,
) -> BodyBounds {
    let fallback = BodyBounds {
        body_start: active_start,
        body_end: active_end,
        p85_rms_db: -18.0,
    };
    if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
        return fallback;
    }
    let fps = feat.frames_per_sec;
    let start_f = (active_start * fps).round() as usize;
    let end_f = ((active_end * fps).round() as usize).min(feat.frames.len());
    if end_f <= start_f + 8 {
        return fallback;
    }

    let mut rms_vals: Vec<f32> = feat.frames[start_f..end_f]
        .iter()
        .map(|f| f.rms_db)
        .filter(|v| v.is_finite() && *v > -75.0)
        .collect();
    let Some(p85_rms_db) = quantile_in_place(&mut rms_vals, 0.85) else {
        return fallback;
    };

    let start_thresh = p85_rms_db - 12.0;
    let end_thresh = p85_rms_db - 10.0;

    // Require 2 consecutive frames above threshold to avoid triggering on stray clicks.
    let mut first_body_f = start_f;
    let mut run = 0usize;
    for (idx, frame) in feat.frames[start_f..end_f].iter().enumerate() {
        if frame.rms_db >= start_thresh {
            run += 1;
            if run >= 2 {
                first_body_f = start_f + idx + 1 - run;
                break;
            }
        } else {
            run = 0;
        }
    }

    let mut last_body_f = end_f - 1;
    let mut tail_run = 0usize;
    for idx in (start_f..end_f).rev() {
        if feat.frames[idx].rms_db >= end_thresh {
            tail_run += 1;
            if tail_run >= 2 {
                last_body_f = idx + tail_run - 1;
                break;
            }
        } else {
            tail_run = 0;
        }
    }

    let active_span = (active_end - active_start).max(1e-3);
    let raw_start = (first_body_f as f64 / fps).clamp(active_start, active_end);
    let raw_end = ((last_body_f + 1) as f64 / fps).clamp(raw_start, active_end);

    let (body_start, body_end) = if raw_end - raw_start >= active_span * 0.55 {
        (raw_start, raw_end)
    } else if raw_end - active_start >= active_span * 0.55 {
        (active_start, raw_end)
    } else {
        (active_start, active_end)
    };

    BodyBounds {
        body_start,
        body_end,
        p85_rms_db,
    }
}

/// Estimates a clean foldback tail duration (ms) after `end_sec`:
/// - For decaying reverb/sustain tails, follows the decay down to `-26 dB` below `p85_rms_db`.
/// - For loud rhythmic outros (sustained energy >= `p85_rms_db - 6 dB`), caps gently at `420 ms`
///   so folding never double-triggers beats on top of the intro.
pub(super) fn estimate_decay_tail_ms(
    feat: &ExtractedFeatures,
    end_sec: f64,
    active_end: f64,
    p85_rms_db: f32,
    max_tail_ms: f64,
) -> f64 {
    let post_end_ms = (active_end - end_sec).max(0.0) * 1000.0;
    if post_end_ms < MIN_TAIL_MS {
        return max_tail_ms.clamp(MIN_TAIL_MS, 450.0);
    }
    if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
        return post_end_ms.clamp(MIN_TAIL_MS, max_tail_ms).round();
    }

    let fps = feat.frames_per_sec;
    let start_f = ((end_sec * fps).round() as usize).min(feat.frames.len());
    let end_f = ((active_end * fps).round() as usize).min(feat.frames.len());
    if end_f <= start_f + 1 {
        return post_end_ms.clamp(MIN_TAIL_MS, max_tail_ms).round();
    }

    let floor_db = p85_rms_db - 26.0;
    let loud_db = p85_rms_db - 6.0;
    let mut last_audible = start_f;
    let mut loud_frames = 0usize;

    for (rel, frame) in feat.frames[start_f..end_f].iter().enumerate() {
        if frame.rms_db >= floor_db {
            last_audible = start_f + rel + 1;
        }
        if frame.rms_db >= loud_db {
            loud_frames += 1;
        }
    }

    let decay_ms = ((last_audible.saturating_sub(start_f)) as f64 / fps) * 1000.0;
    let loud_sec = loud_frames as f64 / fps;
    let cap_ms = if loud_sec >= 0.45 {
        max_tail_ms.min(420.0)
    } else {
        max_tail_ms
    };
    decay_ms.max(MIN_TAIL_MS).clamp(MIN_TAIL_MS, cap_ms).round()
}
