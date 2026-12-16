use std::f64::consts::PI;
use std::sync::Arc;

use rustfft::{Fft, FftPlanner, num_complex::Complex};

use super::filterbank::{
    HPSS_BASE_HZ, HPSS_BINS, HpssProjBin, build_dct_matrix, build_hpss_projection,
    build_mel_filterbank, compute_log_band_edges,
};
use crate::dsp::types::{NUM_BANDS, NUM_CONTRAST, NUM_MELS, NUM_MFCC};

#[derive(Debug, Clone, Copy, Default)]
pub(super) struct FormantInvariants {
    pub e_freq: [f64; 7],
    pub h_idx: [f64; 8],
    pub b_voc: [f64; 6],
}

// Mean squared power of a periodic Hann window: integral_0^1 (0.5 - 0.5 cos(2*pi*t))^2 dt = 3/8.
pub(super) const HANN_COHERENT_POWER: f64 = 0.375;
pub(super) const MEL_ENERGY_FLOOR: f64 = 1e-10;
// Natural log of MEL_ENERGY_FLOOR (ln(1e-10) ~= -23.02585).
pub(super) const LN_ENERGY_FLOOR: f32 = -23.02585;

pub(super) const HTK_DELTA_WINDOW: isize = 2;
// HTK regression denominator for N = 2: 2 * sum_{n=1..=N} n^2 = 2 * (1 + 4) = 10.
pub(super) const HTK_DELTA_DENOM: f64 = 10.0;

pub(super) struct SharedRealFftPlan {
    half: usize,
    fft: Arc<dyn Fft<f32>>,
    twiddles: Arc<[Complex<f32>]>,
    scratch_len: usize,
}

impl SharedRealFftPlan {
    pub(super) fn new(planner: &mut FftPlanner<f32>, n: usize) -> Self {
        let half = n / 2;
        let fft = planner.plan_fft_forward(half);
        let scratch_len = fft.get_inplace_scratch_len();
        let twiddles: Vec<Complex<f32>> = (0..half)
            .map(|k| {
                let angle = -2.0 * PI * k as f64 / n as f64;
                Complex::new(angle.cos() as f32, angle.sin() as f32)
            })
            .collect();
        Self {
            half,
            fft,
            twiddles: Arc::from(twiddles),
            scratch_len,
        }
    }
}

pub(super) struct RealFftWorker {
    half: usize,
    fft: Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    buf: Vec<Complex<f32>>,
    twiddles: Arc<[Complex<f32>]>,
    out: Vec<Complex<f32>>,
}

impl RealFftWorker {
    pub(super) fn from_plan(plan: &SharedRealFftPlan) -> Self {
        Self {
            half: plan.half,
            fft: Arc::clone(&plan.fft),
            scratch: vec![Complex::new(0.0, 0.0); plan.scratch_len],
            buf: vec![Complex::new(0.0, 0.0); plan.half],
            twiddles: Arc::clone(&plan.twiddles),
            out: vec![Complex::new(0.0, 0.0); plan.half + 1],
        }
    }

    pub(super) fn forward(&mut self, windowed_real: &[f32]) -> &[Complex<f32>] {
        let (pairs, _) = windowed_real.as_chunks::<2>();
        for (dst, pair) in self.buf.iter_mut().zip(pairs.iter()) {
            *dst = Complex::new(pair[0], pair[1]);
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);

        let half = self.half;
        let z0 = self.buf[0];
        self.out[0] = Complex::new(z0.re + z0.im, 0.0);
        self.out[half] = Complex::new(z0.re - z0.im, 0.0);

        let buf = &self.buf;
        let twiddles = &self.twiddles;
        let out = &mut self.out;
        for k in 1..half {
            let a = buf[k];
            let b = buf[half - k].conj();
            let even = Complex::new(0.5 * (a.re + b.re), 0.5 * (a.im + b.im));
            let diff = a - b;
            let odd = Complex::new(0.5 * diff.im, -0.5 * diff.re);
            out[k] = even + twiddles[k] * odd;
        }
        &self.out
    }
}

#[inline]
pub(super) fn complex_norm_f64(c: Complex<f32>) -> f64 {
    (c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64).sqrt()
}

#[inline]
pub(super) fn spec_power(spec: &[Complex<f32>], out: &mut [f64]) {
    for (dst, c) in out.iter_mut().zip(spec.iter()) {
        *dst = c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64;
    }
}

pub(crate) fn main_frame_size(sample_rate: u32) -> usize {
    if sample_rate >= 352_800 {
        16_384
    } else if sample_rate >= 176_400 {
        8192
    } else if sample_rate >= 88_200 {
        4096
    } else {
        2048
    }
}

pub(super) fn hann_window(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos() as f32)
        .collect()
}

pub(super) fn bin_frequencies(half: usize, sr: f64, frame_size: usize) -> Vec<f64> {
    (0..half)
        .map(|k| k as f64 * sr / frame_size as f64)
        .collect()
}

