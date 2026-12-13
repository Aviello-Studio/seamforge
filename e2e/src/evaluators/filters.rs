use std::f64::consts::TAU;

use rustfft::{FftPlanner, num_complex::Complex};

#[derive(Clone, Copy)]
pub(super) struct EvalBiquad {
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

    pub(super) fn highpass_butterworth(fc: f64, sr: u32) -> Self {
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

    pub(super) fn lowpass_butterworth(fc: f64, sr: u32) -> Self {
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

pub(super) fn fill_damped_c1_forward(dst: &mut [f64], tail: &[f64], sr: u32) {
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

pub(super) fn zero_phase_biquad_2stage(
    signal: &[f64],
    stage: EvalBiquad,
    pad_len: usize,
) -> Vec<f64> {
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

pub(super) fn zero_phase_bandpass_20_120(signal: &[f64], sr: u32, pad_len: usize) -> Vec<f64> {
    zero_phase_bandpass_20_120_opt(signal, sr, pad_len, true)
}

pub(super) fn zero_phase_bandpass_20_120_opt(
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

pub(super) fn min_window_rms(
    sig: &[f64],
    start: usize,
    end: usize,
    win: usize,
    step: usize,
) -> Option<f64> {
    let mut min_rms = f64::MAX;
    let mut pos = start;
    while pos + win <= end {
        min_rms = min_rms.min(rms_slice(&sig[pos..pos + win]));
        pos += step;
    }
    (min_rms < f64::MAX).then_some(min_rms)
}

pub(super) fn rms_slice(s: &[f64]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = s.iter().map(|&x| x * x).sum();
    (sum_sq / s.len() as f64).sqrt()
}

pub(super) fn rms_slice_f32(s: &[f32]) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = s.iter().map(|&x| (x as f64) * (x as f64)).sum();
    (sum_sq / s.len() as f64).sqrt()
}

pub(super) fn mono_mix(channels: &[Vec<f32>]) -> Vec<f64> {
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

pub(super) fn analytic_signal(real: &[f64]) -> Vec<Complex<f64>> {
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

pub(super) fn is_valid_planar(channels: &[Vec<f32>], min_len: usize, sample_rate: u32) -> bool {
    if channels.is_empty() || sample_rate == 0 {
        return false;
    }
    let n = channels[0].len();
    if n < min_len || channels.iter().any(|c| c.len() != n) {
        return false;
    }
    !channels.iter().any(|c| c.iter().any(|s| !s.is_finite()))
}
