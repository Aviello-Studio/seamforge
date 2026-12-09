use std::f64::consts::{PI, TAU};

use rustfft::{FftPlanner, num_complex::Complex};

use crate::dsp::biquad::Biquad;

pub(super) const DUAL_BAND_CROSSOVER_HZ: f64 = 150.0;
pub(super) const SUB_BASS_LOW_HZ: f64 = 20.0;
pub(super) const SUB_BASS_HIGH_HZ: f64 = 120.0;

#[inline]
pub(super) fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

fn preroll_bounds(
    ch_len: usize,
    sr: f64,
    slice_start: usize,
    len: usize,
) -> Option<(usize, usize, usize, usize)> {
    if len == 0 || ch_len == 0 || slice_start >= ch_len {
        return None;
    }
    let usable = len.min(ch_len - slice_start);
    let pad = ((0.035 * sr).round() as usize).max(32);
    let run_start = slice_start.saturating_sub(pad);
    let run_end = (slice_start + usable + pad).min(ch_len);
    if run_end <= run_start {
        return None;
    }
    Some((run_start, run_end, slice_start - run_start, usable))
}

pub(super) fn filtfilt_2stage(buf: &mut [f64], make_filter: impl Fn() -> Biquad) {
    for _ in 0..2 {
        let mut f1 = make_filter();
        let mut f2 = make_filter();
        for x in buf.iter_mut() {
            *x = f2.process(f1.process(*x));
        }
        buf.reverse();
    }
}

fn blend_edge_prediction(dst: &mut [f64], pred: &[f64], blend_start: usize, from_end: bool) {
    let n = dst.len();
    let m_fit = pred.len().min(n / 3);
    let blend_span = m_fit.saturating_sub(blend_start).max(1);
    for (t, &pred_v) in pred.iter().take(m_fit).enumerate() {
        let idx = if from_end { n - 1 - t } else { t };
        if t < blend_start {
            dst[idx] = pred_v;
        } else {
            let u = (t - blend_start) as f64 / blend_span as f64;
            let beta = 0.5 * (1.0 - (PI * u).cos());
            dst[idx] = (1.0 - beta) * pred_v + beta * dst[idx];
        }
    }
}

// Zero-phase LR4 low-pass via forward-backward 2nd-order Butterworth with pre/post-roll
// so `high = x - low` preserves phase coherence across the crossover.
pub(super) fn extract_low_band_with_preroll(
    ch: &[f32],
    sr: f64,
    slice_start: usize,
    len: usize,
    cutoff_hz: f64,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    let Some((run_start, run_end, pre, usable)) = preroll_bounds(ch.len(), sr, slice_start, len)
    else {
        return out;
    };
    let total = run_end - run_start;

    let mut buf = vec![0.0f64; total];
    let mut lp_fwd = Biquad::lowpass(cutoff_hz, sr);
    let init_s = sanitize_f32(ch[run_start]) as f64;
    for _ in 0..64 {
        let _ = lp_fwd.process(init_s);
    }
    for i in 0..total {
        buf[i] = lp_fwd.process(sanitize_f32(ch[run_start + i]) as f64);
    }

    let mut lp_bwd = Biquad::lowpass(cutoff_hz, sr);
    let tail_s = buf[total - 1];
    for _ in 0..64 {
        let _ = lp_bwd.process(tail_s);
    }
    for sample in buf.iter_mut().rev() {
        *sample = lp_bwd.process(*sample);
    }

    for i in 0..usable {
        out[i] = buf[pre + i] as f32;
    }
    out
}

// Zero-phase forward-backward bandpass over [low_hz, high_hz] with pre/post-roll padding.
pub(super) fn extract_sub_band_with_preroll(
    ch: &[f32],
    sr: f64,
    slice_start: usize,
    len: usize,
    low_hz: f64,
    high_hz: f64,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    let Some((run_start, run_end, pre, usable)) = preroll_bounds(ch.len(), sr, slice_start, len)
    else {
        return out;
    };
    let total = run_end - run_start;

    let mut hp_fwd = Biquad::highpass(low_hz, sr);
    let mut lp_fwd = Biquad::lowpass(high_hz, sr);
    let mut buf = vec![0.0f64; total];
    for i in 0..total {
        let y0 = hp_fwd.process(sanitize_f32(ch[run_start + i]) as f64);
        buf[i] = lp_fwd.process(y0);
    }

    let mut hp_bwd = Biquad::highpass(low_hz, sr);
    let mut lp_bwd = Biquad::lowpass(high_hz, sr);
    for sample in buf.iter_mut().rev() {
        let y0 = hp_bwd.process(*sample);
        *sample = lp_bwd.process(y0);
    }

    for i in 0..usable {
        out[i] = buf[pre + i] as f32;
    }
    out
}

