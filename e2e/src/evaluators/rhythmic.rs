use super::filters::{
    EvalBiquad, is_valid_planar, min_window_rms, mono_mix, rms_slice, zero_phase_biquad_2stage,
};
use super::spectral::{
    band_rms_500_3400, band_rms_range, compare_log_profiles, compare_spectral_range,
    compare_spectral_slices, compare_spectral_slices_with_min, infer_beats_per_bar,
    log_band_profile, shifted_ref_end, welch_power_spectrum,
};
use super::sub_bass::compare_rms_windows;
use super::types::SpectralDistanceMetrics;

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
pub(super) struct DirectSeamMetrics {
    pub(super) rms_100_db: f64,
    pub(super) vocal_shape_db: f64,
    pub(super) full_shape_db: f64,
}

pub(super) struct RhythmicRefQuery<'a> {
    pub(super) channels: &'a [Vec<f32>],
    pub(super) sample_rate: u32,
    pub(super) bpm: f64,
    pub(super) beats_per_bar: Option<u32>,
    pub(super) fade_samples_hint: Option<usize>,
    pub(super) max_rms_jump_100ms_db: f64,
    pub(super) direct: DirectSeamMetrics,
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
        let max_w100 = (n / 2).max(1);
        let min_w100 = 2usize.min(max_w100);
        let w_100 = ((WINDOW_100MS_SEC * sr as f64).round() as usize).clamp(min_w100, max_w100);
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

pub(super) fn rhythmic_downbeat_reference_metrics(query: RhythmicRefQuery<'_>) -> (f64, f64, f64) {
    if !query.bpm.is_finite()
        || query.bpm <= 0.0
        || !is_valid_planar(query.channels, 64, query.sample_rate)
    {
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
