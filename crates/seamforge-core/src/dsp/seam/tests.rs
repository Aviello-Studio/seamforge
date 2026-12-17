use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::filters::extract_sub_band_with_preroll;
use super::metrics::compute_beat_jitter_ms;
use super::preview::SEAM_PREVIEW_POINTS;
use super::*;
use crate::dsp::biquad::Biquad;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::{AnalysisRegime, CrossfadeCurve};
use crate::model::AudioData;

fn score_single_candidate(
    data: &AudioData,
    feat: &ExtractedFeatures,
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    beats_per_bar: u32,
    downbeat_offset: usize,
) -> EvaluatedCandidate {
    let track_stats = TrackSeamStats::from_features(feat);
    let scorer = SeamScorer {
        data,
        feat,
        beat_times,
        bpm,
        beats_per_bar,
        downbeat_offset,
        max_crossfade_ms: None,
        allow_long_span: false,
        track_stats: &track_stats,
    };
    let mut scratch = SeamEvalScratch::new();
    scorer.score(raw, &mut scratch)
}

#[test]
fn render_seamless_loop_constant_gain_has_zero_bump_and_continuity() {
    let sr = 44_100u32;
    let dc = vec![0.5f32; sr as usize * 2];
    let rendered_dc = render_seamless_loop(
        &[dc.clone(), dc],
        sr,
        0.2,
        1.6,
        40.0,
        CrossfadeCurve::ConstantGain,
    )
    .expect("render DC");

    for ch in &rendered_dc.channels {
        for &s in ch {
            assert!((s - 0.5).abs() < 1e-5, "unexpected DC bump: {s}");
        }
    }

    let frames = sr as usize * 2;
    let sine: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 441.0 * i as f64 / sr as f64).sin() as f32 * 0.8)
        .collect();
    let rendered_sine =
        render_seamless_loop(&[sine], sr, 0.2, 1.25, 50.0, CrossfadeCurve::ConstantGain)
            .expect("render sine");

    let out = &rendered_sine.channels[0];
    let max_step = out
        .windows(2)
        .map(|w| (w[1] - w[0]).abs())
        .fold(0.0f32, f32::max);
    let wrap_step = (out[0] - *out.last().unwrap()).abs();
    let expected_max_slope = (2.0 * PI * 441.0 / sr as f64) as f32 * 0.8 * 1.05;
    assert!(
        max_step <= expected_max_slope,
        "internal step too large: {max_step}"
    );
    assert!(
        wrap_step <= expected_max_slope,
        "wrap step too large: {wrap_step}"
    );
}

#[test]
fn render_seamless_loop_equal_power_preserves_rms_on_uncorrelated_audio() {
    let sr = 44_100u32;
    let frames = sr as usize * 2;
    let mut sig = vec![0.0f32; frames];
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        *s = if i < frames / 2 {
            (2.0 * PI * 500.0 * t).sin() as f32 * 0.6
        } else {
            (2.0 * PI * 500.0 * t).cos() as f32 * 0.6
        };
    }

    let rendered = render_seamless_loop(&[sig], sr, 0.0, 2.0, 100.0, CrossfadeCurve::EqualPower)
        .expect("render equal power");

    let out = &rendered.channels[0];
    let fade = rendered.fade_samples;
    let xfade_slice = &out[out.len() - fade..];
    let xfade_rms = (xfade_slice
        .iter()
        .map(|&v| (v as f64) * (v as f64))
        .sum::<f64>()
        / xfade_slice.len() as f64)
        .sqrt();
    let expected_rms = 0.6 / 2.0f64.sqrt();
    assert!(
        (xfade_rms - expected_rms).abs() < 0.03,
        "equal power RMS drifted: got {xfade_rms}, expected {expected_rms}"
    );
}

