#![cfg(feature = "live-seamforge")]

use std::error::Error;
use std::f64::consts::{PI, TAU};
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use hound::WavReader;
use rustfft::{FftPlanner, num_complex::Complex};
use seamforge_core::audio_io::{WavFormat, export_wav_bytes};
use seamforge_core::dsp::{
    FullLoopConfig, FullLoopRenderParams, FullLoopStrategy, LoopCandidate, MashupConfig,
    MashupRenderParams, MashupRole, RenderedLoop, TransitionConfig, TransitionRenderParams,
    TransitionStyle, analyze_mashup, analyze_transition, find_full_track_loops,
    key::{KeyMode, estimate_key_from_audio, format_camelot},
    loudness::{apply_soft_limiter, compute_loudness_match_gain, integrated_lufs},
    mashup::PREVIEW_POINTS,
    render_full_track_loop, render_mashup, render_transition,
    stretch::time_stretch_pitch_shift,
};
use seamforge_core::model::AudioData;

type TestResult = Result<(), Box<dyn Error>>;
const NO_PROG: fn(f32, seamforge_core::dsp::AnalysisStage) = |_, _| {};

fn midi_hz(m: i32) -> f64 {
    440.0 * 2.0f64.powf((m - 69) as f64 / 12.0)
}

fn peak_db(channels: &[Vec<f32>]) -> f64 {
    let mut peak = 0.0f64;
    for s in channels.iter().flatten().copied() {
        assert!(s.is_finite(), "audio buffer contains NaN/Inf");
        peak = peak.max((s as f64).abs());
    }
    20.0 * peak.max(1e-12).log10()
}

fn stereo_corr(a: &[f32], b: &[f32]) -> f64 {
    let (num, d0, d1) = a
        .iter()
        .zip(b)
        .fold((0.0, 0.0, 0.0), |(n, x, y), (&u, &v)| {
            let (uf, vf) = (u as f64, v as f64);
            (n + uf * vf, x + uf * uf, y + vf * vf)
        });
    num / (d0 * d1).sqrt().max(1e-12)
}

fn dominant_freq_hz(samples: &[f32], sr: u32) -> f64 {
    let n_fft = 16_384usize
        .min(samples.len().next_power_of_two() / 2)
        .max(1024);
    let s0 = samples.len().saturating_sub(n_fft) / 2;
    let mut buf: Vec<Complex<f32>> = (0..n_fft)
        .map(|i| {
            let w = 0.5 - 0.5 * (TAU * i as f64 / n_fft as f64).cos();
            Complex::new((samples[s0 + i] as f64 * w) as f32, 0.0)
        })
        .collect();
    FftPlanner::<f32>::new()
        .plan_fft_forward(n_fft)
        .process(&mut buf);
    let best_k = buf[1..n_fft / 2]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.norm_sqr().total_cmp(&b.1.norm_sqr()))
        .map_or(1, |(k, _)| k + 1);
    best_k as f64 * sr as f64 / n_fft as f64
}

fn verify_wav(rendered: &RenderedLoop, check_ceiling: bool) -> TestResult {
    if check_ceiling {
        assert!(peak_db(&rendered.channels) <= -0.95);
    }
    let bytes = export_wav_bytes(&rendered.channels, rendered.sample_rate, WavFormat::Pcm24)?;
    let reader = WavReader::new(Cursor::new(bytes))?;
    let s = reader.spec();
    assert_eq!(
        (s.sample_rate, s.channels as usize, reader.len() as usize),
        (
            rendered.sample_rate,
            rendered.channels.len(),
            rendered.frame_count() * rendered.channels.len()
        )
    );
    Ok(())
}

fn make_audio(ch: Vec<Vec<f32>>, sr: u32, name: &str) -> Result<AudioData, Box<dyn Error>> {
    let n = name.to_string();
    Ok(AudioData::from_planar(
        ch,
        sr,
        n.clone(),
        n,
        "WAV".into(),
        Some(24),
    )?)
}

