use crate::model::finite_or_zero;

const ONSET_ALIGN_MAX_SHIFT_SEC: f64 = 0.036;
const ONSET_ALIGN_STEP_SEC: f64 = 0.002;
const ONSET_ALIGN_SPAN_SEC: f64 = 4.0;
const ONSET_ALIGN_MIN_GAIN: f64 = 0.06;
const ONSET_ALIGN_MIN_CORR: f64 = 0.25;

pub(crate) struct OnsetAlignSpec<'a> {
    pub ch_a: &'a [Vec<f32>],
    pub ch_b: &'a [Vec<f32>],
    pub exit_a_frame: usize,
    pub entry_b_frame: usize,
    pub overlap_sec: f64,
    pub sr: u32,
    pub speed_ratio_b: f64,
    pub use_ramp: bool,
}

/// Refines `entry_b_frame` within +/-36 ms by maximizing normalized cross-correlation between
/// positive onset-flux envelopes of Track A and tempo-aligned Track B across the overlap head.
pub(crate) fn align_entry_b_to_onsets(spec: &OnsetAlignSpec<'_>) -> usize {
    let OnsetAlignSpec {
        ch_a,
        ch_b,
        exit_a_frame,
        entry_b_frame,
        overlap_sec,
        sr,
        speed_ratio_b,
        use_ramp,
    } = *spec;
    let frames_a = ch_a.first().map_or(0, Vec::len);
    let frames_b = ch_b.first().map_or(0, Vec::len);
    if sr == 0
        || overlap_sec < 1.0
        || frames_a <= exit_a_frame + 1024
        || frames_b <= entry_b_frame + 1024
    {
        return entry_b_frame;
    }
    let sr_f = sr as f64;
    let max_shift_frames = (ONSET_ALIGN_MAX_SHIFT_SEC * sr_f).round() as isize;
    let step_frames = (ONSET_ALIGN_STEP_SEC * sr_f).round().max(1.0) as usize;
    let span_sec = overlap_sec
        .min(ONSET_ALIGN_SPAN_SEC)
        .min((frames_a - exit_a_frame) as f64 / sr_f);
    let n_bins = ((span_sec / ONSET_ALIGN_STEP_SEC).floor() as usize).min(2048);
    if n_bins < 64 {
        return entry_b_frame;
    }

    let env_a = build_onset_flux_envelope(ch_a, exit_a_frame, n_bins, step_frames, 1.0);
    let norm_a: f64 = env_a.iter().map(|&v| v * v).sum::<f64>().sqrt();
    if norm_a < 1e-6 {
        return entry_b_frame;
    }

    let local_speed_b = if use_ramp || (speed_ratio_b - 1.0).abs() > 1e-3 {
        speed_ratio_b
    } else {
        1.0
    };
    let max_lag_bins = (max_shift_frames as f64 / step_frames as f64).round() as isize;
    let bin_stride = step_frames as f64 * local_speed_b;
    let max_neg_bins =
        ((entry_b_frame as f64 / bin_stride).floor() as isize).clamp(0, max_lag_bins);
    let zero_offset_bins = max_neg_bins as usize;
    let b_origin =
        entry_b_frame.saturating_sub((zero_offset_bins as f64 * bin_stride).round() as usize);
    let max_pos_bins = if frames_b > b_origin + step_frames {
        let avail_bins =
            (((frames_b - b_origin - step_frames) as f64) / bin_stride).floor() as isize;
        (avail_bins - zero_offset_bins as isize - n_bins as isize).clamp(-1, max_lag_bins)
    } else {
        -1
    };
    if max_pos_bins < 0 || (max_neg_bins == 0 && max_pos_bins == 0) {
        return entry_b_frame;
    }
    let total_b_bins = zero_offset_bins + n_bins + max_pos_bins as usize;
    let env_b = build_onset_flux_envelope(ch_b, b_origin, total_b_bins, step_frames, local_speed_b);

    let zero_corr = env_corr(
        &env_a,
        norm_a,
        &env_b[zero_offset_bins..zero_offset_bins + n_bins],
    );
    let mut best_lag = 0isize;
    let mut best_corr = zero_corr;

    for lag in -max_neg_bins..=max_pos_bins {
        let start_b = (zero_offset_bins as isize + lag) as usize;
        let corr = env_corr(&env_a, norm_a, &env_b[start_b..start_b + n_bins]);
        if corr > best_corr {
            best_corr = corr;
            best_lag = lag;
        }
    }

    if best_lag != 0
        && best_corr >= ONSET_ALIGN_MIN_CORR
        && best_corr - zero_corr >= ONSET_ALIGN_MIN_GAIN
    {
        let shift_b = (best_lag as f64 * step_frames as f64 * local_speed_b).round() as isize;
        let shifted =
            (entry_b_frame as isize + shift_b).clamp(0, frames_b.saturating_sub(1) as isize);
        shifted as usize
    } else {
        entry_b_frame
    }
}

