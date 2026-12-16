use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::dsp::AnalysisMode;
use crate::dsp::key::KeyMode;

fn make_audio(channels: Vec<Vec<f32>>, sr: u32) -> AudioData {
    let duration = channels.first().map_or(0, Vec::len) as f64 / sr as f64;
    AudioData {
        channels,
        sample_rate: sr,
        duration,
        file_name: "full_loop_test.wav".to_string(),
        file_path: "full_loop_test.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    }
}

/// Synthesizes a 120 BPM 4/4 groove with clean phase-locked sub-bass (55 Hz), kick, and A-minor triad.
fn synth_metered_groove(sr: u32, dur_sec: f64) -> Vec<f32> {
    let len = (sr as f64 * dur_sec).round() as usize;
    let beat_sec = 0.5; // 120 BPM
    let bar_sec = 2.0; // 4/4
    (0..len)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let in_beat = t % beat_sec;
            let in_bar = t % bar_sec;
            let kick_amp = if in_bar < beat_sec { 0.42 } else { 0.28 };
            let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
                * (-in_beat * 18.0).exp()
                * kick_amp;
            let sub = 0.28 * (2.0 * PI * 55.0 * t).sin();
            let chord = 0.08 * (2.0 * PI * 220.0 * t).sin()
                + 0.07 * (2.0 * PI * 261.6256 * t).sin()
                + 0.07 * (2.0 * PI * 329.6276 * t).sin();
            (kick + sub + chord).clamp(-0.95, 0.95) as f32
        })
        .collect()
}

#[test]
fn tail_foldback_preserves_body_folds_reverb_tail_and_limits_peaks() -> Result<(), AppError> {
    let sr = 44_100u32;
    let body_sec = 20.0;
    let tail_sec = 2.0;
    let body = synth_metered_groove(sr, body_sec);
    let tail_len = (sr as f64 * tail_sec).round() as usize;

    // 2 s decaying reverb tail after the 20 s body (continuous phase from t = 20.0 s).
    let mut track = body;
    for i in 0..tail_len {
        let dt = i as f64 / sr as f64;
        let t = body_sec + dt;
        let env = (-dt * 1.6).exp();
        let rev = env
            * (0.35 * (2.0 * PI * 55.0 * t).sin()
                + 0.20 * (2.0 * PI * 220.0 * t).sin()
                + 0.16 * (2.0 * PI * 329.6276 * t).sin());
        track.push(rev as f32);
    }

    let audio = make_audio(vec![track.clone(), track.clone()], sr);
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::TailFoldback,
        mode: AnalysisMode::Rhythmic,
        tail_ms: 2000.0,
        enable_micro_stretch: false,
    };
    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(!res.candidates.is_empty());
    assert!(res.recommended_tail_ms >= 150.0);

    // Render exact 20 s body with 2 s reverb tail folded into opening 2 s.
    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::TailFoldback,
        start_sec: 0.0,
        end_sec: body_sec,
        crossfade_ms: 40.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.0,
    };
    let (rendered, preview) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;

    // Exact body length preserved within +/- 1 ms.
    assert!(
        (rendered.duration - body_sec).abs() <= 0.001,
        "expected exact 20.0 s body, got {:.6} s",
        rendered.duration
    );

    // Folded opening 2 s carries added reverb-tail energy compared to raw body opening.
    let head_len = (sr as f64 * 2.0).round() as usize;
    let diff_rms: f64 = rendered.channels[0][..head_len]
        .iter()
        .zip(&audio.channels[0][..head_len])
        .map(|(&a, &b)| {
            let d = (a - b) as f64;
            d * d
        })
        .sum::<f64>()
        / head_len as f64;
    assert!(
        diff_rms.sqrt() > 0.03,
        "expected folded reverb tail energy in opening 2 s, diff_rms={}",
        diff_rms.sqrt()
    );

    // Zero click across wrap boundary [end -> start].
    let last = rendered.channels[0][rendered.frame_count() - 1];
    let first = rendered.channels[0][0];
    assert!(
        (first - last).abs() < 0.05,
        "boundary jump too large: last={last}, first={first}"
    );

    // Peak <= -0.95 dBTP across entire rendered buffer.
    let max_allowed = 10.0f32.powf(-0.95 / 20.0);
    for ch in &rendered.channels {
        for &s in ch {
            assert!(s.is_finite());
            assert!(
                s.abs() <= max_allowed,
                "sample {s} exceeded -0.95 dBTP ({max_allowed})"
            );
        }
    }

    assert!(!preview.tail.is_empty());
    assert!(!preview.head.is_empty());
    assert!(!preview.blended.is_empty());
    assert!(preview.blended.iter().all(|v| v.is_finite()));

    // LoopTiming must map offset 0 directly to source_start_sec (fade_samples == 0 on TailFoldback).
    assert_eq!(rendered.fade_samples, 0);
    let timing = crate::dsp::LoopTiming::from_rendered(&rendered);
    assert!((timing.offset_to_source_sec(0.0) - 0.0).abs() < 1e-6);
    assert!((timing.source_sec_to_offset(0.0) - 0.0).abs() < 1e-6);
    Ok(())
}

