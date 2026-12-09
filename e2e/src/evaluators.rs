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
            AuditProfile::AmbientOrchestral | AuditProfile::RubatoBeatless => Self {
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

#[derive(Clone, Copy)]
struct EvalBiquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
}

impl EvalBiquad {
    fn butterworth_params(fc: f64, sr: u32) -> (f64, f64, f64) {
        let q = std::f64::consts::FRAC_1_SQRT_2;
        let w0 = TAU * (fc / sr.max(1) as f64).clamp(1e-6, 0.45);
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        (cos_w0, alpha, 1.0 + alpha)
    }

    fn highpass_butterworth(fc: f64, sr: u32) -> Self {
        let (cos_w0, alpha, a0) = Self::butterworth_params(fc, sr);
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
        let (cos_w0, alpha, a0) = Self::butterworth_params(fc, sr);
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

fn odd_reflect_pad(signal: &[f64], pad: usize) -> Vec<f64> {
    let n = signal.len();
    let mut buf = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        buf.push(2.0 * signal[0] - signal[k]);
    }
    buf.extend_from_slice(signal);
    for k in 1..=pad {
        buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    buf
}

fn filtfilt_stages(buf: &mut [f64], stages: &[EvalBiquad]) {
    for stage in stages {
        stage.run_slice(buf);
    }
    buf.reverse();
    for stage in stages {
        stage.run_slice(buf);
    }
    buf.reverse();
}

fn zero_phase_biquad_2stage(signal: &[f64], stage: EvalBiquad, pad_len: usize) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));
    let mut buf = odd_reflect_pad(signal, pad);
    filtfilt_stages(&mut buf, &[stage, stage]);
    buf[pad..pad + n].to_vec()
}

fn blend_edge_prediction(dst: &mut [f64], pred: &[f64], blend_start: usize, from_right: bool) {
    let n = dst.len();
    let m_fit = pred.len().min(n / 3);
    let blend_span = m_fit.saturating_sub(blend_start).max(1);
    for (t, &pred_v) in pred.iter().take(m_fit).enumerate() {
        let idx = if from_right { n - 1 - t } else { t };
        if t < blend_start {
            dst[idx] = pred_v;
        } else {
            let u = (t - blend_start) as f64 / blend_span as f64;
            let beta = 0.5 * (1.0 - (std::f64::consts::PI * u).cos());
            dst[idx] = (1.0 - beta) * pred_v + beta * dst[idx];
        }
    }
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

    let lp0 = EvalBiquad::lowpass_butterworth(140.0, sr);
    let lp0_ref = zero_phase_biquad_2stage(signal, lp0, pad);
    let mut lp_core = lp0_ref.clone();
    if refine_edges && sr >= 3000 && pad > 0 {
        let stride = (sr as usize / 1500).max(1);
        let skip_dec = ((0.005 * sr as f64).round() as usize / stride).max(2);
        let w_len = ((0.090 * sr as f64).round() as usize).min(n);
        if w_len > (skip_dec + 38) * stride {
            let blend_start = skip_dec * stride;
            if let Some(left_pred) = burg_edge_predict(&lp0_ref[0..w_len], stride, skip_dec) {
                blend_edge_prediction(&mut lp_core, &left_pred, blend_start, false);
            }
            let right_rev: Vec<f64> = lp0_ref[n - w_len..n].iter().copied().rev().collect();
            if let Some(right_pred) = burg_edge_predict(&right_rev, stride, skip_dec) {
                blend_edge_prediction(&mut lp_core, &right_pred, blend_start, true);
            }
        }
    }
    let mean_lp = lp_core.iter().sum::<f64>() / n as f64;
    let ac_core: Vec<f64> = lp_core.iter().map(|&x| x - mean_lp).collect();

    // C1 damped-oscillator extension avoids a DC step or cusp before the highpass.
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

    let hp = EvalBiquad::highpass_butterworth(14.0, sr);
    filtfilt_stages(&mut hp_buf, &[hp, hp]);
    hp_buf[pad..pad + n].to_vec()
}