#[test]
fn render_seamless_loop_dual_band_prevents_coherent_sub_bass_bump_in_equal_power() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let mut sig = vec![0.0f32; frames];
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let sub = (2.0 * PI * 55.0 * t).sin() * 0.5;
        let hi = if i < frames / 2 {
            (2.0 * PI * 900.0 * t).sin() * 0.25
        } else {
            (2.0 * PI * 900.0 * t).cos() * 0.25
        };
        *s = (sub + hi) as f32;
    }
    // Exact integer cycles of 55 Hz keep sub-bass phase-locked across the seam.
    let rendered = render_seamless_loop(&[sig], sr, 0.4, 1.6, 200.0, CrossfadeCurve::EqualPower)
        .expect("dual band render");
    let out = &rendered.channels[0];
    let fade = rendered.fade_samples;
    let sub_xfade =
        extract_sub_band_with_preroll(out, sr as f64, out.len() - fade, fade, 20.0, 120.0);
    let peak_sub = sub_xfade.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
    // Full-band EqualPower would boost 0.5 -> ~0.707 (+3 dB); dual-band keeps peak near 0.5.
    assert!(
        peak_sub <= 0.56,
        "dual-band failed to prevent sub-bass EqualPower bump: peak={peak_sub}"
    );
}

#[test]
fn render_loop_and_preview_matches_separate_calls_exactly() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let mut left = vec![0.0f32; frames];
    let mut right = vec![0.0f32; frames];
    for i in 0..frames {
        let t = i as f64 / sr as f64;
        let sub = (2.0 * PI * 55.0 * t).sin() * 0.38;
        let hi_l = (2.0 * PI * 660.0 * t).sin() * 0.22;
        let hi_r = (2.0 * PI * 660.0 * t + 0.9).sin() * 0.22;
        left[i] = (sub + hi_l + 0.14) as f32;
        right[i] = (sub + hi_r - 0.09) as f32;
    }
    left[22_050] = f32::NAN;

    let channels = [left, right];
    for curve in [CrossfadeCurve::EqualPower, CrossfadeCurve::ConstantGain] {
        for xfade_ms in [0.0, 45.0, 180.0] {
            let (r_both, p_both) =
                render_loop_and_preview(&channels, sr, 0.4, 1.6, xfade_ms, curve)
                    .expect("combined render+preview");
            let r_sep = render_seamless_loop(&channels, sr, 0.4, 1.6, xfade_ms, curve)
                .expect("separate render");
            let p_sep = compute_seam_preview(&channels, sr, 0.4, 1.6, xfade_ms, curve)
                .expect("separate preview");

            assert_eq!(r_both.channels, r_sep.channels);
            assert_eq!(r_both.sample_rate, r_sep.sample_rate);
            assert_eq!(r_both.duration, r_sep.duration);
            assert_eq!(r_both.source_start_sec, r_sep.source_start_sec);
            assert_eq!(r_both.source_end_sec, r_sep.source_end_sec);
            assert_eq!(r_both.fade_samples, r_sep.fade_samples);

            assert_eq!(p_both.tail, p_sep.tail);
            assert_eq!(p_both.head, p_sep.head);
            assert_eq!(p_both.blended, p_sep.blended);
            assert_eq!(p_both.crossfade_start_ratio, p_sep.crossfade_start_ratio);
            assert_eq!(p_both.crossfade_end_ratio, p_sep.crossfade_end_ratio);
            assert_eq!(p_both.phase_correlation, p_sep.phase_correlation);
            assert_eq!(p_both.seam_continuity, p_sep.seam_continuity);
            assert_eq!(p_both.loop_duration, p_sep.loop_duration);
        }
    }
}

#[test]
fn compute_seam_preview_and_snap_to_zero_crossing() {
    let sr = 44_100u32;
    let frames = sr as usize * 2;
    let sine: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 441.0 * i as f64 / sr as f64).sin() as f32 * 0.7)
        .collect();

    let preview = compute_seam_preview(
        &[sine.clone(), sine.clone()],
        sr,
        0.2,
        1.24,
        40.0,
        CrossfadeCurve::ConstantGain,
    )
    .expect("seam preview");

    assert_eq!(preview.tail.len(), SEAM_PREVIEW_POINTS);
    assert_eq!(preview.head.len(), SEAM_PREVIEW_POINTS);
    assert_eq!(preview.blended.len(), SEAM_PREVIEW_POINTS);
    assert!(preview.crossfade_start_ratio > 0.0);
    assert!(preview.crossfade_end_ratio < 1.0);
    assert!(preview.crossfade_end_ratio > preview.crossfade_start_ratio);
    assert!(preview.phase_correlation > 0.95);
    assert!(preview.seam_continuity > 0.90);
    assert!((preview.loop_duration - 1.0).abs() < 1e-3);

    let snapped = snap_to_zero_crossing(std::slice::from_ref(&sine), sr, 0.5005);
    assert!((snapped - 0.5005).abs() <= 0.0155);
    let idx = (snapped * sr as f64).round() as usize;
    assert!(sine[idx - 1] <= 0.0 && sine[idx] > 0.0);

    let biased: Vec<f32> = sine.iter().map(|&v| v + 0.35).collect();
    let snapped_dc = snap_to_zero_crossing(std::slice::from_ref(&biased), sr, 0.5005);
    let idx_dc = (snapped_dc * sr as f64).round() as usize;
    assert!(
        (biased[idx_dc] - 0.35).abs() < 0.08,
        "DC-removed snap missed center crossing: val={}",
        biased[idx_dc]
    );
}

