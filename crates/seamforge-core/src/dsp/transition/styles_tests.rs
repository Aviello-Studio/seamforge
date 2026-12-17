use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::styles::has_true_stereo_width;
use super::*;
use crate::error::AppError;
use crate::model::AudioData;

fn make_audio(name: &str, sr: u32, channels: Vec<Vec<f32>>) -> Result<AudioData, AppError> {
    AudioData::from_planar(
        channels,
        sr,
        format!("{name}.wav"),
        format!("{name}.wav"),
        "WAV".to_string(),
        Some(16),
    )
}

fn make_beat_track(
    name: &str,
    sr: u32,
    duration_sec: f64,
    bpm: f64,
) -> Result<AudioData, AppError> {
    let frames = (sr as f64 * duration_sec).round() as usize;
    let ibi = 60.0 / bpm;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    for i in 0..frames {
        let t = i as f64 / sr as f64;
        let beat_phase = (t % ibi) / ibi;
        let bar_beat = ((t / ibi).floor() as usize) % 4;
        let accent = if bar_beat == 0 { 1.25 } else { 0.88 };
        let kick = (2.0 * PI * (55.0 + 70.0 * (-beat_phase * 40.0).exp()) * (beat_phase * ibi))
            .sin()
            * (-beat_phase * 22.0).exp()
            * 0.40
            * accent;
        let pad_l = 0.16 * (2.0 * PI * 261.63 * t).sin() + 0.12 * (2.0 * PI * 311.13 * t).sin();
        let pad_r =
            0.16 * (2.0 * PI * 261.63 * t + 0.5).sin() + 0.12 * (2.0 * PI * 311.13 * t + 0.9).sin();
        left[i] = (kick + pad_l) as f32;
        right[i] = (kick + pad_r) as f32;
    }
    make_audio(name, sr, vec![left, right])
}

fn goertzel_rms(samples: &[f32], sr: f64, freq_hz: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let w = 2.0 * PI * freq_hz / sr;
    let (mut cos_acc, mut sin_acc) = (0.0f64, 0.0f64);
    for (i, &s) in samples.iter().enumerate() {
        let phase = w * i as f64;
        cos_acc += s as f64 * phase.cos();
        sin_acc += s as f64 * phase.sin();
    }
    let n = samples.len() as f64;
    (2.0 * (cos_acc * cos_acc + sin_acc * sin_acc).sqrt()) / (n * std::f64::consts::SQRT_2)
}

#[test]
fn analysis_returns_beat_times_for_both_tracks_and_supports_16_bar_overlap() -> Result<(), AppError>
{
    let sr = 22_050u32;
    // 48s at 120 BPM = 24 bars, giving headroom for a 16-bar (32s) overlap.
    let track_a = make_beat_track("long_a", sr, 48.0, 120.0)?;
    let track_b = make_beat_track("long_b", sr, 48.0, 120.0)?;
    let cancel = AtomicBool::new(false);

    let cfg = TransitionConfig {
        style: TransitionStyle::EqBassSwap,
        overlap_bars: 16,
        enable_key_match: false,
        enable_tempo_ramp: false,
        max_tempo_stretch_pct: 18.0,
    };
    let analysis = analyze_transition(&track_a, &track_b, &cfg, &cancel, &|_, _| {})?;

    assert!(
        analysis.beat_times_a.len() >= 40,
        "expected dense beat_times_a, got {}",
        analysis.beat_times_a.len()
    );
    assert!(
        analysis.beat_times_b.len() >= 40,
        "expected dense beat_times_b, got {}",
        analysis.beat_times_b.len()
    );
    for (beats, dur) in [
        (&analysis.beat_times_a, analysis.duration_a_sec),
        (&analysis.beat_times_b, analysis.duration_b_sec),
    ] {
        assert!(
            beats
                .iter()
                .all(|t| t.is_finite() && *t >= 0.0 && *t <= dur + 1e-6)
        );
        assert!(beats.windows(2).all(|w| w[1] > w[0]));
    }

    let Some(cand16) = analysis.candidates.iter().find(|c| c.overlap_bars == 16) else {
        panic!(
            "expected a 16-bar candidate, got bars={:?}",
            analysis
                .candidates
                .iter()
                .map(|c| c.overlap_bars)
                .collect::<Vec<_>>()
        );
    };
    assert!(
        (cand16.overlap_sec - 32.0).abs() < 2.5,
        "16 bars at 120 BPM should be ~32s, got {}",
        cand16.overlap_sec
    );

    let (rendered, preview) = render_transition(
        &track_a,
        &track_b,
        &TransitionRenderParams {
            exit_a_sec: cand16.exit_a_sec,
            entry_b_sec: cand16.entry_b_sec,
            overlap_sec: cand16.overlap_sec,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: analysis.bpm_a,
            bpm_a: analysis.bpm_a,
            bpm_b: analysis.bpm_b,
        },
        &cancel,
    )?;
    let ceiling_lin = 10.0f32.powf(-0.95 / 20.0);
    let peak = rendered
        .channels
        .iter()
        .flatten()
        .fold(0.0f32, |acc, &s| acc.max(s.abs()));
    assert!(
        peak <= ceiling_lin,
        "16-bar peak {peak} exceeded -0.95 dBTP"
    );
    assert!(
        (preview.transition_end_sec - preview.transition_start_sec - cand16.overlap_sec).abs()
            < 0.1
    );
    Ok(())
}

