use std::f64::consts::{PI, TAU};

const MAX_BURG_ORDER: usize = 16;

#[derive(Default)]
pub(super) struct BurgScratch {
    train: Vec<f64>,
    ef: Vec<f64>,
    eb: Vec<f64>,
    hist: Vec<f64>,
    knots: Vec<f64>,
    pub(super) out: Vec<f64>,
}

pub(super) fn blend_edge_prediction(
    dst: &mut [f64],
    pred: &[f64],
    blend_start: usize,
    from_end: bool,
) {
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

pub(super) fn fill_damped_c1_seam(out: &mut [f64], src: &[f64], sr: f64) {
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
pub(super) fn burg_edge_predict_seam(
    lp_edge: &[f64],
    stride: usize,
    skip_dec: usize,
    scratch: &mut BurgScratch,
) -> bool {
    if stride == 0 || skip_dec == 0 || lp_edge.is_empty() {
        return false;
    }
    let dec_total = (lp_edge.len() - 1) / stride + 1;
    if dec_total <= skip_dec + 32 || dec_total <= skip_dec + 6 {
        return false;
    }

    scratch.train.clear();
    scratch
        .train
        .extend((skip_dec..dec_total).rev().map(|k| lp_edge[k * stride]));
    let m_tr = scratch.train.len();
    let mean_tr = scratch.train.iter().sum::<f64>() / m_tr as f64;
    for v in &mut scratch.train {
        *v -= mean_tr;
    }

    let order = MAX_BURG_ORDER.min(m_tr / 4);
    if order < 2 {
        return false;
    }

    scratch.ef.clear();
    scratch.ef.extend_from_slice(&scratch.train);
    scratch.eb.clear();
    scratch.eb.extend_from_slice(&scratch.train);

    let mut a = [0.0f64; MAX_BURG_ORDER + 1];
    let mut a_next = [0.0f64; MAX_BURG_ORDER + 1];
    a[0] = 1.0;

    for m in 1..=order {
        let mut num = 0.0f64;
        let mut den = 0.0f64;
        for t in m..m_tr {
            num += scratch.ef[t] * scratch.eb[t - 1];
            den += scratch.ef[t] * scratch.ef[t] + scratch.eb[t - 1] * scratch.eb[t - 1];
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
            let fn_v = scratch.ef[t] + k * scratch.eb[t - 1];
            let bn_v = scratch.eb[t - 1] + k * scratch.ef[t];
            scratch.ef[t] = fn_v;
            scratch.eb[t] = bn_v;
        }
    }

    let need = skip_dec + 1;
    scratch.hist.clear();
    scratch.hist.reserve(m_tr + need);
    scratch.hist.extend_from_slice(&scratch.train);
    for _ in 0..need {
        let cur = scratch.hist.len();
        let mut pred = 0.0f64;
        for (j, &aj) in a.iter().enumerate().take(order + 1).skip(1) {
            pred -= aj * scratch.hist[cur - j];
        }
        scratch.hist.push(pred);
    }

    scratch.knots.clear();
    scratch.knots.reserve(skip_dec + 8);
    for idx in (0..need).rev() {
        scratch.knots.push(scratch.hist[m_tr + idx] + mean_tr);
    }
    for k in 0..=6 {
        scratch.knots.push(lp_edge[(skip_dec + k) * stride]);
    }

    let out_len = (skip_dec + 4) * stride + 1;
    scratch.out.clear();
    scratch.out.reserve(out_len);
    for t in 0..out_len {
        let g = t / stride;
        let u = (t % stride) as f64 / stride as f64;
        let p0 = scratch.knots[g];
        let p1 = scratch.knots[g + 1];
        let p2 = scratch.knots[g + 2];
        let p3 = scratch.knots[g + 3];
        let u2 = u * u;
        let u3 = u2 * u;
        let v = 0.5
            * ((2.0 * p1)
                + (-p0 + p2) * u
                + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * u2
                + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * u3);
        scratch.out.push(v);
    }
    true
}