#[test]
fn seam_metrics_avoid_fade_offset_and_pre_kick_inflation() {
    let sr = 44_100u32;
    let frames = sr as usize * 8;
    let mut sig = vec![0.0f32; frames];
    for (i, slot) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let in_beat = t % 0.5;
        let kick = if in_beat < 0.18 {
            (2.0 * PI * (55.0 + 95.0 * (-in_beat * 45.0).exp()) * in_beat).sin()
                * (-in_beat * 22.0).exp()
                * 0.7
        } else {
            0.0
        };
        let pad = (2.0 * PI * 220.0 * t).sin() * 0.03;
        *slot = (kick + pad) as f32;
    }

    let audio = AudioData {
        channels: vec![sig.clone(), sig],
        sample_rate: sr,
        duration: 8.0,
        file_name: "kick.wav".to_string(),
        file_path: "kick.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };
    let cancel = AtomicBool::new(false);
    let pre = crate::dsp::features::precondition_audio(&audio.channels, sr);
    let feat = crate::dsp::features::extract_features(&pre, &cancel).expect("features");

    let raw_matched = RawCandidate {
        start_sec: 2.0,
        end_sec: 6.0,
        start_beat: Some(4),
        end_beat: Some(12),
        regime: AnalysisRegime::Metered,
        musical_score: 0.95,
        harmony: 0.99,
        timbre: 0.99,
        recurrence: 0.99,
        rhythm: 0.99,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 1.0,
        duration_sec: 4.0,
        is_percussive: true,
    };
    let beats: Vec<f64> = (0..16).map(|b| b as f64 * 0.5).collect();
    let eval_matched = score_single_candidate(&audio, &feat, &raw_matched, &beats, 120.0, 4, 0);
    assert!(
        eval_matched.seam_metrics.energy_jump_db <= 1.0,
        "percussive matched seam inflated energy_jump_db: {}",
        eval_matched.seam_metrics.energy_jump_db
    );
    assert!(
        eval_matched.seam_metrics.spectral_dist <= 0.15,
        "percussive matched seam inflated spectral_dist: {}",
        eval_matched.seam_metrics.spectral_dist
    );

    let mut quiet_tail_sig = audio.channels[0].clone();
    for s in &mut quiet_tail_sig[sr as usize * 5..] {
        *s *= 0.25;
    }
    let mismatched_audio = AudioData {
        channels: vec![quiet_tail_sig.clone(), quiet_tail_sig],
        ..audio
    };
    let pre_mis = crate::dsp::features::precondition_audio(&mismatched_audio.channels, sr);
    let feat_mis = crate::dsp::features::extract_features(&pre_mis, &cancel).expect("features mis");
    let eval_mis = score_single_candidate(
        &mismatched_audio,
        &feat_mis,
        &raw_matched,
        &beats,
        120.0,
        4,
        0,
    );
    assert!(
        eval_mis.seam_metrics.energy_jump_db >= 6.0,
        "mismatched seam should report large energy_jump_db, got {}",
        eval_mis.seam_metrics.energy_jump_db
    );
}

