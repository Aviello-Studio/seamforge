use std::f64::consts::{PI, TAU};

use rustfft::{FftPlanner, num_complex::Complex};

use super::filters::filtfilt_2stage;
use crate::dsp::biquad::Biquad;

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

#[derive(Default)]
pub(super) struct SeamBpScratch {
    pub(super) lp_buf: Vec<f64>,
    pub(super) lp_core: Vec<f64>,
    pub(super) ac_core: Vec<f64>,
    pub(super) rev_core: Vec<f64>,
    pub(super) left_pad: Vec<f64>,
    pub(super) right_pad: Vec<f64>,
    pub(super) hp_buf: Vec<f64>,
    pub(super) right_rev: Vec<f64>,
    pub(super) tail_filt: Vec<f64>,
    pub(super) head_filt: Vec<f64>,
    pub(super) hp_t: Vec<f64>,
    pub(super) hp_h: Vec<f64>,
}

pub(crate) struct SeamEvalScratch {
    pub(super) fft_planner: FftPlanner<f64>,
    pub(super) tail_ch: Vec<Vec<f64>>,
    pub(super) head_ch: Vec<Vec<f64>>,
    pub(super) sub_tail_mean: Vec<f64>,
    pub(super) sub_head_mean: Vec<f64>,
    pub(super) ext: Vec<f64>,
    pub(super) fft_buf: Vec<Complex<f64>>,
    pub(super) fft_scratch: Vec<Complex<f64>>,
    pub(super) bp_work: SeamBpScratch,
}

impl SeamEvalScratch {
    pub(crate) fn new() -> Self {
        Self {
            fft_planner: FftPlanner::new(),
            tail_ch: Vec::new(),
            head_ch: Vec::new(),
            sub_tail_mean: Vec::new(),
            sub_head_mean: Vec::new(),
            ext: Vec::new(),
            fft_buf: Vec::new(),
            fft_scratch: Vec::new(),
            bp_work: SeamBpScratch::default(),
        }
    }
}

pub(super) fn seam_bp_20_120_into(
    signal: &[f64],
    sr: f64,
    pad_len: usize,
    refine_edges: bool,
    work: &mut SeamBpScratch,
    out: &mut Vec<f64>,
) {
    out.clear();
    if signal.is_empty() {
        return;
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));

    work.lp_buf.clear();
    work.lp_buf.reserve(n + 2 * pad);
    let s0 = signal[0];
    for &sk in signal[1..=pad].iter().rev() {
        work.lp_buf.push(2.0 * s0 - sk);
    }
    work.lp_buf.extend_from_slice(signal);
    for k in 1..=pad {
        work.lp_buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    filtfilt_2stage(&mut work.lp_buf, || Biquad::lowpass(140.0, sr));

    let lp0_ref = &work.lp_buf[pad..pad + n];
    work.lp_core.clear();
    work.lp_core.extend_from_slice(lp0_ref);
    if refine_edges && sr >= 3000.0 && pad > 0 {
        let stride = ((sr as usize) / 1500).max(1);
        let skip_dec = ((0.005 * sr).round() as usize / stride).max(2);
        let w_len = ((0.090 * sr).round() as usize).min(n);
        if w_len > (skip_dec + 38) * stride {
            let blend_start = skip_dec * stride;
            if let Some(left_pred) = burg_edge_predict_seam(&lp0_ref[0..w_len], stride, skip_dec) {
                blend_edge_prediction(&mut work.lp_core, &left_pred, blend_start, false);
            }
            work.right_rev.clear();
            work.right_rev
                .extend(lp0_ref[n - w_len..n].iter().copied().rev());
            if let Some(right_pred) = burg_edge_predict_seam(&work.right_rev, stride, skip_dec) {
                blend_edge_prediction(&mut work.lp_core, &right_pred, blend_start, true);
            }
        }
    }

    let mean_lp = work.lp_core.iter().sum::<f64>() / n as f64;
    work.ac_core.clear();
    work.ac_core
        .extend(work.lp_core.iter().map(|&x| x - mean_lp));

    work.rev_core.clear();
    work.rev_core.extend(work.ac_core.iter().copied().rev());
    work.left_pad.resize(pad, 0.0);
    fill_damped_c1_seam(&mut work.left_pad, &work.rev_core, sr);
    work.left_pad.reverse();

    work.right_pad.resize(pad, 0.0);
    fill_damped_c1_seam(&mut work.right_pad, &work.ac_core, sr);

    work.hp_buf.clear();
    work.hp_buf.reserve(n + 2 * pad);
    work.hp_buf.extend_from_slice(&work.left_pad);
    work.hp_buf.extend_from_slice(&work.ac_core);
    work.hp_buf.extend_from_slice(&work.right_pad);

    filtfilt_2stage(&mut work.hp_buf, || Biquad::highpass(14.0, sr));
    out.extend_from_slice(&work.hp_buf[pad..pad + n]);
}

