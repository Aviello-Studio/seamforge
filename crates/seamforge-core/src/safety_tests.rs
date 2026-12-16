use std::f64::consts::PI;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use hound::{SampleFormat as HoundSampleFormat, WavReader};

use crate::audio_io::{
    ExportMode, WavFormat, export_loop_audio, export_loop_bytes, export_wav_bytes,
};
use crate::dsp::{
    AnalysisConfig, AnalysisResult, CrossfadeCurve, LoopTiming, RenderedLoop, RenderedLoopMeta,
    compute_seam_preview, find_musical_loops_with_config, render_loop_and_preview,
    render_seamless_loop, snap_to_zero_crossing,
};
use crate::model::{AudioData, compute_waveform_peaks, trim_and_summarize, trim_audio};
use crate::session::snap_audio_to_zero_crossing;

fn make_audio(channels: Vec<Vec<f32>>, sr: u32) -> AudioData {
    let duration = channels.first().map_or(0, Vec::len) as f64 / sr as f64;
    AudioData {
        channels,
        sample_rate: sr,
        duration,
        file_name: "safety.wav".to_string(),
        file_path: "safety.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    }
}

fn assert_result_finite(res: &AnalysisResult) {
    assert!(res.bpm.is_finite());
    assert!(res.bpm_confidence.is_finite());
    assert!(res.meter_confidence.is_finite());
    assert!(res.duration_sec.is_finite());
    assert!(res.beat_times.iter().all(|t| t.is_finite()));
    assert!(!res.candidates.is_empty());
    for c in &res.candidates {
        assert!(c.start.is_finite() && c.end.is_finite() && c.end > c.start);
        assert!(c.loop_duration.is_finite() && c.crossfade_ms.is_finite());
        assert!(c.seam_metrics.sub_bass_corr.is_finite());
        assert!(c.seam_metrics.energy_jump_db.is_finite());
        assert!(c.seam_metrics.spectral_dist.is_finite());
        assert!(c.seam_metrics.vocal_cut_risk.is_finite());
        assert!(c.seam_metrics.beat_jitter_ms.is_finite());
    }
}

fn decode_wav_bytes(bytes: &[u8]) -> Vec<Vec<f32>> {
    let mut reader = WavReader::new(Cursor::new(bytes)).expect("open wav bytes");
    let spec = reader.spec();
    let ch_count = spec.channels as usize;
    let samples: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (HoundSampleFormat::Float, 32) => reader
            .samples::<f32>()
            .map(|s| s.expect("read f32"))
            .collect(),
        (HoundSampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.expect("read i16") as f32 / 32_768.0)
            .collect(),
        (HoundSampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|s| s.expect("read i24") as f32 / 8_388_608.0)
            .collect(),
        other => panic!("unexpected wav spec: {other:?}"),
    };
    let frames = samples.len() / ch_count;
    let mut channels = vec![Vec::with_capacity(frames); ch_count];
    for (idx, sample) in samples.into_iter().enumerate() {
        channels[idx % ch_count].push(sample);
    }
    channels
}

fn temp_wav_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "seamforge_safety_{}_{}_{}.wav",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ))
}

#[test]
fn short_22050hz_audio_at_0_63s_and_0_72s_does_not_panic() {
    let sr = 22_050u32;
    let cancel = AtomicBool::new(false);
    let cfg = AnalysisConfig::default();

    for dur_sec in [0.63f64, 0.72f64] {
        let total = (dur_sec * sr as f64).round() as usize;
        let mut ch = vec![0.0f32; total];
        for (i, sample) in ch.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let in_beat = t % 0.25;
            let kick = (2.0 * PI * (55.0 + 95.0 * (-in_beat * 40.0).exp()) * in_beat).sin()
                * (-in_beat * 24.0).exp()
                * 0.65;
            let pad = (2.0 * PI * 220.0 * t).sin() * 0.20;
            *sample = (kick + pad).clamp(-0.98, 0.98) as f32;
        }
        let audio = make_audio(vec![ch.clone(), ch], sr);
        let res = find_musical_loops_with_config(&audio, &cfg, &cancel, &|_, _| {})
            .expect("short 22050 Hz clip should analyze without panic");
        assert_result_finite(&res);
    }
}

