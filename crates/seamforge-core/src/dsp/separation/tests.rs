use std::f64::consts::TAU;
use std::sync::atomic::AtomicBool;

use crate::dsp::biquad::Biquad;
use crate::error::AppError;

use super::{StemMixInput, separate_backing_and_lead};

fn rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt()
}

fn lowpass_rms(samples: &[f32], cutoff_hz: f64, sr: u32) -> f64 {
    let mut b1 = Biquad::lowpass(cutoff_hz, sr as f64);
    let mut b2 = Biquad::lowpass(cutoff_hz, sr as f64);
    let filtered: Vec<f32> = samples
        .iter()
        .map(|&s| b2.process(b1.process(s as f64)) as f32)
        .collect();
    rms(&filtered)
}

struct SyntheticMix {
    mix: Vec<Vec<f32>>,
    bg_true: Vec<Vec<f32>>,
    lead_true: Vec<Vec<f32>>,
}

fn build_synthetic_mix(sr: u32, duration_sec: f64) -> SyntheticMix {
    let n = (sr as f64 * duration_sec) as usize;
    let mut bg_l = vec![0.0f32; n];
    let mut bg_r = vec![0.0f32; n];
    let mut lead = vec![0.0f32; n];

    let beat_sec = 0.5;
    let mut phase_lead = 0.0f64;

    for i in 0..n {
        let t = i as f64 / sr as f64;
        let sub = 0.30 * (TAU * 80.0 * t).sin();
        let chord_l = 0.16 * (TAU * 261.63 * t).sin() + 0.12 * (TAU * 311.13 * t).sin();
        let chord_r = 0.16 * (TAU * 261.63 * t + 1.3).sin() + 0.12 * (TAU * 392.0 * t).sin();

        let beat_phase = t % beat_sec;
        let kick_env = (-beat_phase * 38.0).exp();
        let kick =
            0.35 * kick_env * (TAU * (55.0 + 95.0 * (-beat_phase * 45.0).exp()) * beat_phase).sin();
        let click = if beat_phase < 0.008 {
            0.22 * (-beat_phase * 400.0).exp() * ((i as f64 * 1.7).sin())
        } else {
            0.0
        };

        bg_l[i] = (sub + chord_l + kick + click) as f32;
        bg_r[i] = (sub + chord_r + kick - click) as f32;

        if (2.2..4.4).contains(&t) {
            let u = (t - 2.2) / 2.2;
            let env = (std::f64::consts::PI * u).sin().powf(0.4);
            let freq = 600.0 + 1200.0 * u;
            phase_lead += TAU * freq / sr as f64;
            lead[i] = (0.28 * env * phase_lead.sin()) as f32;
        }
    }

    let mix_l: Vec<f32> = bg_l.iter().zip(&lead).map(|(b, l)| b + l).collect();
    let mix_r: Vec<f32> = bg_r.iter().zip(&lead).map(|(b, l)| b + l).collect();
    SyntheticMix {
        mix: vec![mix_l, mix_r],
        bg_true: vec![bg_l, bg_r],
        lead_true: vec![lead.clone(), lead],
    }
}

