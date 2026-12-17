use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::dsp::{AnalysisMode, CrossfadeCurve};

#[test]
fn dj_wrap_rms_leveling_and_onset_margin_work_at_44k_and_48k() -> Result<(), AppError> {
    let cancel = AtomicBool::new(false);
    for sr in [44_100u32, 48_000u32] {
        let total_sec = 14.0;
        let len = (sr as f64 * total_sec).round() as usize;
        let beat_sec = 0.5;
        let shift_sec = 0.022;
        let mut left = vec![0.0f32; len];
        let mut right = vec![0.0f32; len];
        for i in 0..len {
            let t = i as f64 / sr as f64;
            // Delay kicks in the tail by +22 ms to test negative-lag alignment from start_idx = 0.
            let t_k = if t >= 9.0 {
                (t - shift_sec).max(0.0)
            } else {
                t
            };
            let in_beat = t_k % beat_sec;
            let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
                * (-in_beat * 20.0).exp()
                * 0.30
                + (2.0 * PI * 900.0 * in_beat).sin() * (-in_beat * 220.0).exp() * 0.28;
            // Make tail 7 dB quieter than head to exercise capped RMS leveling.
            let level = if t >= 9.0 { 0.44 } else { 1.0 };
            let s_l = (kick + 0.14 * (2.0 * PI * 330.0 * t).sin()) * level;
            let s_r = (kick + 0.14 * (2.0 * PI * 330.0 * t + 1.1).sin()) * level;
            left[i] = s_l as f32;
            right[i] = s_r as f32;
        }
        let params = FullLoopRenderParams {
            strategy: FullLoopStrategy::EdgeWrap,
            start_sec: 0.0,
            end_sec: total_sec,
            crossfade_ms: 3000.0,
            curve: CrossfadeCurve::EqualPower,
            tail_ms: 2000.0,
            micro_stretch_ratio: 1.0,
        };
        let (rendered, _) = render_full_track_loop(&[left, right], sr, &params, &cancel)?;
        let n = rendered.frame_count();
        let max_allowed = 10.0f32.powf(-0.95 / 20.0);
        for ch in &rendered.channels {
            assert!((ch[0] - ch[n - 1]).abs() < 0.08);
            assert!(ch.iter().all(|&s| s.is_finite() && s.abs() <= max_allowed));
        }
        let fade_delta_ms = ((3.0 * sr as f64 - rendered.fade_samples as f64) / sr as f64) * 1000.0;
        assert!(
            (fade_delta_ms - 22.0).abs() <= 6.0,
            "sr={sr}: expected ~22 ms symmetric negative-lag onset alignment, got {fade_delta_ms:.2} ms"
        );
    }
    Ok(())
}

#[test]
fn tail_foldback_smooths_rhythmic_tail_without_double_trigger_or_length_drift()
-> Result<(), AppError> {
    let sr = 44_100u32;
    let body_sec = 8.0;
    let len = (sr as f64 * 10.0).round() as usize;
    let track: Vec<f32> = (0..len)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let in_beat = t % 0.5;
            let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
                * (-in_beat * 18.0).exp()
                * 0.40;
            let chord = 0.14 * (2.0 * PI * 220.0 * t).sin() + 0.12 * (2.0 * PI * 329.63 * t).sin();
            (kick + chord).clamp(-0.95, 0.95) as f32
        })
        .collect();
    let stereo = vec![track.clone(), track];
    let cancel = AtomicBool::new(false);
    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::TailFoldback,
        start_sec: 0.0,
        end_sec: body_sec,
        crossfade_ms: 40.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 1500.0,
        micro_stretch_ratio: 1.0,
    };

    let (rendered, _) = render_full_track_loop(&stereo, sr, &params, &cancel)?;
    assert_eq!(rendered.fade_samples, 0);
    assert!((rendered.duration - body_sec).abs() <= 0.001);

    let lo = (0.75 * sr as f64).round() as usize;
    let hi = (1.50 * sr as f64).round() as usize;
    let diff_sq: f64 = rendered.channels[0][lo..hi]
        .iter()
        .zip(&stereo[0][lo..hi])
        .map(|(&a, &b)| {
            let d = (a - b) as f64;
            d * d
        })
        .sum();
    let late_added_rms = (diff_sq / (hi - lo) as f64).sqrt();
    assert!(
        late_added_rms < 0.05,
        "folded rhythmic tail stayed too loud in late region (rms={late_added_rms:.4})"
    );

    let n = rendered.frame_count();
    let max_allowed = 10.0f32.powf(-0.95 / 20.0);
    assert!((rendered.channels[0][0] - rendered.channels[0][n - 1]).abs() < 0.05);
    assert!(
        rendered.channels[0]
            .iter()
            .all(|&s| s.is_finite() && s.abs() <= max_allowed)
    );
    Ok(())
}