#[test]
fn ragged_channels_are_rejected_or_clamped_across_public_entry_points() {
    let sr = 44_100u32;
    let ragged = vec![vec![0.1f32; sr as usize], vec![-0.2f32; sr as usize / 2]];
    let audio = make_audio(ragged.clone(), sr);
    let cancel = AtomicBool::new(false);

    let err_trim = trim_audio(&audio, 0.0, 0.5).expect_err("trim_audio must reject ragged");
    assert_eq!(err_trim.kind(), "invalidParams");

    let err_find =
        find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
            .expect_err("find_musical_loops_with_config must reject ragged");
    assert_eq!(err_find.kind(), "invalidParams");

    let err_render = render_seamless_loop(&ragged, sr, 0.1, 0.8, 20.0, CrossfadeCurve::EqualPower)
        .expect_err("render_seamless_loop must reject ragged");
    assert_eq!(err_render.kind(), "invalidParams");

    let err_both = render_loop_and_preview(&ragged, sr, 0.1, 0.8, 20.0, CrossfadeCurve::EqualPower)
        .expect_err("render_loop_and_preview must reject ragged");
    assert_eq!(err_both.kind(), "invalidParams");

    let err_preview = compute_seam_preview(&ragged, sr, 0.1, 0.8, 20.0, CrossfadeCurve::EqualPower)
        .expect_err("compute_seam_preview must reject ragged");
    assert_eq!(err_preview.kind(), "invalidParams");

    let err_snap_audio = snap_audio_to_zero_crossing(&audio, 0.25, false)
        .expect_err("snap_audio_to_zero_crossing must reject ragged");
    assert_eq!(err_snap_audio.kind(), "invalidParams");

    let snapped = snap_to_zero_crossing(&ragged, sr, 0.75);
    assert!(snapped.is_finite() && snapped >= 0.0);
    let snapped_empty = snap_to_zero_crossing(&[vec![0.1f32; 100], Vec::new()], sr, 0.5);
    assert!(snapped_empty.is_finite() && snapped_empty >= 0.0);

    let peaks = compute_waveform_peaks(&ragged, 50);
    assert_eq!(peaks.len(), 50);
    assert!(
        peaks
            .iter()
            .all(|&[lo, hi]| lo.is_finite() && hi.is_finite() && lo <= hi)
    );
    assert!(compute_waveform_peaks(&[vec![0.1; 100], Vec::new()], 50).is_empty());
    assert!(compute_waveform_peaks(&ragged, 0).is_empty());

    let ragged_loop = RenderedLoop {
        channels: ragged,
        sample_rate: sr,
        duration: 1.0,
        source_start_sec: 0.0,
        source_end_sec: 1.0,
        fade_samples: 0,
    };
    let err_bytes = export_loop_bytes(
        "ragged.wav",
        None,
        &ragged_loop,
        WavFormat::Float32,
        ExportMode::LoopOnly,
    )
    .expect_err("export_loop_bytes must reject ragged rendered loop");
    assert_eq!(err_bytes.kind(), "invalidParams");

    let out_path = temp_wav_path("ragged_reject");
    let err_file = export_loop_audio(
        &out_path,
        None,
        &ragged_loop,
        WavFormat::Float32,
        ExportMode::LoopOnly,
    )
    .expect_err("export_loop_audio must reject ragged rendered loop");
    assert_eq!(err_file.kind(), "invalidParams");
    assert!(!out_path.exists());

    let valid_loop = RenderedLoop {
        channels: vec![vec![0.2f32; 200], vec![0.2f32; 200]],
        sample_rate: sr,
        duration: 200.0 / sr as f64,
        source_start_sec: 0.1,
        source_end_sec: 0.2,
        fade_samples: 0,
    };
    let err_active = export_loop_bytes(
        "ragged_active.wav",
        Some(&audio),
        &valid_loop,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect_err("export_loop_bytes must reject ragged active audio");
    assert_eq!(err_active.kind(), "invalidParams");
}

#[test]
fn non_finite_samples_and_params_are_sanitized_across_core_entry_points() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let mut ch0: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.4)
        .collect();
    let mut ch1 = ch0.clone();
    ch0[10] = f32::NAN;
    ch0[20] = f32::INFINITY;
    ch1[30] = f32::NEG_INFINITY;
    ch1[40_000] = f32::NAN;

    for bad_time in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        assert_eq!(
            snap_to_zero_crossing(&[ch0.clone(), ch1.clone()], sr, bad_time),
            0.0
        );
    }
    let snapped = snap_to_zero_crossing(&[ch0.clone(), ch1.clone()], sr, 0.5);
    assert!(snapped.is_finite() && snapped >= 0.0);

    let zero_dur = AudioData {
        duration: 0.0,
        ..make_audio(vec![vec![0.0; 10]], sr)
    };
    assert_eq!(
        snap_audio_to_zero_crossing(&zero_dur, 0.0, true).expect("zero dur snap"),
        0.0
    );

    let audio = make_audio(vec![ch0.clone(), ch1.clone()], sr);
    for (s, e) in [
        (f64::NAN, 0.5),
        (0.0, f64::INFINITY),
        (f64::NEG_INFINITY, 0.5),
    ] {
        let err = trim_audio(&audio, s, e).expect_err("non-finite trim range must fail");
        assert_eq!(err.kind(), "invalidParams");
    }

    let trimmed = trim_audio(&audio, 0.0, 0.01).expect("trim must sanitize non-finite samples");
    assert!(
        trimmed
            .channels
            .iter()
            .all(|c| c.iter().all(|v| v.is_finite()))
    );
    assert_eq!(trimmed.channels[0][10], 0.0);
    assert_eq!(trimmed.channels[0][20], 0.0);
    assert_eq!(trimmed.channels[1][30], 0.0);

    let nan_dur = AudioData {
        duration: f64::NAN,
        ..audio.clone()
    };
    assert!(trim_audio(&nan_dur, 0.0, 0.01).is_ok());

    let all_nan_peaks = compute_waveform_peaks(&[vec![f32::NAN; 16], vec![f32::INFINITY; 16]], 4);
    assert_eq!(all_nan_peaks, vec![[0.0, 0.0]; 4]);

    let mixed_peaks = compute_waveform_peaks(
        &[vec![
            f32::NAN,
            0.5,
            f32::INFINITY,
            -0.4,
            f32::NEG_INFINITY,
            0.2,
        ]],
        1,
    );
    assert_eq!(mixed_peaks.len(), 1);
    assert!((mixed_peaks[0][0] - (-0.4)).abs() < 1e-6);
    assert!((mixed_peaks[0][1] - 0.5).abs() < 1e-6);

    let short_nan = vec![ch0[..256].to_vec(), ch1[..256].to_vec()];
    for (format, tol) in [
        (WavFormat::Pcm16, 2.0e-4f32),
        (WavFormat::Pcm24, 1.0e-6f32),
        (WavFormat::Float32, 0.0f32),
    ] {
        let bytes = export_wav_bytes(&short_nan, sr, format).expect("export wav bytes");
        let decoded = decode_wav_bytes(&bytes);
        assert!(decoded.iter().all(|c| c.iter().all(|v| v.is_finite())));
        assert!(decoded[0][10].abs() <= tol);
        assert!(decoded[0][20].abs() <= tol);
        assert!(decoded[1][30].abs() <= tol);
    }

    let cancel = AtomicBool::new(false);
    let res =
        find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
            .expect("analysis must sanitize non-finite samples");
    assert_result_finite(&res);

    for bad_min in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, -0.5] {
        let cfg = AnalysisConfig {
            min_loop_sec: Some(bad_min),
            ..AnalysisConfig::default()
        };
        let err = find_musical_loops_with_config(&audio, &cfg, &cancel, &|_, _| {})
            .expect_err("non-finite or negative min_loop_sec must fail");
        assert_eq!(err.kind(), "invalidParams");
    }
}

