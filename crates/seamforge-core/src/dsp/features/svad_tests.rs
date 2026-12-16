use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::{FrameFeatures, extract_features, precondition_audio};
use crate::error::AppError;

fn svad_mean_and_max_vcm(frames: &[FrameFeatures]) -> (f64, f32) {
    let mean_svad = frames.iter().map(|f| f.svad as f64).sum::<f64>() / frames.len().max(1) as f64;
    let max_vcm = frames
        .iter()
        .map(|f| f.vocal_cut_mask)
        .fold(0.0f32, f32::max);
    (mean_svad, max_vcm)
}

fn synth_formant_vowel(phase: f64, f0: f64, f1: f64, f2: f64) -> f64 {
    let mut sum = 0.0f64;
    let mut norm = 0.0f64;
    for k in 1..=12 {
        let fk = k as f64 * f0;
        if fk > 3500.0 {
            break;
        }
        let g1 = 1.0 / ((1.0 - (fk / f1).powi(2)).powi(2) + (fk / (6.0 * f1)).powi(2)).sqrt();
        let g2 = 0.7 / ((1.0 - (fk / f2).powi(2)).powi(2) + (fk / (8.0 * f2)).powi(2)).sqrt();
        let amp = (g1 + g2) / k as f64;
        sum += amp * (k as f64 * phase).sin();
        norm += amp;
    }
    sum / norm.max(1.0)
}

#[test]
fn svad_rejects_expressive_instrumental_leads_filter_sweeps_and_bass_lead_aliasing()
-> Result<(), AppError> {
    let sr = 44_100u32;
    let n = sr as usize * 8;
    let cancel = AtomicBool::new(false);

    // 1. EDM supersaw chord + resonant lowpass filter sweep (350 Hz -> 5000 Hz).
    let detunes = [-18.0f64, -7.0, 0.0, 8.0, 19.0];
    let chords = [
        [220.0f64, 261.63, 329.63],
        [174.61, 220.0, 261.63],
        [196.0, 246.94, 293.66],
        [164.81, 196.0, 246.94],
    ];
    let mut supersaw = vec![0.0f32; n];
    let mut lp_state = 0.0f64;
    let mut lp_band = 0.0f64;
    for (i, slot) in supersaw.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let chord = chords[((t / 2.0) as usize) % chords.len()];
        let mut saw = 0.0f64;
        for &root in &chord {
            for &ct in &detunes {
                let fc = root * 2.0f64.powf(ct / 1200.0);
                for k in 1..=24 {
                    saw += (2.0 * PI * k as f64 * fc * t).sin() / k as f64;
                }
            }
        }
        let cutoff = 350.0 + 4650.0 * (0.5 - 0.5 * (2.0 * PI * 0.25 * t).cos());
        let g = (2.0 * PI * cutoff / sr as f64).min(0.65);
        let hp = saw * 0.03 - lp_state - 0.45 * lp_band;
        lp_band += g * hp;
        lp_state += g * lp_band;
        *slot = (lp_state + 0.15 * (2.0 * PI * 55.0 * t).sin()).clamp(-0.95, 0.95) as f32;
    }
    let f_saw = extract_features(&precondition_audio(&[supersaw], sr), &cancel)?;
    let (mean_saw, max_saw) = svad_mean_and_max_vcm(&f_saw.frames);

    // 2. Expressive synth portamento lead over 110 Hz bass (tests 3:1 and 4:1 sub-harmonic comb rejection).
    let notes = [329.63f64, 392.00, 440.00, 349.23];
    let mut lead = vec![0.0f32; n];
    let mut ph = 0.0f64;
    let mut f_cur = notes[0];
    for (i, slot) in lead.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let target = notes[((t / 1.0) as usize) % notes.len()];
        f_cur += (target - f_cur) * (1.0 - (-1.0 / (0.04 * sr as f64)).exp());
        let f_vib = f_cur * 2.0f64.powf((25.0 * (2.0 * PI * 5.2 * t).sin()) / 1200.0);
        ph += 2.0 * PI * f_vib / sr as f64;
        let mut s = 0.0f64;
        for k in 1..=16 {
            s += (k as f64 * ph).sin() / k as f64;
        }
        let bass = 0.18 * (2.0 * PI * 110.0 * t).sin();
        *slot = (s * 0.22 + bass).clamp(-0.95, 0.95) as f32;
    }
    let f_lead = extract_features(&precondition_audio(&[lead], sr), &cancel)?;
    let (mean_lead, max_lead) = svad_mean_and_max_vcm(&f_lead.frames);

    // 3. Solo brass swell (harmonics opening monotonically with crescendo).
    let mut brass = vec![0.0f32; n];
    let mut ph_b = 0.0f64;
    for (i, slot) in brass.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let swell = 0.25 + 0.75 * (0.5 - 0.5 * (2.0 * PI * 0.35 * t).cos());
        let f0 = 233.08 * 2.0f64.powf((18.0 * (2.0 * PI * 4.8 * t).sin()) / 1200.0);
        ph_b += 2.0 * PI * f0 / sr as f64;
        let mut s = 0.0f64;
        for k in 1..=18 {
            let roll = 1.0 / (k as f64).powf(1.8 - 0.9 * swell);
            s += roll * (k as f64 * ph_b).sin();
        }
        *slot = (s * swell * 0.22) as f32;
    }
    let f_brass = extract_features(&precondition_audio(&[brass], sr), &cancel)?;
    let (mean_brass, max_brass) = svad_mean_and_max_vcm(&f_brass.frames);

    assert!(
        mean_saw < 0.10 && max_saw < 0.20,
        "EDM supersaw filter sweep FP: mean={mean_saw:.3}, max_vcm={max_saw:.3}"
    );
    assert!(
        mean_lead < 0.10 && max_lead < 0.22,
        "Synth portamento lead + bass FP: mean={mean_lead:.3}, max_vcm={max_lead:.3}"
    );
    assert!(
        mean_brass < 0.10 && max_brass < 0.20,
        "Brass crescendo swell FP: mean={mean_brass:.3}, max_vcm={max_brass:.3}"
    );
    Ok(())
}

