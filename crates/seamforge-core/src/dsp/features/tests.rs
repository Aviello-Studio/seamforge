use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use rustfft::FftPlanner;

use super::hnr::{HnrPeak, find_hnr_peak};
use super::precondition::*;
use super::*;
use crate::dsp::biquad::Biquad;

fn test_cancel() -> AtomicBool {
    AtomicBool::new(false)
}

struct TestLcg(u64);

impl TestLcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
    }
}

fn compute_autocorr_hnr(
    mono: &[f32],
    sr: f64,
    center: usize,
    win: usize,
    tau_min: usize,
    tau_max: usize,
) -> HnrPeak {
    let zero = HnrPeak {
        r_max: 0.0,
        c_hnr: 0.0,
        f0_hz: 0.0,
    };
    let total = mono.len();
    if total < win || tau_max <= tau_min {
        return zero;
    }
    let half = win / 2;
    let start = center.saturating_sub(half).min(total - win);
    let slice = &mono[start..start + win];

    let step = (sr / 48_000.0).floor().max(1.0) as usize;
    let dec_win = win.div_ceil(step);
    let eff_sr = sr / step as f64;
    let eff_tau_min = (tau_min / step).max(2);
    let eff_tau_max = (tau_max / step).min(dec_win / 2);
    if dec_win < 16 || eff_tau_max <= eff_tau_min {
        return zero;
    }

    let mut mean = 0.0f64;
    for i in 0..dec_win {
        mean += slice[i * step] as f64;
    }
    mean /= dec_win as f64;

    let mut prefix_sq = vec![0.0f64; dec_win + 1];
    let mut x = vec![0.0f64; dec_win];
    for i in 0..dec_win {
        let v = slice[i * step] as f64 - mean;
        x[i] = v;
        prefix_sq[i + 1] = prefix_sq[i] + v * v;
    }
    if prefix_sq[dec_win] <= 1e-10 {
        return zero;
    }

    find_hnr_peak(eff_sr, eff_tau_min, eff_tau_max, |tau| {
        let len = dec_win - tau;
        if len < 8 {
            return 0.0;
        }
        let mut dot = 0.0f64;
        for i in 0..len {
            dot += x[i] * x[i + tau];
        }
        let e0 = prefix_sq[len];
        let e1 = prefix_sq[dec_win] - prefix_sq[tau];
        let denom = (e0 * e1).sqrt();
        if denom > 1e-12 {
            (dot / denom).clamp(-1.0, 1.0)
        } else {
            0.0
        }
    })
}

fn svad_mean_and_max_vcm(frames: &[FrameFeatures]) -> (f64, f32) {
    let mean_svad = frames.iter().map(|f| f.svad as f64).sum::<f64>() / frames.len().max(1) as f64;
    let max_vcm = frames
        .iter()
        .map(|f| f.vocal_cut_mask)
        .fold(0.0f32, f32::max);
    (mean_svad, max_vcm)
}

