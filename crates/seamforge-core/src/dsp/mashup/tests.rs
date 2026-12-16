use std::f64::consts::TAU;
use std::sync::atomic::AtomicBool;

use crate::dsp::key::KeyMode;
use crate::dsp::separation::StemMixInput;
use crate::error::AppError;
use crate::model::AudioData;

use super::{
    BassSource, MashupConfig, MashupRenderParams, MashupRole, PREVIEW_POINTS, analyze_mashup,
    render_mashup, render_mashup_with_stems,
};

fn minor_triad_stereo(tonic_hz: f64, t: f64, gain: f64) -> (f64, f64) {
    let freqs = [
        tonic_hz,
        tonic_hz * 2.0f64.powf(3.0 / 12.0),
        tonic_hz * 2.0f64.powf(7.0 / 12.0),
        tonic_hz * 2.0,
    ];
    let weights = [1.0, 0.75, 0.68, 0.52];
    let phases_r = [0.35, 0.55, -0.45, 0.2];
    let (mut l, mut r) = (0.0, 0.0);
    for idx in 0..4 {
        let ph = TAU * freqs[idx] * t;
        l += weights[idx] * ph.sin();
        r += weights[idx] * (ph + phases_r[idx]).sin();
    }
    (gain * l, gain * r)
}

fn wrap_audio(channels: Vec<Vec<f32>>, sr: u32, name: &str) -> Result<AudioData, AppError> {
    AudioData::from_planar(
        channels,
        sr,
        name.to_string(),
        name.to_string(),
        "WAV".to_string(),
        Some(24),
    )
}

fn build_rhythm_bass_track(
    sr: u32,
    bpm: f64,
    duration_sec: f64,
    tonic_hz: f64,
) -> Result<AudioData, AppError> {
    let n = (sr as f64 * duration_sec) as usize;
    let beat_sec = 60.0 / bpm;
    let mut left = vec![0.0f32; n];
    let mut right = vec![0.0f32; n];
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let bp = t % beat_sec;
        let boost = if ((t / beat_sec).floor() as usize).is_multiple_of(4) {
            1.3
        } else {
            0.9
        };
        let kick = 0.38
            * boost
            * (-bp * 26.0).exp()
            * (TAU * (55.0 + 72.0 * (-bp * 40.0).exp()) * bp).sin();
        let hat = if (bp - 0.5 * beat_sec).abs() < 0.015 {
            0.10 * (-((bp - 0.5 * beat_sec).abs()) * 260.0).exp() * ((i as f64 * 2.3).sin())
        } else {
            0.0
        };
        let sub = 0.14 * (TAU * tonic_hz * 0.25 * t).sin();
        let (pad_l, pad_r) = minor_triad_stereo(tonic_hz, t, 0.18);
        left[i] = (kick + hat + sub + pad_l) as f32;
        right[i] = (kick - hat + sub + pad_r) as f32;
    }
    wrap_audio(vec![left, right], sr, "track_a.wav")
}

fn build_melodic_vocal_track(
    sr: u32,
    bpm: f64,
    duration_sec: f64,
    tonic_hz: f64,
) -> Result<AudioData, AppError> {
    let n = (sr as f64 * duration_sec) as usize;
    let beat_sec = 60.0 / bpm;
    let scale_st: [f64; 6] = [0.0, 3.0, 5.0, 7.0, 10.0, 12.0];
    let mut left = vec![0.0f32; n];
    let mut right = vec![0.0f32; n];
    let mut mel_phase = 0.0f64;
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let bp = t % beat_sec;
        let beat_idx = (t / beat_sec).floor() as usize;
        let pulse =
            0.22 * (-bp * 24.0).exp() * (TAU * (70.0 + 70.0 * (-bp * 36.0).exp()) * bp).sin();
        let (pad_l, pad_r) = minor_triad_stereo(tonic_hz, t, 0.14);
        let note_st = scale_st[beat_idx % scale_st.len()];
        let f0 =
            tonic_hz * 2.0 * 2.0f64.powf(note_st / 12.0) * (1.0 + 0.008 * (TAU * 5.5 * t).sin());
        mel_phase += TAU * f0 / sr as f64;
        let syl_env = (std::f64::consts::PI * (bp / beat_sec)).sin().powf(0.5);
        let vocal = 0.22
            * syl_env
            * (0.60 * mel_phase.sin()
                + 0.30 * (2.0 * mel_phase).sin()
                + 0.15 * (3.0 * mel_phase).sin());
        left[i] = (pulse + pad_l + vocal) as f32;
        right[i] = (pulse + pad_r + vocal) as f32;
    }
    wrap_audio(vec![left, right], sr, "track_b.wav")
}

fn peak_db(channels: &[Vec<f32>]) -> f64 {
    let mut peak = 0.0f64;
    for ch in channels {
        for &s in ch {
            assert!(s.is_finite(), "rendered mashup must contain zero NaN/Inf");
            peak = peak.max((s as f64).abs());
        }
    }
    20.0 * peak.max(1e-12).log10()
}

