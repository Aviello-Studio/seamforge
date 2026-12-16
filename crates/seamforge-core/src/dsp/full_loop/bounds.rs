use crate::dsp::features::ExtractedFeatures;
use crate::dsp::math::quantile_in_place;
use crate::model::finite_or_zero;

const ACTIVE_RMS_THRESH_DB: f64 = -50.0;
const ACTIVE_WIN_SEC: f64 = 0.020;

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

/// Locates the end of sustained musical body before any decaying reverb/outro tail.
pub(super) fn estimate_musical_body_end(
    feat: &ExtractedFeatures,
    active_start: f64,
    active_end: f64,
) -> f64 {
    if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
        return active_end;
    }
    let fps = feat.frames_per_sec;
    let start_f = (active_start * fps).round() as usize;
    let end_f = ((active_end * fps).round() as usize).min(feat.frames.len());
    if end_f <= start_f + 8 {
        return active_end;
    }

    let mut rms_vals: Vec<f32> = feat.frames[start_f..end_f]
        .iter()
        .map(|f| f.rms_db)
        .filter(|v| v.is_finite())
        .collect();
    let Some(p85_rms) = quantile_in_place(&mut rms_vals, 0.85) else {
        return active_end;
    };
    let body_thresh = p85_rms - 10.0;

    let mut last_body_f = end_f - 1;
    while last_body_f > start_f && feat.frames[last_body_f].rms_db < body_thresh {
        last_body_f -= 1;
    }
    let body_end = ((last_body_f + 1) as f64 / fps).clamp(active_start, active_end);
    if body_end - active_start >= (active_end - active_start) * 0.65 {
        body_end
    } else {
        active_end
    }
}
