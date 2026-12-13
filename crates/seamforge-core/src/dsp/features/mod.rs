mod svad;

use std::f64::consts::{FRAC_1_SQRT_2, PI};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rustfft::{Fft, FftPlanner, num_complex::Complex};

use self::svad::{
    AcfFftWorker, FormantInvariants, compute_svad, compute_vocal_masks, extract_formant_invariants,
};
use crate::dsp::biquad::Biquad;
use crate::dsp::math::{check_cancelled, parabolic_offset};
use crate::dsp::types::{AnalysisStage, SILENCE_FLOOR_DB};
use crate::error::AppError;
use crate::par::prelude::*;

pub(crate) const NUM_BANDS: usize = 24;
pub(crate) const NUM_MELS: usize = 40;
pub(crate) const NUM_MFCC: usize = 16;
pub(crate) const NUM_CONTRAST: usize = 6;

const HPSS_BINS: usize = 216;
const HPSS_BASE_HZ: f64 = 55.0;
const HPSS_BINS_PER_OCTAVE: usize = 36;
const HPSS_BINS_PER_SEMITONE: f64 = 3.0;
// On a 36-bin/octave log grid (3 bins/semitone from 55 Hz), 2*f0 sits at +36 bins (+12 st)
// and 3*f0 sits at round(36 * log2(3)) = +57 bins (+19 st).
const CENS_H2_BIN_OFFSET: usize = HPSS_BINS_PER_OCTAVE;
const CENS_H3_BIN_OFFSET: usize = 57;
const CENS_THRESHOLDS: [f32; 4] = [0.05, 0.10, 0.20, 0.40];

// Mean squared power of a periodic Hann window: integral_0^1 (0.5 - 0.5 cos(2*pi*t))^2 dt = 3/8.
const HANN_COHERENT_POWER: f64 = 0.375;
const MEL_ENERGY_FLOOR: f64 = 1e-10;
// Natural log of MEL_ENERGY_FLOOR (ln(1e-10) ~= -23.02585).
const LN_ENERGY_FLOOR: f32 = -23.02585;

const HTK_DELTA_WINDOW: isize = 2;
// HTK regression denominator for N = 2: 2 * sum_{n=1..=N} n^2 = 2 * (1 + 4) = 10.
const HTK_DELTA_DENOM: f64 = 10.0;

#[derive(Debug, Clone)]
pub(crate) struct PreconditionedAudio {
    pub mono: Vec<f32>,
    pub mono_vocal_bp: Vec<f32>,
    pub side_vocal_bp: Vec<f32>,
    pub sample_rate: u32,
    pub duration_sec: f64,
    pub is_stereo: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct FrameFeatures {
    pub bands4: [f32; 4],
    pub cens_chroma: [f32; 12],
    pub mel_log: [f32; NUM_MELS],
    pub mfcc: [f32; NUM_MFCC],
    pub delta_mfcc: [f32; NUM_MFCC],
    #[cfg(test)]
    pub delta_mfcc_norm: f32,
    pub contrast: [f32; NUM_CONTRAST],
    pub svad: f32,
    pub consonant_mask: f32,
    pub vocal_cut_mask: f32,
    pub hnr_pitch: f32,
    pub log_bands: [f32; NUM_BANDS],
    pub rms_db: f32,
    pub sub_bass_db: f32,
    pub centroid: f32,
    pub flatness: f32,
}

pub(crate) struct ExtractedFeatures {
    pub frames: Vec<FrameFeatures>,
    pub odf_mel_raw: Vec<f64>,
    pub odf_complex_raw: Vec<f64>,
    pub odf_low_raw: Vec<f64>,
    pub odf_infogain_raw: Vec<f64>,
    pub frame_size_main: usize,
    #[cfg(test)]
    pub frame_size_long: usize,
    pub hop_size: usize,
    pub frames_per_sec: f64,
    #[cfg(test)]
    pub tuning_cents: f32,
}

struct RealFftWorker {
    half: usize,
    fft: std::sync::Arc<dyn Fft<f32>>,
    scratch: Vec<Complex<f32>>,
    buf: Vec<Complex<f32>>,
    twiddles: Vec<Complex<f32>>,
    out: Vec<Complex<f32>>,
}

impl RealFftWorker {
    fn new(planner: &mut FftPlanner<f32>, n: usize) -> Self {
        let half = n / 2;
        let fft = planner.plan_fft_forward(half);
        let scratch = vec![Complex::new(0.0, 0.0); fft.get_inplace_scratch_len()];
        let buf = vec![Complex::new(0.0, 0.0); half];
        let twiddles = (0..half)
            .map(|k| {
                let angle = -2.0 * PI * k as f64 / n as f64;
                Complex::new(angle.cos() as f32, angle.sin() as f32)
            })
            .collect();
        let out = vec![Complex::new(0.0, 0.0); half + 1];
        Self {
            half,
            fft,
            scratch,
            buf,
            twiddles,
            out,
        }
    }