pub(super) fn extract_sub_band_channels(
    channels: &[Vec<f32>],
    sr: f64,
    lo: usize,
    hi: usize,
) -> Vec<Vec<f32>> {
    let len = hi.saturating_sub(lo);
    channels
        .iter()
        .map(|ch| extract_sub_band_with_preroll(ch, sr, lo, len, SUB_BASS_LOW_HZ, SUB_BASS_HIGH_HZ))
        .collect()
}

fn estimate_local_omega_seam(signal: &[f64], sr: f64) -> f64 {
    if signal.len() < 4 || sr <= 0.0 {
        return TAU * 60.0 / sr.max(1.0);
    }
    let m = ((0.050 * sr).round() as usize).clamp(4, signal.len());
    let s = &signal[signal.len() - m..];
    let mut sum_x2 = 0.0f64;
    let mut sum_dx2 = 0.0f64;
    for k in 1..s.len() {
        sum_x2 += s[k] * s[k];
        let dx = s[k] - s[k - 1];
        sum_dx2 += dx * dx;
    }
    let w_min = TAU * 14.0 / sr;
    let w_max = TAU * 125.0 / sr;
    if sum_x2 > 1e-12 {
        (sum_dx2 / sum_x2).sqrt().clamp(w_min, w_max)
    } else {
        TAU * 60.0 / sr
    }
}

fn fill_damped_c1_seam(out: &mut [f64], src: &[f64], sr: f64) {
    if out.is_empty() || src.len() < 2 {
        out.fill(0.0);
        return;
    }
    let w = estimate_local_omega_seam(src, sr);
    let v = src[src.len() - 1];
    let d = src[src.len() - 1] - src[src.len() - 2];
    let tau = (0.150 * sr).max(16.0);
    let len = out.len();
    for (idx, slot) in out.iter_mut().enumerate() {
        let k = (idx + 1) as f64;
        let taper = (-k / tau).exp() * (1.0 - (idx as f64 / len as f64));
        *slot = (v * (w * k).cos() + (d / w) * (w * k).sin()) * taper;
    }
}

// Burg maximum-entropy AR(p) edge predictor (p <= 16) on reverse-time decimated low-pass samples:
// reflection coefficients k_m = -2*<ef, eb>/(||ef||^2 + ||eb||^2) clamped to |k_m| <= 0.985 keep
// all poles strictly inside the unit circle before Catmull-Rom upsampling across the transient edge.
fn burg_edge_predict_seam(lp_edge: &[f64], stride: usize, skip_dec: usize) -> Option<Vec<f64>> {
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
    for v in &mut train {
        *v -= mean_tr;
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

pub(super) fn seam_bp_20_120(
    signal: &[f64],
    sr: f64,
    pad_len: usize,
    refine_edges: bool,
) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));

    let mut lp_buf = Vec::with_capacity(n + 2 * pad);
    let s0 = signal[0];
    for &sk in signal[1..=pad].iter().rev() {
        lp_buf.push(2.0 * s0 - sk);
    }
    lp_buf.extend_from_slice(signal);
    for k in 1..=pad {
        lp_buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    filtfilt_2stage(&mut lp_buf, || Biquad::lowpass(140.0, sr));

    let mut lp_core = lp_buf[pad..pad + n].to_vec();
    let lp0_ref = &lp_buf[pad..pad + n];
    if refine_edges && sr >= 3000.0 && pad > 0 {
        let stride = ((sr as usize) / 1500).max(1);
        let skip_dec = ((0.005 * sr).round() as usize / stride).max(2);
        let w_len = ((0.090 * sr).round() as usize).min(n);
        if w_len > (skip_dec + 38) * stride {
            let blend_start = skip_dec * stride;
            if let Some(left_pred) = burg_edge_predict_seam(&lp0_ref[0..w_len], stride, skip_dec) {
                blend_edge_prediction(&mut lp_core, &left_pred, blend_start, false);
            }
            let right_rev: Vec<f64> = lp0_ref[n - w_len..n].iter().copied().rev().collect();
            if let Some(right_pred) = burg_edge_predict_seam(&right_rev, stride, skip_dec) {
                blend_edge_prediction(&mut lp_core, &right_pred, blend_start, true);
            }
        }
    }

    let mean_lp = lp_core.iter().sum::<f64>() / n as f64;
    let ac_core: Vec<f64> = lp_core.iter().map(|&x| x - mean_lp).collect();

    let mut rev_core = ac_core.clone();
    rev_core.reverse();
    let mut left_pad = vec![0.0f64; pad];
    fill_damped_c1_seam(&mut left_pad, &rev_core, sr);
    left_pad.reverse();

    let mut right_pad = vec![0.0f64; pad];
    fill_damped_c1_seam(&mut right_pad, &ac_core, sr);

    let mut hp_buf = Vec::with_capacity(n + 2 * pad);
    hp_buf.extend_from_slice(&left_pad);
    hp_buf.extend_from_slice(&ac_core);
    hp_buf.extend_from_slice(&right_pad);

    filtfilt_2stage(&mut hp_buf, || Biquad::highpass(14.0, sr));
    hp_buf[pad..pad + n].to_vec()
}

