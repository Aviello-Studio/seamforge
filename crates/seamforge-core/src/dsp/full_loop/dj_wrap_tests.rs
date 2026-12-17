use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::dsp::{AnalysisMode, CrossfadeCurve};

fn make_audio(channels: Vec<Vec<f32>>, sr: u32) -> AudioData {
    let duration = channels.first().map_or(0, Vec::len) as f64 / sr as f64;
    AudioData {
        channels,
        sample_rate: sr,
        duration,
        file_name: "full_loop_wrap_test.wav".to_string(),
        file_path: "full_loop_wrap_test.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    }
}

fn synth_groove(sr: u32, dur_sec: f64) -> Vec<f32> {
    let len = (sr as f64 * dur_sec).round() as usize;
    let beat_sec = 0.5;
    let bar_sec = 2.0;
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
fn edge_wrap_skips_quiet_fade_in_and_fade_out_for_full_energy_seam() -> Result<(), AppError> {
    let sr = 44_100u32;
    let total_sec = 28.0;
    let mut track = synth_groove(sr, total_sec);
    let fade_frames = (sr as f64 * 4.0).round() as usize;
    let len = track.len();
    for i in 0..fade_frames {
        let g = 0.015 + 0.985 * (i as f64 / fade_frames as f64).powi(2);
        track[i] = (track[i] as f64 * g) as f32;
        track[len - 1 - i] = (track[len - 1 - i] as f64 * g) as f32;
    }

    let audio = make_audio(vec![track.clone(), track], sr);
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::EdgeWrap,
        mode: AnalysisMode::Rhythmic,
        tail_ms: 2000.0,
        enable_micro_stretch: true,
    };
    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(!res.candidates.is_empty());
    let best = &res.candidates[0];
    assert!(
        best.start >= 2.0,
        "EdgeWrap should skip quiet fade-in tip (got start={:.2}s)",
        best.start
    );
    assert!(
        best.end <= total_sec - 2.0,
        "EdgeWrap should skip quiet fade-out tail (got end={:.2}s)",
        best.end
    );
    assert_eq!(best.seam_metrics.bar_phase_err, 0);
    assert!(
        best.seam_metrics.energy_jump_db <= 2.5,
        "expected smooth energy continuity, got {:.2} dB",
        best.seam_metrics.energy_jump_db
    );
    Ok(())
}

#[test]
fn edge_wrap_promotes_distinct_intro_outro_song_to_beat_locked_dj_wrap() -> Result<(), AppError> {
    let sr = 44_100u32;
    let total_sec = 24.0;
    let len = (sr as f64 * total_sec).round() as usize;
    let beat_sec = 0.5;
    let mut track = vec![0.0f32; len];
    for (i, dst) in track.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let in_beat = t % beat_sec;
        let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
            * (-in_beat * 18.0).exp()
            * 0.38;
        let chord = if t < 12.0 {
            0.14 * (2.0 * PI * 220.0 * t).sin()
                + 0.11 * (2.0 * PI * 261.6256 * t).sin()
                + 0.10 * (2.0 * PI * 329.6276 * t).sin()
        } else {
            0.14 * (2.0 * PI * 174.6141 * t).sin()
                + 0.12 * (2.0 * PI * 440.0 * t).sin()
                + 0.12 * (2.0 * PI * 659.2551 * t).sin()
                + 0.08 * (2.0 * PI * 1046.5 * t).sin()
        };
        *dst = (kick + chord).clamp(-0.95, 0.95) as f32;
    }

    let audio = make_audio(vec![track.clone(), track], sr);
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::EdgeWrap,
        mode: AnalysisMode::Rhythmic,
        tail_ms: 2000.0,
        enable_micro_stretch: true,
    };
    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    let best = &res.candidates[0];
    assert!(
        best.crossfade_ms >= 1500.0,
        "distinct intro/outro must promote to multi-bar DJ wrap (>= 1500 ms), got {} ms",
        best.crossfade_ms
    );
    assert!(
        (res.recommended_micro_stretch - 1.0).abs() < 1e-6,
        "DJ-wrap must skip micro-stretch to keep outro/intro tempo-locked, got {}",
        res.recommended_micro_stretch
    );

    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::EdgeWrap,
        start_sec: best.start,
        end_sec: best.end,
        crossfade_ms: best.crossfade_ms,
        curve: best.curve,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.015,
    };
    let (rendered, preview) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;
    let (rendered_dry, _) = render_full_track_loop(
        &audio.channels,
        sr,
        &FullLoopRenderParams {
            micro_stretch_ratio: 1.0,
            ..params
        },
        &cancel,
    )?;
    assert_eq!(rendered.frame_count(), rendered_dry.frame_count());
    let ch = &rendered.channels[0];
    let last = ch[ch.len() - 1];
    let first = ch[0];
    assert!(
        (first - last).abs() < 0.08,
        "DJ-wrap loop boundary jump too large: last={last}, first={first}"
    );
    let max_allowed = 10.0f32.powf(-0.95 / 20.0);
    assert!(ch.iter().all(|&s| s.is_finite() && s.abs() <= max_allowed));
    assert!(!preview.blended.is_empty());
    Ok(())
}

