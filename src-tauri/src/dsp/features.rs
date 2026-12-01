use std::f64::consts::PI;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rayon::prelude::*;
use rustfft::{Fft, FftPlanner, num_complex::Complex};

use crate::error::AppError;

pub(crate) const NUM_BANDS: usize = 24;
pub(crate) const NUM_MELS: usize = 40;
pub(crate) const NUM_MFCC: usize = 16;
pub(crate) const NUM_CONTRAST: usize = 6;
pub(crate) const HPSS_BINS: usize = 216;
const CENS_THRESHOLDS: [f32; 4] = [0.05, 0.10, 0.20, 0.40];

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct PreconditionedAudio {
    pub mono: Vec<f32>,
    pub mono_vocal_bp: Vec<f32>,
    pub side: Vec<f32>,
    pub side_vocal_bp: Vec<f32>,
    pub sample_rate: u32,
    pub duration_sec: f64,
    pub is_stereo: bool,
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub(crate) struct FrameFeatures {
    pub bands4: [f32; 4],
    pub cens_chroma: [f32; 12],
    pub mel_log: [f32; NUM_MELS],
    pub mfcc: [f32; NUM_MFCC],
    pub delta_mfcc: [f32; NUM_MFCC],
    pub delta_mfcc_norm: f32,
    pub contrast: [f32; NUM_CONTRAST],
    pub svad: f32,
    pub consonant_mask: f32,
    pub vocal_cut_mask: f32,
    pub hnr_pitch: f32,
    pub low_energy: f32,

    pub chroma: [f32; 12],
    pub log_bands: [f32; NUM_BANDS],
    pub rms_db: f32,
    pub sub_bass_db: f32,
    pub centroid: f32,
    pub low_ratio: f32,
    pub flatness: f32,
    pub vocal_presence: f32,
}

#[allow(dead_code)]
pub(crate) struct ExtractedFeatures {
    pub frames: Vec<FrameFeatures>,
    pub odf_mel_raw: Vec<f64>,
    pub odf_complex_raw: Vec<f64>,
    pub odf_low_raw: Vec<f64>,
    pub odf_infogain_raw: Vec<f64>,
    pub odf_body_raw: Vec<f64>,
    pub frame_size_main: usize,
    pub frame_size_long: usize,
    pub hop_size: usize,
    pub frames_per_sec: f64,
    pub tuning_cents: f32,
}

#[derive(Debug, Clone, Copy)]
struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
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
        let fc_clamped = fc.clamp(10.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_clamped / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * std::f64::consts::FRAC_1_SQRT_2;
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
        let fc_clamped = fc.clamp(10.0f64.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_clamped / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * std::f64::consts::FRAC_1_SQRT_2;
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

struct RealFftWorker {
    n: usize,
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
            n,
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
        self.fft.process_with_scratch(&mut self.buf, &mut self.scratch);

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
        let _ = self.n;
        &self.out
    }
}

struct AcfFftWorker {
    fft: RealFftWorker,
    n_fft: usize,
    padded: Vec<f32>,
    pwr: Vec<f32>,
    prefix_sq: Vec<f64>,
}

impl AcfFftWorker {
    fn new(planner: &mut FftPlanner<f32>, dec_win: usize, eff_tau_max: usize) -> Self {
        let n_fft = (dec_win + eff_tau_max + 2).next_power_of_two().max(64);
        let fft = RealFftWorker::new(planner, n_fft);
        Self {
            fft,
            n_fft,
            padded: vec![0.0f32; n_fft],
            pwr: vec![0.0f32; n_fft],
            prefix_sq: vec![0.0f64; dec_win + 1],
        }
    }

    fn compute_hnr(
        &mut self,
        mono: &[f32],
        sr: f64,
        center: usize,
        win: usize,
        tau_min: usize,
        tau_max: usize,
    ) -> (f32, f32, f32) {
        let total = mono.len();
        if total < win || tau_max <= tau_min {
            return (0.0, 0.0, 0.0);
        }
        let half = win / 2;
        let start = center.saturating_sub(half).min(total - win);
        let slice = &mono[start..start + win];

        let step = (sr / 48_000.0).floor().max(1.0) as usize;
        let dec_win = if step > 1 {
            (win + step - 1) / step
        } else {
            win
        };
        let eff_sr = sr / step as f64;
        let eff_tau_min = (tau_min / step).max(2);
        let eff_tau_max = (tau_max / step).min(dec_win / 2);
        if dec_win < 16 || eff_tau_max <= eff_tau_min || dec_win + eff_tau_max >= self.n_fft {
            return (0.0, 0.0, 0.0);
        }

        let mut mean = 0.0f64;
        if step == 1 {
            for &s in &slice[..dec_win] {
                mean += s as f64;
            }
        } else {
            for i in 0..dec_win {
                mean += slice[i * step] as f64;
            }
        }
        mean /= dec_win as f64;

        self.prefix_sq[0] = 0.0;
        if step == 1 {
            for i in 0..dec_win {
                let v = slice[i] as f64 - mean;
                self.prefix_sq[i + 1] = self.prefix_sq[i] + v * v;
            }
        } else {
            for i in 0..dec_win {
                let v = slice[i * step] as f64 - mean;
                self.prefix_sq[i + 1] = self.prefix_sq[i] + v * v;
            }
        }

        let total_sq = self.prefix_sq[dec_win];
        if total_sq <= 1e-10 {
            return (0.0, 0.0, 0.0);
        }

        // Normalize into O(1) amplitude for maximal f32 FFT dynamic range;
        // scale factor cancels out exactly in the normalized correlation r(tau).
        let inv_scale = (dec_win as f64 / total_sq).sqrt();
        if step == 1 {
            for i in 0..dec_win {
                self.padded[i] = ((slice[i] as f64 - mean) * inv_scale) as f32;
            }
        } else {
            for i in 0..dec_win {
                self.padded[i] = ((slice[i * step] as f64 - mean) * inv_scale) as f32;
            }
        }
        self.padded[dec_win..self.n_fft].fill(0.0);

        let n_half = self.n_fft / 2;
        {
            let spec = self.fft.forward(&self.padded);
            self.pwr[0] = spec[0].norm_sqr();
            self.pwr[n_half] = spec[n_half].norm_sqr();
            for k in 1..n_half {
                let p = spec[k].norm_sqr();
                self.pwr[k] = p;
                self.pwr[self.n_fft - k] = p;
            }
        }

        let acf_spec = self.fft.forward(&self.pwr);
        let dot_scale = total_sq / (dec_win as f64 * self.n_fft as f64);

        let prefix_sq = &self.prefix_sq;
        let eval_tau = |tau: usize| -> f64 {
            let len = dec_win - tau;
            if len < 8 {
                return 0.0;
            }
            let dot = acf_spec[tau].re as f64 * dot_scale;
            let e0 = prefix_sq[len];
            let e1 = total_sq - prefix_sq[tau];
            let denom = (e0 * e1).sqrt();
            if denom > 1e-12 {
                (dot / denom).clamp(-1.0, 1.0)
            } else {
                0.0
            }
        };

        let mut best_tau = eff_tau_min;
        let mut best_r = f64::NEG_INFINITY;
        let mut tau = eff_tau_min;
        while tau <= eff_tau_max {
            let r = eval_tau(tau);
            if r > best_r {
                best_r = r;
                best_tau = tau;
            }
            tau += 2;
        }

        let lo = best_tau.saturating_sub(2).max(eff_tau_min);
        let hi = (best_tau + 2).min(eff_tau_max);
        let mut refined_tau = best_tau;
        for t in lo..=hi {
            let r = eval_tau(t);
            if r > best_r {
                best_r = r;
                refined_tau = t;
            }
        }

        let mut f0_tau = refined_tau;
        if best_r >= 0.44 {
            let thresh = 0.94 * best_r;
            for div in [3usize, 2] {
                let sub = (refined_tau as f64 / div as f64).round() as usize;
                if sub >= eff_tau_min {
                    let s_lo = sub.saturating_sub(2).max(eff_tau_min);
                    let s_hi = (sub + 2).min(eff_tau_max);
                    let mut sub_best_t = s_lo;
                    let mut sub_best_r = f64::NEG_INFINITY;
                    for t in s_lo..=s_hi {
                        let r = eval_tau(t);
                        if r > sub_best_r {
                            sub_best_r = r;
                            sub_best_t = t;
                        }
                    }
                    if sub_best_r >= thresh {
                        f0_tau = sub_best_t;
                        break;
                    }
                }
            }
        }

        let tau_f64 = if f0_tau > eff_tau_min && f0_tau < eff_tau_max {
            let y_prev = eval_tau(f0_tau - 1);
            let y_curr = eval_tau(f0_tau);
            let y_next = eval_tau(f0_tau + 1);
            let denom = y_prev - 2.0 * y_curr + y_next;
            if denom < -1e-12 {
                f0_tau as f64 + (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
            } else {
                f0_tau as f64
            }
        } else {
            f0_tau as f64
        };

        let r_max = best_r.clamp(0.0, 1.0) as f32;
        let c_hnr = ((r_max - 0.48) / 0.36).clamp(0.0, 1.0);
        let f0_hz = if r_max >= 0.44 && tau_f64 > 0.0 {
            (eff_sr / tau_f64) as f32
        } else {
            0.0
        };
        (r_max, c_hnr, f0_hz)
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
            side: Vec::new(),
            side_vocal_bp: Vec::new(),
            sample_rate,
            duration_sec: 0.0,
            is_stereo: false,
        };
    }

    let sanitize = |v: f32| -> f64 {
        if v.is_finite() { v as f64 } else { 0.0 }
    };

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
            let c_w = std::f64::consts::FRAC_1_SQRT_2;
            let s_w = std::f64::consts::FRAC_1_SQRT_2;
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
    let mut m_hpf = Biquad::highpass(260.0, sr);
    let mut m_lpf = Biquad::lowpass(3400.0, sr);
    let mono_vocal_bp: Vec<f32> = mono_f64
        .iter()
        .map(|&s| m_lpf.process(m_hpf.process(s)) as f32)
        .collect();
    let side: Vec<f32> = side_f64.iter().map(|&v| v as f32).collect();

    let side_vocal_bp = if is_stereo {
        let mut hpf = Biquad::highpass(300.0, sr);
        let mut lpf = Biquad::lowpass(3400.0, sr);
        side_f64
            .iter()
            .map(|&s| lpf.process(hpf.process(s)) as f32)
            .collect()
    } else {
        Vec::new()
    };

    PreconditionedAudio {
        mono,
        mono_vocal_bp,
        side,
        side_vocal_bp,
        sample_rate,
        duration_sec,
        is_stereo,
    }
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

#[allow(dead_code)]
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
    let sr = pre.sample_rate as f64;
    let frame_size_main = main_frame_size(pre.sample_rate);
    let frame_size_long = frame_size_main * 2;
    let hop_size = frame_size_main / 4;
    let frames_per_sec = sr / hop_size as f64;

    if total_frames < frame_size_main || pre.sample_rate == 0 {
        return Ok(ExtractedFeatures {
            frames: Vec::new(),
            odf_mel_raw: Vec::new(),
            odf_complex_raw: Vec::new(),
            odf_low_raw: Vec::new(),
            odf_infogain_raw: Vec::new(),
            odf_body_raw: Vec::new(),
            frame_size_main,
            frame_size_long,
            hop_size,
            frames_per_sec,
            tuning_cents: 0.0,
        });
    }

    let num_frames = (total_frames - frame_size_main) / hop_size + 1;
    let hann_main: Vec<f32> = (0..frame_size_main)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / frame_size_main as f64).cos() as f32)
        .collect();
    let hann_long: Vec<f32> = (0..frame_size_long)
        .map(|i| 0.5 - 0.5 * (2.0 * PI * i as f64 / frame_size_long as f64).cos() as f32)
        .collect();

    let half_main = frame_size_main / 2 + 1;
    let half_long = frame_size_long / 2 + 1;
    let bin_freq_main: Vec<f64> = (0..half_main)
        .map(|k| k as f64 * sr / frame_size_main as f64)
        .collect();
    let bin_freq_long: Vec<f64> = (0..half_long)
        .map(|k| k as f64 * sr / frame_size_long as f64)
        .collect();

    let norm_main = 1.0 / (frame_size_main as f64 * (0.375 * frame_size_main as f64));
    let norm_long = 1.0 / (frame_size_long as f64 * (0.375 * frame_size_long as f64));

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
    let acf_dec_win = if acf_step > 1 {
        (acf_win + acf_step - 1) / acf_step
    } else {
        acf_win
    };
    let acf_eff_tau_max = (acf_tau_max / acf_step).min(acf_dec_win / 2);

    let bin_range_half_open = |bin_freq: &[f64], f_lo: f64, f_hi: f64| -> (usize, usize) {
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
        if lo == bin_freq.len() { (1, 1) } else { (lo, hi) }
    };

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
        .find(|&k| bin_freq_long[k] >= 55.0)
        .unwrap_or(half_long);
    let tuning_bin_hi = (2..half_long.saturating_sub(1))
        .rfind(|&k| bin_freq_long[k] <= 3520.0)
        .map_or(0, |k| k + 1);

    let complex_max_bin = (1..half_main)
        .rfind(|&k| bin_freq_main[k] <= (0.48 * sr).min(8000.0))
        .unwrap_or(half_main - 1);
    let body_mel_count = (0..NUM_MELS)
        .filter(|&m| {
            let mel_min = hz_to_mel(20.0);
            let mel_max = hz_to_mel((0.48 * sr).min(16_000.0).max(80.0));
            let m_hz = mel_to_hz(mel_min + (mel_max - mel_min) * ((m + 1) as f64 / (NUM_MELS + 1) as f64));
            m_hz <= 3400.0
        })
        .count()
        .max(8);

    let chunk_size = (num_frames / 32).max(64);
    let chunk_ranges: Vec<(usize, usize)> = (0..num_frames)
        .step_by(chunk_size)
        .map(|s| (s, (s + chunk_size).min(num_frames)))
        .collect();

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
        low_ratio: f32,
        flatness: f32,
        b_voc_st_db: f32,
        c_ratio: f32,
        c_tonal: f32,
        c_hnr: f32,
        c_center: f32,
        hnr_pitch: f32,
        f0_hz: f32,
        is_voiced: bool,
        e_freq: [f64; 7],
        h_idx: [f64; 8],
        b_voc: [f64; 6],
        top1_voc_conc: f32,
        hf_zcr: f32,
        high_to_voc_ratio: f32,
        odf_complex: f64,
        hpss_row: [f32; HPSS_BINS],
        tuning_hist: [f64; 25],
    }

    let total_chunks = chunk_ranges.len().max(1);
    let completed_chunks = AtomicUsize::new(0);

    let chunk_results: Result<Vec<Vec<FrameIntermediate>>, AppError> = chunk_ranges
        .par_iter()
        .map_init(
            || {
                let mut planner = FftPlanner::<f32>::new();
                let fft_main = RealFftWorker::new(&mut planner, frame_size_main);
                let fft_long = RealFftWorker::new(&mut planner, frame_size_long);
                let acf_worker = AcfFftWorker::new(&mut planner, acf_dec_win, acf_eff_tau_max);
                let win_main = vec![0.0f32; frame_size_main];
                let win_long = vec![0.0f32; frame_size_long];
                let win_side = vec![0.0f32; frame_size_main];
                let prev1 = vec![Complex::new(0.0f32, 0.0f32); complex_max_bin + 1];
                let prev2 = vec![Complex::new(0.0f32, 0.0f32); complex_max_bin + 1];
                let pwr_main = vec![0.0f64; half_main];
                let mag_main = vec![0.0f64; half_main];
                let pwr_long = vec![0.0f64; half_long];
                let pwr_side_main = vec![0.0f64; half_main];
                let mag_buf = Vec::<f64>::with_capacity(half_main);
                (
                    fft_main,
                    fft_long,
                    acf_worker,
                    win_main,
                    win_long,
                    win_side,
                    prev1,
                    prev2,
                    pwr_main,
                    mag_main,
                    pwr_long,
                    pwr_side_main,
                    mag_buf,
                )
            },
            |(
                fft_main,
                fft_long,
                acf_worker,
                win_main,
                win_long,
                win_side,
                prev1,
                prev2,
                pwr_main,
                mag_main,
                pwr_long,
                pwr_side_main,
                mag_buf,
            ),
             &(c_start, c_end)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(AppError::Cancelled);
                }
                let prefix_start = c_start.saturating_sub(2);
                let mut out = Vec::with_capacity(c_end - c_start);

                for v in prev1.iter_mut() {
                    *v = Complex::new(0.0, 0.0);
                }
                for v in prev2.iter_mut() {
                    *v = Complex::new(0.0, 0.0);
                }
                let mut prev_mag_sum = 0.0f64;

                for t in prefix_start..c_end {
                    let offset_main = t * hop_size;
                    let slice_main = &pre.mono[offset_main..offset_main + frame_size_main];

                    let mut energy = 0.0f64;
                    let mut zc = 0usize;
                    let mut prev_s = slice_main[0];
                    for i in 0..frame_size_main {
                        let s = slice_main[i];
                        energy += (s as f64) * (s as f64);
                        win_main[i] = s * hann_main[i];
                        if i > 0 && ((prev_s <= 0.0 && s > 0.0) || (prev_s >= 0.0 && s < 0.0)) {
                            zc += 1;
                        }
                        prev_s = s;
                    }
                    let hf_zcr = (zc as f64 / (frame_size_main - 1).max(1) as f64) as f32;
                    let rms = (energy / frame_size_main as f64).sqrt();
                    let rms_db = if rms > 1e-6 {
                        (20.0 * rms.log10()) as f32
                    } else {
                        -120.0
                    };

                    if rms <= 1e-7 {
                        for k in 0..=complex_max_bin {
                            prev2[k] = prev1[k];
                            prev1[k] = Complex::new(0.0, 0.0);
                        }
                        prev_mag_sum = 0.0;
                        if t >= c_start {
                            out.push(FrameIntermediate {
                                bands4: [-120.0; 4],
                                mel_log: [-23.02585; NUM_MELS],
                                mfcc: [0.0; NUM_MFCC],
                                contrast: [0.0; NUM_CONTRAST],
                                low_energy: 0.0,
                                log_bands: [0.0; NUM_BANDS],
                                rms_db: -120.0,
                                sub_bass_db: -120.0,
                                centroid: 0.0,
                                low_ratio: 0.0,
                                flatness: 0.0,
                                b_voc_st_db: -120.0,
                                c_ratio: 0.0,
                                c_tonal: 0.0,
                                c_hnr: 0.0,
                                c_center: if pre.is_stereo { 0.0 } else { 0.5 },
                                hnr_pitch: 0.0,
                                f0_hz: 0.0,
                                is_voiced: false,
                                e_freq: [0.0; 7],
                                h_idx: [0.0; 8],
                                b_voc: [0.0; 6],
                                top1_voc_conc: 0.0,
                                hf_zcr: 0.0,
                                high_to_voc_ratio: 0.0,
                                odf_complex: 0.0,
                                hpss_row: [0.0; HPSS_BINS],
                                tuning_hist: [0.0; 25],
                            });
                        }
                        continue;
                    }

                    let center = offset_main + frame_size_main / 2;
                    let long_origin = center as isize - (frame_size_long / 2) as isize;
                    for i in 0..frame_size_long {
                        let idx = long_origin + i as isize;
                        let s = if idx >= 0 && (idx as usize) < total_frames {
                            pre.mono[idx as usize]
                        } else {
                            0.0
                        };
                        win_long[i] = s * hann_long[i];
                    }

                    let spec_main = fft_main.forward(win_main);
                    let spec_long = fft_long.forward(win_long);

                    let mut cur_mag_sum = 0.0f64;
                    let mut complex_res_sum = 0.0f64;
                    if t >= c_start && t >= 2 && rms_db > -65.0 {
                        for k in 1..=complex_max_bin {
                            let x = spec_main[k];
                            let mag = (x.re as f64 * x.re as f64 + x.im as f64 * x.im as f64).sqrt();
                            cur_mag_sum += mag;

                            let x1 = prev1[k];
                            let x2 = prev2[k];
                            let m1 = (x1.re * x1.re + x1.im * x1.im).sqrt() + 1e-9;
                            let m2 = (x2.re * x2.re + x2.im * x2.im).sqrt() + 1e-9;
                            let u1 = x1 / m1;
                            let u2_conj = x2.conj() / m2;
                            let pred = u1 * x1 * u2_conj;
                            let diff = x - pred;
                            complex_res_sum +=
                                (diff.re as f64 * diff.re as f64 + diff.im as f64 * diff.im as f64)
                                    .sqrt();
                        }
                    } else {
                        for k in 1..=complex_max_bin {
                            let x = spec_main[k];
                            cur_mag_sum +=
                                (x.re as f64 * x.re as f64 + x.im as f64 * x.im as f64).sqrt();
                        }
                    }

                    let odf_complex = if t >= c_start && t >= 2 && rms_db > -65.0 {
                        complex_res_sum / (0.5 * (cur_mag_sum + prev_mag_sum) + 1e-3)
                    } else {
                        0.0
                    };

                    for k in 0..=complex_max_bin {
                        prev2[k] = prev1[k];
                        prev1[k] = spec_main[k];
                    }
                    prev_mag_sum = cur_mag_sum;

                    if t < c_start {
                        continue;
                    }

                    for k in 0..half_main {
                        let c = spec_main[k];
                        pwr_main[k] = c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64;
                    }
                    for k in 0..half_long {
                        let c = spec_long[k];
                        pwr_long[k] = c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64;
                    }

                    let mut p_sub = 0.0f64;
                    let mut p_low_mid = 0.0f64;
                    let mut p_low_mid_svad = 0.0f64;
                    let mut low_mag_long = 0.0f64;
                    for k in 1..long_400_end {
                        let f = bin_freq_long[k];
                        let p = pwr_long[k];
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
                    let mut low_power = 0.0f64;
                    let mut mag_sum = 0.0f64;
                    let mut weighted_freq = 0.0f64;
                    let mut log_power_sum = 0.0f64;
                    let mut active_bins = 0usize;

                    let high_max_hz = (0.48 * sr).min(16_000.0);
                    mag_main[0] = pwr_main[0].sqrt();
                    for k in 1..half_main {
                        let f = bin_freq_main[k];
                        let p = pwr_main[k];
                        let m = p.sqrt();
                        mag_main[k] = m;
                        let lp = (p + 1e-12).ln();
                        total_power += p;
                        mag_sum += m;
                        weighted_freq += m * f;
                        log_power_sum += lp;
                        active_bins += 1;

                        if f < 250.0 {
                            low_power += p;
                        }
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
                        let k_hi = (peak_voc_k + 2).min(half_main - 1);
                        let mut peak_band_p = 0.0f64;
                        for k in k_lo..=k_hi {
                            if (300.0..=3400.0).contains(&bin_freq_main[k]) {
                                peak_band_p += pwr_main[k];
                            }
                        }
                        (peak_band_p / p_voc).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };

                    let db_from_power_long =
                        |p: f64| -> f32 { (10.0 * (2.0 * p * norm_long + 1e-12).log10()) as f32 };
                    let db_from_power_main =
                        |p: f64| -> f32 { (10.0 * (2.0 * p * norm_main + 1e-12).log10()) as f32 };

                    let b_sub_db = db_from_power_long(p_sub);
                    let b_lowmid_db = db_from_power_long(p_low_mid);
                    let b_voc_db = db_from_power_main(p_voc);
                    let b_high_db = db_from_power_main(p_high);
                    let bands4 = [b_sub_db, b_lowmid_db, b_voc_db, b_high_db];

                    let p_voc_norm = p_voc * norm_main;
                    let p_high_norm = p_high * norm_main;
                    let p_lowmid_norm = p_low_mid_svad * norm_long;

                    let (c_center, p_side_voc_norm) = if pre.is_stereo {
                        let s_slice = &pre.side_vocal_bp[offset_main..offset_main + frame_size_main];
                        let mut s_win_sq = 0.0f64;
                        for i in 0..frame_size_main {
                            let w = s_slice[i] as f64 * hann_main[i] as f64;
                            s_win_sq += w * w;
                        }
                        let p_side_voc = 0.5 * frame_size_main as f64 * s_win_sq;
                        let ms_sum = p_voc + p_side_voc;
                        let center = if ms_sum > 1e-12 {
                            (((p_voc / ms_sum) - 0.55) / 0.45).clamp(0.0, 1.0) as f32
                        } else {
                            0.0
                        };
                        (center, p_side_voc * norm_main)
                    } else {
                        (0.5, 0.0)
                    };

                    let p_voc_stereo_norm = p_voc_norm + p_side_voc_norm;
                    let b_voc_stereo_db =
                        (10.0 * (2.0 * p_voc_stereo_norm + 1e-12).log10()) as f32;
                    let r_voc = p_voc_stereo_norm
                        / (p_voc_stereo_norm + p_high_norm + 0.20 * p_lowmid_norm + 1e-12);
                    let c_ratio = if b_voc_stereo_db > -54.0 {
                        ((r_voc - 0.22) / 0.43).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };

                    let c_tonal = if voc_bins > 0 && p_voc > 1e-12 {
                        let v_geo = (voc_log_sum / voc_bins as f64).exp();
                        let v_arith = p_voc / voc_bins as f64;
                        let flat_voc = (v_geo / v_arith.max(1e-12)).clamp(0.0, 1.0);
                        ((0.55 - flat_voc) / 0.42).clamp(0.0, 1.0) as f32
                    } else {
                        0.0
                    };

                    let (hnr_pitch, f0_hz, hnr_side) = if b_voc_stereo_db <= -62.0 {
                        (0.0, 0.0, 0.0)
                    } else {
                        let (hnr_mono, _, f0_mono) = acf_worker.compute_hnr(
                            &pre.mono_vocal_bp,
                            sr,
                            center,
                            acf_win,
                            acf_tau_min,
                            acf_tau_max,
                        );
                        if pre.is_stereo && p_side_voc_norm > 1e-10 {
                            let (hnr_side, _, f0_side) = acf_worker.compute_hnr(
                                &pre.side_vocal_bp,
                                sr,
                                center,
                                acf_win,
                                acf_tau_min,
                                acf_tau_max,
                            );
                            let hnr = hnr_mono.max(hnr_side);
                            let f0 = if hnr_side > hnr_mono + 0.03 && f0_side > 0.0 {
                                f0_side
                            } else if f0_mono > 0.0 {
                                f0_mono
                            } else {
                                f0_side
                            };
                            (hnr, f0, hnr_side)
                        } else {
                            (hnr_mono, f0_mono, 0.0)
                        }
                    };
                    let c_hnr = ((hnr_pitch - 0.50) / 0.30).clamp(0.0, 1.0);

                    let is_voiced = hnr_pitch >= 0.48 && f0_hz > 0.0;
                    let (e_freq, h_idx, b_voc) = if is_voiced {
                        let use_side = pre.is_stereo
                            && hnr_side >= 0.46
                            && p_side_voc_norm > 0.20 * p_voc_norm;
                        if use_side {
                            let s_slice =
                                &pre.side_vocal_bp[offset_main..offset_main + frame_size_main];
                            for i in 0..frame_size_main {
                                win_side[i] = s_slice[i] * hann_main[i];
                            }
                            let spec_side = fft_main.forward(win_side);
                            for k in 0..half_main {
                                let c = spec_side[k];
                                pwr_side_main[k] = c.re as f64 * c.re as f64 + c.im as f64 * c.im as f64;
                            }
                        }
                        extract_formant_invariants(
                            &pwr_main,
                            &pwr_long,
                            if use_side { Some(&pwr_side_main) } else { None },
                            &bin_freq_main,
                            sr,
                            frame_size_main,
                            frame_size_long,
                            norm_main,
                            norm_long,
                            f0_hz as f64,
                        )
                    } else {
                        ([0.0; 7], [0.0; 8], [0.0; 6])
                    };

                    let high_to_voc_ratio =
                        (p_high_norm / (p_voc_norm + p_high_norm + 1e-12)) as f32;

                    let mut mel_log = [0.0f32; NUM_MELS];
                    for (m, filter) in mel_filters.iter().enumerate() {
                        let mut e = 0.0f64;
                        for &(k, w) in filter {
                            e += w * pwr_main[k] * norm_main;
                        }
                        mel_log[m] = e.max(1e-10).ln() as f32;
                    }

                    let mut mfcc = [0.0f32; NUM_MFCC];
                    for (c, row) in dct_matrix.iter().enumerate() {
                        let mut s = 0.0f64;
                        for m in 0..NUM_MELS {
                            s += mel_log[m] as f64 * row[m];
                        }
                        mfcc[c] = s as f32;
                    }

                    let mut contrast = [0.0f32; NUM_CONTRAST];
                    contrast[0] = band_spectral_contrast_range(
                        &pwr_long,
                        norm_long,
                        contrast_range_0.0,
                        contrast_range_0.1,
                        mag_buf,
                    );
                    for (b, &(k_lo, k_hi)) in contrast_ranges_main_bins.iter().enumerate() {
                        contrast[b + 1] = band_spectral_contrast_range(
                            &pwr_main,
                            norm_main,
                            k_lo,
                            k_hi,
                            mag_buf,
                        );
                    }

                    let mut band_mag = [0.0f64; NUM_BANDS];
                    let mag_scale_long_to_main =
                        frame_size_main as f64 / frame_size_long as f64;
                    for (b, &(use_long, k_lo, k_hi)) in band_bin_ranges.iter().enumerate() {
                        if use_long {
                            let mut s = 0.0f64;
                            for k in k_lo..k_hi {
                                s += pwr_long[k].sqrt();
                            }
                            band_mag[b] = s * mag_scale_long_to_main;
                        } else {
                            let mut s = 0.0f64;
                            for k in k_lo..k_hi {
                                s += mag_main[k];
                            }
                            band_mag[b] = s;
                        }
                    }
                    let mut log_bands = [0.0f32; NUM_BANDS];
                    for b in 0..NUM_BANDS {
                        log_bands[b] = (1.0 + band_mag[b]).ln() as f32;
                    }

                    let mut hpss_row = [0.0f32; HPSS_BINS];
                    for (m, proj) in hpss_proj.iter().enumerate() {
                        let mut p_sum = 0.0f64;
                        if proj.use_long {
                            for &(k, w) in &proj.weights {
                                p_sum += w * pwr_long[k];
                            }
                            hpss_row[m] = (2.0 * p_sum * norm_long) as f32;
                        } else {
                            for &(k, w) in &proj.weights {
                                p_sum += w * pwr_main[k];
                            }
                            hpss_row[m] = (2.0 * p_sum * norm_main) as f32;
                        }
                    }

                    let mut tuning_hist = [0.0f64; 25];
                    if rms_db > -60.0 && tuning_bin_lo < tuning_bin_hi {
                        let df_long = sr / frame_size_long as f64;
                        for k in tuning_bin_lo..tuning_bin_hi {
                            if pwr_long[k] > pwr_long[k - 1] && pwr_long[k] >= pwr_long[k + 1] {
                                let y0 = (pwr_long[k - 1] + 1e-18).ln();
                                let y1 = (pwr_long[k] + 1e-18).ln();
                                let y2 = (pwr_long[k + 1] + 1e-18).ln();
                                let denom = y0 - 2.0 * y1 + y2;
                                let delta = if denom < -1e-12 {
                                    (0.5 * (y0 - y2) / denom).clamp(-0.5, 0.5)
                                } else {
                                    0.0
                                };
                                let f_peak = (k as f64 + delta) * df_long;
                                let cents = 1200.0 * (f_peak / 440.0).log2();
                                let wrapped = (cents + 50.0).rem_euclid(100.0);
                                let bin = ((wrapped / 4.0).floor() as usize).min(24);
                                tuning_hist[bin] += pwr_long[k].sqrt();
                            }
                        }
                    }

                    let centroid = if mag_sum > 1e-12 {
                        (weighted_freq / mag_sum) as f32
                    } else {
                        0.0
                    };
                    let low_ratio = if total_power > 1e-12 {
                        (low_power / total_power).clamp(0.0, 1.0) as f32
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

                    let low_mag_scaled = low_mag_long * (2.0 * norm_long).sqrt() * 2000.0;
                    out.push(FrameIntermediate {
                        bands4,
                        mel_log,
                        mfcc,
                        contrast,
                        low_energy: (1.0 + low_mag_scaled).ln() as f32,
                        log_bands,
                        rms_db,
                        sub_bass_db: b_sub_db,
                        centroid,
                        low_ratio,
                        flatness,
                        b_voc_st_db: b_voc_stereo_db,
                        c_ratio,
                        c_tonal,
                        c_hnr,
                        c_center,
                        hnr_pitch,
                        f0_hz,
                        is_voiced,
                        e_freq,
                        h_idx,
                        b_voc,
                        top1_voc_conc,
                        hf_zcr,
                        high_to_voc_ratio,
                        odf_complex,
                        hpss_row,
                        tuning_hist,
                    });
                }
                let done = completed_chunks.fetch_add(1, Ordering::Relaxed) + 1;
                if done == total_chunks || done % 2 == 0 {
                    let frac = (done as f32 / total_chunks as f32).clamp(0.0, 1.0);
                    on_progress(0.08 + 0.14 * frac, "Спектральный анализ (STFT)");
                }
                Ok(out)
            },
        )
        .collect();

    let inter: Vec<FrameIntermediate> = chunk_results?.into_iter().flatten().collect();
    check_cancelled(cancel)?;
    on_progress(0.23, "Разделение гармоник и перкуссии");

    let mut s_harm = vec![0.0f32; num_frames * HPSS_BINS];
    for (t, f) in inter.iter().enumerate() {
        let base = t * HPSS_BINS;
        s_harm[base..base + HPSS_BINS].copy_from_slice(&f.hpss_row);
    }

    let l_h = make_odd((0.20 * frames_per_sec).round() as usize).clamp(9, 25);
    let l_p = 25usize;
    let h_comp = compute_hpss_harmonic(&s_harm, num_frames, l_h, l_p);
    check_cancelled(cancel)?;
    on_progress(0.27, "Анализ хромы и вокальной активности");

    let mut tuning_accum = [0.0f64; 25];
    for (t, f) in inter.iter().enumerate() {
        if f.rms_db <= -60.0 {
            continue;
        }
        let base = t * HPSS_BINS;
        let h_sum: f64 = h_comp[base..base + HPSS_BINS].iter().map(|&v| v as f64).sum();
        let s_sum: f64 = s_harm[base..base + HPSS_BINS].iter().map(|&v| v as f64).sum();
        let h_weight = (h_sum / (s_sum + 1e-12)).powi(2);
        for (b, acc) in tuning_accum.iter_mut().enumerate() {
            *acc += f.tuning_hist[b] * h_weight;
        }
    }
    let (tuning_cents, delta_st) = estimate_global_tuning(&tuning_accum);
    let rms_vec: Vec<f32> = inter.iter().map(|f| f.rms_db).collect();
    let cens = compute_cens_chroma(&h_comp, &rms_vec, num_frames, delta_st, frames_per_sec);

    let mut delta_mfcc_all = vec![[0.0f32; NUM_MFCC]; num_frames];
    let mut delta_mfcc_norm_all = vec![0.0f32; num_frames];
    for t in 0..num_frames {
        let mut norm_sq = 0.0f64;
        for c in 0..NUM_MFCC {
            let mut num = 0.0f64;
            for n in 1..=2isize {
                let tp = (t as isize + n).clamp(0, num_frames as isize - 1) as usize;
                let tm = (t as isize - n).clamp(0, num_frames as isize - 1) as usize;
                num += n as f64 * (inter[tp].mfcc[c] - inter[tm].mfcc[c]) as f64;
            }
            let d = (num / 10.0) as f32;
            delta_mfcc_all[t][c] = d;
            if c >= 1 {
                norm_sq += (d as f64) * (d as f64);
            }
        }
        delta_mfcc_norm_all[t] = norm_sq.sqrt() as f32;
    }

    let mut voc_dbs: Vec<f32> = inter
        .iter()
        .map(|f| f.b_voc_st_db)
        .filter(|&db| db > -80.0)
        .collect();
    let voc_floor_db = if voc_dbs.is_empty() {
        -54.0
    } else {
        voc_dbs.sort_by(|a, b| a.total_cmp(b));
        let p95 = voc_dbs[(voc_dbs.len() - 1) * 95 / 100];
        (p95 - 28.0).max(-54.0)
    };

    let onset_mark_rad = (0.045 * frames_per_sec).round().max(2.0) as usize;
    let mut is_onset = vec![false; num_frames];
    let mut is_voc_onset = vec![false; num_frames];
    for t in 1..num_frames {
        let prev_lo = t.saturating_sub(2);
        let prev_voc_min = inter[prev_lo..t]
            .iter()
            .map(|f| f.b_voc_st_db)
            .fold(f32::INFINITY, f32::min);
        if inter[t].b_voc_st_db - prev_voc_min > 3.5 {
            let v_lo = t.saturating_sub(2);
            let v_hi = (t + 3).min(num_frames);
            for flag in &mut is_voc_onset[v_lo..v_hi] {
                *flag = true;
            }
            let o_lo = t.saturating_sub(onset_mark_rad);
            let o_hi = (t + onset_mark_rad + 1).min(num_frames);
            for flag in &mut is_onset[o_lo..o_hi] {
                *flag = true;
            }
        }
    }

    let fwd_rad = (0.12 * frames_per_sec).round().max(4.0) as usize;
    let half_rad = (fwd_rad / 2).max(1);
    let mut is_pluck_decay = vec![false; num_frames];
    for t in 0..num_frames {
        let t_mid = (t + half_rad).min(num_frames - 1);
        let t_fwd = (t + fwd_rad).min(num_frames - 1);
        let d_total = inter[t].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        let d_first = inter[t].b_voc_st_db - inter[t_mid].b_voc_st_db;
        let d_second = inter[t_mid].b_voc_st_db - inter[t_fwd].b_voc_st_db;
        is_pluck_decay[t] = d_total > 2.2 && d_first > 0.7 && d_second > 0.7;
    }

    let vib_rad = (0.085 * frames_per_sec).round().max(2.0) as usize;
    let mut smoothed_ok = vec![false; num_frames];
    let mut e_smooth = vec![[0.0f64; 7]; num_frames];
    let mut h_smooth = vec![[0.0f64; 8]; num_frames];
    let mut b_smooth = vec![[0.0f64; 6]; num_frames];
    for t in 0..num_frames {
        if !inter[t].is_voiced || inter[t].b_voc_st_db <= voc_floor_db || is_pluck_decay[t] {
            continue;
        }
        let lo = t.saturating_sub(vib_rad);
        let hi = (t + vib_rad + 1).min(num_frames);
        let mut e_acc = [0.0f64; 7];
        let mut h_acc = [0.0f64; 8];
        let mut b_acc = [0.0f64; 6];
        let mut w_sum = 0.0f64;
        let mut cnt = 0usize;
        for u in lo..hi {
            if inter[u].is_voiced
                && inter[u].b_voc_st_db > voc_floor_db
                && !is_onset[u]
                && !is_pluck_decay[u]
            {
                let dist = (u as f64 - t as f64).abs();
                let w = 0.5 + 0.5 * (PI * dist / (vib_rad + 1) as f64).cos();
                for d in 0..7 {
                    e_acc[d] += w * inter[u].e_freq[d];
                }
                for d in 0..8 {
                    h_acc[d] += w * inter[u].h_idx[d];
                }
                for d in 0..6 {
                    b_acc[d] += w * inter[u].b_voc[d];
                }
                w_sum += w;
                cnt += 1;
            }
        }
        if cnt >= 3 && w_sum > 1e-12 {
            smoothed_ok[t] = true;
            for d in 0..7 {
                e_smooth[t][d] = e_acc[d] / w_sum;
            }
            for d in 0..8 {
                h_smooth[t][d] = h_acc[d] / w_sum;
            }
            for d in 0..6 {
                b_smooth[t][d] = b_acc[d] / w_sum;
            }
        }
    }

    let art_rad = (1.40 * frames_per_sec).round().max(6.0) as usize;
    let min_cnt = ((0.18 * frames_per_sec).round() as usize).max(5);
    let expr_rad = (0.35 * frames_per_sec).round().max(5.0) as usize;
    let mut hnr_buf = Vec::<f32>::with_capacity(art_rad * 2 + 1);
    let mut idx_ok = Vec::<usize>::with_capacity(art_rad * 2 + 1);
    let mut svad_raw_all = vec![0.0f32; num_frames];
    for t in 0..num_frames {
        let f = &inter[t];
        if f.b_voc_st_db <= voc_floor_db {
            continue;
        }

        let mut c_f0_mod = 0.0f64;
        if f.hnr_pitch >= 0.44 && f.f0_hz > 0.0 && !is_voc_onset[t] {
            let win_lo = t.saturating_sub(expr_rad);
            let win_hi = (t + expr_rad).min(num_frames - 1);
            let c_t = 1200.0 * (f.f0_hz as f64 / 440.0).log2();
            let mut min_c = c_t;
            let mut max_c = c_t;
            let mut step_sum = 0.0f64;
            let mut step_cnt = 0usize;

            let mut prev_c = c_t;
            let mut gap = 0usize;
            let mut u = t;
            while u > win_lo {
                u -= 1;
                if is_voc_onset[u] {
                    break;
                }
                let fu = &inter[u];
                if fu.hnr_pitch >= 0.44 && fu.f0_hz > 0.0 {
                    let mut cu = 1200.0 * (fu.f0_hz as f64 / 440.0).log2();
                    while cu - prev_c > 600.0 {
                        cu -= 1200.0;
                    }
                    while prev_c - cu > 600.0 {
                        cu += 1200.0;
                    }
                    let step = (cu - prev_c).abs();
                    if step <= 95.0 {
                        min_c = min_c.min(cu);
                        max_c = max_c.max(cu);
                        step_sum += step / (gap + 1) as f64;
                        step_cnt += 1;
                        prev_c = cu;
                        gap = 0;
                    } else {
                        break;
                    }
                } else {
                    gap += 1;
                    if gap > 2 {
                        break;
                    }
                }
            }

            let mut prev_c_r = c_t;
            let mut gap_r = 0usize;
            let mut ur = t;
            while ur < win_hi {
                ur += 1;
                if is_voc_onset[ur] {
                    break;
                }
                let fu = &inter[ur];
                if fu.hnr_pitch >= 0.44 && fu.f0_hz > 0.0 {
                    let mut cu = 1200.0 * (fu.f0_hz as f64 / 440.0).log2();
                    while cu - prev_c_r > 600.0 {
                        cu -= 1200.0;
                    }
                    while prev_c_r - cu > 600.0 {
                        cu += 1200.0;
                    }
                    let step = (cu - prev_c_r).abs();
                    if step <= 95.0 {
                        min_c = min_c.min(cu);
                        max_c = max_c.max(cu);
                        step_sum += step / (gap_r + 1) as f64;
                        step_cnt += 1;
                        prev_c_r = cu;
                        gap_r = 0;
                    } else {
                        break;
                    }
                } else {
                    gap_r += 1;
                    if gap_r > 2 {
                        break;
                    }
                }
            }

            if step_cnt >= 4 {
                let span = (max_c - min_c).max(0.0);
                let mean_vel = step_sum / step_cnt as f64;
                c_f0_mod = (0.60 * ((span - 8.0) / 22.0).clamp(0.0, 1.0)
                    + 0.40 * ((mean_vel - 0.8) / 2.8).clamp(0.0, 1.0))
                .clamp(0.0, 1.0);
            }
        }

        let lo = t.saturating_sub(art_rad);
        let hi = (t + art_rad + 1).min(num_frames);
        hnr_buf.clear();
        idx_ok.clear();
        let mut active_cnt = 0usize;
        let mut sustained_cnt = 0usize;
        for u in lo..hi {
            if inter[u].b_voc_st_db > voc_floor_db {
                active_cnt += 1;
                if !is_pluck_decay[u] {
                    sustained_cnt += 1;
                }
                hnr_buf.push(inter[u].hnr_pitch);
            }
            if smoothed_ok[u] {
                idx_ok.push(u);
            }
        }
        if active_cnt == 0 {
            continue;
        }
        let sustained_frac = sustained_cnt as f64 / active_cnt as f64;
        let c_sustained = ((sustained_frac - 0.35) / 0.25).clamp(0.0, 1.0);

        hnr_buf.sort_by(|a, b| a.total_cmp(b));
        let med_hnr_win = hnr_buf[hnr_buf.len() / 2] as f64;
        let c_hnr_win = ((med_hnr_win - 0.68) / 0.14).clamp(0.0, 1.0);

        let c_form_mod = if idx_ok.len() >= min_cnt {
            let mut mu_e = [0.0f64; 7];
            let mut mu_h = [0.0f64; 8];
            let mut mu_b = [0.0f64; 6];
            for &u in &idx_ok {
                for d in 0..7 {
                    mu_e[d] += e_smooth[u][d];
                }
                for d in 0..8 {
                    mu_h[d] += h_smooth[u][d];
                }
                for d in 0..6 {
                    mu_b[d] += b_smooth[u][d];
                }
            }
            let inv_k = 1.0 / idx_ok.len() as f64;
            for d in 0..7 {
                mu_e[d] *= inv_k;
            }
            for d in 0..8 {
                mu_h[d] *= inv_k;
            }
            for d in 0..6 {
                mu_b[d] *= inv_k;
            }
            let mut ss_e = 0.0f64;
            let mut ss_h = 0.0f64;
            let mut ss_b = 0.0f64;
            for &u in &idx_ok {
                for d in 0..7 {
                    let diff = e_smooth[u][d] - mu_e[d];
                    ss_e += diff * diff;
                }
                for d in 0..8 {
                    let diff = h_smooth[u][d] - mu_h[d];
                    ss_h += diff * diff;
                }
                for d in 0..6 {
                    let diff = b_smooth[u][d] - mu_b[d];
                    ss_b += diff * diff;
                }
            }
            let d_freq = (ss_e / (idx_ok.len() * 7) as f64).sqrt();
            let d_idx = (ss_h / (idx_ok.len() * 8) as f64).sqrt();
            let d_band = (ss_b / (idx_ok.len() * 6) as f64).sqrt();
            let d_form = d_freq.min(d_idx).min(d_band);
            ((d_form - 0.06) / 0.16).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let c_rich = 1.0 - ((f.top1_voc_conc - 0.960) / 0.035).clamp(0.0, 1.0);
        let c_expr = (c_form_mod * c_sustained * c_hnr_win * (0.85 + 0.15 * c_f0_mod))
            .clamp(0.0, 1.0) as f32;
        let raw_svad = f.c_ratio
            * c_rich
            * (0.28 * f.c_tonal + 0.34 * f.c_hnr + 0.32 * c_expr + 0.06 * f.c_center)
            * (0.20 + 0.80 * f.c_hnr)
            * (0.03 + 0.97 * c_expr);
        svad_raw_all[t] = raw_svad.clamp(0.0, 1.0);
    }

    let mut svad_all = vec![0.0f32; num_frames];
    for t in 0..num_frames {
        let lo = t.saturating_sub(2);
        let hi = (t + 3).min(num_frames);
        let mut s = 0.0f32;
        for &v in &svad_raw_all[lo..hi] {
            s += v;
        }
        svad_all[t] = s / (hi - lo) as f32;
    }

    let ctx_rad = (0.14 * frames_per_sec).round().max(2.0) as usize;
    let mut frames = Vec::with_capacity(num_frames);
    let mut odf_mel_raw = vec![0.0f64; num_frames];
    let mut odf_complex_raw = vec![0.0f64; num_frames];
    let mut odf_low_raw = vec![0.0f64; num_frames];
    let mut odf_infogain_raw = vec![0.0f64; num_frames];
    let mut odf_body_raw = vec![0.0f64; num_frames];

    let mut prev_p = [1.0f64 / (NUM_MELS - 4) as f64; NUM_MELS];
    for t in 0..num_frames {
        let lo = t.saturating_sub(ctx_rad);
        let hi = (t + ctx_rad + 1).min(num_frames);
        let ctx_svad = svad_all[lo..hi].iter().copied().fold(0.0f32, f32::max);

        let f = &inter[t];
        let zcr_score = ((f.hf_zcr - 0.16) / 0.25).clamp(0.0, 1.0);
        let hf_dom = ((f.high_to_voc_ratio - 0.35) / 0.50).clamp(0.0, 1.0);
        let dm_score = (delta_mfcc_norm_all[t] / 1.2).clamp(0.0, 1.0);
        let raw_cons = (0.40 * zcr_score + 0.25 * hf_dom + 0.35 * dm_score).clamp(0.0, 1.0);
        let consonant_mask = (raw_cons * ((ctx_svad - 0.20) / 0.30).clamp(0.0, 1.0)).clamp(0.0, 1.0);
        let svad = svad_all[t];
        let vocal_cut_mask = svad.max(0.85 * consonant_mask);

        odf_complex_raw[t] = f.odf_complex;
        if t > 0 {
            let mut mel_flux = 0.0f64;
            let mut body_diffs = [0.0f64; NUM_MELS];
            let prev_mel = &inter[t - 1].mel_log;
            for m in 0..NUM_MELS {
                let m_lo = m.saturating_sub(1);
                let m_hi = (m + 1).min(NUM_MELS - 1);
                let mut ref_m = prev_mel[m_lo];
                for &val in &prev_mel[m_lo..=m_hi] {
                    if val > ref_m {
                        ref_m = val;
                    }
                }
                let diff = (f.mel_log[m] - ref_m).max(0.0) as f64;
                mel_flux += diff;
                if m < body_mel_count {
                    body_diffs[m] = diff;
                }
            }
            odf_mel_raw[t] = mel_flux / NUM_MELS as f64;
            let slice = &mut body_diffs[..body_mel_count];
            slice.sort_by(|a, b| b.total_cmp(a));
            let top_k = body_mel_count.min(4);
            odf_body_raw[t] = slice[..top_k].iter().sum::<f64>() / top_k as f64;
            odf_low_raw[t] = (f.low_energy - inter[t - 1].low_energy).max(0.0) as f64;
        }

        let mut e_sum = 0.0f64;
        let mut e_band = [0.0f64; NUM_MELS];
        for m in 4..NUM_MELS {
            let e = (f.mel_log[m] as f64).exp();
            e_band[m] = e;
            e_sum += e;
        }
        if e_sum > 1e-12 && f.rms_db > -65.0 {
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
            let uniform = 1.0 / (NUM_MELS - 4) as f64;
            for p in prev_p.iter_mut().skip(4) {
                *p = uniform;
            }
        }

        frames.push(FrameFeatures {
            bands4: f.bands4,
            cens_chroma: cens[t],
            mel_log: f.mel_log,
            mfcc: f.mfcc,
            delta_mfcc: delta_mfcc_all[t],
            delta_mfcc_norm: delta_mfcc_norm_all[t],
            contrast: f.contrast,
            svad,
            consonant_mask,
            vocal_cut_mask,
            hnr_pitch: f.hnr_pitch,
            low_energy: f.low_energy,
            chroma: cens[t],
            log_bands: f.log_bands,
            rms_db: f.rms_db,
            sub_bass_db: f.sub_bass_db,
            centroid: f.centroid,
            low_ratio: f.low_ratio,
            flatness: f.flatness,
            vocal_presence: vocal_cut_mask,
        });
    }

    Ok(ExtractedFeatures {
        frames,
        odf_mel_raw,
        odf_complex_raw,
        odf_low_raw,
        odf_infogain_raw,
        odf_body_raw,
        frame_size_main,
        frame_size_long,
        hop_size,
        frames_per_sec,
        tuning_cents,
    })
}