#[test]
fn audio_data_from_planar_sanitizes_and_validates() {
    let sr = 44_100u32;
    let ch0 = vec![0.25, f32::NAN, -0.5, f32::INFINITY];
    let ch1 = vec![-0.25, 0.5, f32::NEG_INFINITY, 0.75];
    let audio = AudioData::from_planar(
        vec![ch0, ch1],
        sr,
        "demo.wav".to_string(),
        "/tmp/demo.wav".to_string(),
        "WAV".to_string(),
        Some(24),
    )
    .expect("valid planar audio");

    assert_eq!(audio.sample_rate, sr);
    assert_eq!(audio.frame_count(), 4);
    assert!((audio.duration - 4.0 / sr as f64).abs() < 1e-12);
    assert_eq!(audio.file_name, "demo.wav");
    assert_eq!(audio.file_path, "/tmp/demo.wav");
    assert_eq!(audio.format_label, "WAV");
    assert_eq!(audio.bit_depth, Some(24));
    assert_eq!(audio.channels[0], vec![0.25, 0.0, -0.5, 0.0]);
    assert_eq!(audio.channels[1], vec![-0.25, 0.5, 0.0, 0.75]);

    for (channels, sample_rate, expected_kind) in [
        (vec![], sr, "decode"),
        (vec![vec![]], sr, "decode"),
        (vec![vec![0.0; 4]], 0, "decode"),
        (vec![vec![0.0; 4], vec![0.0; 3]], sr, "invalidParams"),
    ] {
        let err = AudioData::from_planar(
            channels,
            sample_rate,
            "bad.wav".to_string(),
            "bad.wav".to_string(),
            "WAV".to_string(),
            None,
        )
        .expect_err("invalid planar audio must fail");
        assert_eq!(err.kind(), expected_kind);
    }
}