#[test]
fn edge_wrap_finds_seamless_recurring_section_over_mismatched_intro_outro() -> Result<(), AppError>
{
    let sr = 44_100u32;
    let total_sec = 72.0; // Intro A (12s) + Main B (16s) + Bridge C (16s) + Main B' (16s) + Outro D (12s)
    let len = (sr as f64 * total_sec).round() as usize;
    let beat_sec = 0.5;
    let bar_sec = 2.0;
    let mut left = vec![0.0f32; len];
    let mut right = vec![0.0f32; len];

    for i in 0..len {
        let t = i as f64 / sr as f64;
        let in_beat = t % beat_sec;
        let in_bar = t % bar_sec;
        let kick_amp = if in_bar < beat_sec { 0.40 } else { 0.26 };
        let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
            * (-in_beat * 18.0).exp()
            * kick_amp;
        let (bass_hz, c1, c2, c3, kick_mix) = if t < 12.0 {
            // Intro A: sparse quiet Dm pad, no drums
            (73.42, 293.66, 349.23, 440.0, 0.0)
        } else if t < 28.0 || (44.0..60.0).contains(&t) {
            // Main Groove B and recurring Main Groove B' (identical Am groove at 12..28 & 44..60)
            let local_t = if t >= 44.0 { t - 32.0 } else { t };
            let bar = ((local_t - 12.0) / bar_sec).floor() as usize % 4;
            let freqs = match bar {
                0 => (55.0, 220.0, 261.63, 329.63),
                1 => (65.41, 261.63, 329.63, 392.00),
                2 => (73.42, 293.66, 349.23, 440.00),
                _ => (82.41, 329.63, 392.00, 493.88),
            };
            (freqs.0, freqs.1, freqs.2, freqs.3, 1.0)
        } else if t < 44.0 {
            // Bridge C: distinct F#m / B progression
            (92.50, 369.99, 440.0, 554.37, 0.6)
        } else {
            // Outro D: completely different Bbmaj7 ambient wash, incompatible with Intro A
            (58.27, 233.08, 293.66, 349.23, 0.0)
        };
        let sub = 0.26 * (2.0 * PI * bass_hz * t).sin();
        let pad_l = 0.09 * (2.0 * PI * c1 * t).sin()
            + 0.08 * (2.0 * PI * c2 * t).sin()
            + 0.08 * (2.0 * PI * c3 * t).sin();
        let pad_r = 0.09 * (2.0 * PI * c1 * t + 0.6).sin()
            + 0.08 * (2.0 * PI * c2 * t - 0.5).sin()
            + 0.08 * (2.0 * PI * c3 * t + 0.4).sin();
        left[i] = (kick * kick_mix + sub + pad_l).clamp(-0.92, 0.92) as f32;
        right[i] = (kick * kick_mix + sub + pad_r).clamp(-0.92, 0.92) as f32;
    }

    let audio = AudioData {
        channels: vec![left, right],
        sample_rate: sr,
        duration: total_sec,
        file_name: "full_loop_ssm_test.wav".to_string(),
        file_path: "full_loop_ssm_test.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::EdgeWrap,
        mode: AnalysisMode::Auto,
        tail_ms: 2000.0,
        enable_micro_stretch: true,
    };
    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(!res.candidates.is_empty());
    let best = &res.candidates[0];
    assert!(
        best.start >= 11.5 && best.end <= 60.5,
        "EdgeWrap should lock onto seamless Main B <-> Main B' (12..60 s) instead of mismatched Intro/Outro, got {:.2}..{:.2}s",
        best.start,
        best.end
    );
    assert!(
        best.diagnostics.harmony >= 0.90 && best.seam_metrics.sub_bass_corr >= 0.85,
        "expected genuine musical match (harmony={:.3}, sub_bass_corr={:.3})",
        best.diagnostics.harmony,
        best.seam_metrics.sub_bass_corr
    );
    assert!(
        best.crossfade_ms < 450.0,
        "genuine recurring match must stay a tight WSOLA seam, not a forced multi-bar DJ wrap (got {} ms)",
        best.crossfade_ms
    );
    Ok(())
}