// Marple discrete analytic signal z[n] = x[n] + j*H{x}[n] (2x bins 1..N/2, zero bins N/2+1..N-1):
// instantaneous frequency omega_hat = arg(sum z[k+1]*conj(z[k])) propagates z_ref across the wrap
// to measure sub-bass phase cosine against the actual loop head.
pub(super) fn seam_analytic_wrap_coh(
    tail_channels: &[Vec<f64>],
    head_channels: &[Vec<f64>],
    sr: f64,
    planner: &mut FftPlanner<f64>,
) -> f64 {
    if tail_channels.is_empty() || tail_channels.len() != head_channels.len() {
        return 1.0;
    }
    let ctx_len = tail_channels[0].len().min(head_channels[0].len());
    if ctx_len < 64 {
        return 1.0;
    }
    let pad_len = (0.25 * sr).round() as usize;
    let target_fft = ((0.20 * sr).round() as usize).next_power_of_two();
    let m_fft = target_fft
        .clamp(4096, 131_072)
        .min((2 * ctx_len).next_power_of_two())
        .max(256);
    let half_fft = m_fft / 2;
    let copy_left = half_fft.min(ctx_len);
    let max_omega = copy_left.saturating_sub(1).max(1);
    let m_omega = ((0.006 * sr).round() as usize).clamp(16usize.min(max_omega), max_omega);
    let m_eval = ((0.004 * sr).round() as usize).clamp(16usize.min(ctx_len), ctx_len);

    let fwd = planner.plan_fft_forward(m_fft);
    let inv = planner.plan_fft_inverse(m_fft);
    let mut min_coh = 1.0f64;

    for (tail_raw, head_raw) in tail_channels.iter().zip(head_channels.iter()) {
        let tail_filt = seam_bp_20_120(tail_raw, sr, pad_len, true);
        let head_filt = seam_bp_20_120(head_raw, sr, pad_len, true);

        let mut ext = vec![0.0f64; m_fft];
        ext[half_fft - copy_left..half_fft]
            .copy_from_slice(&tail_filt[tail_filt.len() - copy_left..]);
        fill_damped_c1_seam(&mut ext[half_fft..], &tail_filt, sr);

        let mut buf: Vec<Complex<f64>> = ext.iter().map(|&v| Complex::new(v, 0.0)).collect();
        fwd.process(&mut buf);
        for b in &mut buf[1..half_fft] {
            *b *= 2.0;
        }
        for b in &mut buf[(half_fft + 1)..m_fft] {
            *b = Complex::new(0.0, 0.0);
        }
        inv.process(&mut buf);
        let scale = 1.0 / m_fft as f64;
        for b in &mut buf {
            *b *= scale;
        }

        let c_loc = half_fft;
        let mut phase_acc = Complex::new(0.0, 0.0);
        for k in (c_loc - m_omega)..(c_loc - 1) {
            phase_acc += buf[k + 1] * buf[k].conj();
        }
        let omega_hat = phase_acc.im.atan2(phase_acc.re);
        let z_ref = buf[c_loc - 1];

        let mut num = 0.0f64;
        let mut den_a = 0.0f64;
        let mut den_p = 0.0f64;
        for (k, &act) in head_filt.iter().take(m_eval).enumerate() {
            let ang = omega_hat * (k + 1) as f64;
            let pred = (z_ref * Complex::new(ang.cos(), ang.sin())).re;
            num += act * pred;
            den_a += act * act;
            den_p += pred * pred;
        }
        let denom = (den_a * den_p).sqrt();
        let rho = if denom > 1e-12 {
            (num / denom).clamp(-1.0, 1.0)
        } else {
            1.0
        };
        min_coh = min_coh.min(rho);
    }
    min_coh
}