fn synth_formant_vowel_test(phase: f64, f0: f64, f1: f64, f2: f64) -> f64 {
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
fn preconditioning_removes_dc_and_preserves_multichannel_loudness() {
    let sr = 44_100u32;
    let n = sr as usize * 3;
    let mut left = Vec::with_capacity(n);
    let mut right = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let s = (2.0 * PI * 50.0 * t).sin() as f32 * 0.4 + 0.35;
        left.push(s);
        right.push(s);
    }
    let pre = precondition_audio(&[left, right], sr);
    let mean: f64 = pre.mono.iter().map(|&v| v as f64).sum::<f64>() / pre.mono.len() as f64;
    assert!(mean.abs() < 1e-4, "DC mean not removed: {mean}");

    let feat = extract_features(&pre, &test_cancel()).expect("features ok");
    let mid_frames = &feat.frames[feat.frames.len() / 4..feat.frames.len() * 3 / 4];
    let avg_sub =
        mid_frames.iter().map(|f| f.sub_bass_db as f64).sum::<f64>() / mid_frames.len() as f64;
    let expected_db = 20.0 * (0.4f64 / 2.0f64.sqrt()).log10();
    assert!(
        (avg_sub - expected_db).abs() <= 1.5,
        "50 Hz sub_bass_db out of range: got {avg_sub:.2}, expected {expected_db:.2}"
    );

    let sine_440: Vec<f32> = (0..n)
        .map(|i| (2.0 * PI * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.5)
        .collect();
    let surround = vec![
        vec![0.0f32; n],
        vec![0.0f32; n],
        sine_440,
        vec![0.0f32; n],
        vec![0.0f32; n],
        vec![0.0f32; n],
    ];
    let pre_51 = precondition_audio(&surround, sr);
    let rms_51 = (pre_51.mono.iter().map(|&v| (v as f64).powi(2)).sum::<f64>()
        / pre_51.mono.len() as f64)
        .sqrt();
    let naive_rms = (0.5 / 6.0) / 2.0f64.sqrt();
    assert!(
        rms_51 > naive_rms * 2.2,
        "5.1 center channel overly attenuated: got {rms_51:.4}, naive {naive_rms:.4}"
    );
}

#[test]
fn unweighted_sub_bass_35_to_80hz_is_not_masked() {
    let sr = 44_100u32;
    let n = sr as usize * 3;
    let mut with_sub = Vec::with_capacity(n);
    let mut without_sub = Vec::with_capacity(n);
    let mut pure_45 = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let s45 = (2.0 * PI * 45.0 * t).sin() as f32 * 0.35;
        let s2k = (2.0 * PI * 2000.0 * t).sin() as f32 * 0.15;
        with_sub.push(s45 + s2k);
        without_sub.push(s2k);
        pure_45.push(s45);
    }

    let f_with = extract_features(&precondition_audio(&[with_sub], sr), &test_cancel()).unwrap();
    let f_without =
        extract_features(&precondition_audio(&[without_sub], sr), &test_cancel()).unwrap();
    let f_pure = extract_features(&precondition_audio(&[pure_45], sr), &test_cancel()).unwrap();

    let mid = f_with.frames.len() / 2;
    let delta = f_with.frames[mid].sub_bass_db - f_without.frames[mid].sub_bass_db;
    assert!(
        delta >= 18.0,
        "Unweighted 45 Hz sub-bass delta too small: {delta:.2} dB"
    );
    assert!(
        f_pure.frames[mid].bands4[0] > f_pure.frames[mid].bands4[2] + 20.0,
        "45 Hz pure sine should dominate sub-bass band over vocal band"
    );
}

#[test]
fn hpss_and_tuning_compensated_cens_chroma() {
    let sr = 44_100u32;
    let n = sr as usize * 4;
    let ratio = 448.0 / 440.0;
    let mut sig = vec![0.0f32; n];
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let triad = (2.0 * PI * 220.0 * ratio * t).sin()
            + (2.0 * PI * 277.1826 * ratio * t).sin()
            + (2.0 * PI * 329.6276 * ratio * t).sin();
        let distorted = (triad * 1.4).tanh() * 0.35;
        let click_phase = (t % 0.25) * sr as f64;
        let click = if click_phase < 16.0 { 0.45 } else { 0.0 };
        *s = (distorted + click).clamp(-0.98, 0.98) as f32;
    }
    let feat = extract_features(&precondition_audio(&[sig], sr), &test_cancel()).unwrap();
    assert!(
        (feat.tuning_cents - 31.2).abs() <= 8.0,
        "Expected tuning near +31.2 cents, got {:.2}",
        feat.tuning_cents
    );

    let mid = &feat.frames[feat.frames.len() / 3..feat.frames.len() * 2 / 3];
    let mut sum_triad = 0.0f64;
    let mut sum_all = 0.0f64;
    for f in mid {
        for (c, &chroma) in f.cens_chroma.iter().enumerate() {
            let p = (chroma as f64).powi(2);
            sum_all += p;
            if c == 9 || c == 1 || c == 4 {
                sum_triad += p;
            }
        }
    }
    let frac = sum_triad / sum_all.max(1e-12);
    assert!(
        frac >= 0.72,
        "CENS chroma missed A-C#-E triad under distortion/detune: {frac:.3}"
    );
}