fn synth_metered_minor(
    name: &str,
    sr: u32,
    duration_sec: f64,
    bpm: f64,
    tonic_midi: i32,
    with_vocal: bool,
) -> Result<AudioData, Box<dyn Error>> {
    let (n, ibi) = ((sr as f64 * duration_sec).round() as usize, 60.0 / bpm);
    let chord = [0, 3, 7, 12].map(|iv| midi_hz(tonic_midi + iv));
    let scale = [0, 3, 5, 7, 10, 12];
    let (mut left, mut right, mut mel_phase) = (vec![0.0f32; n], vec![0.0f32; n], 0.0f64);

    for i in 0..n {
        let t = i as f64 / sr as f64;
        let bp = t % ibi;
        let beat_idx = (t / ibi).floor() as usize;
        let accent = if beat_idx.is_multiple_of(4) {
            1.25
        } else {
            0.90
        };
        let kick = 0.36
            * accent
            * (-bp * 24.0).exp()
            * (TAU * (55.0 + 70.0 * (-bp * 40.0).exp()) * bp).sin();
        let (mut pad_l, mut pad_r) = (0.0, 0.0);
        for (idx, &f) in chord.iter().enumerate() {
            let w = if idx == 0 { 0.16 } else { 0.11 };
            pad_l += w * (TAU * f * t).sin();
            pad_r += w * (TAU * f * t + 0.3 * idx as f64).sin();
        }
        let extra = if with_vocal {
            let f0 = midi_hz(tonic_midi + 12 + scale[beat_idx % scale.len()])
                * (1.0 + 0.008 * (TAU * 5.5 * t).sin());
            mel_phase += TAU * f0 / sr as f64;
            0.22 * (PI * (bp / ibi)).sin().powf(0.5)
                * (0.60 * mel_phase.sin() + 0.30 * (2.0 * mel_phase).sin())
        } else {
            0.12 * (TAU * midi_hz(tonic_midi - 24) * t).sin()
        };
        left[i] = (kick + pad_l + extra) as f32;
        right[i] = (kick + pad_r + extra) as f32;
    }
    make_audio(vec![left, right], sr, name)
}

#[test]
fn key_detection_all_24_major_and_minor_scales() -> TestResult {
    let (sr, cancel, n) = (22_050u32, AtomicBool::new(false), 22_050 * 4);
    let mut exact = 0usize;
    for tonic in 0..12u8 {
        for mode in [KeyMode::Major, KeyMode::Minor] {
            let (base, third) = (
                60 + tonic as i32,
                if mode == KeyMode::Major { 4 } else { 3 },
            );
            let roots = [base, base + 5, base + 7, base];
            let mono: Vec<f32> = (0..n)
                .map(|i| {
                    let t = i as f64 / sr as f64;
                    let root = roots[(t as usize).min(3)];
                    [0, third, 7]
                        .into_iter()
                        .map(|iv| {
                            let f = midi_hz(root + iv);
                            0.22 * (TAU * f * t).sin() + 0.08 * (TAU * 2.0 * f * t).sin()
                        })
                        .sum::<f64>() as f32
                })
                .collect();
            let key = estimate_key_from_audio(&[mono], sr, &cancel)?;
            assert_eq!(key.camelot, format_camelot(key.tonic, key.mode));
            exact += usize::from(key.tonic == tonic && key.mode == mode);
        }
    }
    assert!(
        exact >= 23,
        "expected >= 23/24 exact scales, got {exact}/24"
    );
    Ok(())
}

