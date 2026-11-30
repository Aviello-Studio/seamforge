use std::f64::consts::TAU;
use std::path::Path;

use rustfft::{FftPlanner, num_complex::Complex};

use crate::fixtures::read_wav;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditProfile {
    StrictClean,
    Rhythmic,
    AmbientOrchestral,
    RubatoBeatless,
}

#[derive(Debug, Clone)]
pub struct AuditThresholds {
    pub min_sub_bass_wrap_coherence: f64,
    pub max_sub_bass_dip_db: f64,
    pub max_rms_jump_25ms_db: Option<f64>,
    pub max_rms_jump_100ms_db: f64,
    pub max_vocal_spectral_db: f64,
    pub max_full_spectral_db: f64,
    pub max_wrap_step_abs: f64,
    pub max_step_spike_ratio: f64,
    pub max_seam_dc_step: f64,
    pub max_global_dc: f64,
    pub max_beat_phase_err_ms: Option<f64>,
    pub max_bar_phase_err_beats: Option<f64>,
    pub min_circular_onset_acf: Option<f64>,
}

impl AuditThresholds {
    pub fn for_profile(profile: AuditProfile) -> Self {
        match profile {
            AuditProfile::StrictClean => Self {
                min_sub_bass_wrap_coherence: 0.90,
                max_sub_bass_dip_db: 2.0,
                max_rms_jump_25ms_db: Some(2.5),
                max_rms_jump_100ms_db: 1.5,
                max_vocal_spectral_db: 3.5,
                max_full_spectral_db: 4.5,
                max_wrap_step_abs: 0.03,
                max_step_spike_ratio: 3.0,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: Some(15.0),
                max_bar_phase_err_beats: Some(0.08),
                min_circular_onset_acf: Some(0.75),
            },
            AuditProfile::Rhythmic => Self {
                min_sub_bass_wrap_coherence: 0.75,
                max_sub_bass_dip_db: 4.5,
                max_rms_jump_25ms_db: None,
                max_rms_jump_100ms_db: 3.0,
                max_vocal_spectral_db: 6.0,
                max_full_spectral_db: 7.5,
                max_wrap_step_abs: 0.08,
                max_step_spike_ratio: 3.5,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: Some(35.0),
                max_bar_phase_err_beats: Some(0.18),
                min_circular_onset_acf: Some(0.50),
            },
            AuditProfile::AmbientOrchestral => Self {
                min_sub_bass_wrap_coherence: 0.70,
                max_sub_bass_dip_db: 5.0,
                max_rms_jump_25ms_db: Some(2.5),
                max_rms_jump_100ms_db: 2.5,
                max_vocal_spectral_db: 5.5,
                max_full_spectral_db: 6.5,
                max_wrap_step_abs: 0.05,
                max_step_spike_ratio: 3.0,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: None,
                max_bar_phase_err_beats: None,
                min_circular_onset_acf: None,
            },
            AuditProfile::RubatoBeatless => Self {
                min_sub_bass_wrap_coherence: 0.70,
                max_sub_bass_dip_db: 5.0,
                max_rms_jump_25ms_db: Some(2.5),
                max_rms_jump_100ms_db: 2.5,
                max_vocal_spectral_db: 5.5,
                max_full_spectral_db: 6.5,
                max_wrap_step_abs: 0.05,
                max_step_spike_ratio: 3.0,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: None,
                max_bar_phase_err_beats: None,
                min_circular_onset_acf: None,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuditExpectation {
    pub profile: AuditProfile,
    pub thresholds: AuditThresholds,
    pub fade_samples_hint: Option<usize>,
    pub expected_bpm: Option<f64>,
    pub expected_beats_per_bar: Option<u32>,
    pub min_duration_sec: f64,
}

impl AuditExpectation {
    pub fn new(profile: AuditProfile) -> Self {
        Self {
            profile,
            thresholds: AuditThresholds::for_profile(profile),
            fade_samples_hint: None,
            expected_bpm: None,
            expected_beats_per_bar: None,
            min_duration_sec: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SubBassContinuityMetrics {
    pub sub_bass_present: bool,
    pub wrap_phase_coherence: f64,
    pub cancellation_dip_db: f64,
    pub ref_sub_rms: f64,
    pub min_fade_sub_rms: f64,
}

#[derive(Debug, Clone)]
pub struct RmsJumpMetrics {
    pub jump_25ms_db: f64,
    pub jump_100ms_db: f64,
    pub pre_dbfs: f64,
    pub post_dbfs: f64,
}

#[derive(Debug, Clone)]
pub struct SpectralDistanceMetrics {
    pub vocal_shape_db: f64,
    pub vocal_raw_db: f64,
    pub vocal_cosine_dist: f64,
    pub full_shape_db: f64,
    pub full_raw_db: f64,
    pub full_cosine_dist: f64,
}

#[derive(Debug, Clone)]
pub struct ClickAndDcMetrics {
    pub wrap_step: f64,
    pub internal_max_step: f64,
    pub step_spike_ratio: f64,
    pub accel_jump: f64,
    pub global_dc: f64,
    pub seam_dc_step: f64,
}

#[derive(Debug, Clone)]
pub struct PeriodicityMetrics {
    pub duration_sec: f64,
    pub beat_phase_err_ms: Option<f64>,
    pub bar_phase_err_beats: Option<f64>,
    pub circular_onset_acf: f64,
    pub best_acf_bpm: f64,
}

#[derive(Debug, Clone)]
pub struct SeamAuditReport {
    pub passed: bool,
    pub failures: Vec<String>,
    pub sub_bass: SubBassContinuityMetrics,
    pub rms_jump: RmsJumpMetrics,
    pub spectral: SpectralDistanceMetrics,
    pub click_dc: ClickAndDcMetrics,
    pub periodicity: PeriodicityMetrics,
    pub duration_sec: f64,
    pub sample_rate: u32,
    pub channel_count: usize,
}

// ============================================================================
// Internal Zero-Phase Filter & Signal Helpers (Clean-Room Independent DSP)
// ============================================================================

#[derive(Clone, Copy)]
struct EvalBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl EvalBiquad {
    fn highpass_butterworth(fc: f64, sr: u32) -> Self {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let w0 = TAU * (fc / sr.max(1) as f64).clamp(1e-6, 0.45);
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let opc = 1.0 + cos_w0;
        Self {
            b0: (0.5 * opc) / a0,
            b1: -opc / a0,
            b2: (0.5 * opc) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn lowpass_butterworth(fc: f64, sr: u32) -> Self {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let w0 = TAU * (fc / sr.max(1) as f64).clamp(1e-6, 0.45);
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        let omc = 1.0 - cos_w0;
        Self {
            b0: (0.5 * omc) / a0,
            b1: omc / a0,
            b2: (0.5 * omc) / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
        }
    }

    fn run_slice(&self, data: &mut [f64]) {
        let mut z1 = 0.0;
        let mut z2 = 0.0;
        for x in data.iter_mut() {
            let inp = *x;
            let y = self.b0 * inp + z1;
            z1 = self.b1 * inp - self.a1 * y + z2;
            z2 = self.b2 * inp - self.a2 * y;
            *x = y;
        }
    }
}

fn estimate_local_omega(signal: &[f64], sr: u32) -> f64 {
    if signal.len() < 4 || sr == 0 {
        return TAU * 60.0 / sr.max(1) as f64;
    }
    let m = ((0.050 * sr as f64).round() as usize).clamp(4, signal.len());
    let s = &signal[signal.len() - m..];
    let mut sum_x2 = 0.0f64;
    let mut sum_dx2 = 0.0f64;
    for k in 1..s.len() {
        sum_x2 += s[k] * s[k];
        let dx = s[k] - s[k - 1];
        sum_dx2 += dx * dx;
    }
    let w_min = TAU * 14.0 / sr as f64;
    let w_max = TAU * 125.0 / sr as f64;
    if sum_x2 > 1e-12 {
        (sum_dx2 / sum_x2).sqrt().clamp(w_min, w_max)
    } else {
        TAU * 60.0 / sr as f64
    }
}

fn fill_damped_c1_forward(dst: &mut [f64], tail: &[f64], sr: u32) {
    if dst.is_empty() || tail.len() < 2 {
        dst.fill(0.0);
        return;
    }
    let w = estimate_local_omega(tail, sr);
    let v = tail[tail.len() - 1];
    let d = tail[tail.len() - 1] - tail[tail.len() - 2];
    let tau = (0.150 * sr as f64).max(16.0);
    let len = dst.len();
    for (idx, slot) in dst.iter_mut().enumerate() {
        let k = (idx + 1) as f64;
        let taper = (-k / tau).exp() * (1.0 - (idx as f64 / len as f64));
        *slot = (v * (w * k).cos() + (d / w) * (w * k).sin()) * taper;
    }
}

fn burg_edge_predict(lp_edge: &[f64], stride: usize, skip_dec: usize) -> Option<Vec<f64>> {
    if stride == 0 || skip_dec == 0 || lp_edge.is_empty() {
        return None;
    }
    let dec_total = (lp_edge.len() - 1) / stride + 1;
    if dec_total <= skip_dec + 32 {
        return None;
    }
    // Build reversed interior training slice (ordered toward t = 0)
    let mut train: Vec<f64> = (skip_dec..dec_total)
        .rev()
        .map(|k| lp_edge[k * stride])
        .collect();
    let m_tr = train.len();
    let mean_tr = train.iter().sum::<f64>() / m_tr as f64;
    for x in &mut train {
        *x -= mean_tr;
    }

    let order = 16usize.min(m_tr / 4);
    if order < 2 {
        return None;
    }
    let mut ef = train.clone();
    let mut eb = train.clone();
    let mut a = vec![0.0f64; order + 1];
    let mut a_next = vec![0.0f64; order + 1];
    a[0] = 1.0;

    for m in 1..=order {
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for t in m..m_tr {
            num += ef[t] * eb[t - 1];
            den += ef[t] * ef[t] + eb[t - 1] * eb[t - 1];
        }
        if den <= 1e-24 {
            break;
        }
        let k = (-2.0 * num / den).clamp(-0.985, 0.985);
        a_next[0] = 1.0;
        for j in 1..m {
            a_next[j] = a[j] + k * a[m - j];
        }
        a_next[m] = k;
        a[..=m].copy_from_slice(&a_next[..=m]);
        for t in (m..m_tr).rev() {
            let fn_v = ef[t] + k * eb[t - 1];
            let bn_v = eb[t - 1] + k * ef[t];
            ef[t] = fn_v;
            eb[t] = bn_v;
        }
    }

    // Predict skip_dec + 1 steps forward from train.last() (t = skip_dec..0..-1 in dec grid)
    let need = skip_dec + 1;
    let mut hist = Vec::with_capacity(m_tr + need);
    hist.extend_from_slice(&train);
    for _ in 0..need {
        let cur = hist.len();
        let mut pred = 0.0f64;
        for j in 1..=order {
            pred -= a[j] * hist[cur - j];
        }
        hist.push(pred);
    }

    // Grid knots: [-stride, 0, stride, ..., (skip_dec + 6) * stride]
    if dec_total <= skip_dec + 6 {
        return None;
    }
    let mut knots = Vec::with_capacity(skip_dec + 8);
    for idx in (0..need).rev() {
        knots.push(hist[m_tr + idx] + mean_tr);
    }
    for k in 0..=6 {
        knots.push(lp_edge[(skip_dec + k) * stride]);
    }

    let out_len = (skip_dec + 4) * stride + 1;
    let mut out = Vec::with_capacity(out_len);
    for t in 0..out_len {
        let g = t / stride;
        let u = (t % stride) as f64 / stride as f64;
        let p0 = knots[g];
        let p1 = knots[g + 1];
        let p2 = knots[g + 2];
        let p3 = knots[g + 3];
        let u2 = u * u;
        let u3 = u2 * u;
        let v = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * u
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * u2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * u3);
        out.push(v);
    }
    Some(out)
}

fn zero_phase_bandpass_20_120(signal: &[f64], sr: u32, pad_len: usize) -> Vec<f64> {
    zero_phase_bandpass_20_120_opt(signal, sr, pad_len, true)
}

fn zero_phase_bandpass_20_120_opt(
    signal: &[f64],
    sr: u32,
    pad_len: usize,
    refine_edges: bool,
) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));

    // Step 1: 140 Hz zero-phase lowpass with odd reflection + optional Burg AR boundary refinement
    let mut lp0_buf = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        lp0_buf.push(2.0 * signal[0] - signal[k]);
    }
    lp0_buf.extend_from_slice(signal);
    for k in 1..=pad {
        lp0_buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    let lp0_stages = [
        EvalBiquad::lowpass_butterworth(140.0, sr),
        EvalBiquad::lowpass_butterworth(140.0, sr),
    ];
    for stage in &lp0_stages {
        stage.run_slice(&mut lp0_buf);
    }
    lp0_buf.reverse();
    for stage in &lp0_stages {
        stage.run_slice(&mut lp0_buf);
    }
    lp0_buf.reverse();

    let mut lp_core = lp0_buf[pad..pad + n].to_vec();
    let lp0_ref = &lp0_buf[pad..pad + n];
    if refine_edges && sr >= 3000 && pad > 0 {
        let stride = (sr as usize / 1500).max(1);
        let skip_dec = ((0.005 * sr as f64).round() as usize / stride).max(2);
        let w_len = ((0.090 * sr as f64).round() as usize).min(n);
        if w_len > (skip_dec + 38) * stride {
            let blend_start = skip_dec * stride;
            if let Some(left_pred) = burg_edge_predict(&lp0_ref[0..w_len], stride, skip_dec) {
                let m_fit = left_pred.len().min(n / 3);
                let blend_span = m_fit.saturating_sub(blend_start).max(1);
                for (t, &pred_v) in left_pred.iter().take(m_fit).enumerate() {
                    if t < blend_start {
                        lp_core[t] = pred_v;
                    } else {
                        let u = (t - blend_start) as f64 / blend_span as f64;
                        let beta = 0.5 * (1.0 - (std::f64::consts::PI * u).cos());
                        lp_core[t] = (1.0 - beta) * pred_v + beta * lp_core[t];
                    }
                }
            }
            let right_rev: Vec<f64> = lp0_ref[n - w_len..n].iter().copied().rev().collect();
            if let Some(right_pred) = burg_edge_predict(&right_rev, stride, skip_dec) {
                let m_fit = right_pred.len().min(n / 3);
                let blend_span = m_fit.saturating_sub(blend_start).max(1);
                for (t, &pred_v) in right_pred.iter().take(m_fit).enumerate() {
                    let idx = n - 1 - t;
                    if t < blend_start {
                        lp_core[idx] = pred_v;
                    } else {
                        let u = (t - blend_start) as f64 / blend_span as f64;
                        let beta = 0.5 * (1.0 - (std::f64::consts::PI * u).cos());
                        lp_core[idx] = (1.0 - beta) * pred_v + beta * lp_core[idx];
                    }
                }
            }
        }
    }
    let mean_lp = lp_core.iter().sum::<f64>() / n as f64;
    let ac_core: Vec<f64> = lp_core.iter().map(|&x| x - mean_lp).collect();

    // Step 2: 14 Hz zero-phase highpass with C1 damped-oscillator extension (zero DC step, zero V-cusp)
    let mut rev_core = ac_core.clone();
    rev_core.reverse();
    let mut left_pad = vec![0.0f64; pad];
    fill_damped_c1_forward(&mut left_pad, &rev_core, sr);
    left_pad.reverse();

    let mut right_pad = vec![0.0f64; pad];
    fill_damped_c1_forward(&mut right_pad, &ac_core, sr);

    let mut hp_buf = Vec::with_capacity(n + 2 * pad);
    hp_buf.extend_from_slice(&left_pad);
    hp_buf.extend_from_slice(&ac_core);
    hp_buf.extend_from_slice(&right_pad);

    let hp_stages = [
        EvalBiquad::highpass_butterworth(14.0, sr),
        EvalBiquad::highpass_butterworth(14.0, sr),
    ];
    for stage in &hp_stages {
        stage.run_slice(&mut hp_buf);
    }
    hp_buf.reverse();
    for stage in &hp_stages {
        stage.run_slice(&mut hp_buf);
    }
    hp_buf.reverse();

    hp_buf[pad..pad + n].to_vec()
}

fn zero_phase_lowpass_450(signal: &[f64], sr: u32, pad_len: usize) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));
    let mut buf = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        buf.push(2.0 * signal[0] - signal[k]);
    }
    buf.extend_from_slice(signal);
    for k in 1..=pad {
        buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    let stages = [
        EvalBiquad::lowpass_butterworth(450.0, sr),
        EvalBiquad::lowpass_butterworth(450.0, sr),
    ];
    for stage in &stages {
        stage.run_slice(&mut buf);
    }
    buf.reverse();
    for stage in &stages {
        stage.run_slice(&mut buf);
    }
    buf.reverse();
    buf[pad..pad + n].to_vec()
}

fn zero_phase_highpass_140(signal: &[f64], sr: u32, pad_len: usize) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));
    let mut buf = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        buf.push(2.0 * signal[0] - signal[k]);
    }
    buf.extend_from_slice(signal);
    for k in 1..=pad {
        buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    let stages = [
        EvalBiquad::highpass_butterworth(140.0, sr),
        EvalBiquad::highpass_butterworth(140.0, sr),
    ];
    for stage in &stages {
        stage.run_slice(&mut buf);
    }
    buf.reverse();
    for stage in &stages {
        stage.run_slice(&mut buf);
    }
    buf.reverse();
    buf[pad..pad + n].to_vec()
}