#[test]
fn compute_full_loop_preview_matches_render_across_all_strategies() -> Result<(), AppError> {
    let sr = 44_100u32;
    let total_sec = 10.0;
    let len = (sr as f64 * total_sec).round() as usize;
    let mut left = vec![0.0f32; len];
    let mut right = vec![0.0f32; len];
    for i in 0..len {
        let t = i as f64 / sr as f64;
        let in_beat = t % 0.5;
        let kick = (2.0 * PI * 60.0 * in_beat).sin() * (-in_beat * 18.0).exp() * 0.28;
        let pad_l = 0.18 * (2.0 * PI * 220.0 * t).sin() + 0.12 * (2.0 * PI * 330.0 * t).sin();
        let pad_r =
            0.18 * (2.0 * PI * 220.0 * t + 0.5).sin() + 0.12 * (2.0 * PI * 330.0 * t - 0.4).sin();
        left[i] = (kick + pad_l) as f32;
        right[i] = (kick + pad_r) as f32;
    }
    let stereo = vec![left, right];
    let cancel = AtomicBool::new(false);

    let cases = [
        (
            "short_edge_wrap",
            FullLoopRenderParams {
                strategy: FullLoopStrategy::EdgeWrap,
                start_sec: 0.5,
                end_sec: 8.5,
                crossfade_ms: 45.0,
                curve: CrossfadeCurve::EqualPower,
                tail_ms: 1500.0,
                micro_stretch_ratio: 1.0,
            },
        ),
        (
            "micro_stretch_edge_wrap",
            FullLoopRenderParams {
                strategy: FullLoopStrategy::EdgeWrap,
                start_sec: 0.5,
                end_sec: 8.5,
                crossfade_ms: 45.0,
                curve: CrossfadeCurve::EqualPower,
                tail_ms: 1500.0,
                micro_stretch_ratio: 1.008,
            },
        ),
        (
            "dj_wrap_edge_wrap",
            FullLoopRenderParams {
                strategy: FullLoopStrategy::EdgeWrap,
                start_sec: 0.25,
                end_sec: 9.25,
                crossfade_ms: 2000.0,
                curve: CrossfadeCurve::EqualPower,
                tail_ms: 1500.0,
                micro_stretch_ratio: 1.0,
            },
        ),
        (
            "tail_foldback",
            FullLoopRenderParams {
                strategy: FullLoopStrategy::TailFoldback,
                start_sec: 0.25,
                end_sec: 8.0,
                crossfade_ms: 40.0,
                curve: CrossfadeCurve::EqualPower,
                tail_ms: 1500.0,
                micro_stretch_ratio: 1.0,
            },
        ),
        (
            "tail_foldback_eof",
            FullLoopRenderParams {
                strategy: FullLoopStrategy::TailFoldback,
                start_sec: 0.25,
                end_sec: total_sec,
                crossfade_ms: 40.0,
                curve: CrossfadeCurve::EqualPower,
                tail_ms: 1500.0,
                micro_stretch_ratio: 1.0,
            },
        ),
    ];

    for (label, params) in cases {
        let (_, expected) = render_full_track_loop(&stereo, sr, &params, &cancel)?;
        let actual = compute_full_loop_preview(&stereo, sr, &params, &cancel)?;

        assert_eq!(actual.tail.len(), expected.tail.len(), "{label}: tail len");
        assert_eq!(actual.head.len(), expected.head.len(), "{label}: head len");
        assert_eq!(
            actual.blended.len(),
            expected.blended.len(),
            "{label}: blended len"
        );
        for i in 0..expected.blended.len() {
            assert!(
                (actual.tail[i] - expected.tail[i]).abs() <= 1e-4,
                "{label}: tail[{i}] mismatch ({} vs {})",
                actual.tail[i],
                expected.tail[i]
            );
            assert!(
                (actual.head[i] - expected.head[i]).abs() <= 1e-4,
                "{label}: head[{i}] mismatch ({} vs {})",
                actual.head[i],
                expected.head[i]
            );
            assert!(
                (actual.blended[i] - expected.blended[i]).abs() <= 1e-4,
                "{label}: blended[{i}] mismatch ({} vs {})",
                actual.blended[i],
                expected.blended[i]
            );
        }
        assert!(
            (actual.crossfade_start_ratio - expected.crossfade_start_ratio).abs() <= 1e-9,
            "{label}: crossfade_start_ratio mismatch"
        );
        assert!(
            (actual.crossfade_end_ratio - expected.crossfade_end_ratio).abs() <= 1e-9,
            "{label}: crossfade_end_ratio mismatch"
        );
        assert!(
            (actual.phase_correlation - expected.phase_correlation).abs() <= 1e-4,
            "{label}: phase_correlation mismatch ({} vs {})",
            actual.phase_correlation,
            expected.phase_correlation
        );
        assert!(
            (actual.seam_continuity - expected.seam_continuity).abs() <= 1e-4,
            "{label}: seam_continuity mismatch ({} vs {})",
            actual.seam_continuity,
            expected.seam_continuity
        );
        assert!(
            (actual.loop_duration - expected.loop_duration).abs() <= 1e-6,
            "{label}: loop_duration mismatch ({} vs {})",
            actual.loop_duration,
            expected.loop_duration
        );
    }
    Ok(())
}