#[test]
fn analyzer_detects_key_shift_tempo_ratio_and_renders_all_roles() -> Result<(), AppError> {
    let sr = 44_100u32;
    // Track A: 120 BPM C minor (C4 = 261.63 Hz).
    // Track B: 128 BPM D minor (D4 = 293.66 Hz) -> needs -2 semitones to match C minor.
    let track_a = build_rhythm_bass_track(sr, 120.0, 8.0, 261.625_57)?;
    let track_b = build_melodic_vocal_track(sr, 128.0, 8.0, 293.664_77)?;
    let cancel = AtomicBool::new(false);

    let result = analyze_mashup(
        &track_a,
        &track_b,
        &MashupConfig::default(),
        &cancel,
        &|_, _| {},
    )?;

    assert_eq!(result.key_a.tonic, 0, "Track A should detect C tonic");
    assert_eq!(
        result.key_a.mode,
        KeyMode::Minor,
        "Track A should detect minor mode"
    );
    assert_eq!(result.key_b.tonic, 2, "Track B should detect D tonic");
    assert_eq!(
        result.key_b.mode,
        KeyMode::Minor,
        "Track B should detect minor mode"
    );
    assert_eq!(result.camelot_distance, 2);

    assert!(!result.candidates.is_empty());
    assert!(result.candidates.len() <= 6);

    let best = &result.candidates[0];
    assert_eq!(best.id, 1);
    assert_eq!(
        best.pitch_shift_b - best.pitch_shift_a,
        -2,
        "best mashup candidate should transpose D minor down 2 semitones to C minor (got a={}, b={})",
        best.pitch_shift_a,
        best.pitch_shift_b
    );

    if let (Some(ba), Some(bb)) = (result.bpm_a, result.bpm_b) {
        assert!(
            (ba - 120.0).abs() < 4.0,
            "expected ~120 BPM for A, got {ba}"
        );
        assert!(
            (bb - 128.0).abs() < 5.0,
            "expected ~128 BPM for B, got {bb}"
        );
        let expected_ratio = ba / bb;
        let actual_ratio = best.speed_ratio_b / best.speed_ratio_a;
        assert!(
            (actual_ratio - expected_ratio).abs() < 0.04,
            "tempo ratio mismatch: actual={actual_ratio:.4}, expected={expected_ratio:.4}"
        );
    }

    for cand in &result.candidates {
        assert!((0.0..=100.0).contains(&cand.mashability));
        assert!((0.0..=1.0).contains(&cand.harmonic_score));
        assert!((0.0..=1.0).contains(&cand.rhythm_score));
        assert!((0.0..=1.0).contains(&cand.spectral_balance));
        assert!((0.0..=1.0).contains(&cand.vocal_clash_risk));
    }

    let roles = [
        (MashupRole::ABeatBVocal, BassSource::Auto),
        (MashupRole::BBeatAVocal, BassSource::TrackB),
        (MashupRole::HarmonicBlend, BassSource::TrackA),
        (MashupRole::Custom, BassSource::Both),
    ];
    for (role, bass_source) in roles {
        let params = MashupRenderParams {
            role,
            target_bpm: best.target_bpm,
            bpm_a: result.bpm_a,
            bpm_b: result.bpm_b,
            pitch_shift_a: best.pitch_shift_a,
            pitch_shift_b: best.pitch_shift_b,
            offset_b_sec: best.offset_b_sec,
            balance: 0.5,
            separation_strength: 0.75,
            ducking_db: 5.0,
            bass_source,
        };
        let (rendered, preview) = render_mashup(&track_a, &track_b, &params, &cancel)?;
        assert_eq!(rendered.sample_rate, sr);
        assert_eq!(rendered.channels.len(), 2);
        assert!(rendered.frame_count() > 0);
        let pk = peak_db(&rendered.channels);
        assert!(
            pk <= -0.95,
            "role {role:?} peak {pk:.2} dBTP exceeded -0.95 dBTP"
        );

        for curve in [&preview.energy_a, &preview.energy_b, &preview.ducking_curve] {
            assert_eq!(curve.len(), PREVIEW_POINTS);
            assert!(
                curve
                    .iter()
                    .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            );
        }
        assert!(preview.total_duration_sec > 0.0);
        assert!(preview.effective_bpm.is_finite() && preview.effective_bpm > 0.0);
        assert!(preview.loudness_gain_a_db.is_finite() && preview.loudness_gain_b_db.is_finite());
    }
    Ok(())
}