fn check_cancelled(cancel: &AtomicBool) -> Result<(), AppError> {
    if cancel.load(Ordering::Relaxed) {
        Err(AppError::Cancelled)
    } else {
        Ok(())
    }
}

#[allow(clippy::too_many_arguments)]
fn extract_formant_invariants(
    pwr_main: &[f64],
    pwr_long: &[f64],
    pwr_side_main: Option<&[f64]>,
    bin_freq_main: &[f64],
    sr: f64,
    frame_size_main: usize,
    frame_size_long: usize,
    norm_main: f64,
    norm_long: f64,
    f0_hz: f64,
) -> ([f64; 7], [f64; 8], [f64; 6]) {
    const ANC_HZ: [f64; 7] = [320.0, 470.0, 690.0, 1015.0, 1490.0, 2190.0, 3200.0];
    const VOC_BANDS: [(f64, f64); 6] = [
        (280.0, 500.0),
        (500.0, 820.0),
        (820.0, 1280.0),
        (1280.0, 1950.0),
        (1950.0, 2750.0),
        (2750.0, 3500.0),
    ];

    let df_main_local = sr / frame_size_main as f64;
    let voc_k_lo = ((280.0 / df_main_local).floor() as usize).max(1);
    let voc_k_hi = ((3500.0 / df_main_local).ceil() as usize + 1).min(bin_freq_main.len());
    let mut b_sums = [0.0f64; 6];
    for k in voc_k_lo..voc_k_hi {
        let f = bin_freq_main[k];
        if (280.0..=3500.0).contains(&f) {
            let p = (pwr_main[k] + pwr_side_main.map_or(0.0, |ps| ps[k])) * norm_main;
            for (b, &(lo, hi)) in VOC_BANDS.iter().enumerate() {
                if f >= lo && (f < hi || (b == 5 && f <= hi)) {
                    b_sums[b] += p;
                    break;
                }
            }
        }
    }
    let b_max = b_sums.iter().copied().fold(0.0f64, f64::max);
    let mut b_voc = [0.0f64; 6];
    if b_max > 1e-18 {
        let b_floor = 10.0f64.powf(-3.5) * b_max;
        let mut b_mean = 0.0f64;
        for b in 0..6 {
            b_voc[b] = 0.5 * b_sums[b].max(b_floor).ln();
            b_mean += b_voc[b];
        }
        b_mean /= 6.0;
        for v in &mut b_voc {
            *v -= b_mean;
        }
    }

    let k_max = (3500.0 / f0_hz.max(40.0)).floor().clamp(1.0, 36.0) as usize;
    let df_long = sr / frame_size_long as f64;
    let df_main = sr / frame_size_main as f64;
    let half_long = pwr_long.len();
    let half_main = pwr_main.len();

    let mut p_harm = [0.0f64; 36];
    let mut log_fk = [0.0f64; 36];
    let mut p_max = 0.0f64;

    for idx_h in 0..k_max {
        let k = idx_h + 1;
        let f_k = k as f64 * f0_hz;
        log_fk[idx_h] = f_k.ln();

        let (pwr, norm, df, half) = if f_k < 880.0 {
            (pwr_long, norm_long, df_long, half_long)
        } else {
            (pwr_main, norm_main, df_main, half_main)
        };
        let rad = ((0.04 * f_k / df).round() as usize)
            .min((0.40 * f0_hz / df).floor() as usize);
        let k_est = (f_k / df).round() as usize;
        let lo = k_est.saturating_sub(rad).max(1);
        let hi = (k_est + rad).min(half - 1);
        let mut k_star = lo;
        let mut pk_best = f64::NEG_INFINITY;
        for bin in lo..=hi {
            if pwr[bin] > pk_best {
                pk_best = pwr[bin];
                k_star = bin;
            }
        }
        let s_lo = k_star.saturating_sub(1).max(1);
        let s_hi = (k_star + 1).min(half - 1);
        let p_mono: f64 = pwr[s_lo..=s_hi].iter().sum::<f64>() * norm;

        let p_side = if let Some(pwr_s) = pwr_side_main {
            if f_k >= 300.0 {
                let rad_s = ((0.04 * f_k / df_main).round() as usize)
                    .min((0.40 * f0_hz / df_main).floor() as usize);
                let ks_est = (f_k / df_main).round() as usize;
                let slo = ks_est.saturating_sub(rad_s).max(1);
                let shi = (ks_est + rad_s).min(half_main - 1);
                let mut ks_star = slo;
                let mut pks_best = f64::NEG_INFINITY;
                for bin in slo..=shi {
                    if pwr_s[bin] > pks_best {
                        pks_best = pwr_s[bin];
                        ks_star = bin;
                    }
                }
                let ss_lo = ks_star.saturating_sub(1).max(1);
                let ss_hi = (ks_star + 1).min(half_main - 1);
                pwr_s[ss_lo..=ss_hi].iter().sum::<f64>() * norm_main
            } else {
                0.0
            }
        } else {
            0.0
        };

        let pk = p_mono + p_side;
        p_harm[idx_h] = pk;
        if pk > p_max {
            p_max = pk;
        }
    }

    if p_max <= 1e-18 {
        return ([0.0; 7], [0.0; 8], b_voc);
    }

    let floor_p = 10.0f64.powf(-3.5) * p_max;
    let y_min = 0.5 * floor_p.ln();
    let mut y = [0.0f64; 36];
    for idx_h in 0..k_max {
        y[idx_h] = 0.5 * p_harm[idx_h].max(floor_p).ln();
    }

    let mut e_freq = [0.0f64; 7];
    let mut e_mean = 0.0f64;
    for (a, &anc) in ANC_HZ.iter().enumerate() {
        let ax = anc.ln();
        let val = if ax <= log_fk[0] {
            y[0]
        } else if ax >= log_fk[k_max - 1] {
            y[k_max - 1]
        } else {
            let mut interp = y[k_max - 1];
            for j in 0..(k_max - 1) {
                if ax >= log_fk[j] && ax <= log_fk[j + 1] {
                    let frac = (ax - log_fk[j]) / (log_fk[j + 1] - log_fk[j]).max(1e-12);
                    interp = y[j] + frac * (y[j + 1] - y[j]);
                    break;
                }
            }
            interp
        };
        e_freq[a] = val;
        e_mean += val;
    }
    e_mean /= 7.0;
    for v in &mut e_freq {
        *v -= e_mean;
    }

    let mut h_idx = [0.0f64; 8];
    let mut h_mean = 0.0f64;
    for j in 0..8 {
        let val = if j < k_max { y[j] } else { y_min };
        h_idx[j] = val;
        h_mean += val;
    }
    h_mean /= 8.0;
    for v in &mut h_idx {
        *v -= h_mean;
    }

    (e_freq, h_idx, b_voc)
}