fn rms_slice(s: &[f64]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = s.iter().map(|&x| x * x).sum();
    (sum_sq / s.len() as f64).sqrt()
}

fn rms_slice_f32(s: &[f32]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = s.iter().map(|&x| (x as f64) * (x as f64)).sum();
    (sum_sq / s.len() as f64).sqrt()
}

fn mono_mix(channels: &[Vec<f32>]) -> Vec<f64> {
    let n = channels.first().map_or(0, Vec::len);
    let ch_count = channels.len().max(1) as f64;
    let mut mono = vec![0.0f64; n];
    for ch in channels {
        for (dst, &src) in mono.iter_mut().zip(ch.iter()) {
            *dst += src as f64 / ch_count;
        }
    }
    mono
}

fn analytic_signal(real: &[f64]) -> Vec<Complex<f64>> {
    let n = real.len();
    if n == 0 {
        return Vec::new();
    }
    let pad = n.saturating_sub(1).min(4096);
    let total = n + 2 * pad;
    let n_fft = total.next_power_of_two();
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let ifft = planner.plan_fft_inverse(n_fft);

    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];
    for k in 1..=pad {
        let w = 0.5 * (1.0 + (std::f64::consts::PI * k as f64 / pad as f64).cos());
        let val = (2.0 * real[0] - real[k]) * w;
        buf[pad - k] = Complex::new(val, 0.0);
    }
    for (i, &r) in real.iter().enumerate() {
        buf[pad + i] = Complex::new(r, 0.0);
    }
    for k in 1..=pad {
        let w = 0.5 * (1.0 + (std::f64::consts::PI * k as f64 / pad as f64).cos());
        let val = (2.0 * real[n - 1] - real[n - 1 - k]) * w;
        buf[pad + n - 1 + k] = Complex::new(val, 0.0);
    }
    fft.process(&mut buf);

    // Zero negative frequencies, double positive frequencies
    let half = n_fft / 2;
    for (k, bin) in buf.iter_mut().enumerate() {
        if k == 0 || (n_fft % 2 == 0 && k == half) {
            // keep DC and Nyquist as 1x
        } else if k < half {
            *bin *= 2.0;
        } else {
            *bin = Complex::new(0.0, 0.0);
        }
    }

    ifft.process(&mut buf);
    let inv_n = 1.0 / n_fft as f64;
    buf[pad..pad + n].iter().map(|&bin| bin * inv_n).collect()
}

fn is_valid_planar(channels: &[Vec<f32>], min_len: usize, sample_rate: u32) -> bool {
    if channels.is_empty() || sample_rate == 0 {
        return false;
    }
    let n = channels[0].len();
    if n < min_len || channels.iter().any(|c| c.len() != n) {
        return false;
    }
    !channels.iter().any(|c| c.iter().any(|s| !s.is_finite()))
}

/// Returns `(has_under_92_sub, has_100hz_sub)`
fn classify_sub_bass_fft(signal: &[f64], sr: u32, max_full_rms: f64) -> (bool, bool) {
    if signal.len() < 64 || sr == 0 || max_full_rms <= 1e-9 {
        return (false, false);
    }
    let min_fft = (sr as f64 / 1.5).ceil() as usize;
    let n_fft = min_fft.next_power_of_two().clamp(32_768, 262_144);
    let used = signal.len().min(n_fft);
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];
    let mut win_sq_sum = 0.0f64;
    for i in 0..used {
        let w = 0.5 * (1.0 - (TAU * i as f64 / used as f64).cos());
        buf[i] = Complex::new(signal[i] * w, 0.0);
        win_sq_sum += w * w;
    }
    fft.process(&mut buf);

    let df = sr as f64 / n_fft as f64;
    let half = n_fft / 2;
    let res_hz = sr as f64 / used as f64;
    let f_low_max = (104.0 - 2.5 * res_hz).clamp(60.0, 92.0);
    let f_100_hi = if used as f64 >= 0.42 * sr as f64 {
        (104.0 - 1.0 * res_hz).clamp(96.0, 102.0)
    } else {
        103.5
    };
    let mut p_low = 0.0f64;
    let mut p_92_102 = 0.0f64;
    let mut p_104_125 = 0.0f64;
    // Parseval scaling for single-sided RMS from zero-padded windowed FFT
    let scale = 2.0 / (n_fft as f64 * win_sq_sum.max(1e-12));
    for (k, bin) in buf.iter().enumerate().take(half + 1).skip(1) {
        let f = k as f64 * df;
        let p = bin.norm_sqr() * scale;
        if (20.0..=f_low_max).contains(&f) {
            p_low += p;
        } else if f > f_low_max && f <= f_100_hi {
            p_92_102 += p;
        }
        if (104.0..=125.0).contains(&f) {
            p_104_125 += p;
        }
    }
    let rms_low = p_low.sqrt();
    let rms_100 = p_92_102.sqrt();
    let ratio_100 = if used as f64 >= 0.42 * sr as f64 {
        0.08
    } else {
        2.5
    };
    let has_under_92 = (rms_low >= 1e-3)
        && (rms_low / max_full_rms >= 0.04)
        && (p_low >= 0.01 * p_104_125);
    let has_100hz_sub = (rms_100 >= 1e-3)
        && (rms_100 / max_full_rms >= 0.05)
        && (p_92_102 >= ratio_100 * p_104_125);
    (has_under_92, has_100hz_sub)
}