#[test]
fn trim_and_summarize_and_audio_data_render_helpers_match_free_fns() {
    let sr = 44_100u32;
    let frames = sr as usize * 3;
    let sig: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.4)
        .collect();
    let audio = AudioData::from_planar(
        vec![sig.clone(), sig],
        sr,
        "loop.wav".to_string(),
        "loop.wav".to_string(),
        "WAV".to_string(),
        None,
    )
    .expect("valid audio");

    let (trimmed, summary) = trim_and_summarize(&audio, 0.5, 2.5).expect("trim and summarize");
    assert!((trimmed.duration - 2.0).abs() < 1e-3);
    assert_eq!(summary.file_name, "loop.wav");
    assert_eq!(summary.channels, 2);
    assert_eq!(summary.sample_rate, sr);
    assert_eq!(summary.bit_depth, None);
    assert!(!summary.peaks.is_empty());
    assert!(
        summary
            .peaks
            .iter()
            .all(|p| p[0].is_finite() && p[1].is_finite())
    );

    let (rendered_method, preview_method) = trimmed
        .render_loop_and_preview(0.2, 1.8, 40.0, CrossfadeCurve::EqualPower)
        .expect("method render_loop_and_preview");
    let (rendered_free, preview_free) = render_loop_and_preview(
        &trimmed.channels,
        trimmed.sample_rate,
        0.2,
        1.8,
        40.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("free render_loop_and_preview");
    assert_eq!(rendered_method.channels, rendered_free.channels);
    assert_eq!(rendered_method.meta(), rendered_free.meta());
    assert_eq!(preview_method.blended, preview_free.blended);

    let meta = rendered_method.meta();
    assert_eq!(
        meta,
        RenderedLoopMeta {
            sample_rate: sr,
            num_channels: 2,
            frame_count: rendered_method.frame_count(),
            duration: rendered_method.duration,
            source_start_sec: rendered_method.source_start_sec,
            source_end_sec: rendered_method.source_end_sec,
            fade_samples: rendered_method.fade_samples,
        }
    );

    let seam_method = trimmed
        .compute_seam_preview(0.2, 1.8, 40.0, CrossfadeCurve::EqualPower)
        .expect("method compute_seam_preview");
    let seam_free = compute_seam_preview(
        &trimmed.channels,
        trimmed.sample_rate,
        0.2,
        1.8,
        40.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("free compute_seam_preview");
    assert_eq!(seam_method.blended, seam_free.blended);
}

#[test]
fn loop_timing_maps_offsets_and_guards_non_finite_inputs() {
    let rendered = RenderedLoop {
        channels: vec![vec![0.0; 44_100 * 4]; 2],
        sample_rate: 44_100,
        duration: 4.0,
        source_start_sec: 1.0,
        source_end_sec: 5.5,
        fade_samples: 22_050, // 0.5 s
    };
    let timing = LoopTiming::from_rendered(&rendered);

    // Body starts at source_start + fade_sec = 1.5 s.
    assert!((timing.offset_to_source_sec(0.0) - 1.5).abs() < 1e-9);
    assert!((timing.offset_to_source_sec(2.0) - 3.5).abs() < 1e-9);
    assert!((timing.offset_to_source_sec(4.0) - 1.5).abs() < 1e-9);
    assert!((timing.source_sec_to_offset(1.5) - 0.0).abs() < 1e-9);
    assert!((timing.source_sec_to_offset(3.5) - 2.0).abs() < 1e-9);
    // Position inside pre-fade head [1.0, 1.5) wraps into the tail fade region [3.5, 4.0).
    assert!((timing.source_sec_to_offset(1.25) - 3.75).abs() < 1e-9);

    // Audition lead is clamped to [0.1s, 45% of duration].
    assert!((timing.compute_audition_offset(1.5) - 2.5).abs() < 1e-9);
    assert!((timing.compute_audition_offset(0.02) - 3.9).abs() < 1e-9);
    assert!((timing.compute_audition_offset(10.0) - 2.2).abs() < 1e-9);
    assert!((timing.compute_audition_offset(f64::NAN) - 3.9).abs() < 1e-9);

    // Non-finite and degenerate timing guards never produce NaN.
    assert_eq!(timing.offset_to_source_sec(f64::NAN), 1.0);
    assert_eq!(timing.source_sec_to_offset(f64::INFINITY), 0.0);
    let zero_timing = LoopTiming {
        duration: 0.0,
        source_start_sec: f64::NAN,
        source_end_sec: 0.0,
        fade_samples: 0,
        sample_rate: 0,
    };
    assert_eq!(zero_timing.offset_to_source_sec(1.0), 0.0);
    assert_eq!(zero_timing.source_sec_to_offset(1.0), 0.0);
    assert_eq!(zero_timing.compute_audition_offset(1.0), 0.0);
}

#[test]
fn extreme_sample_rates_analyze_and_render_without_panic() {
    let cancel = AtomicBool::new(false);
    // Exercises low-SR (8 kHz, 11.025 kHz) and ultra-HD SR (352.8 kHz, 384 kHz -> 16384 STFT).
    for (sr, dur_sec) in [
        (8_000u32, 3.0f64),
        (11_025, 3.0),
        (352_800, 1.0),
        (384_000, 1.0),
    ] {
        let frames = (sr as f64 * dur_sec).round() as usize;
        let ch: Vec<f32> = (0..frames)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let in_beat = t % 0.5;
                let env = (-in_beat * 18.0).exp();
                ((2.0 * PI * 60.0 * t).sin() * env * 0.45 + (2.0 * PI * 220.0 * t).sin() * 0.25)
                    as f32
            })
            .collect();
        let audio = make_audio(vec![ch.clone(), ch], sr);
        let res =
            find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
                .expect("extreme sample rate analysis must succeed");
        assert_result_finite(&res);
        assert!(
            !res.candidates.is_empty(),
            "expected at least one candidate at sr={sr}"
        );
        let best = &res.candidates[0];
        let rendered = render_seamless_loop(
            &audio.channels,
            sr,
            best.start,
            best.end,
            best.crossfade_ms,
            best.curve,
        )
        .expect("top candidate must render cleanly");
        assert!(rendered.frame_count() > 0);
        assert!(
            rendered
                .channels
                .iter()
                .all(|c| c.iter().all(|v| v.is_finite()))
        );
    }
}