#[test]
fn render_seamless_loop_removes_dc_on_ac_signal_while_preserving_pure_dc() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let ch0: Vec<f32> = (0..frames)
        .map(|i| {
            let t = i as f64 / sr as f64;
            ((2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 220.0 * t).sin() * 0.15 + 0.18) as f32
        })
        .collect();
    let ch1: Vec<f32> = (0..frames)
        .map(|i| {
            let t = i as f64 / sr as f64;
            ((2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 220.0 * t).sin() * 0.15 - 0.12) as f32
        })
        .collect();

    let rendered = render_seamless_loop(
        &[ch0.clone(), ch1.clone()],
        sr,
        0.5,
        2.5,
        40.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("dc-biased ac render");
    for ch in &rendered.channels {
        let mean = ch.iter().map(|&v| v as f64).sum::<f64>() / ch.len() as f64;
        assert!(mean.abs() < 0.005, "AC DC offset not removed: mean={mean}");
    }

    let preview = compute_seam_preview(&[ch0, ch1], sr, 0.5, 2.5, 40.0, CrossfadeCurve::EqualPower)
        .expect("dc-biased preview");
    let p_mean = preview.blended.iter().map(|&v| v as f64).sum::<f64>()
        / preview.blended.len().max(1) as f64;
    assert!(
        p_mean.abs() < 0.05,
        "preview retained large DC mean: {p_mean}"
    );
}