#[test]
fn mfcc_delta_and_spectral_contrast_separate_tonal_from_noise() {
    let sr = 44_100u32;
    let n = sr as usize * 3;
    let mut vowel = vec![0.0f32; n];
    for (i, s) in vowel.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let f0 = if t < 1.5 { 330.0 } else { 440.0 };
        *s = ((2.0 * PI * f0 * t).sin() * 0.40
            + (2.0 * PI * 2.0 * f0 * t).sin() * 0.25
            + (2.0 * PI * 3.0 * f0 * t).sin() * 0.15) as f32;
    }
    let vowel_rms = (vowel.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n as f64).sqrt();

    let mut lcg = TestLcg(0x55AA_1234);
    let mut noise: Vec<f32> = (0..n).map(|_| lcg.next_f64() as f32).collect();
    let noise_rms = (noise.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n as f64).sqrt();
    let gain = (vowel_rms / noise_rms.max(1e-9)) as f32;
    for s in &mut noise {
        *s *= gain;
    }

    let fv = extract_features(&precondition_audio(&[vowel], sr), &test_cancel()).unwrap();
    let fn_ = extract_features(&precondition_audio(&[noise], sr), &test_cancel()).unwrap();

    let mean_contrast = |frames: &[FrameFeatures]| -> f64 {
        frames
            .iter()
            .map(|f| f.contrast.iter().map(|&x| x as f64).sum::<f64>() / NUM_CONTRAST as f64)
            .sum::<f64>()
            / frames.len() as f64
    };
    let cv = mean_contrast(&fv.frames);
    let cn = mean_contrast(&fn_.frames);
    assert!(
        cv >= 2.0 * cn,
        "Vowel contrast ({cv:.3}) did not exceed 2x noise contrast ({cn:.3})"
    );

    let fps = fv.frames_per_sec;
    let trans_idx = (1.5 * fps).round() as usize;
    let rad = (0.060 * fps).round() as usize;
    let peak_trans = fv.frames
        [trans_idx.saturating_sub(rad)..=(trans_idx + rad).min(fv.frames.len() - 1)]
        .iter()
        .map(|f| f.delta_mfcc_norm)
        .fold(0.0f32, f32::max);
    let steady_idx = (0.75 * fps).round() as usize;
    let steady = fv.frames[steady_idx].delta_mfcc_norm.max(1e-4);
    assert!(
        peak_trans >= 2.5 * steady,
        "delta_mfcc_norm failed to spike at 1.5s transition: peak={peak_trans:.3}, steady={steady:.3}"
    );
}

#[test]
fn svad_rejects_mono_piano_chords_detects_wide_double_tracked_vocal_and_consonants() {
    let sr = 44_100u32;

    let n_piano = sr as usize * 3;
    let chord = [261.63f64, 329.63, 392.00, 493.88];
    let piano: Vec<f32> = (0..n_piano)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let env = (-t * 1.6).exp();
            let mut s = 0.0;
            for &f in &chord {
                s += (2.0 * PI * f * t).sin() * 0.18 + (2.0 * PI * 2.0 * f * t).sin() * 0.07;
            }
            (s * env) as f32
        })
        .collect();
    let fp = extract_features(&precondition_audio(&[piano], sr), &test_cancel()).unwrap();
    let (mean_svad_piano, _) = svad_mean_and_max_vcm(&fp.frames);
    assert!(
        mean_svad_piano < 0.35,
        "Mono piano chord falsely triggered SVAD: {mean_svad_piano:.3}"
    );

    let n_voc = sr as usize * 3;
    let delay_samples = (0.014 * sr as f64).round() as usize;
    let detune_r = 2.0f64.powf(8.0 / 1200.0);
    let detune_l = 2.0f64.powf(-8.0 / 1200.0);
    let mut left = vec![0.0f32; n_voc];
    let mut right = vec![0.0f32; n_voc];
    let mut phase_l = 0.0f64;
    let mut phase_r = 0.0f64;
    for i in 0..n_voc {
        let t = i as f64 / sr as f64;
        let f0 = 260.0 + 24.0 * (2.0 * PI * 0.6 * t).sin() + 5.0 * (2.0 * PI * 5.5 * t).sin();
        let w = 0.5 - 0.5 * (2.0 * PI * 0.75 * t).cos();
        let f1 = 300.0 + 430.0 * w;
        let f2 = 2200.0 - 1300.0 * w;
        phase_l += 2.0 * PI * f0 * detune_l / sr as f64;
        phase_r += 2.0 * PI * f0 * detune_r / sr as f64;
        left[i] = (synth_formant_vowel_test(phase_l, f0 * detune_l, f1, f2) * 0.45) as f32;
        if i >= delay_samples {
            right[i] = (synth_formant_vowel_test(phase_r, f0 * detune_r, f1, f2) * 0.45) as f32;
        }
    }
    let fv = extract_features(&precondition_audio(&[left, right], sr), &test_cancel()).unwrap();
    let active_voc = fv.frames[4..fv.frames.len() - 4]
        .iter()
        .filter(|f| f.svad >= 0.60)
        .count();
    let frac = active_voc as f64 / (fv.frames.len() - 8) as f64;
    let mean_svad = fv.frames[4..fv.frames.len() - 4]
        .iter()
        .map(|f| f.svad as f64)
        .sum::<f64>()
        / (fv.frames.len() - 8) as f64;
    let min_svad = fv.frames[4..fv.frames.len() - 4]
        .iter()
        .map(|f| f.svad)
        .fold(1.0f32, f32::min);
    assert!(
        frac >= 0.75,
        "Wide double-tracked vocal missed SVAD: only {frac:.2} >= 0.60 (mean={mean_svad:.3}, min={min_svad:.3})"
    );

    let n_c = sr as usize * 3;
    let mut sig_c = vec![0.0f32; n_c];
    let mut lcg = TestLcg(0xCAFE_BABE);
    let mut hp1 = Biquad::highpass(4500.0, sr as f64);
    let mut lp1 = Biquad::lowpass(8500.0, sr as f64);
    let mut phase_c = 0.0f64;
    for (i, s) in sig_c.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        if (0.2..1.2).contains(&t) {
            let f0 = 240.0 + 18.0 * (2.0 * PI * 0.7 * t).sin() + 4.0 * (2.0 * PI * 5.5 * t).sin();
            let w = 0.5 - 0.5 * (2.0 * PI * 1.0 * (t - 0.2)).cos();
            let f1 = 290.0 + 440.0 * w;
            let f2 = 2250.0 - 1250.0 * w;
            phase_c += 2.0 * PI * f0 / sr as f64;
            *s = (0.45 * synth_formant_vowel_test(phase_c, f0, f1, f2)) as f32;
        } else if (1.2..1.32).contains(&t) {
            let n_bp = lp1.process(hp1.process(lcg.next_f64()));
            *s = (n_bp * 0.30) as f32;
        } else if (2.2..2.25).contains(&t) {
            let env = (-(t - 2.2) * 80.0).exp();
            *s = ((2.0 * PI * 6000.0 * t).sin() * 0.25 + lcg.next_f64() * 0.15) as f32 * env as f32;
        }
    }
    let fc = extract_features(&precondition_audio(&[sig_c], sr), &test_cancel()).unwrap();
    let fps = fc.frames_per_sec;
    let s_lo = (1.20 * fps).round() as usize;
    let s_hi = (1.32 * fps).round() as usize;
    let s_peak = fc.frames[s_lo..=s_hi.min(fc.frames.len() - 1)]
        .iter()
        .map(|f| f.vocal_cut_mask)
        .fold(0.0f32, f32::max);
    let hat_lo = (2.20 * fps).round() as usize;
    let hat_hi = (2.25 * fps).round() as usize;
    let hat_peak = fc.frames[hat_lo..=hat_hi.min(fc.frames.len() - 1)]
        .iter()
        .map(|f| f.vocal_cut_mask)
        .fold(0.0f32, f32::max);
    assert!(s_peak >= 0.50, "/s/ consonant mask too low: {s_peak:.3}");
    assert!(
        hat_peak < 0.25,
        "Isolated hi-hat falsely triggered vocal_cut_mask: {hat_peak:.3}"
    );
}

