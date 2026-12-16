use rustfft::num_complex::Complex;

use super::formants::extract_formant_invariants;
use super::hnr::AcfFftWorker;
use super::precondition::PreconditionedAudio;
use super::spectral::{SpectralBandPowers, project_frame_descriptors, summarize_spectral_powers};
use super::stft::{
    FormantInvariants, FrameIntermediate, RealFftWorker, StftGrid, complex_norm_f64, spec_power,
};
use crate::dsp::types::SILENCE_FLOOR_DB;

pub(super) struct StftScratch {
    pub(super) fft_main: RealFftWorker,
    pub(super) fft_long: RealFftWorker,
    pub(super) acf_worker: AcfFftWorker,
    pub(super) win_main: Vec<f32>,
    pub(super) win_long: Vec<f32>,
    pub(super) win_side: Vec<f32>,
    pub(super) prev1: Vec<Complex<f32>>,
    pub(super) prev2: Vec<Complex<f32>>,
    pub(super) pwr_main: Vec<f64>,
    pub(super) mag_main: Vec<f64>,
    pub(super) pwr_long: Vec<f64>,
    pub(super) pwr_side_main: Vec<f64>,
    pub(super) mag_buf: Vec<f64>,
}

impl StftScratch {
    pub(super) fn new(grid: &StftGrid) -> Self {
        let half_main = grid.frame_size_main / 2 + 1;
        let half_long = grid.frame_size_long / 2 + 1;
        Self {
            fft_main: RealFftWorker::from_plan(&grid.fft_plan_main),
            fft_long: RealFftWorker::from_plan(&grid.fft_plan_long),
            acf_worker: AcfFftWorker::from_plan(
                &grid.fft_plan_acf,
                grid.acf_n_fft,
                grid.acf_dec_win,
            ),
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
        for (&s, &h) in s_slice.iter().zip(grid.hann_main.iter()) {
            let w = s as f64 * h as f64;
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
            for (dst, (&s, &h)) in st
                .win_side
                .iter_mut()
                .zip(s_slice.iter().zip(grid.hann_main.iter()))
            {
                *dst = s * h;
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

pub(super) fn analyze_stft_frame(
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
    for ((&s, &h), dst) in slice_main
        .iter()
        .zip(grid.hann_main.iter())
        .zip(st.win_main.iter_mut())
    {
        energy += (s as f64) * (s as f64);
        *dst = s * h;
    }
    let mut zc = 0usize;
    for w in slice_main.windows(2) {
        let prev_s = w[0];
        let s = w[1];
        zc += usize::from((prev_s <= 0.0 && s > 0.0) || (prev_s >= 0.0 && s < 0.0));
    }
    let hf_zcr = (zc as f64 / (grid.frame_size_main - 1).max(1) as f64) as f32;
    let rms = (energy / grid.frame_size_main as f64).sqrt();
    let rms_db = if rms > 1e-6 {
        (20.0 * rms.log10()) as f32
    } else {
        -120.0
    };

    if rms <= 1e-7 {
        std::mem::swap(&mut st.prev2, &mut st.prev1);
        st.prev1.fill(Complex::new(0.0, 0.0));
        *prev_mag_sum = 0.0;
        return (t >= c_start).then(|| FrameIntermediate::silent(pre.is_stereo));
    }

    let odf_complex = {
        let spec_main = st.fft_main.forward(&st.win_main);
        let mut cur_mag_sum = 0.0f64;
        let mut complex_res_sum = 0.0f64;
        let eval_complex = t >= c_start && t >= 2 && rms_db > SILENCE_FLOOR_DB;
        if eval_complex {
            for ((&x, &x1), &x2) in spec_main[1..=grid.complex_max_bin]
                .iter()
                .zip(&st.prev1[1..=grid.complex_max_bin])
                .zip(&st.prev2[1..=grid.complex_max_bin])
            {
                cur_mag_sum += complex_norm_f64(x);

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

        std::mem::swap(&mut st.prev2, &mut st.prev1);
        st.prev1
            .copy_from_slice(&spec_main[..=grid.complex_max_bin]);
        *prev_mag_sum = cur_mag_sum;

        if t < c_start {
            return None;
        }
        spec_power(spec_main, &mut st.pwr_main);
        odf
    };

    let center = offset_main + grid.frame_size_main / 2;
    let long_origin = center as isize - (grid.frame_size_long / 2) as isize;
    if long_origin >= 0 && (long_origin as usize) + grid.frame_size_long <= grid.total_frames {
        let start = long_origin as usize;
        let src = &pre.mono[start..start + grid.frame_size_long];
        for (dst, (&s, &h)) in st
            .win_long
            .iter_mut()
            .zip(src.iter().zip(grid.hann_long.iter()))
        {
            *dst = s * h;
        }
    } else {
        for (i, (dst, &h)) in st
            .win_long
            .iter_mut()
            .zip(grid.hann_long.iter())
            .enumerate()
        {
            let idx = long_origin + i as isize;
            let s = if idx >= 0 && (idx as usize) < grid.total_frames {
                pre.mono[idx as usize]
            } else {
                0.0
            };
            *dst = s * h;
        }
    }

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