#[test]
fn stretch_pitch_and_loudness_roundtrip() -> TestResult {
    let (sr, cancel, n) = (44_100u32, AtomicBool::new(false), 44_100 * 4);
    let (mut left, mut right) = (vec![0.0f32; n], vec![0.0f32; n]);
    for i in 0..n {
        let (t, bp) = (i as f64 / sr as f64, (i as f64 / sr as f64) % 0.5);
        let tone = 0.35 * (TAU * 440.0 * t).sin();
        let click = if bp < 0.01 {
            0.25 * (-bp * 300.0).exp() * (TAU * 1800.0 * bp).sin()
        } else {
            0.0
        };
        left[i] = (tone + click) as f32;
        right[i] = (tone * 0.96 + click) as f32;
    }
    let src = vec![left, right];

    for ratio in [0.90, 1.12] {
        let out = time_stretch_pitch_shift(&src, sr, ratio, 0.0, &cancel)?;
        let expected = (n as f64 / ratio).round();
        assert!((out[0].len() as f64 - expected).abs() / expected < 0.01);
        assert!(stereo_corr(&out[0], &out[1]) >= 0.90);
        assert!((dominant_freq_hz(&out[0], sr) - 440.0).abs() < 10.0);
    }
    for semi in [2.0, -3.0] {
        let mut out = time_stretch_pitch_shift(&src, sr, 1.0, semi, &cancel)?;
        assert!((out[0].len() as f64 - n as f64).abs() / (n as f64) < 0.01);
        assert!(stereo_corr(&out[0], &out[1]) >= 0.90);
        assert!((dominant_freq_hz(&out[0], sr) - 440.0 * 2.0f64.powf(semi / 12.0)).abs() < 15.0);
        let lufs = integrated_lufs(&out, sr);
        assert!(lufs.is_finite() && lufs > -40.0);
        let gain = compute_loudness_match_gain(lufs, -6.0, 12.0, 12.0);
        out.iter_mut()
            .for_each(|ch| ch.iter_mut().for_each(|s| *s *= gain));
        apply_soft_limiter(&mut out, sr, -1.0);
        assert!(peak_db(&out) <= -0.95);
    }
    Ok(())
}

fn full_p(
    strategy: FullLoopStrategy,
    c: &LoopCandidate,
    tail_ms: f64,
    ratio: f64,
) -> FullLoopRenderParams {
    FullLoopRenderParams {
        strategy,
        start_sec: c.start,
        end_sec: c.end,
        crossfade_ms: c.crossfade_ms,
        curve: c.curve,
        tail_ms,
        micro_stretch_ratio: ratio,
    }
}

#[test]
fn full_track_loop_edge_wrap_and_tail_foldback_export() -> TestResult {
    let (sr, cancel) = (44_100u32, AtomicBool::new(false));
    let core = synth_metered_minor("core", sr, 16.0, 120.0, 60, false)?;
    let pad = (sr as f64 * 1.2) as usize;
    let padded_ch = core
        .channels
        .iter()
        .map(|ch| [vec![0.0; pad], ch.clone(), vec![0.0; pad]].concat())
        .collect();
    let padded = make_audio(padded_ch, sr, "padded.wav")?;

    let edge_res = find_full_track_loops(&padded, &FullLoopConfig::default(), &cancel, &NO_PROG)?;
    assert!(edge_res.active_start_sec >= 0.9 && edge_res.active_end_sec <= 17.5);
    let eb = &edge_res.candidates[0];
    assert!(eb.loop_duration >= (edge_res.active_end_sec - edge_res.active_start_sec) * 0.75);
    assert!(eb.seam_metrics.sub_bass_corr >= 0.85 && eb.seam_metrics.energy_jump_db.abs() <= 1.5);
    let ep = full_p(
        FullLoopStrategy::EdgeWrap,
        eb,
        edge_res.recommended_tail_ms,
        edge_res.recommended_micro_stretch,
    );
    verify_wav(
        &render_full_track_loop(&padded.channels, sr, &ep, &cancel)?.0,
        false,
    )?;

    let body = synth_metered_minor("body", sr, 20.0, 120.0, 60, false)?;
    let tail_sig: Vec<f32> = (0..(sr as usize * 2))
        .map(|k| {
            let t = k as f64 / sr as f64;
            (0.20 * (-t * 2.2).exp() * (TAU * 261.63 * t).sin()) as f32
        })
        .collect();
    let tail_ch = body
        .channels
        .iter()
        .map(|ch| [ch.as_slice(), tail_sig.as_slice()].concat())
        .collect();
    let tail_track = make_audio(tail_ch, sr, "tail.wav")?;
    let tail_cfg = FullLoopConfig {
        strategy: FullLoopStrategy::TailFoldback,
        ..FullLoopConfig::default()
    };
    let tail_res = find_full_track_loops(&tail_track, &tail_cfg, &cancel, &NO_PROG)?;
    let tb = &tail_res.candidates[0];
    let tp = full_p(
        FullLoopStrategy::TailFoldback,
        tb,
        tail_res.recommended_tail_ms,
        1.0,
    );
    let (tail_rendered, _) = render_full_track_loop(&tail_track.channels, sr, &tp, &cancel)?;
    assert!((tail_rendered.duration - (tb.end - tb.start)).abs() < 0.05);
    verify_wav(&tail_rendered, true)
}