#[test]
fn render_handles_sample_rate_and_channel_mismatch_and_preseparated_stems() -> Result<(), AppError>
{
    let base_a = build_rhythm_bass_track(44_100, 120.0, 2.5, 261.625_57)?;
    let mono_44k = wrap_audio(vec![base_a.channels[0].clone()], 44_100, "mono_a.wav")?;
    let stereo_48k = build_melodic_vocal_track(48_000, 120.0, 2.5, 261.625_57)?;
    let cancel = AtomicBool::new(false);

    let params = MashupRenderParams {
        role: MashupRole::HarmonicBlend,
        target_bpm: 120.0,
        bpm_a: Some(120.0),
        bpm_b: Some(120.0),
        offset_b_sec: -0.25,
        ..MashupRenderParams::default()
    };

    let (rendered, preview) = render_mashup(&mono_44k, &stereo_48k, &params, &cancel)?;
    assert_eq!(rendered.sample_rate, 48_000);
    assert_eq!(rendered.channels.len(), 2);
    assert!(peak_db(&rendered.channels) <= -0.95);
    assert_eq!(preview.ducking_curve.len(), PREVIEW_POINTS);

    let zeros_a = vec![vec![0.0f32; mono_44k.frame_count()]];
    let zeros_b = vec![vec![0.0f32; stereo_48k.frame_count()]; 2];
    let in_a = StemMixInput::from_stems(&mono_44k.channels, &mono_44k.channels, &zeros_a, 44_100);
    let in_b =
        StemMixInput::from_stems(&stereo_48k.channels, &zeros_b, &stereo_48k.channels, 48_000);
    let stem_params = MashupRenderParams {
        role: MashupRole::ABeatBVocal,
        ..params
    };
    let (stem_rendered, _) = render_mashup_with_stems(in_a, in_b, &stem_params, &cancel)?;
    assert_eq!(stem_rendered.sample_rate, 48_000);
    assert!(peak_db(&stem_rendered.channels) <= -0.95);
    Ok(())
}

#[test]
fn short_beatless_tracks_return_fallback_and_cancel_propagates() -> Result<(), AppError> {
    let sr = 44_100u32;
    let short_a = wrap_audio(vec![vec![0.1f32; 1024]], sr, "a.wav")?;
    let short_b = wrap_audio(vec![vec![0.1f32; 1024]], sr, "b.wav")?;

    let cancel = AtomicBool::new(false);
    let res = analyze_mashup(
        &short_a,
        &short_b,
        &MashupConfig::default(),
        &cancel,
        &|_, _| {},
    )?;
    assert!(!res.candidates.is_empty());

    let cancelled = AtomicBool::new(true);
    assert!(matches!(
        analyze_mashup(
            &short_a,
            &short_b,
            &MashupConfig::default(),
            &cancelled,
            &|_, _| {}
        ),
        Err(AppError::Cancelled)
    ));
    assert!(matches!(
        render_mashup(
            &short_a,
            &short_b,
            &MashupRenderParams::default(),
            &cancelled
        ),
        Err(AppError::Cancelled)
    ));
    Ok(())
}

#[test]
fn render_validates_preseparated_stems_and_bpm_bounds() -> Result<(), AppError> {
    let sr = 44_100u32;
    let sig = vec![vec![0.1f32; 2048]];
    let valid_in = StemMixInput::from_mix(&sig, sr);
    let cancel = AtomicBool::new(false);
    let params = MashupRenderParams::default();

    // Partial pre-separated stems, empty stems, ragged channels, and mismatched lengths fail cleanly.
    let partial = StemMixInput {
        mix: &sig,
        sample_rate: sr,
        preseparated_backing: Some(&sig),
        preseparated_lead: None,
    };
    assert!(matches!(
        render_mashup_with_stems(partial, valid_in, &params, &cancel),
        Err(AppError::InvalidRange(_))
    ));

    let empty_vec: Vec<Vec<f32>> = Vec::new();
    let empty_in = StemMixInput::from_stems(&sig, &empty_vec, &empty_vec, sr);
    assert!(matches!(
        render_mashup_with_stems(empty_in, valid_in, &params, &cancel),
        Err(AppError::InvalidRange(_))
    ));

    let ragged = vec![vec![0.1f32; 2048], vec![0.1f32; 1024]];
    let ragged_in = StemMixInput::from_stems(&sig, &ragged, &ragged, sr);
    assert!(matches!(
        render_mashup_with_stems(ragged_in, valid_in, &params, &cancel),
        Err(AppError::InvalidRange(_))
    ));

    let shorter = vec![vec![0.1f32; 1024]];
    let mismatch_len = StemMixInput::from_stems(&sig, &sig, &shorter, sr);
    assert!(matches!(
        render_mashup_with_stems(mismatch_len, valid_in, &params, &cancel),
        Err(AppError::InvalidRange(_))
    ));

    // Non-finite bpm_a is rejected; negative bpm_a falls back cleanly to valid bpm_b.
    let nan_bpm = MashupRenderParams {
        bpm_a: Some(f64::NAN),
        ..params.clone()
    };
    assert!(matches!(
        render_mashup_with_stems(valid_in, valid_in, &nan_bpm, &cancel),
        Err(AppError::InvalidRange(_))
    ));

    let neg_a = MashupRenderParams {
        target_bpm: 0.0,
        bpm_a: Some(-10.0),
        bpm_b: Some(128.0),
        ..params
    };
    let (rendered, preview) = render_mashup_with_stems(valid_in, valid_in, &neg_a, &cancel)?;
    assert!((preview.effective_bpm - 128.0).abs() < 1e-6);
    assert!(peak_db(&rendered.channels) <= -0.95);
    Ok(())
}