#[test]
fn channel_layouts_0_empty_3_6_8_end_to_end() {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);

    // 0-channel and empty-channel inputs are cleanly rejected.
    for empty_channels in [vec![], vec![vec![]], vec![vec![], vec![]]] {
        let empty_audio = make_audio(empty_channels.clone(), sr);
        assert!(
            find_musical_loops_with_config(
                &empty_audio,
                &AnalysisConfig::default(),
                &cancel,
                &|_, _| {}
            )
            .is_err()
        );
        assert!(
            render_seamless_loop(
                &empty_channels,
                sr,
                0.0,
                1.0,
                20.0,
                CrossfadeCurve::EqualPower
            )
            .is_err()
        );
        assert!(trim_audio(&empty_audio, 0.0, 0.5).is_err());
        assert!(export_wav_bytes(&empty_channels, sr, WavFormat::Float32).is_err());
        let empty_rendered = RenderedLoop {
            channels: empty_channels,
            sample_rate: sr,
            duration: 0.0,
            source_start_sec: 0.0,
            source_end_sec: 0.0,
            fade_samples: 0,
        };
        assert!(
            export_loop_bytes(
                "empty.wav",
                Some(&empty_audio),
                &empty_rendered,
                WavFormat::Pcm16,
                ExportMode::TaggedWav
            )
            .is_err()
        );
    }

    // 3-ch, 6-ch (5.1), and 8-ch (7.1) end-to-end analysis -> render -> export roundtrip.
    let frames = sr as usize * 3;
    for n_ch in [3usize, 6, 8] {
        let channels: Vec<Vec<f32>> = (0..n_ch)
            .map(|ci| {
                let freq = 110.0 + ci as f64 * 37.0;
                (0..frames)
                    .map(|i| {
                        let t = i as f64 / sr as f64;
                        let in_beat = t % 0.5;
                        let kick = (2.0 * PI * 55.0 * t).sin() * (-in_beat * 20.0).exp() * 0.35;
                        let tone = (2.0 * PI * freq * t).sin() * 0.15;
                        (kick + tone) as f32
                    })
                    .collect()
            })
            .collect();
        let audio = make_audio(channels, sr);
        let res =
            find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
                .expect("multichannel analysis ok");
        assert_result_finite(&res);
        assert!(!res.candidates.is_empty());

        let best = &res.candidates[0];
        let rendered = render_seamless_loop(
            &audio.channels,
            sr,
            best.start,
            best.end,
            best.crossfade_ms,
            best.curve,
        )
        .expect("multichannel render ok");
        assert_eq!(rendered.channels.len(), n_ch);

        let (export_res, payloads) = export_loop_bytes(
            "surround.wav",
            Some(&audio),
            &rendered,
            WavFormat::Float32,
            ExportMode::TaggedWav,
        )
        .expect("multichannel export ok");
        assert_eq!(export_res.files.len(), 1);
        let decoded = decode_wav_bytes(&payloads[0]);
        assert_eq!(decoded.len(), n_ch);
        assert!(decoded.iter().all(|c| c.iter().all(|v| v.is_finite())));
    }
}