#[test]
fn separation_reconstructs_suppresses_sub_bass_and_improves_lead_snr() -> Result<(), AppError> {
    let sr = 44_100u32;
    let SyntheticMix {
        mix,
        bg_true,
        lead_true,
    } = build_synthetic_mix(sr, 6.0);
    let cancel = AtomicBool::new(false);

    let stems = separate_backing_and_lead(&mix, sr, 1.0, &cancel)?;
    assert_eq!(stems.backing.len(), 2);
    assert_eq!(stems.lead.len(), 2);
    assert_eq!(stems.backing[0].len(), mix[0].len());
    assert_eq!(stems.lead[0].len(), mix[0].len());

    // Complementary reconstruction: backing + lead ~= original (< -30 dB residual).
    for (ch, orig_ch) in mix.iter().enumerate() {
        let residual: Vec<f32> = orig_ch
            .iter()
            .zip(stems.backing[ch].iter().zip(stems.lead[ch].iter()))
            .map(|(&orig, (&b, &l))| orig - (b + l))
            .collect();
        let res_db = 20.0 * ((rms(&residual) + 1e-12) / (rms(orig_ch) + 1e-12)).log10();
        assert!(
            res_db < -30.0,
            "ch {ch} reconstruction residual {res_db:.2} dB should be < -30 dB"
        );
    }

    // Sub-bass (< 120 Hz) suppressed by >= 12 dB in lead stem.
    let mix_sub = lowpass_rms(&mix[0], 120.0, sr);
    let lead_sub = lowpass_rms(&stems.lead[0], 120.0, sr);
    let sub_atten_db = 20.0 * ((mix_sub + 1e-12) / (lead_sub + 1e-12)).log10();
    assert!(
        sub_atten_db >= 12.0,
        "lead sub-bass attenuation {sub_atten_db:.2} dB should be >= 12 dB"
    );

    // Lead stem improves melody-to-backing SNR in the active phrase window.
    let s0 = (2.4 * sr as f64) as usize;
    let s1 = (4.2 * sr as f64) as usize;
    let corr = |a: &[f32], b: &[f32]| -> f64 {
        let num: f64 = a.iter().zip(b).map(|(&x, &y)| x as f64 * y as f64).sum();
        let den = (rms(a) * rms(b) * a.len() as f64).max(1e-12);
        num / den
    };
    let raw_lead_corr = corr(&mix[0][s0..s1], &lead_true[0][s0..s1]);
    let sep_lead_corr = corr(&stems.lead[0][s0..s1], &lead_true[0][s0..s1]);
    let mix_bg_energy = rms(&bg_true[0][s0..s1]);
    let lead_err_vs_true: Vec<f32> = stems.lead[0][s0..s1]
        .iter()
        .zip(&lead_true[0][s0..s1])
        .map(|(&s, &t)| s - t)
        .collect();
    let snr_before = 20.0 * (rms(&lead_true[0][s0..s1]) / mix_bg_energy.max(1e-12)).log10();
    let snr_after = 20.0 * (rms(&lead_true[0][s0..s1]) / rms(&lead_err_vs_true).max(1e-12)).log10();

    assert!(
        sep_lead_corr > raw_lead_corr + 0.15,
        "separated lead correlation ({sep_lead_corr:.3}) should beat raw mix ({raw_lead_corr:.3})"
    );
    assert!(
        snr_after > snr_before + 3.0,
        "lead SNR should improve by >3 dB (before={snr_before:.2} dB, after={snr_after:.2} dB)"
    );
    Ok(())
}

#[test]
fn strength_zero_is_untouched_passthrough_and_stem_input_supports_preseparated()
-> Result<(), AppError> {
    let sr = 44_100u32;
    let sig = vec![vec![0.25f32; 4096], vec![-0.15f32; 4096]];
    let cancel = AtomicBool::new(false);

    let pass = separate_backing_and_lead(&sig, sr, 0.0, &cancel)?;
    assert_eq!(pass.backing, sig);
    assert!(pass.lead.iter().all(|ch| ch.iter().all(|&v| v == 0.0)));

    let custom_bg = vec![vec![0.1f32; 4096], vec![0.1f32; 4096]];
    let custom_ld = vec![vec![0.2f32; 4096], vec![0.2f32; 4096]];
    let input = StemMixInput::from_stems(&sig, &custom_bg, &custom_ld, sr);
    let resolved = input.resolve_stems(0.8, &cancel)?;
    assert_eq!(resolved.backing, custom_bg);
    assert_eq!(resolved.lead, custom_ld);
    Ok(())
}

#[test]
fn separation_respects_cancellation_and_rejects_empty_input() {
    let cancel = AtomicBool::new(true);
    let sig = vec![vec![0.1f32; 2048]];
    assert!(matches!(
        separate_backing_and_lead(&sig, 44_100, 1.0, &cancel),
        Err(AppError::Cancelled)
    ));

    let active = AtomicBool::new(false);
    let empty: Vec<Vec<f32>> = Vec::new();
    assert!(matches!(
        separate_backing_and_lead(&empty, 44_100, 1.0, &active),
        Err(AppError::NoAudioLoaded)
    ));
}