fn build_onset_flux_envelope(
    channels: &[Vec<f32>],
    origin: usize,
    n_bins: usize,
    step_frames: usize,
    speed: f64,
) -> Vec<f64> {
    let frames = channels.first().map_or(0, Vec::len);
    let inv_ch = 1.0 / channels.len().max(1) as f64;
    let mut rms = vec![0.0f64; n_bins];
    for (k, dst) in rms.iter_mut().enumerate() {
        let pos = origin + (k as f64 * step_frames as f64 * speed).round() as usize;
        let end = (pos + step_frames).min(frames);
        if end <= pos {
            break;
        }
        let mut sum_sq = 0.0f64;
        for ch in channels {
            for &s in &ch[pos..end] {
                let v = finite_or_zero(s) as f64;
                sum_sq += v * v;
            }
        }
        *dst = (sum_sq * inv_ch / (end - pos) as f64).sqrt();
    }

    let mut flux = vec![0.0f64; n_bins];
    for k in 1..n_bins {
        flux[k] = (rms[k] - rms[k - 1]).max(0.0);
    }
    let mut smooth = vec![0.0f64; n_bins];
    for k in 1..n_bins.saturating_sub(1) {
        smooth[k] = 0.25 * flux[k - 1] + 0.50 * flux[k] + 0.25 * flux[k + 1];
    }
    smooth
}

