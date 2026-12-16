use super::filters::sanitize_f32;

#[derive(Debug, Clone, Copy)]
pub(super) struct CorrRms {
    pub corr: f64,
    pub rms_a: f64,
    pub rms_b: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct OverlapContinuity {
    pub avg_corr: f64,
    pub worst_corr: f64,
    pub rms_match: f64,
    pub edge_smoothness: f64,
}

struct CorrMoments {
    raw_rms_a: f64,
    raw_rms_b: f64,
    mean_a: f64,
    mean_b: f64,
    num: f64,
    den_a: f64,
    den_b: f64,
    nf: f64,
}

pub(super) fn compute_overlap_continuity(
    channels: &[Vec<f32>],
    tail_start: usize,
    head_start: usize,
    len: usize,
    body_end_idx: usize,
    body_start_idx: usize,
) -> OverlapContinuity {
    let perfect = OverlapContinuity {
        avg_corr: 1.0,
        worst_corr: 1.0,
        rms_match: 1.0,
        edge_smoothness: 1.0,
    };
    if channels.is_empty() || len == 0 {
        return perfect;
    }
    let total_frames = channels[0].len();
    let usable_len = len
        .min(total_frames.saturating_sub(tail_start))
        .min(total_frames.saturating_sub(head_start));
    if usable_len == 0 {
        return perfect;
    }

    let mut sum_corr = 0.0f64;
    let mut worst_corr = 1.0f64;
    let mut sum_rms_tail = 0.0f64;
    let mut sum_rms_head = 0.0f64;
    let mut edge_err_sum = 0.0f64;

    for ch in channels {
        let a = &ch[tail_start..tail_start + usable_len];
        let b = &ch[head_start..head_start + usable_len];
        let stats = pearson_and_rms(a, b);
        sum_corr += stats.corr;
        if stats.corr < worst_corr {
            worst_corr = stats.corr;
        }
        sum_rms_tail += stats.rms_a;
        sum_rms_head += stats.rms_b;

        let local_scale = (stats.rms_a + stats.rms_b).max(1e-4);
        let jump_start =
            if body_end_idx > 0 && body_end_idx < total_frames && tail_start < total_frames {
                (sanitize_f32(ch[body_end_idx - 1]) - sanitize_f32(ch[tail_start])).abs() as f64
            } else {
                0.0
            };
        let jump_end = if body_start_idx < total_frames {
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

    OverlapContinuity {
        avg_corr,
        worst_corr,
        rms_match,
        edge_smoothness,
    }
}

#[inline]
fn silence_corr_rms(raw_rms_a: f64, raw_rms_b: f64) -> Option<CorrRms> {
    if raw_rms_a < 1e-6 && raw_rms_b < 1e-6 {
        Some(CorrRms {
            corr: 1.0,
            rms_a: raw_rms_a,
            rms_b: raw_rms_b,
        })
    } else if raw_rms_a < 1e-6 || raw_rms_b < 1e-6 {
        Some(CorrRms {
            corr: 0.0,
            rms_a: raw_rms_a,
            rms_b: raw_rms_b,
        })
    } else {
        None
    }
}

#[inline]
fn finalize_corr_rms(m: CorrMoments) -> CorrRms {
    let denom = (m.den_a * m.den_b).sqrt();
    let (corr, rms_a, rms_b) = if denom > 1e-12 {
        (
            (m.num / denom).clamp(-1.0, 1.0),
            (m.den_a / m.nf).sqrt(),
            (m.den_b / m.nf).sqrt(),
        )
    } else if (m.mean_a - m.mean_b).abs() < 1e-5 {
        (1.0, m.raw_rms_a, m.raw_rms_b)
    } else if m.mean_a * m.mean_b > 0.0 {
        (0.8, m.raw_rms_a, m.raw_rms_b)
    } else {
        (-0.5, m.raw_rms_a, m.raw_rms_b)
    };
    CorrRms { corr, rms_a, rms_b }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FixedWindowStats {
    sum_b: f64,
    raw_rms_b: f64,
    mean_b: f64,
    den_b: f64,
    fast_ok: bool,
}

impl FixedWindowStats {
    pub(super) fn from_slice(b: &[f32]) -> Self {
        let n = b.len();
        if n == 0 {
            return Self {
                sum_b: 0.0,
                raw_rms_b: 0.0,
                mean_b: 0.0,
                den_b: 0.0,
                fast_ok: false,
            };
        }
        let nf = n as f64;
        let (sum_b, sq_b) = sum_and_sq_4x(b);
        if !sum_b.is_finite() || !sq_b.is_finite() {
            return Self {
                sum_b,
                raw_rms_b: 0.0,
                mean_b: 0.0,
                den_b: 0.0,
                fast_ok: false,
            };
        }
        let raw_rms_b = (sq_b / nf).sqrt();
        let mean_b = sum_b / nf;
        let den_b = sq_b - nf * mean_b * mean_b;
        let fast_ok = raw_rms_b >= 1e-6 && den_b > 1e-8 * sq_b;
        Self {
            sum_b,
            raw_rms_b,
            mean_b,
            den_b,
            fast_ok,
        }
    }
}

#[inline]
fn sum_and_sq_4x(slice: &[f32]) -> (f64, f64) {
    let (mut s0, mut s1, mut s2, mut s3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut q0, mut q1, mut q2, mut q3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (chunks, rem) = slice.as_chunks::<4>();
    for c in chunks {
        let (v0, v1, v2, v3) = (c[0] as f64, c[1] as f64, c[2] as f64, c[3] as f64);
        s0 += v0;
        s1 += v1;
        s2 += v2;
        s3 += v3;
        q0 += v0 * v0;
        q1 += v1 * v1;
        q2 += v2 * v2;
        q3 += v3 * v3;
    }
    let mut sum = (s0 + s1) + (s2 + s3);
    let mut sq = (q0 + q1) + (q2 + q3);
    for &raw in rem {
        let v = raw as f64;
        sum += v;
        sq += v * v;
    }
    (sum, sq)
}

/// Computes single-slice AC RMS (matching `pearson_and_rms(slice, slice).rms_a` without redundant work).
pub(super) fn ac_rms_f32(slice: &[f32]) -> f64 {
    let n = slice.len();
    if n == 0 {
        return 0.0;
    }
    let nf = n as f64;
    let (sum, sq) = sum_and_sq_4x(slice);
    if !sum.is_finite() || !sq.is_finite() {
        return ac_rms_f32_safe(slice);
    }
    let raw_rms = (sq / nf).sqrt();
    if raw_rms < 1e-6 {
        return raw_rms;
    }
    let mean = sum / nf;
    let den = sq - nf * mean * mean;
    if den <= 1e-8 * sq {
        return ac_rms_f32_safe(slice);
    }
    if den > 1e-12 {
        (den / nf).sqrt()
    } else {
        raw_rms
    }
}

#[cold]
fn ac_rms_f32_safe(slice: &[f32]) -> f64 {
    let n = slice.len();
    if n == 0 {
        return 0.0;
    }
    let nf = n as f64;
    let mut sum = 0.0f64;
    let mut sq = 0.0f64;
    for &raw in slice {
        let v = sanitize_f32(raw) as f64;
        sum += v;
        sq += v * v;
    }
    let raw_rms = (sq / nf).sqrt();
    if raw_rms < 1e-6 {
        return raw_rms;
    }
    let mean = sum / nf;
    let mut den = 0.0f64;
    for &raw in slice {
        let d = sanitize_f32(raw) as f64 - mean;
        den += d * d;
    }
    if den > 1e-12 {
        (den / nf).sqrt()
    } else {
        raw_rms
    }
}

pub(super) fn pearson_with_fixed_b(a: &[f32], b: &[f32], fb: &FixedWindowStats) -> CorrRms {
    let n = a.len().min(b.len());
    if n == 0 {
        return CorrRms {
            corr: 1.0,
            rms_a: 0.0,
            rms_b: 0.0,
        };
    }
    if !fb.fast_ok {
        return pearson_and_rms(a, b);
    }
    let a = &a[..n];
    let b = &b[..n];
    let nf = n as f64;

    let (mut sa0, mut sa1, mut sa2, mut sa3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut qa0, mut qa1, mut qa2, mut qa3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut d0, mut d1, mut d2, mut d3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (ca_chunks, ra_rem) = a.as_chunks::<4>();
    let (cb_chunks, rb_rem) = b.as_chunks::<4>();
    for (ca, cb) in ca_chunks.iter().zip(cb_chunks.iter()) {
        let (a0, a1, a2, a3) = (ca[0] as f64, ca[1] as f64, ca[2] as f64, ca[3] as f64);
        let (b0, b1, b2, b3) = (cb[0] as f64, cb[1] as f64, cb[2] as f64, cb[3] as f64);
        sa0 += a0;
        sa1 += a1;
        sa2 += a2;
        sa3 += a3;
        qa0 += a0 * a0;
        qa1 += a1 * a1;
        qa2 += a2 * a2;
        qa3 += a3 * a3;
        d0 += a0 * b0;
        d1 += a1 * b1;
        d2 += a2 * b2;
        d3 += a3 * b3;
    }
    let mut sum_a = (sa0 + sa1) + (sa2 + sa3);
    let mut sq_a = (qa0 + qa1) + (qa2 + qa3);
    let mut dot = (d0 + d1) + (d2 + d3);
    for (&ra, &rb) in ra_rem.iter().zip(rb_rem.iter()) {
        let va = ra as f64;
        let vb = rb as f64;
        sum_a += va;
        sq_a += va * va;
        dot += va * vb;
    }

    if !(sum_a.is_finite() && sq_a.is_finite() && dot.is_finite()) {
        return pearson_and_rms_safe(a, b);
    }

    let raw_rms_a = (sq_a / nf).sqrt();
    if let Some(silent) = silence_corr_rms(raw_rms_a, fb.raw_rms_b) {
        return silent;
    }

    let mean_a = sum_a / nf;
    let den_a = sq_a - nf * mean_a * mean_a;
    if den_a <= 1e-8 * sq_a {
        return pearson_and_rms_safe(a, b);
    }

    let num = dot - mean_a * fb.sum_b;
    finalize_corr_rms(CorrMoments {
        raw_rms_a,
        raw_rms_b: fb.raw_rms_b,
        mean_a,
        mean_b: fb.mean_b,
        num,
        den_a,
        den_b: fb.den_b,
        nf,
    })
}

pub(super) fn pearson_and_rms(a: &[f32], b: &[f32]) -> CorrRms {
    let n = a.len().min(b.len());
    if n == 0 {
        return CorrRms {
            corr: 1.0,
            rms_a: 0.0,
            rms_b: 0.0,
        };
    }
    let a = &a[..n];
    let b = &b[..n];
    let nf = n as f64;

    let (mut sa0, mut sa1, mut sa2, mut sa3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut sb0, mut sb1, mut sb2, mut sb3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut qa0, mut qa1, mut qa2, mut qa3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut qb0, mut qb1, mut qb2, mut qb3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (mut d0, mut d1, mut d2, mut d3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (ca_chunks, ra_rem) = a.as_chunks::<4>();
    let (cb_chunks, rb_rem) = b.as_chunks::<4>();
    for (ca, cb) in ca_chunks.iter().zip(cb_chunks.iter()) {
        let (a0, a1, a2, a3) = (ca[0] as f64, ca[1] as f64, ca[2] as f64, ca[3] as f64);
        let (b0, b1, b2, b3) = (cb[0] as f64, cb[1] as f64, cb[2] as f64, cb[3] as f64);
        sa0 += a0;
        sa1 += a1;
        sa2 += a2;
        sa3 += a3;
        sb0 += b0;
        sb1 += b1;
        sb2 += b2;
        sb3 += b3;
        qa0 += a0 * a0;
        qa1 += a1 * a1;
        qa2 += a2 * a2;
        qa3 += a3 * a3;
        qb0 += b0 * b0;
        qb1 += b1 * b1;
        qb2 += b2 * b2;
        qb3 += b3 * b3;
        d0 += a0 * b0;
        d1 += a1 * b1;
        d2 += a2 * b2;
        d3 += a3 * b3;
    }
    let mut sum_a = (sa0 + sa1) + (sa2 + sa3);
    let mut sum_b = (sb0 + sb1) + (sb2 + sb3);
    let mut sq_a = (qa0 + qa1) + (qa2 + qa3);
    let mut sq_b = (qb0 + qb1) + (qb2 + qb3);
    let mut dot = (d0 + d1) + (d2 + d3);
    for (&ra, &rb) in ra_rem.iter().zip(rb_rem.iter()) {
        let va = ra as f64;
        let vb = rb as f64;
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
    if let Some(silent) = silence_corr_rms(raw_rms_a, raw_rms_b) {
        return silent;
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let den_a = sq_a - nf * mean_a * mean_a;
    let den_b = sq_b - nf * mean_b * mean_b;
    if den_a <= 1e-8 * sq_a || den_b <= 1e-8 * sq_b {
        return pearson_and_rms_safe(a, b);
    }

    let num = dot - nf * mean_a * mean_b;
    finalize_corr_rms(CorrMoments {
        raw_rms_a,
        raw_rms_b,
        mean_a,
        mean_b,
        num,
        den_a,
        den_b,
        nf,
    })
}

#[cold]
fn pearson_and_rms_safe(a: &[f32], b: &[f32]) -> CorrRms {
    let n = a.len().min(b.len());
    if n == 0 {
        return CorrRms {
            corr: 1.0,
            rms_a: 0.0,
            rms_b: 0.0,
        };
    }
    let nf = n as f64;
    let mut sum_a = 0.0f64;
    let mut sum_b = 0.0f64;
    let mut sq_a = 0.0f64;
    let mut sq_b = 0.0f64;
    for (&ra, &rb) in a[..n].iter().zip(b[..n].iter()) {
        let va = sanitize_f32(ra) as f64;
        let vb = sanitize_f32(rb) as f64;
        sum_a += va;
        sum_b += vb;
        sq_a += va * va;
        sq_b += vb * vb;
    }
    let raw_rms_a = (sq_a / nf).sqrt();
    let raw_rms_b = (sq_b / nf).sqrt();
    if let Some(silent) = silence_corr_rms(raw_rms_a, raw_rms_b) {
        return silent;
    }

    let mean_a = sum_a / nf;
    let mean_b = sum_b / nf;
    let mut num = 0.0f64;
    let mut den_a = 0.0f64;
    let mut den_b = 0.0f64;
    for (&ra, &rb) in a[..n].iter().zip(b[..n].iter()) {
        let da = sanitize_f32(ra) as f64 - mean_a;
        let db = sanitize_f32(rb) as f64 - mean_b;
        num += da * db;
        den_a += da * da;
        den_b += db * db;
    }

    finalize_corr_rms(CorrMoments {
        raw_rms_a,
        raw_rms_b,
        mean_a,
        mean_b,
        num,
        den_a,
        den_b,
        nf,
    })
}