#[test]
fn svad_rejects_guitar_arpeggio_piano_progression_rubato_piano_and_sine_chords() {
    let sr = 44_100u32;

    let n_arp = sr as usize * 12;
    let arp_notes = [
        [196.00, 246.94, 293.66, 392.00],
        [174.61, 220.00, 261.63, 349.23],
        [164.81, 196.00, 246.94, 329.63],
        [146.83, 220.00, 293.66, 369.99],
    ];
    let beat_sec = 0.6;
    let mut guitar = vec![0.0f32; n_arp];
    for (i, s) in guitar.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / beat_sec).floor() as usize;
        let in_beat = t - b_idx as f64 * beat_sec;
        let bar = (b_idx / 4) % arp_notes.len();
        let note_f = arp_notes[bar][b_idx % 4];
        let env = (in_beat / 0.004).min(1.0) * (-in_beat * 4.5).exp();
        let sig = 0.55 * (2.0 * PI * note_f * t).sin()
            + 0.28 * (2.0 * PI * 2.0 * note_f * t).sin()
            + 0.14 * (2.0 * PI * 3.0 * note_f * t).sin();
        *s = (sig * env * 0.45) as f32;
    }
    let fg = extract_features(&precondition_audio(&[guitar], sr), &test_cancel()).unwrap();
    let (mean_svad_g, max_vcm_g) = svad_mean_and_max_vcm(&fg.frames);
    let (max_idx, max_svad_g) = fg
        .frames
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.svad.total_cmp(&b.1.svad))
        .map_or((0, 0.0), |(idx, f)| (idx, f.svad));
    let max_cons_g = fg
        .frames
        .iter()
        .map(|f| f.consonant_mask)
        .fold(0.0f32, f32::max);
    let mf = &fg.frames[max_idx];
    assert!(
        mean_svad_g < 0.25 && max_vcm_g < 0.40,
        "Mono acoustic guitar arpeggio falsely triggered SVAD: mean={mean_svad_g:.3}, max_vcm={max_vcm_g:.3}, max_svad={max_svad_g:.3} at idx={max_idx} (hnr={:.3}, dm={:.3}, flat={:.3}, rms={:.1}), max_cons={max_cons_g:.3}",
        mf.hnr_pitch,
        mf.delta_mfcc_norm,
        mf.flatness,
        mf.rms_db
    );

    let n_pno = sr as usize * 12;
    let pno_chords = [
        [261.63, 329.63, 392.00],
        [220.00, 261.63, 329.63],
        [174.61, 220.00, 261.63],
        [196.00, 246.94, 293.66],
    ];
    let pno_beat = 60.0 / 108.0;
    let mut piano = vec![0.0f32; n_pno];
    for (i, s) in piano.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / pno_beat).floor() as usize;
        let bar = (b_idx / 4) % pno_chords.len();
        let in_bar = t - (b_idx / 4) as f64 * (4.0 * pno_beat);
        let env = (in_bar / 0.005).min(1.0) * (-in_bar * 1.4).exp();
        let mut acc = 0.0;
        for &f in &pno_chords[bar] {
            acc += (2.0 * PI * f * t).sin() * 0.20 + (2.0 * PI * 2.0 * f * t).sin() * 0.08;
        }
        *s = (acc * env) as f32;
    }
    let fp = extract_features(&precondition_audio(&[piano], sr), &test_cancel()).unwrap();
    let (mean_svad_p, max_vcm_p) = svad_mean_and_max_vcm(&fp.frames);
    assert!(
        mean_svad_p < 0.25 && max_vcm_p < 0.40,
        "Mono piano chord progression falsely triggered SVAD: mean={mean_svad_p:.3}, max_vcm={max_vcm_p:.3}"
    );

    let n_sine = sr as usize * 8;
    let mut s_l = vec![0.0f32; n_sine];
    let mut s_r = vec![0.0f32; n_sine];
    for i in 0..n_sine {
        let t = i as f64 / sr as f64;
        s_l[i] = ((2.0 * PI * 220.0 * t).sin() * 0.25 + (2.0 * PI * 330.0 * t).sin() * 0.25) as f32;
        s_r[i] = ((2.0 * PI * 220.0 * t + 0.3).sin() * 0.25
            + (2.0 * PI * 330.0 * t + 0.5).sin() * 0.25) as f32;
    }
    let fs = extract_features(&precondition_audio(&[s_l, s_r], sr), &test_cancel()).unwrap();
    let (mean_svad_s, max_vcm_s) = svad_mean_and_max_vcm(&fs.frames);
    assert!(
        mean_svad_s < 0.15 && max_vcm_s < 0.20,
        "Stereo 220/330 Hz sine chord falsely triggered SVAD: mean={mean_svad_s:.3}, max_vcm={max_vcm_s:.3}"
    );

    let mut pno_beats = Vec::new();
    let mut t_acc = 0.0f64;
    let mut b_cnt = 0usize;
    while t_acc < 16.0 {
        pno_beats.push(t_acc);
        let bpm_b = 78.0 + 12.0 * (2.0 * PI * (b_cnt as f64 / 8.0)).sin();
        t_acc += 60.0 / bpm_b;
        b_cnt += 1;
    }
    let n_rub = sr as usize * 16;
    let mut rub_piano = vec![0.0f32; n_rub];
    let mut b_ptr = 0usize;
    for (i, s) in rub_piano.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        while b_ptr + 1 < pno_beats.len() && t >= pno_beats[b_ptr + 1] {
            b_ptr += 1;
        }
        let in_b = (t - pno_beats[b_ptr]).max(0.0);
        let env = (in_b / 0.005).min(1.0) * (-in_b * 2.2).exp();
        let ch = pno_chords[b_ptr % pno_chords.len()];
        let mut acc = 0.0;
        for &f in &ch {
            acc += (2.0 * PI * f * t).sin() * 0.18 + (2.0 * PI * 2.0 * f * t).sin() * 0.07;
        }
        *s = (acc * env) as f32;
    }
    let fr = extract_features(&precondition_audio(&[rub_piano], sr), &test_cancel()).unwrap();
    let (mean_svad_r, max_vcm_r) = svad_mean_and_max_vcm(&fr.frames);
    assert!(
        mean_svad_r < 0.25 && max_vcm_r < 0.40,
        "Rubato solo piano falsely triggered SVAD: mean={mean_svad_r:.3}, max_vcm={max_vcm_r:.3}"
    );
}