#[test]
fn manual_cue_points_render_cleanly_at_arbitrary_positions() -> Result<(), AppError> {
    let sr = 44_100u32;
    let track_a = make_beat_track("cue_a", sr, 12.0, 120.0)?;
    let track_b = make_beat_track("cue_b", sr, 12.0, 120.0)?;
    let cancel = AtomicBool::new(false);

    for (exit_a, entry_b, overlap) in [(4.25, 2.75, 4.0), (9.50, 0.0, 2.0), (1.0, 8.5, 3.0)] {
        let (rendered, preview) = render_transition(
            &track_a,
            &track_b,
            &TransitionRenderParams {
                exit_a_sec: exit_a,
                entry_b_sec: entry_b,
                overlap_sec: overlap,
                style: TransitionStyle::SmoothCrossfade,
                enable_tempo_ramp: false,
                pitch_shift_b: 0,
                target_bpm: Some(120.0),
                bpm_a: Some(120.0),
                bpm_b: Some(120.0),
            },
            &cancel,
        )?;

        assert!((preview.transition_start_sec - exit_a).abs() < 0.01);
        assert!((preview.transition_end_sec - (exit_a + overlap)).abs() < 0.06);
        let expected_total = exit_a + (12.0 - entry_b);
        assert!(
            (rendered.duration - expected_total).abs() < 0.12,
            "manual cue ({exit_a}, {entry_b}) expected total ~{expected_total:.2}s, got {:.2}s",
            rendered.duration
        );
        assert!(
            rendered
                .channels
                .iter()
                .all(|ch| ch.iter().all(|s| s.is_finite()))
        );
    }
    Ok(())
}

