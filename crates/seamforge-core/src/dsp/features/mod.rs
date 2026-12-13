mod hpss;
mod precondition;
mod stft;
mod svad;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rustfft::{FftPlanner, num_complex::Complex};

pub(crate) use self::hpss::chroma_cosine;
use self::hpss::{
    HPSS_BINS, band_spectral_contrast_range, compute_cens_chroma, compute_hpss_harmonic,
    estimate_global_tuning, make_odd,
};
pub(crate) use self::precondition::{PreconditionedAudio, precondition_audio};
pub(crate) use self::stft::main_frame_size;
use self::stft::{
    FormantInvariants, FrameIntermediate, HTK_DELTA_DENOM, HTK_DELTA_WINDOW, MEL_ENERGY_FLOOR,
    RealFftWorker, StftGrid, complex_norm_f64, spec_power,
};
use self::svad::{AcfFftWorker, compute_svad, compute_vocal_masks, extract_formant_invariants};
use crate::dsp::math::{check_cancelled, parabolic_offset};
use crate::dsp::types::{AnalysisStage, SILENCE_FLOOR_DB};
pub(crate) use crate::dsp::types::{NUM_BANDS, NUM_CONTRAST, NUM_MELS, NUM_MFCC};
use crate::error::AppError;
use crate::par::prelude::*;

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