    fn forward(&mut self, windowed_real: &[f32]) -> &[Complex<f32>] {
        for m in 0..self.half {
            self.buf[m] = Complex::new(windowed_real[2 * m], windowed_real[2 * m + 1]);
        }
        self.fft
            .process_with_scratch(&mut self.buf, &mut self.scratch);

        let z0 = self.buf[0];
        self.out[0] = Complex::new(z0.re + z0.im, 0.0);
        self.out[self.half] = Complex::new(z0.re - z0.im, 0.0);

        for k in 1..self.half {
            let a = self.buf[k];
            let b = self.buf[self.half - k].conj();
            let even = Complex::new(0.5 * (a.re + b.re), 0.5 * (a.im + b.im));
            let diff = a - b;
            let odd = Complex::new(0.5 * diff.im, -0.5 * diff.re);
            self.out[k] = even + self.twiddles[k] * odd;
        }
        &self.out
    }
}

#[inline]
fn complex_norm_f64(c: Complex<f32>) -> f64 {
    (c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64).sqrt()
}

#[inline]
fn spec_power(spec: &[Complex<f32>], out: &mut [f64]) {
    for (dst, c) in out.iter_mut().zip(spec.iter()) {
        *dst = c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64;
    }
}

pub(crate) fn precondition_audio(channels: &[Vec<f32>], sample_rate: u32) -> PreconditionedAudio {
    let total_frames = channels.iter().map(Vec::len).min().unwrap_or(0);
    let sr = sample_rate as f64;
    let duration_sec = if sample_rate > 0 {
        total_frames as f64 / sr
    } else {
        0.0
    };

    if total_frames == 0 || channels.is_empty() || sample_rate == 0 {
        return PreconditionedAudio {
            mono: Vec::new(),
            mono_vocal_bp: Vec::new(),
            side_vocal_bp: Vec::new(),
            sample_rate,
            duration_sec: 0.0,
            is_stereo: false,
        };
    }

    let sanitize = |v: f32| -> f64 { if v.is_finite() { v as f64 } else { 0.0 } };

    let n_ch = channels.len();
    let is_stereo = n_ch >= 2;
    let mut mono_f64 = vec![0.0f64; total_frames];
    let mut side_f64 = if is_stereo {
        vec![0.0f64; total_frames]
    } else {
        Vec::new()
    };

    match n_ch {
        1 => {
            let ch0 = &channels[0];
            for i in 0..total_frames {
                mono_f64[i] = sanitize(ch0[i]);
            }
        }
        2 => {
            let l_ch = &channels[0];
            let r_ch = &channels[1];
            for i in 0..total_frames {
                let l = sanitize(l_ch[i]);
                let r = sanitize(r_ch[i]);
                mono_f64[i] = 0.5 * (l + r);
                side_f64[i] = 0.5 * (l - r);
            }
        }
        _ if n_ch >= 6 => {
            let has_rear = n_ch >= 8;
            let c_w = FRAC_1_SQRT_2;
            let s_w = FRAC_1_SQRT_2;
            let lfe_w = 0.5;
            let rear_w = if has_rear { 0.5 } else { 0.0 };
            let norm = 1.0 / (1.0 + c_w * c_w + s_w * s_w + lfe_w * lfe_w + rear_w * rear_w).sqrt();
            for i in 0..total_frames {
                let l = sanitize(channels[0][i]);
                let r = sanitize(channels[1][i]);
                let c = sanitize(channels[2][i]);
                let lfe = sanitize(channels[3][i]);
                let ls = sanitize(channels[4][i]);
                let rs = sanitize(channels[5][i]);
                let (lrs, rrs) = if has_rear {
                    (sanitize(channels[6][i]), sanitize(channels[7][i]))
                } else {
                    (0.0, 0.0)
                };
                let l_sum = l + c_w * c + s_w * ls + lfe_w * lfe + rear_w * lrs;
                let r_sum = r + c_w * c + s_w * rs + lfe_w * lfe + rear_w * rrs;
                mono_f64[i] = 0.5 * (l_sum + r_sum) * norm;
                side_f64[i] = 0.5 * (l_sum - r_sum) * norm;
            }
        }
        _ => {
            let inv = 1.0 / n_ch as f64;
            for i in 0..total_frames {
                let mut sum = 0.0;
                for ch in channels {
                    sum += sanitize(ch[i]);
                }
                mono_f64[i] = sum * inv;
                side_f64[i] = 0.5 * (sanitize(channels[0][i]) - sanitize(channels[1][i]));
            }
        }
    }

    remove_dc_two_stage(&mut mono_f64, sr);
    if is_stereo {
        remove_dc_two_stage(&mut side_f64, sr);
    }

    let mono: Vec<f32> = mono_f64.iter().map(|&v| v as f32).collect();
    let mono_vocal_bp = bandpass_to_f32(&mono_f64, 260.0, 3400.0, sr);
    let side_vocal_bp = if is_stereo {
        bandpass_to_f32(&side_f64, 300.0, 3400.0, sr)
    } else {
        Vec::new()
    };

    PreconditionedAudio {
        mono,
        mono_vocal_bp,
        side_vocal_bp,
        sample_rate,
        duration_sec,
        is_stereo,
    }
}

fn bandpass_to_f32(signal: &[f64], hp_hz: f64, lp_hz: f64, sr: f64) -> Vec<f32> {
    let mut hpf = Biquad::highpass(hp_hz, sr);
    let mut lpf = Biquad::lowpass(lp_hz, sr);
    signal
        .iter()
        .map(|&s| lpf.process(hpf.process(s)) as f32)
        .collect()
}

fn remove_dc_two_stage(signal: &mut [f64], sr: f64) {
    if signal.is_empty() {
        return;
    }
    let mean = signal.iter().sum::<f64>() / signal.len() as f64;
    let r = (1.0 - 2.0 * PI * 15.0 / sr).clamp(0.995, 0.9999);
    let mut prev_x = 0.0f64;
    let mut prev_y = 0.0f64;
    let mut post_sum = 0.0f64;
    for s in signal.iter_mut() {
        let x = *s - mean;
        let y = x - prev_x + r * prev_y;
        prev_x = x;
        prev_y = y;
        *s = y;
        post_sum += y;
    }
    let post_mean = post_sum / signal.len() as f64;
    for s in signal.iter_mut() {
        *s -= post_mean;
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

fn hann_window(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / n as f64).cos() as f32)
        .collect()
}

fn bin_frequencies(half: usize, sr: f64, frame_size: usize) -> Vec<f64> {
    (0..half)
        .map(|k| k as f64 * sr / frame_size as f64)
        .collect()
}

fn bin_range_half_open(bin_freq: &[f64], f_lo: f64, f_hi: f64) -> (usize, usize) {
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

struct FrameIntermediate {
    bands4: [f32; 4],
    mel_log: [f32; NUM_MELS],
    mfcc: [f32; NUM_MFCC],
    contrast: [f32; NUM_CONTRAST],
    low_energy: f32,
    log_bands: [f32; NUM_BANDS],
    rms_db: f32,
    sub_bass_db: f32,
    centroid: f32,
    flatness: f32,
    b_voc_st_db: f32,
    c_ratio: f32,
    c_tonal: f32,
    c_hnr: f32,
    c_center: f32,
    hnr_pitch: f32,
    f0_hz: f32,
    is_voiced: bool,
    formants: FormantInvariants,
    top1_voc_conc: f32,
    hf_zcr: f32,
    high_to_voc_ratio: f32,
    odf_complex: f64,
    hpss_row: [f32; HPSS_BINS],
    tuning_hist: [f64; 25],
}

impl FrameIntermediate {
    fn silent(is_stereo: bool) -> Self {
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

struct StftGrid {
    sr: f64,
    total_frames: usize,
    num_frames: usize,
    frame_size_main: usize,
    frame_size_long: usize,
    hop_size: usize,
    frames_per_sec: f64,
    hann_main: Vec<f32>,
    hann_long: Vec<f32>,
    half_main: usize,
    bin_freq_main: Vec<f64>,
    bin_freq_long: Vec<f64>,
    norm_main: f64,
    norm_long: f64,
    mel_filters: Vec<Vec<(usize, f64)>>,
    dct_matrix: Vec<[f64; NUM_MELS]>,
    hpss_proj: Vec<HpssProjBin>,
    band_bin_ranges: [(bool, usize, usize); NUM_BANDS],
    contrast_range_0: (usize, usize),
    contrast_ranges_main_bins: [(usize, usize); 5],
    long_400_end: usize,
    tuning_bin_lo: usize,
    tuning_bin_hi: usize,
    complex_max_bin: usize,
    acf_win: usize,
    acf_tau_min: usize,
    acf_tau_max: usize,
    acf_dec_win: usize,
    acf_eff_tau_max: usize,
}

impl StftGrid {
    fn new(sample_rate: u32, total_frames: usize) -> Self {
        let sr = sample_rate as f64;
        let frame_size_main = main_frame_size(sample_rate);
        let frame_size_long = frame_size_main * 2;
        let hop_size = frame_size_main / 4;
        let frames_per_sec = sr / hop_size as f64;
        let num_frames = (total_frames - frame_size_main) / hop_size + 1;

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
            acf_eff_tau_max,
        }
    }
}

struct StftScratch {
    fft_main: RealFftWorker,
    fft_long: RealFftWorker,
    acf_worker: AcfFftWorker,
    win_main: Vec<f32>,
    win_long: Vec<f32>,
    win_side: Vec<f32>,
    prev1: Vec<Complex<f32>>,
    prev2: Vec<Complex<f32>>,
    pwr_main: Vec<f64>,
    mag_main: Vec<f64>,
    pwr_long: Vec<f64>,
    pwr_side_main: Vec<f64>,
    mag_buf: Vec<f64>,
}

impl StftScratch {
    fn new(grid: &StftGrid) -> Self {
        let mut planner = FftPlanner::<f32>::new();
        let half_main = grid.frame_size_main / 2 + 1;
        let half_long = grid.frame_size_long / 2 + 1;
        Self {
            fft_main: RealFftWorker::new(&mut planner, grid.frame_size_main),
            fft_long: RealFftWorker::new(&mut planner, grid.frame_size_long),
            acf_worker: AcfFftWorker::new(&mut planner, grid.acf_dec_win, grid.acf_eff_tau_max),
            win_main: vec![0.0f32; grid.frame_size_main],
            win_long: vec![0.0f32; grid.frame_size_long],
            win_side: vec![0.0f32; grid.frame_size_main],
            prev1: vec![Complex::new(0.0f32, 0.0f32); grid.complex_max_bin + 1],
            prev2: vec![Complex::new(0.0f32, 0.0f32); grid.complex_max_bin + 1],
            pwr_main: vec![0.0f64; half_main],
            mag_main: vec![0.0f64; half_main],
            pwr_long: vec![0.0f64; half_long],
            pwr_side_main: vec![0.0f64; half_main],
            mag_buf: Vec::with_capacity(half_main),
        }
    }
}

struct SpectralBandPowers {
    bands4: [f32; 4],
    p_voc: f64,
    p_voc_norm: f64,
    p_high_norm: f64,
    p_lowmid_norm: f64,
    voc_log_sum: f64,
    voc_bins: usize,
    top1_voc_conc: f32,
    centroid: f32,
    flatness: f32,
    low_energy: f32,
}

fn summarize_spectral_powers(grid: &StftGrid, st: &mut StftScratch) -> SpectralBandPowers {
    let mut p_sub = 0.0f64;
    let mut p_low_mid = 0.0f64;
    let mut p_low_mid_svad = 0.0f64;
    let mut low_mag_long = 0.0f64;
    for k in 1..grid.long_400_end {
        let f = grid.bin_freq_long[k];
        let p = st.pwr_long[k];
        if (20.0..=120.0).contains(&f) {
            p_sub += p;
        }
        if f > 120.0 && f <= 400.0 {
            p_low_mid += p;
        }
        if (120.0..300.0).contains(&f) {
            p_low_mid_svad += p;
        }
        if (20.0..=150.0).contains(&f) {
            low_mag_long += p.sqrt();
        }
    }

    let mut p_voc = 0.0f64;
    let mut p_high = 0.0f64;
    let mut voc_log_sum = 0.0f64;
    let mut voc_bins = 0usize;
    let mut peak_voc_k = 0usize;
    let mut peak_voc_p = 0.0f64;
    let mut total_power = 0.0f64;
    let mut mag_sum = 0.0f64;
    let mut weighted_freq = 0.0f64;
    let mut log_power_sum = 0.0f64;
    let mut active_bins = 0usize;

    let high_max_hz = (0.48 * grid.sr).min(16_000.0);
    st.mag_main[0] = st.pwr_main[0].sqrt();
    for k in 1..grid.half_main {
        let f = grid.bin_freq_main[k];
        let p = st.pwr_main[k];
        let m = p.sqrt();
        st.mag_main[k] = m;
        let lp = (p + 1e-12).ln();
        total_power += p;
        mag_sum += m;
        weighted_freq += m * f;
        log_power_sum += lp;
        active_bins += 1;

        if (300.0..=3400.0).contains(&f) {
            p_voc += p;
            voc_log_sum += lp;
            voc_bins += 1;
            if p > peak_voc_p {
                peak_voc_p = p;
                peak_voc_k = k;
            }
        } else if f > 3400.0 && f <= high_max_hz {
            p_high += p;
        }
    }

    let top1_voc_conc = if p_voc > 1e-12 && peak_voc_k > 0 {
        let k_lo = peak_voc_k.saturating_sub(2).max(1);
        let k_hi = (peak_voc_k + 2).min(grid.half_main - 1);
        let mut peak_band_p = 0.0f64;
        for k in k_lo..=k_hi {
            if (300.0..=3400.0).contains(&grid.bin_freq_main[k]) {
                peak_band_p += st.pwr_main[k];
            }
        }
        (peak_band_p / p_voc).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let db_from_power_long =
        |p: f64| -> f32 { (10.0 * (2.0 * p * grid.norm_long + 1e-12).log10()) as f32 };
    let db_from_power_main =
        |p: f64| -> f32 { (10.0 * (2.0 * p * grid.norm_main + 1e-12).log10()) as f32 };

    let bands4 = [
        db_from_power_long(p_sub),
        db_from_power_long(p_low_mid),
        db_from_power_main(p_voc),
        db_from_power_main(p_high),
    ];

    let centroid = if mag_sum > 1e-12 {
        (weighted_freq / mag_sum) as f32
    } else {
        0.0
    };
    let flatness = if total_power > 1e-12 && active_bins > 0 {
        let geo = (log_power_sum / active_bins as f64).exp();
        let arith = total_power / active_bins as f64;
        (geo / arith).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let low_mag_scaled = low_mag_long * (2.0 * grid.norm_long).sqrt() * 2000.0;

    SpectralBandPowers {
        bands4,
        p_voc,
        p_voc_norm: p_voc * grid.norm_main,
        p_high_norm: p_high * grid.norm_main,
        p_lowmid_norm: p_low_mid_svad * grid.norm_long,
        voc_log_sum,
        voc_bins,
        top1_voc_conc,
        centroid,
        flatness,
        low_energy: (1.0 + low_mag_scaled).ln() as f32,
    }
}

struct FrameVoicing {
    b_voc_st_db: f32,
    c_ratio: f32,
    c_tonal: f32,
    c_hnr: f32,
    c_center: f32,
    hnr_pitch: f32,
    f0_hz: f32,
    is_voiced: bool,
    formants: FormantInvariants,
}

fn analyze_frame_voicing(
    pre: &PreconditionedAudio,
    grid: &StftGrid,
    st: &mut StftScratch,
    sp: &SpectralBandPowers,
    offset_main: usize,
    center: usize,
) -> FrameVoicing {
    let (c_center, p_side_voc_norm) = if pre.is_stereo {
        let s_slice = &pre.side_vocal_bp[offset_main..offset_main + grid.frame_size_main];
        let mut s_win_sq = 0.0f64;
        for i in 0..grid.frame_size_main {
            let w = s_slice[i] as f64 * grid.hann_main[i] as f64;
            s_win_sq += w * w;
        }
        let p_side_voc = 0.5 * grid.frame_size_main as f64 * s_win_sq;
        let ms_sum = sp.p_voc + p_side_voc;
        let center_w = if ms_sum > 1e-12 {
            (((sp.p_voc / ms_sum) - 0.55) / 0.45).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        (center_w, p_side_voc * grid.norm_main)
    } else {
        (0.5, 0.0)
    };

    let p_voc_stereo_norm = sp.p_voc_norm + p_side_voc_norm;
    let b_voc_st_db = (10.0 * (2.0 * p_voc_stereo_norm + 1e-12).log10()) as f32;
    let r_voc =
        p_voc_stereo_norm / (p_voc_stereo_norm + sp.p_high_norm + 0.20 * sp.p_lowmid_norm + 1e-12);
    let c_ratio = if b_voc_st_db > -54.0 {
        ((r_voc - 0.22) / 0.43).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let c_tonal = if sp.voc_bins > 0 && sp.p_voc > 1e-12 {
        let v_geo = (sp.voc_log_sum / sp.voc_bins as f64).exp();
        let v_arith = sp.p_voc / sp.voc_bins as f64;
        let flat_voc = (v_geo / v_arith.max(1e-12)).clamp(0.0, 1.0);
        ((0.55 - flat_voc) / 0.42).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };

    let (hnr_pitch, f0_hz, hnr_side) = if b_voc_st_db <= -62.0 {
        (0.0, 0.0, 0.0)
    } else {
        let mono_pk = st.acf_worker.compute_hnr(
            &pre.mono_vocal_bp,
            grid.sr,
            center,
            grid.acf_win,
            grid.acf_tau_min,
            grid.acf_tau_max,
        );
        if pre.is_stereo && p_side_voc_norm > 1e-10 {
            let side_pk = st.acf_worker.compute_hnr(
                &pre.side_vocal_bp,
                grid.sr,
                center,
                grid.acf_win,
                grid.acf_tau_min,
                grid.acf_tau_max,
            );
            let hnr = mono_pk.r_max.max(side_pk.r_max);
            let f0 = if side_pk.r_max > mono_pk.r_max + 0.03 && side_pk.f0_hz > 0.0 {
                side_pk.f0_hz
            } else if mono_pk.f0_hz > 0.0 {
                mono_pk.f0_hz
            } else {
                side_pk.f0_hz
            };
            (hnr, f0, side_pk.r_max)
        } else {
            (mono_pk.r_max, mono_pk.f0_hz, 0.0)
        }
    };
    let c_hnr = ((hnr_pitch - 0.50) / 0.30).clamp(0.0, 1.0);

    let is_voiced = hnr_pitch >= 0.48 && f0_hz > 0.0;
    let formants = if is_voiced {
        let use_side = pre.is_stereo && hnr_side >= 0.46 && p_side_voc_norm > 0.20 * sp.p_voc_norm;
        if use_side {
            let s_slice = &pre.side_vocal_bp[offset_main..offset_main + grid.frame_size_main];
            for i in 0..grid.frame_size_main {
                st.win_side[i] = s_slice[i] * grid.hann_main[i];
            }
            let spec_side = st.fft_main.forward(&st.win_side);
            spec_power(spec_side, &mut st.pwr_side_main);
        }
        extract_formant_invariants(
            grid,
            &st.pwr_main,
            &st.pwr_long,
            if use_side {
                Some(&st.pwr_side_main)
            } else {
                None
            },
            f0_hz as f64,
        )
    } else {
        FormantInvariants::default()
    };

    FrameVoicing {
        b_voc_st_db,
        c_ratio,
        c_tonal,
        c_hnr,
        c_center,
        hnr_pitch,
        f0_hz,
        is_voiced,
        formants,
    }
}

struct ProjectedDescriptors {
    mel_log: [f32; NUM_MELS],
    mfcc: [f32; NUM_MFCC],
    contrast: [f32; NUM_CONTRAST],
    log_bands: [f32; NUM_BANDS],
    hpss_row: [f32; HPSS_BINS],
    tuning_hist: [f64; 25],
}

fn project_frame_descriptors(
    grid: &StftGrid,
    st: &mut StftScratch,
    rms_db: f32,
) -> ProjectedDescriptors {
    let mut mel_log = [0.0f32; NUM_MELS];
    for (m, filter) in grid.mel_filters.iter().enumerate() {
        let mut e = 0.0f64;
        for &(k, w) in filter {
            e += w * st.pwr_main[k] * grid.norm_main;
        }
        mel_log[m] = e.max(MEL_ENERGY_FLOOR).ln() as f32;
    }

    let mut mfcc = [0.0f32; NUM_MFCC];
    for (c, row) in grid.dct_matrix.iter().enumerate() {
        let mut s = 0.0f64;
        for m in 0..NUM_MELS {
            s += mel_log[m] as f64 * row[m];
        }
        mfcc[c] = s as f32;
    }

    let mut contrast = [0.0f32; NUM_CONTRAST];
    contrast[0] = band_spectral_contrast_range(
        &st.pwr_long,
        grid.norm_long,
        grid.contrast_range_0.0,
        grid.contrast_range_0.1,
        &mut st.mag_buf,
    );
    for (b, &(k_lo, k_hi)) in grid.contrast_ranges_main_bins.iter().enumerate() {
        contrast[b + 1] =
            band_spectral_contrast_range(&st.pwr_main, grid.norm_main, k_lo, k_hi, &mut st.mag_buf);
    }

    let mut log_bands = [0.0f32; NUM_BANDS];
    let mag_scale_long_to_main = grid.frame_size_main as f64 / grid.frame_size_long as f64;
    for (b, &(use_long, k_lo, k_hi)) in grid.band_bin_ranges.iter().enumerate() {
        let mag = if use_long {
            st.pwr_long[k_lo..k_hi]
                .iter()
                .map(|v| v.sqrt())
                .sum::<f64>()
                * mag_scale_long_to_main
        } else {
            st.mag_main[k_lo..k_hi].iter().sum()
        };
        log_bands[b] = (1.0 + mag).ln() as f32;
    }

    let mut hpss_row = [0.0f32; HPSS_BINS];
    for (m, proj) in grid.hpss_proj.iter().enumerate() {
        let (pwr, norm) = if proj.use_long {
            (&st.pwr_long, grid.norm_long)
        } else {
            (&st.pwr_main, grid.norm_main)
        };
        let mut p_sum = 0.0f64;
        for &(k, w) in &proj.weights {
            p_sum += w * pwr[k];
        }
        hpss_row[m] = (2.0 * p_sum * norm) as f32;
    }

    let mut tuning_hist = [0.0f64; 25];
    if rms_db > -60.0 && grid.tuning_bin_lo < grid.tuning_bin_hi {
        let df_long = grid.sr / grid.frame_size_long as f64;
        for k in grid.tuning_bin_lo..grid.tuning_bin_hi {
            if st.pwr_long[k] > st.pwr_long[k - 1] && st.pwr_long[k] >= st.pwr_long[k + 1] {
                let delta = parabolic_offset(
                    (st.pwr_long[k - 1] + 1e-18).ln(),
                    (st.pwr_long[k] + 1e-18).ln(),
                    (st.pwr_long[k + 1] + 1e-18).ln(),
                    1e-12,
                );
                let f_peak = (k as f64 + delta) * df_long;
                let cents = 1200.0 * (f_peak / 440.0).log2();
                let wrapped = (cents + 50.0).rem_euclid(100.0);
                let bin = ((wrapped / 4.0).floor() as usize).min(24);
                tuning_hist[bin] += st.pwr_long[k].sqrt();
            }
        }
    }

    ProjectedDescriptors {
        mel_log,
        mfcc,
        contrast,
        log_bands,
        hpss_row,
        tuning_hist,
    }
}

fn analyze_stft_frame(
    pre: &PreconditionedAudio,
    grid: &StftGrid,
    st: &mut StftScratch,
    t: usize,
    c_start: usize,
    prev_mag_sum: &mut f64,
) -> Option<FrameIntermediate> {
    let offset_main = t * grid.hop_size;
    let slice_main = &pre.mono[offset_main..offset_main + grid.frame_size_main];

    let mut energy = 0.0f64;
    let mut zc = 0usize;
    let mut prev_s = slice_main[0];
    for i in 0..grid.frame_size_main {
        let s = slice_main[i];
        energy += (s as f64) * (s as f64);
        st.win_main[i] = s * grid.hann_main[i];
        if i > 0 && ((prev_s <= 0.0 && s > 0.0) || (prev_s >= 0.0 && s < 0.0)) {
            zc += 1;
        }
        prev_s = s;
    }
    let hf_zcr = (zc as f64 / (grid.frame_size_main - 1).max(1) as f64) as f32;
    let rms = (energy / grid.frame_size_main as f64).sqrt();
    let rms_db = if rms > 1e-6 {
        (20.0 * rms.log10()) as f32
    } else {
        -120.0
    };

    if rms <= 1e-7 {
        for k in 0..=grid.complex_max_bin {
            st.prev2[k] = st.prev1[k];
            st.prev1[k] = Complex::new(0.0, 0.0);
        }
        *prev_mag_sum = 0.0;
        return (t >= c_start).then(|| FrameIntermediate::silent(pre.is_stereo));
    }

    let center = offset_main + grid.frame_size_main / 2;
    let long_origin = center as isize - (grid.frame_size_long / 2) as isize;
    for i in 0..grid.frame_size_long {
        let idx = long_origin + i as isize;
        let s = if idx >= 0 && (idx as usize) < grid.total_frames {
            pre.mono[idx as usize]
        } else {
            0.0
        };
        st.win_long[i] = s * grid.hann_long[i];
    }

    let odf_complex = {
        let spec_main = st.fft_main.forward(&st.win_main);
        let mut cur_mag_sum = 0.0f64;
        let mut complex_res_sum = 0.0f64;
        let eval_complex = t >= c_start && t >= 2 && rms_db > SILENCE_FLOOR_DB;
        if eval_complex {
            for k in 1..=grid.complex_max_bin {
                let x = spec_main[k];
                cur_mag_sum += complex_norm_f64(x);

                let x1 = st.prev1[k];
                let x2 = st.prev2[k];
                let m1 = (x1.re * x1.re + x1.im * x1.im).sqrt() + 1e-9;
                let m2 = (x2.re * x2.re + x2.im * x2.im).sqrt() + 1e-9;
                let pred = (x1 / m1) * x1 * (x2.conj() / m2);
                complex_res_sum += complex_norm_f64(x - pred);
            }
        } else {
            for &x in &spec_main[1..=grid.complex_max_bin] {
                cur_mag_sum += complex_norm_f64(x);
            }
        }

        let odf = if eval_complex {
            complex_res_sum / (0.5 * (cur_mag_sum + *prev_mag_sum) + 1e-3)
        } else {
            0.0
        };

        st.prev2.copy_from_slice(&st.prev1);
        st.prev1
            .copy_from_slice(&spec_main[..=grid.complex_max_bin]);
        *prev_mag_sum = cur_mag_sum;

        if t < c_start {
            return None;
        }
        spec_power(spec_main, &mut st.pwr_main);
        odf
    };

    let spec_long = st.fft_long.forward(&st.win_long);
    spec_power(spec_long, &mut st.pwr_long);

    let sp = summarize_spectral_powers(grid, st);
    let voicing = analyze_frame_voicing(pre, grid, st, &sp, offset_main, center);
    let proj = project_frame_descriptors(grid, st, rms_db);
    let high_to_voc_ratio = (sp.p_high_norm / (sp.p_voc_norm + sp.p_high_norm + 1e-12)) as f32;

    Some(FrameIntermediate {
        bands4: sp.bands4,
        mel_log: proj.mel_log,
        mfcc: proj.mfcc,
        contrast: proj.contrast,
        low_energy: sp.low_energy,
        log_bands: proj.log_bands,
        rms_db,
        sub_bass_db: sp.bands4[0],
        centroid: sp.centroid,
        flatness: sp.flatness,
        b_voc_st_db: voicing.b_voc_st_db,
        c_ratio: voicing.c_ratio,
        c_tonal: voicing.c_tonal,
        c_hnr: voicing.c_hnr,
        c_center: voicing.c_center,
        hnr_pitch: voicing.hnr_pitch,
        f0_hz: voicing.f0_hz,
        is_voiced: voicing.is_voiced,
        formants: voicing.formants,
        top1_voc_conc: sp.top1_voc_conc,
        hf_zcr,
        high_to_voc_ratio,
        odf_complex,
        hpss_row: proj.hpss_row,
        tuning_hist: proj.tuning_hist,
    })
}

fn extract_stft_chunks(
    pre: &PreconditionedAudio,
    grid: &StftGrid,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f32, &str) + Sync),
) -> Result<Vec<FrameIntermediate>, AppError> {
    let chunk_size = (grid.num_frames / 32).max(64);
    let chunk_ranges: Vec<(usize, usize)> = (0..grid.num_frames)
        .step_by(chunk_size)
        .map(|s| (s, (s + chunk_size).min(grid.num_frames)))
        .collect();

    let total_chunks = chunk_ranges.len().max(1);
    let completed_chunks = AtomicUsize::new(0);

    let chunk_results: Result<Vec<Vec<FrameIntermediate>>, AppError> = chunk_ranges
        .par_iter()
        .map_init(
            || StftScratch::new(grid),
            |st, &(c_start, c_end)| {
                check_cancelled(cancel)?;
                let prefix_start = c_start.saturating_sub(2);
                let mut out = Vec::with_capacity(c_end - c_start);

                st.prev1.fill(Complex::new(0.0, 0.0));
                st.prev2.fill(Complex::new(0.0, 0.0));
                let mut prev_mag_sum = 0.0f64;

                for t in prefix_start..c_end {
                    if let Some(frame) =
                        analyze_stft_frame(pre, grid, st, t, c_start, &mut prev_mag_sum)
                    {
                        out.push(frame);
                    }
                }

                let done = completed_chunks.fetch_add(1, Ordering::Relaxed) + 1;
                if done == total_chunks || done.is_multiple_of(2) {
                    let frac = (done as f32 / total_chunks as f32).clamp(0.0, 1.0);
                    on_progress(0.08 + 0.14 * frac, AnalysisStage::Features.as_key());
                }
                Ok(out)
            },
        )
        .collect();

    Ok(chunk_results?.into_iter().flatten().collect())
}

fn separate_harmonic_and_cens(
    inter: &[FrameIntermediate],
    frames_per_sec: f64,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f32, &str) + Sync),
) -> Result<(f32, Vec<[f32; 12]>), AppError> {
    let num_frames = inter.len();
    let mut s_harm = vec![0.0f32; num_frames * HPSS_BINS];
    for (t, f) in inter.iter().enumerate() {
        let base = t * HPSS_BINS;
        s_harm[base..base + HPSS_BINS].copy_from_slice(&f.hpss_row);
    }

    let l_h = make_odd((0.20 * frames_per_sec).round() as usize).clamp(9, 25);
    let l_p = 25usize;
    let h_comp = compute_hpss_harmonic(&s_harm, num_frames, l_h, l_p);
    check_cancelled(cancel)?;
    on_progress(0.27, AnalysisStage::ChromaVocal.as_key());

    let mut tuning_accum = [0.0f64; 25];
    for (t, f) in inter.iter().enumerate() {
        if f.rms_db <= -60.0 {
            continue;
        }
        let base = t * HPSS_BINS;
        let h_sum: f64 = h_comp[base..base + HPSS_BINS]
            .iter()
            .map(|&v| v as f64)
            .sum();
        let s_sum: f64 = s_harm[base..base + HPSS_BINS]
            .iter()
            .map(|&v| v as f64)
            .sum();
        let h_weight = (h_sum / (s_sum + 1e-12)).powi(2);
        for (b, acc) in tuning_accum.iter_mut().enumerate() {
            *acc += f.tuning_hist[b] * h_weight;
        }
    }
    let (tuning_cents, delta_st) = estimate_global_tuning(&tuning_accum);
    let rms_vec: Vec<f32> = inter.iter().map(|f| f.rms_db).collect();
    let cens = compute_cens_chroma(&h_comp, &rms_vec, num_frames, delta_st, frames_per_sec);
    Ok((tuning_cents, cens))
}

fn assemble_extracted_features(
    inter: &[FrameIntermediate],
    cens: &[[f32; 12]],
    svad_all: &[f32],
    grid: &StftGrid,
    #[cfg(test)] tuning_cents: f32,
) -> ExtractedFeatures {
    let num_frames = inter.len();
    let (delta_mfcc_all, delta_mfcc_norm_all) = compute_delta_mfcc(inter);
    let ctx_rad = (0.14 * grid.frames_per_sec).round().max(2.0) as usize;

    let mut frames = Vec::with_capacity(num_frames);
    let mut odf_mel_raw = vec![0.0f64; num_frames];
    let mut odf_complex_raw = vec![0.0f64; num_frames];
    let mut odf_low_raw = vec![0.0f64; num_frames];
    let mut odf_infogain_raw = vec![0.0f64; num_frames];

    let mut prev_p = [1.0f64 / (NUM_MELS - 4) as f64; NUM_MELS];
    for t in 0..num_frames {
        let lo = t.saturating_sub(ctx_rad);
        let hi = (t + ctx_rad + 1).min(num_frames);
        let ctx_svad = svad_all[lo..hi].iter().copied().fold(0.0f32, f32::max);

        let f = &inter[t];
        let svad = svad_all[t];
        let (consonant_mask, vocal_cut_mask) =
            compute_vocal_masks(f, svad, ctx_svad, delta_mfcc_norm_all[t]);

        odf_complex_raw[t] = f.odf_complex;
        if t > 0 {
            let mut mel_flux = 0.0f64;
            let prev_mel = &inter[t - 1].mel_log;
            for m in 0..NUM_MELS {
                let m_lo = m.saturating_sub(1);
                let m_hi = (m + 1).min(NUM_MELS - 1);
                let ref_m = prev_mel[m_lo..=m_hi]
                    .iter()
                    .copied()
                    .fold(prev_mel[m_lo], f32::max);
                mel_flux += (f.mel_log[m] - ref_m).max(0.0) as f64;
            }
            odf_mel_raw[t] = mel_flux / NUM_MELS as f64;
            odf_low_raw[t] = (f.low_energy - inter[t - 1].low_energy).max(0.0) as f64;
        }

        let mut e_sum = 0.0f64;
        let mut e_band = [0.0f64; NUM_MELS];
        for m in 4..NUM_MELS {
            let e = (f.mel_log[m] as f64).exp();
            e_band[m] = e;
            e_sum += e;
        }
        if e_sum > 1e-12 && f.rms_db > SILENCE_FLOOR_DB {
            let mut kl = 0.0f64;
            for m in 4..NUM_MELS {
                let pt = (e_band[m] / e_sum).max(1e-12);
                if t > 0 {
                    kl += pt * (pt / prev_p[m].max(1e-12)).ln();
                }
                prev_p[m] = pt;
            }
            if t > 0 {
                odf_infogain_raw[t] = kl.max(0.0);
            }
        } else {
            prev_p[4..].fill(1.0 / (NUM_MELS - 4) as f64);
        }

        frames.push(FrameFeatures {
            bands4: f.bands4,
            cens_chroma: cens[t],
            mel_log: f.mel_log,
            mfcc: f.mfcc,
            delta_mfcc: delta_mfcc_all[t],
            #[cfg(test)]
            delta_mfcc_norm: delta_mfcc_norm_all[t],
            contrast: f.contrast,
            svad,
            consonant_mask,
            vocal_cut_mask,
            hnr_pitch: f.hnr_pitch,
            log_bands: f.log_bands,
            rms_db: f.rms_db,
            sub_bass_db: f.sub_bass_db,
            centroid: f.centroid,
            flatness: f.flatness,
        });
    }

    ExtractedFeatures {
        frames,
        odf_mel_raw,
        odf_complex_raw,
        odf_low_raw,
        odf_infogain_raw,
        frame_size_main: grid.frame_size_main,
        #[cfg(test)]
        frame_size_long: grid.frame_size_long,
        hop_size: grid.hop_size,
        frames_per_sec: grid.frames_per_sec,
        #[cfg(test)]
        tuning_cents,
    }
}

#[cfg(test)]
pub(crate) fn extract_features(
    pre: &PreconditionedAudio,
    cancel: &AtomicBool,
) -> Result<ExtractedFeatures, AppError> {
    extract_features_with_progress(pre, cancel, &|_, _| {})
}

pub(crate) fn extract_features_with_progress(
    pre: &PreconditionedAudio,
    cancel: &AtomicBool,
    on_progress: &(dyn Fn(f32, &str) + Sync),
) -> Result<ExtractedFeatures, AppError> {
    let total_frames = pre.mono.len();
    let frame_size_main = main_frame_size(pre.sample_rate);
    #[cfg(test)]
    let frame_size_long = frame_size_main * 2;
    let hop_size = frame_size_main / 4;
    let frames_per_sec = pre.sample_rate as f64 / hop_size as f64;

    if total_frames < frame_size_main || pre.sample_rate == 0 {
        return Ok(ExtractedFeatures {
            frames: Vec::new(),
            odf_mel_raw: Vec::new(),
            odf_complex_raw: Vec::new(),
            odf_low_raw: Vec::new(),
            odf_infogain_raw: Vec::new(),
            frame_size_main,
            #[cfg(test)]
            frame_size_long,
            hop_size,
            frames_per_sec,
            #[cfg(test)]
            tuning_cents: 0.0,
        });
    }

    let grid = StftGrid::new(pre.sample_rate, total_frames);
    let inter = extract_stft_chunks(pre, &grid, cancel, on_progress)?;
    check_cancelled(cancel)?;
    on_progress(0.23, AnalysisStage::Hpss.as_key());

    let (_tuning_cents, cens) =
        separate_harmonic_and_cens(&inter, grid.frames_per_sec, cancel, on_progress)?;
    let svad_all = compute_svad(&inter, grid.frames_per_sec);

    Ok(assemble_extracted_features(
        &inter,
        &cens,
        &svad_all,
        &grid,
        #[cfg(test)]
        _tuning_cents,
    ))
}

fn compute_delta_mfcc(inter: &[FrameIntermediate]) -> (Vec<[f32; NUM_MFCC]>, Vec<f32>) {
    let num_frames = inter.len();
    let mut delta_all = vec![[0.0f32; NUM_MFCC]; num_frames];
    let mut norm_all = vec![0.0f32; num_frames];
    for t in 0..num_frames {
        let mut norm_sq = 0.0f64;
        for c in 0..NUM_MFCC {
            let mut num = 0.0f64;
            for n in 1..=HTK_DELTA_WINDOW {
                let tp = (t as isize + n).clamp(0, num_frames as isize - 1) as usize;
                let tm = (t as isize - n).clamp(0, num_frames as isize - 1) as usize;
                num += n as f64 * (inter[tp].mfcc[c] - inter[tm].mfcc[c]) as f64;
            }
            let d = (num / HTK_DELTA_DENOM) as f32;
            delta_all[t][c] = d;
            if c >= 1 {
                norm_sq += (d as f64) * (d as f64);
            }
        }
        norm_all[t] = norm_sq.sqrt() as f32;
    }
    (delta_all, norm_all)
}

fn band_spectral_contrast_range(
    pwr: &[f64],
    norm: f64,
    k_lo: usize,
    k_hi: usize,
    mag_buf: &mut Vec<f64>,
) -> f32 {
    mag_buf.clear();
    let scale = 2.0 * norm;
    mag_buf.extend(pwr[k_lo..k_hi].iter().map(|&p| (p * scale).sqrt()));
    let kb = mag_buf.len();
    if kb == 0 {
        return 0.0;
    }
    mag_buf.sort_by(|a, b| a.total_cmp(b));
    let n_q = ((0.20 * kb as f64).round() as usize).max(1).min(kb);
    let valley: f64 = mag_buf[..n_q].iter().sum::<f64>() / n_q as f64;
    let peak: f64 = mag_buf[kb - n_q..].iter().sum::<f64>() / n_q as f64;
    ((peak + 1e-8).log10() - (valley + 1e-8).log10()).max(0.0) as f32
}

fn compute_log_band_edges(sr: f64, frame_size: usize) -> [f64; NUM_BANDS + 1] {
    let min_f = (sr / frame_size as f64).max(40.0);
    let max_f = (sr * 0.48).min(12_000.0).max(min_f * 2.0);
    let ratio = max_f / min_f;
    let mut edges = [0.0f64; NUM_BANDS + 1];
    for (i, edge) in edges.iter_mut().enumerate() {
        *edge = min_f * ratio.powf(i as f64 / NUM_BANDS as f64);
    }
    edges
}

fn hz_to_mel(hz: f64) -> f64 {
    2595.0 * (1.0 + hz / 700.0).log10()
}

fn mel_to_hz(mel: f64) -> f64 {
    700.0 * (10.0f64.powf(mel / 2595.0) - 1.0)
}

fn build_mel_filterbank(sr: f64, frame_size: usize) -> Vec<Vec<(usize, f64)>> {
    let half = frame_size / 2 + 1;
    let f_min = 20.0;
    let f_max = (0.48 * sr).clamp(f_min * 4.0, 16_000.0);
    let mel_min = hz_to_mel(f_min);
    let mel_max = hz_to_mel(f_max);
    let mut pts_hz = Vec::with_capacity(NUM_MELS + 2);
    for i in 0..=NUM_MELS + 1 {
        let m = mel_min + (mel_max - mel_min) * (i as f64 / (NUM_MELS + 1) as f64);
        pts_hz.push(mel_to_hz(m));
    }

    let bin_hz = sr / frame_size as f64;
    let mut filters = Vec::with_capacity(NUM_MELS);
    for m in 0..NUM_MELS {
        let f_l = pts_hz[m];
        let f_c = pts_hz[m + 1];
        let f_r = pts_hz[m + 2];
        let area_norm = 2.0 / (f_r - f_l).max(1.0);
        let mut weights = Vec::new();
        for k in 1..half {
            let f = k as f64 * bin_hz;
            if f > f_l && f < f_r {
                let w = if f <= f_c {
                    (f - f_l) / (f_c - f_l).max(1e-6)
                } else {
                    (f_r - f) / (f_r - f_c).max(1e-6)
                };
                if w > 0.0 {
                    weights.push((k, w * area_norm));
                }
            }
        }
        if weights.is_empty() {
            let k_near = ((f_c / bin_hz).round() as usize).clamp(1, half - 1);
            weights.push((k_near, area_norm));
        }
        filters.push(weights);
    }
    filters
}

fn build_dct_matrix() -> Vec<[f64; NUM_MELS]> {
    let scale = (2.0 / NUM_MELS as f64).sqrt();
    let mut mat = Vec::with_capacity(NUM_MFCC);
    for c in 0..NUM_MFCC {
        let mut row = [0.0f64; NUM_MELS];
        for (m, cell) in row.iter_mut().enumerate() {
            *cell = scale * (PI * c as f64 * (m as f64 + 0.5) / NUM_MELS as f64).cos();
        }
        mat.push(row);
    }
    mat
}

struct HpssProjBin {
    use_long: bool,
    weights: Vec<(usize, f64)>,
}

fn build_hpss_projection(sr: f64, frame_main: usize, frame_long: usize) -> Vec<HpssProjBin> {
    let half_main = frame_main / 2 + 1;
    let half_long = frame_long / 2 + 1;
    let oct_bins = HPSS_BINS_PER_OCTAVE as f64;
    let mut out = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_c = HPSS_BASE_HZ * 2.0f64.powf(m as f64 / oct_bins);
        let f_l = HPSS_BASE_HZ * 2.0f64.powf((m as f64 - 1.0) / oct_bins);
        let f_r = HPSS_BASE_HZ * 2.0f64.powf((m as f64 + 1.0) / oct_bins);
        let use_long = f_c < 880.0;
        let (n_fft, half) = if use_long {
            (frame_long, half_long)
        } else {
            (frame_main, half_main)
        };
        let bin_hz = sr / n_fft as f64;
        let half_span = ((f_r - f_l) * 0.5).max(bin_hz);
        let lo = f_c - half_span;
        let hi = f_c + half_span;
        let mut weights = Vec::new();
        let mut w_sum = 0.0f64;
        for k in 1..half {
            let f = k as f64 * bin_hz;
            if f >= lo && f <= hi {
                let w = (1.0 - (f - f_c).abs() / half_span).max(0.0);
                if w > 0.0 {
                    weights.push((k, w));
                    w_sum += w;
                }
            }
        }
        if w_sum > 1e-12 {
            for (_, w) in &mut weights {
                *w /= w_sum;
            }
        } else {
            let k_near = ((f_c / bin_hz).round() as usize).clamp(1, half - 1);
            weights.push((k_near, 1.0));
        }
        out.push(HpssProjBin { use_long, weights });
    }
    out
}

fn make_odd(v: usize) -> usize {
    if v.is_multiple_of(2) { v + 1 } else { v }
}

#[inline]
fn median_stack(buf: &mut [f32]) -> f32 {
    let mid = buf.len() / 2;
    // HPSS magnitudes are finite and non-negative, where IEEE-754 bit order matches f32 order.
    let (_, val, _) = buf.select_nth_unstable_by(mid, |a, b| a.to_bits().cmp(&b.to_bits()));
    *val
}

fn compute_hpss_harmonic(s_harm: &[f32], num_frames: usize, l_h: usize, l_p: usize) -> Vec<f32> {
    if num_frames == 0 {
        return Vec::new();
    }
    let h_half = l_h / 2;
    let p_half = l_p / 2;
    debug_assert!(l_h <= 32 && l_p <= 32);

    // Flat column-major median buffer [m * num_frames + t] for sequential writes in pass 1.
    let mut h_med = vec![0.0f32; HPSS_BINS * num_frames];
    h_med
        .par_chunks_mut(num_frames)
        .enumerate()
        .for_each(|(m, col)| {
            let mut win = [0.0f32; 32];
            let slice = &mut win[..l_h];
            for t in 0..num_frames {
                if t >= h_half && t + h_half < num_frames {
                    let t0 = t - h_half;
                    for j in 0..l_h {
                        slice[j] = s_harm[(t0 + j) * HPSS_BINS + m];
                    }
                } else {
                    for (j, slot) in slice.iter_mut().enumerate() {
                        let tt = (t as isize + j as isize - h_half as isize)
                            .clamp(0, num_frames as isize - 1)
                            as usize;
                        *slot = s_harm[tt * HPSS_BINS + m];
                    }
                }
                col[t] = median_stack(slice);
            }
        });

    let mut out = vec![0.0f32; num_frames * HPSS_BINS];
    out.par_chunks_mut(HPSS_BINS)
        .enumerate()
        .for_each(|(t, row)| {
            let mut p_win = [0.0f32; 32];
            let slice = &mut p_win[..l_p];
            let base = t * HPSS_BINS;
            let src_row = &s_harm[base..base + HPSS_BINS];
            for m in 0..HPSS_BINS {
                if m >= p_half && m + p_half < HPSS_BINS {
                    slice.copy_from_slice(&src_row[m - p_half..m - p_half + l_p]);
                } else {
                    for (j, slot) in slice.iter_mut().enumerate() {
                        let mm = (m as isize + j as isize - p_half as isize)
                            .clamp(0, HPSS_BINS as isize - 1)
                            as usize;
                        *slot = src_row[mm];
                    }
                }
                let p_m = median_stack(slice);
                let h_m = h_med[m * num_frames + t];
                let h2 = (h_m as f64) * (h_m as f64);
                let p2 = (p_m as f64) * (p_m as f64);
                let mask = h2 / (h2 + p2 + 1e-12);
                row[m] = (mask * src_row[m] as f64) as f32;
            }
        });

    out
}

fn estimate_global_tuning(hist: &[f64; 25]) -> (f32, f64) {
    let total: f64 = hist.iter().sum();
    if total <= 1e-12 {
        return (0.0, 0.0);
    }
    let mut smooth = [0.0f64; 25];
    for b in 0..25 {
        smooth[b] = 0.25 * hist[(b + 24) % 25] + 0.50 * hist[b] + 0.25 * hist[(b + 1) % 25];
    }
    let mut b_star = 0usize;
    let mut best_val = f64::NEG_INFINITY;
    for (b, &v) in smooth.iter().enumerate() {
        if v > best_val {
            best_val = v;
            b_star = b;
        }
    }
    let delta_bin = parabolic_offset(
        smooth[(b_star + 24) % 25],
        smooth[b_star],
        smooth[(b_star + 1) % 25],
        1e-15,
    );
    let raw_cents = -48.0 + 4.0 * (b_star as f64 + delta_bin);
    let cents = ((raw_cents + 50.0).rem_euclid(100.0) - 50.0).clamp(-50.0, 50.0);
    (cents as f32, cents / 100.0)
}

// Folds fundamental h1 (+0), octave h2 (+36 bins = 2*f0), and fifth h3 (+57 bins ~= 3*f0)
// into tuning-compensated pitch classes (A=9 at m=0), then applies CENS L1 quantization and Hann smoothing.
fn compute_cens_chroma(
    h: &[f32],
    rms_db: &[f32],
    num_frames: usize,
    delta_st: f64,
    frames_per_sec: f64,
) -> Vec<[f32; 12]> {
    if num_frames == 0 {
        return Vec::new();
    }

    let oct_bins = HPSS_BINS_PER_OCTAVE as f64;
    let mut bin_weights: Vec<(usize, f64)> = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_m = HPSS_BASE_HZ * 2.0f64.powf(m as f64 / oct_bins);
        let p_m = m as f64 / HPSS_BINS_PER_SEMITONE - delta_st;
        let s_m = p_m.round();
        let pc = ((s_m as i32) + 9).rem_euclid(12) as usize;
        let g = (-0.5 * ((p_m - s_m) / 0.35).powi(2)).exp();
        let rolloff = (1200.0 / f_m).powf(0.65).min(1.0);
        bin_weights.push((pc, g * rolloff));
    }

    let mut quantized = vec![[0.0f32; 12]; num_frames];
    for t in 0..num_frames {
        if rms_db[t] < SILENCE_FLOOR_DB {
            continue;
        }
        let row = &h[t * HPSS_BINS..(t + 1) * HPSS_BINS];
        let mut raw = [0.0f64; 12];
        for m in 0..HPSS_BINS {
            let h1 = row[m] as f64;
            let h2 = if m + CENS_H2_BIN_OFFSET < HPSS_BINS {
                0.35 * row[m + CENS_H2_BIN_OFFSET] as f64
            } else {
                0.0
            };
            let h3 = if m + CENS_H3_BIN_OFFSET < HPSS_BINS {
                0.15 * row[m + CENS_H3_BIN_OFFSET] as f64
            } else {
                0.0
            };
            let (pc, w) = bin_weights[m];
            raw[pc] += (h1 + h2 + h3) * w;
        }
        let l1: f64 = raw.iter().sum();
        if l1 <= 1e-9 {
            continue;
        }
        for c in 0..12 {
            let v = (raw[c] / l1) as f32;
            let mut q = 0.0f32;
            for &th in &CENS_THRESHOLDS {
                if v > th {
                    q += 1.0;
                }
            }
            quantized[t][c] = q;
        }
    }

    let win_len = make_odd((0.40 * frames_per_sec).round() as usize).clamp(15, 45);
    let half = win_len / 2;
    let hann: Vec<f64> = (0..win_len)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / (win_len - 1).max(1) as f64).cos())
        .collect();

    let mut out = vec![[0.0f32; 12]; num_frames];
    for t in 0..num_frames {
        let mut acc = [0.0f64; 12];
        for (j, &w) in hann.iter().enumerate() {
            let tt = (t as isize + j as isize - half as isize).clamp(0, num_frames as isize - 1)
                as usize;
            for c in 0..12 {
                acc[c] += quantized[tt][c] as f64 * w;
            }
        }
        let norm = acc.iter().map(|v| v * v).sum::<f64>().sqrt();
        if norm > 1e-12 {
            for c in 0..12 {
                out[t][c] = (acc[c] / norm) as f32;
            }
        }
    }
    out
}