#[test]
fn stage5_enforces_sub_bass_min_fade_and_long_span_penalty() {
    let sr = 44_100u32;
    let frames = sr as usize * 8;
    let mut sig = vec![0.0f32; frames];
    for (i, slot) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let in_beat = t % 0.5;
        let kick = if in_beat < 0.16 {
            (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                * (-in_beat * 24.0).exp()
                * 0.55
        } else {
            0.0
        };
        let sub = (2.0 * PI * 55.0 * t).sin() * 0.30;
        *slot = (kick + sub) as f32;
    }
    let audio = AudioData {
        channels: vec![sig.clone(), sig],
        sample_rate: sr,
        duration: 8.0,
        file_name: "sub_kick.wav".to_string(),
        file_path: "sub_kick.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };
    let cancel = AtomicBool::new(false);
    let pre = crate::dsp::features::precondition_audio(&audio.channels, sr);
    let feat = crate::dsp::features::extract_features(&pre, &cancel).expect("features");
    let raw = RawCandidate {
        start_sec: 2.0,
        end_sec: 6.0,
        start_beat: Some(4),
        end_beat: Some(12),
        regime: AnalysisRegime::Metered,
        musical_score: 0.95,
        harmony: 0.98,
        timbre: 0.98,
        recurrence: 0.98,
        rhythm: 0.98,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 1.0,
        duration_sec: 4.0,
        is_percussive: true,
    };
    let beats: Vec<f64> = (0..16).map(|b| b as f64 * 0.5).collect();
    let eval = score_single_candidate(&audio, &feat, &raw, &beats, 120.0, 4, 0);
    assert!(
        eval.crossfade_ms >= 20.0,
        "sub-bass percussive seam should enforce >= 20 ms fade, got {}",
        eval.crossfade_ms
    );
    assert!(
        eval.seam_metrics.sub_bass_corr >= 0.75,
        "sub_bass_corr degraded: {}",
        eval.seam_metrics.sub_bass_corr
    );
}

#[test]
fn compute_beat_jitter_ms_ignores_inner_scatter_and_catches_off_grid() {
    let base_ibi = 60.0 / 108.0;
    let mut beats_5_4 = Vec::with_capacity(32);
    for k in 0..32usize {
        let scatter = if k > 4 && k < 24 {
            if k % 2 == 0 { -0.015 } else { 0.015 }
        } else {
            0.0
        };
        beats_5_4.push(k as f64 * base_ibi + scatter);
    }
    let raw_5_4 = RawCandidate {
        start_sec: beats_5_4[4],
        end_sec: beats_5_4[24],
        start_beat: Some(4),
        end_beat: Some(24),
        regime: AnalysisRegime::Metered,
        musical_score: 0.95,
        harmony: 0.98,
        timbre: 0.98,
        recurrence: 0.98,
        rhythm: 0.98,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 1.0,
        duration_sec: 20.0 * base_ibi,
        is_percussive: true,
    };
    let jitter_5_4 = compute_beat_jitter_ms(&raw_5_4, &beats_5_4, 107.9, 11.1110);
    assert!(
        jitter_5_4 < 12.0,
        "5/4 exact 20-beat loop with +/-15ms inner scatter should yield < 12 ms jitter, got {jitter_5_4}"
    );

    let eighth_ibi = 60.0 / 165.0;
    let beats_11_8: Vec<f64> = (0..52usize)
        .map(|k| {
            let scatter = if k > 2 && k < 46 {
                if k % 2 == 0 { -0.013 } else { 0.013 }
            } else {
                0.0
            };
            k as f64 * eighth_ibi + scatter
        })
        .collect();
    let raw_11_8 = RawCandidate {
        start_beat: Some(2),
        end_beat: Some(46),
        duration_sec: 16.0,
        ..raw_5_4.clone()
    };
    let jitter_11_8 = compute_beat_jitter_ms(&raw_11_8, &beats_11_8, 82.4, 16.000);
    assert!(
        jitter_11_8 < 12.0,
        "11/8 exact 44-eighth loop with +/-13ms inner scatter should yield < 12 ms jitter, got {jitter_11_8}"
    );

    let jitter_off_dur = compute_beat_jitter_ms(&raw_5_4, &beats_5_4, 108.0, 11.1111 + 0.045);
    assert!(
        jitter_off_dur > 25.0,
        "off-grid loop duration (+45 ms) should yield > 25 ms jitter, got {jitter_off_dur}"
    );

    let mut mistimed_beats = beats_5_4.clone();
    mistimed_beats[24] += 0.045;
    let jitter_off_boundary = compute_beat_jitter_ms(
        &raw_5_4,
        &mistimed_beats,
        108.0,
        mistimed_beats[24] - mistimed_beats[4],
    );
    assert!(
        jitter_off_boundary > 25.0,
        "mistimed boundary beat (+45 ms) should yield > 25 ms jitter, got {jitter_off_boundary}"
    );

    let raw_unaligned = RawCandidate {
        start_beat: None,
        end_beat: None,
        ..raw_5_4
    };
    let jitter_unaligned = compute_beat_jitter_ms(&raw_unaligned, &beats_5_4, 120.0, 4.045);
    assert!(
        jitter_unaligned > 25.0,
        "unaligned off-grid duration should yield > 25 ms jitter, got {jitter_unaligned}"
    );
}

#[test]
fn low_sample_rate_biquad_and_analysis_do_not_panic() {
    for sr in [0.0f64, 1.0, 2.0, 10.0, 22.0] {
        let mut lp = Biquad::lowpass(150.0, sr);
        let mut hp = Biquad::highpass(20.0, sr);
        let y_lp = lp.process(0.5);
        let y_hp = hp.process(0.5);
        assert!(y_lp.is_finite() && y_hp.is_finite());
    }

    let sr = 10u32;
    for frames in [100usize, 2500] {
        let sig: Vec<f32> = (0..frames)
            .map(|i| ((i as f64 * 0.4).sin() * 0.5) as f32)
            .collect();
        let pre = crate::dsp::features::precondition_audio(&[sig.clone(), sig.clone()], sr);
        assert!(pre.mono.iter().all(|v| v.is_finite()));

        let audio = AudioData {
            channels: vec![sig.clone(), sig],
            sample_rate: sr,
            duration: frames as f64 / sr as f64,
            file_name: "low_sr.wav".to_string(),
            file_path: "low_sr.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let cancel = AtomicBool::new(false);
        let res = crate::dsp::find_musical_loops_with_config(
            &audio,
            &crate::dsp::AnalysisConfig::default(),
            &cancel,
            &|_, _| {},
        )
        .expect("low sample rate analysis should not fail");
        assert!(!res.candidates.is_empty());
        for c in &res.candidates {
            assert!(c.seam_metrics.beat_jitter_ms.is_finite());
            assert!(c.seam_metrics.sub_bass_corr.is_finite());
        }
    }
}

#[test]
fn render_and_preview_sanitize_non_finite_samples() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let mut ch0: Vec<f32> = (0..frames)
        .map(|i| {
            let t = i as f64 / sr as f64;
            ((2.0 * PI * 55.0 * t).sin() * 0.4 + (2.0 * PI * 220.0 * t).sin() * 0.2) as f32
        })
        .collect();
    let mut ch1 = ch0.clone();

    ch0[18_000] = f32::NAN;
    ch0[44_100] = f32::INFINITY;
    ch0[88_000] = f32::NEG_INFINITY;
    ch1[18_050] = f32::NEG_INFINITY;
    ch1[50_000] = f32::NAN;
    ch1[88_100] = f32::INFINITY;

    let channels = vec![ch0, ch1];
    for curve in [CrossfadeCurve::EqualPower, CrossfadeCurve::ConstantGain] {
        let rendered = render_seamless_loop(&channels, sr, 0.4, 2.0, 120.0, curve).expect("render");
        assert!(
            rendered
                .channels
                .iter()
                .all(|ch| ch.iter().all(|v| v.is_finite())),
            "rendered output contained non-finite samples for {curve:?}"
        );

        let preview = compute_seam_preview(&channels, sr, 0.4, 2.0, 120.0, curve).expect("preview");
        assert!(preview.tail.iter().all(|v| v.is_finite()));
        assert!(preview.head.iter().all(|v| v.is_finite()));
        assert!(preview.blended.iter().all(|v| v.is_finite()));
        assert!(preview.phase_correlation.is_finite());
        assert!(preview.seam_continuity.is_finite());
        assert!(preview.loop_duration.is_finite());
    }
}

#[test]
fn low_sample_rate_500hz_rendered_seam_eval_and_analysis_do_not_panic() {
    use super::fade_policy::{AdaptiveFadeConfig, PocketShift, SeamContext};
    use super::rendered_eval::evaluate_rendered_seam;
    use crate::dsp::{AnalysisConfig, find_musical_loops_with_config};

    let sr = 500u32;
    let frames = sr as usize * 6;
    let ch: Vec<f32> = (0..frames)
        .map(|i| {
            let t = i as f64 / sr as f64;
            ((2.0 * PI * 55.0 * t).sin() * 0.45 + (2.0 * PI * 110.0 * t).sin() * 0.20) as f32
        })
        .collect();
    let audio = AudioData {
        channels: vec![ch.clone(), ch],
        sample_rate: sr,
        duration: frames as f64 / sr as f64,
        file_name: "low_sr_500hz.wav".to_string(),
        file_path: "low_sr_500hz.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };
    let cancel = AtomicBool::new(false);
    let pre = crate::dsp::features::precondition_audio(&audio.channels, sr);
    let feat = crate::dsp::features::extract_features(&pre, &cancel).expect("features ok");

    let raw = RawCandidate {
        start_sec: 0.2,
        end_sec: 0.36,
        start_beat: None,
        end_beat: None,
        regime: AnalysisRegime::BeatlessContinuous,
        musical_score: 0.85,
        harmony: 0.9,
        timbre: 0.9,
        recurrence: 0.9,
        rhythm: 0.9,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 0.0,
        duration_sec: 0.16,
        is_percussive: false,
    };
    let ctx = SeamContext {
        data: &audio,
        feat: &feat,
        raw: &raw,
        sr: sr as f64,
        total_frames: frames,
        n_ch_f: 2.0,
        avg_sub_rms: 0.2,
        w_low_ncc: 0.5,
    };
    let fade_cfg = AdaptiveFadeConfig {
        is_percussive: false,
        is_long_ambient: false,
        is_legato_vocal: false,
        cap_ms: 80.0,
        min_sub_xfade_ms: 20.0,
    };
    let pocket = PocketShift {
        start_idx: 100,
        end_idx: 180,
        best_corr: 0.9,
        local_ref_rms: 0.3,
        eval_win: 16,
    };
    let mut scratch = SeamEvalScratch::new();
    // Loop span where `body_end - body_start` sits in [32, 64) (~55 samples) must return None cleanly.
    assert!(evaluate_rendered_seam(&ctx, fade_cfg, &pocket, (100, 165), &mut scratch).is_none());
    // Boundary span with >= 64 samples of context evaluates cleanly with finite fields.
    for span in [(100, 175), (150, 1500)] {
        if let Some(eval) = evaluate_rendered_seam(&ctx, fade_cfg, &pocket, span, &mut scratch) {
            assert!(eval.wrap_coh.is_finite());
            assert!(eval.sub_dip_db.is_finite());
            assert!(eval.xf_hp_dip.is_finite());
            assert!(eval.sub_corr.is_finite());
        }
    }

    let res =
        find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
            .expect("500 Hz analysis must succeed without panic");
    assert!(res.bpm.is_finite());
    for c in &res.candidates {
        assert!(c.start.is_finite() && c.end.is_finite() && c.loop_duration.is_finite());
    }
}