#[test]
fn tail_foldback_eof_and_edge_cases_are_click_free_and_safe() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    let sine: Vec<f32> = (0..sr as usize * 2)
        .map(|i| (0.5 * (2.0 * PI * 110.0 * i as f64 / sr as f64).sin()) as f32)
        .collect();
    let stereo = vec![sine.clone(), sine];

    // EOF wrap (end_sec == duration, zero post-end samples) stays click-free and within ceiling.
    let eof_params = FullLoopRenderParams {
        strategy: FullLoopStrategy::TailFoldback,
        start_sec: 0.0,
        end_sec: 2.0,
        crossfade_ms: 40.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 500.0,
        micro_stretch_ratio: 1.0,
    };
    let (rendered, preview) = render_full_track_loop(&stereo, sr, &eof_params, &cancel)?;
    let last = rendered.channels[0][rendered.frame_count() - 1];
    let first = rendered.channels[0][0];
    assert!(
        (first - last).abs() < 0.05,
        "EOF foldback boundary jump too large: last={last}, first={first}"
    );
    assert!(!preview.blended.is_empty());

    // Ultra-short (< 0.6 s) and 2-sample clips never panic.
    let short_audio = make_audio(vec![vec![0.2f32; 512]; 2], sr);
    let short_res = find_full_track_loops(
        &short_audio,
        &FullLoopConfig {
            strategy: FullLoopStrategy::TailFoldback,
            ..FullLoopConfig::default()
        },
        &cancel,
        &|_, _| {},
    )?;
    assert_eq!(short_res.candidates.len(), 1);

    let tiny = vec![vec![0.1f32, -0.1]; 2];
    let (tiny_out, _) = render_full_track_loop(
        &tiny,
        sr,
        &FullLoopRenderParams {
            strategy: FullLoopStrategy::TailFoldback,
            start_sec: 0.0,
            end_sec: 2.0 / sr as f64,
            crossfade_ms: 20.0,
            curve: CrossfadeCurve::EqualPower,
            tail_ms: 200.0,
            micro_stretch_ratio: 1.0,
        },
        &cancel,
    )?;
    assert_eq!(tiny_out.frame_count(), 2);

    // Invalid ranges (start >= end, NaN/Inf) return InvalidRange cleanly.
    for bad in [
        FullLoopRenderParams {
            start_sec: 1.0,
            end_sec: 1.0,
            ..eof_params
        },
        FullLoopRenderParams {
            start_sec: f64::NAN,
            ..eof_params
        },
        FullLoopRenderParams {
            tail_ms: f64::INFINITY,
            ..eof_params
        },
    ] {
        let err = render_full_track_loop(&stereo, sr, &bad, &cancel);
        assert!(matches!(err, Err(AppError::InvalidRange(_))));
    }
    Ok(())
}

#[test]
fn edge_wrap_trims_silence_keeps_full_track_and_locks_phase() -> Result<(), AppError> {
    let sr = 44_100u32;
    let pad = vec![0.0f32; (sr as f64 * 1.5).round() as usize];
    let groove = synth_metered_groove(sr, 24.0);
    let mut track = Vec::with_capacity(pad.len() * 2 + groove.len());
    track.extend_from_slice(&pad);
    track.extend_from_slice(&groove);
    track.extend_from_slice(&pad);

    let audio = make_audio(vec![track.clone(), track], sr);
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::EdgeWrap,
        mode: AnalysisMode::Rhythmic,
        tail_ms: 2000.0,
        enable_micro_stretch: true,
    };

    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(
        (res.active_start_sec - 1.5).abs() <= 0.1,
        "expected active_start ~= 1.5 s, got {}",
        res.active_start_sec
    );
    assert!(
        (res.active_end_sec - 25.5).abs() <= 0.1,
        "expected active_end ~= 25.5 s, got {}",
        res.active_end_sec
    );
    assert!(!res.candidates.is_empty());

    let best = &res.candidates[0];
    let active_span = res.active_end_sec - res.active_start_sec;
    assert!(
        best.loop_duration >= active_span * 0.75,
        "expected >= 75% of active track ({:.2} s), got {:.2} s",
        active_span * 0.75,
        best.loop_duration
    );
    assert_eq!(best.seam_metrics.bar_phase_err, 0);
    assert!(
        best.seam_metrics.sub_bass_corr >= 0.85,
        "expected sub_bass_corr >= 0.85, got {}",
        best.seam_metrics.sub_bass_corr
    );
    assert!(
        best.seam_metrics.energy_jump_db <= 1.5,
        "expected energy_jump_db <= 1.5 dB, got {}",
        best.seam_metrics.energy_jump_db
    );

    // Render EdgeWrap with micro-stretch active (1.01x on final phrase).
    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::EdgeWrap,
        start_sec: best.start,
        end_sec: best.end,
        crossfade_ms: best.crossfade_ms,
        curve: best.curve,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.01,
    };
    let (rendered, preview) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;
    assert!(rendered.frame_count() > 0);
    assert!(
        rendered
            .channels
            .iter()
            .all(|c| c.iter().all(|s| s.is_finite()))
    );
    assert!(!preview.blended.is_empty());
    Ok(())
}