// ============================================================================
// 1. Sub-Bass Continuity Evaluator (20-120 Hz)
// ============================================================================

pub fn measure_sub_bass_continuity(
    channels: &[Vec<f32>],
    sample_rate: u32,
    fade_samples_hint: Option<usize>,
) -> SubBassContinuityMetrics {
    if !is_valid_planar(channels, 128, sample_rate) {
        return SubBassContinuityMetrics {
            sub_bass_present: false,
            wrap_phase_coherence: 1.0,
            cancellation_dip_db: 0.0,
            ref_sub_rms: 0.0,
            min_fade_sub_rms: 0.0,
        };
    }
    let n = channels[0].len();

    let pad_len = (0.25 * sample_rate as f64).round() as usize;
    let ctx_len = ((0.5 * sample_rate as f64).round() as usize).min(n / 2).max(64);
    let target_fft = ((0.20 * sample_rate as f64).round() as usize).next_power_of_two();
    let m_fft = target_fft
        .clamp(4096, 131_072)
        .min((2 * ctx_len).next_power_of_two())
        .max(256);
    let half_fft = m_fft / 2;
    let copy_left = half_fft.min(ctx_len);
    let max_omega = copy_left.saturating_sub(1).max(1);
    let m_omega = ((0.006 * sample_rate as f64).round() as usize).clamp(16usize.min(max_omega), max_omega);
    let m_eval = ((0.004 * sample_rate as f64).round() as usize).clamp(16usize.min(ctx_len), ctx_len);

    let mono = mono_mix(channels);
    let max_full_rms = channels.iter().map(|ch| rms_slice_f32(ch)).fold(0.0f64, f64::max);
    let spec_ctx = ((0.50 * sample_rate as f64).round() as usize).min(n / 2).max(64);
    let (tail_u92, tail_100) = classify_sub_bass_fft(&mono[n - spec_ctx..n], sample_rate, max_full_rms);
    let (head_u92, head_100) = classify_sub_bass_fft(&mono[0..spec_ctx], sample_rate, max_full_rms);

    let mut min_coherence = 1.0f64;
    for ch in channels {
        let tail_raw: Vec<f64> = ch[n - ctx_len..n].iter().map(|&s| s as f64).collect();
        let head_raw: Vec<f64> = ch[0..ctx_len].iter().map(|&s| s as f64).collect();

        // Filter tail and head separately so zero-phase filtfilt never smears a seam phase jump
        let tail_filt = zero_phase_bandpass_20_120(&tail_raw, sample_rate, pad_len);
        let head_filt = zero_phase_bandpass_20_120(&head_raw, sample_rate, pad_len);

        // Build C1 damped-oscillator extended tail slice for distortion-free Hilbert transform right up to N-1
        let mut slice = vec![0.0f64; m_fft];
        slice[half_fft - copy_left..half_fft]
            .copy_from_slice(&tail_filt[tail_filt.len() - copy_left..]);
        fill_damped_c1_forward(&mut slice[half_fft..], &tail_filt, sample_rate);

        let z = analytic_signal(&slice);
        let c_loc = half_fft;

        let mut phase_acc = Complex::new(0.0, 0.0);
        for k in (c_loc - m_omega)..(c_loc - 1) {
            phase_acc += z[k + 1] * z[k].conj();
        }
        let omega_hat = phase_acc.im.atan2(phase_acc.re);
        let z_ref = z[c_loc - 1];

        let mut num = 0.0f64;
        let mut den_actual = 0.0f64;
        let mut den_pred = 0.0f64;
        for (k, &actual) in head_filt.iter().take(m_eval).enumerate() {
            let angle = omega_hat * (k + 1) as f64;
            let pred = (z_ref * Complex::new(angle.cos(), angle.sin())).re;
            num += actual * pred;
            den_actual += actual * actual;
            den_pred += pred * pred;
        }

        let denom = (den_actual * den_pred).sqrt();
        let rho = if denom > 1e-12 { (num / denom).clamp(-1.0, 1.0) } else { 1.0 };
        min_coherence = min_coherence.min(rho);
    }

    // Crossfade cancellation notch detection on mono mix (filter tail and head separately)
    let max_zone = (n / 3).max(1);
    let min_zone = 64usize.min(max_zone);
    let zone = fade_samples_hint
        .unwrap_or((0.12 * sample_rate as f64) as usize)
        .clamp(min_zone, max_zone);
    let max_ref = (n / 4).max(1);
    let min_ref = 32usize.min(max_ref);
    let ref_len = ((0.040 * sample_rate as f64).round() as usize).clamp(min_ref, max_ref);
    let pre_zone_start = n.saturating_sub(zone + ref_len);
    let ctx_tail_start = pre_zone_start.saturating_sub((0.30 * sample_rate as f64) as usize);
    let head_ctx_len = (ref_len + (0.30 * sample_rate as f64) as usize).min(n);

    let filtered_tail = zero_phase_bandpass_20_120_opt(&mono[ctx_tail_start..n], sample_rate, pad_len, false);
    let filtered_head = zero_phase_bandpass_20_120_opt(&mono[0..head_ctx_len], sample_rate, pad_len, false);

    let tail_len = filtered_tail.len();
    let zone_start_in_filt = tail_len - zone;
    let pre_ref_start = tail_len.saturating_sub(zone + ref_len);
    let pre_ref_rms = rms_slice(&filtered_tail[pre_ref_start..zone_start_in_filt]);
    let post_ref_rms = rms_slice(&filtered_head[0..ref_len]);
    let ref_sub_rms = pre_ref_rms.min(post_ref_rms);

    let min_win = 16usize.min(zone);
    let win_fade = ((0.022 * sample_rate as f64).round() as usize).clamp(min_win, zone);
    let step = (win_fade / 8).max(1);
    let mut min_fade_sub_rms = f64::MAX;
    let margin = (zone as f64 * 0.15).round() as usize;
    let scan_start = zone_start_in_filt + margin;
    let scan_end = tail_len.saturating_sub(margin);
    let mut pos = scan_start;
    while pos + win_fade <= scan_end {
        let r = rms_slice(&filtered_tail[pos..pos + win_fade]);
        min_fade_sub_rms = min_fade_sub_rms.min(r);
        pos += step;
    }
    if min_fade_sub_rms == f64::MAX {
        // Fallback if zone is shorter than win_fade + 2*margin
        pos = zone_start_in_filt;
        while pos + win_fade <= tail_len {
            let r = rms_slice(&filtered_tail[pos..pos + win_fade]);
            min_fade_sub_rms = min_fade_sub_rms.min(r);
            pos += step;
        }
    }
    if min_fade_sub_rms == f64::MAX {
        min_fade_sub_rms = ref_sub_rms;
    }

    let cancellation_dip_db = (20.0 * (ref_sub_rms.max(1e-6) / min_fade_sub_rms.max(1e-6)).log10()).max(0.0);
    let sub_bass_present = (ref_sub_rms >= 1e-3)
        && (ref_sub_rms / max_full_rms.max(1e-9) >= 0.05)
        && ((tail_u92 || tail_100) && (head_u92 || head_100));

    SubBassContinuityMetrics {
        sub_bass_present,
        wrap_phase_coherence: min_coherence,
        cancellation_dip_db,
        ref_sub_rms,
        min_fade_sub_rms,
    }
}

pub fn measure_sub_bass_slice_correlation(
    tail: &[Vec<f32>],
    head: &[Vec<f32>],
    sample_rate: u32,
) -> f64 {
    if tail.is_empty() || tail.len() != head.len() || sample_rate == 0 {
        return 0.0;
    }
    let len = tail.iter().chain(head.iter()).map(Vec::len).min().unwrap_or(0);
    if len < 32
        || tail.iter().any(|c| c[..len].iter().any(|s| !s.is_finite()))
        || head.iter().any(|c| c[..len].iter().any(|s| !s.is_finite()))
    {
        return 0.0;
    }
    let pad = (0.25 * sample_rate as f64).round() as usize;
    let mut min_corr = 1.0f64;
    for (tc, hc) in tail.iter().zip(head.iter()) {
        let t_f64: Vec<f64> = tc[..len].iter().map(|&x| x as f64).collect();
        let h_f64: Vec<f64> = hc[..len].iter().map(|&x| x as f64).collect();
        let ft = zero_phase_bandpass_20_120(&t_f64, sample_rate, pad);
        let fh = zero_phase_bandpass_20_120(&h_f64, sample_rate, pad);
        let mean_t = ft.iter().sum::<f64>() / len as f64;
        let mean_h = fh.iter().sum::<f64>() / len as f64;
        let mut num = 0.0;
        let mut dt = 0.0;
        let mut dh = 0.0;
        for i in 0..len {
            let a = ft[i] - mean_t;
            let b = fh[i] - mean_h;
            num += a * b;
            dt += a * a;
            dh += b * b;
        }
        let denom = (dt * dh).sqrt();
        let corr = if denom > 1e-12 { (num / denom).clamp(-1.0, 1.0) } else { 1.0 };
        min_corr = min_corr.min(corr);
    }
    min_corr
}

// ============================================================================
// 2. RMS Energy Jump Evaluator (dB)
// ============================================================================

fn compare_rms_windows(
    channels: &[Vec<f32>],
    mono: &[f64],
    a_start: usize,
    b_start: usize,
    w: usize,
) -> f64 {
    let rms_a = rms_slice(&mono[a_start..a_start + w]).max(1e-5);
    let rms_b = rms_slice(&mono[b_start..b_start + w]).max(1e-5);
    let mut max_db = (20.0 * (rms_b / rms_a).log10()).abs();
    for ch in channels {
        let ca = rms_slice_f32(&ch[a_start..a_start + w]).max(1e-5);
        let cb = rms_slice_f32(&ch[b_start..b_start + w]).max(1e-5);
        max_db = max_db.max((20.0 * (cb / ca).log10()).abs());
    }
    max_db
}

pub fn measure_rms_jump_db(channels: &[Vec<f32>], sample_rate: u32) -> RmsJumpMetrics {
    if !is_valid_planar(channels, 4, sample_rate) {
        return RmsJumpMetrics {
            jump_25ms_db: 0.0,
            jump_100ms_db: 0.0,
            pre_dbfs: -100.0,
            post_dbfs: -100.0,
        };
    }
    let n = channels[0].len();

    let mono = mono_mix(channels);
    let compute_jump = |win_sec: f64| -> (f64, f64, f64) {
        let w = ((win_sec * sample_rate as f64).round() as usize).clamp(2, n / 2);
        let pre_m = rms_slice(&mono[n - w..n]).max(1e-5);
        let post_m = rms_slice(&mono[0..w]).max(1e-5);
        let max_db = compare_rms_windows(channels, &mono, n - w, 0, w);
        (max_db, 20.0 * pre_m.log10(), 20.0 * post_m.log10())
    };

    let (jump_25ms_db, _, _) = compute_jump(0.025);
    let (jump_100ms_db, pre_dbfs, post_dbfs) = compute_jump(0.100);

    RmsJumpMetrics {
        jump_25ms_db,
        jump_100ms_db,
        pre_dbfs,
        post_dbfs,
    }
}

// ============================================================================
// 3. Spectral Distance Evaluator (Vocal 300-3400 Hz & Full Band)
// ============================================================================