#[test]
fn extreme_params_clipping_and_sub_second_fallback_are_safe() {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);

    // Clipping (> 1.0 / < -1.0) and NaN/Inf across Pcm16, Pcm24, Float32.
    let weird = vec![
        vec![
            0.0,
            2.5,
            -3.2,
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            0.5,
            -0.5,
        ],
        vec![
            -0.25,
            -4.0,
            4.0,
            f32::NEG_INFINITY,
            0.1,
            f32::NAN,
            1.5,
            -1.5,
        ],
    ];
    for fmt in [WavFormat::Pcm16, WavFormat::Pcm24, WavFormat::Float32] {
        let bytes = export_wav_bytes(&weird, sr, fmt).expect("export clipping/nan wav");
        let decoded = decode_wav_bytes(&bytes);
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].len(), weird[0].len());
        assert!(decoded.iter().all(|c| c.iter().all(|v| v.is_finite())));
        if fmt != WavFormat::Float32 {
            assert!(decoded[0][1] > 0.99 && decoded[0][1] <= 1.0);
            assert!(decoded[0][2] < -0.99 && decoded[0][2] >= -1.0);
        }
        assert!(decoded[0][3].abs() < 1e-3);
        assert!(decoded[0][4].abs() < 1e-3);
        assert!(decoded[0][5].abs() < 1e-3);
    }

    // AnalysisConfig extreme max_crossfade_ms values (0 and u32::MAX).
    let frames = sr as usize * 3;
    let tone: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.35)
        .collect();
    let audio = make_audio(vec![tone.clone(), tone.clone()], sr);
    for max_xf in [Some(0u32), Some(u32::MAX)] {
        let cfg = AnalysisConfig {
            max_crossfade_ms: max_xf,
            ..AnalysisConfig::default()
        };
        let res = find_musical_loops_with_config(&audio, &cfg, &cancel, &|_, _| {})
            .expect("extreme max_crossfade_ms must succeed");
        assert_result_finite(&res);
        assert!(!res.candidates.is_empty());
        for c in &res.candidates {
            assert!(c.crossfade_ms >= 0.0 && c.crossfade_ms <= 1200.0);
        }
    }

    // render_seamless_loop boundary cases: 0ms, negative ms, huge ms, 2-sample min, 1-sample err, OOB bounds.
    let zero_xf = render_seamless_loop(
        &audio.channels,
        sr,
        0.5,
        1.5,
        0.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("0ms crossfade");
    assert_eq!(zero_xf.fade_samples, 0);

    let neg_xf = render_seamless_loop(
        &audio.channels,
        sr,
        0.5,
        1.5,
        -50.0,
        CrossfadeCurve::ConstantGain,
    )
    .expect("negative crossfade clamped to 0");
    assert_eq!(neg_xf.fade_samples, 0);

    let huge_xf = render_seamless_loop(
        &audio.channels,
        sr,
        0.5,
        1.0,
        10_000.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("excessive crossfade clamped");
    assert!(huge_xf.fade_samples > 0 && huge_xf.frame_count() > 0);

    let min_region = render_seamless_loop(
        &audio.channels,
        sr,
        0.0,
        2.0 / sr as f64,
        20.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("2-sample minimum region");
    assert_eq!(min_region.frame_count(), 2);
    assert_eq!(min_region.fade_samples, 0);

    let too_short = render_seamless_loop(
        &audio.channels,
        sr,
        0.0,
        1.0 / sr as f64,
        20.0,
        CrossfadeCurve::EqualPower,
    )
    .expect_err("1-sample region must fail");
    assert_eq!(too_short.kind(), "invalidParams");

    let oob_clamped = render_seamless_loop(
        &audio.channels,
        sr,
        -5.0,
        999.0,
        40.0,
        CrossfadeCurve::EqualPower,
    )
    .expect("OOB start/end clamped to [0, duration]");
    assert_eq!(oob_clamped.source_start_sec, 0.0);
    assert!((oob_clamped.source_end_sec - audio.duration).abs() < 1e-6);

    // Sub-second (< 0.6s) and < min_frame_size (< 2048 samples) direct fallback verification.
    for short_frames in [1024usize, (sr as f64 * 0.30).round() as usize] {
        let short_ch = tone[..short_frames].to_vec();
        let short_audio = make_audio(vec![short_ch.clone(), short_ch], sr);
        let res = find_musical_loops_with_config(
            &short_audio,
            &AnalysisConfig::default(),
            &cancel,
            &|_, _| {},
        )
        .expect("sub-second fallback ok");
        assert_result_finite(&res);
        assert_eq!(res.candidates.len(), 1);
        let c = &res.candidates[0];
        assert!(c.start >= 0.0 && c.end > c.start && c.end <= short_audio.duration + 1e-9);
        assert!(c.seam_metrics.sub_bass_corr.is_finite());
        assert!(c.seam_metrics.energy_jump_db.is_finite());
        assert!(c.seam_metrics.spectral_dist.is_finite());
        let rendered = render_seamless_loop(
            &short_audio.channels,
            sr,
            c.start,
            c.end,
            c.crossfade_ms,
            c.curve,
        )
        .expect("fallback candidate must be renderable");
        assert!(rendered.frame_count() > 0);
    }
}
