use crate::dsp::biquad::Biquad;
pub(super) use crate::model::finite_or_zero as sanitize_f32;

pub(super) const DUAL_BAND_CROSSOVER_HZ: f64 = 150.0;
pub(super) const SUB_BASS_LOW_HZ: f64 = 20.0;
pub(super) const SUB_BASS_HIGH_HZ: f64 = 120.0;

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