#[test]
fn svad_rejects_vibrato_solo_cello_and_string_ensemble() {
    let sr = 44_100u32;
    let n = sr as usize * 6;
    let notes = [146.83f64, 164.81, 196.00, 174.61];

    let mut cello_tilt = vec![0.0f32; n];
    let mut ph1 = 0.0f64;
    for (i, s) in cello_tilt.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let f_base = notes[((t / 1.5) as usize) % notes.len()];
        let f0 = f_base * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
        ph1 += 2.0 * PI * f0 / sr as f64;
        let mut acc = 0.0f64;
        for k in 1..=15 {
            acc += (k as f64 * ph1).sin() / (k as f64).powf(1.2);
        }
        *s = (acc * 0.28) as f32;
    }
    let f1 = extract_features(&precondition_audio(&[cello_tilt], sr), &test_cancel()).unwrap();
    let (mean1, max_vcm1) = svad_mean_and_max_vcm(&f1.frames);
    assert!(
        mean1 < 0.10 && max_vcm1 < 0.15,
        "Cello 1/k FP: mean={mean1:.3}, max_vcm={max_vcm1:.3}"
    );

    let mut cello_body = vec![0.0f32; n];
    let mut ph2 = 0.0f64;
    for (i, s) in cello_body.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let f_base = notes[((t / 0.5) as usize) % notes.len()];
        let f0 = f_base * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
        ph2 += 2.0 * PI * f0 / sr as f64;
        let mut acc = 0.0f64;
        for k in 1..=15 {
            let fk = k as f64 * f0;
            let body = 0.55
                / ((1.0 - (fk / 200.0).powi(2)).powi(2) + (fk / (3.0 * 200.0)).powi(2)).sqrt()
                + 0.70
                    / ((1.0 - (fk / 460.0).powi(2)).powi(2) + (fk / (4.0 * 460.0)).powi(2)).sqrt()
                + 0.40
                    / ((1.0 - (fk / 2200.0).powi(2)).powi(2) + (fk / (5.0 * 2200.0)).powi(2))
                        .sqrt();
            acc += (body / k as f64) * (k as f64 * ph2).sin();
        }
        *s = (acc * 0.26) as f32;
    }
    let f2 = extract_features(&precondition_audio(&[cello_body], sr), &test_cancel()).unwrap();
    let (mean2, max_vcm2) = svad_mean_and_max_vcm(&f2.frames);
    assert!(
        mean2 < 0.10 && max_vcm2 < 0.15,
        "Cello body FP: mean={mean2:.3}, max_vcm={max_vcm2:.3}"
    );

    let triad = [220.0f64, 261.63, 329.63];
    let detunes = [-12.0f64, -4.0, 5.0, 11.0];
    let ens: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let mut acc = 0.0f64;
            for &f in &triad {
                for &ct in &detunes {
                    let fc = f * 2.0f64.powf(ct / 1200.0);
                    for k in 1..=8 {
                        acc += (2.0 * PI * k as f64 * fc * t).sin() / k as f64;
                    }
                }
            }
            (acc * 0.03) as f32
        })
        .collect();
    let f3 = extract_features(&precondition_audio(&[ens], sr), &test_cancel()).unwrap();
    let (mean3, _) = svad_mean_and_max_vcm(&f3.frames);
    let mut vcms: Vec<f32> = f3.frames.iter().map(|f| f.vocal_cut_mask).collect();
    vcms.sort_by(|a, b| a.total_cmp(b));
    let p90_vcm = vcms[(vcms.len() - 1) * 90 / 100];
    assert!(
        mean3 < 0.15 && p90_vcm < 0.25,
        "String ensemble FP: mean={mean3:.3}, p90_vcm={p90_vcm:.3}"
    );
}