fn welch_power_spectrum(samples: &[f64], n_fft: usize) -> Vec<f64> {
    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let half = n_fft / 2 + 1;
    let mut acc = vec![0.0f64; half];

    let starts: Vec<usize> = if samples.len() >= n_fft + n_fft / 2 {
        vec![0, samples.len() - n_fft]
    } else {
        vec![0]
    };
    let count = starts.len() as f64;
    let hann: Vec<f64> = (0..n_fft)
        .map(|i| 0.5 * (1.0 - (TAU * i as f64 / n_fft as f64).cos()))
        .collect();
    let norm: f64 = hann.iter().map(|w| w * w).sum::<f64>().max(1.0);

    for start in starts {
        let mut buf: Vec<Complex<f64>> = (0..n_fft)
            .map(|i| {
                let s = samples.get(start + i).copied().unwrap_or(0.0);
                Complex::new(s * hann[i], 0.0)
            })
            .collect();
        fft.process(&mut buf);
        for (k, c) in buf.iter().take(half).enumerate() {
            acc[k] += c.norm_sqr() / (norm * count);
        }
    }
    acc
}

fn log_band_profile(power: &[f64], sr: u32, n_fft: usize, f_min: f64, f_max: f64, num_bands: usize) -> Vec<f64> {
    let df = sr as f64 / n_fft as f64;
    let half = power.len();
    let mut profile = Vec::with_capacity(num_bands);
    let log_min = f_min.ln();
    let log_max = f_max.max(f_min + 1.0).ln();
    let total_p: f64 = power.iter().sum();
    let floor = (total_p * 1e-6).max(1e-8);

    for b in 0..num_bands {
        let f0 = (log_min + (log_max - log_min) * (b as f64 / num_bands as f64)).exp();
        let f1 = (log_min + (log_max - log_min) * ((b + 1) as f64 / num_bands as f64)).exp();
        let k0 = ((f0 / df).floor() as usize).clamp(1, half - 1);
        let k1 = ((f1 / df).ceil() as usize).clamp(k0 + 1, half);
        let mean_p = power[k0..k1].iter().sum::<f64>() / (k1 - k0) as f64;
        profile.push(10.0 * (floor + mean_p).log10());
    }
    profile
}

fn compare_log_profiles(pre: &[f64], post: &[f64]) -> (f64, f64, f64) {
    let n = pre.len().min(post.len()).max(1);
    let mean_pre = pre.iter().take(n).sum::<f64>() / n as f64;
    let mean_post = post.iter().take(n).sum::<f64>() / n as f64;

    let mut sum_raw_sq = 0.0;
    let mut sum_shape_sq = 0.0;
    let mut dot = 0.0;
    let mut norm_pre = 0.0;
    let mut norm_post = 0.0;

    for i in 0..n {
        let raw_diff = pre[i] - post[i];
        sum_raw_sq += raw_diff * raw_diff;

        let a = pre[i] - mean_pre;
        let b = post[i] - mean_post;
        let shape_diff = a - b;
        sum_shape_sq += shape_diff * shape_diff;
        dot += a * b;
        norm_pre += a * a;
        norm_post += b * b;
    }

    let shape_db = (sum_shape_sq / n as f64).sqrt();
    let raw_db = (sum_raw_sq / n as f64).sqrt();
    let denom = (norm_pre * norm_post).sqrt();
    let cosine_dist = if denom > 1e-12 {
        (1.0 - (dot / denom).clamp(-1.0, 1.0)).max(0.0)
    } else {
        0.0
    };
    (shape_db, raw_db, cosine_dist)
}

fn compare_spectral_slices_with_min(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
    full_f_min: f64,
) -> (f64, f64) {
    let pa = welch_power_spectrum(a, n_fft);
    let pb = welch_power_spectrum(b, n_fft);
    let voc_a = log_band_profile(&pa, sample_rate, n_fft, 300.0, 3400.0, 16);
    let voc_b = log_band_profile(&pb, sample_rate, n_fft, 300.0, 3400.0, 16);
    let (voc_shape, _, _) = compare_log_profiles(&voc_a, &voc_b);

    let f_top = 16_000.0f64.min(0.45 * sample_rate as f64);
    let full_a = log_band_profile(&pa, sample_rate, n_fft, full_f_min, f_top, 24);
    let full_b = log_band_profile(&pb, sample_rate, n_fft, full_f_min, f_top, 24);
    let (full_shape, _, _) = compare_log_profiles(&full_a, &full_b);
    (voc_shape, full_shape)
}

fn compare_spectral_slices(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
) -> (f64, f64) {
    compare_spectral_slices_with_min(a, b, sample_rate, n_fft, 20.0)
}

fn compare_spectral_range(
    a: &[f64],
    b: &[f64],
    sample_rate: u32,
    n_fft: usize,
    f_min: f64,
    f_max: f64,
    n_bands: usize,
) -> f64 {
    let pa = welch_power_spectrum(a, n_fft);
    let pb = welch_power_spectrum(b, n_fft);
    let prof_a = log_band_profile(&pa, sample_rate, n_fft, f_min, f_max, n_bands);
    let prof_b = log_band_profile(&pb, sample_rate, n_fft, f_min, f_max, n_bands);
    let (shape, _, _) = compare_log_profiles(&prof_a, &prof_b);
    shape
}

fn band_rms_range(samples: &[f64], sr: u32, n_fft: usize, f_min: f64, f_max: f64) -> f64 {
    if samples.is_empty() || sr == 0 || n_fft < 2 {
        return 0.0;
    }
    let p = welch_power_spectrum(samples, n_fft);
    let df = sr as f64 / n_fft as f64;
    let scale = 2.0 / n_fft as f64;
    let mut sum_p = 0.0f64;
    for (k, &pk) in p.iter().enumerate().skip(1) {
        let f = k as f64 * df;
        if f >= f_min && f <= f_max {
            sum_p += pk * scale;
        }
    }
    sum_p.sqrt()
}

fn band_rms_500_3400(samples: &[f64], sr: u32, n_fft: usize) -> f64 {
    band_rms_range(samples, sr, n_fft, 500.0, 3400.0)
}

fn circular_onset_envelope(mono: &[f64], sample_rate: u32) -> (Vec<f64>, f64, f64) {
    let hop = ((0.010 * sample_rate as f64).round() as usize).max(1);
    let win = ((0.035 * sample_rate as f64).round() as usize).max(hop);
    let m_frames = mono.len() / hop;
    if m_frames < 8 {
        return (Vec::new(), 0.0, hop as f64 / sample_rate as f64);
    }
    let hann: Vec<f64> = (0..win)
        .map(|k| 0.5 * (1.0 - (TAU * k as f64 / win as f64).cos()))
        .collect();
    let hann_sum: f64 = hann.iter().sum::<f64>().max(1e-9);
    let energies: Vec<f64> = (0..m_frames)
        .map(|m| {
            let start = m * hop;
            let mut sum_sq = 0.0;
            for k in 0..win {
                let s = mono[(start + k) % mono.len()];
                sum_sq += hann[k] * s * s;
            }
            (sum_sq / hann_sum).sqrt()
        })
        .collect();
    let mut raw_onsets = Vec::with_capacity(m_frames);
    for m in 0..m_frames {
        let prev = (m + m_frames - 1) % m_frames;
        let diff = (1e-5 + energies[m]).ln() - (1e-5 + energies[prev]).ln();
        raw_onsets.push(diff.max(0.0));
    }
    let mut onsets = Vec::with_capacity(m_frames);
    for m in 0..m_frames {
        let prev = (m + m_frames - 1) % m_frames;
        let next = (m + 1) % m_frames;
        onsets.push(0.25 * raw_onsets[prev] + 0.50 * raw_onsets[m] + 0.25 * raw_onsets[next]);
    }
    let mean_o = onsets.iter().sum::<f64>() / m_frames as f64;
    let centered: Vec<f64> = onsets.iter().map(|&o| o - mean_o).collect();
    let var: f64 = centered.iter().map(|&o| o * o).sum();
    (centered, var, hop as f64 / sample_rate as f64)
}

fn circular_multiband_flux_envelope(mono: &[f64], sample_rate: u32) -> (Vec<f64>, f64, f64) {
    let hop = ((0.010 * sample_rate as f64).round() as usize).max(1);
    let win = ((0.046 * sample_rate as f64).round() as usize).max(hop);
    let m_frames = mono.len() / hop;
    let hop_sec = hop as f64 / sample_rate.max(1) as f64;
    if m_frames < 8 || sample_rate == 0 {
        return (Vec::new(), 0.0, hop_sec);
    }

    let n_fft = win.next_power_of_two().max(256);
    let half = n_fft / 2;
    let df = sample_rate as f64 / n_fft as f64;
    let f_top = (0.48 * sample_rate as f64).max(2500.0);
    let band_bounds: [(usize, usize); 4] = [
        (20.0, 150.0),
        (150.0, 600.0),
        (600.0, 2500.0),
        (2500.0, f_top),
    ]
    .map(|(f0, f1)| {
        let k0 = (f0 / df).floor().max(1.0) as usize;
        let k1 = (f1 / df).ceil().min((half + 1) as f64) as usize;
        (k0.min(half + 1), k1.min(half + 1))
    });

    let hann: Vec<f64> = (0..win)
        .map(|k| 0.5 * (1.0 - (TAU * k as f64 / win as f64).cos()))
        .collect();
    let hann_sum = hann.iter().sum::<f64>().max(1e-9);

    let mut planner = FftPlanner::<f64>::new();
    let fft = planner.plan_fft_forward(n_fft);
    let mut buf = vec![Complex::new(0.0, 0.0); n_fft];

    let mut compute_frame_log_mag = |frame_idx: usize, out: &mut [f64]| {
        let start = frame_idx * hop;
        for k in 0..win {
            buf[k] = Complex::new(mono[(start + k) % mono.len()] * hann[k], 0.0);
        }
        for slot in &mut buf[win..n_fft] {
            *slot = Complex::new(0.0, 0.0);
        }
        fft.process(&mut buf);
        for k in 1..=half {
            out[k] = (1e-4 + buf[k].norm() / hann_sum).ln();
        }
    };

    let mut prev_mag = vec![0.0f64; half + 1];
    let mut curr_mag = vec![0.0f64; half + 1];
    compute_frame_log_mag(m_frames - 1, &mut prev_mag);

    let mut band_flux = vec![vec![0.0f64; m_frames]; 4];
    for m in 0..m_frames {
        compute_frame_log_mag(m, &mut curr_mag);
        for (b, &(k0, k1)) in band_bounds.iter().enumerate() {
            if k0 < k1 {
                let mut acc = 0.0f64;
                for k in k0..k1 {
                    let d = curr_mag[k] - prev_mag[k];
                    if d > 0.0 {
                        acc += d;
                    }
                }
                band_flux[b][m] = acc / (k1 - k0) as f64;
            }
        }
        std::mem::swap(&mut prev_mag, &mut curr_mag);
    }

    let mut combined = vec![0.0f64; m_frames];
    for b in 0..4 {
        let rms_b = (band_flux[b].iter().map(|&v| v * v).sum::<f64>() / m_frames as f64).sqrt();
        if rms_b > 1e-4 {
            for m in 0..m_frames {
                combined[m] += band_flux[b][m] / rms_b;
            }
        }
    }

    let mut onsets = Vec::with_capacity(m_frames);
    for m in 0..m_frames {
        let prev = (m + m_frames - 1) % m_frames;
        let next = (m + 1) % m_frames;
        onsets.push(0.25 * combined[prev] + 0.50 * combined[m] + 0.25 * combined[next]);
    }
    let mean_o = onsets.iter().sum::<f64>() / m_frames as f64;
    let centered: Vec<f64> = onsets.iter().map(|&o| o - mean_o).collect();
    let var: f64 = centered.iter().map(|&o| o * o).sum();
    (centered, var, hop_sec)
}