pub(crate) fn chroma_cosine(a: &[f32; 12], b: &[f32; 12]) -> f64 {
    let mut dot = 0.0f64;
    let mut na = 0.0f64;
    let mut nb = 0.0f64;
    for i in 0..12 {
        let va = a[i] as f64;
        let vb = b[i] as f64;
        dot += va * vb;
        na += va * va;
        nb += vb * vb;
    }
    if na <= 1e-12 && nb <= 1e-12 {
        return 1.0;
    }
    if na <= 1e-12 || nb <= 1e-12 {
        return 0.0;
    }
    (dot / (na * nb).sqrt()).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::svad::{HnrPeak, find_hnr_peak};
    use super::*;

    fn test_cancel() -> AtomicBool {
        AtomicBool::new(false)
    }

    struct TestLcg(u64);

    impl TestLcg {
        fn next_f64(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((self.0 >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        }
    }

    fn compute_autocorr_hnr(
        mono: &[f32],
        sr: f64,
        center: usize,
        win: usize,
        tau_min: usize,
        tau_max: usize,
    ) -> HnrPeak {
        let zero = HnrPeak {
            r_max: 0.0,
            c_hnr: 0.0,
            f0_hz: 0.0,
        };
        let total = mono.len();
        if total < win || tau_max <= tau_min {
            return zero;
        }
        let half = win / 2;
        let start = center.saturating_sub(half).min(total - win);
        let slice = &mono[start..start + win];

        let step = (sr / 48_000.0).floor().max(1.0) as usize;
        let dec_win = win.div_ceil(step);
        let eff_sr = sr / step as f64;
        let eff_tau_min = (tau_min / step).max(2);
        let eff_tau_max = (tau_max / step).min(dec_win / 2);
        if dec_win < 16 || eff_tau_max <= eff_tau_min {
            return zero;
        }

        let mut mean = 0.0f64;
        for i in 0..dec_win {
            mean += slice[i * step] as f64;
        }
        mean /= dec_win as f64;

        let mut prefix_sq = vec![0.0f64; dec_win + 1];
        let mut x = vec![0.0f64; dec_win];
        for i in 0..dec_win {
            let v = slice[i * step] as f64 - mean;
            x[i] = v;
            prefix_sq[i + 1] = prefix_sq[i] + v * v;
        }
        if prefix_sq[dec_win] <= 1e-10 {
            return zero;
        }

        find_hnr_peak(eff_sr, eff_tau_min, eff_tau_max, |tau| {
            let len = dec_win - tau;
            if len < 8 {
                return 0.0;
            }
            let mut dot = 0.0f64;
            for i in 0..len {
                dot += x[i] * x[i + tau];
            }
            let e0 = prefix_sq[len];
            let e1 = prefix_sq[dec_win] - prefix_sq[tau];
            let denom = (e0 * e1).sqrt();
            if denom > 1e-12 {
                (dot / denom).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        })
    }

    fn svad_mean_and_max_vcm(frames: &[FrameFeatures]) -> (f64, f32) {
        let mean_svad =
            frames.iter().map(|f| f.svad as f64).sum::<f64>() / frames.len().max(1) as f64;
        let max_vcm = frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        (mean_svad, max_vcm)
    }

    fn synth_formant_vowel_test(phase: f64, f0: f64, f1: f64, f2: f64) -> f64 {
        let mut sum = 0.0f64;
        let mut norm = 0.0f64;
        for k in 1..=12 {
            let fk = k as f64 * f0;
            if fk > 3500.0 {
                break;
            }
            let g1 = 1.0 / ((1.0 - (fk / f1).powi(2)).powi(2) + (fk / (6.0 * f1)).powi(2)).sqrt();
            let g2 = 0.7 / ((1.0 - (fk / f2).powi(2)).powi(2) + (fk / (8.0 * f2)).powi(2)).sqrt();
            let amp = (g1 + g2) / k as f64;
            sum += amp * (k as f64 * phase).sin();
            norm += amp;
        }
        sum / norm.max(1.0)
    }

    #[test]
    fn preconditioning_removes_dc_and_preserves_multichannel_loudness() {
        let sr = 44_100u32;
        let n = sr as usize * 3;
        let mut left = Vec::with_capacity(n);
        let mut right = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / sr as f64;
            let s = (2.0 * PI * 50.0 * t).sin() as f32 * 0.4 + 0.35;
            left.push(s);
            right.push(s);
        }
        let pre = precondition_audio(&[left, right], sr);
        let mean: f64 = pre.mono.iter().map(|&v| v as f64).sum::<f64>() / pre.mono.len() as f64;
        assert!(mean.abs() < 1e-4, "DC mean not removed: {mean}");

        let feat = extract_features(&pre, &test_cancel()).expect("features ok");
        let mid_frames = &feat.frames[feat.frames.len() / 4..feat.frames.len() * 3 / 4];
        let avg_sub =
            mid_frames.iter().map(|f| f.sub_bass_db as f64).sum::<f64>() / mid_frames.len() as f64;
        let expected_db = 20.0 * (0.4f64 / 2.0f64.sqrt()).log10();
        assert!(
            (avg_sub - expected_db).abs() <= 1.5,
            "50 Hz sub_bass_db out of range: got {avg_sub:.2}, expected {expected_db:.2}"
        );

        let sine_440: Vec<f32> = (0..n)
            .map(|i| (2.0 * PI * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.5)
            .collect();
        let surround = vec![
            vec![0.0f32; n],
            vec![0.0f32; n],
            sine_440,
            vec![0.0f32; n],
            vec![0.0f32; n],
            vec![0.0f32; n],
        ];
        let pre_51 = precondition_audio(&surround, sr);
        let rms_51 = (pre_51.mono.iter().map(|&v| (v as f64).powi(2)).sum::<f64>()
            / pre_51.mono.len() as f64)
            .sqrt();
        let naive_rms = (0.5 / 6.0) / 2.0f64.sqrt();
        assert!(
            rms_51 > naive_rms * 2.2,
            "5.1 center channel overly attenuated: got {rms_51:.4}, naive {naive_rms:.4}"
        );
    }

    #[test]
    fn unweighted_sub_bass_35_to_80hz_is_not_masked() {
        let sr = 44_100u32;
        let n = sr as usize * 3;
        let mut with_sub = Vec::with_capacity(n);
        let mut without_sub = Vec::with_capacity(n);
        let mut pure_45 = Vec::with_capacity(n);
        for i in 0..n {
            let t = i as f64 / sr as f64;
            let s45 = (2.0 * PI * 45.0 * t).sin() as f32 * 0.35;
            let s2k = (2.0 * PI * 2000.0 * t).sin() as f32 * 0.15;
            with_sub.push(s45 + s2k);
            without_sub.push(s2k);
            pure_45.push(s45);
        }

        let f_with =
            extract_features(&precondition_audio(&[with_sub], sr), &test_cancel()).unwrap();
        let f_without =
            extract_features(&precondition_audio(&[without_sub], sr), &test_cancel()).unwrap();
        let f_pure = extract_features(&precondition_audio(&[pure_45], sr), &test_cancel()).unwrap();

        let mid = f_with.frames.len() / 2;
        let delta = f_with.frames[mid].sub_bass_db - f_without.frames[mid].sub_bass_db;
        assert!(
            delta >= 18.0,
            "Unweighted 45 Hz sub-bass delta too small: {delta:.2} dB"
        );
        assert!(
            f_pure.frames[mid].bands4[0] > f_pure.frames[mid].bands4[2] + 20.0,
            "45 Hz pure sine should dominate sub-bass band over vocal band"
        );
    }

    #[test]
    fn hpss_and_tuning_compensated_cens_chroma() {
        let sr = 44_100u32;
        let n = sr as usize * 4;
        let ratio = 448.0 / 440.0;
        let mut sig = vec![0.0f32; n];
        for (i, s) in sig.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let triad = (2.0 * PI * 220.0 * ratio * t).sin()
                + (2.0 * PI * 277.1826 * ratio * t).sin()
                + (2.0 * PI * 329.6276 * ratio * t).sin();
            let distorted = (triad * 1.4).tanh() * 0.35;
            let click_phase = (t % 0.25) * sr as f64;
            let click = if click_phase < 16.0 { 0.45 } else { 0.0 };
            *s = (distorted + click).clamp(-0.98, 0.98) as f32;
        }
        let feat = extract_features(&precondition_audio(&[sig], sr), &test_cancel()).unwrap();
        assert!(
            (feat.tuning_cents - 31.2).abs() <= 8.0,
            "Expected tuning near +31.2 cents, got {:.2}",
            feat.tuning_cents
        );

        let mid = &feat.frames[feat.frames.len() / 3..feat.frames.len() * 2 / 3];
        let mut sum_triad = 0.0f64;
        let mut sum_all = 0.0f64;
        for f in mid {
            for c in 0..12 {
                let p = (f.cens_chroma[c] as f64).powi(2);
                sum_all += p;
                if c == 9 || c == 1 || c == 4 {
                    sum_triad += p;
                }
            }
        }
        let frac = sum_triad / sum_all.max(1e-12);
        assert!(
            frac >= 0.72,
            "CENS chroma missed A-C#-E triad under distortion/detune: {frac:.3}"
        );
    }

    #[test]
    fn mfcc_delta_and_spectral_contrast_separate_tonal_from_noise() {
        let sr = 44_100u32;
        let n = sr as usize * 3;
        let mut vowel = vec![0.0f32; n];
        for (i, s) in vowel.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let f0 = if t < 1.5 { 330.0 } else { 440.0 };
            *s = ((2.0 * PI * f0 * t).sin() * 0.40
                + (2.0 * PI * 2.0 * f0 * t).sin() * 0.25
                + (2.0 * PI * 3.0 * f0 * t).sin() * 0.15) as f32;
        }
        let vowel_rms = (vowel.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n as f64).sqrt();

        let mut lcg = TestLcg(0x55AA_1234);
        let mut noise: Vec<f32> = (0..n).map(|_| lcg.next_f64() as f32).collect();
        let noise_rms = (noise.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / n as f64).sqrt();
        let gain = (vowel_rms / noise_rms.max(1e-9)) as f32;
        for s in &mut noise {
            *s *= gain;
        }

        let fv = extract_features(&precondition_audio(&[vowel], sr), &test_cancel()).unwrap();
        let fn_ = extract_features(&precondition_audio(&[noise], sr), &test_cancel()).unwrap();

        let mean_contrast = |frames: &[FrameFeatures]| -> f64 {
            frames
                .iter()
                .map(|f| f.contrast.iter().map(|&x| x as f64).sum::<f64>() / NUM_CONTRAST as f64)
                .sum::<f64>()
                / frames.len() as f64
        };
        let cv = mean_contrast(&fv.frames);
        let cn = mean_contrast(&fn_.frames);
        assert!(
            cv >= 2.0 * cn,
            "Vowel contrast ({cv:.3}) did not exceed 2x noise contrast ({cn:.3})"
        );

        let fps = fv.frames_per_sec;
        let trans_idx = (1.5 * fps).round() as usize;
        let rad = (0.060 * fps).round() as usize;
        let peak_trans = fv.frames
            [trans_idx.saturating_sub(rad)..=(trans_idx + rad).min(fv.frames.len() - 1)]
            .iter()
            .map(|f| f.delta_mfcc_norm)
            .fold(0.0f32, f32::max);
        let steady_idx = (0.75 * fps).round() as usize;
        let steady = fv.frames[steady_idx].delta_mfcc_norm.max(1e-4);
        assert!(
            peak_trans >= 2.5 * steady,
            "delta_mfcc_norm failed to spike at 1.5s transition: peak={peak_trans:.3}, steady={steady:.3}"
        );
    }

    #[test]
    fn svad_rejects_mono_piano_chords_detects_wide_double_tracked_vocal_and_consonants() {
        let sr = 44_100u32;

        let n_piano = sr as usize * 3;
        let chord = [261.63f64, 329.63, 392.00, 493.88];
        let piano: Vec<f32> = (0..n_piano)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let env = (-t * 1.6).exp();
                let mut s = 0.0;
                for &f in &chord {
                    s += (2.0 * PI * f * t).sin() * 0.18 + (2.0 * PI * 2.0 * f * t).sin() * 0.07;
                }
                (s * env) as f32
            })
            .collect();
        let fp = extract_features(&precondition_audio(&[piano], sr), &test_cancel()).unwrap();
        let (mean_svad_piano, _) = svad_mean_and_max_vcm(&fp.frames);
        assert!(
            mean_svad_piano < 0.35,
            "Mono piano chord falsely triggered SVAD: {mean_svad_piano:.3}"
        );

        let n_voc = sr as usize * 3;
        let delay_samples = (0.014 * sr as f64).round() as usize;
        let detune_r = 2.0f64.powf(8.0 / 1200.0);
        let detune_l = 2.0f64.powf(-8.0 / 1200.0);
        let mut left = vec![0.0f32; n_voc];
        let mut right = vec![0.0f32; n_voc];
        let mut phase_l = 0.0f64;
        let mut phase_r = 0.0f64;
        for i in 0..n_voc {
            let t = i as f64 / sr as f64;
            let f0 = 260.0 + 24.0 * (2.0 * PI * 0.6 * t).sin() + 5.0 * (2.0 * PI * 5.5 * t).sin();
            let w = 0.5 - 0.5 * (2.0 * PI * 0.75 * t).cos();
            let f1 = 300.0 + 430.0 * w;
            let f2 = 2200.0 - 1300.0 * w;
            phase_l += 2.0 * PI * f0 * detune_l / sr as f64;
            phase_r += 2.0 * PI * f0 * detune_r / sr as f64;
            left[i] = (synth_formant_vowel_test(phase_l, f0 * detune_l, f1, f2) * 0.45) as f32;
            if i >= delay_samples {
                right[i] = (synth_formant_vowel_test(phase_r, f0 * detune_r, f1, f2) * 0.45) as f32;
            }
        }
        let fv = extract_features(&precondition_audio(&[left, right], sr), &test_cancel()).unwrap();
        let active_voc = fv.frames[4..fv.frames.len() - 4]
            .iter()
            .filter(|f| f.svad >= 0.60)
            .count();
        let frac = active_voc as f64 / (fv.frames.len() - 8) as f64;
        let mean_svad = fv.frames[4..fv.frames.len() - 4]
            .iter()
            .map(|f| f.svad as f64)
            .sum::<f64>()
            / (fv.frames.len() - 8) as f64;
        let min_svad = fv.frames[4..fv.frames.len() - 4]
            .iter()
            .map(|f| f.svad)
            .fold(1.0f32, f32::min);
        assert!(
            frac >= 0.75,
            "Wide double-tracked vocal missed SVAD: only {frac:.2} >= 0.60 (mean={mean_svad:.3}, min={min_svad:.3})"
        );

        let n_c = sr as usize * 3;
        let mut sig_c = vec![0.0f32; n_c];
        let mut lcg = TestLcg(0xCAFE_BABE);
        let mut hp1 = Biquad::highpass(4500.0, sr as f64);
        let mut lp1 = Biquad::lowpass(8500.0, sr as f64);
        let mut phase_c = 0.0f64;
        for (i, s) in sig_c.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            if (0.2..1.2).contains(&t) {
                let f0 =
                    240.0 + 18.0 * (2.0 * PI * 0.7 * t).sin() + 4.0 * (2.0 * PI * 5.5 * t).sin();
                let w = 0.5 - 0.5 * (2.0 * PI * 1.0 * (t - 0.2)).cos();
                let f1 = 290.0 + 440.0 * w;
                let f2 = 2250.0 - 1250.0 * w;
                phase_c += 2.0 * PI * f0 / sr as f64;
                *s = (0.45 * synth_formant_vowel_test(phase_c, f0, f1, f2)) as f32;
            } else if (1.2..1.32).contains(&t) {
                let n_bp = lp1.process(hp1.process(lcg.next_f64()));
                *s = (n_bp * 0.30) as f32;
            } else if (2.2..2.25).contains(&t) {
                let env = (-(t - 2.2) * 80.0).exp();
                *s = ((2.0 * PI * 6000.0 * t).sin() * 0.25 + lcg.next_f64() * 0.15) as f32
                    * env as f32;
            }
        }
        let fc = extract_features(&precondition_audio(&[sig_c], sr), &test_cancel()).unwrap();
        let fps = fc.frames_per_sec;
        let s_lo = (1.20 * fps).round() as usize;
        let s_hi = (1.32 * fps).round() as usize;
        let s_peak = fc.frames[s_lo..=s_hi.min(fc.frames.len() - 1)]
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        let hat_lo = (2.20 * fps).round() as usize;
        let hat_hi = (2.25 * fps).round() as usize;
        let hat_peak = fc.frames[hat_lo..=hat_hi.min(fc.frames.len() - 1)]
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        assert!(s_peak >= 0.50, "/s/ consonant mask too low: {s_peak:.3}");
        assert!(
            hat_peak < 0.25,
            "Isolated hi-hat falsely triggered vocal_cut_mask: {hat_peak:.3}"
        );
    }

    #[test]
    fn svad_rejects_guitar_arpeggio_piano_progression_rubato_piano_and_sine_chords() {
        let sr = 44_100u32;

        let n_arp = sr as usize * 12;
        let arp_notes = [
            [196.00, 246.94, 293.66, 392.00],
            [174.61, 220.00, 261.63, 349.23],
            [164.81, 196.00, 246.94, 329.63],
            [146.83, 220.00, 293.66, 369.99],
        ];
        let beat_sec = 0.6;
        let mut guitar = vec![0.0f32; n_arp];
        for (i, s) in guitar.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat_sec).floor() as usize;
            let in_beat = t - b_idx as f64 * beat_sec;
            let bar = (b_idx / 4) % arp_notes.len();
            let note_f = arp_notes[bar][b_idx % 4];
            let env = (in_beat / 0.004).min(1.0) * (-in_beat * 4.5).exp();
            let sig = 0.55 * (2.0 * PI * note_f * t).sin()
                + 0.28 * (2.0 * PI * 2.0 * note_f * t).sin()
                + 0.14 * (2.0 * PI * 3.0 * note_f * t).sin();
            *s = (sig * env * 0.45) as f32;
        }
        let fg = extract_features(&precondition_audio(&[guitar], sr), &test_cancel()).unwrap();
        let (mean_svad_g, max_vcm_g) = svad_mean_and_max_vcm(&fg.frames);
        let (max_idx, max_svad_g) = fg
            .frames
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.svad.total_cmp(&b.1.svad))
            .map_or((0, 0.0), |(idx, f)| (idx, f.svad));
        let max_cons_g = fg
            .frames
            .iter()
            .map(|f| f.consonant_mask)
            .fold(0.0f32, f32::max);
        let mf = &fg.frames[max_idx];
        assert!(
            mean_svad_g < 0.25 && max_vcm_g < 0.40,
            "Mono acoustic guitar arpeggio falsely triggered SVAD: mean={mean_svad_g:.3}, max_vcm={max_vcm_g:.3}, max_svad={max_svad_g:.3} at idx={max_idx} (hnr={:.3}, dm={:.3}, flat={:.3}, rms={:.1}), max_cons={max_cons_g:.3}",
            mf.hnr_pitch,
            mf.delta_mfcc_norm,
            mf.flatness,
            mf.rms_db
        );

        let n_pno = sr as usize * 12;
        let pno_chords = [
            [261.63, 329.63, 392.00],
            [220.00, 261.63, 329.63],
            [174.61, 220.00, 261.63],
            [196.00, 246.94, 293.66],
        ];
        let pno_beat = 60.0 / 108.0;
        let mut piano = vec![0.0f32; n_pno];
        for (i, s) in piano.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / pno_beat).floor() as usize;
            let bar = (b_idx / 4) % pno_chords.len();
            let in_bar = t - (b_idx / 4) as f64 * (4.0 * pno_beat);
            let env = (in_bar / 0.005).min(1.0) * (-in_bar * 1.4).exp();
            let mut acc = 0.0;
            for &f in &pno_chords[bar] {
                acc += (2.0 * PI * f * t).sin() * 0.20 + (2.0 * PI * 2.0 * f * t).sin() * 0.08;
            }
            *s = (acc * env) as f32;
        }
        let fp = extract_features(&precondition_audio(&[piano], sr), &test_cancel()).unwrap();
        let (mean_svad_p, max_vcm_p) = svad_mean_and_max_vcm(&fp.frames);
        assert!(
            mean_svad_p < 0.25 && max_vcm_p < 0.40,
            "Mono piano chord progression falsely triggered SVAD: mean={mean_svad_p:.3}, max_vcm={max_vcm_p:.3}"
        );

        let n_sine = sr as usize * 8;
        let mut s_l = vec![0.0f32; n_sine];
        let mut s_r = vec![0.0f32; n_sine];
        for i in 0..n_sine {
            let t = i as f64 / sr as f64;
            s_l[i] =
                ((2.0 * PI * 220.0 * t).sin() * 0.25 + (2.0 * PI * 330.0 * t).sin() * 0.25) as f32;
            s_r[i] = ((2.0 * PI * 220.0 * t + 0.3).sin() * 0.25
                + (2.0 * PI * 330.0 * t + 0.5).sin() * 0.25) as f32;
        }
        let fs = extract_features(&precondition_audio(&[s_l, s_r], sr), &test_cancel()).unwrap();
        let (mean_svad_s, max_vcm_s) = svad_mean_and_max_vcm(&fs.frames);
        assert!(
            mean_svad_s < 0.15 && max_vcm_s < 0.20,
            "Stereo 220/330 Hz sine chord falsely triggered SVAD: mean={mean_svad_s:.3}, max_vcm={max_vcm_s:.3}"
        );

        let mut pno_beats = Vec::new();
        let mut t_acc = 0.0f64;
        let mut b_cnt = 0usize;
        while t_acc < 16.0 {
            pno_beats.push(t_acc);
            let bpm_b = 78.0 + 12.0 * (2.0 * PI * (b_cnt as f64 / 8.0)).sin();
            t_acc += 60.0 / bpm_b;
            b_cnt += 1;
        }
        let n_rub = sr as usize * 16;
        let mut rub_piano = vec![0.0f32; n_rub];
        let mut b_ptr = 0usize;
        for (i, s) in rub_piano.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            while b_ptr + 1 < pno_beats.len() && t >= pno_beats[b_ptr + 1] {
                b_ptr += 1;
            }
            let in_b = (t - pno_beats[b_ptr]).max(0.0);
            let env = (in_b / 0.005).min(1.0) * (-in_b * 2.2).exp();
            let ch = pno_chords[b_ptr % pno_chords.len()];
            let mut acc = 0.0;
            for &f in &ch {
                acc += (2.0 * PI * f * t).sin() * 0.18 + (2.0 * PI * 2.0 * f * t).sin() * 0.07;
            }
            *s = (acc * env) as f32;
        }
        let fr = extract_features(&precondition_audio(&[rub_piano], sr), &test_cancel()).unwrap();
        let (mean_svad_r, max_vcm_r) = svad_mean_and_max_vcm(&fr.frames);
        assert!(
            mean_svad_r < 0.25 && max_vcm_r < 0.40,
            "Rubato solo piano falsely triggered SVAD: mean={mean_svad_r:.3}, max_vcm={max_vcm_r:.3}"
        );
    }

    #[test]
    fn svad_rejects_vibrato_solo_cello_and_string_ensemble() {
        let sr = 44_100u32;
        let n = sr as usize * 6;
        let notes = [146.83f64, 164.81, 196.00, 174.61];

        let mut cello_tilt = vec![0.0f32; n];
        let mut ph1 = 0.0f64;
        for (i, s) in cello_tilt.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let f_base = notes[((t / 1.5) as usize) % notes.len()];
            let f0 = f_base * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
            ph1 += 2.0 * PI * f0 / sr as f64;
            let mut acc = 0.0f64;
            for k in 1..=15 {
                acc += (k as f64 * ph1).sin() / (k as f64).powf(1.2);
            }
            *s = (acc * 0.28) as f32;
        }
        let f1 = extract_features(&precondition_audio(&[cello_tilt], sr), &test_cancel()).unwrap();
        let (mean1, max_vcm1) = svad_mean_and_max_vcm(&f1.frames);
        assert!(
            mean1 < 0.10 && max_vcm1 < 0.15,
            "Cello 1/k FP: mean={mean1:.3}, max_vcm={max_vcm1:.3}"
        );

        let mut cello_body = vec![0.0f32; n];
        let mut ph2 = 0.0f64;
        for (i, s) in cello_body.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let f_base = notes[((t / 0.5) as usize) % notes.len()];
            let f0 = f_base * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
            ph2 += 2.0 * PI * f0 / sr as f64;
            let mut acc = 0.0f64;
            for k in 1..=15 {
                let fk = k as f64 * f0;
                let body = 0.55
                    / ((1.0 - (fk / 200.0).powi(2)).powi(2) + (fk / (3.0 * 200.0)).powi(2)).sqrt()
                    + 0.70
                        / ((1.0 - (fk / 460.0).powi(2)).powi(2) + (fk / (4.0 * 460.0)).powi(2))
                            .sqrt()
                    + 0.40
                        / ((1.0 - (fk / 2200.0).powi(2)).powi(2) + (fk / (5.0 * 2200.0)).powi(2))
                            .sqrt();
                acc += (body / k as f64) * (k as f64 * ph2).sin();
            }
            *s = (acc * 0.26) as f32;
        }
        let f2 = extract_features(&precondition_audio(&[cello_body], sr), &test_cancel()).unwrap();
        let (mean2, max_vcm2) = svad_mean_and_max_vcm(&f2.frames);
        assert!(
            mean2 < 0.10 && max_vcm2 < 0.15,
            "Cello body FP: mean={mean2:.3}, max_vcm={max_vcm2:.3}"
        );

        let triad = [220.0f64, 261.63, 329.63];
        let detunes = [-12.0f64, -4.0, 5.0, 11.0];
        let ens: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let mut acc = 0.0f64;
                for &f in &triad {
                    for &ct in &detunes {
                        let fc = f * 2.0f64.powf(ct / 1200.0);
                        for k in 1..=8 {
                            acc += (2.0 * PI * k as f64 * fc * t).sin() / k as f64;
                        }
                    }
                }
                (acc * 0.03) as f32
            })
            .collect();
        let f3 = extract_features(&precondition_audio(&[ens], sr), &test_cancel()).unwrap();
        let (mean3, _) = svad_mean_and_max_vcm(&f3.frames);
        let mut vcms: Vec<f32> = f3.frames.iter().map(|f| f.vocal_cut_mask).collect();
        vcms.sort_by(|a, b| a.total_cmp(b));
        let p90_vcm = vcms[(vcms.len() - 1) * 90 / 100];
        assert!(
            mean3 < 0.15 && p90_vcm < 0.25,
            "String ensemble FP: mean={mean3:.3}, p90_vcm={p90_vcm:.3}"
        );
    }

    #[test]
    fn svad_detects_steady_f0_vowel_and_autotuned_vocal_without_vibrato() {
        let sr = 44_100u32;
        let n = sr as usize * 4;

        let hb_sig: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let w = 0.5 - 0.5 * (2.0 * PI * 0.7 * t).cos();
                let a = [0.60, 0.25, 0.10, 0.04, 0.02];
                let b = [0.14, 0.12, 0.34, 0.26, 0.14];
                let mut s = 0.0f64;
                for k in 1..=5 {
                    let g = (1.0 - w) * a[k - 1] + w * b[k - 1];
                    s += g * (2.0 * PI * k as f64 * 240.0 * t).sin();
                }
                (s * 0.45) as f32
            })
            .collect();
        let f_hb = extract_features(&precondition_audio(&[hb_sig], sr), &test_cancel()).unwrap();
        let int_hb = &f_hb.frames[10..f_hb.frames.len() - 10];
        let mean_hb = int_hb.iter().map(|f| f.svad as f64).sum::<f64>() / int_hb.len() as f64;
        let frac_hb = int_hb.iter().filter(|f| f.svad >= 0.60).count() as f64 / int_hb.len() as f64;
        assert!(
            mean_hb >= 0.55 && frac_hb >= 0.75,
            "Steady-F0 HB vowel FN: mean={mean_hb:.3}, frac={frac_hb:.3}"
        );

        let vowels = [
            (730.0, 1090.0),
            (270.0, 2290.0),
            (300.0, 870.0),
            (530.0, 1840.0),
        ];
        let form_sig: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let (f1, f2) = vowels[((t / 0.8) as usize) % vowels.len()];
                (synth_formant_vowel_test(2.0 * PI * 200.0 * t, 200.0, f1, f2) * 0.45) as f32
            })
            .collect();
        let f_fm = extract_features(&precondition_audio(&[form_sig], sr), &test_cancel()).unwrap();
        let int_fm = &f_fm.frames[10..f_fm.frames.len() - 10];
        let mean_fm = int_fm.iter().map(|f| f.svad as f64).sum::<f64>() / int_fm.len() as f64;
        let max_fm = int_fm.iter().map(|f| f.svad).fold(0.0f32, f32::max);
        assert!(
            mean_fm >= 0.50 && max_fm >= 0.70,
            "Steady-F0 formant vowel FN: mean={mean_fm:.3}, max={max_fm:.3}"
        );

        let auto_notes = [261.63f64, 293.66, 329.63, 293.66];
        let mut ph_a = 0.0f64;
        let auto_sig: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let idx = ((t / 0.8) as usize) % auto_notes.len();
                let f0 = auto_notes[idx];
                let (f1, f2) = vowels[idx];
                ph_a += 2.0 * PI * f0 / sr as f64;
                (synth_formant_vowel_test(ph_a, f0, f1, f2) * 0.45) as f32
            })
            .collect();
        let f_au = extract_features(&precondition_audio(&[auto_sig], sr), &test_cancel()).unwrap();
        let int_au = &f_au.frames[10..f_au.frames.len() - 10];
        let mean_au = int_au.iter().map(|f| f.svad as f64).sum::<f64>() / int_au.len() as f64;
        let frac_au = int_au.iter().filter(|f| f.svad >= 0.60).count() as f64 / int_au.len() as f64;
        assert!(
            mean_au >= 0.60 && frac_au >= 0.70,
            "Autotuned vocal FN: mean={mean_au:.3}, frac={frac_au:.3}"
        );
    }

    #[test]
    fn high_sample_rate_192khz_preserves_physical_windowing_and_svad() {
        let sr = 192_000u32;
        let n = sr as usize * 5;
        let vowels = [
            (730.0, 1090.0),
            (270.0, 2290.0),
            (300.0, 870.0),
            (530.0, 1840.0),
        ];
        let voc: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let (f1, f2) = vowels[((t / 0.8) as usize) % vowels.len()];
                (synth_formant_vowel_test(2.0 * PI * 240.0 * t, 240.0, f1, f2) * 0.45) as f32
            })
            .collect();
        let feat = extract_features(&precondition_audio(&[voc], sr), &test_cancel()).unwrap();
        assert_eq!(feat.frame_size_main, 8192);
        assert_eq!(feat.frame_size_long, 16_384);
        assert_eq!(feat.hop_size, 2048);
        assert!((feat.frames_per_sec - 93.75).abs() < 0.01);
        let int_v = &feat.frames[10..feat.frames.len() - 10];
        let mean_v = int_v.iter().map(|f| f.svad as f64).sum::<f64>() / int_v.len() as f64;
        let max_v = int_v.iter().map(|f| f.svad).fold(0.0f32, f32::max);
        assert!(
            mean_v >= 0.45 && max_v >= 0.65,
            "192kHz vocal SVAD failed: mean={mean_v:.3}, max={max_v:.3}"
        );

        let mut ph = 0.0f64;
        let cello: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let f0 = 164.81 * 2.0f64.powf((30.0 * (2.0 * PI * 5.3 * t).sin()) / 1200.0);
                ph += 2.0 * PI * f0 / sr as f64;
                let mut acc = 0.0f64;
                for k in 1..=15 {
                    acc += (k as f64 * ph).sin() / (k as f64).powf(1.2);
                }
                (acc * 0.28) as f32
            })
            .collect();
        let fc = extract_features(&precondition_audio(&[cello], sr), &test_cancel()).unwrap();
        let mean_c = fc.frames.iter().map(|f| f.svad as f64).sum::<f64>() / fc.frames.len() as f64;
        assert!(mean_c < 0.10, "192kHz cello FP: mean={mean_c:.3}");
    }

    #[test]
    fn acf_fft_matches_direct_autocorrelation_exactly() {
        let sr = 44_100.0f64;
        let n = 44_100usize;
        let win = 1588usize;
        let tau_min = (sr / 500.0).floor() as usize;
        let tau_max = (sr / 80.0).ceil() as usize;

        let mut planner = FftPlanner::<f32>::new();
        let mut worker = AcfFftWorker::new(&mut planner, win, tau_max);

        let signals: [Vec<f32>; 3] = [
            (0..n)
                .map(|i| {
                    let t = i as f64 / sr;
                    (0.45 * (2.0 * PI * 220.0 * t).sin()
                        + 0.25 * (2.0 * PI * 440.0 * t + 0.4).sin()
                        + 0.12 * (2.0 * PI * 660.0 * t).sin()) as f32
                })
                .collect(),
            (0..n)
                .map(|i| {
                    let t = i as f64 / sr;
                    (1e-4 * (2.0 * PI * 311.13 * t).sin()) as f32
                })
                .collect(),
            (0..n)
                .map(|i| {
                    let t = i as f64 / sr;
                    let pseudo = ((i as u64).wrapping_mul(6364136223846793005).wrapping_add(1)
                        >> 33) as f64
                        / (1u64 << 31) as f64
                        * 2.0
                        - 1.0;
                    (0.3 * (2.0 * PI * 185.0 * t).sin() + 0.18 * pseudo) as f32
                })
                .collect(),
        ];

        for sig in &signals {
            for &center in &[4096usize, 12_345, 25_000] {
                let ref_pk = compute_autocorr_hnr(sig, sr, center, win, tau_min, tau_max);
                let fft_pk = worker.compute_hnr(sig, sr, center, win, tau_min, tau_max);
                assert!(
                    (ref_pk.r_max - fft_pk.r_max).abs() < 1e-4,
                    "r_max mismatch: ref={} fft={}",
                    ref_pk.r_max,
                    fft_pk.r_max
                );
                assert!(
                    (ref_pk.c_hnr - fft_pk.c_hnr).abs() < 1e-4,
                    "c_hnr mismatch: ref={} fft={}",
                    ref_pk.c_hnr,
                    fft_pk.c_hnr
                );
                assert!(
                    (ref_pk.f0_hz - fft_pk.f0_hz).abs() < 0.05,
                    "f0 mismatch: ref={} fft={}",
                    ref_pk.f0_hz,
                    fft_pk.f0_hz
                );
            }
        }
    }
}