#[test]
fn svad_detects_steady_f0_vowel_and_autotuned_vocal_without_vibrato() {
    let sr = 44_100u32;
    let n = sr as usize * 4;

    let hb_sig: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let w = 0.5 - 0.5 * (2.0 * PI * 0.7 * t).cos();
            let a = [0.60, 0.25, 0.10, 0.04, 0.02];
            let b = [0.14, 0.12, 0.34, 0.26, 0.14];
            let mut s = 0.0f64;
            for k in 1..=5 {
                let g = (1.0 - w) * a[k - 1] + w * b[k - 1];
                s += g * (2.0 * PI * k as f64 * 240.0 * t).sin();
            }
            (s * 0.45) as f32
        })
        .collect();
    let f_hb = extract_features(&precondition_audio(&[hb_sig], sr), &test_cancel()).unwrap();
    let int_hb = &f_hb.frames[10..f_hb.frames.len() - 10];
    let mean_hb = int_hb.iter().map(|f| f.svad as f64).sum::<f64>() / int_hb.len() as f64;
    let frac_hb = int_hb.iter().filter(|f| f.svad >= 0.60).count() as f64 / int_hb.len() as f64;
    assert!(
        mean_hb >= 0.55 && frac_hb >= 0.75,
        "Steady-F0 HB vowel FN: mean={mean_hb:.3}, frac={frac_hb:.3}"
    );

    let vowels = [
        (730.0, 1090.0),
        (270.0, 2290.0),
        (300.0, 870.0),
        (530.0, 1840.0),
    ];
    let form_sig: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let (f1, f2) = vowels[((t / 0.8) as usize) % vowels.len()];
            (synth_formant_vowel_test(2.0 * PI * 200.0 * t, 200.0, f1, f2) * 0.45) as f32
        })
        .collect();
    let f_fm = extract_features(&precondition_audio(&[form_sig], sr), &test_cancel()).unwrap();
    let int_fm = &f_fm.frames[10..f_fm.frames.len() - 10];
    let mean_fm = int_fm.iter().map(|f| f.svad as f64).sum::<f64>() / int_fm.len() as f64;
    let max_fm = int_fm.iter().map(|f| f.svad).fold(0.0f32, f32::max);
    assert!(
        mean_fm >= 0.50 && max_fm >= 0.70,
        "Steady-F0 formant vowel FN: mean={mean_fm:.3}, max={max_fm:.3}"
    );

    let auto_notes = [261.63f64, 293.66, 329.63, 293.66];
    let mut ph_a = 0.0f64;
    let auto_sig: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let idx = ((t / 0.8) as usize) % auto_notes.len();
            let f0 = auto_notes[idx];
            let (f1, f2) = vowels[idx];
            ph_a += 2.0 * PI * f0 / sr as f64;
            (synth_formant_vowel_test(ph_a, f0, f1, f2) * 0.45) as f32
        })
        .collect();
    let f_au = extract_features(&precondition_audio(&[auto_sig], sr), &test_cancel()).unwrap();
    let int_au = &f_au.frames[10..f_au.frames.len() - 10];
    let mean_au = int_au.iter().map(|f| f.svad as f64).sum::<f64>() / int_au.len() as f64;
    let frac_au = int_au.iter().filter(|f| f.svad >= 0.60).count() as f64 / int_au.len() as f64;
    assert!(
        mean_au >= 0.60 && frac_au >= 0.70,
        "Autotuned vocal FN: mean={mean_au:.3}, frac={frac_au:.3}"
    );
}