#[test]
fn dj_transition_multi_bpm_multi_key_all_styles() -> TestResult {
    let (sr, cancel) = (44_100u32, AtomicBool::new(false));
    let track_a = synth_metered_minor("dj_a", sr, 18.0, 124.0, 60, false)?;
    let track_b = synth_metered_minor("dj_b", sr, 18.0, 128.0, 62, false)?;
    let res = analyze_transition(
        &track_a,
        &track_b,
        &TransitionConfig::default(),
        &cancel,
        &NO_PROG,
    )?;
    assert_eq!(
        (res.camelot_distance, res.recommended_pitch_shift_b),
        (2, -2)
    );
    let best = &res.candidates[0];

    for style in [
        TransitionStyle::EqBassSwap,
        TransitionStyle::SmoothCrossfade,
        TransitionStyle::FilterSweep,
        TransitionStyle::EchoOut,
    ] {
        let params = TransitionRenderParams {
            exit_a_sec: best.exit_a_sec,
            entry_b_sec: best.entry_b_sec,
            overlap_sec: best.overlap_sec,
            style,
            enable_tempo_ramp: true,
            pitch_shift_b: best.pitch_shift_b,
            target_bpm: best.target_bpm,
            bpm_a: res.bpm_a,
            bpm_b: res.bpm_b,
        };
        let (rendered, preview) = render_transition(&track_a, &track_b, &params, &cancel)?;
        assert_eq!(preview.curve_a_low.len(), 64);
        for bound_sec in [preview.transition_start_sec, preview.transition_end_sec] {
            let idx = ((bound_sec * sr as f64).round() as usize)
                .clamp(1, rendered.frame_count().saturating_sub(2));
            let jump = (rendered.channels[0][idx] - rendered.channels[0][idx - 1]).abs();
            assert!(jump < 0.35, "{style:?} boundary jump {jump:.3} too large");
        }
        verify_wav(&rendered, true)?;
    }
    Ok(())
}

#[test]
fn mashup_beat_key_alignment_and_role_carving() -> TestResult {
    let (sr, cancel) = (44_100u32, AtomicBool::new(false));
    let track_a = synth_metered_minor("mash_a", sr, 8.0, 120.0, 60, false)?;
    let track_b = synth_metered_minor("mash_b", sr, 8.0, 128.0, 62, true)?;
    let res = analyze_mashup(
        &track_a,
        &track_b,
        &MashupConfig::default(),
        &cancel,
        &NO_PROG,
    )?;
    assert_eq!(res.camelot_distance, 2);
    let best = &res.candidates[0];
    assert_eq!(best.pitch_shift_b - best.pitch_shift_a, -2);
    if let (Some(ba), Some(bb)) = (res.bpm_a, res.bpm_b) {
        assert!((best.speed_ratio_b / best.speed_ratio_a - ba / bb).abs() < 0.04);
    }

    for role in [
        MashupRole::ABeatBVocal,
        MashupRole::BBeatAVocal,
        MashupRole::HarmonicBlend,
    ] {
        let params = MashupRenderParams {
            role,
            target_bpm: best.target_bpm,
            bpm_a: res.bpm_a,
            bpm_b: res.bpm_b,
            pitch_shift_a: best.pitch_shift_a,
            pitch_shift_b: best.pitch_shift_b,
            offset_b_sec: best.offset_b_sec,
            ..MashupRenderParams::default()
        };
        let (rendered, p) = render_mashup(&track_a, &track_b, &params, &cancel)?;
        assert_eq!(
            (p.energy_a.len(), p.energy_b.len(), p.ducking_curve.len()),
            (PREVIEW_POINTS, PREVIEW_POINTS, PREVIEW_POINTS)
        );
        verify_wav(&rendered, true)?;
    }
    Ok(())
}