/// Synthesizes a 120 BPM 4/4 stereo song cycling `Am - F - C - G` (1 bar per chord, 8 s phrase)
/// with distinct intro/outro upper harmonics so DJ wrap promotes and locks chord phase + beat grid.
fn synth_four_bar_chord_song(sr: u32, bars: usize) -> (Vec<f32>, Vec<f32>) {
    let beat_sec = 0.5;
    let bar_sec = 2.0;
    let total_sec = bars as f64 * bar_sec;
    let len = (sr as f64 * total_sec).round() as usize;
    let chords: [[f64; 4]; 4] = [
        [110.00, 220.00, 261.63, 329.63], // Am
        [87.31, 174.61, 220.00, 261.63],  // F
        [130.81, 261.63, 329.63, 392.00], // C
        [98.00, 196.00, 246.94, 293.66],  // G
    ];
    let mut left = vec![0.0f32; len];
    let mut right = vec![0.0f32; len];
    let half_sec = total_sec * 0.5;
    for i in 0..len {
        let t = i as f64 / sr as f64;
        let in_beat = t % beat_sec;
        let in_bar = t % bar_sec;
        let bar_idx = (t / bar_sec).floor() as usize;
        let notes = chords[bar_idx % 4];
        let kick_amp = if in_bar < beat_sec { 0.44 } else { 0.30 };
        let kick = (2.0 * PI * (55.0 + 75.0 * (-in_beat * 36.0).exp()) * in_beat).sin()
            * (-in_beat * 18.0).exp()
            * kick_amp
            + (2.0 * PI * 900.0 * in_beat).sin() * (-in_beat * 220.0).exp() * 0.18;
        let bass = 0.22 * (2.0 * PI * notes[0] * t).sin();
        let pad_l = 0.08 * (2.0 * PI * notes[1] * t).sin()
            + 0.07 * (2.0 * PI * notes[2] * t).sin()
            + 0.07 * (2.0 * PI * notes[3] * t).sin();
        let pad_r = 0.08 * (2.0 * PI * notes[1] * t + 0.8).sin()
            + 0.07 * (2.0 * PI * (notes[2] * 1.002) * t).sin()
            + 0.07 * (2.0 * PI * notes[3] * t - 0.7).sin();
        // Distinct upper shimmer in second half prevents false `exact_match` scissor cut.
        let shimmer = if t >= half_sec {
            0.09 * (2.0 * PI * (notes[3] * 2.0) * t).sin()
                + 0.06 * (2.0 * PI * (notes[2] * 3.0) * t).sin()
        } else {
            0.0
        };
        left[i] = (kick + bass + pad_l + shimmer).clamp(-0.92, 0.92) as f32;
        right[i] = (kick + bass + pad_r - 0.5 * shimmer).clamp(-0.92, 0.92) as f32;
    }
    (left, right)
}