#[test]
fn high_sample_rate_192khz_preserves_physical_windowing_and_svad() {
    let sr = 192_000u32;
    let n = sr as usize * 5;
    let vowels = [
        (730.0, 1090.0),
        (270.0, 2290.0),
        (300.0, 870.0),
        (530.0, 1840.0),
    ];
    let voc: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let (f1, f2) = vowels[((t / 0.8) as usize) % vowels.len()];
            (synth_formant_vowel_test(2.0 * PI * 240.0 * t, 240.0, f1, f2) * 0.45) as f32
        })
        .collect();
    let feat = extract_features(&precondition_audio(&[voc], sr), &test_cancel()).unwrap();
    assert_eq!(feat.frame_size_main, 8192);
    assert_eq!(feat.frame_size_long, 16_384);
    assert_eq!(feat.hop_size, 2048);
    assert!((feat.frames_per_sec - 93.75).abs() < 0.01);
    let int_v = &feat.frames[10..feat.frames.len() - 10];
    let mean_v = int_v.iter().map(|f| f.svad as f64).sum::<f64>() / int_v.len() as f64;
    let max_v = int_v.iter().map(|f| f.svad).fold(0.0f32, f32::max);
    assert!(
        mean_v >= 0.45 && max_v >= 0.65,
        "192kHz vocal SVAD failed: mean={mean_v:.3}, max={max_v:.3}"
    );

    let mut ph = 0.0f64;
    let cello: Vec<f32> = (0..n)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let f0 = 164.81 * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
            ph += 2.0 * PI * f0 / sr as f64;
            let mut acc = 0.0f64;
            for k in 1..=15 {
                acc += (k as f64 * ph).sin() / (k as f64).powf(1.2);
            }
            (acc * 0.28) as f32
        })
        .collect();
    let fc = extract_features(&precondition_audio(&[cello], sr), &test_cancel()).unwrap();
    let mean_c = fc.frames.iter().map(|f| f.svad as f64).sum::<f64>() / fc.frames.len() as f64;
    assert!(mean_c < 0.10, "192kHz cello FP: mean={mean_c:.3}");
}