fn infer_beats_per_bar(mono: &[f64], sample_rate: u32, bpm: f64, min_margin: usize) -> usize {
    let n = mono.len();
    let beat_sec = 60.0 / bpm;
    let beat_frames = (beat_sec * sample_rate as f64).round() as usize;
    let duration_sec = n as f64 / sample_rate as f64;
    let total_beats = duration_sec / beat_sec;
    let (centered, var, hop_sec) = circular_onset_envelope(mono, sample_rate);
    let m_frames = centered.len();
    if var <= 1e-12 || m_frames < 8 {
        return 4;
    }

    let candidates = [4usize, 3, 2, 6, 5, 7, 8, 9, 11, 12];
    let mut best_m = 4usize;
    let mut best_score = f64::NEG_INFINITY;
    for &m in &candidates {
        let bar_f = m * beat_frames;
        if bar_f < min_margin || bar_f + min_margin > n {
            continue;
        }
        let bars = total_beats / m as f64;
        if bars.round() < 2.0 || (bars - bars.round()).abs() * m as f64 > 0.25 {
            continue;
        }
        let bar_sec = m as f64 * beat_sec;
        let t_min = ((bar_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
        let t_max = ((bar_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
        if t_min > t_max {
            continue;
        }
        let mut acf = -1.0f64;
        for tau in t_min..=t_max {
            let mut num = 0.0;
            for idx in 0..m_frames {
                num += centered[idx] * centered[(idx + tau) % m_frames];
            }
            acf = acf.max(num / var);
        }
        if acf > best_score + 0.03 {
            best_score = acf;
            best_m = m;
        }
    }
    best_m
}

fn rhythmic_downbeat_reference_metrics(
    channels: &[Vec<f32>],
    sample_rate: u32,
    bpm: f64,
    beats_per_bar: Option<u32>,
    fade_samples_hint: Option<usize>,
    max_rms_jump_100ms_db: f64,
    direct_rms_100: f64,
    direct_voc_shape: f64,
    direct_full_shape: f64,
) -> (f64, f64, f64) {
    if !bpm.is_finite() || bpm <= 0.0 {
        return (direct_rms_100, direct_voc_shape, direct_full_shape);
    }
    let n = channels[0].len();
    let mono = mono_mix(channels);
    let w_100 = ((0.100 * sample_rate as f64).round() as usize).clamp(2, n / 2);
    let n_fft = if sample_rate > 48_000 { 4096 } else { 2048 }.min(n.next_power_of_two());
    let ctx = (n_fft + n_fft / 2).min(n / 2).max(n_fft.min(n));
    let min_margin = w_100.max(ctx);

    let beat_frames = ((60.0 / bpm) * sample_rate as f64).round() as usize;
    let bpb = match beats_per_bar {
        Some(b) => b.max(1) as usize,
        None => infer_beats_per_bar(&mono, sample_rate, bpm, min_margin),
    };
    let bar_frames = bpb * beat_frames;

    let mut refs = Vec::new();
    for mult in [1usize, 2, 3, 4, 6, 8] {
        let r = mult * bar_frames;
        if r >= min_margin && r + min_margin <= n {
            refs.push(r);
        }
    }
    let duration_sec = n as f64 / sample_rate as f64;
    let total_beats = duration_sec / (60.0 / bpm);
    if refs.is_empty()
        && bpb == 4
        && (total_beats - 4.0).abs() <= 0.25
        && 2 * beat_frames >= min_margin
        && 2 * beat_frames + min_margin <= n
    {
        refs.push(2 * beat_frames);
    }

    let fade = fade_samples_hint.unwrap_or(0).min(n / 4);

    // Breath-gap phrase seam detection (500-3400 Hz)
    let f_top = 16_000.0f64.min(0.45 * sample_rate as f64);
    let pre_end = if fade > 0 && n >= ctx + fade { n - fade } else { n };
    let seam_voc_rms = band_rms_500_3400(&mono[pre_end - ctx..pre_end], sample_rate, n_fft)
        .max(band_rms_500_3400(&mono[0..ctx], sample_rate, n_fft));
    let mut min_ref_voc_rms = f64::MAX;
    let mut max_ref_voc_rms = 0.0f64;
    let mut min_ref_hi_rms = f64::MAX;
    for &r in &refs {
        let r_pre_end = if fade > 0 && r >= ctx + fade { r - fade } else { r };
        let rv = band_rms_500_3400(&mono[r_pre_end - ctx..r_pre_end], sample_rate, n_fft)
            .max(band_rms_500_3400(&mono[r..r + ctx], sample_rate, n_fft));
        min_ref_voc_rms = min_ref_voc_rms.min(rv);
        max_ref_voc_rms = max_ref_voc_rms.max(rv);
        let rh = band_rms_range(&mono[r_pre_end - ctx..r_pre_end], sample_rate, n_fft, 300.0, f_top)
            .max(band_rms_range(&mono[r..r + ctx], sample_rate, n_fft, 300.0, f_top));
        min_ref_hi_rms = min_ref_hi_rms.min(rh);
    }
    let n_fft_local = (n_fft / 2).max(512).min(n.next_power_of_two());
    let half_w = (n_fft_local / 2).min(n / 2);
    let mut wrap23 = Vec::with_capacity(2 * half_w);
    wrap23.extend_from_slice(&mono[n - half_w..n]);
    wrap23.extend_from_slice(&mono[0..half_w]);
    let wrap_voc_rms = if wrap23.len() >= n_fft_local {
        band_rms_500_3400(&wrap23, sample_rate, n_fft_local)
    } else {
        seam_voc_rms
    };
    let is_breath_gap_seam = min_ref_voc_rms.is_finite()
        && min_ref_voc_rms > 0.01
        && (seam_voc_rms < 0.25 * min_ref_voc_rms
            || (fade > 0
                && fade <= w_100 + w_100 / 2
                && seam_voc_rms < 1.15 * min_ref_voc_rms
                && wrap_voc_rms < 0.30 * min_ref_voc_rms));

    let mut interior_dip_db = 0.0f64;
    if fade > 0 && n >= w_100 + fade {
        let w_25 = ((0.025 * sample_rate as f64).round() as usize).max(2);
        let w_dip = w_25.min(n / 2).max(2);
        let scan_span = fade.max(w_dip);
        let step = (w_dip / 4).max(1);
        let (pre_unxf_rms, pre_edge_rms, post_rms, min_xf_rms) = if is_breath_gap_seam {
            let pad_lp = ((0.030 * sample_rate as f64).round() as usize).max(32);
            let tail_lo = (n - fade - w_100).saturating_sub(pad_lp);
            let tail_lp = zero_phase_lowpass_450(&mono[tail_lo..n], sample_rate, pad_lp);
            let head_hi = (w_100 + pad_lp).min(n);
            let head_lp = zero_phase_lowpass_450(&mono[0..head_hi], sample_rate, pad_lp);
            let t_off = (n - fade - w_100) - tail_lo;
            let pre_u = rms_slice(&tail_lp[t_off..t_off + w_100]);
            let pre_e = if t_off >= w_dip {
                rms_slice(&tail_lp[t_off + w_100 - w_dip..t_off + w_100])
            } else {
                pre_u
            };
            let post_u = rms_slice(&head_lp[0..w_100]);
            let mut m_xf = f64::MAX;
            let mut pos = tail_lp.len() - scan_span;
            while pos + w_dip <= tail_lp.len() {
                m_xf = m_xf.min(rms_slice(&tail_lp[pos..pos + w_dip]));
                pos += step;
            }
            (pre_u, pre_e, post_u, m_xf)
        } else {
            let pre_u = rms_slice(&mono[n - fade - w_100..n - fade]);
            let post_u = rms_slice(&mono[0..w_100]);
            let pre_e = if n >= fade + w_dip {
                rms_slice(&mono[n - fade - w_dip..n - fade])
            } else {
                pre_u
            };
            let mut m_xf = f64::MAX;
            let mut pos = n - scan_span;
            while pos + w_dip <= n {
                m_xf = m_xf.min(rms_slice(&mono[pos..pos + w_dip]));
                pos += step;
            }
            (pre_u, pre_e, post_u, m_xf)
        };
        let ref_floor = pre_unxf_rms.min(pre_edge_rms).min(post_rms);

        let mut eff_full_dip = 0.0f64;
        if min_xf_rms < f64::MAX && (!is_breath_gap_seam || ref_floor >= 1e-3) {
            let dip_vs_ref = (20.0 * (ref_floor / min_xf_rms.max(1e-5)).log10()).max(0.0);
            let mut min_dip_vs_int = f64::MAX;
            if !is_breath_gap_seam {
                for &r in &refs {
                    if r >= scan_span {
                        let mut min_r_rms = f64::MAX;
                        let mut r_pos = r - scan_span;
                        while r_pos + w_dip <= r {
                            let rr = rms_slice(&mono[r_pos..r_pos + w_dip]);
                            min_r_rms = min_r_rms.min(rr);
                            r_pos += step;
                        }
                        if min_r_rms < f64::MAX {
                            let dip_r = (20.0 * (min_r_rms / min_xf_rms.max(1e-5)).log10()).max(0.0);
                            min_dip_vs_int = min_dip_vs_int.min(dip_r);
                        }
                    }
                }
            }
            eff_full_dip = if min_dip_vs_int < f64::MAX {
                dip_vs_ref.min(min_dip_vs_int)
            } else {
                dip_vs_ref
            };
        }

        let mut eff_hp_dip = 0.0f64;
        if fade < w_25 && !is_breath_gap_seam {
            let w_hp = (fade / 2)
                .max((0.005 * sample_rate as f64).round() as usize)
                .min(fade)
                .max(2);
            let hp_step = (w_hp / 4).max(1);
            let pad_hp = ((0.030 * sample_rate as f64).round() as usize).max(32);
            let tail_ctx_lo = (n - fade - w_100).saturating_sub(pad_hp);
            let tail_hp = zero_phase_highpass_140(&mono[tail_ctx_lo..n], sample_rate, pad_hp);
            let head_ctx_hi = (w_100 + pad_hp).min(n);
            let head_hp = zero_phase_highpass_140(&mono[0..head_ctx_hi], sample_rate, pad_hp);
            let t_off = (n - fade - w_100) - tail_ctx_lo;
            let hp_pre_rms = rms_slice(&tail_hp[t_off..t_off + w_100]);
            let hp_post_rms = rms_slice(&head_hp[0..w_100]);
            let hp_ref_floor = hp_pre_rms.min(hp_post_rms);

            if hp_ref_floor >= 1e-3 && hp_ref_floor >= 0.05 * ref_floor {
                let mut min_xf_hp = f64::MAX;
                let mut h_pos = tail_hp.len() - fade;
                while h_pos + w_hp <= tail_hp.len() {
                    let hr = rms_slice(&tail_hp[h_pos..h_pos + w_hp]);
                    min_xf_hp = min_xf_hp.min(hr);
                    h_pos += hp_step;
                }
                if min_xf_hp < f64::MAX {
                    let hp_dip_ref =
                        (20.0 * (hp_ref_floor / min_xf_hp.max(1e-5)).log10()).max(0.0);
                    let mut hp_dip_int = f64::MAX;
                    for &r in &refs {
                        if r >= fade {
                            let r_lo = r.saturating_sub(fade + pad_hp);
                            let r_hi = (r + pad_hp).min(n);
                            let r_hp = zero_phase_highpass_140(&mono[r_lo..r_hi], sample_rate, pad_hp);
                            let r_fade_start = (r - fade) - r_lo;
                            let r_fade_end = r - r_lo;
                            let mut min_r_hp = f64::MAX;
                            let mut rp = r_fade_start;
                            while rp + w_hp <= r_fade_end {
                                let rr = rms_slice(&r_hp[rp..rp + w_hp]);
                                min_r_hp = min_r_hp.min(rr);
                                rp += hp_step;
                            }
                            if min_r_hp < f64::MAX {
                                let dip_r =
                                    (20.0 * (min_r_hp / min_xf_hp.max(1e-5)).log10()).max(0.0);
                                hp_dip_int = hp_dip_int.min(dip_r);
                            }
                        }
                    }
                    eff_hp_dip = if hp_dip_int < f64::MAX {
                        hp_dip_ref.min(hp_dip_int)
                    } else {
                        hp_dip_ref
                    };
                }
            }
        }

        let dip_db = eff_full_dip.max(eff_hp_dip);
        if dip_db > max_rms_jump_100ms_db {
            interior_dip_db = dip_db;
        }
    }

    if refs.is_empty() {
        return (
            direct_rms_100.max(interior_dip_db),
            direct_voc_shape,
            direct_full_shape,
        );
    }

    // Paired RMS across periodic references + interior fade dip scan
    let mut best_rms = f64::MAX;
    for &r in &refs {
        let pre_rms_diff = compare_rms_windows(channels, &mono, n - w_100, r - w_100, w_100);
        let post_rms_diff = compare_rms_windows(channels, &mono, 0, r, w_100);
        best_rms = best_rms.min(pre_rms_diff.max(post_rms_diff));
    }
    best_rms = best_rms.max(interior_dip_db);

    let use_fade = fade > 0 && n >= ctx + fade;
    let tail_u = if use_fade {
        &mono[n - fade - ctx..n - fade]
    } else {
        &mono[n - ctx..n]
    };
    let shift_12ms = (0.012 * sample_rate as f64).round() as isize;

    let (eff_voc, eff_full) = if is_breath_gap_seam {
        let (mut unxf_voc, mut unxf_full_300) = compare_spectral_slices_with_min(
            &mono[pre_end - ctx..pre_end],
            &mono[0..ctx],
            sample_rate,
            n_fft,
            300.0,
        );
        if 2 * ctx <= n
            && band_rms_500_3400(&mono[pre_end - ctx..pre_end], sample_rate, n_fft) > 0.03
            && band_rms_500_3400(&mono[0..ctx], sample_rate, n_fft)
                < 0.65 * band_rms_500_3400(&mono[ctx..2 * ctx], sample_rate, n_fft)
        {
            let (v2, f2) = compare_spectral_slices_with_min(
                &mono[pre_end - ctx..pre_end],
                &mono[ctx..2 * ctx],
                sample_rate,
                n_fft,
                300.0,
            );
            unxf_voc = unxf_voc.min(v2);
            unxf_full_300 = unxf_full_300.min(f2);
        }

        // Always cover 20-300 Hz across paired periodic references so bass/low-mid clashes never slip
        let mut paired_low = f64::MAX;
        for &r in &refs {
            let q_low = compare_spectral_range(&mono[0..ctx], &mono[r..r + ctx], sample_rate, n_fft, 20.0, 300.0, 10);
            let w_low = if half_w > 0 && r >= half_w && r + half_w <= n {
                compare_spectral_range(&wrap23, &mono[r - half_w..r + half_w], sample_rate, n_fft_local, 20.0, 300.0, 10)
            } else {
                0.0
            };
            let mut u_low = f64::MAX;
            for d in [-shift_12ms, 0, shift_12ms] {
                let rr_isize = r as isize + d;
                if rr_isize < 0 {
                    continue;
                }
                let rr = rr_isize as usize;
                let ref_end = if use_fade {
                    if rr >= ctx + fade { rr - fade } else { continue; }
                } else if rr >= ctx {
                    rr
                } else {
                    continue;
                };
                if ref_end > n {
                    continue;
                }
                let u = compare_spectral_range(tail_u, &mono[ref_end - ctx..ref_end], sample_rate, n_fft, 20.0, 300.0, 10);
                u_low = u_low.min(u);
            }
            if u_low == f64::MAX {
                u_low = 0.0;
            }
            paired_low = paired_low.min(q_low.max(w_low).max(u_low));
        }
        if paired_low == f64::MAX {
            paired_low = 0.0;
        }

        // Slide 23 ms window across [n - fade .. n] to catch fade-interior splices
        // without false-failing clean 40-85 ms breath gaps or downbeat transients at s_idx.
        let mut fade_splice_voc = 0.0f64;
        let mut fade_splice_full = 0.0f64;
        if fade > 0 && n >= n_fft_local {
            let p_pre = welch_power_spectrum(&mono[pre_end - ctx..pre_end], n_fft_local);
            let p_post = welch_power_spectrum(&mono[0..ctx], n_fft_local);
            let active_thresh = (0.30 * min_ref_hi_rms).max(0.03);
            let step = (n_fft_local / 4).max(1);
            let start_pos = (n - fade).min(n - n_fft_local);
            let end_pos = n - n_fft_local;
            let mut positions: Vec<usize> = (start_pos..=end_pos).step_by(step).collect();
            if positions.last().copied() != Some(end_pos) {
                positions.push(end_pos);
            }
            let mut win_buf = vec![0.0f64; n_fft_local];
            for pos in positions {
                win_buf.copy_from_slice(&mono[pos..pos + n_fft_local]);
                let w_hi = band_rms_range(&win_buf, sample_rate, n_fft_local, 500.0, f_top);
                if w_hi <= active_thresh {
                    continue;
                }
                let p_w = welch_power_spectrum(&win_buf, n_fft_local);
                let w_voc = log_band_profile(&p_w, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                let w_full = log_band_profile(&p_w, sample_rate, n_fft_local, 300.0, f_top, 24);
                let mut best_v = f64::MAX;
                let mut best_f = f64::MAX;
                for &alpha in &[0.0f64, 0.25, 0.5, 0.75, 1.0] {
                    let p_mix: Vec<f64> = p_pre
                        .iter()
                        .zip(p_post.iter())
                        .map(|(&a, &b)| alpha * a + (1.0 - alpha) * b)
                        .collect();
                    let m_voc = log_band_profile(&p_mix, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                    let m_full = log_band_profile(&p_mix, sample_rate, n_fft_local, 300.0, f_top, 24);
                    let (dv, _, _) = compare_log_profiles(&w_voc, &m_voc);
                    let (df, _, _) = compare_log_profiles(&w_full, &m_full);
                    best_v = best_v.min(dv);
                    best_f = best_f.min(df);
                }
                // Also allow matching the barline downbeat [r..] or bar-relative offset at internal references
                let offset_from_end = n - pos;
                for &r in &refs {
                    if r + n_fft_local <= n {
                        let (rv, rf) = compare_spectral_slices_with_min(
                            &win_buf,
                            &mono[r..r + n_fft_local],
                            sample_rate,
                            n_fft_local,
                            300.0,
                        );
                        best_v = best_v.min(rv);
                        best_f = best_f.min(rf);
                    }
                    if r >= offset_from_end && r - offset_from_end + n_fft_local <= n {
                        let ref_slice = &mono[r - offset_from_end..r - offset_from_end + n_fft_local];
                        let (rv, rf) = compare_spectral_slices_with_min(
                            &win_buf,
                            ref_slice,
                            sample_rate,
                            n_fft_local,
                            300.0,
                        );
                        best_v = best_v.min(rv);
                        best_f = best_f.min(rf);
                    }
                }
                fade_splice_voc = fade_splice_voc.max(best_v);
                fade_splice_full = fade_splice_full.max(best_f);
            }
        }

        (
            unxf_voc.max(fade_splice_voc),
            unxf_full_300.max(paired_low).max(fade_splice_full),
        )
    } else {
        let mut min_q_voc = f64::MAX;
        let mut min_q_full = f64::MAX;
        let mut min_w23_voc = f64::MAX;
        let mut min_w23_full = f64::MAX;
        let mut min_u_voc = f64::MAX;
        let mut min_u_full = f64::MAX;

        for &r in &refs {
            let (q_voc, q_full) = compare_spectral_slices(&mono[0..ctx], &mono[r..r + ctx], sample_rate, n_fft);
            min_q_voc = min_q_voc.min(q_voc);
            min_q_full = min_q_full.min(q_full);

            if half_w > 0 && r >= half_w && r + half_w <= n {
                let (w_voc, w_full) = compare_spectral_slices(
                    &wrap23,
                    &mono[r - half_w..r + half_w],
                    sample_rate,
                    n_fft_local,
                );
                min_w23_voc = min_w23_voc.min(w_voc);
                min_w23_full = min_w23_full.min(w_full);
            }

            for d in [-shift_12ms, 0, shift_12ms] {
                let rr_isize = r as isize + d;
                if rr_isize < 0 {
                    continue;
                }
                let rr = rr_isize as usize;
                let ref_end = if use_fade {
                    if rr >= ctx + fade { rr - fade } else { continue; }
                } else if rr >= ctx {
                    rr
                } else {
                    continue;
                };
                if ref_end > n {
                    continue;
                }
                let (u_voc, u_full) = compare_spectral_slices(
                    tail_u,
                    &mono[ref_end - ctx..ref_end],
                    sample_rate,
                    n_fft,
                );
                min_u_voc = min_u_voc.min(u_voc);
                min_u_full = min_u_full.min(u_full);
            }
        }

        if min_w23_voc == f64::MAX {
            min_w23_voc = direct_voc_shape;
            min_w23_full = direct_full_shape;
        }
        if min_u_voc == f64::MAX {
            min_u_voc = direct_voc_shape;
            min_u_full = direct_full_shape;
        }
        let base_voc = min_q_voc.max(min_w23_voc).max(min_u_voc);
        let base_full = min_q_full.max(min_w23_full).max(min_u_full);

        let total_bars = n as f64 / bar_frames.max(1) as f64;
        if refs.len() >= 2 && total_bars < 5.0 {
            let mut int_tvs = Vec::new();
            let mut int_tfs = Vec::new();
            for &r in &refs {
                let r_pre_end = if use_fade && r >= ctx + fade {
                    r - fade
                } else {
                    r
                };
                if r_pre_end < ctx || r + ctx > n {
                    continue;
                }
                let r_pre_rms = rms_slice(&mono[r_pre_end - ctx..r_pre_end]);
                let r_post_rms = rms_slice(&mono[r..r + ctx]);
                let r_voc_rms =
                    band_rms_500_3400(&mono[r_pre_end - ctx..r_pre_end], sample_rate, n_fft)
                        .min(band_rms_500_3400(&mono[r..r + ctx], sample_rate, n_fft));
                if r_pre_rms < 1e-3
                    || r_post_rms < 1e-3
                    || (max_ref_voc_rms > 0.01 && r_voc_rms < 0.25 * max_ref_voc_rms)
                {
                    continue;
                }
                let (tv, tf) = compare_spectral_slices(
                    &mono[r_pre_end - ctx..r_pre_end],
                    &mono[r..r + ctx],
                    sample_rate,
                    n_fft,
                );
                int_tvs.push(tv);
                int_tfs.push(tf);
            }
            if int_tfs.len() == refs.len() && int_tfs.iter().all(|&tf| tf >= 3.0) {
                let max_int_tv = int_tvs.iter().copied().fold(0.0f64, f64::max);
                let max_int_tf = int_tfs.iter().copied().fold(0.0f64, f64::max);
                let (seam_tv, seam_tf) =
                    compare_spectral_slices(tail_u, &mono[0..ctx], sample_rate, n_fft);
                let excess_voc = (seam_tv - max_int_tv).max(0.0);
                let excess_full = (seam_tf - max_int_tf).max(0.0);

                let (wrap_splice_v, wrap_splice_f) = if wrap23.len() >= n_fft_local {
                    let pre_local = &tail_u[tail_u.len().saturating_sub(n_fft_local)..];
                    let post_local = &mono[0..n_fft_local.min(n)];
                    let p_pre = welch_power_spectrum(pre_local, n_fft_local);
                    let p_post = welch_power_spectrum(post_local, n_fft_local);
                    let p_w = welch_power_spectrum(&wrap23, n_fft_local);
                    let w_voc = log_band_profile(&p_w, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                    let w_full =
                        log_band_profile(&p_w, sample_rate, n_fft_local, 20.0, f_top, 24);
                    let mut best_v = f64::MAX;
                    let mut best_f = f64::MAX;
                    for &alpha in &[0.0f64, 0.25, 0.5, 0.75, 1.0] {
                        let p_mix: Vec<f64> = p_pre
                            .iter()
                            .zip(p_post.iter())
                            .map(|(&a, &b)| alpha * a + (1.0 - alpha) * b)
                            .collect();
                        let m_voc =
                            log_band_profile(&p_mix, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                        let m_full =
                            log_band_profile(&p_mix, sample_rate, n_fft_local, 20.0, f_top, 24);
                        let (dv, _, _) = compare_log_profiles(&w_voc, &m_voc);
                        let (df, _, _) = compare_log_profiles(&w_full, &m_full);
                        best_v = best_v.min(dv);
                        best_f = best_f.min(df);
                    }
                    let mut max_int_wrap_v = 0.0f64;
                    let mut max_int_wrap_f = 0.0f64;
                    for &r in &refs {
                        let r_pre_end = if use_fade && r >= n_fft_local + fade {
                            r - fade
                        } else {
                            r
                        };
                        if r_pre_end < n_fft_local || r < half_w || r + n_fft_local > n {
                            continue;
                        }
                        let pr_pre = welch_power_spectrum(
                            &mono[r_pre_end - n_fft_local..r_pre_end],
                            n_fft_local,
                        );
                        let pr_post =
                            welch_power_spectrum(&mono[r..r + n_fft_local], n_fft_local);
                        let pr_w =
                            welch_power_spectrum(&mono[r - half_w..r + half_w], n_fft_local);
                        let rw_voc =
                            log_band_profile(&pr_w, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                        let rw_full =
                            log_band_profile(&pr_w, sample_rate, n_fft_local, 20.0, f_top, 24);
                        let mut r_bv = f64::MAX;
                        let mut r_bf = f64::MAX;
                        for &alpha in &[0.0f64, 0.25, 0.5, 0.75, 1.0] {
                            let pm: Vec<f64> = pr_pre
                                .iter()
                                .zip(pr_post.iter())
                                .map(|(&a, &b)| alpha * a + (1.0 - alpha) * b)
                                .collect();
                            let mv =
                                log_band_profile(&pm, sample_rate, n_fft_local, 300.0, 3400.0, 16);
                            let mf =
                                log_band_profile(&pm, sample_rate, n_fft_local, 20.0, f_top, 24);
                            let (dv, _, _) = compare_log_profiles(&rw_voc, &mv);
                            let (df, _, _) = compare_log_profiles(&rw_full, &mf);
                            r_bv = r_bv.min(dv);
                            r_bf = r_bf.min(df);
                        }
                        max_int_wrap_v = max_int_wrap_v.max(r_bv);
                        max_int_wrap_f = max_int_wrap_f.max(r_bf);
                    }
                    (
                        (best_v - max_int_wrap_v).max(0.0),
                        (best_f - max_int_wrap_f).max(0.0),
                    )
                } else {
                    (0.0, 0.0)
                };

                (
                    base_voc.min(excess_voc.max(wrap_splice_v)),
                    base_full.min(excess_full.max(wrap_splice_f)),
                )
            } else {
                (base_voc, base_full)
            }
        } else {
            (base_voc, base_full)
        }
    };

    (best_rms, eff_voc, eff_full)
}

pub fn measure_spectral_distance(channels: &[Vec<f32>], sample_rate: u32) -> SpectralDistanceMetrics {
    if !is_valid_planar(channels, 64, sample_rate) {
        return SpectralDistanceMetrics {
            vocal_shape_db: 0.0,
            vocal_raw_db: 0.0,
            vocal_cosine_dist: 0.0,
            full_shape_db: 0.0,
            full_raw_db: 0.0,
            full_cosine_dist: 0.0,
        };
    }
    let n = channels[0].len();

    let mono = mono_mix(channels);
    let n_fft = if sample_rate > 48_000 { 4096 } else { 2048 }.min(n.next_power_of_two());
    let ctx = (n_fft + n_fft / 2).min(n / 2).max(n_fft.min(n));
    let pre_power = welch_power_spectrum(&mono[n - ctx..n], n_fft);
    let post_power = welch_power_spectrum(&mono[0..ctx], n_fft);

    let vocal_pre = log_band_profile(&pre_power, sample_rate, n_fft, 300.0, 3400.0, 16);
    let vocal_post = log_band_profile(&post_power, sample_rate, n_fft, 300.0, 3400.0, 16);
    let (vocal_shape_db, vocal_raw_db, vocal_cosine_dist) = compare_log_profiles(&vocal_pre, &vocal_post);

    let f_top = 16_000.0f64.min(0.45 * sample_rate as f64);
    let full_pre = log_band_profile(&pre_power, sample_rate, n_fft, 20.0, f_top, 24);
    let full_post = log_band_profile(&post_power, sample_rate, n_fft, 20.0, f_top, 24);
    let (full_shape_db, full_raw_db, full_cosine_dist) = compare_log_profiles(&full_pre, &full_post);

    SpectralDistanceMetrics {
        vocal_shape_db,
        vocal_raw_db,
        vocal_cosine_dist,
        full_shape_db,
        full_raw_db,
        full_cosine_dist,
    }
}

// ============================================================================
// 4. Click & DC Offset Discontinuity Evaluator
// ============================================================================

pub fn measure_click_and_dc(channels: &[Vec<f32>], sample_rate: u32) -> ClickAndDcMetrics {
    if !is_valid_planar(channels, 8, sample_rate) {
        return ClickAndDcMetrics {
            wrap_step: 0.0,
            internal_max_step: 0.0,
            step_spike_ratio: 1.0,
            accel_jump: 0.0,
            global_dc: 0.0,
            seam_dc_step: 0.0,
        };
    }
    let n = channels[0].len();

    let w_25ms = ((0.025 * sample_rate as f64).round() as usize).clamp(4, n / 2);
    let w_200ms = ((0.200 * sample_rate as f64).round() as usize).clamp(4, n / 2);

    let mut wrap_step = 0.0f64;
    let mut internal_max_step = 0.0f64;
    let mut accel_jump = 0.0f64;
    let mut global_dc = 0.0f64;
    let mut seam_dc_step = 0.0f64;

    for ch in channels {
        let s0 = ch[0] as f64;
        let s1 = ch[1] as f64;
        let sn1 = ch[n - 1] as f64;
        let sn2 = ch[n - 2] as f64;

        let ws = (s0 - sn1).abs();
        wrap_step = wrap_step.max(ws);

        let d_pre = sn1 - sn2;
        let d_wrap = s0 - sn1;
        let d_post = s1 - s0;
        accel_jump = accel_jump.max((d_wrap - d_pre).abs()).max((d_post - d_wrap).abs());

        for k in (n - w_25ms + 1)..n {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }
        for k in 1..w_25ms {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }

        let mean_all = ch.iter().map(|&x| x as f64).sum::<f64>() / n as f64;
        global_dc = global_dc.max(mean_all.abs());

        // Hann-weighted 200 ms mean suppresses <=22 Hz sub-bass AC leakage while preserving DC steps exactly
        let mut hann_sum = 0.0f64;
        let mut weighted_post = 0.0f64;
        let mut weighted_pre = 0.0f64;
        for k in 0..w_200ms {
            let w = 0.5 * (1.0 - (TAU * (k as f64 + 0.5) / w_200ms as f64).cos());
            hann_sum += w;
            weighted_post += w * ch[k] as f64;
            weighted_pre += w * ch[n - w_200ms + k] as f64;
        }
        let denom = hann_sum.max(1e-9);
        let mean_post = weighted_post / denom;
        let mean_pre = weighted_pre / denom;
        seam_dc_step = seam_dc_step.max((mean_post - mean_pre).abs());
    }

    let step_spike_ratio = wrap_step / internal_max_step.max(1e-4);
    ClickAndDcMetrics {
        wrap_step,
        internal_max_step,
        step_spike_ratio,
        accel_jump,
        global_dc,
        seam_dc_step,
    }
}

// ============================================================================
// 5. Periodicity & Onset Autocorrelation Evaluator
// ============================================================================

pub fn measure_periodicity_alignment(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expected_bpm: Option<f64>,
    expected_beats_per_bar: Option<u32>,
) -> PeriodicityMetrics {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 { n as f64 / sample_rate as f64 } else { 0.0 };
    if !is_valid_planar(channels, 64, sample_rate) {
        return PeriodicityMetrics {
            duration_sec: if duration_sec.is_finite() { duration_sec } else { 0.0 },
            beat_phase_err_ms: None,
            bar_phase_err_beats: None,
            circular_onset_acf: 0.0,
            best_acf_bpm: 0.0,
        };
    }

    let valid_bpm = expected_bpm.filter(|b| b.is_finite() && *b > 0.0);

    let beat_phase_err_ms = valid_bpm.map(|bpm| {
        let beat_sec = 60.0 / bpm;
        let beats = duration_sec / beat_sec;
        (beats - beats.round()).abs() * beat_sec * 1000.0
    });

    let bar_phase_err_beats = match (valid_bpm, expected_beats_per_bar) {
        (Some(bpm), Some(bpb)) if bpb > 0 => {
            let bar_sec = (60.0 / bpm) * bpb as f64;
            let bars = duration_sec / bar_sec;
            Some((bars - bars.round()).abs() * bpb as f64)
        }
        _ => None,
    };

    // 35 ms Hann-weighted RMS window with 10 ms hop + 46 ms multi-band STFT spectral-flux onset envelope
    let mono = mono_mix(channels);
    let (centered, var, hop_sec) = circular_onset_envelope(&mono, sample_rate);
    let m_frames = centered.len();
    if m_frames < 8 {
        return PeriodicityMetrics {
            duration_sec,
            beat_phase_err_ms,
            bar_phase_err_beats,
            circular_onset_acf: 0.0,
            best_acf_bpm: 0.0,
        };
    }
    let (centered_flux, var_flux, _) = circular_multiband_flux_envelope(&mono, sample_rate);
    let mut tau_ranges: Vec<(usize, usize)> = Vec::new();
    match valid_bpm {
        Some(bpm) => {
            let beat_sec = 60.0 / bpm;
            let t_min = ((beat_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
            let t_max = ((beat_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
            if t_min <= t_max {
                tau_ranges.push((t_min, t_max));
            }
            let max_non_trivial = (m_frames * 3) / 4;
            if let Some(bpb) = expected_beats_per_bar
                && bpb > 1
            {
                let bar_sec = beat_sec * bpb as f64;
                let b1_min = ((bar_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
                let b1_max = ((bar_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
                if b1_min <= b1_max && b1_max <= max_non_trivial {
                    tau_ranges.push((b1_min, b1_max));
                }
                let two_bar_sec = 2.0 * bar_sec;
                let b2_min = ((two_bar_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
                let b2_max = ((two_bar_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
                if b2_min <= b2_max && b2_max <= max_non_trivial {
                    tau_ranges.push((b2_min, b2_max));
                }
                let four_bar_sec = 4.0 * bar_sec;
                let total_bars = duration_sec / bar_sec;
                let b4_min = ((four_bar_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
                let b4_max = ((four_bar_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
                if total_bars >= 5.5
                    && (total_bars - total_bars.round()).abs() * bpb as f64 <= 0.25
                    && b4_min <= b4_max
                    && b4_max <= max_non_trivial
                {
                    tau_ranges.push((b4_min, b4_max));
                }
            } else {
                let total_beats = duration_sec / beat_sec;
                for mult in [2usize, 3, 4, 5, 6, 7, 8, 9, 11, 12] {
                    let mult_sec = mult as f64 * beat_sec;
                    let bars = total_beats / mult as f64;
                    if mult != 2
                        && mult != 4
                        && (bars.round() < 2.0 || (bars - bars.round()).abs() * mult as f64 > 0.18)
                    {
                        continue;
                    }
                    let m_min = ((mult_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
                    let m_max = ((mult_sec * 1.03) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
                    if m_min <= m_max && m_max <= max_non_trivial {
                        tau_ranges.push((m_min, m_max));
                    }
                }
            }
        }
        None => {
            let t_min = ((60.0 / 220.0) / hop_sec).floor().max(2.0) as usize;
            let t_max = ((60.0 / 40.0) / hop_sec).ceil().min((m_frames - 1) as f64) as usize;
            if t_min <= t_max {
                tau_ranges.push((t_min, t_max));
            }
        }
    }

    let max_acf_over_ranges = |env: &[f64], env_var: f64| -> (f64, f64) {
        let mut best_r = -1.0f64;
        let mut best_b = 0.0f64;
        if env_var > 1e-12 && env.len() == m_frames && !tau_ranges.is_empty() {
            for &(tau_min, tau_max) in &tau_ranges {
                for tau in tau_min..=tau_max {
                    let mut num = 0.0;
                    for m in 0..m_frames {
                        num += env[m] * env[(m + tau) % m_frames];
                    }
                    let r = num / env_var;
                    if r > best_r {
                        best_r = r;
                        best_b = 60.0 / (tau as f64 * hop_sec);
                    }
                }
            }
        } else {
            best_r = 0.0;
        }
        (best_r, best_b)
    };

    let (acf_rms, bpm_rms) = max_acf_over_ranges(&centered, var);
    let (acf_flux, bpm_flux) = max_acf_over_ranges(&centered_flux, var_flux);
    let (best_acf, best_bpm) = if acf_flux > acf_rms {
        (acf_flux, bpm_flux)
    } else {
        (acf_rms, bpm_rms)
    };

    PeriodicityMetrics {
        duration_sec,
        beat_phase_err_ms,
        bar_phase_err_beats,
        circular_onset_acf: best_acf,
        best_acf_bpm: best_bpm,
    }
}

// ============================================================================
// 6. Composite Audit Functions
// ============================================================================

pub fn audit_rendered_loop_wav(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expectation: &AuditExpectation,
) -> SeamAuditReport {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 { n as f64 / sample_rate as f64 } else { 0.0 };
    let mut failures = Vec::new();

    let empty_or_zero_sr = channels.is_empty() || n == 0 || sample_rate == 0;
    let diff_lengths = channels.iter().any(|c| c.len() != n);
    let non_finite = channels.iter().any(|c| c.iter().any(|s| !s.is_finite()));

    if empty_or_zero_sr {
        failures.push("empty audio buffer or zero sample rate".to_string());
    }
    if diff_lengths {
        failures.push("channel lengths differ".to_string());
    }
    if non_finite {
        failures.push("non-finite samples detected (NaN/Inf)".to_string());
    }
    if duration_sec < expectation.min_duration_sec {
        failures.push(format!(
            "duration {:.3}s < min_duration_sec {:.3}s",
            duration_sec, expectation.min_duration_sec
        ));
    }

    if empty_or_zero_sr || diff_lengths || non_finite {
        let safe_dur = if duration_sec.is_finite() { duration_sec } else { 0.0 };
        return SeamAuditReport {
            passed: false,
            failures,
            sub_bass: SubBassContinuityMetrics {
                sub_bass_present: false,
                wrap_phase_coherence: 0.0,
                cancellation_dip_db: 0.0,
                ref_sub_rms: 0.0,
                min_fade_sub_rms: 0.0,
            },
            rms_jump: RmsJumpMetrics {
                jump_25ms_db: 0.0,
                jump_100ms_db: 0.0,
                pre_dbfs: -100.0,
                post_dbfs: -100.0,
            },
            spectral: SpectralDistanceMetrics {
                vocal_shape_db: 0.0,
                vocal_raw_db: 0.0,
                vocal_cosine_dist: 0.0,
                full_shape_db: 0.0,
                full_raw_db: 0.0,
                full_cosine_dist: 0.0,
            },
            click_dc: ClickAndDcMetrics {
                wrap_step: 0.0,
                internal_max_step: 0.0,
                step_spike_ratio: 1.0,
                accel_jump: 0.0,
                global_dc: 0.0,
                seam_dc_step: 0.0,
            },
            periodicity: PeriodicityMetrics {
                duration_sec: safe_dur,
                beat_phase_err_ms: None,
                bar_phase_err_beats: None,
                circular_onset_acf: 0.0,
                best_acf_bpm: 0.0,
            },
            duration_sec: safe_dur,
            sample_rate,
            channel_count: channels.len(),
        };
    }

    let sub_bass = measure_sub_bass_continuity(channels, sample_rate, expectation.fade_samples_hint);
    let rms_jump = measure_rms_jump_db(channels, sample_rate);
    let spectral = measure_spectral_distance(channels, sample_rate);
    let click_dc = measure_click_and_dc(channels, sample_rate);
    let periodicity = measure_periodicity_alignment(
        channels,
        sample_rate,
        expectation.expected_bpm,
        expectation.expected_beats_per_bar,
    );

    let t = &expectation.thresholds;
    if sub_bass.sub_bass_present {
        if sub_bass.wrap_phase_coherence < t.min_sub_bass_wrap_coherence {
            failures.push(format!(
                "sub_bass wrap_phase_coherence {:.3} < {:.3}",
                sub_bass.wrap_phase_coherence, t.min_sub_bass_wrap_coherence
            ));
        }
        if sub_bass.cancellation_dip_db > t.max_sub_bass_dip_db {
            failures.push(format!(
                "sub_bass cancellation_dip_db {:.2} dB > {:.2} dB",
                sub_bass.cancellation_dip_db, t.max_sub_bass_dip_db
            ));
        }
    }

    let valid_bpm = expectation.expected_bpm.filter(|b| b.is_finite() && *b > 0.0);
    let (eff_rms_100, eff_voc_shape, eff_full_shape) =
        if expectation.profile == AuditProfile::Rhythmic
            && let Some(bpm) = valid_bpm
        {
            rhythmic_downbeat_reference_metrics(
                channels,
                sample_rate,
                bpm,
                expectation.expected_beats_per_bar,
                expectation.fade_samples_hint,
                t.max_rms_jump_100ms_db,
                rms_jump.jump_100ms_db,
                spectral.vocal_shape_db,
                spectral.full_shape_db,
            )
        } else {
            (
                rms_jump.jump_100ms_db,
                spectral.vocal_shape_db,
                spectral.full_shape_db,
            )
        };

    if let Some(max_25) = t.max_rms_jump_25ms_db
        && rms_jump.jump_25ms_db > max_25
    {
        failures.push(format!(
            "rms jump_25ms_db {:.2} dB > {:.2} dB",
            rms_jump.jump_25ms_db, max_25
        ));
    }
    if eff_rms_100 > t.max_rms_jump_100ms_db {
        failures.push(format!(
            "rms jump_100ms_db {:.2} dB > {:.2} dB",
            eff_rms_100, t.max_rms_jump_100ms_db
        ));
    }

    if eff_voc_shape > t.max_vocal_spectral_db {
        failures.push(format!(
            "vocal_shape_db {:.2} dB > {:.2} dB",
            eff_voc_shape, t.max_vocal_spectral_db
        ));
    }
    if eff_full_shape > t.max_full_spectral_db {
        failures.push(format!(
            "full_shape_db {:.2} dB > {:.2} dB",
            eff_full_shape, t.max_full_spectral_db
        ));
    }

    if click_dc.wrap_step > t.max_wrap_step_abs {
        failures.push(format!(
            "click wrap_step {:.4} > {:.4}",
            click_dc.wrap_step, t.max_wrap_step_abs
        ));
    }
    if click_dc.wrap_step > 0.015 && click_dc.step_spike_ratio > t.max_step_spike_ratio {
        failures.push(format!(
            "click step_spike_ratio {:.2} > {:.2}",
            click_dc.step_spike_ratio, t.max_step_spike_ratio
        ));
    }
    if click_dc.seam_dc_step > t.max_seam_dc_step {
        failures.push(format!(
            "seam_dc_step {:.4} > {:.4}",
            click_dc.seam_dc_step, t.max_seam_dc_step
        ));
    }
    if click_dc.global_dc > t.max_global_dc {
        failures.push(format!(
            "global_dc {:.4} > {:.4}",
            click_dc.global_dc, t.max_global_dc
        ));
    }

    if let (Some(err_ms), Some(max_ms)) = (periodicity.beat_phase_err_ms, t.max_beat_phase_err_ms)
        && err_ms > max_ms
    {
        failures.push(format!(
            "beat_phase_err_ms {:.2} ms > {:.2} ms",
            err_ms, max_ms
        ));
    }
    if let (Some(err_beats), Some(max_beats)) = (periodicity.bar_phase_err_beats, t.max_bar_phase_err_beats)
        && err_beats > max_beats
    {
        failures.push(format!(
            "bar_phase_err_beats {:.3} > {:.3}",
            err_beats, max_beats
        ));
    }
    if let Some(min_acf) = t.min_circular_onset_acf
        && valid_bpm.is_some()
        && periodicity.circular_onset_acf < min_acf
    {
        failures.push(format!(
            "circular_onset_acf {:.3} < {:.3}",
            periodicity.circular_onset_acf, min_acf
        ));
    }

    SeamAuditReport {
        passed: failures.is_empty(),
        failures,
        sub_bass,
        rms_jump,
        spectral,
        click_dc,
        periodicity,
        duration_sec,
        sample_rate,
        channel_count: channels.len(),
    }
}

pub fn audit_wav_file(path: &Path, expectation: &AuditExpectation) -> Result<SeamAuditReport, String> {
    let decoded = read_wav(path).map_err(|e| e.to_string())?;
    Ok(audit_rendered_loop_wav(
        &decoded.channels,
        decoded.sample_rate,
        expectation,
    ))
}