#[cfg(test)]
#[allow(dead_code)]
fn compute_autocorr_hnr(
    mono: &[f32],
    sr: f64,
    center: usize,
    win: usize,
    tau_min: usize,
    tau_max: usize,
) -> (f32, f32, f32) {
    let total = mono.len();
    if total < win || tau_max <= tau_min {
        return (0.0, 0.0, 0.0);
    }
    let half = win / 2;
    let start = center.saturating_sub(half).min(total - win);
    let slice = &mono[start..start + win];

    let step = (sr / 48_000.0).floor().max(1.0) as usize;
    let dec_win = if step > 1 {
        (win + step - 1) / step
    } else {
        win
    };
    let eff_sr = sr / step as f64;
    let eff_tau_min = (tau_min / step).max(2);
    let eff_tau_max = (tau_max / step).min(dec_win / 2);
    if dec_win < 16 || eff_tau_max <= eff_tau_min {
        return (0.0, 0.0, 0.0);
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
        return (0.0, 0.0, 0.0);
    }

    let eval_tau = |tau: usize| -> f64 {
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
    };

    let mut best_tau = eff_tau_min;
    let mut best_r = f64::NEG_INFINITY;
    let mut tau = eff_tau_min;
    while tau <= eff_tau_max {
        let r = eval_tau(tau);
        if r > best_r {
            best_r = r;
            best_tau = tau;
        }
        tau += 2;
    }

    let lo = best_tau.saturating_sub(2).max(eff_tau_min);
    let hi = (best_tau + 2).min(eff_tau_max);
    let mut refined_tau = best_tau;
    for t in lo..=hi {
        let r = eval_tau(t);
        if r > best_r {
            best_r = r;
            refined_tau = t;
        }
    }

    let mut f0_tau = refined_tau;
    if best_r >= 0.44 {
        let thresh = 0.94 * best_r;
        for div in [3usize, 2] {
            let sub = (refined_tau as f64 / div as f64).round() as usize;
            if sub >= eff_tau_min {
                let s_lo = sub.saturating_sub(2).max(eff_tau_min);
                let s_hi = (sub + 2).min(eff_tau_max);
                let mut sub_best_t = s_lo;
                let mut sub_best_r = f64::NEG_INFINITY;
                for t in s_lo..=s_hi {
                    let r = eval_tau(t);
                    if r > sub_best_r {
                        sub_best_r = r;
                        sub_best_t = t;
                    }
                }
                if sub_best_r >= thresh {
                    f0_tau = sub_best_t;
                    break;
                }
            }
        }
    }

    let tau_f64 = if f0_tau > eff_tau_min && f0_tau < eff_tau_max {
        let y_prev = eval_tau(f0_tau - 1);
        let y_curr = eval_tau(f0_tau);
        let y_next = eval_tau(f0_tau + 1);
        let denom = y_prev - 2.0 * y_curr + y_next;
        if denom < -1e-12 {
            f0_tau as f64 + (0.5 * (y_prev - y_next) / denom).clamp(-0.5, 0.5)
        } else {
            f0_tau as f64
        }
    } else {
        f0_tau as f64
    };

    let r_max = best_r.clamp(0.0, 1.0) as f32;
    let c_hnr = ((r_max - 0.48) / 0.36).clamp(0.0, 1.0);
    let f0_hz = if r_max >= 0.44 && tau_f64 > 0.0 {
        (eff_sr / tau_f64) as f32
    } else {
        0.0
    };
    (r_max, c_hnr, f0_hz)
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
    for k in k_lo..k_hi {
        mag_buf.push((pwr[k] * scale).sqrt());
    }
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

pub(crate) fn compute_log_band_edges(sr: f64, frame_size: usize) -> [f64; NUM_BANDS + 1] {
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
    let f_max = (0.48 * sr).min(16_000.0).max(f_min * 4.0);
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
    let mut out = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_c = 55.0 * 2.0f64.powf(m as f64 / 36.0);
        let f_l = 55.0 * 2.0f64.powf((m as f64 - 1.0) / 36.0);
        let f_r = 55.0 * 2.0f64.powf((m as f64 + 1.0) / 36.0);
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
    if v % 2 == 0 { v + 1 } else { v }
}

#[inline]
fn median_stack(buf: &mut [f32]) -> f32 {
    let mid = buf.len() / 2;
    // HPSS magnitudes are finite and non-negative, where IEEE-754 bit order matches f32 order.
    let (_, val, _) = buf.select_nth_unstable_by(mid, |a, b| a.to_bits().cmp(&b.to_bits()));
    *val
}

fn compute_hpss_harmonic(
    s_harm: &[f32],
    num_frames: usize,
    l_h: usize,
    l_p: usize,
) -> Vec<f32> {
    if num_frames == 0 {
        return Vec::new();
    }
    let h_half = l_h / 2;
    let p_half = l_p / 2;
    debug_assert!(l_h <= 32 && l_p <= 32);

    // Flat column-major median buffer [m * num_frames + t] for sequential writes in pass 1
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
                            .clamp(0, num_frames as isize - 1) as usize;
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
                            .clamp(0, HPSS_BINS as isize - 1) as usize;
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
    let y_minus = smooth[(b_star + 24) % 25];
    let y_zero = smooth[b_star];
    let y_plus = smooth[(b_star + 1) % 25];
    let denom = y_minus - 2.0 * y_zero + y_plus;
    let delta_bin = if denom < -1e-15 {
        (0.5 * (y_minus - y_plus) / denom).clamp(-0.5, 0.5)
    } else {
        0.0
    };
    let raw_cents = -48.0 + 4.0 * (b_star as f64 + delta_bin);
    let cents = ((raw_cents + 50.0).rem_euclid(100.0) - 50.0).clamp(-50.0, 50.0);
    (cents as f32, cents / 100.0)
}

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

    let mut bin_weights: Vec<(usize, f64)> = Vec::with_capacity(HPSS_BINS);
    for m in 0..HPSS_BINS {
        let f_m = 55.0 * 2.0f64.powf(m as f64 / 36.0);
        let p_m = m as f64 / 3.0 - delta_st;
        let s_m = p_m.round();
        let pc = ((s_m as i32) + 9).rem_euclid(12) as usize;
        let g = (-0.5 * ((p_m - s_m) / 0.35).powi(2)).exp();
        let rolloff = (1200.0 / f_m).powf(0.65).min(1.0);
        bin_weights.push((pc, g * rolloff));
    }

    let mut quantized = vec![[0.0f32; 12]; num_frames];
    for t in 0..num_frames {
        if rms_db[t] < -65.0 {
            continue;
        }
        let row = &h[t * HPSS_BINS..(t + 1) * HPSS_BINS];
        let mut raw = [0.0f64; 12];
        for m in 0..HPSS_BINS {
            let h1 = row[m] as f64;
            let h2 = if m + 36 < HPSS_BINS {
                0.35 * row[m + 36] as f64
            } else {
                0.0
            };
            let h3 = if m + 57 < HPSS_BINS {
                0.15 * row[m + 57] as f64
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
            let tt = (t as isize + j as isize - half as isize)
                .clamp(0, num_frames as isize - 1) as usize;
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
    use super::*;

    fn test_cancel() -> AtomicBool {
        AtomicBool::new(false)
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
        let avg_sub = mid_frames.iter().map(|f| f.sub_bass_db as f64).sum::<f64>()
            / mid_frames.len() as f64;
        let expected_db = 20.0 * (0.4f64 / 2.0f64.sqrt()).log10(); // ~ -10.97 dBFS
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
            sine_440.clone(),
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

        let f_with = extract_features(&precondition_audio(&[with_sub], sr), &test_cancel()).unwrap();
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
        let ratio = 448.0 / 440.0; // +31.19 cents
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

        let mut lcg = 0x55AA_1234u64;
        let mut noise: Vec<f32> = (0..n)
            .map(|_| {
                lcg = lcg
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0) as f32
            })
            .collect();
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
        let peak_trans = fv.frames[trans_idx.saturating_sub(rad)..=(trans_idx + rad).min(fv.frames.len() - 1)]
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

        // (A) Mono center piano chord (C4-E4-G4-B4, exponential decay, static formants)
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
        let mean_svad_piano = fp.frames.iter().map(|f| f.svad as f64).sum::<f64>()
            / fp.frames.len().max(1) as f64;
        assert!(
            mean_svad_piano < 0.35,
            "Mono piano chord falsely triggered SVAD: {mean_svad_piano:.3}"
        );

        // (B) Wide double-tracked vocal (14 ms L/R delay + detune + F1/F2 vowel modulation)
        let synth_formant = |phase: f64, f0: f64, f1: f64, f2: f64| -> f64 {
            let mut sum = 0.0f64;
            let mut norm = 0.0f64;
            for k in 1..=12 {
                let fk = k as f64 * f0;
                if fk > 3500.0 {
                    break;
                }
                let g1 = 1.0
                    / ((1.0 - (fk / f1).powi(2)).powi(2) + (fk / (6.0 * f1)).powi(2)).sqrt();
                let g2 = 0.7
                    / ((1.0 - (fk / f2).powi(2)).powi(2) + (fk / (8.0 * f2)).powi(2)).sqrt();
                let amp = (g1 + g2) / k as f64;
                sum += amp * (k as f64 * phase).sin();
                norm += amp;
            }
            sum / norm.max(1.0)
        };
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
            let f0 = 260.0
                + 24.0 * (2.0 * PI * 0.6 * t).sin()
                + 5.0 * (2.0 * PI * 5.5 * t).sin();
            let w = 0.5 - 0.5 * (2.0 * PI * 0.75 * t).cos();
            let f1 = 300.0 + 430.0 * w;
            let f2 = 2200.0 - 1300.0 * w;
            phase_l += 2.0 * PI * f0 * detune_l / sr as f64;
            phase_r += 2.0 * PI * f0 * detune_r / sr as f64;
            left[i] = (synth_formant(phase_l, f0 * detune_l, f1, f2) * 0.45) as f32;
            if i >= delay_samples {
                right[i] = (synth_formant(phase_r, f0 * detune_r, f1, f2) * 0.45) as f32;
            }
        }
        let fv = extract_features(&precondition_audio(&[left, right], sr), &test_cancel()).unwrap();
        let active_voc = fv.frames[4..fv.frames.len() - 4]
            .iter()
            .filter(|f| f.svad >= 0.60)
            .count();
        let frac = active_voc as f64 / (fv.frames.len() - 8) as f64;
        let mean_svad = fv.frames[4..fv.frames.len() - 4].iter().map(|f| f.svad as f64).sum::<f64>() / (fv.frames.len() - 8) as f64;
        let min_svad = fv.frames[4..fv.frames.len() - 4].iter().map(|f| f.svad).fold(1.0f32, f32::min);
        assert!(
            frac >= 0.75,
            "Wide double-tracked vocal missed SVAD: only {frac:.2} >= 0.60 (mean={mean_svad:.3}, min={min_svad:.3})"
        );

        // (C) Voiced formant-modulated vowel [0.2..1.2 s] -> /s/ burst [1.2..1.32 s] -> isolated 6 kHz hi-hat [2.2..2.25 s]
        let n_c = sr as usize * 3;
        let mut sig_c = vec![0.0f32; n_c];
        let mut lcg = 0xCAFE_BABEu64;
        let mut next_noise = || -> f64 {
            lcg = lcg
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            ((lcg >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
        };
        let mut hp1 = Biquad::highpass(4500.0, sr as f64);
        let mut lp1 = Biquad::lowpass(8500.0, sr as f64);
        let mut phase_c = 0.0f64;
        for (i, s) in sig_c.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            if (0.2..1.2).contains(&t) {
                let f0 = 240.0 + 18.0 * (2.0 * PI * 0.7 * t).sin() + 4.0 * (2.0 * PI * 5.5 * t).sin();
                let w = 0.5 - 0.5 * (2.0 * PI * 1.0 * (t - 0.2)).cos();
                let f1 = 290.0 + 440.0 * w;
                let f2 = 2250.0 - 1250.0 * w;
                phase_c += 2.0 * PI * f0 / sr as f64;
                *s = (0.45 * synth_formant(phase_c, f0, f1, f2)) as f32;
            } else if (1.2..1.32).contains(&t) {
                let n_bp = lp1.process(hp1.process(next_noise()));
                *s = (n_bp * 0.30) as f32;
            } else if (2.2..2.25).contains(&t) {
                let env = (-(t - 2.2) * 80.0).exp();
                *s = ((2.0 * PI * 6000.0 * t).sin() * 0.25 + next_noise() * 0.15) as f32 * env as f32;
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
        assert!(
            s_peak >= 0.50,
            "/s/ consonant mask too low: {s_peak:.3}"
        );
        assert!(
            hat_peak < 0.25,
            "Isolated hi-hat falsely triggered vocal_cut_mask: {hat_peak:.3}"
        );
    }

    #[test]
    fn svad_rejects_guitar_arpeggio_piano_progression_rubato_piano_and_sine_chords() {
        let sr = 44_100u32;

        // 1. Mono acoustic guitar arpeggio over 4-chord progression (100 BPM)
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
        let mean_svad_g = fg.frames.iter().map(|f| f.svad as f64).sum::<f64>()
            / fg.frames.len().max(1) as f64;
        let max_vcm_g = fg
            .frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        let (max_idx, max_svad_g) = fg
            .frames
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.svad.total_cmp(&b.1.svad))
            .map_or((0, 0.0), |(idx, f)| (idx, f.svad));
        let max_cons_g = fg.frames.iter().map(|f| f.consonant_mask).fold(0.0f32, f32::max);
        let mf = &fg.frames[max_idx];
        assert!(
            mean_svad_g < 0.25 && max_vcm_g < 0.40,
            "Mono acoustic guitar arpeggio falsely triggered SVAD: mean={mean_svad_g:.3}, max_vcm={max_vcm_g:.3}, max_svad={max_svad_g:.3} at idx={max_idx} (hnr={:.3}, dm={:.3}, flat={:.3}, rms={:.1}), max_cons={max_cons_g:.3}",
            mf.hnr_pitch, mf.delta_mfcc_norm, mf.flatness, mf.rms_db
        );

        // 2. Mono piano chord progression (108 BPM)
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
        let mean_svad_p = fp.frames.iter().map(|f| f.svad as f64).sum::<f64>()
            / fp.frames.len().max(1) as f64;
        let max_vcm_p = fp
            .frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        assert!(
            mean_svad_p < 0.25 && max_vcm_p < 0.40,
            "Mono piano chord progression falsely triggered SVAD: mean={mean_svad_p:.3}, max_vcm={max_vcm_p:.3}"
        );

        // 3. Stereo 220/330 Hz sine chords
        let n_sine = sr as usize * 8;
        let mut s_l = vec![0.0f32; n_sine];
        let mut s_r = vec![0.0f32; n_sine];
        for i in 0..n_sine {
            let t = i as f64 / sr as f64;
            s_l[i] = ((2.0 * PI * 220.0 * t).sin() * 0.25 + (2.0 * PI * 330.0 * t).sin() * 0.25) as f32;
            s_r[i] = ((2.0 * PI * 220.0 * t + 0.3).sin() * 0.25 + (2.0 * PI * 330.0 * t + 0.5).sin() * 0.25) as f32;
        }
        let fs = extract_features(&precondition_audio(&[s_l, s_r], sr), &test_cancel()).unwrap();
        let mean_svad_s = fs.frames.iter().map(|f| f.svad as f64).sum::<f64>()
            / fs.frames.len().max(1) as f64;
        let max_vcm_s = fs
            .frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        assert!(
            mean_svad_s < 0.15 && max_vcm_s < 0.20,
            "Stereo 220/330 Hz sine chord falsely triggered SVAD: mean={mean_svad_s:.3}, max_vcm={max_vcm_s:.3}"
        );

        // 4. Rubato solo piano chord progression (~15% tempo rubato)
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
        let mean_svad_r = fr.frames.iter().map(|f| f.svad as f64).sum::<f64>()
            / fr.frames.len().max(1) as f64;
        let max_vcm_r = fr
            .frames
            .iter()
            .map(|f| f.vocal_cut_mask)
            .fold(0.0f32, f32::max);
        assert!(
            mean_svad_r < 0.25 && max_vcm_r < 0.40,
            "Rubato solo piano falsely triggered SVAD: mean={mean_svad_r:.3}, max_vcm={max_vcm_r:.3}"
        );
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
            let g2 =
                0.7 / ((1.0 - (fk / f2).powi(2)).powi(2) + (fk / (8.0 * f2)).powi(2)).sqrt();
            let amp = (g1 + g2) / k as f64;
            sum += amp * (k as f64 * phase).sin();
            norm += amp;
        }
        sum / norm.max(1.0)
    }

    #[test]
    fn svad_rejects_vibrato_solo_cello_and_string_ensemble() {
        let sr = 44_100u32;
        let n = sr as usize * 6;
        let notes = [146.83f64, 164.81, 196.00, 174.61];

        // 1. Solo cello with 1/k^1.2 static tilt + 5.3 Hz vibrato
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
        let mean1 = f1.frames.iter().map(|f| f.svad as f64).sum::<f64>() / f1.frames.len() as f64;
        let max_vcm1 = f1.frames.iter().map(|f| f.vocal_cut_mask).fold(0.0f32, f32::max);
        assert!(mean1 < 0.10 && max_vcm1 < 0.15, "Cello 1/k FP: mean={mean1:.3}, max_vcm={max_vcm1:.3}");

        // 2. Solo cello with fixed wooden body resonances (200, 460, 2200 Hz) + 5.3 Hz vibrato + 0.5 s notes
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
                let body = 0.55 / ((1.0 - (fk / 200.0).powi(2)).powi(2) + (fk / (3.0 * 200.0)).powi(2)).sqrt()
                    + 0.70 / ((1.0 - (fk / 460.0).powi(2)).powi(2) + (fk / (4.0 * 460.0)).powi(2)).sqrt()
                    + 0.40 / ((1.0 - (fk / 2200.0).powi(2)).powi(2) + (fk / (5.0 * 2200.0)).powi(2)).sqrt();
                acc += (body / k as f64) * (k as f64 * ph2).sin();
            }
            *s = (acc * 0.26) as f32;
        }
        let f2 = extract_features(&precondition_audio(&[cello_body], sr), &test_cancel()).unwrap();
        let mean2 = f2.frames.iter().map(|f| f.svad as f64).sum::<f64>() / f2.frames.len() as f64;
        let max_vcm2 = f2.frames.iter().map(|f| f.vocal_cut_mask).fold(0.0f32, f32::max);
        assert!(mean2 < 0.10 && max_vcm2 < 0.15, "Cello body FP: mean={mean2:.3}, max_vcm={max_vcm2:.3}");

        // 3. Center-panned string ensemble (triad + 4 chorus voices)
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
        let mean3 = f3.frames.iter().map(|f| f.svad as f64).sum::<f64>() / f3.frames.len() as f64;
        let mut vcms: Vec<f32> = f3.frames.iter().map(|f| f.vocal_cut_mask).collect();
        vcms.sort_by(|a, b| a.total_cmp(b));
        let p90_vcm = vcms[(vcms.len() - 1) * 90 / 100];
        assert!(mean3 < 0.15 && p90_vcm < 0.25, "String ensemble FP: mean={mean3:.3}, p90_vcm={p90_vcm:.3}");
    }

    #[test]
    fn svad_detects_steady_f0_vowel_and_autotuned_vocal_without_vibrato() {
        let sr = 44_100u32;
        let n = sr as usize * 4;

        // 1. Steady-F0 240 Hz harmonic-balance vowel modulation (0.7 Hz, zero vibrato)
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
        assert!(mean_hb >= 0.55 && frac_hb >= 0.75, "Steady-F0 HB vowel FN: mean={mean_hb:.3}, frac={frac_hb:.3}");

        // 2. Steady-F0 200 Hz formant-filtered /a/->/i/->/u/->/e/ (0.8s segments, zero vibrato)
        let vowels = [(730.0, 1090.0), (270.0, 2290.0), (300.0, 870.0), (530.0, 1840.0)];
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
        assert!(mean_fm >= 0.50 && max_fm >= 0.70, "Steady-F0 formant vowel FN: mean={mean_fm:.3}, max={max_fm:.3}");

        // 3. Autotuned centered vocal (stepped 0.8s notes, zero vibrato)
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
        assert!(mean_au >= 0.60 && frac_au >= 0.70, "Autotuned vocal FN: mean={mean_au:.3}, frac={frac_au:.3}");
    }

    #[test]
    fn high_sample_rate_192khz_preserves_physical_windowing_and_svad() {
        let sr = 192_000u32;
        let n = sr as usize * 5;
        let vowels = [(730.0, 1090.0), (270.0, 2290.0), (300.0, 870.0), (530.0, 1840.0)];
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
        assert!(mean_v >= 0.45 && max_v >= 0.65, "192kHz vocal SVAD failed: mean={mean_v:.3}, max={max_v:.3}");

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

        // Harmonic vocal-like signal + quiet signal + noisy signal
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
                    let pseudo = ((i as u64).wrapping_mul(6364136223846793005).wrapping_add(1) >> 33)
                        as f64
                        / (1u64 << 31) as f64
                        * 2.0
                        - 1.0;
                    (0.3 * (2.0 * PI * 185.0 * t).sin() + 0.18 * pseudo) as f32
                })
                .collect(),
        ];

        for sig in &signals {
            for &center in &[4096usize, 12_345, 25_000] {
                let (r_ref, h_ref, f0_ref) =
                    compute_autocorr_hnr(sig, sr, center, win, tau_min, tau_max);
                let (r_fft, h_fft, f0_fft) =
                    worker.compute_hnr(sig, sr, center, win, tau_min, tau_max);
                assert!(
                    (r_ref - r_fft).abs() < 1e-4,
                    "r_max mismatch: ref={r_ref} fft={r_fft}"
                );
                assert!(
                    (h_ref - h_fft).abs() < 1e-4,
                    "c_hnr mismatch: ref={h_ref} fft={h_fft}"
                );
                assert!(
                    (f0_ref - f0_fft).abs() < 0.05,
                    "f0 mismatch: ref={f0_ref} fft={f0_fft}"
                );
            }
        }
    }
}