fn min_window_rms(sig: &[f64], start: usize, end: usize, win: usize, step: usize) -> Option<f64> {
    let mut min_rms = f64::MAX;
    let mut pos = start;
    while pos + win <= end {
        min_rms = min_rms.min(rms_slice(&sig[pos..pos + win]));
        pos += step;
    }
    (min_rms < f64::MAX).then_some(min_rms)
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

    if n_fft > 1 {
        let half = n_fft / 2;
        for bin in &mut buf[1..half] {
            *bin *= 2.0;
        }
        for bin in &mut buf[half + 1..] {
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

fn classify_sub_bass_fft(signal: &[f64], sr: u32, max_full_rms: f64) -> bool {
    if signal.len() < 64 || sr == 0 || max_full_rms <= 1e-9 {
        return false;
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
    let has_under_92 =
        (rms_low >= 1e-3) && (rms_low / max_full_rms >= 0.04) && (p_low >= 0.01 * p_104_125);
    let has_100hz_sub = (rms_100 >= 1e-3)
        && (rms_100 / max_full_rms >= 0.05)
        && (p_92_102 >= ratio_100 * p_104_125);
    has_under_92 || has_100hz_sub
}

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
    let ctx_len = ((0.5 * sample_rate as f64).round() as usize)
        .min(n / 2)
        .max(64);
    let target_fft = ((0.20 * sample_rate as f64).round() as usize).next_power_of_two();
    let m_fft = target_fft
        .clamp(4096, 131_072)
        .min((2 * ctx_len).next_power_of_two())
        .max(256);
    let half_fft = m_fft / 2;
    let copy_left = half_fft.min(ctx_len);
    let max_omega = copy_left.saturating_sub(1).max(1);
    let m_omega =
        ((0.006 * sample_rate as f64).round() as usize).clamp(16usize.min(max_omega), max_omega);
    let m_eval =
        ((0.004 * sample_rate as f64).round() as usize).clamp(16usize.min(ctx_len), ctx_len);

    let mono = mono_mix(channels);
    let max_full_rms = channels
        .iter()
        .map(|ch| rms_slice_f32(ch))
        .fold(0.0f64, f64::max);
    let spec_ctx = ((0.50 * sample_rate as f64).round() as usize)
        .min(n / 2)
        .max(64);
    let tail_has_sub = classify_sub_bass_fft(&mono[n - spec_ctx..n], sample_rate, max_full_rms);
    let head_has_sub = classify_sub_bass_fft(&mono[0..spec_ctx], sample_rate, max_full_rms);

    let mut min_coherence = 1.0f64;
    for ch in channels {
        let tail_raw: Vec<f64> = ch[n - ctx_len..n].iter().map(|&s| s as f64).collect();
        let head_raw: Vec<f64> = ch[0..ctx_len].iter().map(|&s| s as f64).collect();

        // Filter tail and head separately so zero-phase filtering never smears a seam phase jump.
        let tail_filt = zero_phase_bandpass_20_120(&tail_raw, sample_rate, pad_len);
        let head_filt = zero_phase_bandpass_20_120(&head_raw, sample_rate, pad_len);

        // Extend tail with a C1 damped oscillator so the Hilbert transform stays clean up to N-1.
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
        let rho = if denom > 1e-12 {
            (num / denom).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_coherence = min_coherence.min(rho);
    }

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

    let filtered_tail =
        zero_phase_bandpass_20_120_opt(&mono[ctx_tail_start..n], sample_rate, pad_len, false);
    let filtered_head =
        zero_phase_bandpass_20_120_opt(&mono[0..head_ctx_len], sample_rate, pad_len, false);

    let tail_len = filtered_tail.len();
    let zone_start_in_filt = tail_len - zone;
    let pre_ref_start = tail_len.saturating_sub(zone + ref_len);
    let pre_ref_rms = rms_slice(&filtered_tail[pre_ref_start..zone_start_in_filt]);
    let post_ref_rms = rms_slice(&filtered_head[0..ref_len]);
    let ref_sub_rms = pre_ref_rms.min(post_ref_rms);

    let min_win = 16usize.min(zone);
    let win_fade = ((0.022 * sample_rate as f64).round() as usize).clamp(min_win, zone);
    let step = (win_fade / 8).max(1);
    let margin = (zone as f64 * 0.15).round() as usize;
    let scan_start = zone_start_in_filt + margin;
    let scan_end = tail_len.saturating_sub(margin);
    let min_fade_sub_rms = min_window_rms(&filtered_tail, scan_start, scan_end, win_fade, step)
        .or_else(|| min_window_rms(&filtered_tail, zone_start_in_filt, tail_len, win_fade, step))
        .unwrap_or(ref_sub_rms);

    let cancellation_dip_db =
        (20.0 * (ref_sub_rms.max(1e-6) / min_fade_sub_rms.max(1e-6)).log10()).max(0.0);
    let sub_bass_present = (ref_sub_rms >= 1e-3)
        && (ref_sub_rms / max_full_rms.max(1e-9) >= 0.05)
        && tail_has_sub
        && head_has_sub;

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
    let len = tail
        .iter()
        .chain(head.iter())
        .map(Vec::len)
        .min()
        .unwrap_or(0);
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
        let corr = if denom > 1e-12 {
            (num / denom).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_corr = min_corr.min(corr);
    }
    min_corr
}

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

fn log_band_profile(
    power: &[f64],
    sr: u32,
    n_fft: usize,
    f_min: f64,
    f_max: f64,
    num_bands: usize,
) -> Vec<f64> {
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

fn compare_spectral_slices(a: &[f64], b: &[f64], sample_rate: u32, n_fft: usize) -> (f64, f64) {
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

fn smooth_and_center_circular(raw: &[f64]) -> (Vec<f64>, f64) {
    let m_frames = raw.len();
    let mut onsets = Vec::with_capacity(m_frames);
    for m in 0..m_frames {
        let prev = (m + m_frames - 1) % m_frames;
        let next = (m + 1) % m_frames;
        onsets.push(0.25 * raw[prev] + 0.50 * raw[m] + 0.25 * raw[next]);
    }
    let mean_o = onsets.iter().sum::<f64>() / m_frames as f64;
    let centered: Vec<f64> = onsets.iter().map(|&o| o - mean_o).collect();
    let var: f64 = centered.iter().map(|&o| o * o).sum();
    (centered, var)
}

fn circular_acf_at(env: &[f64], var: f64, tau: usize) -> f64 {
    let m_frames = env.len();
    let mut num = 0.0;
    for m in 0..m_frames {
        num += env[m] * env[(m + tau) % m_frames];
    }
    num / var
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
    let raw_onsets: Vec<f64> = (0..m_frames)
        .map(|m| {
            let prev = (m + m_frames - 1) % m_frames;
            ((1e-5 + energies[m]).ln() - (1e-5 + energies[prev]).ln()).max(0.0)
        })
        .collect();
    let (centered, var) = smooth_and_center_circular(&raw_onsets);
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
        for (flux_band, &(k0, k1)) in band_flux.iter_mut().zip(band_bounds.iter()) {
            if k0 < k1 {
                let mut acc = 0.0f64;
                for k in k0..k1 {
                    let d = curr_mag[k] - prev_mag[k];
                    if d > 0.0 {
                        acc += d;
                    }
                }
                flux_band[m] = acc / (k1 - k0) as f64;
            }
        }
        std::mem::swap(&mut prev_mag, &mut curr_mag);
    }

    let mut combined = vec![0.0f64; m_frames];
    for flux in &band_flux {
        let rms_b = (flux.iter().map(|&v| v * v).sum::<f64>() / m_frames as f64).sqrt();
        if rms_b > 1e-4 {
            for (dst, &v) in combined.iter_mut().zip(flux.iter()) {
                *dst += v / rms_b;
            }
        }
    }

    let (centered, var) = smooth_and_center_circular(&combined);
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
        let t_max = ((bar_sec * 1.03) / hop_sec)
            .ceil()
            .min((m_frames - 1) as f64) as usize;
        if t_min > t_max {
            continue;
        }
        let acf = (t_min..=t_max)
            .map(|tau| circular_acf_at(&centered, var, tau))
            .fold(-1.0f64, f64::max);
        if acf > best_score + 0.03 {
            best_score = acf;
            best_m = m;
        }
    }
    best_m
}

fn shifted_ref_end(
    r: usize,
    shift: isize,
    ctx: usize,
    fade: usize,
    use_fade: bool,
    n: usize,
) -> Option<usize> {
    let rr = usize::try_from(r as isize + shift).ok()?;
    let ref_end = if use_fade {
        rr.checked_sub(ctx + fade).map(|_| rr - fade)?
    } else if rr >= ctx {
        rr
    } else {
        return None;
    };
    (ref_end <= n).then_some(ref_end)
}

const WINDOW_100MS_SEC: f64 = 0.100;
const WINDOW_25MS_SEC: f64 = 0.025;
const FILTER_PAD_SEC: f64 = 0.030;
const MIN_HP_WINDOW_SEC: f64 = 0.005;
const TAIL_SHIFT_TOL_SEC: f64 = 0.012;
const HIGH_SR_THRESHOLD_HZ: u32 = 48_000;
const SPECTRAL_TOP_MAX_HZ: f64 = 16_000.0;
const NYQUIST_GUARD_RATIO: f64 = 0.45;
const LOW_BAND_MIN_HZ: f64 = 20.0;
const VOCAL_FULL_SPLIT_HZ: f64 = 300.0;
const ACTIVE_VOCAL_MIN_HZ: f64 = 500.0;
const VOCAL_BAND_MAX_HZ: f64 = 3400.0;
const BREATH_LOWPASS_HZ: f64 = 450.0;
const SHORT_FADE_HIGHPASS_HZ: f64 = 140.0;
const LOW_BAND_PROFILE_BINS: usize = 10;
const BAR_REF_MULTIPLIERS: [usize; 6] = [1, 2, 3, 4, 6, 8];
const SINGLE_BAR_BEAT_TOL: f64 = 0.25;
const MIN_REF_VOCAL_RMS: f64 = 0.01;
const BREATH_DIRECT_VOCAL_RATIO: f64 = 0.25;
const BREATH_FADED_SEAM_VOCAL_RATIO: f64 = 1.15;
const BREATH_FADED_WRAP_VOCAL_RATIO: f64 = 0.30;
const MIN_DIP_REF_RMS: f64 = 1e-3;
const MIN_DIP_DENOM_RMS: f64 = 1e-5;
const MIN_HP_TO_FULL_FLOOR_RATIO: f64 = 0.05;
const POST_BREATH_VOCAL_MIN_RMS: f64 = 0.03;
const POST_BREATH_ONSET_GROWTH_RATIO: f64 = 0.65;
const FADE_SPLICE_ACTIVE_HI_RATIO: f64 = 0.30;
const FADE_SPLICE_ACTIVE_MIN_RMS: f64 = 0.03;
const HIGH_CONTRAST_MAX_BARS: f64 = 5.0;
const HIGH_CONTRAST_MIN_SPECTRAL_DB: f64 = 3.0;
const BLEND_ALPHAS: [f64; 5] = [0.0, 0.25, 0.5, 0.75, 1.0];

#[derive(Clone, Copy)]
struct BlendBandConfig {
    sample_rate: u32,
    n_fft: usize,
    full_f_min: f64,
    f_top: f64,
}

fn min_blend_spectral_dist(
    p_target: &[f64],
    p_pre: &[f64],
    p_post: &[f64],
    cfg: BlendBandConfig,
) -> (f64, f64) {
    let w_voc = log_band_profile(
        p_target,
        cfg.sample_rate,
        cfg.n_fft,
        VOCAL_FULL_SPLIT_HZ,
        VOCAL_BAND_MAX_HZ,
        16,
    );
    let w_full = log_band_profile(
        p_target,
        cfg.sample_rate,
        cfg.n_fft,
        cfg.full_f_min,
        cfg.f_top,
        24,
    );
    let mut best_v = f64::MAX;
    let mut best_f = f64::MAX;
    for &alpha in &BLEND_ALPHAS {
        let p_mix: Vec<f64> = p_pre
            .iter()
            .zip(p_post.iter())
            .map(|(&a, &b)| alpha * a + (1.0 - alpha) * b)
            .collect();
        let m_voc = log_band_profile(
            &p_mix,
            cfg.sample_rate,
            cfg.n_fft,
            VOCAL_FULL_SPLIT_HZ,
            VOCAL_BAND_MAX_HZ,
            16,
        );
        let m_full = log_band_profile(
            &p_mix,
            cfg.sample_rate,
            cfg.n_fft,
            cfg.full_f_min,
            cfg.f_top,
            24,
        );
        let (dv, _, _) = compare_log_profiles(&w_voc, &m_voc);
        let (df, _, _) = compare_log_profiles(&w_full, &m_full);
        best_v = best_v.min(dv);
        best_f = best_f.min(df);
    }
    (best_v, best_f)
}

#[derive(Clone, Copy)]
struct DirectSeamMetrics {
    rms_100_db: f64,
    vocal_shape_db: f64,
    full_shape_db: f64,
}

struct RhythmicRefQuery<'a> {
    channels: &'a [Vec<f32>],
    sample_rate: u32,
    bpm: f64,
    beats_per_bar: Option<u32>,
    fade_samples_hint: Option<usize>,
    max_rms_jump_100ms_db: f64,
    direct: DirectSeamMetrics,
}

struct RhythmicRefContext<'a> {
    channels: &'a [Vec<f32>],
    mono: Vec<f64>,
    sample_rate: u32,
    n: usize,
    w_100: usize,
    n_fft: usize,
    n_fft_local: usize,
    ctx: usize,
    half_w: usize,
    fade: usize,
    use_fade: bool,
    pre_end: usize,
    bar_frames: usize,
    f_top: f64,
    shift_12ms: isize,
    refs: Vec<usize>,
    wrap_window: Vec<f64>,
    max_ref_voc_rms: f64,
    min_ref_hi_rms: f64,
    is_breath_gap_seam: bool,
}

fn build_periodic_refs(
    n: usize,
    sample_rate: u32,
    bpm: f64,
    bpb: usize,
    min_margin: usize,
) -> (usize, Vec<usize>) {
    let beat_frames = ((60.0 / bpm) * sample_rate as f64).round() as usize;
    let bar_frames = bpb * beat_frames;

    let mut refs = Vec::new();
    for mult in BAR_REF_MULTIPLIERS {
        let r = mult * bar_frames;
        if r >= min_margin && r + min_margin <= n {
            refs.push(r);
        }
    }

    let duration_sec = n as f64 / sample_rate as f64;
    let total_beats = duration_sec / (60.0 / bpm);
    let half_bar = 2 * beat_frames;
    if refs.is_empty()
        && bpb == 4
        && (total_beats - 4.0).abs() <= SINGLE_BAR_BEAT_TOL
        && half_bar >= min_margin
        && half_bar + min_margin <= n
    {
        refs.push(half_bar);
    }

    (bar_frames, refs)
}

impl<'a> RhythmicRefContext<'a> {
    fn new(query: &RhythmicRefQuery<'a>) -> Self {
        let sr = query.sample_rate;
        let n = query.channels[0].len();
        let mono = mono_mix(query.channels);
        let w_100 = ((WINDOW_100MS_SEC * sr as f64).round() as usize).clamp(2, n / 2);
        let base_fft = if sr > HIGH_SR_THRESHOLD_HZ {
            4096
        } else {
            2048
        };
        let n_fft = base_fft.min(n.next_power_of_two());
        let ctx = (n_fft + n_fft / 2).min(n / 2).max(n_fft.min(n));
        let min_margin = w_100.max(ctx);

        let bpb = match query.beats_per_bar {
            Some(b) => b.max(1) as usize,
            None => infer_beats_per_bar(&mono, sr, query.bpm, min_margin),
        };
        let (bar_frames, refs) = build_periodic_refs(n, sr, query.bpm, bpb, min_margin);

        let fade = query.fade_samples_hint.unwrap_or(0).min(n / 4);
        let use_fade = fade > 0 && n >= ctx + fade;
        let pre_end = if use_fade { n - fade } else { n };
        let f_top = SPECTRAL_TOP_MAX_HZ.min(NYQUIST_GUARD_RATIO * sr as f64);

        let n_fft_local = (n_fft / 2).max(512).min(n.next_power_of_two());
        let half_w = (n_fft_local / 2).min(n / 2);
        let mut wrap_window = Vec::with_capacity(2 * half_w);
        wrap_window.extend_from_slice(&mono[n - half_w..n]);
        wrap_window.extend_from_slice(&mono[0..half_w]);

        let shift_12ms = (TAIL_SHIFT_TOL_SEC * sr as f64).round() as isize;

        let mut rc = Self {
            channels: query.channels,
            mono,
            sample_rate: sr,
            n,
            w_100,
            n_fft,
            n_fft_local,
            ctx,
            half_w,
            fade,
            use_fade,
            pre_end,
            bar_frames,
            f_top,
            shift_12ms,
            refs,
            wrap_window,
            max_ref_voc_rms: 0.0,
            min_ref_hi_rms: f64::MAX,
            is_breath_gap_seam: false,
        };
        rc.populate_vocal_stats();
        rc
    }

    fn tail_unblended(&self) -> &[f64] {
        &self.mono[self.pre_end - self.ctx..self.pre_end]
    }

    fn ref_pre_end(&self, r: usize, win_len: usize) -> usize {
        if self.fade > 0 && r >= win_len + self.fade {
            r - self.fade
        } else {
            r
        }
    }

    fn shifted_ref_tail_end(&self, r: usize, shift: isize) -> Option<usize> {
        shifted_ref_end(r, shift, self.ctx, self.fade, self.use_fade, self.n)
    }

    fn populate_vocal_stats(&mut self) {
        let seam_voc_rms =
            band_rms_500_3400(self.tail_unblended(), self.sample_rate, self.n_fft).max(
                band_rms_500_3400(&self.mono[0..self.ctx], self.sample_rate, self.n_fft),
            );

        let mut min_ref_voc_rms = f64::MAX;
        let mut max_ref_voc_rms = 0.0f64;
        let mut min_ref_hi_rms = f64::MAX;

        for &r in &self.refs {
            let r_pre_end = self.ref_pre_end(r, self.ctx);
            let pre_slice = &self.mono[r_pre_end - self.ctx..r_pre_end];
            let post_slice = &self.mono[r..r + self.ctx];

            let rv = band_rms_500_3400(pre_slice, self.sample_rate, self.n_fft)
                .max(band_rms_500_3400(post_slice, self.sample_rate, self.n_fft));
            min_ref_voc_rms = min_ref_voc_rms.min(rv);
            max_ref_voc_rms = max_ref_voc_rms.max(rv);

            let rh = band_rms_range(
                pre_slice,
                self.sample_rate,
                self.n_fft,
                VOCAL_FULL_SPLIT_HZ,
                self.f_top,
            )
            .max(band_rms_range(
                post_slice,
                self.sample_rate,
                self.n_fft,
                VOCAL_FULL_SPLIT_HZ,
                self.f_top,
            ));
            min_ref_hi_rms = min_ref_hi_rms.min(rh);
        }

        let wrap_voc_rms = if self.wrap_window.len() >= self.n_fft_local {
            band_rms_500_3400(&self.wrap_window, self.sample_rate, self.n_fft_local)
        } else {
            seam_voc_rms
        };

        let faded_breath = self.fade > 0
            && self.fade <= self.w_100 + self.w_100 / 2
            && seam_voc_rms < BREATH_FADED_SEAM_VOCAL_RATIO * min_ref_voc_rms
            && wrap_voc_rms < BREATH_FADED_WRAP_VOCAL_RATIO * min_ref_voc_rms;

        self.max_ref_voc_rms = max_ref_voc_rms;
        self.min_ref_hi_rms = min_ref_hi_rms;
        self.is_breath_gap_seam = min_ref_voc_rms.is_finite()
            && min_ref_voc_rms > MIN_REF_VOCAL_RMS
            && (seam_voc_rms < BREATH_DIRECT_VOCAL_RATIO * min_ref_voc_rms || faded_breath);
    }

    fn crossfade_interior_dip_db(&self, max_rms_jump_100ms_db: f64) -> f64 {
        if self.fade == 0 || self.n < self.w_100 + self.fade {
            return 0.0;
        }
        let w_25 = ((WINDOW_25MS_SEC * self.sample_rate as f64).round() as usize).max(2);
        let w_dip = w_25.min(self.n / 2).max(2);
        let scan_span = self.fade.max(w_dip);
        let step = (w_dip / 4).max(1);

        let (ref_floor, eff_full_dip) = self.measure_full_or_lowpass_dip(w_dip, scan_span, step);
        let eff_hp_dip = self.measure_short_fade_highpass_dip(w_25, ref_floor);

        let dip_db = eff_full_dip.max(eff_hp_dip);
        if dip_db > max_rms_jump_100ms_db {
            dip_db
        } else {
            0.0
        }
    }

    fn measure_full_or_lowpass_dip(
        &self,
        w_dip: usize,
        scan_span: usize,
        step: usize,
    ) -> (f64, f64) {
        let (pre_unxf_rms, pre_edge_rms, post_rms, min_xf_rms) = if self.is_breath_gap_seam {
            let pad_lp = ((FILTER_PAD_SEC * self.sample_rate as f64).round() as usize).max(32);
            let lp450 = EvalBiquad::lowpass_butterworth(BREATH_LOWPASS_HZ, self.sample_rate);
            let tail_lo = (self.n - self.fade - self.w_100).saturating_sub(pad_lp);
            let tail_lp = zero_phase_biquad_2stage(&self.mono[tail_lo..self.n], lp450, pad_lp);
            let head_hi = (self.w_100 + pad_lp).min(self.n);
            let head_lp = zero_phase_biquad_2stage(&self.mono[0..head_hi], lp450, pad_lp);
            let t_off = (self.n - self.fade - self.w_100) - tail_lo;
            let pre_u = rms_slice(&tail_lp[t_off..t_off + self.w_100]);
            let pre_e = if t_off >= w_dip {
                rms_slice(&tail_lp[t_off + self.w_100 - w_dip..t_off + self.w_100])
            } else {
                pre_u
            };
            let post_u = rms_slice(&head_lp[0..self.w_100]);
            let m_xf = min_window_rms(
                &tail_lp,
                tail_lp.len() - scan_span,
                tail_lp.len(),
                w_dip,
                step,
            );
            (pre_u, pre_e, post_u, m_xf)
        } else {
            let pre_u = rms_slice(&self.mono[self.n - self.fade - self.w_100..self.n - self.fade]);
            let post_u = rms_slice(&self.mono[0..self.w_100]);
            let pre_e = if self.n >= self.fade + w_dip {
                rms_slice(&self.mono[self.n - self.fade - w_dip..self.n - self.fade])
            } else {
                pre_u
            };
            let m_xf = min_window_rms(&self.mono, self.n - scan_span, self.n, w_dip, step);
            (pre_u, pre_e, post_u, m_xf)
        };

        let ref_floor = pre_unxf_rms.min(pre_edge_rms).min(post_rms);
        let Some(min_xf) = min_xf_rms else {
            return (ref_floor, 0.0);
        };
        if self.is_breath_gap_seam && ref_floor < MIN_DIP_REF_RMS {
            return (ref_floor, 0.0);
        }

        let denom = min_xf.max(MIN_DIP_DENOM_RMS);
        let dip_vs_ref = (20.0 * (ref_floor / denom).log10()).max(0.0);
        if self.is_breath_gap_seam {
            return (ref_floor, dip_vs_ref);
        }

        let min_dip_vs_int = self
            .refs
            .iter()
            .filter(|&&r| r >= scan_span)
            .filter_map(|&r| min_window_rms(&self.mono, r - scan_span, r, w_dip, step))
            .map(|min_r_rms| (20.0 * (min_r_rms / denom).log10()).max(0.0))
            .fold(f64::MAX, f64::min);
        (ref_floor, dip_vs_ref.min(min_dip_vs_int))
    }

    fn measure_short_fade_highpass_dip(&self, w_25: usize, ref_floor: f64) -> f64 {
        if self.fade >= w_25 || self.is_breath_gap_seam {
            return 0.0;
        }
        let min_hp_win = (MIN_HP_WINDOW_SEC * self.sample_rate as f64).round() as usize;
        let w_hp = (self.fade / 2).max(min_hp_win).min(self.fade).max(2);
        let hp_step = (w_hp / 4).max(1);
        let pad_hp = ((FILTER_PAD_SEC * self.sample_rate as f64).round() as usize).max(32);
        let hp140 = EvalBiquad::highpass_butterworth(SHORT_FADE_HIGHPASS_HZ, self.sample_rate);

        let tail_ctx_lo = (self.n - self.fade - self.w_100).saturating_sub(pad_hp);
        let tail_hp = zero_phase_biquad_2stage(&self.mono[tail_ctx_lo..self.n], hp140, pad_hp);
        let head_ctx_hi = (self.w_100 + pad_hp).min(self.n);
        let head_hp = zero_phase_biquad_2stage(&self.mono[0..head_ctx_hi], hp140, pad_hp);

        let t_off = (self.n - self.fade - self.w_100) - tail_ctx_lo;
        let hp_pre_rms = rms_slice(&tail_hp[t_off..t_off + self.w_100]);
        let hp_post_rms = rms_slice(&head_hp[0..self.w_100]);
        let hp_ref_floor = hp_pre_rms.min(hp_post_rms);

        if hp_ref_floor < MIN_DIP_REF_RMS || hp_ref_floor < MIN_HP_TO_FULL_FLOOR_RATIO * ref_floor {
            return 0.0;
        }
        let Some(min_xf_hp) = min_window_rms(
            &tail_hp,
            tail_hp.len() - self.fade,
            tail_hp.len(),
            w_hp,
            hp_step,
        ) else {
            return 0.0;
        };

        let denom = min_xf_hp.max(MIN_DIP_DENOM_RMS);
        let hp_dip_ref = (20.0 * (hp_ref_floor / denom).log10()).max(0.0);
        let hp_dip_int = self
            .refs
            .iter()
            .filter(|&&r| r >= self.fade)
            .filter_map(|&r| {
                let r_lo = r.saturating_sub(self.fade + pad_hp);
                let r_hi = (r + pad_hp).min(self.n);
                let r_hp = zero_phase_biquad_2stage(&self.mono[r_lo..r_hi], hp140, pad_hp);
                min_window_rms(&r_hp, (r - self.fade) - r_lo, r - r_lo, w_hp, hp_step)
            })
            .map(|min_r_hp| (20.0 * (min_r_hp / denom).log10()).max(0.0))
            .fold(f64::MAX, f64::min);
        hp_dip_ref.min(hp_dip_int)
    }

    fn best_periodic_rms_jump_db(&self, interior_dip_db: f64) -> f64 {
        let mut best_rms = f64::MAX;
        for &r in &self.refs {
            let pre_diff = compare_rms_windows(
                self.channels,
                &self.mono,
                self.n - self.w_100,
                r - self.w_100,
                self.w_100,
            );
            let post_diff = compare_rms_windows(self.channels, &self.mono, 0, r, self.w_100);
            best_rms = best_rms.min(pre_diff.max(post_diff));
        }
        best_rms.max(interior_dip_db)
    }

    fn breath_gap_spectral_metrics(&self) -> (f64, f64) {
        let (unxf_voc, unxf_full_300) = self.unblended_breath_gap_distance();
        let paired_low = self.paired_low_band_distance();
        let (fade_splice_voc, fade_splice_full) = self.fade_interior_splice_distance();
        (
            unxf_voc.max(fade_splice_voc),
            unxf_full_300.max(paired_low).max(fade_splice_full),
        )
    }

    fn unblended_breath_gap_distance(&self) -> (f64, f64) {
        let pre_slice = self.tail_unblended();
        let head_slice = &self.mono[0..self.ctx];
        let (mut unxf_voc, mut unxf_full_300) = compare_spectral_slices_with_min(
            pre_slice,
            head_slice,
            self.sample_rate,
            self.n_fft,
            VOCAL_FULL_SPLIT_HZ,
        );

        if 2 * self.ctx <= self.n {
            let next_slice = &self.mono[self.ctx..2 * self.ctx];
            let pre_voc = band_rms_500_3400(pre_slice, self.sample_rate, self.n_fft);
            let head_voc = band_rms_500_3400(head_slice, self.sample_rate, self.n_fft);
            let next_voc = band_rms_500_3400(next_slice, self.sample_rate, self.n_fft);
            if pre_voc > POST_BREATH_VOCAL_MIN_RMS
                && head_voc < POST_BREATH_ONSET_GROWTH_RATIO * next_voc
            {
                let (v2, f2) = compare_spectral_slices_with_min(
                    pre_slice,
                    next_slice,
                    self.sample_rate,
                    self.n_fft,
                    VOCAL_FULL_SPLIT_HZ,
                );
                unxf_voc = unxf_voc.min(v2);
                unxf_full_300 = unxf_full_300.min(f2);
            }
        }
        (unxf_voc, unxf_full_300)
    }

    fn paired_low_band_distance(&self) -> f64 {
        // Check low-band continuity across periodic references so bass clashes are caught at breath gaps.
        let tail_u = self.tail_unblended();
        let shifts = [-self.shift_12ms, 0, self.shift_12ms];
        let mut paired_low = f64::MAX;

        for &r in &self.refs {
            let q_low = compare_spectral_range(
                &self.mono[0..self.ctx],
                &self.mono[r..r + self.ctx],
                self.sample_rate,
                self.n_fft,
                LOW_BAND_MIN_HZ,
                VOCAL_FULL_SPLIT_HZ,
                LOW_BAND_PROFILE_BINS,
            );
            let w_low = if self.half_w > 0 && r >= self.half_w && r + self.half_w <= self.n {
                compare_spectral_range(
                    &self.wrap_window,
                    &self.mono[r - self.half_w..r + self.half_w],
                    self.sample_rate,
                    self.n_fft_local,
                    LOW_BAND_MIN_HZ,
                    VOCAL_FULL_SPLIT_HZ,
                    LOW_BAND_PROFILE_BINS,
                )
            } else {
                0.0
            };
            let u_low = shifts
                .into_iter()
                .filter_map(|d| self.shifted_ref_tail_end(r, d))
                .map(|ref_end| {
                    compare_spectral_range(
                        tail_u,
                        &self.mono[ref_end - self.ctx..ref_end],
                        self.sample_rate,
                        self.n_fft,
                        LOW_BAND_MIN_HZ,
                        VOCAL_FULL_SPLIT_HZ,
                        LOW_BAND_PROFILE_BINS,
                    )
                })
                .reduce(f64::min)
                .unwrap_or(0.0);
            paired_low = paired_low.min(q_low.max(w_low).max(u_low));
        }

        if paired_low == f64::MAX {
            0.0
        } else {
            paired_low
        }
    }

    fn fade_interior_splice_distance(&self) -> (f64, f64) {
        // Scan inside the fade window to catch interior splices without penalizing clean breath gaps.
        if self.fade == 0 || self.n < self.n_fft_local {
            return (0.0, 0.0);
        }

        let p_pre = welch_power_spectrum(self.tail_unblended(), self.n_fft_local);
        let p_post = welch_power_spectrum(&self.mono[0..self.ctx], self.n_fft_local);
        let active_thresh =
            (FADE_SPLICE_ACTIVE_HI_RATIO * self.min_ref_hi_rms).max(FADE_SPLICE_ACTIVE_MIN_RMS);
        let blend_cfg = BlendBandConfig {
            sample_rate: self.sample_rate,
            n_fft: self.n_fft_local,
            full_f_min: VOCAL_FULL_SPLIT_HZ,
            f_top: self.f_top,
        };

        let step = (self.n_fft_local / 4).max(1);
        let end_pos = self.n - self.n_fft_local;
        let start_pos = (self.n - self.fade).min(end_pos);
        let mut positions: Vec<usize> = (start_pos..=end_pos).step_by(step).collect();
        if positions.last().copied() != Some(end_pos) {
            positions.push(end_pos);
        }

        let mut fade_splice_voc = 0.0f64;
        let mut fade_splice_full = 0.0f64;
        for pos in positions {
            let win_slice = &self.mono[pos..pos + self.n_fft_local];
            let hi_rms = band_rms_range(
                win_slice,
                self.sample_rate,
                self.n_fft_local,
                ACTIVE_VOCAL_MIN_HZ,
                self.f_top,
            );
            if hi_rms <= active_thresh {
                continue;
            }
            let p_w = welch_power_spectrum(win_slice, self.n_fft_local);
            let (blend_v, blend_f) = min_blend_spectral_dist(&p_w, &p_pre, &p_post, blend_cfg);
            let (ref_v, ref_f) = self.min_ref_barline_slice_distance(win_slice, self.n - pos);
            fade_splice_voc = fade_splice_voc.max(blend_v.min(ref_v));
            fade_splice_full = fade_splice_full.max(blend_f.min(ref_f));
        }
        (fade_splice_voc, fade_splice_full)
    }

    fn min_ref_barline_slice_distance(
        &self,
        win_slice: &[f64],
        offset_from_end: usize,
    ) -> (f64, f64) {
        let mut best_v = f64::MAX;
        let mut best_f = f64::MAX;
        for &r in &self.refs {
            if r + self.n_fft_local <= self.n {
                let (rv, rf) = compare_spectral_slices_with_min(
                    win_slice,
                    &self.mono[r..r + self.n_fft_local],
                    self.sample_rate,
                    self.n_fft_local,
                    VOCAL_FULL_SPLIT_HZ,
                );
                best_v = best_v.min(rv);
                best_f = best_f.min(rf);
            }
            if r >= offset_from_end && r - offset_from_end + self.n_fft_local <= self.n {
                let ref_slice =
                    &self.mono[r - offset_from_end..r - offset_from_end + self.n_fft_local];
                let (rv, rf) = compare_spectral_slices_with_min(
                    win_slice,
                    ref_slice,
                    self.sample_rate,
                    self.n_fft_local,
                    VOCAL_FULL_SPLIT_HZ,
                );
                best_v = best_v.min(rv);
                best_f = best_f.min(rf);
            }
        }
        (best_v, best_f)
    }

    fn barline_reference_spectral_metrics(&self, direct: DirectSeamMetrics) -> (f64, f64) {
        let (base_voc, base_full) = self.min_periodic_reference_distance(direct);
        if let Some((excess_voc, excess_full)) = self.high_contrast_barline_excess() {
            (base_voc.min(excess_voc), base_full.min(excess_full))
        } else {
            (base_voc, base_full)
        }
    }

    fn min_periodic_reference_distance(&self, direct: DirectSeamMetrics) -> (f64, f64) {
        let tail_u = self.tail_unblended();
        let shifts = [-self.shift_12ms, 0, self.shift_12ms];

        let mut min_q_voc = f64::MAX;
        let mut min_q_full = f64::MAX;
        let mut min_w_voc = f64::MAX;
        let mut min_w_full = f64::MAX;
        let mut min_u_voc = f64::MAX;
        let mut min_u_full = f64::MAX;

        for &r in &self.refs {
            let (q_voc, q_full) = compare_spectral_slices(
                &self.mono[0..self.ctx],
                &self.mono[r..r + self.ctx],
                self.sample_rate,
                self.n_fft,
            );
            min_q_voc = min_q_voc.min(q_voc);
            min_q_full = min_q_full.min(q_full);

            if self.half_w > 0 && r >= self.half_w && r + self.half_w <= self.n {
                let (w_voc, w_full) = compare_spectral_slices(
                    &self.wrap_window,
                    &self.mono[r - self.half_w..r + self.half_w],
                    self.sample_rate,
                    self.n_fft_local,
                );
                min_w_voc = min_w_voc.min(w_voc);
                min_w_full = min_w_full.min(w_full);
            }

            for d in shifts {
                if let Some(ref_end) = self.shifted_ref_tail_end(r, d) {
                    let (u_voc, u_full) = compare_spectral_slices(
                        tail_u,
                        &self.mono[ref_end - self.ctx..ref_end],
                        self.sample_rate,
                        self.n_fft,
                    );
                    min_u_voc = min_u_voc.min(u_voc);
                    min_u_full = min_u_full.min(u_full);
                }
            }
        }

        if min_w_voc == f64::MAX {
            min_w_voc = direct.vocal_shape_db;
            min_w_full = direct.full_shape_db;
        }
        if min_u_voc == f64::MAX {
            min_u_voc = direct.vocal_shape_db;
            min_u_full = direct.full_shape_db;
        }

        (
            min_q_voc.max(min_w_voc).max(min_u_voc),
            min_q_full.max(min_w_full).max(min_u_full),
        )
    }

    fn high_contrast_barline_excess(&self) -> Option<(f64, f64)> {
        let total_bars = self.n as f64 / self.bar_frames.max(1) as f64;
        if self.refs.len() < 2 || total_bars >= HIGH_CONTRAST_MAX_BARS {
            return None;
        }

        let (int_tvs, int_tfs) = self.active_internal_transition_distances();
        if int_tfs.len() != self.refs.len()
            || !int_tfs
                .iter()
                .all(|&tf| tf >= HIGH_CONTRAST_MIN_SPECTRAL_DB)
        {
            return None;
        }

        let max_int_tv = int_tvs.into_iter().fold(0.0f64, f64::max);
        let max_int_tf = int_tfs.into_iter().fold(0.0f64, f64::max);
        let (seam_tv, seam_tf) = compare_spectral_slices(
            self.tail_unblended(),
            &self.mono[0..self.ctx],
            self.sample_rate,
            self.n_fft,
        );
        let excess_voc = (seam_tv - max_int_tv).max(0.0);
        let excess_full = (seam_tf - max_int_tf).max(0.0);
        let (wrap_splice_v, wrap_splice_f) = self.wrap_blend_splice_excess();

        Some((
            excess_voc.max(wrap_splice_v),
            excess_full.max(wrap_splice_f),
        ))
    }

    fn active_internal_transition_distances(&self) -> (Vec<f64>, Vec<f64>) {
        let mut int_tvs = Vec::with_capacity(self.refs.len());
        let mut int_tfs = Vec::with_capacity(self.refs.len());

        for &r in &self.refs {
            let r_pre_end = if self.use_fade && r >= self.ctx + self.fade {
                r - self.fade
            } else {
                r
            };
            if r_pre_end < self.ctx || r + self.ctx > self.n {
                continue;
            }
            let pre_slice = &self.mono[r_pre_end - self.ctx..r_pre_end];
            let post_slice = &self.mono[r..r + self.ctx];
            let r_pre_rms = rms_slice(pre_slice);
            let r_post_rms = rms_slice(post_slice);
            let r_voc_rms = band_rms_500_3400(pre_slice, self.sample_rate, self.n_fft)
                .min(band_rms_500_3400(post_slice, self.sample_rate, self.n_fft));
            let voc_too_quiet = self.max_ref_voc_rms > MIN_REF_VOCAL_RMS
                && r_voc_rms < BREATH_DIRECT_VOCAL_RATIO * self.max_ref_voc_rms;

            if r_pre_rms < MIN_DIP_REF_RMS || r_post_rms < MIN_DIP_REF_RMS || voc_too_quiet {
                continue;
            }
            let (tv, tf) =
                compare_spectral_slices(pre_slice, post_slice, self.sample_rate, self.n_fft);
            int_tvs.push(tv);
            int_tfs.push(tf);
        }
        (int_tvs, int_tfs)
    }

    fn wrap_blend_splice_excess(&self) -> (f64, f64) {
        if self.wrap_window.len() < self.n_fft_local {
            return (0.0, 0.0);
        }
        let tail_u = self.tail_unblended();
        let pre_local = &tail_u[tail_u.len().saturating_sub(self.n_fft_local)..];
        let post_local = &self.mono[0..self.n_fft_local.min(self.n)];
        let p_pre = welch_power_spectrum(pre_local, self.n_fft_local);
        let p_post = welch_power_spectrum(post_local, self.n_fft_local);
        let p_w = welch_power_spectrum(&self.wrap_window, self.n_fft_local);
        let blend_cfg = BlendBandConfig {
            sample_rate: self.sample_rate,
            n_fft: self.n_fft_local,
            full_f_min: LOW_BAND_MIN_HZ,
            f_top: self.f_top,
        };
        let (best_v, best_f) = min_blend_spectral_dist(&p_w, &p_pre, &p_post, blend_cfg);

        let mut max_int_wrap_v = 0.0f64;
        let mut max_int_wrap_f = 0.0f64;
        for &r in &self.refs {
            let r_pre_end = if self.use_fade && r >= self.n_fft_local + self.fade {
                r - self.fade
            } else {
                r
            };
            if r_pre_end < self.n_fft_local || r < self.half_w || r + self.n_fft_local > self.n {
                continue;
            }
            let pr_pre = welch_power_spectrum(
                &self.mono[r_pre_end - self.n_fft_local..r_pre_end],
                self.n_fft_local,
            );
            let pr_post =
                welch_power_spectrum(&self.mono[r..r + self.n_fft_local], self.n_fft_local);
            let pr_w = welch_power_spectrum(
                &self.mono[r - self.half_w..r + self.half_w],
                self.n_fft_local,
            );
            let (r_bv, r_bf) = min_blend_spectral_dist(&pr_w, &pr_pre, &pr_post, blend_cfg);
            max_int_wrap_v = max_int_wrap_v.max(r_bv);
            max_int_wrap_f = max_int_wrap_f.max(r_bf);
        }

        (
            (best_v - max_int_wrap_v).max(0.0),
            (best_f - max_int_wrap_f).max(0.0),
        )
    }
}

fn rhythmic_downbeat_reference_metrics(query: RhythmicRefQuery<'_>) -> (f64, f64, f64) {
    if !query.bpm.is_finite() || query.bpm <= 0.0 {
        return (
            query.direct.rms_100_db,
            query.direct.vocal_shape_db,
            query.direct.full_shape_db,
        );
    }

    let rc = RhythmicRefContext::new(&query);
    let interior_dip_db = rc.crossfade_interior_dip_db(query.max_rms_jump_100ms_db);

    if rc.refs.is_empty() {
        return (
            query.direct.rms_100_db.max(interior_dip_db),
            query.direct.vocal_shape_db,
            query.direct.full_shape_db,
        );
    }

    let best_rms = rc.best_periodic_rms_jump_db(interior_dip_db);
    let (eff_voc, eff_full) = if rc.is_breath_gap_seam {
        rc.breath_gap_spectral_metrics()
    } else {
        rc.barline_reference_spectral_metrics(query.direct)
    };

    (best_rms, eff_voc, eff_full)
}

pub fn measure_spectral_distance(
    channels: &[Vec<f32>],
    sample_rate: u32,
) -> SpectralDistanceMetrics {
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
    let (vocal_shape_db, vocal_raw_db, vocal_cosine_dist) =
        compare_log_profiles(&vocal_pre, &vocal_post);

    let f_top = 16_000.0f64.min(0.45 * sample_rate as f64);
    let full_pre = log_band_profile(&pre_power, sample_rate, n_fft, 20.0, f_top, 24);
    let full_post = log_band_profile(&post_power, sample_rate, n_fft, 20.0, f_top, 24);
    let (full_shape_db, full_raw_db, full_cosine_dist) =
        compare_log_profiles(&full_pre, &full_post);

    SpectralDistanceMetrics {
        vocal_shape_db,
        vocal_raw_db,
        vocal_cosine_dist,
        full_shape_db,
        full_raw_db,
        full_cosine_dist,
    }
}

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
        accel_jump = accel_jump
            .max((d_wrap - d_pre).abs())
            .max((d_post - d_wrap).abs());

        for k in (n - w_25ms + 1)..n {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }
        for k in 1..w_25ms {
            internal_max_step = internal_max_step.max((ch[k] as f64 - ch[k - 1] as f64).abs());
        }

        let mean_all = ch.iter().map(|&x| x as f64).sum::<f64>() / n as f64;
        global_dc = global_dc.max(mean_all.abs());

        // Hann-weighted mean suppresses low-frequency sub-bass AC leakage while preserving DC steps.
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

pub fn measure_periodicity_alignment(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expected_bpm: Option<f64>,
    expected_beats_per_bar: Option<u32>,
) -> PeriodicityMetrics {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 {
        n as f64 / sample_rate as f64
    } else {
        0.0
    };
    if !is_valid_planar(channels, 64, sample_rate) {
        return PeriodicityMetrics {
            duration_sec: if duration_sec.is_finite() {
                duration_sec
            } else {
                0.0
            },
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
    let push_tau_range = |ranges: &mut Vec<(usize, usize)>, period_sec: f64, max_tau: usize| {
        let t_min = ((period_sec * 0.97) / hop_sec).floor().max(2.0) as usize;
        let t_max = ((period_sec * 1.03) / hop_sec)
            .ceil()
            .min((m_frames - 1) as f64) as usize;
        if t_min <= t_max && t_max <= max_tau {
            ranges.push((t_min, t_max));
        }
    };
    match valid_bpm {
        Some(bpm) => {
            let beat_sec = 60.0 / bpm;
            push_tau_range(&mut tau_ranges, beat_sec, m_frames - 1);
            let max_non_trivial = (m_frames * 3) / 4;
            if let Some(bpb) = expected_beats_per_bar
                && bpb > 1
            {
                let bar_sec = beat_sec * bpb as f64;
                push_tau_range(&mut tau_ranges, bar_sec, max_non_trivial);
                push_tau_range(&mut tau_ranges, 2.0 * bar_sec, max_non_trivial);
                let total_bars = duration_sec / bar_sec;
                if total_bars >= 5.5 && (total_bars - total_bars.round()).abs() * bpb as f64 <= 0.25
                {
                    push_tau_range(&mut tau_ranges, 4.0 * bar_sec, max_non_trivial);
                }
            } else {
                let total_beats = duration_sec / beat_sec;
                for mult in [2usize, 3, 4, 5, 6, 7, 8, 9, 11, 12] {
                    let bars = total_beats / mult as f64;
                    if mult != 2
                        && mult != 4
                        && (bars.round() < 2.0 || (bars - bars.round()).abs() * mult as f64 > 0.18)
                    {
                        continue;
                    }
                    push_tau_range(&mut tau_ranges, mult as f64 * beat_sec, max_non_trivial);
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
        if env_var <= 1e-12 || env.len() != m_frames || tau_ranges.is_empty() {
            return (0.0, 0.0);
        }
        let mut best_r = -1.0f64;
        let mut best_b = 0.0f64;
        for &(tau_min, tau_max) in &tau_ranges {
            for tau in tau_min..=tau_max {
                let r = circular_acf_at(env, env_var, tau);
                if r > best_r {
                    best_r = r;
                    best_b = 60.0 / (tau as f64 * hop_sec);
                }
            }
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

pub fn audit_rendered_loop_wav(
    channels: &[Vec<f32>],
    sample_rate: u32,
    expectation: &AuditExpectation,
) -> SeamAuditReport {
    let n = channels.first().map_or(0, Vec::len);
    let duration_sec = if sample_rate > 0 {
        n as f64 / sample_rate as f64
    } else {
        0.0
    };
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
        let safe_dur = if duration_sec.is_finite() {
            duration_sec
        } else {
            0.0
        };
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

    let sub_bass =
        measure_sub_bass_continuity(channels, sample_rate, expectation.fade_samples_hint);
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

    let valid_bpm = expectation
        .expected_bpm
        .filter(|b| b.is_finite() && *b > 0.0);
    let direct_metrics = DirectSeamMetrics {
        rms_100_db: rms_jump.jump_100ms_db,
        vocal_shape_db: spectral.vocal_shape_db,
        full_shape_db: spectral.full_shape_db,
    };
    let (eff_rms_100, eff_voc_shape, eff_full_shape) = if expectation.profile
        == AuditProfile::Rhythmic
        && let Some(bpm) = valid_bpm
    {
        rhythmic_downbeat_reference_metrics(RhythmicRefQuery {
            channels,
            sample_rate,
            bpm,
            beats_per_bar: expectation.expected_beats_per_bar,
            fade_samples_hint: expectation.fade_samples_hint,
            max_rms_jump_100ms_db: t.max_rms_jump_100ms_db,
            direct: direct_metrics,
        })
    } else {
        (
            direct_metrics.rms_100_db,
            direct_metrics.vocal_shape_db,
            direct_metrics.full_shape_db,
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
    if let (Some(err_beats), Some(max_beats)) =
        (periodicity.bar_phase_err_beats, t.max_bar_phase_err_beats)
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

pub fn audit_wav_file(
    path: &Path,
    expectation: &AuditExpectation,
) -> Result<SeamAuditReport, String> {
    let decoded = read_wav(path).map_err(|e| e.to_string())?;
    Ok(audit_rendered_loop_wav(
        &decoded.channels,
        decoded.sample_rate,
        expectation,
    ))
}