#[test]
fn edge_wrap_four_bar_chord_progression_locks_beat_grid_and_chord_phase() -> Result<(), AppError> {
    let sr = 44_100u32;
    let (left, right) = synth_four_bar_chord_song(sr, 16);
    let audio = make_audio(vec![left, right], sr);
    let cancel = AtomicBool::new(false);
    let cfg = FullLoopConfig {
        strategy: FullLoopStrategy::EdgeWrap,
        mode: AnalysisMode::Rhythmic,
        tail_ms: 2000.0,
        enable_micro_stretch: true,
    };

    let res = find_full_track_loops(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(!res.candidates.is_empty());
    let best = &res.candidates[0];
    assert!(
        best.crossfade_ms >= 1500.0,
        "expected multi-bar DJ wrap, got {} ms",
        best.crossfade_ms
    );
    assert_eq!(best.seam_metrics.bar_phase_err, 0);
    assert!(
        best.seam_metrics.beat_jitter_ms < 10.0,
        "DJ-wrap beat jitter must stay < 10 ms (zero WSOLA stumble), got {:.2} ms",
        best.seam_metrics.beat_jitter_ms
    );

    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::EdgeWrap,
        start_sec: best.start,
        end_sec: best.end,
        crossfade_ms: best.crossfade_ms,
        curve: best.curve,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.0,
    };
    let (rendered, _) = render_full_track_loop(&audio.channels, sr, &params, &cancel)?;

    // Rendered loop duration must land on an integer 0.5 s beat grid within < 10 ms.
    let beat_sec = 0.5;
    let beats_exact = rendered.duration / beat_sec;
    let grid_err_ms = (beats_exact - beats_exact.round()).abs() * beat_sec * 1000.0;
    assert!(
        grid_err_ms < 10.0,
        "rendered wrap duration {:.4}s drifted {:.2} ms off 120 BPM beat grid",
        rendered.duration,
        grid_err_ms
    );

    // Chord phase at `tail_start = end - wrap` must match chord phase at `start` (mod 4 bars).
    let bar_sec = 2.0;
    let wrap_sec = rendered.fade_samples as f64 / sr as f64;
    let head_chord_idx = (rendered.source_start_sec / bar_sec).round() as usize % 4;
    let tail_chord_idx = ((rendered.source_end_sec - wrap_sec) / bar_sec).round() as usize % 4;
    assert_eq!(
        tail_chord_idx, head_chord_idx,
        "chord phase mismatch across wrap: tail_bar%4={tail_chord_idx} vs head_bar%4={head_chord_idx}"
    );
    Ok(())
}

fn tone_magnitude(samples: &[f32], sr: f64, freq_hz: f64) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    let w = 2.0 * PI * freq_hz / sr;
    for (i, &s) in samples.iter().enumerate() {
        let phase = w * i as f64;
        re += s as f64 * phase.cos();
        im += s as f64 * phase.sin();
    }
    2.0 * (re * re + im * im).sqrt() / samples.len() as f64
}

fn slice_window(buf: &[f32], fade: usize, win: usize, frac: f64) -> &[f32] {
    let c = ((fade as f64 * frac).round() as usize).min(buf.len() - win);
    let lo = c.saturating_sub(win / 2);
    &buf[lo..(lo + win).min(buf.len())]
}