#[test]
fn acf_fft_matches_direct_autocorrelation_exactly() {
    let sr = 44_100.0f64;
    let n = 44_100usize;
    let win = 1588usize;
    let tau_min = (sr / 500.0).floor() as usize;
    let tau_max = (sr / 80.0).ceil() as usize;

    let mut planner = FftPlanner::<f32>::new();
    let mut worker = AcfFftWorker::new(&mut planner, win, tau_max);

    let signals: [Vec<f32>; 3] = [
        (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                (0.45 * (2.0 * PI * 220.0 * t).sin()
                    + 0.25 * (2.0 * PI * 440.0 * t + 0.4).sin()
                    + 0.12 * (2.0 * PI * 660.0 * t).sin()) as f32
            })
            .collect(),
        (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                (1e-4 * (2.0 * PI * 311.13 * t).sin()) as f32
            })
            .collect(),
        (0..n)
            .map(|i| {
                let t = i as f64 / sr;
                let pseudo = ((i as u64).wrapping_mul(6364136223846793005).wrapping_add(1) >> 33)
                    as f64
                    / (1u64 << 31) as f64
                    * 2.0
                    - 1.0;
                (0.3 * (2.0 * PI * 185.0 * t).sin() + 0.18 * pseudo) as f32
            })
            .collect(),
    ];

    for sig in &signals {
        for &center in &[4096usize, 12_345, 25_000] {
            let ref_pk = compute_autocorr_hnr(sig, sr, center, win, tau_min, tau_max);
            let fft_pk = worker.compute_hnr(sig, sr, center, win, tau_min, tau_max);
            assert!(
                (ref_pk.r_max - fft_pk.r_max).abs() < 1e-4,
                "r_max mismatch: ref={} fft={}",
                ref_pk.r_max,
                fft_pk.r_max
            );
            assert!(
                (ref_pk.c_hnr - fft_pk.c_hnr).abs() < 1e-4,
                "c_hnr mismatch: ref={} fft={}",
                ref_pk.c_hnr,
                fft_pk.c_hnr
            );
            assert!(
                (ref_pk.f0_hz - fft_pk.f0_hz).abs() < 0.05,
                "f0 mismatch: ref={} fft={}",
                ref_pk.f0_hz,
                fft_pk.f0_hz
            );
        }
    }
}

#[test]
fn hpss_sliding_median_matches_direct_median_for_even_windows() {
    let num_frames = 12usize;
    let l_h = 4usize;
    let l_p = 6usize;
    let mut rng = TestLcg(0xA5A5_1234_5678_9ABC);
    let mut s_harm = vec![0.0f32; num_frames * HPSS_BINS];
    for slot in &mut s_harm {
        *slot = (rng.next_f64().abs() * 3.0) as f32;
    }

    let got = compute_hpss_harmonic(&s_harm, num_frames, l_h, l_p);
    assert_eq!(got.len(), s_harm.len());

    let direct_median = |vals: &mut [f32]| -> f32 {
        let mid = vals.len() / 2;
        let (_, m, _) = vals.select_nth_unstable_by(mid, |a, b| a.to_bits().cmp(&b.to_bits()));
        *m
    };

    let h_half = l_h / 2;
    let p_half = l_p / 2;
    let mut h_ref = vec![0.0f32; num_frames * HPSS_BINS];
    let mut win_h = vec![0.0f32; l_h];
    for t in 0..num_frames {
        for m in 0..HPSS_BINS {
            for (j, slot) in win_h.iter_mut().enumerate() {
                let tt = (t as isize + j as isize - h_half as isize)
                    .clamp(0, num_frames as isize - 1) as usize;
                *slot = s_harm[tt * HPSS_BINS + m];
            }
            h_ref[t * HPSS_BINS + m] = direct_median(&mut win_h);
        }
    }

    let mut win_p = vec![0.0f32; l_p];
    for t in 0..num_frames {
        for m in 0..HPSS_BINS {
            for (j, slot) in win_p.iter_mut().enumerate() {
                let mm = (m as isize + j as isize - p_half as isize)
                    .clamp(0, HPSS_BINS as isize - 1) as usize;
                *slot = s_harm[t * HPSS_BINS + mm];
            }
            let p_m = direct_median(&mut win_p);
            let h_m = h_ref[t * HPSS_BINS + m];
            let h2 = (h_m as f64) * (h_m as f64);
            let p2 = (p_m as f64) * (p_m as f64);
            let expected = ((h2 / (h2 + p2 + 1e-12)) * s_harm[t * HPSS_BINS + m] as f64) as f32;
            let actual = got[t * HPSS_BINS + m];
            assert_eq!(
                actual.to_bits(),
                expected.to_bits(),
                "HPSS mismatch at t={t} m={m}: got={actual} expected={expected}"
            );
        }
    }
}