fn env_corr(a: &[f64], norm_a: f64, b: &[f64]) -> f64 {
    let mut dot = 0.0f64;
    let mut norm_b_sq = 0.0f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_b_sq += y * y;
    }
    let denom = norm_a * norm_b_sq.sqrt();
    if denom <= 1e-12 {
        0.0
    } else {
        (dot / denom).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;
    use std::sync::atomic::AtomicBool;

    use super::super::{TransitionRenderParams, TransitionStyle, render_transition};
    use crate::dsp::biquad::ThreeBandLr4;
    use crate::error::AppError;
    use crate::model::AudioData;

    fn make_kick_track(
        name: &str,
        sr: u32,
        duration_sec: f64,
        bpm: f64,
    ) -> Result<AudioData, AppError> {
        let frames = (sr as f64 * duration_sec).round() as usize;
        let ibi = 60.0 / bpm;
        let mut ch = vec![0.0f32; frames];
        for (i, dst) in ch.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let beat_phase = (t % ibi) / ibi;
            let kick_env = (-beat_phase * 22.0).exp();
            let kick_freq = 55.0 + 70.0 * (-beat_phase * 40.0).exp();
            let kick = (2.0 * PI * kick_freq * (beat_phase * ibi)).sin() * kick_env * 0.45;
            *dst = kick as f32;
        }
        AudioData::from_planar(
            vec![ch.clone(), ch],
            sr,
            format!("{name}.wav"),
            format!("{name}.wav"),
            "WAV".to_string(),
            Some(16),
        )
    }

    #[test]
    fn three_band_lr4_crossover_sums_flat_across_spectrum() {
        let sr = 44_100.0;
        let settle = 4096usize;
        for freq in [55.0f64, 150.0, 440.0, 1500.0, 3200.0, 9000.0] {
            let cycles = (freq * 0.5).round().max(8.0);
            let measure = (cycles * sr / freq).round() as usize;
            let len = settle + measure;
            let mut xover = ThreeBandLr4::new(150.0, 3_200.0, sr);
            let mut in_pwr = 0.0f64;
            let mut out_pwr = 0.0f64;
            for i in 0..len {
                let x = (2.0 * PI * freq * i as f64 / sr).sin();
                let (l, m, h) = xover.split(x);
                let y = l + m + h;
                if i >= settle {
                    in_pwr += x * x;
                    out_pwr += y * y;
                }
            }
            let gain_db = 10.0 * (out_pwr / in_pwr).log10();
            assert!(
                gain_db.abs() < 0.01,
                "ThreeBandLr4 magnitude drift at {freq} Hz: {gain_db:.4} dB"
            );
        }
    }

    #[test]
    fn transition_onset_micro_alignment_eliminates_kick_flam() -> Result<(), AppError> {
        let sr = 44_100u32;
        let track_a = make_kick_track("kick_a", sr, 8.0, 120.0)?;
        let track_b = make_kick_track("kick_b", sr, 8.0, 120.0)?;
        let cancel = AtomicBool::new(false);

        let params = TransitionRenderParams {
            exit_a_sec: 2.0,
            entry_b_sec: 2.024,
            overlap_sec: 4.0,
            style: TransitionStyle::SmoothCrossfade,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: Some(120.0),
            bpm_a: Some(120.0),
            bpm_b: Some(120.0),
        };
        let (rendered, preview) = render_transition(&track_a, &track_b, &params, &cancel)?;

        let mid_beat = (4.0 * sr as f64).round() as usize;
        let win = (0.008 * sr as f64).round() as usize;
        let ch = &rendered.channels[0];
        let on_beat_peak = ch[mid_beat..mid_beat + win]
            .iter()
            .fold(0.0f32, |acc, &s| acc.max(s.abs()));
        let flam_pos = mid_beat - (0.024 * sr as f64).round() as usize;
        let flam_peak = ch[flam_pos.saturating_sub(win / 2)..flam_pos + win / 2]
            .iter()
            .fold(0.0f32, |acc, &s| acc.max(s.abs()));
        assert!(
            on_beat_peak > flam_peak * 1.4,
            "expected beat-locked peak ({on_beat_peak:.3}) to dominate 24ms flam slot ({flam_peak:.3}); preview={preview:?}"
        );
        Ok(())
    }

    #[test]
    fn onset_alignment_supports_positive_lag_at_track_start() -> Result<(), AppError> {
        let sr = 44_100u32;
        let track_a = make_kick_track("kick_start_a", sr, 6.0, 120.0)?;
        let shift_frames = (0.020 * sr as f64).round() as usize;
        let ch_b: Vec<Vec<f32>> = track_a
            .channels
            .iter()
            .map(|ch| {
                let mut delayed = vec![0.0f32; shift_frames];
                delayed.extend_from_slice(ch);
                delayed
            })
            .collect();
        let aligned = super::align_entry_b_to_onsets(&super::OnsetAlignSpec {
            ch_a: &track_a.channels,
            ch_b: &ch_b,
            exit_a_frame: 0,
            entry_b_frame: 0,
            overlap_sec: 4.0,
            sr,
            speed_ratio_b: 1.0,
            use_ramp: false,
        });
        let err_ms = (aligned as f64 - shift_frames as f64).abs() * 1000.0 / sr as f64;
        assert!(
            err_ms <= 4.0,
            "expected +20 ms positive-lag alignment from frame 0, got aligned={aligned} (err={err_ms:.2} ms)"
        );
        Ok(())
    }
}