pub(super) fn bin_range_half_open(bin_freq: &[f64], f_lo: f64, f_hi: f64) -> (usize, usize) {
    let mut lo = bin_freq.len();
    let mut hi = 1usize;
    for (k, &f) in bin_freq.iter().enumerate().skip(1) {
        if f >= f_lo && f < f_hi {
            if lo == bin_freq.len() {
                lo = k;
            }
            hi = k + 1;
        }
    }
    if lo == bin_freq.len() {
        (1, 1)
    } else {
        (lo, hi)
    }
}

pub(super) struct FrameIntermediate {
    pub(super) bands4: [f32; 4],
    pub(super) mel_log: [f32; NUM_MELS],
    pub(super) mfcc: [f32; NUM_MFCC],
    pub(super) contrast: [f32; NUM_CONTRAST],
    pub(super) low_energy: f32,
    pub(super) log_bands: [f32; NUM_BANDS],
    pub(super) rms_db: f32,
    pub(super) sub_bass_db: f32,
    pub(super) centroid: f32,
    pub(super) flatness: f32,
    pub(super) b_voc_st_db: f32,
    pub(super) c_ratio: f32,
    pub(super) c_tonal: f32,
    pub(super) c_hnr: f32,
    pub(super) c_center: f32,
    pub(super) hnr_pitch: f32,
    pub(super) f0_hz: f32,
    pub(super) is_voiced: bool,
    pub(super) formants: FormantInvariants,
    pub(super) top1_voc_conc: f32,
    pub(super) hf_zcr: f32,
    pub(super) high_to_voc_ratio: f32,
    pub(super) odf_complex: f64,
    pub(super) hpss_row: [f32; HPSS_BINS],
    pub(super) tuning_hist: [f64; 25],
}

impl FrameIntermediate {
    pub(super) fn silent(is_stereo: bool) -> Self {
        Self {
            bands4: [-120.0; 4],
            mel_log: [LN_ENERGY_FLOOR; NUM_MELS],
            mfcc: [0.0; NUM_MFCC],
            contrast: [0.0; NUM_CONTRAST],
            low_energy: 0.0,
            log_bands: [0.0; NUM_BANDS],
            rms_db: -120.0,
            sub_bass_db: -120.0,
            centroid: 0.0,
            flatness: 0.0,
            b_voc_st_db: -120.0,
            c_ratio: 0.0,
            c_tonal: 0.0,
            c_hnr: 0.0,
            c_center: if is_stereo { 0.0 } else { 0.5 },
            hnr_pitch: 0.0,
            f0_hz: 0.0,
            is_voiced: false,
            formants: FormantInvariants::default(),
            top1_voc_conc: 0.0,
            hf_zcr: 0.0,
            high_to_voc_ratio: 0.0,
            odf_complex: 0.0,
            hpss_row: [0.0; HPSS_BINS],
            tuning_hist: [0.0; 25],
        }
    }
}

pub(super) struct StftGrid {
    pub(super) sr: f64,
    pub(super) total_frames: usize,
    pub(super) num_frames: usize,
    pub(super) frame_size_main: usize,
    pub(super) frame_size_long: usize,
    pub(super) hop_size: usize,
    pub(super) frames_per_sec: f64,
    pub(super) hann_main: Vec<f32>,
    pub(super) hann_long: Vec<f32>,
    pub(super) half_main: usize,
    pub(super) bin_freq_main: Vec<f64>,
    pub(super) bin_freq_long: Vec<f64>,
    pub(super) norm_main: f64,
    pub(super) norm_long: f64,
    pub(super) mel_filters: Vec<Vec<(usize, f64)>>,
    pub(super) dct_matrix: Vec<[f64; NUM_MELS]>,
    pub(super) hpss_proj: Vec<HpssProjBin>,
    pub(super) band_bin_ranges: [(bool, usize, usize); NUM_BANDS],
    pub(super) contrast_range_0: (usize, usize),
    pub(super) contrast_ranges_main_bins: [(usize, usize); 5],
    pub(super) long_400_end: usize,
    pub(super) tuning_bin_lo: usize,
    pub(super) tuning_bin_hi: usize,
    pub(super) complex_max_bin: usize,
    pub(super) acf_win: usize,
    pub(super) acf_tau_min: usize,
    pub(super) acf_tau_max: usize,
    pub(super) acf_dec_win: usize,
    pub(super) fft_plan_main: SharedRealFftPlan,
    pub(super) fft_plan_long: SharedRealFftPlan,
    pub(super) fft_plan_acf: SharedRealFftPlan,
    pub(super) acf_n_fft: usize,
}