#[test]
fn stereo_mid_side_blend_hands_off_centered_vocals_and_keeps_sides() -> Result<(), AppError> {
    let sr = 44_100u32;
    let frames = sr as usize * 8;
    let make_stereo_vocal =
        |name: &str, vocal_hz: f64, side_hz: f64| -> Result<AudioData, AppError> {
            let mut l = vec![0.0f32; frames];
            let mut r = vec![0.0f32; frames];
            for i in 0..frames {
                let t = i as f64 / sr as f64;
                let vocal = 0.25 * (2.0 * PI * vocal_hz * t).sin();
                let side = 0.20 * (2.0 * PI * side_hz * t).sin();
                l[i] = (vocal + side) as f32;
                r[i] = (vocal - side) as f32;
            }
            make_audio(name, sr, vec![l, r])
        };

    let track_a = make_stereo_vocal("ms_a", 800.0, 500.0)?;
    let track_b = make_stereo_vocal("ms_b", 1250.0, 650.0)?;
    let dual_mono = make_audio(
        "mono",
        sr,
        vec![track_a.channels[0].clone(), track_a.channels[0].clone()],
    )?;

    assert!(has_true_stereo_width(&track_a.channels));
    assert!(!has_true_stereo_width(&dual_mono.channels));

    let cancel = AtomicBool::new(false);
    let (rendered, preview) = render_transition(
        &track_a,
        &track_b,
        &TransitionRenderParams {
            exit_a_sec: 1.0,
            entry_b_sec: 1.0,
            overlap_sec: 6.0,
            style: TransitionStyle::EqBassSwap,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        &cancel,
    )?;

    let ov_start = (preview.transition_start_sec * sr as f64).round() as usize;
    let ov_frames =
        ((preview.transition_end_sec - preview.transition_start_sec) * sr as f64).round() as usize;
    let win = (0.30 * sr as f64).round() as usize;

    let mid_slice = |frac: f64| -> Vec<f32> {
        let c = ov_start + (frac * ov_frames as f64).round() as usize;
        let lo = c.saturating_sub(win / 2);
        let hi = (lo + win).min(rendered.channels[0].len());
        (lo..hi)
            .map(|i| 0.5 * (rendered.channels[0][i] + rendered.channels[1][i]))
            .collect()
    };
    let side_slice = |frac: f64| -> Vec<f32> {
        let c = ov_start + (frac * ov_frames as f64).round() as usize;
        let lo = c.saturating_sub(win / 2);
        let hi = (lo + win).min(rendered.channels[0].len());
        (lo..hi)
            .map(|i| 0.5 * (rendered.channels[0][i] - rendered.channels[1][i]))
            .collect()
    };

    // At t=0.25: Track A centered vocal is still strong while Track B vocal has not entered yet.
    let early_mid = mid_slice(0.25);
    let a_early = goertzel_rms(&early_mid, sr as f64, 800.0);
    let b_early = goertzel_rms(&early_mid, sr as f64, 1250.0);
    assert!(
        a_early > 0.10 && b_early < 0.015,
        "at t=0.25 expected Track A vocal active ({a_early:.4}) and Track B vocal quiet ({b_early:.4})"
    );

    // At t=0.75: Track A centered vocal has finished while Track B vocal leads.
    let late_mid = mid_slice(0.75);
    let a_late = goertzel_rms(&late_mid, sr as f64, 800.0);
    let b_late = goertzel_rms(&late_mid, sr as f64, 1250.0);
    assert!(
        b_late > 0.10 && a_late < 0.015,
        "at t=0.75 expected Track B vocal active ({b_late:.4}) and Track A vocal gone ({a_late:.4})"
    );

    // At t=0.50: center-mid power stays constant-power (~-0.9 dB), never collapsing into a hole.
    let center_mid = mid_slice(0.50);
    let a_mid = goertzel_rms(&center_mid, sr as f64, 800.0);
    let b_mid = goertzel_rms(&center_mid, sr as f64, 1250.0);
    let mid_combined = (a_mid * a_mid + b_mid * b_mid).sqrt();
    let ref_mid = 0.5 * (a_early + b_late);
    assert!(
        mid_combined >= ref_mid * 0.78 && a_mid > 0.07 && b_mid > 0.07,
        "at t=0.50 center-mid handoff must stay constant-power: a_mid={a_mid:.4}, b_mid={b_mid:.4}, ref={ref_mid:.4}"
    );

    // At t=0.50: stereo sides from BOTH tracks stay lush and present (no stereo collapse).
    let center_side = side_slice(0.50);
    let side_a_mid = goertzel_rms(&center_side, sr as f64, 500.0);
    let side_b_mid = goertzel_rms(&center_side, sr as f64, 650.0);
    assert!(
        side_a_mid > 0.07 && side_b_mid > 0.07,
        "at t=0.50 stereo sides should stay active: side_a={side_a_mid:.4}, side_b={side_b_mid:.4}"
    );
    Ok(())
}

#[test]
fn rise_filter_sweep_highpasses_track_a_and_opens_track_b_upward() -> Result<(), AppError> {
    let sr = 44_100u32;
    let frames = sr as usize * 8;
    let make_tone = |name: &str, freq_hz: f64| -> Result<AudioData, AppError> {
        let ch: Vec<f32> = (0..frames)
            .map(|i| (0.28 * (2.0 * PI * freq_hz * i as f64 / sr as f64).sin()) as f32)
            .collect();
        make_audio(name, sr, vec![ch.clone(), ch])
    };

    // Track A carries 120 Hz bass; Track B carries 3600 Hz sparkle (starts muted by 260 Hz LPF, opens to 18 kHz).
    let track_a = make_tone("rise_a", 120.0)?;
    let track_b = make_tone("rise_b", 3600.0)?;
    let cancel = AtomicBool::new(false);

    let (rendered, preview) = render_transition(
        &track_a,
        &track_b,
        &TransitionRenderParams {
            exit_a_sec: 1.0,
            entry_b_sec: 1.0,
            overlap_sec: 6.0,
            style: TransitionStyle::FilterSweep,
            enable_tempo_ramp: false,
            pitch_shift_b: 0,
            target_bpm: None,
            bpm_a: None,
            bpm_b: None,
        },
        &cancel,
    )?;

    let ov_start = (preview.transition_start_sec * sr as f64).round() as usize;
    let ov_frames =
        ((preview.transition_end_sec - preview.transition_start_sec) * sr as f64).round() as usize;
    let win = (0.30 * sr as f64).round() as usize;
    let slice_at = |frac: f64| -> &[f32] {
        let c = ov_start + (frac * ov_frames as f64).round() as usize;
        let lo = c.saturating_sub(win / 2);
        let hi = (lo + win).min(rendered.channels[0].len());
        &rendered.channels[0][lo..hi]
    };

    let a_early = goertzel_rms(slice_at(0.12), sr as f64, 120.0);
    let a_late = goertzel_rms(slice_at(0.78), sr as f64, 120.0);
    let b_early = goertzel_rms(slice_at(0.15), sr as f64, 3600.0);
    let b_late = goertzel_rms(slice_at(0.85), sr as f64, 3600.0);

    assert!(
        a_early > a_late * 6.0,
        "Rise HPF should clear Track A 120 Hz bass: early={a_early:.4}, late={a_late:.4}"
    );
    assert!(
        b_late > b_early * 8.0,
        "Rise LPF should open Track B 3600 Hz upward: early={b_early:.4}, late={b_late:.4}"
    );
    Ok(())
}
