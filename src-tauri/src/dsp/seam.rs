use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI};

use rustfft::{num_complex::Complex, FftPlanner};

use crate::audio_io::AudioData;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{ExtractedFeatures, NUM_MELS};
use crate::dsp::{
    AnalysisRegime, CandidateDiagnostics, CrossfadeCurve, RenderedLoop, SeamMetrics,
    SeamPreviewData,
};
use crate::error::AppError;

const SEAM_PREVIEW_POINTS: usize = 240;
const DUAL_BAND_CROSSOVER_HZ: f64 = 150.0;

pub(crate) struct EvaluatedCandidate {
    pub start: f64,
    pub end: f64,
    pub loop_duration: f64,
    pub confidence: u8,
    pub raw_score: f64,
    pub crossfade_ms: f64,
    pub curve: CrossfadeCurve,
    pub bars: Option<u32>,
    pub diagnostics: CandidateDiagnostics,
    pub seam_metrics: SeamMetrics,
    pub bar_phase: u32,
}

#[derive(Debug, Clone, Copy)]
struct Biquad2 {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad2 {
    fn passthrough() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn lowpass(fc: f64, sr: f64) -> Self {
        let max_hz = 0.45 * sr;
        if !sr.is_finite() || !fc.is_finite() || sr <= 0.0 || max_hz < 1.0 {
            return Self::passthrough();
        }
        let fc_c = fc.clamp(10.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_c / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * (FRAC_PI_4.sin());
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 - cos_w0) * 0.5 / a0,
            b1: (1.0 - cos_w0) / a0,
            b2: (1.0 - cos_w0) * 0.5 / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn highpass(fc: f64, sr: f64) -> Self {
        let max_hz = 0.45 * sr;
        if !sr.is_finite() || !fc.is_finite() || sr <= 0.0 || max_hz < 1.0 {
            return Self::passthrough();
        }
        let fc_c = fc.clamp(5.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_c / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * (FRAC_PI_4.sin());
        let a0 = 1.0 + alpha;
        Self {
            b0: (1.0 + cos_w0) * 0.5 / a0,
            b1: -(1.0 + cos_w0) / a0,
            b2: (1.0 + cos_w0) * 0.5 / a0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[inline]
fn sanitize_f32(v: f32) -> f32 {
    if v.is_finite() { v } else { 0.0 }
}

/// Extracts zero-phase LR4 (forward-backward 2nd-order Butterworth) low-pass signal at `cutoff_hz`
/// over `ch[slice_start..slice_start + len]` with pre/post-roll padding so phase shift is identically
/// zero and `high = x - low` has negligible sub-bass phase-leakage.
fn extract_low_band_with_preroll(
    ch: &[f32],
    sr: f64,
    slice_start: usize,
    len: usize,
    cutoff_hz: f64,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    if len == 0 || ch.is_empty() || slice_start >= ch.len() {
        return out;
    }
    let usable = len.min(ch.len() - slice_start);
    let pad = ((0.035 * sr).round() as usize).max(32);
    let run_start = slice_start.saturating_sub(pad);
    let run_end = (slice_start + usable + pad).min(ch.len());
    let pre = slice_start - run_start;
    let total = run_end - run_start;
    if total == 0 {
        return out;
    }

    let mut fwd = vec![0.0f64; total];
    let mut lp_fwd = Biquad2::lowpass(cutoff_hz, sr);
    let init_s = sanitize_f32(ch[run_start]) as f64;
    for _ in 0..64 {
        let _ = lp_fwd.process(init_s);
    }
    for i in 0..total {
        fwd[i] = lp_fwd.process(sanitize_f32(ch[run_start + i]) as f64);
    }

    let mut lp_bwd = Biquad2::lowpass(cutoff_hz, sr);
    let tail_s = fwd[total - 1];
    for _ in 0..64 {
        let _ = lp_bwd.process(tail_s);
    }
    let mut bwd = vec![0.0f64; total];
    for i in (0..total).rev() {
        bwd[i] = lp_bwd.process(fwd[i]);
    }

    for i in 0..usable {
        out[i] = bwd[pre + i] as f32;
    }
    out
}

/// Extracts zero-phase 20..cutoff_hz band-limited signal for sub-bass alignment and telemetry.
fn extract_sub_band_with_preroll(
    ch: &[f32],
    sr: f64,
    slice_start: usize,
    len: usize,
    low_hz: f64,
    high_hz: f64,
) -> Vec<f32> {
    let mut out = vec![0.0f32; len];
    if len == 0 || ch.is_empty() || slice_start >= ch.len() {
        return out;
    }
    let usable = len.min(ch.len() - slice_start);
    let pad = ((0.035 * sr).round() as usize).max(32);
    let run_start = slice_start.saturating_sub(pad);
    let run_end = (slice_start + usable + pad).min(ch.len());
    let pre = slice_start - run_start;
    let total = run_end - run_start;
    if total == 0 {
        return out;
    }

    let mut hp_fwd = Biquad2::highpass(low_hz, sr);
    let mut lp_fwd = Biquad2::lowpass(high_hz, sr);
    let mut fwd = vec![0.0f64; total];
    for i in 0..total {
        let y0 = hp_fwd.process(sanitize_f32(ch[run_start + i]) as f64);
        fwd[i] = lp_fwd.process(y0);
    }

    let mut hp_bwd = Biquad2::highpass(low_hz, sr);
    let mut lp_bwd = Biquad2::lowpass(high_hz, sr);
    let mut bwd = vec![0.0f64; total];
    for i in (0..total).rev() {
        let y0 = hp_bwd.process(fwd[i]);
        bwd[i] = lp_bwd.process(y0);
    }

    for i in 0..usable {
        out[i] = bwd[pre + i] as f32;
    }
    out
}

fn estimate_local_omega_seam(signal: &[f64], sr: f64) -> f64 {
    if signal.len() < 4 || sr <= 0.0 {
        return std::f64::consts::TAU * 60.0 / sr.max(1.0);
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
    let w_min = std::f64::consts::TAU * 14.0 / sr;
    let w_max = std::f64::consts::TAU * 125.0 / sr;
    if sum_x2 > 1e-12 {
        (sum_dx2 / sum_x2).sqrt().clamp(w_min, w_max)
    } else {
        std::f64::consts::TAU * 60.0 / sr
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

fn seam_bp_20_120(signal: &[f64], sr: f64, pad_len: usize, refine_edges: bool) -> Vec<f64> {
    if signal.is_empty() {
        return Vec::new();
    }
    let n = signal.len();
    let pad = pad_len.min(n.saturating_sub(1));

    let mut lp_buf = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        lp_buf.push(2.0 * signal[0] - signal[k]);
    }
    lp_buf.extend_from_slice(signal);
    for k in 1..=pad {
        lp_buf.push(2.0 * signal[n - 1] - signal[n - 1 - k]);
    }
    for _ in 0..2 {
        let mut lp = Biquad2::lowpass(140.0, sr);
        for x in &mut lp_buf {
            *x = lp.process(*x);
        }
    }
    lp_buf.reverse();
    for _ in 0..2 {
        let mut lp = Biquad2::lowpass(140.0, sr);
        for x in &mut lp_buf {
            *x = lp.process(*x);
        }
    }
    lp_buf.reverse();

    let mut lp_core = lp_buf[pad..pad + n].to_vec();
    let lp0_ref = &lp_buf[pad..pad + n];
    if refine_edges && sr >= 3000.0 && pad > 0 {
        let stride = ((sr as usize) / 1500).max(1);
        let skip_dec = ((0.005 * sr).round() as usize / stride).max(2);
        let w_len = ((0.090 * sr).round() as usize).min(n);
        if w_len > (skip_dec + 38) * stride {
            let blend_start = skip_dec * stride;
            if let Some(left_pred) = burg_edge_predict_seam(&lp0_ref[0..w_len], stride, skip_dec) {
                let m_fit = left_pred.len().min(n / 3);
                let blend_span = m_fit.saturating_sub(blend_start).max(1);
                for (t, &pred_v) in left_pred.iter().take(m_fit).enumerate() {
                    if t < blend_start {
                        lp_core[t] = pred_v;
                    } else {
                        let u = (t - blend_start) as f64 / blend_span as f64;
                        let beta = 0.5 * (1.0 - (PI * u).cos());
                        lp_core[t] = (1.0 - beta) * pred_v + beta * lp_core[t];
                    }
                }
            }
            let right_rev: Vec<f64> = lp0_ref[n - w_len..n].iter().copied().rev().collect();
            if let Some(right_pred) = burg_edge_predict_seam(&right_rev, stride, skip_dec) {
                let m_fit = right_pred.len().min(n / 3);
                let blend_span = m_fit.saturating_sub(blend_start).max(1);
                for (t, &pred_v) in right_pred.iter().take(m_fit).enumerate() {
                    let idx = n - 1 - t;
                    if t < blend_start {
                        lp_core[idx] = pred_v;
                    } else {
                        let u = (t - blend_start) as f64 / blend_span as f64;
                        let beta = 0.5 * (1.0 - (PI * u).cos());
                        lp_core[idx] = (1.0 - beta) * pred_v + beta * lp_core[idx];
                    }
                }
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

    for _ in 0..2 {
        let mut hp = Biquad2::highpass(14.0, sr);
        for x in &mut hp_buf {
            *x = hp.process(*x);
        }
    }
    hp_buf.reverse();
    for _ in 0..2 {
        let mut hp = Biquad2::highpass(14.0, sr);
        for x in &mut hp_buf {
            *x = hp.process(*x);
        }
    }
    hp_buf.reverse();
    hp_buf[pad..pad + n].to_vec()
}

fn seam_analytic_wrap_coh(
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
        for k in 1..half_fft {
            buf[k] *= 2.0;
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

#[inline]
pub fn crossfade_weights(t: f64, curve: CrossfadeCurve) -> (f64, f64) {
    let t = t.clamp(0.0, 1.0);
    match curve {
        CrossfadeCurve::ConstantGain => {
            let fade_in = 0.5 - 0.5 * (t * PI).cos();
            let fade_out = 1.0 - fade_in;
            (fade_out, fade_in)
        }
        CrossfadeCurve::EqualPower => {
            let fade_in = (t * FRAC_PI_2).sin();
            let fade_out = (t * FRAC_PI_2).cos();
            (fade_out, fade_in)
        }
    }
}

fn resolve_loop_bounds(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
) -> Result<(usize, usize, usize), AppError> {
    if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
        return Err(AppError::NoAudioLoaded);
    }
    if !start_sec.is_finite() || !end_sec.is_finite() || !crossfade_ms.is_finite() {
        return Err(AppError::InvalidRange(
            "Параметры петли должны быть конечными числами".to_string(),
        ));
    }

    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let max_dur = total_frames as f64 / sr;

    let start_clamped = start_sec.clamp(0.0, max_dur);
    let end_clamped = end_sec.clamp(0.0, max_dur);
    let start_idx = ((start_clamped * sr).round() as usize).min(total_frames);
    let end_idx = ((end_clamped * sr).round() as usize).min(total_frames);

    if end_idx <= start_idx + 1 {
        return Err(AppError::InvalidRange(
            "Выбранный фрагмент слишком короткий для петли".to_string(),
        ));
    }

    let region_len = end_idx - start_idx;
    let requested_fade = ((crossfade_ms.max(0.0) / 1000.0) * sr).round() as usize;
    let max_fade = (region_len.saturating_sub(1)) / 2;
    let fade_samples = requested_fade.min(max_fade);

    Ok((start_idx, end_idx, fade_samples))
}

fn compute_channel_dc_offsets(
    channels: &[Vec<f32>],
    start_idx: usize,
    end_idx: usize,
) -> Vec<f32> {
    channels
        .iter()
        .map(|ch| {
            let slice = &ch[start_idx..end_idx];
            if slice.is_empty() {
                return 0.0;
            }
            let nf = slice.len() as f64;
            let mean = slice.iter().map(|&v| sanitize_f32(v) as f64).sum::<f64>() / nf;
            let var = slice
                .iter()
                .map(|&v| {
                    let d = sanitize_f32(v) as f64 - mean;
                    d * d
                })
                .sum::<f64>()
                / nf;
            let ac_rms = var.sqrt();
            if ac_rms > 1e-4 && mean.abs() > 0.01 {
                mean as f32
            } else {
                0.0
            }
        })
        .collect()
}

/// Renders a seamless loop using a complementary dual-band (150 Hz LR4) crossover when blending
/// EqualPower over coherent sub-bass: keeps phase-locked sub-bass free of +3 dB bumps while
/// preserving EqualPower energy across uncorrelated mid/high pads and reverb tails.
pub fn render_seamless_loop(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
) -> Result<RenderedLoop, AppError> {
    let (start_idx, end_idx, fade_samples) =
        resolve_loop_bounds(channels, sample_rate, start_sec, end_sec, crossfade_ms)?;

    let sr = sample_rate as f64;
    let region_len = end_idx - start_idx;
    let out_len = region_len - fade_samples;
    let body_start = start_idx + fade_samples;
    let body_end = end_idx - fade_samples;
    let dc_offsets = compute_channel_dc_offsets(channels, start_idx, end_idx);

    let cg_weights: Vec<(f32, f32)> = (0..fade_samples)
        .map(|i| {
            let t = (i as f64 + 0.5) / fade_samples as f64;
            let (fo, fi) = crossfade_weights(t, CrossfadeCurve::ConstantGain);
            (fo as f32, fi as f32)
        })
        .collect();
    let ep_weights: Vec<(f32, f32)> = (0..fade_samples)
        .map(|i| {
            let t = (i as f64 + 0.5) / fade_samples as f64;
            let (fo, fi) = crossfade_weights(t, CrossfadeCurve::EqualPower);
            (fo as f32, fi as f32)
        })
        .collect();

    let use_dual_band_check = curve == CrossfadeCurve::EqualPower && fade_samples >= 32;

    let rendered_channels: Vec<Vec<f32>> = channels
        .iter()
        .enumerate()
        .map(|(ci, ch)| {
            let dc = dc_offsets[ci];
            let mut out = Vec::with_capacity(out_len);
            if body_end > body_start {
                out.extend(
                    ch[body_start..body_end]
                        .iter()
                        .map(|&v| sanitize_f32(v) - dc),
                );
            }

            if fade_samples > 0 {
                let mut used_dual = false;
                if use_dual_band_check {
                    let tail_low = extract_low_band_with_preroll(
                        ch,
                        sr,
                        body_end,
                        fade_samples,
                        DUAL_BAND_CROSSOVER_HZ,
                    );
                    let head_low = extract_low_band_with_preroll(
                        ch,
                        sr,
                        start_idx,
                        fade_samples,
                        DUAL_BAND_CROSSOVER_HZ,
                    );
                    let (low_corr, rms_tl, rms_hl) = pearson_and_rms(&tail_low, &head_low);
                    let (_, rms_tf, rms_hf) = pearson_and_rms(
                        &ch[body_end..body_end + fade_samples],
                        &ch[start_idx..start_idx + fade_samples],
                    );
                    let low_rms = 0.5 * (rms_tl + rms_hl);
                    let full_rms = (0.5 * (rms_tf + rms_hf)).max(1e-6);

                    if low_corr >= 0.55 && low_rms >= 0.08 * full_rms {
                        for i in 0..fade_samples {
                            let t_full = sanitize_f32(ch[body_end + i]) - dc;
                            let h_full = sanitize_f32(ch[start_idx + i]) - dc;
                            let t_lo = tail_low[i] - dc;
                            let h_lo = head_low[i] - dc;
                            let t_hi = t_full - t_lo;
                            let h_hi = h_full - h_lo;
                            let (lo_fo, lo_fi) = cg_weights[i];
                            let (hi_fo, hi_fi) = ep_weights[i];
                            out.push(t_lo * lo_fo + h_lo * lo_fi + t_hi * hi_fo + h_hi * hi_fi);
                        }
                        used_dual = true;
                    }
                }

                if !used_dual {
                    let weights = match curve {
                        CrossfadeCurve::ConstantGain => &cg_weights,
                        CrossfadeCurve::EqualPower => &ep_weights,
                    };
                    for (i, &(fo, fi)) in weights.iter().enumerate() {
                        let tail_sample = sanitize_f32(ch[body_end + i]) - dc;
                        let head_sample = sanitize_f32(ch[start_idx + i]) - dc;
                        out.push(tail_sample * fo + head_sample * fi);
                    }
                }
            }

            if dc != 0.0 {
                let max_abs = out.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
                if max_abs > 1.0 {
                    let scale = 0.999 / max_abs;
                    for v in &mut out {
                        *v *= scale;
                    }
                }
            }
            out
        })
        .collect();

    Ok(RenderedLoop {
        channels: rendered_channels,
        sample_rate,
        duration: out_len as f64 / sr,
        source_start_sec: start_idx as f64 / sr,
        source_end_sec: end_idx as f64 / sr,
        fade_samples,
    })
}

pub fn compute_seam_preview(
    channels: &[Vec<f32>],
    sample_rate: u32,
    start_sec: f64,
    end_sec: f64,
    crossfade_ms: f64,
    curve: CrossfadeCurve,
) -> Result<SeamPreviewData, AppError> {
    let (start_idx, end_idx, fade_samples) =
        resolve_loop_bounds(channels, sample_rate, start_sec, end_sec, crossfade_ms)?;

    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let region_len = end_idx - start_idx;
    let loop_duration = (region_len - fade_samples) as f64 / sr;
    let dc_offsets = compute_channel_dc_offsets(channels, start_idx, end_idx);

    let max_margin = ((0.025 * sr).round() as usize).max(1);
    let min_margin = ((0.004 * sr).round() as usize).max(1);
    let margin = if fade_samples > 0 {
        (fade_samples / 2).clamp(min_margin, max_margin)
    } else {
        ((0.020 * sr).round() as usize)
            .min(region_len / 2)
            .max(1)
    };
    let win_len = (fade_samples + 2 * margin).max(2);

    let inv_ch = 1.0 / channels.len() as f32;
    let sample_mono = |idx: isize| -> f32 {
        if idx < 0 || (idx as usize) >= total_frames {
            return 0.0;
        }
        let i = idx as usize;
        let mut sum = 0.0f32;
        for (ci, ch) in channels.iter().enumerate() {
            sum += sanitize_f32(ch[i]) - dc_offsets[ci];
        }
        sum * inv_ch
    };

    let mut tail_raw = Vec::with_capacity(win_len);
    let mut head_raw = Vec::with_capacity(win_len);
    let mut blended_raw = Vec::with_capacity(win_len);

    let tail_origin = end_idx as isize - fade_samples as isize;
    let head_origin = start_idx as isize;

    for k in 0..win_len {
        let offset = k as isize - margin as isize;
        tail_raw.push(sample_mono(tail_origin + offset));
        head_raw.push(sample_mono(head_origin + offset));
    }

    // Check dual-band coherence for mono preview when EqualPower is active
    let mut tail_fade_low = Vec::new();
    let mut head_fade_low = Vec::new();
    let mut use_dual = false;
    if curve == CrossfadeCurve::EqualPower && fade_samples >= 32 {
        let body_end = end_idx.saturating_sub(fade_samples);
        let mut t_lo_mono = vec![0.0f32; fade_samples];
        let mut h_lo_mono = vec![0.0f32; fade_samples];
        for (ci, ch) in channels.iter().enumerate() {
            let dc = dc_offsets[ci];
            let tl = extract_low_band_with_preroll(ch, sr, body_end, fade_samples, DUAL_BAND_CROSSOVER_HZ);
            let hl = extract_low_band_with_preroll(ch, sr, start_idx, fade_samples, DUAL_BAND_CROSSOVER_HZ);
            for i in 0..fade_samples {
                t_lo_mono[i] += (tl[i] - dc) * inv_ch;
                h_lo_mono[i] += (hl[i] - dc) * inv_ch;
            }
        }
        let (low_corr, rms_tl, rms_hl) = pearson_and_rms(&t_lo_mono, &h_lo_mono);
        let (_, rms_tf, rms_hf) = pearson_and_rms(
            &tail_raw[margin..margin + fade_samples],
            &head_raw[margin..margin + fade_samples],
        );
        if low_corr >= 0.55 && 0.5 * (rms_tl + rms_hl) >= 0.08 * (0.5 * (rms_tf + rms_hf)).max(1e-6) {
            tail_fade_low = t_lo_mono;
            head_fade_low = h_lo_mono;
            use_dual = true;
        }
    }

    for k in 0..win_len {
        let t_s = tail_raw[k];
        let h_s = head_raw[k];
        let b_s = if k < margin {
            t_s
        } else if k >= margin + fade_samples {
            h_s
        } else if fade_samples > 0 {
            let fi_idx = k - margin;
            let t = (fi_idx as f64 + 0.5) / fade_samples as f64;
            if use_dual {
                let (lo_fo, lo_fi) = crossfade_weights(t, CrossfadeCurve::ConstantGain);
                let (hi_fo, hi_fi) = crossfade_weights(t, CrossfadeCurve::EqualPower);
                let t_lo = tail_fade_low[fi_idx] as f64;
                let h_lo = head_fade_low[fi_idx] as f64;
                let t_hi = t_s as f64 - t_lo;
                let h_hi = h_s as f64 - h_lo;
                (t_lo * lo_fo + h_lo * lo_fi + t_hi * hi_fo + h_hi * hi_fi) as f32
            } else {
                let (fo, fi) = crossfade_weights(t, curve);
                (t_s as f64 * fo + h_s as f64 * fi) as f32
            }
        } else {
            h_s
        };
        blended_raw.push(b_s);
    }

    let tail = downsample_waveform_curve(&tail_raw, SEAM_PREVIEW_POINTS);
    let head = downsample_waveform_curve(&head_raw, SEAM_PREVIEW_POINTS);
    let blended = downsample_waveform_curve(&blended_raw, SEAM_PREVIEW_POINTS);

    let crossfade_start_ratio = margin as f64 / win_len as f64;
    let crossfade_end_ratio = (margin + fade_samples) as f64 / win_len as f64;

    let corr_len = if fade_samples >= 8 {
        fade_samples
    } else {
        ((0.020 * sr).round() as usize)
            .min(region_len / 2)
            .max(1)
    };
    let tail_corr_start = end_idx.saturating_sub(corr_len);
    let head_corr_start = start_idx.min(total_frames.saturating_sub(corr_len));

    let (avg_corr, worst_corr, rms_match, edge_smoothness) = compute_seam_metrics(
        channels,
        tail_corr_start,
        head_corr_start,
        corr_len,
        end_idx.saturating_sub(fade_samples),
        start_idx + fade_samples,
    );

    let phase_correlation = avg_corr.clamp(-1.0, 1.0);
    let phase_norm = (0.5 * (0.6 * worst_corr + 0.4 * avg_corr) + 0.5).clamp(0.0, 1.0);
    let seam_continuity =
        (0.50 * phase_norm + 0.25 * rms_match + 0.25 * edge_smoothness).clamp(0.0, 1.0);

    Ok(SeamPreviewData {
        tail,
        head,
        blended,
        crossfade_start_ratio,
        crossfade_end_ratio,
        phase_correlation,
        seam_continuity,
        loop_duration,
    })
}

pub(crate) fn compute_seam_metrics(
    channels: &[Vec<f32>],
    tail_start: usize,
    head_start: usize,
    len: usize,
    body_end_idx: usize,
    body_start_idx: usize,
) -> (f64, f64, f64, f64) {
    if channels.is_empty() || len == 0 {
        return (1.0, 1.0, 1.0, 1.0);
    }
    let total_frames = channels[0].len();
    let usable_len = len
        .min(total_frames.saturating_sub(tail_start))
        .min(total_frames.saturating_sub(head_start));
    if usable_len == 0 {
        return (1.0, 1.0, 1.0, 1.0);
    }

    let mut sum_corr = 0.0f64;
    let mut min_corr = 1.0f64;
    let mut sum_rms_tail = 0.0f64;
    let mut sum_rms_head = 0.0f64;
    let mut edge_err_sum = 0.0f64;

    for ch in channels {
        let a = &ch[tail_start..tail_start + usable_len];
        let b = &ch[head_start..head_start + usable_len];
        let (corr, rms_a, rms_b) = pearson_and_rms(a, b);
        sum_corr += corr;
        if corr < min_corr {
            min_corr = corr;
        }
        sum_rms_tail += rms_a;
        sum_rms_head += rms_b;

        let local_scale = (rms_a + rms_b).max(1e-4);
        let jump_start =
            if body_end_idx > 0 && body_end_idx < total_frames && tail_start < total_frames {
                (sanitize_f32(ch[body_end_idx - 1]) - sanitize_f32(ch[tail_start])).abs() as f64
            } else {
                0.0
            };
        let jump_end = if body_start_idx < total_frames && head_start + usable_len > 0 {
            let last_head = (head_start + usable_len - 1).min(total_frames - 1);
            (sanitize_f32(ch[body_start_idx]) - sanitize_f32(ch[last_head])).abs() as f64
        } else {
            0.0
        };
        edge_err_sum += (jump_start + jump_end) / (2.0 * local_scale);
    }

    let n_ch = channels.len() as f64;
    let avg_corr = sum_corr / n_ch;
    let rms_tail = sum_rms_tail / n_ch;
    let rms_head = sum_rms_head / n_ch;
    let rms_match = if rms_tail < 1e-6 && rms_head < 1e-6 {
        1.0
    } else {
        (1.0 - (rms_tail - rms_head).abs() / (rms_tail + rms_head + 1e-9)).clamp(0.0, 1.0)
    };
    let edge_smoothness = (-(edge_err_sum / n_ch) * 0.6).exp().clamp(0.0, 1.0);

    (avg_corr, min_corr, rms_match, edge_smoothness)
}

pub(crate) fn pearson_and_rms(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    let n = a.len().min(b.len());
    if n == 0 {
        return (1.0, 0.0, 0.0);
    }
    let a = &a[..n];
    let b = &b[..n];
    let nf = n as f64;

    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sq_a = 0.0f64;
    let mut sq_b = 0.0f64;
    let mut dot = 0.0f64;
    for i in 0..n {
        let va = a[i] as f64;
        let vb = b[i] as f64;
        sum_a += va;
        sum_b += vb;
        sq_a += va * va;
        sq_b += vb * vb;
        dot += va * vb;
    }

    if !(sum_a.is_finite()
        && sum_b.is_finite()
        && sq_a.is_finite()
        && sq_b.is_finite()
        && dot.is_finite())
    {
        return pearson_and_rms_safe(a, b);
    }

    let raw_rms_a = (sq_a / nf).sqrt();
    let raw_rms_b = (sq_b / nf).sqrt();
    if raw_rms_a < 1e-6 && raw_rms_b < 1e-6 {
        return (1.0, raw_rms_a, raw_rms_b);
    }
    if raw_rms_a < 1e-6 || raw_rms_b < 1e-6 {
        return (0.0, raw_rms_a, raw_rms_b);
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let den_a = sq_a - nf * mean_a * mean_a;
    let den_b = sq_b - nf * mean_b * mean_b;
    if den_a <= 1e-8 * sq_a || den_b <= 1e-8 * sq_b {
        return pearson_and_rms_safe(a, b);
    }

    let num = dot - nf * mean_a * mean_b;
    let ac_rms_a = (den_a / nf).sqrt();
    let ac_rms_b = (den_b / nf).sqrt();
    let denom = (den_a * den_b).sqrt();
    if denom > 1e-12 {
        ((num / denom).clamp(-1.0, 1.0), ac_rms_a, ac_rms_b)
    } else if (mean_a - mean_b).abs() < 1e-5 {
        (1.0, raw_rms_a, raw_rms_b)
    } else if mean_a * mean_b > 0.0 {
        (0.8, raw_rms_a, raw_rms_b)
    } else {
        (-0.5, raw_rms_a, raw_rms_b)
    }
}

#[cold]
fn pearson_and_rms_safe(a: &[f32], b: &[f32]) -> (f64, f64, f64) {
    let n = a.len().min(b.len());
    if n == 0 {
        return (1.0, 0.0, 0.0);
    }
    let nf = n as f64;
    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sq_a = 0.0f64;
    let mut sq_b = 0.0f64;
    for i in 0..n {
        let va = sanitize_f32(a[i]) as f64;
        let vb = sanitize_f32(b[i]) as f64;
        sum_a += va;
        sum_b += vb;
        sq_a += va * va;
        sq_b += vb * vb;
    }
    let raw_rms_a = (sq_a / nf).sqrt();
    let raw_rms_b = (sq_b / nf).sqrt();

    if raw_rms_a < 1e-6 && raw_rms_b < 1e-6 {
        return (1.0, raw_rms_a, raw_rms_b);
    }
    if raw_rms_a < 1e-6 || raw_rms_b < 1e-6 {
        return (0.0, raw_rms_a, raw_rms_b);
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let mut num = 0.0f64;
    let mut den_a = 0.0f64;
    let mut den_b = 0.0f64;
    for i in 0..n {
        let da = sanitize_f32(a[i]) as f64 - mean_a;
        let db = sanitize_f32(b[i]) as f64 - mean_b;
        num += da * db;
        den_a += da * da;
        den_b += db * db;
    }

    let ac_rms_a = (den_a / nf).sqrt();
    let ac_rms_b = (den_b / nf).sqrt();
    let denom = (den_a * den_b).sqrt();
    if denom > 1e-12 {
        ((num / denom).clamp(-1.0, 1.0), ac_rms_a, ac_rms_b)
    } else if (mean_a - mean_b).abs() < 1e-5 {
        (1.0, raw_rms_a, raw_rms_b)
    } else if mean_a * mean_b > 0.0 {
        (0.8, raw_rms_a, raw_rms_b)
    } else {
        (-0.5, raw_rms_a, raw_rms_b)
    }
}

fn downsample_waveform_curve(samples: &[f32], target_points: usize) -> Vec<f32> {
    if samples.is_empty() || target_points == 0 {
        return Vec::new();
    }
    if samples.len() == 1 {
        return vec![sanitize_f32(samples[0]); target_points];
    }

    if samples.len() <= target_points {
        let mut out = Vec::with_capacity(target_points);
        let max_src = (samples.len() - 1) as f64;
        let denom = (target_points.saturating_sub(1)).max(1) as f64;
        for i in 0..target_points {
            let pos = (i as f64 / denom) * max_src;
            let lo = pos.floor() as usize;
            let hi = (lo + 1).min(samples.len() - 1);
            let frac = (pos - lo as f64) as f32;
            out.push(sanitize_f32(samples[lo]) * (1.0 - frac) + sanitize_f32(samples[hi]) * frac);
        }
        return out;
    }

    let mut out = Vec::with_capacity(target_points);
    for i in 0..target_points {
        let start = (i * samples.len()) / target_points;
        let end = (((i + 1) * samples.len()) / target_points)
            .max(start + 1)
            .min(samples.len());
        let mut best = sanitize_f32(samples[start]);
        let mut best_abs = best.abs();
        for &raw_v in &samples[start + 1..end] {
            let v = sanitize_f32(raw_v);
            let av = v.abs();
            if av > best_abs {
                best_abs = av;
                best = v;
            }
        }
        out.push(best);
    }
    out
}

/// DC-removed, stereo-aware zero-crossing snap within ±15 ms.
/// Removes local per-channel DC offset before detecting rising zero crossings and balances
/// stereo channel amplitude so multi-channel cuts avoid L/R opposition clicks.
pub fn snap_to_zero_crossing(channels: &[Vec<f32>], sample_rate: u32, time_sec: f64) -> f64 {
    if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 || !time_sec.is_finite() {
        return time_sec.max(0.0);
    }

    let total_frames = channels[0].len();
    let sr = sample_rate as f64;
    let center = ((time_sec * sr).round() as isize).clamp(0, total_frames.saturating_sub(1) as isize);
    let radius = ((0.015 * sr).round() as isize).max(1);
    let lo = (center - radius).max(1) as usize;
    let hi = (center + radius).min(total_frames.saturating_sub(1) as isize) as usize;

    if hi <= lo {
        return center as f64 / sr;
    }

    // Estimate per-channel local DC offset over ±25 ms around center
    let dc_radius = ((0.025 * sr).round() as isize).max(radius);
    let dc_lo = (center - dc_radius).max(0) as usize;
    let dc_hi = (center + dc_radius).min(total_frames.saturating_sub(1) as isize) as usize;
    let dc_cnt = (dc_hi - dc_lo + 1).max(1) as f64;
    let dc_means: Vec<f32> = channels
        .iter()
        .map(|ch| {
            let sum: f64 = ch[dc_lo..=dc_hi].iter().map(|&v| v as f64).sum();
            (sum / dc_cnt) as f32
        })
        .collect();

    let n_ch = channels.len() as f32;
    let inv_ch = 1.0 / n_ch;
    let mono_ac = |idx: usize| -> f32 {
        let mut s = 0.0f32;
        for (c, ch) in channels.iter().enumerate() {
            s += ch[idx] - dc_means[c];
        }
        s * inv_ch
    };
    let stereo_abs_ac = |idx: usize| -> f64 {
        let mut s = 0.0f64;
        for (c, ch) in channels.iter().enumerate() {
            s += (ch[idx] - dc_means[c]).abs() as f64;
        }
        s * inv_ch as f64
    };

    let rms_win = ((0.001 * sr).round() as usize).max(2);
    let local_rms = |idx: usize| -> f64 {
        let a = idx.saturating_sub(rms_win);
        let b = (idx + rms_win).min(total_frames);
        let mut sq = 0.0f64;
        for i in a..b {
            let v = mono_ac(i) as f64;
            sq += v * v;
        }
        (sq / (b - a).max(1) as f64).sqrt()
    };

    let mut best_rising: Option<(usize, f64)> = None;
    let mut best_quiet: (usize, f64) = (center as usize, f64::INFINITY);

    for idx in lo..=hi {
        let prev = mono_ac(idx - 1);
        let curr = mono_ac(idx);
        let dist_penalty = ((idx as isize - center).abs() as f64) / (radius as f64) * 0.015;
        let stereo_amp = stereo_abs_ac(idx);

        let quiet_cost = stereo_amp + dist_penalty;
        if quiet_cost < best_quiet.1 {
            best_quiet = (idx, quiet_cost);
        }

        if prev <= 0.0 && curr > 0.0 {
            let crossing_amp = (prev.abs() + curr.abs()) as f64 * 0.5;
            let cost = crossing_amp + 0.40 * stereo_amp + local_rms(idx) * 0.30 + dist_penalty;
            if best_rising.is_none_or(|(_, best_cost)| cost < best_cost) {
                best_rising = Some((idx, cost));
            }
        }
    }

    let chosen = best_rising.map_or(best_quiet.0, |(idx, _)| idx);
    chosen as f64 / sr
}

#[allow(clippy::too_many_arguments)]
#[allow(dead_code)]
pub(crate) fn refine_and_score_candidate(
    data: &AudioData,
    feat: &ExtractedFeatures,
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    beats_per_bar: u32,
    downbeat_offset: usize,
    max_crossfade_ms: Option<u32>,
) -> EvaluatedCandidate {
    let mut fft_planner = FftPlanner::<f64>::new();
    refine_and_score_candidate_with_planner(
        data,
        feat,
        raw,
        beat_times,
        bpm,
        beats_per_bar,
        downbeat_offset,
        max_crossfade_ms,
        &mut fft_planner,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn refine_and_score_candidate_with_planner(
    data: &AudioData,
    feat: &ExtractedFeatures,
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    beats_per_bar: u32,
    downbeat_offset: usize,
    max_crossfade_ms: Option<u32>,
    fft_planner: &mut FftPlanner<f64>,
) -> EvaluatedCandidate {
    let sr = data.sample_rate as f64;
    let total_frames = data.frame_count();
    let duration = total_frames as f64 / sr;

    let base_s = (raw.start_sec * sr)
        .round()
        .clamp(1.0, (total_frames.saturating_sub(2)) as f64) as isize;
    let base_e = (raw.end_sec * sr)
        .round()
        .clamp((base_s + 2) as f64, (total_frames.saturating_sub(1)) as f64) as isize;

    // Stage 5A: ±30 ms Sub-Band (20-120 Hz) + Full-Band WSOLA Lag Lock
    let raw_period_samples = (base_e - base_s).max(32);
    let max_period_lag = (raw_period_samples / 8).max(16);
    let lag_radius = (((0.030 * sr).round() as isize)
        .max((feat.hop_size as f64 * 1.5).round() as isize)
        .max(16))
    .min(max_period_lag);
    let lag_half_win = ((0.032 * sr).round() as isize).max(24);
    let lag_coarse_step = ((0.00025 * sr).round() as isize).clamp(4, 16);

    // Pre-extract local 20-120 Hz sub-band buffers around base_s and base_e
    let s_pad_lo = (base_s - lag_half_win).max(0) as usize;
    let s_pad_hi = (base_s + lag_half_win).min(total_frames as isize) as usize;
    let e_pad_lo = (base_e - lag_radius - lag_half_win).max(0) as usize;
    let e_pad_hi = (base_e + lag_radius + lag_half_win).min(total_frames as isize) as usize;

    let s_sub_ch: Vec<Vec<f32>> = data
        .channels
        .iter()
        .map(|ch| {
            extract_sub_band_with_preroll(ch, sr, s_pad_lo, s_pad_hi.saturating_sub(s_pad_lo), 20.0, 120.0)
        })
        .collect();
    let e_sub_ch: Vec<Vec<f32>> = data
        .channels
        .iter()
        .map(|ch| {
            extract_sub_band_with_preroll(ch, sr, e_pad_lo, e_pad_hi.saturating_sub(e_pad_lo), 20.0, 120.0)
        })
        .collect();

    // Measure local sub-bass presence to weight sub-band vs broadband NCC smoothly
    let n_ch_f = data.channels.len().max(1) as f64;
    let (mut sub_rms_acc, mut full_rms_acc) = (0.0f64, 0.0f64);
    for (ci, ch) in data.channels.iter().enumerate() {
        let (_, r_sub, _) = pearson_and_rms(&s_sub_ch[ci], &s_sub_ch[ci]);
        let (_, r_full, _) = pearson_and_rms(&ch[s_pad_lo..s_pad_hi], &ch[s_pad_lo..s_pad_hi]);
        sub_rms_acc += r_sub;
        full_rms_acc += r_full;
    }
    let avg_sub_rms = sub_rms_acc / n_ch_f;
    let sub_ratio = sub_rms_acc / (full_rms_acc + 1e-6);
    let w_low_ncc = if avg_sub_rms >= 1e-4 {
        ((sub_ratio - 0.06) / 0.22).clamp(0.0, 0.68)
    } else {
        0.0
    };

    let eval_lag = |lag: isize| -> f64 {
        if raw.is_percussive
            && raw.start_beat.is_some()
            && sub_ratio >= 0.08
            && raw.mid_vocal_cut < 0.05
            && (lag.abs() as f64) > 0.024 * sr
        {
            return f64::NEG_INFINITY;
        }
        let s = base_s;
        let e = base_e + lag;
        if s < 1 || e >= total_frames as isize - 1 || e <= s + 32 {
            return f64::NEG_INFINITY;
        }
        let back = lag_half_win.min(s).min(e);
        let fwd = lag_half_win
            .min(total_frames as isize - s)
            .min(total_frames as isize - e);
        let win_len = (back + fwd) as usize;
        if win_len < 16 {
            return f64::NEG_INFINITY;
        }
        let s_lo = (s - back) as usize;
        let e_lo = (e - back) as usize;

        let mut corr_sum = 0.0f64;
        let mut corr_min = 1.0f64;
        let mut low_sum = 0.0f64;
        let mut low_min = 1.0f64;

        let can_sub = s_lo >= s_pad_lo
            && s_lo + win_len <= s_pad_hi
            && e_lo >= e_pad_lo
            && e_lo + win_len <= e_pad_hi;
        let check_sub = can_sub && avg_sub_rms >= 1e-4 && (w_low_ncc > 0.01 || sub_ratio >= 0.08);

        for (ci, ch) in data.channels.iter().enumerate() {
            let (corr, _, _) =
                pearson_and_rms(&ch[e_lo..e_lo + win_len], &ch[s_lo..s_lo + win_len]);
            corr_sum += corr;
            if corr < corr_min {
                corr_min = corr;
            }
            if check_sub {
                let so = s_lo - s_pad_lo;
                let eo = e_lo - e_pad_lo;
                let (lc, _, _) = pearson_and_rms(
                    &e_sub_ch[ci][eo..eo + win_len],
                    &s_sub_ch[ci][so..so + win_len],
                );
                low_sum += lc;
                if lc < low_min {
                    low_min = lc;
                }
            }
        }
        let full_stereo = 0.55 * corr_min + 0.45 * (corr_sum / n_ch_f);
        let low_stereo_opt = if check_sub {
            Some(0.55 * low_min + 0.45 * (low_sum / n_ch_f))
        } else {
            None
        };
        let combined_corr = if let Some(low_stereo) = low_stereo_opt {
            w_low_ncc * low_stereo + (1.0 - w_low_ncc) * full_stereo
        } else {
            full_stereo
        };
        let low_penalty = match low_stereo_opt {
            Some(ls) if sub_ratio >= 0.08 && ls < 0.70 => (0.70 - ls) * 0.45,
            _ => 0.0,
        };
        let lag_pen_scale = if raw.is_percussive { 0.025 } else { 0.010 };
        let lag_pen = (lag as f64 / lag_radius.max(1) as f64).powi(2) * lag_pen_scale;
        combined_corr - lag_pen - low_penalty
    };

    // Track top 5 distinct coarse lag peaks separated by >= 3 ms
    let min_peak_sep = ((0.003 * sr).round() as isize).max(lag_coarse_step * 2);
    let mut coarse_samples: Vec<(isize, f64)> = Vec::new();
    let mut l = -lag_radius;
    while l <= lag_radius {
        let sc = eval_lag(l);
        if sc.is_finite() {
            coarse_samples.push((l, sc));
        }
        l += lag_coarse_step;
    }
    coarse_samples.sort_by(|a, b| b.1.total_cmp(&a.1));
    let mut coarse_peaks: Vec<isize> = Vec::with_capacity(5);
    for (l_cand, _) in &coarse_samples {
        if coarse_peaks.iter().all(|&p| (l_cand - p).abs() >= min_peak_sep) {
            coarse_peaks.push(*l_cand);
            if coarse_peaks.len() >= 5 {
                break;
            }
        }
    }
    if coarse_peaks.is_empty() {
        coarse_peaks.push(0);
    }

    let mut best_lag = coarse_peaks[0];
    let mut best_lag_score = eval_lag(best_lag);
    for &peak in &coarse_peaks {
        for fl in (peak - lag_coarse_step).max(-lag_radius)..=(peak + lag_coarse_step).min(lag_radius)
        {
            let sc = eval_lag(fl);
            if sc > best_lag_score {
                best_lag_score = sc;
                best_lag = fl;
            }
        }
    }

    let locked_e = base_e + best_lag;

    // Stage 5B: Pre-boundary quiet-pocket / pre-transient joint shift with 20-120 Hz guard
    let (pre_radius, post_radius) = if raw.is_percussive {
        (
            ((0.014 * sr).round() as isize).max(1),
            ((0.004 * sr).round() as isize).max(1),
        )
    } else {
        (
            ((0.055 * sr).round() as isize).max(1),
            ((0.055 * sr).round() as isize).max(1),
        )
    };
    let coarse_step = ((0.001 * sr).round() as isize).max(1);
    let eval_win = ((0.022 * sr).round() as isize).max(8);
    let onset_adj_samples = ((0.012 * sr).round() as isize).max(1);
    let post_lookahead = ((0.025 * sr).round() as usize).max(8);
    let ref_lo = (base_s - pre_radius - eval_win).max(0) as usize;
    let ref_hi = (base_s + post_radius + post_lookahead as isize).min(total_frames as isize) as usize;
    let local_ref_rms = if ref_hi > ref_lo {
        let mut r_acc = 0.0f64;
        for ch in &data.channels {
            let (_, rr, _) = pearson_and_rms(&ch[ref_lo..ref_hi], &ch[ref_lo..ref_hi]);
            r_acc += rr;
        }
        (r_acc / n_ch_f).max(1e-5)
    } else {
        1e-5
    };
    let sub_half_5b = ((0.020 * sr).round() as isize).max(12);
    let sb_s_lo = (base_s - pre_radius - sub_half_5b).max(0) as usize;
    let sb_s_hi = (base_s + post_radius + sub_half_5b).min(total_frames as isize) as usize;
    let sb_e_lo = (locked_e - pre_radius - sub_half_5b).max(0) as usize;
    let sb_e_hi = (locked_e + post_radius + sub_half_5b).min(total_frames as isize) as usize;
    let use_5b_sub = w_low_ncc > 0.01 && avg_sub_rms >= 1e-4;
    let sb_s_sub: Vec<Vec<f32>> = if use_5b_sub {
        data.channels
            .iter()
            .map(|ch| {
                extract_sub_band_with_preroll(ch, sr, sb_s_lo, sb_s_hi.saturating_sub(sb_s_lo), 20.0, 120.0)
            })
            .collect()
    } else {
        Vec::new()
    };
    let sb_e_sub: Vec<Vec<f32>> = if use_5b_sub {
        data.channels
            .iter()
            .map(|ch| {
                extract_sub_band_with_preroll(ch, sr, sb_e_lo, sb_e_hi.saturating_sub(sb_e_lo), 20.0, 120.0)
            })
            .collect()
    } else {
        Vec::new()
    };
    let max_shift_rad = pre_radius.max(post_radius).max(1) as f64;

    let eval_shift = |delta: isize| -> (f64, f64) {
        let s = base_s + delta;
        let e = locked_e + delta;
        if s < 2 || e >= total_frames as isize - 1 || e <= s + 16 {
            return (f64::NEG_INFINITY, 0.0);
        }

        let win_len = (eval_win.min(s).min(e)) as usize;
        if win_len < 8 {
            return (f64::NEG_INFINITY, 0.0);
        }

        let s_lo = (s as usize) - win_len;
        let e_lo = (e as usize) - win_len;
        let su = s as usize;
        let eu = e as usize;

        let mut corr_sum = 0.0f64;
        let mut corr_min = 1.0f64;
        let mut amp_err_sum = 0.0f64;
        let mut slope_err_sum = 0.0f64;
        let mut pocket_rms_sum = 0.0f64;
        let mut post_rms_sum = 0.0f64;

        let post_hi = (su + post_lookahead).min(total_frames);
        for ch in &data.channels {
            let a = &ch[e_lo..eu];
            let b = &ch[s_lo..su];
            let (corr, rms_a, rms_b) = pearson_and_rms(a, b);
            corr_sum += corr;
            if corr < corr_min {
                corr_min = corr;
            }
            let scale = (rms_a + rms_b).max(1e-4);
            let amp_diff = (ch[eu] - ch[su]).abs() as f64 / scale;
            let slope_e = (ch[eu] - ch[eu - 1]) as f64;
            let slope_s = (ch[su] - ch[su - 1]) as f64;
            let slope_diff = (slope_e - slope_s).abs() / scale;

            amp_err_sum += amp_diff;
            slope_err_sum += slope_diff;
            pocket_rms_sum += 0.5 * (rms_a + rms_b);
            if post_hi > su {
                let (_, r_post, _) = pearson_and_rms(&ch[su..post_hi], &ch[su..post_hi]);
                post_rms_sum += r_post;
            }
        }

        let avg_corr = corr_sum / n_ch_f;
        let stereo_corr = (0.55 * corr_min + 0.45 * avg_corr).clamp(-1.0, 1.0);

        let s_back = sub_half_5b.min(s).min(e);
        let s_fwd = sub_half_5b
            .min(total_frames as isize - s)
            .min(total_frames as isize - e);
        let sub_len = (s_back + s_fwd) as usize;
        let s_sub_lo = (s - s_back) as usize;
        let e_sub_lo = (e - s_back) as usize;
        let sub_stereo_opt = if use_5b_sub
            && sub_len >= 16
            && s_sub_lo >= sb_s_lo
            && s_sub_lo + sub_len <= sb_s_hi
            && e_sub_lo >= sb_e_lo
            && e_sub_lo + sub_len <= sb_e_hi
        {
            let mut lsum = 0.0f64;
            let mut lmin = 1.0f64;
            let so = s_sub_lo - sb_s_lo;
            let eo = e_sub_lo - sb_e_lo;
            for ci in 0..data.channels.len() {
                let (lc, _, _) = pearson_and_rms(
                    &sb_e_sub[ci][eo..eo + sub_len],
                    &sb_s_sub[ci][so..so + sub_len],
                );
                lsum += lc;
                if lc < lmin {
                    lmin = lc;
                }
            }
            Some((0.55 * lmin + 0.45 * (lsum / n_ch_f)).clamp(-1.0, 1.0))
        } else {
            None
        };

        let eff_corr = match sub_stereo_opt {
            Some(sub_stereo) => w_low_ncc * sub_stereo + (1.0 - w_low_ncc) * stereo_corr,
            None => stereo_corr,
        };
        let phase_unit = (eff_corr + 1.0) * 0.5;
        let amp_cont = (-(amp_err_sum / n_ch_f) * 0.8).exp();
        let slope_cont = (-(slope_err_sum / n_ch_f) * 0.5).exp();
        let avg_pocket_rms = pocket_rms_sum / n_ch_f;
        let avg_post_rms = post_rms_sum / n_ch_f;
        let quiet_pocket = if raw.is_percussive {
            1.0 / (1.0 + 3.5 * (avg_pocket_rms / local_ref_rms))
        } else {
            (1.0 - (avg_pocket_rms - avg_post_rms).abs() / (avg_pocket_rms + avg_post_rms + 1e-5))
                .clamp(0.0, 1.0)
        };
        let sub_ok = sub_stereo_opt.is_none_or(|ss| ss >= 0.70);
        let pre_bias = if raw.is_percussive
            && delta <= 0
            && delta >= -onset_adj_samples
            && avg_post_rms > 1.15 * avg_pocket_rms
            && sub_ok
        {
            0.015
        } else {
            0.0
        };
        let shift_pen = (delta as f64 / max_shift_rad).powi(2) * 0.008;

        let fade_full_term = if !raw.is_percussive {
            let fade_chk = ((0.180 * sr).round() as usize)
                .min(((locked_e - base_s).max(16) as usize) / 4);
            let s_pos = base_s + delta;
            let e_pos = locked_e + delta;
            if fade_chk >= 32
                && s_pos >= 0
                && e_pos >= fade_chk as isize
                && (s_pos as usize) + fade_chk <= total_frames
                && (e_pos as usize) <= total_frames
            {
                let mut fc_sum = 0.0f64;
                for ch in &data.channels {
                    let (c, _, _) = pearson_and_rms(
                        &ch[(e_pos as usize) - fade_chk..(e_pos as usize)],
                        &ch[(s_pos as usize)..(s_pos as usize) + fade_chk],
                    );
                    fc_sum += c;
                }
                let fc = fc_sum / n_ch_f;
                0.28 * (0.5 * (fc + 1.0))
            } else {
                0.0
            }
        } else {
            0.0
        };

        let objective = 0.56 * phase_unit
            + 0.16 * amp_cont
            + 0.12 * slope_cont
            + 0.14 * quiet_pocket
            + fade_full_term
            + pre_bias
            - shift_pen;
        (objective, stereo_corr)
    };

    let mut best_delta = 0isize;
    let mut best_obj = f64::NEG_INFINITY;
    let mut best_corr = 0.0f64;

    let mut d = -pre_radius;
    while d <= post_radius {
        let (obj, corr) = eval_shift(d);
        if obj > best_obj {
            best_obj = obj;
            best_corr = corr;
            best_delta = d;
        }
        d += coarse_step;
    }

    let fine_radius = (coarse_step + coarse_step / 2).max(4);
    let fine_lo = (best_delta - fine_radius).max(-pre_radius);
    let fine_hi = (best_delta + fine_radius).min(post_radius);
    for fd in fine_lo..=fine_hi {
        let (obj, corr) = eval_shift(fd);
        if obj > best_obj {
            best_obj = obj;
            best_corr = corr;
            best_delta = fd;
        }
    }

    let mut s_refined =
        (base_s + best_delta).clamp(0, total_frames.saturating_sub(2) as isize) as usize;
    let mut e_refined =
        (locked_e + best_delta).clamp(s_refined as isize + 2, total_frames as isize) as usize;
    let sub_wrap_coh_at = |wrap_idx: usize| -> (f64, f64) {
        let half_ctx = ((0.040 * sr).round() as usize).max(32);
        let m_fit = ((0.008 * sr).round() as usize).max(8);
        let m_eval = ((0.004 * sr).round() as usize).max(6);
        if wrap_idx < half_ctx || wrap_idx + half_ctx > total_frames {
            return (1.0, 0.0);
        }
        let lo = wrap_idx - half_ctx;
        let len = 2 * half_ctx;
        let c = half_ctx;
        let cos_lo = (std::f64::consts::TAU * 140.0 / sr).cos();
        let cos_hi = (std::f64::consts::TAU * 18.0 / sr).cos();
        let mut min_rho = 1.0f64;
        let mut min_rms = f64::MAX;
        for ch in &data.channels {
            let sub = extract_sub_band_with_preroll(ch, sr, lo, len, 20.0, 120.0);
            let mut num = 0.0f64;
            let mut den = 0.0f64;
            let mut sq_local = 0.0f64;
            for k in (c - m_fit)..c {
                let x = sub[k] as f64;
                num += x * (sub[k + 1] as f64 + sub[k - 1] as f64);
                den += 2.0 * x * x;
                sq_local += x * x;
            }
            let rms_l = (sq_local / m_fit as f64).sqrt();
            min_rms = min_rms.min(rms_l);
            let cos_w = if den > 1e-12 {
                (num / den).clamp(cos_lo, cos_hi)
            } else {
                (std::f64::consts::TAU * 60.0 / sr).cos()
            };
            let mut x_prev2 = sub[c - 2] as f64;
            let mut x_prev1 = sub[c - 1] as f64;
            let mut dot = 0.0f64;
            let mut na = 0.0f64;
            let mut np = 0.0f64;
            for k in 0..m_eval {
                let pred = 2.0 * cos_w * x_prev1 - x_prev2;
                let act = sub[c + k] as f64;
                dot += act * pred;
                na += act * act;
                np += pred * pred;
                x_prev2 = x_prev1;
                x_prev1 = pred;
            }
            let d_norm = (na * np).sqrt();
            let rho = if d_norm > 1e-12 {
                (dot / d_norm).clamp(-1.0, 1.0)
            } else {
                1.0
            };
            min_rho = min_rho.min(rho);
        }
        (min_rho, if min_rms == f64::MAX { 0.0 } else { min_rms })
    };

    let voc_at_sample = |sample_idx: usize| -> f64 {
        if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
            return 0.0;
        }
        let t = sample_idx as f64 / sr;
        let fi = ((t * feat.frames_per_sec).round() as isize)
            .clamp(0, feat.frames.len() as isize - 1) as usize;
        let win_f = (0.030 * feat.frames_per_sec).ceil() as usize;
        let lo = fi.saturating_sub(win_f);
        let hi = (fi + win_f + 1).min(feat.frames.len());
        feat.frames[lo..hi]
            .iter()
            .map(|f| f.vocal_cut_mask as f64)
            .fold(0.0f64, f64::max)
    };
    let sub_ratio_5b = avg_sub_rms / (local_ref_rms + 1e-6);
    let est_fade_5b = ((0.022 * sr).round() as usize).max(16);
    let orig_sub_corr_5b = if use_5b_sub
        && raw.is_percussive
        && s_refined > est_fade_5b
        && e_refined > est_fade_5b
    {
        compute_true_sub_bass_corr(
            &data.channels,
            sr,
            e_refined - est_fade_5b,
            s_refined - est_fade_5b,
            est_fade_5b,
            best_corr,
        ) as f64
    } else {
        best_corr
    };
    let track_has_vocals = feat
        .frames
        .iter()
        .map(|f| f.vocal_cut_mask)
        .fold(0.0f32, f32::max)
        > 0.25;
    if track_has_vocals
        && use_5b_sub
        && raw.is_percussive
        && orig_sub_corr_5b < 0.96
        && avg_sub_rms >= 1e-4
        && sub_ratio_5b >= 0.14
        && raw.mid_vocal_cut < 0.05
        && voc_at_sample(s_refined) <= 0.005
        && voc_at_sample(e_refined) <= 0.005
    {
        let est_fade = ((0.022 * sr).round() as usize).max(16);
        let (cur_rho, _) = sub_wrap_coh_at(s_refined);
        if cur_rho < 0.72 {
            let hw = ((0.030 * sr).round() as usize).max(16);
            let hf_rms = |slice: &[f32]| -> f64 {
                if slice.len() < 2 {
                    return 0.0;
                }
                let mut sum = 0.0f64;
                for i in 1..slice.len() {
                    let d = (slice[i] - slice[i - 1]) as f64;
                    sum += d * d;
                }
                (sum / (slice.len() - 1) as f64).sqrt()
            };
            let seam_stats = |ns: usize, ne: usize| -> Option<(f64, f64, f64)> {
                if ns < hw || ne < hw || ns + hw > total_frames || ne + hw > total_frames {
                    return None;
                }
                let (mut c_sum, mut er_sum, mut sr_sum) = (0.0f64, 0.0f64, 0.0f64);
                let (mut hfe_sum, mut hfs_sum) = (0.0f64, 0.0f64);
                let nc = data.channels.len().max(1) as f64;
                for ch in &data.channels {
                    let (c, re, _) = pearson_and_rms(&ch[ne - hw..ne], &ch[ns - hw..ns]);
                    let (_, _, rs) = pearson_and_rms(&ch[ne..ne + hw], &ch[ns..ns + hw]);
                    c_sum += c;
                    er_sum += re;
                    sr_sum += rs;
                    hfe_sum += hf_rms(&ch[ne - hw..ne]);
                    hfs_sum += hf_rms(&ch[ns..ns + hw]);
                }
                let jump_db = (20.0 * ((sr_sum / nc + 1e-6) / (er_sum / nc + 1e-6)).log10()).abs();
                let hf_jump_db = (20.0 * ((hfs_sum / nc + 1e-6) / (hfe_sum / nc + 1e-6)).log10()).abs();
                Some((c_sum / nc, jump_db, hf_jump_db))
            };
            let orig_stats = seam_stats(s_refined, e_refined);
            let mut best_cand: Option<(isize, f64, f64)> = None;
            for ms in [-24isize, -20, -16, 16, 20, 24, -28, 28] {
                let d_samp = ((ms as f64 / 1000.0) * sr).round() as isize;
                let ns_i = s_refined as isize + d_samp;
                let ne_i = e_refined as isize + d_samp;
                if ns_i < (est_fade as isize) + 16
                    || ne_i < (est_fade as isize) + 16
                    || (ne_i as usize) >= total_frames
                    || (ns_i as usize) >= total_frames
                {
                    continue;
                }
                let ns = ns_i as usize;
                let ne = ne_i as usize;
                if voc_at_sample(ns) > 0.005 || voc_at_sample(ne) > 0.005 {
                    continue;
                }
                let (rho, rms) = sub_wrap_coh_at(ns);
                if rho >= 0.86 && rms >= 1e-3 {
                    let guard_ok = match (orig_stats, seam_stats(ns, ne)) {
                        (Some((oc, oj, oh)), Some((nc, nj, nh))) => {
                            nc >= oc - 0.08 && nj <= oj + 0.6 && nh <= oh + 1.0
                        }
                        _ => false,
                    };
                    if !guard_ok {
                        continue;
                    }
                    let sc = compute_true_sub_bass_corr(
                        &data.channels,
                        sr,
                        ne - est_fade,
                        ns - est_fade,
                        est_fade,
                        best_corr,
                    );
                    if sc >= 0.72 {
                        let score = rho + 0.15 * (sc as f64) - 0.002 * (ms.abs() as f64);
                        if best_cand.is_none_or(|(_, _, bs)| score > bs) {
                            best_cand = Some((d_samp, rho, score));
                        }
                    }
                }
            }
            if let Some((d_samp, _, _)) = best_cand {
                s_refined = (s_refined as isize + d_samp) as usize;
                e_refined = (e_refined as isize + d_samp) as usize;
            }
        }
    }
    let low_onset_crispness = if feat.odf_mel_raw.len() >= 16 {
        let mut sorted: Vec<f64> = feat
            .odf_mel_raw
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .collect();
        if sorted.len() >= 16 {
            sorted.sort_by(|a, b| a.total_cmp(b));
            let mean = sorted.iter().sum::<f64>() / sorted.len() as f64;
            let p95 = sorted[(sorted.len() * 95) / 100];
            p95 / (mean + 1e-6) < 4.0
        } else {
            false
        }
    } else {
        false
    };
    let is_long_ambient = raw.regime == AnalysisRegime::BeatlessContinuous
        || (!raw.is_percussive
            && (raw.start_beat.is_none()
                || (raw.regime == AnalysisRegime::ElasticRubato && low_onset_crispness)));
    let default_cap_ms = if is_long_ambient {
        900.0
    } else if raw.is_percussive {
        85.0
    } else {
        180.0
    };
    let cap_ms = max_crossfade_ms.map_or(default_cap_ms, |v| (v as f64).clamp(8.0, 1200.0));
    let min_sub_xfade_ms: f64 = if avg_sub_rms >= 1e-4 && sub_ratio >= 0.12 {
        20.0
    } else {
        10.0
    };
    let compute_stage5c_fade_samples = |corr_in: f64, period_samples: usize| -> usize {
        let period_sec = period_samples as f64 / sr;
        let raw_xf_ms = if raw.is_percussive {
            if corr_in >= 0.85 {
                10.0 + (1.0 - corr_in) / 0.15 * 10.0
            } else if corr_in >= 0.55 {
                20.0 + (0.85 - corr_in) / 0.30 * 22.0
            } else {
                42.0 + (0.55 - corr_in.clamp(-1.0, 0.55)) / 1.55 * 36.0
            }
        } else if is_long_ambient {
            if corr_in >= 0.82 {
                150.0 + (1.0 - corr_in) / 0.18 * 120.0
            } else if corr_in >= 0.45 {
                260.0 + (0.82 - corr_in) / 0.37 * 260.0
            } else {
                480.0 + (0.45 - corr_in.clamp(-1.0, 0.45)) / 1.45 * 400.0
            }
        } else if corr_in >= 0.85 {
            18.0 + (1.0 - corr_in) / 0.15 * 22.0
        } else if corr_in >= 0.55 {
            40.0 + (0.85 - corr_in) / 0.30 * 50.0
        } else {
            90.0 + (0.55 - corr_in.clamp(-1.0, 0.55)) / 1.55 * 80.0
        };
        let period_cap_factor = if is_long_ambient { 220.0 } else { 140.0 };
        let max_xf_ms = (period_sec * period_cap_factor).clamp(10.0, cap_ms);
        let min_xf_ms = if is_long_ambient {
            100.0f64.min(max_xf_ms)
        } else {
            min_sub_xfade_ms.min(max_xf_ms)
        };
        let xf_ms = raw_xf_ms.clamp(min_xf_ms, max_xf_ms).round();
        ((xf_ms / 1000.0) * sr).round() as usize
    };
    if use_5b_sub
        && avg_sub_rms >= 1e-4
        && raw.mid_vocal_cut < 0.05
        && (raw.is_percussive || (!track_has_vocals && raw.regime == AnalysisRegime::BeatlessContinuous))
    {
        let w25 = ((0.025 * sr).round() as usize).max(16);
        let hf_pre = ((0.030 * sr).round() as usize).max(32);
        let hf_jump_at = |ns: usize, ne: usize| -> Option<f64> {
            if ns + w25 > total_frames || ne < w25 + hf_pre || ns < hf_pre {
                return None;
            }
            let band_vec = |lo_idx: usize, hi_idx: usize, ch: &[f32]| -> [f64; 3] {
                let mut b0_hp = Biquad2::highpass(450.0, sr);
                let mut b0_lp = Biquad2::lowpass(1000.0, sr);
                let mut b1_hp = Biquad2::highpass(1000.0, sr);
                let mut b1_lp = Biquad2::lowpass(2500.0, sr);
                let mut b2_hp = Biquad2::highpass(2500.0, sr);
                let (mut s0, mut s1, mut s2) = (0.0f64, 0.0f64, 0.0f64);
                let active_start = hi_idx - w25;
                for (i, &v) in ch[lo_idx..hi_idx].iter().enumerate() {
                    let x = v as f64;
                    let y0 = b0_lp.process(b0_hp.process(x));
                    let y1 = b1_lp.process(b1_hp.process(x));
                    let y2 = b2_hp.process(x);
                    if lo_idx + i >= active_start {
                        s0 += y0 * y0;
                        s1 += y1 * y1;
                        s2 += y2 * y2;
                    }
                }
                let inv = 1.0 / w25 as f64;
                [(s0 * inv).sqrt(), (s1 * inv).sqrt(), (s2 * inv).sqrt()]
            };
            let (mut pre_b, mut post_b) = ([0.0f64; 3], [0.0f64; 3]);
            for ch in &data.channels {
                let pe = band_vec(ne - w25 - hf_pre, ne, ch);
                let ps = band_vec(ns - hf_pre, ns + w25, ch);
                for k in 0..3 {
                    pre_b[k] += pe[k];
                    post_b[k] += ps[k];
                }
            }
            let norm_e = (pre_b[0] * pre_b[0] + pre_b[1] * pre_b[1] + pre_b[2] * pre_b[2]).sqrt().max(1e-9);
            let norm_s = (post_b[0] * post_b[0] + post_b[1] * post_b[1] + post_b[2] * post_b[2]).sqrt().max(1e-9);
            let mut max_db = 0.0f64;
            for k in 0..3 {
                let db = (20.0 * ((post_b[k] / norm_s + 1e-4) / (pre_b[k] / norm_e + 1e-4)).log10()).abs();
                if db > max_db {
                    max_db = db;
                }
            }
            Some(max_db)
        };
        if raw.is_percussive
            && voc_at_sample(s_refined) <= 0.005
            && voc_at_sample(e_refined) <= 0.005
            && let Some(orig_hf) = hf_jump_at(s_refined, e_refined)
            && orig_hf > 3.5
        {
            let est_fade = ((0.022 * sr).round() as usize).max(16);
            let mut best_cliff: Option<(isize, f64)> = None;
            for ms in [-16isize, -17, -18, -20, -24] {
                let d_samp = ((ms as f64 / 1000.0) * sr).round() as isize;
                let ns_i = s_refined as isize + d_samp;
                let ne_i = e_refined as isize + d_samp;
                if ns_i < (est_fade as isize) + 16
                    || ne_i < (est_fade as isize) + 16
                    || (ne_i as usize) >= total_frames
                    || (ns_i as usize) >= total_frames
                {
                    continue;
                }
                let ns = ns_i as usize;
                let ne = ne_i as usize;
                if voc_at_sample(ns) > 0.005 || voc_at_sample(ne) > 0.005 {
                    continue;
                }
                let (rho, rms) = sub_wrap_coh_at(ns);
                if rho >= 0.95 && rms >= 1e-3 {
                    let sc = compute_true_sub_bass_corr(
                        &data.channels,
                        sr,
                        ne - est_fade,
                        ns - est_fade,
                        est_fade,
                        best_corr,
                    );
                    if sc >= 0.96
                        && let Some(nhf) = hf_jump_at(ns, ne)
                        && nhf <= orig_hf - 1.5
                    {
                        let score = (orig_hf - nhf) + 2.0 * rho - 0.02 * (ms.abs() as f64);
                        if best_cliff.is_none_or(|(_, bs)| score > bs) {
                            best_cliff = Some((d_samp, score));
                        }
                    }
                }
            }
            if let Some((d_samp, _)) = best_cliff {
                s_refined = (s_refined as isize + d_samp) as usize;
                e_refined = (e_refined as isize + d_samp) as usize;
            }
        }
        if !track_has_vocals {
            let local_stereo_corr = |ns: usize, ne: usize| -> f64 {
                let win_len = (eval_win as usize).min(ns).min(ne);
                if win_len < 8 {
                    return best_corr;
                }
                let mut corr_sum = 0.0f64;
                let mut corr_min = 1.0f64;
                for ch in &data.channels {
                    let (c, _, _) = pearson_and_rms(&ch[ne - win_len..ne], &ch[ns - win_len..ns]);
                    corr_sum += c;
                    if c < corr_min {
                        corr_min = c;
                    }
                }
                (0.55 * corr_min + 0.45 * (corr_sum / n_ch_f)).clamp(-1.0, 1.0)
            };
            let rms_f64 = |s: &[f64]| -> f64 {
                if s.is_empty() {
                    return 0.0;
                }
                (s.iter().map(|&x| x * x).sum::<f64>() / s.len() as f64).sqrt()
            };
            let mut eval_rendered_seam =
                |ns: usize, ne: usize| -> Option<(f64, f64, f64, f64, f64, usize, f64)> {
                    if ne <= ns + 32 || ne > total_frames {
                        return None;
                    }
                    let l_corr = local_stereo_corr(ns, ne);
                    let mut fade_s = compute_stage5c_fade_samples(l_corr, ne - ns);
                    let (fin_s, fin_e) = if ns >= fade_s {
                        (ns - fade_s, ne)
                    } else if ne + fade_s <= total_frames {
                        (ns, ne + fade_s)
                    } else {
                        let avail = ns.max(total_frames.saturating_sub(ne));
                        fade_s = fade_s.min(avail.max(((ne - ns) / 6).max(1)));
                        if ns >= fade_s {
                            (ns - fade_s, ne)
                        } else {
                            (ns, (ne + fade_s).min(total_frames))
                        }
                    };
                    if fade_s < 8 || fin_e <= fin_s + 2 * fade_s {
                        return None;
                    }
                    let body_start = fin_s + fade_s;
                    let body_end = fin_e - fade_s;
                    let (avg_c, worst_c, _, _) = compute_seam_metrics(
                        &data.channels,
                        body_end,
                        fin_s,
                        fade_s,
                        body_end,
                        body_start,
                    );
                    let act_c = (0.55 * worst_c + 0.45 * avg_c).clamp(-1.0, 1.0);
                    let est_curve = if !raw.is_percussive && act_c < 0.85 {
                        CrossfadeCurve::EqualPower
                    } else if act_c >= 0.55 {
                        CrossfadeCurve::ConstantGain
                    } else {
                        CrossfadeCurve::EqualPower
                    };

                    let min_pre = ((0.060 * sr).round() as usize).max(32);
                    let ctx_target = ((0.500 * sr).round() as usize).max(fade_s + min_pre);
                    let pre_len = ctx_target
                        .saturating_sub(fade_s)
                        .min(body_end)
                        .min(body_end.saturating_sub(body_start));
                    let head_len = ctx_target
                        .min(total_frames.saturating_sub(body_start))
                        .min(body_end.saturating_sub(body_start));
                    if pre_len < min_pre || head_len < min_pre {
                        return None;
                    }

                let use_dual_check = est_curve == CrossfadeCurve::EqualPower && fade_s >= 32;
                let mut tail_ch: Vec<Vec<f64>> = Vec::with_capacity(data.channels.len());
                let mut head_ch: Vec<Vec<f64>> = Vec::with_capacity(data.channels.len());
                for ch in &data.channels {
                    let mut t_vec = Vec::with_capacity(pre_len + fade_s);
                    for &v in &ch[body_end - pre_len..body_end] {
                        t_vec.push(v as f64);
                    }
                    let mut used_dual = false;
                    if use_dual_check {
                        let tail_low = extract_low_band_with_preroll(
                            ch,
                            sr,
                            body_end,
                            fade_s,
                            DUAL_BAND_CROSSOVER_HZ,
                        );
                        let head_low = extract_low_band_with_preroll(
                            ch,
                            sr,
                            fin_s,
                            fade_s,
                            DUAL_BAND_CROSSOVER_HZ,
                        );
                        let (low_corr, rms_tl, rms_hl) = pearson_and_rms(&tail_low, &head_low);
                        let (_, rms_tf, rms_hf) = pearson_and_rms(
                            &ch[body_end..body_end + fade_s],
                            &ch[fin_s..fin_s + fade_s],
                        );
                        let low_rms = 0.5 * (rms_tl + rms_hl);
                        let full_rms = (0.5 * (rms_tf + rms_hf)).max(1e-6);
                        if low_corr >= 0.55 && low_rms >= 0.08 * full_rms {
                            for k in 0..fade_s {
                                let u = (k as f64 + 0.5) / fade_s as f64;
                                let (lo_fo, lo_fi) =
                                    crossfade_weights(u, CrossfadeCurve::ConstantGain);
                                let (hi_fo, hi_fi) =
                                    crossfade_weights(u, CrossfadeCurve::EqualPower);
                                let t_lo = tail_low[k] as f64;
                                let h_lo = head_low[k] as f64;
                                let t_hi = ch[body_end + k] as f64 - t_lo;
                                let h_hi = ch[fin_s + k] as f64 - h_lo;
                                t_vec.push(t_lo * lo_fo + h_lo * lo_fi + t_hi * hi_fo + h_hi * hi_fi);
                            }
                            used_dual = true;
                        }
                    }
                    if !used_dual {
                        for k in 0..fade_s {
                            let u = (k as f64 + 0.5) / fade_s as f64;
                            let (fo, fi) = crossfade_weights(u, est_curve);
                            let tv = ch[body_end + k] as f64;
                            let hv = ch[fin_s + k] as f64;
                            t_vec.push(tv * fo + hv * fi);
                        }
                    }
                    let h_vec: Vec<f64> =
                        ch[body_start..body_start + head_len].iter().map(|&v| v as f64).collect();
                    tail_ch.push(t_vec);
                    head_ch.push(h_vec);
                }

                let wrap_coh = seam_analytic_wrap_coh(&tail_ch, &head_ch, sr, fft_planner);

                let inv_ch = 1.0 / tail_ch.len().max(1) as f64;
                let t_len = tail_ch[0].len();
                let mut mono_tail = vec![0.0f64; t_len];
                for ch in &tail_ch {
                    for (dst, &v) in mono_tail.iter_mut().zip(ch.iter()) {
                        *dst += v * inv_ch;
                    }
                }
                let mut mono_head = vec![0.0f64; head_len];
                for ch in &head_ch {
                    for (dst, &v) in mono_head.iter_mut().zip(ch.iter()) {
                        *dst += v * inv_ch;
                    }
                }

                let pad_sub = (0.25 * sr).round() as usize;
                let sub_tail = seam_bp_20_120(&mono_tail, sr, pad_sub, false);
                let sub_head = seam_bp_20_120(&mono_head, sr, pad_sub, false);
                let ref_40 = ((0.040 * sr).round() as usize)
                    .clamp(16, pre_len.min(head_len).max(16));
                let zone_start = t_len - fade_s;
                let pre_sub_rms = rms_f64(&sub_tail[zone_start - ref_40..zone_start]);
                let post_sub_rms = rms_f64(&sub_head[..ref_40]);
                let ref_sub_rms = pre_sub_rms.min(post_sub_rms);
                let win_fade = ((0.022 * sr).round() as usize).clamp(16usize.min(fade_s), fade_s);
                let sub_step = (win_fade / 8).max(1);
                let margin = (fade_s as f64 * 0.15).round() as usize;
                let mut min_fade_sub = f64::MAX;
                let mut p = zone_start + margin;
                let scan_end = t_len.saturating_sub(margin);
                while p + win_fade <= scan_end {
                    min_fade_sub = min_fade_sub.min(rms_f64(&sub_tail[p..p + win_fade]));
                    p += sub_step;
                }
                if min_fade_sub == f64::MAX {
                    p = zone_start;
                    while p + win_fade <= t_len {
                        min_fade_sub = min_fade_sub.min(rms_f64(&sub_tail[p..p + win_fade]));
                        p += sub_step;
                    }
                }
                let sub_dip_db = if ref_sub_rms >= 1e-3 && min_fade_sub < f64::MAX {
                    (20.0 * (ref_sub_rms.max(1e-6) / min_fade_sub.max(1e-6)).log10()).max(0.0)
                } else {
                    0.0
                };

                let w100 = ((0.100 * sr).round() as usize).max(32);
                let pad_hp = ((0.030 * sr).round() as usize).max(32);
                let xf_hp_dip = if pre_len >= w100 + pad_hp && head_len >= w100 + pad_hp {
                    let mut hp_t = mono_tail[zone_start - w100 - pad_hp..t_len].to_vec();
                    let mut hp_h = mono_head[..w100 + pad_hp].to_vec();
                    let hp_filt = |seg: &mut Vec<f64>| {
                        let mut h1 = Biquad2::highpass(140.0, sr);
                        let mut h2 = Biquad2::highpass(140.0, sr);
                        for x in seg.iter_mut() {
                            *x = h2.process(h1.process(*x));
                        }
                        seg.reverse();
                        let mut b1 = Biquad2::highpass(140.0, sr);
                        let mut b2 = Biquad2::highpass(140.0, sr);
                        for x in seg.iter_mut() {
                            *x = b2.process(b1.process(*x));
                        }
                        seg.reverse();
                    };
                    hp_filt(&mut hp_t);
                    hp_filt(&mut hp_h);
                    let pre_r = rms_f64(&hp_t[pad_hp..pad_hp + w100]);
                    let post_r = rms_f64(&hp_h[..w100]);
                    let floor_r = pre_r.min(post_r);
                    let w_hp = (fade_s / 2)
                        .max(((0.005 * sr).round() as usize).max(2))
                        .min(fade_s);
                    let hp_step = (w_hp / 4).max(1);
                    let mut min_xf = f64::MAX;
                    let mut q = pad_hp + w100;
                    while q + w_hp <= hp_t.len() {
                        min_xf = min_xf.min(rms_f64(&hp_t[q..q + w_hp]));
                        q += hp_step;
                    }
                    if min_xf < f64::MAX && floor_r >= 1e-3 {
                        (20.0 * (floor_r / min_xf.max(1e-5)).log10()).max(0.0)
                    } else {
                        0.0
                    }
                } else {
                    0.0
                };

                let sc = compute_true_sub_bass_corr(
                    &data.channels,
                    sr,
                    body_end,
                    fin_s,
                    fade_s,
                    l_corr,
                ) as f64;
                Some((wrap_coh, sub_dip_db, xf_hp_dip, sc, l_corr, fade_s, ref_sub_rms))
            };

            if let Some((orig_coh, orig_sub_dip, orig_xf_dip, orig_sc, _, _, orig_ref_sub_rms)) =
                eval_rendered_seam(s_refined, e_refined)
                && if raw.is_percussive {
                    orig_coh < 0.85 || orig_sub_dip > 3.5
                } else {
                    orig_coh < 0.78 && orig_ref_sub_rms >= 1e-3
                }
            {
                let orig_hf_base = if raw.is_percussive {
                    hf_jump_at(s_refined, e_refined).unwrap_or(0.0)
                } else {
                    0.0
                };
                let min_sc = (orig_sc.min(0.92) - 0.14).max(0.75);
                let max_sub_dip_allow = if !raw.is_percussive {
                    orig_sub_dip.max(4.5)
                } else if orig_sub_dip > 3.5 {
                    3.5
                } else {
                    orig_sub_dip.max(2.5)
                };
                let max_xf_dip_allow = if raw.is_percussive {
                    orig_xf_dip.max(2.9)
                } else {
                    orig_xf_dip.max(3.5)
                };
                let target_coh = if raw.is_percussive { 0.86 } else { 0.82 };
                let mut best_strict: Option<(isize, f64, f64)> = None;
                let mut best_fallback: Option<(isize, f64, f64)> = None;
                for ms in [
                    -32isize, -28, -24, -20, -18, -16, -14, -12, -10, -8, -6, -4, -2,
                    2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 24, 28,
                ] {
                    let d_samp = ((ms as f64 / 1000.0) * sr).round() as isize;
                    let ns_i = s_refined as isize + d_samp;
                    let ne_i = e_refined as isize + d_samp;
                    if ns_i < 32
                        || ne_i < 64
                        || (ne_i as usize) >= total_frames
                        || (ns_i as usize) >= total_frames
                    {
                        continue;
                    }
                    let ns = ns_i as usize;
                    let ne = ne_i as usize;
                    if raw.is_percussive {
                        let hf_ok = hf_jump_at(ns, ne)
                            .is_some_and(|v| v <= orig_hf_base.max(1.5) + 1.5);
                        if !hf_ok {
                            continue;
                        }
                    }
                    if let Some((coh, sub_dip, xf_dip, sc, l_corr, fade_s, _)) =
                        eval_rendered_seam(ns, ne)
                    {
                        if ns < fade_s + 16 && s_refined >= fade_s + 16 {
                            continue;
                        }
                        if sc < min_sc || sub_dip > max_sub_dip_allow || xf_dip > max_xf_dip_allow {
                            continue;
                        }
                        let coh_term = coh.min(0.97);
                        let pre_bonus = if raw.is_percussive && ms < 0 { 0.06 } else { 0.0 };
                        let score = coh_term
                            + 0.25 * sc
                            - 0.08 * sub_dip
                            - 0.08 * xf_dip
                            + pre_bonus
                            - 0.0025 * (ms.abs() as f64);
                        if coh >= target_coh && (!raw.is_percussive || sub_dip <= 3.2) {
                            if best_strict.is_none_or(|(_, _, bs)| score > bs) {
                                best_strict = Some((d_samp, l_corr, score));
                            }
                        } else if (raw.is_percussive && orig_sub_dip > 3.5 && coh >= 0.80)
                            || coh >= orig_coh + 0.06
                        {
                            if best_fallback.is_none_or(|(_, _, bs)| score > bs) {
                                best_fallback = Some((d_samp, l_corr, score));
                            }
                        }
                    }
                }
                if let Some((d_samp, l_corr, _)) = best_strict.or(best_fallback) {
                    s_refined = (s_refined as isize + d_samp) as usize;
                    e_refined = (e_refined as isize + d_samp) as usize;
                    best_corr = l_corr;
                }
            }
        }
    }
    let musical_period_samples = e_refined - s_refined;

    // Stage 5C: Adaptive Crossfade Duration (10-85 ms percussive / >= 20 ms with sub-bass,
    // 18-180 ms elastic rubato, 150-1200 ms ambient/orchestral/beatless/low-crispness)
    let mut fade_samples = compute_stage5c_fade_samples(best_corr, musical_period_samples);

    let (final_start_idx, final_end_idx) = if s_refined >= fade_samples {
        (s_refined - fade_samples, e_refined)
    } else if e_refined + fade_samples <= total_frames {
        (s_refined, e_refined + fade_samples)
    } else {
        let available = s_refined.max(total_frames.saturating_sub(e_refined));
        fade_samples = fade_samples.min(available.max((musical_period_samples / 6).max(1)));
        if s_refined >= fade_samples {
            (s_refined - fade_samples, e_refined)
        } else {
            (s_refined, (e_refined + fade_samples).min(total_frames))
        }
    };

    let actual_corr = if fade_samples >= 8
        && final_end_idx >= fade_samples
        && final_start_idx + fade_samples <= total_frames
    {
        let (avg_c, worst_c, _, _) = compute_seam_metrics(
            &data.channels,
            final_end_idx - fade_samples,
            final_start_idx,
            fade_samples,
            final_end_idx - fade_samples,
            final_start_idx + fade_samples,
        );
        (0.55 * worst_c + 0.45 * avg_c).clamp(-1.0, 1.0)
    } else {
        best_corr
    };

    // True 20-120 Hz sub-bass correlation centered on the seam so tail and head are exactly
    // `loop_duration` apart regardless of `fade_samples`.
    let sub_corr_len = fade_samples
        .max(((0.045 * sr).round() as usize).min(musical_period_samples / 2))
        .max(16);
    let tail_center = final_end_idx.saturating_sub(fade_samples / 2);
    let head_center = final_start_idx + fade_samples / 2;
    let max_back = (sub_corr_len / 2).min(tail_center).min(head_center);
    let max_fwd = (sub_corr_len - sub_corr_len / 2)
        .min(total_frames.saturating_sub(tail_center))
        .min(total_frames.saturating_sub(head_center));
    let aligned_sub_len = max_back + max_fwd;
    let sub_tail_start = tail_center - max_back;
    let sub_head_start = head_center - max_back;
    let sub_bass_corr = compute_true_sub_bass_corr(
        &data.channels,
        sr,
        sub_tail_start,
        sub_head_start,
        aligned_sub_len,
        actual_corr,
    );

    let curve = if !raw.is_percussive && actual_corr < 0.85 {
        CrossfadeCurve::EqualPower
    } else if actual_corr >= 0.55 {
        CrossfadeCurve::ConstantGain
    } else {
        CrossfadeCurve::EqualPower
    };

    let final_crossfade_ms = ((fade_samples as f64 / sr) * 1000.0).clamp(0.0, cap_ms);
    let final_crossfade_ms = (final_crossfade_ms * 10.0).round() / 10.0;
    let final_start = final_start_idx as f64 / sr;
    let final_end = final_end_idx as f64 / sr;
    let loop_duration = ((final_end_idx - final_start_idx).saturating_sub(fade_samples)) as f64 / sr;

    let eff_phase_corr = if w_low_ncc > 0.15 {
        0.55 * actual_corr + 0.45 * sub_bass_corr as f64
    } else {
        actual_corr
    };
    let phase_score = ((eff_phase_corr + 1.0) * 0.5).clamp(0.0, 1.0);
    let duration_bonus = (loop_duration / duration.min(32.0).max(1e-6)).clamp(0.0, 1.0) * 0.015;
    let long_span_penalty = if duration > 60.0 {
        0.03 * ((loop_duration / duration.max(1e-6) - 0.55) / 0.45).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let exact_repeat = (actual_corr >= 0.93 && raw.harmony >= 0.97 && raw.timbre >= 0.95)
        || raw.vocal_hook_match >= 0.92;
    let vocal_discount = if exact_repeat {
        0.75
    } else if raw.vocal_hook_match >= 0.86 {
        0.85
    } else {
        1.0
    };
    let effective_vocal_risk = (raw.mid_vocal_cut * vocal_discount).clamp(0.0, 1.0);
    let vocal_cut_penalty = effective_vocal_risk * 0.36;

    let energy_jump_db = compute_seam_energy_jump_db(
        &data.channels,
        sr,
        tail_center,
        head_center,
    );
    let spectral_dist = compute_seam_spectral_dist(
        feat,
        head_center as f64 / sr,
        tail_center as f64 / sr,
        (1.0 - raw.timbre).clamp(0.0, 1.0) as f32,
    );
    let boundary_preroll_pen = if raw.is_percussive && s_refined < fade_samples && duration > 6.0 {
        0.04
    } else {
        0.0
    };
    let seam_spec_pen = (spectral_dist as f64 * 0.45).min(0.18);
    let quiet_body_pen = if feat.frames.len() >= 16 && feat.frames_per_sec > 0.0 {
        let mut all_rms: Vec<f64> = feat
            .frames
            .iter()
            .map(|f| f.rms_db as f64)
            .filter(|v| v.is_finite() && *v > -80.0)
            .collect();
        let fi_lo = ((final_start * feat.frames_per_sec).round() as usize)
            .min(feat.frames.len() - 1);
        let fi_hi = ((final_end * feat.frames_per_sec).round() as usize)
            .clamp(fi_lo + 1, feat.frames.len());
        if all_rms.len() >= 16 && fi_hi > fi_lo {
            all_rms.sort_by(|a, b| a.total_cmp(b));
            let p90_db = all_rms[(all_rms.len() * 90) / 100];
            let loop_mean_db = feat.frames[fi_lo..fi_hi]
                .iter()
                .map(|f| f.rms_db as f64)
                .sum::<f64>()
                / (fi_hi - fi_lo) as f64;
            0.015 * (p90_db - loop_mean_db - 4.0).clamp(0.0, 8.0)
        } else {
            0.0
        }
    } else {
        0.0
    };

    let combined = if raw.regime == AnalysisRegime::BeatlessContinuous {
        (0.27 * raw.harmony
            + 0.28 * raw.recurrence
            + 0.12 * raw.rhythm
            + 0.20 * phase_score
            + 0.13 * raw.timbre
            + duration_bonus
            - long_span_penalty
            - raw.seam_penalty
            - vocal_cut_penalty
            - seam_spec_pen
            - quiet_body_pen)
            .clamp(0.0, 1.0)
    } else {
        (0.23 * raw.harmony
            + 0.24 * raw.recurrence
            + 0.19 * raw.rhythm
            + 0.23 * phase_score
            + 0.11 * raw.timbre
            + duration_bonus
            - long_span_penalty
            - raw.seam_penalty
            - vocal_cut_penalty
            - boundary_preroll_pen
            - seam_spec_pen
            - quiet_body_pen)
            .clamp(0.0, 1.0)
    };

    let confidence = (10.0 + combined * 89.0).round().clamp(1.0, 99.0) as u8;

    let bpb = beats_per_bar.max(1) as usize;
    let bars = if raw.regime != AnalysisRegime::BeatlessContinuous && bpm > 1.0 {
        let bar_sec = (60.0 / bpm) * bpb as f64;
        let bars_exact = loop_duration / bar_sec;
        let bars_rounded = bars_exact.round();
        if bars_rounded >= 1.0 && (bars_exact - bars_rounded).abs() <= 0.18 {
            Some(bars_rounded as u32)
        } else {
            None
        }
    } else {
        None
    };

    let (bar_phase, bar_phase_err) = match (raw.start_beat, raw.end_beat) {
        (Some(sb), Some(eb)) if raw.regime != AnalysisRegime::BeatlessContinuous => (
            ((sb + bpb - (downbeat_offset % bpb)) % bpb) as u32,
            ((eb - sb) % bpb) as u32,
        ),
        _ => (0, 0),
    };

    let beat_jitter_ms = compute_beat_jitter_ms(raw, beat_times, bpm, loop_duration);

    let seam_metrics = SeamMetrics {
        sub_bass_corr,
        energy_jump_db,
        spectral_dist,
        vocal_cut_risk: effective_vocal_risk as f32,
        beat_jitter_ms,
        bar_phase_err,
    };

    EvaluatedCandidate {
        start: final_start,
        end: final_end,
        loop_duration,
        confidence,
        raw_score: combined,
        crossfade_ms: final_crossfade_ms,
        curve,
        bars,
        diagnostics: CandidateDiagnostics {
            harmony: round3(raw.harmony),
            recurrence: round3(raw.recurrence),
            rhythm: round3(raw.rhythm),
            phase: round3(phase_score),
            timbre: round3(raw.timbre),
        },
        seam_metrics,
        bar_phase,
    }
}

fn compute_true_sub_bass_corr(
    channels: &[Vec<f32>],
    sr: f64,
    tail_start: usize,
    head_start: usize,
    len: usize,
    fallback_corr: f64,
) -> f32 {
    if channels.is_empty() || len < 16 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }
    let total = channels[0].len();
    let usable = len
        .min(total.saturating_sub(tail_start))
        .min(total.saturating_sub(head_start));
    if usable < 16 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }

    let mut corr_sum = 0.0f64;
    let mut corr_min = 1.0f64;
    let mut sub_rms_max = 0.0f64;
    for ch in channels {
        let a = extract_sub_band_with_preroll(ch, sr, tail_start, usable, 20.0, 120.0);
        let b = extract_sub_band_with_preroll(ch, sr, head_start, usable, 20.0, 120.0);
        let (c, ra, rb) = pearson_and_rms(&a, &b);
        sub_rms_max = sub_rms_max.max(ra).max(rb);
        corr_sum += c;
        if c < corr_min {
            corr_min = c;
        }
    }
    if sub_rms_max < 1e-4 {
        return fallback_corr.clamp(-1.0, 1.0) as f32;
    }
    let avg = corr_sum / channels.len() as f64;
    (0.55 * corr_min + 0.45 * avg).clamp(-1.0, 1.0) as f32
}

fn compute_seam_spectral_dist(
    feat: &ExtractedFeatures,
    start_sec: f64,
    end_sec: f64,
    fallback_dist: f32,
) -> f32 {
    let n = feat.frames.len();
    if n < 4 || feat.frames_per_sec <= 0.0 {
        return fallback_dist;
    }
    let fps = feat.frames_per_sec;
    let fi_start = ((start_sec * fps).round() as usize).min(n - 1);
    let fi_end = ((end_sec * fps).round() as usize).min(n - 1);
    let win = ((0.080 * fps).round() as usize).clamp(1, 8);

    let avg_mel = |lo: usize, hi: usize| -> [f64; NUM_MELS] {
        let mut acc = [0.0f64; NUM_MELS];
        let count = (hi - lo).max(1) as f64;
        for f in &feat.frames[lo..hi] {
            for m in 0..NUM_MELS {
                acc[m] += f.mel_log[m] as f64;
            }
        }
        for v in &mut acc {
            *v /= count;
        }
        acc
    };

    let pre_back = (win / 2).min(fi_end).min(fi_start);
    let pre_fwd = (win - win / 2).min(n - fi_end).min(n - fi_start);
    let (pre_lo, pre_hi, post_lo, post_hi) = if pre_back + pre_fwd >= 1 {
        (
            fi_end - pre_back,
            fi_end + pre_fwd,
            fi_start - pre_back,
            fi_start + pre_fwd,
        )
    } else {
        let pre_lo = fi_end.saturating_sub(win);
        let pre_hi = fi_end.max(pre_lo + 1).min(n);
        let post_lo = fi_start.min(n - 1);
        let post_hi = (fi_start + win).max(post_lo + 1).min(n);
        (pre_lo, pre_hi, post_lo, post_hi)
    };

    let a = avg_mel(pre_lo, pre_hi);
    let b = avg_mel(post_lo, post_hi);

    // Shift log-mel to non-negative relative profile before cosine distance
    let mut min_v = f64::INFINITY;
    for m in 0..NUM_MELS {
        min_v = min_v.min(a[m]).min(b[m]);
    }
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for m in 0..NUM_MELS {
        let va = (a[m] - min_v).max(0.0);
        let vb = (b[m] - min_v).max(0.0);
        dot += va * vb;
        na += va * va;
        nb += vb * vb;
    }
    let denom = (na * nb).sqrt();
    if denom > 1e-9 {
        let mel_dist = (1.0 - (dot / denom).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        (0.65 * mel_dist + 0.35 * fallback_dist as f64).clamp(0.0, 1.0) as f32
    } else {
        fallback_dist
    }
}

fn compute_beat_jitter_ms(
    raw: &RawCandidate,
    beat_times: &[f64],
    bpm: f64,
    loop_duration: f64,
) -> f32 {
    if raw.regime == AnalysisRegime::BeatlessContinuous
        || !loop_duration.is_finite()
        || loop_duration <= 0.0
    {
        return 0.0;
    }

    let bpm_ibi_raw = if bpm.is_finite() && bpm > 1.0 {
        60.0 / bpm.max(30.0)
    } else {
        0.5
    };

    let (ref_ibi, boundary_phase_err_sec) =
        if let (Some(sb), Some(eb)) = (raw.start_beat, raw.end_beat) {
            if eb > sb
                && eb < beat_times.len()
                && beat_times[sb..=eb].iter().all(|v| v.is_finite())
            {
                let m = eb - sb;
                let span_dur = (beat_times[eb] - beat_times[sb]).max(1e-4);
                let span_ibi = (span_dur / m as f64).max(0.1);

                // Fit an OLS linear beat grid across [sb..=eb] so alternating or zero-mean
                // inner-beat onset scatter cancels out instead of scaling 20x with n_beats.
                let slope_ibi = if m >= 4 {
                    let count = (m + 1) as f64;
                    let mean_k = 0.5 * m as f64;
                    let mean_t = beat_times[sb..=eb].iter().sum::<f64>() / count;
                    let mut num = 0.0f64;
                    let mut den = 0.0f64;
                    for (idx, &t) in beat_times[sb..=eb].iter().enumerate() {
                        let dk = idx as f64 - mean_k;
                        num += dk * (t - mean_t);
                        den += dk * dk;
                    }
                    if den > 1e-12 {
                        (num / den).max(0.1)
                    } else {
                        span_ibi
                    }
                } else {
                    span_ibi
                };

                let bpm_aligned = [0.5 * bpm_ibi_raw, bpm_ibi_raw, 2.0 * bpm_ibi_raw]
                    .into_iter()
                    .min_by(|a, b| (a - slope_ibi).abs().total_cmp(&(b - slope_ibi).abs()))
                    .unwrap_or(bpm_ibi_raw);
                let ref_p =
                    if m < 4 && (span_ibi - bpm_aligned).abs() / bpm_aligned.max(0.1) < 0.05 {
                        0.5 * (span_ibi + bpm_aligned)
                    } else {
                        slope_ibi
                    };

                let span_err = (span_dur - m as f64 * ref_p).abs();
                (ref_p, span_err)
            } else {
                (bpm_ibi_raw, 0.0)
            }
        } else {
            (bpm_ibi_raw, 0.0)
        };

    if ref_ibi <= 1e-4 || !ref_ibi.is_finite() {
        return 0.0;
    }

    let n_beats = (loop_duration / ref_ibi).round().max(1.0);
    let dur_err_sec = (loop_duration - n_beats * ref_ibi).abs();
    ((dur_err_sec.max(boundary_phase_err_sec)) * 1000.0) as f32
}

fn compute_seam_energy_jump_db(
    channels: &[Vec<f32>],
    sr: f64,
    tail_center: usize,
    head_center: usize,
) -> f32 {
    if channels.is_empty() || channels[0].is_empty() {
        return 0.0;
    }
    let total = channels[0].len();
    let win = ((0.050 * sr).round() as usize).max(16);
    let back = (win / 2).min(tail_center).min(head_center);
    let fwd = (win - win / 2)
        .min(total.saturating_sub(tail_center))
        .min(total.saturating_sub(head_center));
    if back + fwd == 0 {
        return 0.0;
    }
    let pre_lo = tail_center - back;
    let pre_hi = tail_center + fwd;
    let post_lo = head_center - back;
    let post_hi = head_center + fwd;

    let rms_db = |lo: usize, hi: usize| -> f64 {
        let mut sq = 0.0f64;
        let mut cnt = 0usize;
        for ch in channels {
            let slice = &ch[lo..hi];
            if slice.is_empty() {
                continue;
            }
            let mean = slice.iter().map(|&s| s as f64).sum::<f64>() / slice.len() as f64;
            for &s in slice {
                let d = s as f64 - mean;
                sq += d * d;
                cnt += 1;
            }
        }
        let rms = (sq / cnt.max(1) as f64).sqrt();
        if rms > 1e-6 { 20.0 * rms.log10() } else { -120.0 }
    };

    (rms_db(pre_lo, pre_hi) - rms_db(post_lo, post_hi)).abs() as f32
}

fn round3(v: f64) -> f64 {
    if v.is_finite() {
        (v.clamp(0.0, 1.0) * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_seamless_loop_constant_gain_has_zero_bump_and_continuity() {
        let sr = 44_100u32;
        let dc = vec![0.5f32; sr as usize * 2];
        let rendered_dc = render_seamless_loop(
            &[dc.clone(), dc],
            sr,
            0.2,
            1.6,
            40.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render DC");

        for ch in &rendered_dc.channels {
            for &s in ch {
                assert!((s - 0.5).abs() < 1e-5, "unexpected DC bump: {s}");
            }
        }

        let frames = sr as usize * 2;
        let sine: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 441.0 * i as f64 / sr as f64).sin() as f32 * 0.8)
            .collect();
        let rendered_sine = render_seamless_loop(
            &[sine],
            sr,
            0.2,
            1.25,
            50.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("render sine");

        let out = &rendered_sine.channels[0];
        let max_step = out
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0f32, f32::max);
        let wrap_step = (out[0] - *out.last().unwrap()).abs();
        let expected_max_slope = (2.0 * PI * 441.0 / sr as f64) as f32 * 0.8 * 1.05;
        assert!(max_step <= expected_max_slope, "internal step too large: {max_step}");
        assert!(wrap_step <= expected_max_slope, "wrap step too large: {wrap_step}");
    }

    #[test]
    fn render_seamless_loop_equal_power_preserves_rms_on_uncorrelated_audio() {
        let sr = 44_100u32;
        let frames = sr as usize * 2;
        let mut sig = vec![0.0f32; frames];
        for (i, s) in sig.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            *s = if i < frames / 2 {
                (2.0 * PI * 500.0 * t).sin() as f32 * 0.6
            } else {
                (2.0 * PI * 500.0 * t).cos() as f32 * 0.6
            };
        }

        let rendered = render_seamless_loop(
            &[sig],
            sr,
            0.0,
            2.0,
            100.0,
            CrossfadeCurve::EqualPower,
        )
        .expect("render equal power");

        let out = &rendered.channels[0];
        let fade = rendered.fade_samples;
        let xfade_slice = &out[out.len() - fade..];
        let xfade_rms = (xfade_slice
            .iter()
            .map(|&v| (v as f64) * (v as f64))
            .sum::<f64>()
            / xfade_slice.len() as f64)
            .sqrt();
        let expected_rms = 0.6 / 2.0f64.sqrt();
        assert!(
            (xfade_rms - expected_rms).abs() < 0.03,
            "equal power RMS drifted: got {xfade_rms}, expected {expected_rms}"
        );
    }

    #[test]
    fn render_seamless_loop_dual_band_prevents_coherent_sub_bass_bump_in_equal_power() {
        let sr = 44_100u32;
        let frames = sr as usize * 3;
        let mut sig = vec![0.0f32; frames];
        // Coherent 55 Hz sub-bass + quadrature (uncorrelated) 900 Hz pad across seam
        for (i, s) in sig.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let sub = (2.0 * PI * 55.0 * t).sin() * 0.5;
            let hi = if i < frames / 2 {
                (2.0 * PI * 900.0 * t).sin() * 0.25
            } else {
                (2.0 * PI * 900.0 * t).cos() * 0.25
            };
            *s = (sub + hi) as f32;
        }
        // Loop period = 1.0 s exact (55 cycles of 55 Hz -> phase-locked sub-bass)
        let rendered = render_seamless_loop(
            &[sig],
            sr,
            0.4,
            1.6,
            200.0,
            CrossfadeCurve::EqualPower,
        )
        .expect("dual band render");
        let out = &rendered.channels[0];
        let fade = rendered.fade_samples;
        let sub_xfade = extract_sub_band_with_preroll(out, sr as f64, out.len() - fade, fade, 20.0, 120.0);
        let peak_sub = sub_xfade.iter().map(|v| v.abs()).fold(0.0f32, f32::max);
        // Full-band EqualPower would boost 0.5 -> ~0.707 (+3 dB); dual-band keeps peak near 0.5
        assert!(
            peak_sub <= 0.56,
            "dual-band failed to prevent sub-bass EqualPower bump: peak={peak_sub}"
        );
    }

    #[test]
    fn compute_seam_preview_and_snap_to_zero_crossing() {
        let sr = 44_100u32;
        let frames = sr as usize * 2;
        let sine: Vec<f32> = (0..frames)
            .map(|i| (2.0 * PI * 441.0 * i as f64 / sr as f64).sin() as f32 * 0.7)
            .collect();

        let preview = compute_seam_preview(
            &[sine.clone(), sine.clone()],
            sr,
            0.2,
            1.24,
            40.0,
            CrossfadeCurve::ConstantGain,
        )
        .expect("seam preview");

        assert_eq!(preview.tail.len(), SEAM_PREVIEW_POINTS);
        assert_eq!(preview.head.len(), SEAM_PREVIEW_POINTS);
        assert_eq!(preview.blended.len(), SEAM_PREVIEW_POINTS);
        assert!(preview.crossfade_start_ratio > 0.0);
        assert!(preview.crossfade_end_ratio < 1.0);
        assert!(preview.crossfade_end_ratio > preview.crossfade_start_ratio);
        assert!(preview.phase_correlation > 0.95);
        assert!(preview.seam_continuity > 0.90);
        assert!((preview.loop_duration - 1.0).abs() < 1e-3);

        let snapped = snap_to_zero_crossing(&[sine.clone()], sr, 0.5005);
        assert!((snapped - 0.5005).abs() <= 0.0155);
        let idx = (snapped * sr as f64).round() as usize;
        assert!(sine[idx - 1] <= 0.0 && sine[idx] > 0.0);

        // Verify DC-biased signal still finds true center rising crossing instead of getting stuck
        let biased: Vec<f32> = sine.iter().map(|&v| v + 0.35).collect();
        let snapped_dc = snap_to_zero_crossing(&[biased.clone()], sr, 0.5005);
        let idx_dc = (snapped_dc * sr as f64).round() as usize;
        assert!(
            (biased[idx_dc] - 0.35).abs() < 0.08,
            "DC-removed snap missed center crossing: val={}",
            biased[idx_dc]
        );
    }

    #[test]
    fn seam_metrics_avoid_fade_offset_and_pre_kick_inflation() {
        use std::sync::atomic::AtomicBool;

        let sr = 44_100u32;
        let frames = sr as usize * 8;
        let mut sig = vec![0.0f32; frames];
        // Periodic 120 BPM kick at 0.5s intervals with quiet pre-kick gap
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            let in_beat = t % 0.5;
            let kick = if in_beat < 0.18 {
                (2.0 * PI * (55.0 + 95.0 * (-in_beat * 45.0).exp()) * in_beat).sin()
                    * (-in_beat * 22.0).exp()
                    * 0.7
            } else {
                0.0
            };
            let pad = (2.0 * PI * 220.0 * t).sin() * 0.03;
            sig[i] = (kick + pad) as f32;
        }

        let audio = AudioData {
            channels: vec![sig.clone(), sig],
            sample_rate: sr,
            duration: 8.0,
            file_name: "kick.wav".to_string(),
            file_path: "kick.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let cancel = AtomicBool::new(false);
        let pre = crate::dsp::features::precondition_audio(&audio.channels, sr);
        let feat = crate::dsp::features::extract_features(&pre, &cancel).expect("features");

        let raw_matched = RawCandidate {
            start_sec: 2.0,
            end_sec: 6.0,
            start_beat: Some(4),
            end_beat: Some(12),
            regime: AnalysisRegime::Metered,
            musical_score: 0.95,
            harmony: 0.99,
            timbre: 0.99,
            recurrence: 0.99,
            rhythm: 0.99,
            seam_penalty: 0.0,
            mid_vocal_cut: 0.0,
            vocal_hook_match: 1.0,
            duration_sec: 4.0,
            is_percussive: true,
        };
        let beats: Vec<f64> = (0..16).map(|b| b as f64 * 0.5).collect();
        let eval_matched =
            refine_and_score_candidate(&audio, &feat, &raw_matched, &beats, 120.0, 4, 0, None);
        assert!(
            eval_matched.seam_metrics.energy_jump_db <= 1.0,
            "percussive matched seam inflated energy_jump_db: {}",
            eval_matched.seam_metrics.energy_jump_db
        );
        assert!(
            eval_matched.seam_metrics.spectral_dist <= 0.15,
            "percussive matched seam inflated spectral_dist: {}",
            eval_matched.seam_metrics.spectral_dist
        );

        // Verify genuine energy jump still registers strongly
        let mut quiet_tail_sig = audio.channels[0].clone();
        for s in &mut quiet_tail_sig[sr as usize * 5..] {
            *s *= 0.25; // -12 dB drop before end boundary
        }
        let mismatched_audio = AudioData {
            channels: vec![quiet_tail_sig.clone(), quiet_tail_sig],
            ..audio
        };
        let pre_mis = crate::dsp::features::precondition_audio(&mismatched_audio.channels, sr);
        let feat_mis =
            crate::dsp::features::extract_features(&pre_mis, &cancel).expect("features mis");
        let eval_mis = refine_and_score_candidate(
            &mismatched_audio,
            &feat_mis,
            &raw_matched,
            &beats,
            120.0,
            4,
            0,
            None,
        );
        assert!(
            eval_mis.seam_metrics.energy_jump_db >= 6.0,
            "mismatched seam should report large energy_jump_db, got {}",
            eval_mis.seam_metrics.energy_jump_db
        );
    }

    #[test]
    fn render_seamless_loop_removes_dc_on_ac_signal_while_preserving_pure_dc() {
        let sr = 44_100u32;
        let frames = sr as usize * 3;
        let ch0: Vec<f32> = (0..frames)
            .map(|i| {
                let t = i as f64 / sr as f64;
                ((2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 220.0 * t).sin() * 0.15 + 0.18)
                    as f32
            })
            .collect();
        let ch1: Vec<f32> = (0..frames)
            .map(|i| {
                let t = i as f64 / sr as f64;
                ((2.0 * PI * 55.0 * t).sin() * 0.25 + (2.0 * PI * 220.0 * t).sin() * 0.15 - 0.12)
                    as f32
            })
            .collect();

        let rendered = render_seamless_loop(
            &[ch0.clone(), ch1.clone()],
            sr,
            0.5,
            2.5,
            40.0,
            CrossfadeCurve::EqualPower,
        )
        .expect("dc-biased ac render");
        for ch in &rendered.channels {
            let mean = ch.iter().map(|&v| v as f64).sum::<f64>() / ch.len() as f64;
            assert!(mean.abs() < 0.005, "AC DC offset not removed: mean={mean}");
        }

        let preview = compute_seam_preview(
            &[ch0, ch1],
            sr,
            0.5,
            2.5,
            40.0,
            CrossfadeCurve::EqualPower,
        )
        .expect("dc-biased preview");
        let p_mean = preview.blended.iter().map(|&v| v as f64).sum::<f64>()
            / preview.blended.len().max(1) as f64;
        assert!(p_mean.abs() < 0.05, "preview retained large DC mean: {p_mean}");
    }

    #[test]
    fn stage5_enforces_sub_bass_min_fade_and_long_span_penalty() {
        use std::sync::atomic::AtomicBool;

        let sr = 44_100u32;
        let frames = sr as usize * 8;
        let mut sig = vec![0.0f32; frames];
        // Continuous 55 Hz sub-bass + 120 BPM kick with quiet pre-kick pocket
        for i in 0..frames {
            let t = i as f64 / sr as f64;
            let in_beat = t % 0.5;
            let kick = if in_beat < 0.16 {
                (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                    * (-in_beat * 24.0).exp()
                    * 0.55
            } else {
                0.0
            };
            let sub = (2.0 * PI * 55.0 * t).sin() * 0.30;
            sig[i] = (kick + sub) as f32;
        }
        let audio = AudioData {
            channels: vec![sig.clone(), sig],
            sample_rate: sr,
            duration: 8.0,
            file_name: "sub_kick.wav".to_string(),
            file_path: "sub_kick.wav".to_string(),
            bit_depth: Some(32),
            format_label: "WAV".to_string(),
        };
        let cancel = AtomicBool::new(false);
        let pre = crate::dsp::features::precondition_audio(&audio.channels, sr);
        let feat = crate::dsp::features::extract_features(&pre, &cancel).expect("features");
        let raw = RawCandidate {
            start_sec: 2.0,
            end_sec: 6.0,
            start_beat: Some(4),
            end_beat: Some(12),
            regime: AnalysisRegime::Metered,
            musical_score: 0.95,
            harmony: 0.98,
            timbre: 0.98,
            recurrence: 0.98,
            rhythm: 0.98,
            seam_penalty: 0.0,
            mid_vocal_cut: 0.0,
            vocal_hook_match: 1.0,
            duration_sec: 4.0,
            is_percussive: true,
        };
        let beats: Vec<f64> = (0..16).map(|b| b as f64 * 0.5).collect();
        let eval = refine_and_score_candidate(&audio, &feat, &raw, &beats, 120.0, 4, 0, None);
        assert!(
            eval.crossfade_ms >= 20.0,
            "sub-bass percussive seam should enforce >= 20 ms fade, got {}",
            eval.crossfade_ms
        );
        assert!(
            eval.seam_metrics.sub_bass_corr >= 0.75,
            "sub_bass_corr degraded: {}",
            eval.seam_metrics.sub_bass_corr
        );
    }

    #[test]
    fn compute_beat_jitter_ms_ignores_inner_scatter_and_catches_off_grid() {
        let base_ibi = 60.0 / 108.0;
        let mut beats_5_4 = Vec::with_capacity(32);
        for k in 0..32usize {
            let scatter = if k > 4 && k < 24 {
                if k % 2 == 0 { -0.015 } else { 0.015 }
            } else {
                0.0
            };
            beats_5_4.push(k as f64 * base_ibi + scatter);
        }
        let raw_5_4 = RawCandidate {
            start_sec: beats_5_4[4],
            end_sec: beats_5_4[24],
            start_beat: Some(4),
            end_beat: Some(24),
            regime: AnalysisRegime::Metered,
            musical_score: 0.95,
            harmony: 0.98,
            timbre: 0.98,
            recurrence: 0.98,
            rhythm: 0.98,
            seam_penalty: 0.0,
            mid_vocal_cut: 0.0,
            vocal_hook_match: 1.0,
            duration_sec: 20.0 * base_ibi,
            is_percussive: true,
        };
        let jitter_5_4 = compute_beat_jitter_ms(&raw_5_4, &beats_5_4, 107.9, 11.1110);
        assert!(
            jitter_5_4 < 12.0,
            "5/4 exact 20-beat loop with ±15ms inner scatter should yield < 12 ms jitter, got {jitter_5_4}"
        );

        let eighth_ibi = 60.0 / 165.0;
        let beats_11_8: Vec<f64> = (0..52usize)
            .map(|k| {
                let scatter = if k > 2 && k < 46 {
                    if k % 2 == 0 { -0.013 } else { 0.013 }
                } else {
                    0.0
                };
                k as f64 * eighth_ibi + scatter
            })
            .collect();
        let raw_11_8 = RawCandidate {
            start_beat: Some(2),
            end_beat: Some(46),
            duration_sec: 16.0,
            ..raw_5_4.clone()
        };
        let jitter_11_8 = compute_beat_jitter_ms(&raw_11_8, &beats_11_8, 82.4, 16.000);
        assert!(
            jitter_11_8 < 12.0,
            "11/8 exact 44-eighth loop with ±13ms inner scatter should yield < 12 ms jitter, got {jitter_11_8}"
        );

        let jitter_off_dur = compute_beat_jitter_ms(&raw_5_4, &beats_5_4, 108.0, 11.1111 + 0.045);
        assert!(
            jitter_off_dur > 25.0,
            "off-grid loop duration (+45 ms) should yield > 25 ms jitter, got {jitter_off_dur}"
        );

        let mut mistimed_beats = beats_5_4.clone();
        mistimed_beats[24] += 0.045;
        let jitter_off_boundary = compute_beat_jitter_ms(
            &raw_5_4,
            &mistimed_beats,
            108.0,
            mistimed_beats[24] - mistimed_beats[4],
        );
        assert!(
            jitter_off_boundary > 25.0,
            "mistimed boundary beat (+45 ms) should yield > 25 ms jitter, got {jitter_off_boundary}"
        );

        let raw_unaligned = RawCandidate {
            start_beat: None,
            end_beat: None,
            ..raw_5_4
        };
        let jitter_unaligned = compute_beat_jitter_ms(&raw_unaligned, &beats_5_4, 120.0, 4.045);
        assert!(
            jitter_unaligned > 25.0,
            "unaligned off-grid duration should yield > 25 ms jitter, got {jitter_unaligned}"
        );
    }

    #[test]
    fn low_sample_rate_biquad_and_analysis_do_not_panic() {
        use std::sync::atomic::AtomicBool;

        for sr in [0.0f64, 1.0, 2.0, 10.0, 22.0] {
            let mut lp = Biquad2::lowpass(150.0, sr);
            let mut hp = Biquad2::highpass(20.0, sr);
            let y_lp = lp.process(0.5);
            let y_hp = hp.process(0.5);
            assert!(y_lp.is_finite() && y_hp.is_finite());
        }

        let sr = 10u32;
        for frames in [100usize, 2500] {
            let sig: Vec<f32> = (0..frames)
                .map(|i| ((i as f64 * 0.4).sin() * 0.5) as f32)
                .collect();
            let pre = crate::dsp::features::precondition_audio(&[sig.clone(), sig.clone()], sr);
            assert!(pre.mono.iter().all(|v| v.is_finite()));

            let audio = AudioData {
                channels: vec![sig.clone(), sig],
                sample_rate: sr,
                duration: frames as f64 / sr as f64,
                file_name: "low_sr.wav".to_string(),
                file_path: "low_sr.wav".to_string(),
                bit_depth: Some(32),
                format_label: "WAV".to_string(),
            };
            let cancel = AtomicBool::new(false);
            let res = crate::dsp::find_musical_loops_with_config(
                &audio,
                &crate::dsp::AnalysisConfig::default(),
                &cancel,
                &|_, _| {},
            )
            .expect("low sample rate analysis should not fail");
            assert!(!res.candidates.is_empty());
            for c in &res.candidates {
                assert!(c.seam_metrics.beat_jitter_ms.is_finite());
                assert!(c.seam_metrics.sub_bass_corr.is_finite());
            }
        }
    }

    #[test]
    fn render_and_preview_sanitize_non_finite_samples() {
        let sr = 44_100u32;
        let frames = sr as usize * 3;
        let mut ch0: Vec<f32> = (0..frames)
            .map(|i| {
                let t = i as f64 / sr as f64;
                ((2.0 * PI * 55.0 * t).sin() * 0.4 + (2.0 * PI * 220.0 * t).sin() * 0.2) as f32
            })
            .collect();
        let mut ch1 = ch0.clone();

        // Inject NaN / +Inf / -Inf in head crossfade, body, and tail crossfade regions
        ch0[18_000] = f32::NAN;
        ch0[44_100] = f32::INFINITY;
        ch0[88_000] = f32::NEG_INFINITY;
        ch1[18_050] = f32::NEG_INFINITY;
        ch1[50_000] = f32::NAN;
        ch1[88_100] = f32::INFINITY;

        let channels = vec![ch0, ch1];
        for curve in [CrossfadeCurve::EqualPower, CrossfadeCurve::ConstantGain] {
            let rendered =
                render_seamless_loop(&channels, sr, 0.4, 2.0, 120.0, curve).expect("render");
            assert!(
                rendered
                    .channels
                    .iter()
                    .all(|ch| ch.iter().all(|v| v.is_finite())),
                "rendered output contained non-finite samples for {curve:?}"
            );

            let preview =
                compute_seam_preview(&channels, sr, 0.4, 2.0, 120.0, curve).expect("preview");
            assert!(preview.tail.iter().all(|v| v.is_finite()));
            assert!(preview.head.iter().all(|v| v.is_finite()));
            assert!(preview.blended.iter().all(|v| v.is_finite()));
            assert!(preview.phase_correlation.is_finite());
            assert!(preview.seam_continuity.is_finite());
            assert!(preview.loop_duration.is_finite());
        }
    }
}