impl StftGrid {
    pub(super) fn new(sample_rate: u32, total_frames: usize) -> Self {
        let sr = sample_rate as f64;
        let frame_size_main = main_frame_size(sample_rate);
        let frame_size_long = frame_size_main * 2;
        let hop_size = frame_size_main / 4;
        let frames_per_sec = sr / hop_size as f64;
        let num_frames = if total_frames >= frame_size_main {
            (total_frames - frame_size_main) / hop_size + 1
        } else {
            0
        };

        let hann_main = hann_window(frame_size_main);
        let hann_long = hann_window(frame_size_long);

        let half_main = frame_size_main / 2 + 1;
        let half_long = frame_size_long / 2 + 1;
        let bin_freq_main = bin_frequencies(half_main, sr, frame_size_main);
        let bin_freq_long = bin_frequencies(half_long, sr, frame_size_long);

        let norm_main =
            1.0 / (frame_size_main as f64 * (HANN_COHERENT_POWER * frame_size_main as f64));
        let norm_long =
            1.0 / (frame_size_long as f64 * (HANN_COHERENT_POWER * frame_size_long as f64));

        let band_edges = compute_log_band_edges(sr, frame_size_main);
        let mel_filters = build_mel_filterbank(sr, frame_size_main);
        let dct_matrix = build_dct_matrix();
        let hpss_proj = build_hpss_projection(sr, frame_size_main, frame_size_long);

        let contrast_ranges_main: [(f64, f64); 5] = [
            (200.0, 400.0),
            (400.0, 800.0),
            (800.0, 1600.0),
            (1600.0, 3200.0),
            (3200.0, (0.48 * sr).min(12_800.0)),
        ];

        let acf_win = frame_size_main.min((0.036 * sr).round() as usize).max(64);
        let acf_tau_min = (sr / 500.0).floor().max(2.0) as usize;
        let acf_tau_max = ((sr / 80.0).ceil() as usize).min(acf_win / 2);
        let acf_step = (sr / 48_000.0).floor().max(1.0) as usize;
        let acf_dec_win = acf_win.div_ceil(acf_step);
        let acf_eff_tau_max = (acf_tau_max / acf_step).min(acf_dec_win / 2);

        let band_bin_ranges: [(bool, usize, usize); NUM_BANDS] = std::array::from_fn(|b| {
            let lo = band_edges[b];
            let hi = band_edges[b + 1];
            if hi <= 250.0 {
                let (k_lo, k_hi) = bin_range_half_open(&bin_freq_long, lo, hi);
                (true, k_lo, k_hi)
            } else {
                let (k_lo, k_hi) = bin_range_half_open(&bin_freq_main, lo, hi);
                (false, k_lo, k_hi)
            }
        });

        let contrast_range_0 = bin_range_half_open(&bin_freq_long, 50.0, 200.0);
        let contrast_ranges_main_bins: [(usize, usize); 5] = std::array::from_fn(|b| {
            let (f_lo, f_hi) = contrast_ranges_main[b];
            bin_range_half_open(&bin_freq_main, f_lo, f_hi)
        });

        let long_400_end = (1..half_long)
            .rfind(|&k| bin_freq_long[k] <= 400.0)
            .map_or(1, |k| k + 1);
        let tuning_bin_lo = (2..half_long.saturating_sub(1))
            .find(|&k| bin_freq_long[k] >= HPSS_BASE_HZ)
            .unwrap_or(half_long);
        let tuning_bin_hi = (2..half_long.saturating_sub(1))
            .rfind(|&k| bin_freq_long[k] <= 3520.0)
            .map_or(0, |k| k + 1);
        let complex_max_bin = (1..half_main)
            .rfind(|&k| bin_freq_main[k] <= (0.48 * sr).min(8000.0))
            .unwrap_or(half_main - 1);

        let acf_n_fft = (acf_dec_win + acf_eff_tau_max + 2)
            .next_power_of_two()
            .max(64);
        let mut planner = FftPlanner::<f32>::new();
        let fft_plan_main = SharedRealFftPlan::new(&mut planner, frame_size_main);
        let fft_plan_long = SharedRealFftPlan::new(&mut planner, frame_size_long);
        let fft_plan_acf = SharedRealFftPlan::new(&mut planner, acf_n_fft);

        Self {
            sr,
            total_frames,
            num_frames,
            frame_size_main,
            frame_size_long,
            hop_size,
            frames_per_sec,
            hann_main,
            hann_long,
            half_main,
            bin_freq_main,
            bin_freq_long,
            norm_main,
            norm_long,
            mel_filters,
            dct_matrix,
            hpss_proj,
            band_bin_ranges,
            contrast_range_0,
            contrast_ranges_main_bins,
            long_400_end,
            tuning_bin_lo,
            tuning_bin_hi,
            complex_max_bin,
            acf_win,
            acf_tau_min,
            acf_tau_max,
            acf_dec_win,
            fft_plan_main,
            fft_plan_long,
            fft_plan_acf,
            acf_n_fft,
        }
    }
}