#[test]
fn beatless_ambient_pad_succeeds_in_both_strategies_with_valid_key() -> Result<(), AppError> {
    let sr = 44_100u32;
    let len = sr as usize * 6;
    // Steady C major ambient pad (C3, E3, G3, C4).
    let freqs = [130.8128f64, 164.8138, 195.9977, 261.6256];
    let pad: Vec<f32> = (0..len)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let swell = 0.8 + 0.2 * (2.0 * PI * 0.25 * t).sin();
            let sum: f64 = freqs.iter().map(|&f| (2.0 * PI * f * t).sin()).sum();
            (0.14 * swell * sum) as f32
        })
        .collect();
    let audio = make_audio(vec![pad.clone(), pad], sr);
    let cancel = AtomicBool::new(false);

    for strategy in [FullLoopStrategy::EdgeWrap, FullLoopStrategy::TailFoldback] {
        let cfg = FullLoopConfig {
            strategy,
            mode: AnalysisMode::Ambient,
            tail_ms: 1500.0,
            enable_micro_stretch: true,
        };
        let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
        assert!(!res.candidates.is_empty());
        assert_eq!(res.key.tonic, 0);
        assert_eq!(res.key.mode, KeyMode::Major);
        assert_eq!(res.key.camelot, "8B");

        let best = &res.candidates[0];
        let params = FullLoopRenderParams {
            strategy,
            start_sec: best.start,
            end_sec: best.end,
            crossfade_ms: best.crossfade_ms,
            curve: best.curve,
            tail_ms: res.recommended_tail_ms,
            micro_stretch_ratio: res.recommended_micro_stretch,
        };
        let (rendered, preview) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;
        assert!(rendered.frame_count() > 0);
        assert!(!preview.blended.is_empty());
    }
    Ok(())
}

#[test]
fn short_clip_and_cancellation_are_handled_safely() -> Result<(), AppError> {
    let sr = 44_100u32;
    let short = synth_metered_groove(sr, 1.5);
    let audio = make_audio(vec![short.clone(), short], sr);
    let cancel = AtomicBool::new(false);

    for strategy in [FullLoopStrategy::EdgeWrap, FullLoopStrategy::TailFoldback] {
        let cfg = FullLoopConfig {
            strategy,
            ..FullLoopConfig::default()
        };
        let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
        assert!(!res.candidates.is_empty());
        let best = &res.candidates[0];
        let params = FullLoopRenderParams {
            strategy,
            start_sec: best.start,
            end_sec: best.end,
            crossfade_ms: best.crossfade_ms,
            curve: best.curve,
            tail_ms: 500.0,
            micro_stretch_ratio: 1.0,
        };
        let (rendered, _) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;
        assert!(rendered.frame_count() > 0);
    }

    let cancelled = AtomicBool::new(true);
    let err_find =
        find_full_track_loops(&audio, &FullLoopConfig::default(), &cancelled, &|_, _| {});
    assert!(matches!(err_find, Err(AppError::Cancelled)));

    let err_render = render_full_track_loop(
        &audio.channels,
        sr,
        &FullLoopRenderParams {
            strategy: FullLoopStrategy::TailFoldback,
            start_sec: 0.0,
            end_sec: 1.0,
            crossfade_ms: 30.0,
            curve: CrossfadeCurve::EqualPower,
            tail_ms: 500.0,
            micro_stretch_ratio: 1.0,
        },
        &cancelled,
    );
    assert!(matches!(err_render, Err(AppError::Cancelled)));
    Ok(())
}