// Marple discrete analytic signal z[n] = x[n] + j*H{x}[n] (2x bins 1..N/2, zero bins N/2+1..N-1):
// instantaneous frequency omega_hat = arg(sum z[k+1]*conj(z[k])) propagates z_ref across the wrap
// to measure sub-bass phase cosine against the actual loop head, while accumulating the channel-mean
// 20-120 Hz bandpassed tail/head signals into `scratch.sub_tail_mean` / `scratch.sub_head_mean`.
pub(super) fn seam_analytic_wrap_coh_with_sub_mean(scratch: &mut SeamEvalScratch, sr: f64) -> f64 {
    let n_ch = scratch.tail_ch.len();
    if n_ch == 0 || n_ch != scratch.head_ch.len() {
        scratch.sub_tail_mean.clear();
        scratch.sub_head_mean.clear();
        return 1.0;
    }
    let t_len = scratch.tail_ch[0].len();
    let h_len = scratch.head_ch[0].len();
    let ctx_len = t_len.min(h_len);
    if ctx_len < 64 {
        scratch.sub_tail_mean.clear();
        scratch.sub_head_mean.clear();
        return 1.0;
    }

    scratch.sub_tail_mean.clear();
    scratch.sub_tail_mean.resize(t_len, 0.0);
    scratch.sub_head_mean.clear();
    scratch.sub_head_mean.resize(h_len, 0.0);
    let inv_ch = 1.0 / n_ch as f64;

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

    let fwd = scratch.fft_planner.plan_fft_forward(m_fft);
    let inv = scratch.fft_planner.plan_fft_inverse(m_fft);
    let scratch_len = fwd
        .get_inplace_scratch_len()
        .max(inv.get_inplace_scratch_len());
    if scratch.fft_scratch.len() < scratch_len {
        scratch
            .fft_scratch
            .resize(scratch_len, Complex::new(0.0, 0.0));
    }
    scratch.ext.resize(m_fft, 0.0);
    scratch.fft_buf.resize(m_fft, Complex::new(0.0, 0.0));

    let mut min_coh = 1.0f64;
    let scale = 1.0 / m_fft as f64;

    for ci in 0..n_ch {
        let mut tail_filt = std::mem::take(&mut scratch.bp_work.tail_filt);
        let mut head_filt = std::mem::take(&mut scratch.bp_work.head_filt);
        seam_bp_20_120_into(
            &scratch.tail_ch[ci],
            sr,
            pad_len,
            true,
            &mut scratch.bp_work,
            &mut tail_filt,
        );
        seam_bp_20_120_into(
            &scratch.head_ch[ci],
            sr,
            pad_len,
            true,
            &mut scratch.bp_work,
            &mut head_filt,
        );

        for (dst, &v) in scratch.sub_tail_mean.iter_mut().zip(tail_filt.iter()) {
            *dst += v * inv_ch;
        }
        for (dst, &v) in scratch.sub_head_mean.iter_mut().zip(head_filt.iter()) {
            *dst += v * inv_ch;
        }

        scratch.ext[..half_fft - copy_left].fill(0.0);
        scratch.ext[half_fft - copy_left..half_fft]
            .copy_from_slice(&tail_filt[tail_filt.len() - copy_left..]);
        fill_damped_c1_seam(&mut scratch.ext[half_fft..m_fft], &tail_filt, sr);

        for (dst, &v) in scratch.fft_buf.iter_mut().zip(scratch.ext.iter()) {
            *dst = Complex::new(v, 0.0);
        }
        fwd.process_with_scratch(
            &mut scratch.fft_buf,
            &mut scratch.fft_scratch[..scratch_len],
        );
        for b in &mut scratch.fft_buf[1..half_fft] {
            *b *= 2.0;
        }
        for b in &mut scratch.fft_buf[(half_fft + 1)..m_fft] {
            *b = Complex::new(0.0, 0.0);
        }
        inv.process_with_scratch(
            &mut scratch.fft_buf,
            &mut scratch.fft_scratch[..scratch_len],
        );
        for b in &mut scratch.fft_buf {
            *b *= scale;
        }

        let c_loc = half_fft;
        let mut phase_acc = Complex::new(0.0, 0.0);
        for k in (c_loc - m_omega)..(c_loc - 1) {
            phase_acc += scratch.fft_buf[k + 1] * scratch.fft_buf[k].conj();
        }
        let omega_hat = phase_acc.im.atan2(phase_acc.re);
        let z_ref = scratch.fft_buf[c_loc - 1];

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

        scratch.bp_work.tail_filt = tail_filt;
        scratch.bp_work.head_filt = head_filt;
    }
    min_coh
}