#[test]
fn svad_bridges_sustained_legato_vowels_and_breaks_cleanly_at_breaths() -> Result<(), AppError> {
    let sr = 44_100u32;
    let cancel = AtomicBool::new(false);
    // Three 2.5 s held sung vowels with vibrato separated by 0.4 s breath pauses.
    let dur_sec = 8.3;
    let n = (sr as f64 * dur_sec).round() as usize;
    let phrases: [(f64, f64, f64, f64, f64); 3] = [
        (0.0, 2.5, 220.0, 730.0, 1090.0),  // "aaaaah"
        (2.9, 5.4, 246.94, 290.0, 2260.0), // "eeeeeh"
        (5.8, 8.3, 220.0, 440.0, 880.0),   // "oooooh"
    ];

    let mut sig = vec![0.0f32; n];
    let mut ph = 0.0f64;
    for (i, slot) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let mut val = 0.0f64;
        for &(s, e, base_f0, f1, f2) in &phrases {
            if t >= s && t < e {
                let env = ((t - s) / 0.06).min(1.0) * ((e - t) / 0.06).min(1.0);
                let f0 = base_f0 * 2.0f64.powf((28.0 * (2.0 * PI * 5.4 * t).sin()) / 1200.0);
                ph += 2.0 * PI * f0 / sr as f64;
                val = 0.48 * env * synth_formant_vowel(ph, f0, f1, f2);
                break;
            }
        }
        *slot = val as f32;
    }

    let feat = extract_features(&precondition_audio(&[sig], sr), &cancel)?;
    let fps = feat.frames_per_sec;

    for &(s, e, _, _, _) in &phrases {
        let mid_lo = ((s + 0.45) * fps).round() as usize;
        let mid_hi = ((e - 0.45) * fps).round().min(feat.frames.len() as f64) as usize;
        let slice = &feat.frames[mid_lo..mid_hi];
        let min_svad = slice.iter().map(|f| f.svad).fold(1.0f32, f32::min);
        let mean_svad = slice.iter().map(|f| f.svad as f64).sum::<f64>() / slice.len() as f64;
        assert!(
            min_svad >= 0.40 && mean_svad >= 0.55,
            "Held vowel [{s}..{e}s] dipped in middle: min={min_svad:.3}, mean={mean_svad:.3}"
        );
    }

    for &(p_s, p_e) in &[(2.58, 2.82), (5.48, 5.72)] {
        let lo = (p_s * fps).round() as usize;
        let hi = (p_e * fps).round().min(feat.frames.len() as f64) as usize;
        let pause_min = feat.frames[lo..hi]
            .iter()
            .map(|f| f.svad)
            .fold(1.0f32, f32::min);
        assert!(
            pause_min <= 0.15,
            "Breath pause [{p_s}..{p_e}s] failed to drop: min={pause_min:.3}"
        );
    }
    Ok(())
}