#[test]
fn stereo_mid_side_vocal_handoff_separates_center_vocals_without_clicks() -> Result<(), AppError> {
    let sr = 44_100u32;
    let total_sec = 16.0;
    let len = (sr as f64 * total_sec).round() as usize;
    let mut left = vec![0.0f32; len];
    let mut right = vec![0.0f32; len];
    let in_vocal_hz = 1350.0;
    let out_vocal_hz = 700.0;

    for i in 0..len {
        let t = i as f64 / sr as f64;
        let sub = 0.20 * (2.0 * PI * 65.0 * t).sin();
        let side_pad = 0.16 * (2.0 * PI * 440.0 * t + 0.9).sin();
        let air = 0.04 * (2.0 * PI * 4200.0 * t + 1.3).sin();
        // Incoming center vocal in head [0..6 s]; outgoing center vocal in tail [10..16 s].
        let vocal = if t < 6.0 {
            0.20 * (2.0 * PI * in_vocal_hz * t + 0.5).sin()
        } else if t >= 10.0 {
            0.20 * (2.0 * PI * out_vocal_hz * t).sin()
        } else {
            0.0
        };
        left[i] = (sub + vocal + side_pad + air) as f32;
        right[i] = (sub + vocal - side_pad + air) as f32;
    }

    let cancel = AtomicBool::new(false);
    let params = FullLoopRenderParams {
        strategy: FullLoopStrategy::EdgeWrap,
        start_sec: 0.0,
        end_sec: total_sec,
        crossfade_ms: 4000.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.0,
    };
    let (rendered, _) = render_full_track_loop(&[left, right], sr, &params, &cancel)?;
    let (fade, n) = (rendered.fade_samples, rendered.frame_count());
    let wrap_start = n - fade;
    let mid: Vec<f32> = rendered.channels[0][wrap_start..]
        .iter()
        .zip(&rendered.channels[1][wrap_start..])
        .map(|(&l, &r)| 0.5 * (l + r))
        .collect();
    let side: Vec<f32> = rendered.channels[0][wrap_start..]
        .iter()
        .zip(&rendered.channels[1][wrap_start..])
        .map(|(&l, &r)| 0.5 * (l - r))
        .collect();

    let win = (0.10 * sr as f64).round() as usize;
    let (out_early, out_mid, out_late) = (
        tone_magnitude(slice_window(&mid, fade, win, 0.20), sr as f64, out_vocal_hz),
        tone_magnitude(slice_window(&mid, fade, win, 0.50), sr as f64, out_vocal_hz),
        tone_magnitude(slice_window(&mid, fade, win, 0.80), sr as f64, out_vocal_hz),
    );
    let (in_early, in_mid, in_late) = (
        tone_magnitude(slice_window(&mid, fade, win, 0.20), sr as f64, in_vocal_hz),
        tone_magnitude(slice_window(&mid, fade, win, 0.50), sr as f64, in_vocal_hz),
        tone_magnitude(slice_window(&mid, fade, win, 0.80), sr as f64, in_vocal_hz),
    );

    // Clean vocal separation at edges + constant-power handoff at midpoint (no hollow dip).
    assert!(out_early > 0.15 && out_late < out_early * 0.05);
    assert!(in_late > 0.15 && in_early < in_late * 0.05);
    let mid_combined = (out_mid * out_mid + in_mid * in_mid).sqrt();
    let ref_level = 0.5 * (out_early + in_late);
    assert!(
        mid_combined >= ref_level * 0.78 && out_mid > 0.09 && in_mid > 0.09,
        "center-mid handoff must stay constant-power without hollow dip: out_mid={out_mid:.4}, in_mid={in_mid:.4}, ref={ref_level:.4}"
    );
    assert!(tone_magnitude(slice_window(&side, fade, win, 0.50), sr as f64, 440.0) > 0.12);

    let max_allowed = 10.0f32.powf(-0.95 / 20.0);
    for ch in &rendered.channels {
        assert!((ch[0] - ch[n - 1]).abs() < 0.08);
        assert!((ch[wrap_start] - ch[wrap_start - 1]).abs() < 0.08);
        assert!(ch.iter().all(|&s| s.is_finite() && s.abs() <= max_allowed));
    }
    Ok(())
}
