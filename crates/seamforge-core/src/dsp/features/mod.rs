mod filterbank;
mod formants;
mod frame_eval;
mod hnr;
mod hpss;
mod precondition;
mod spectral;
mod stft;
mod svad;
mod svad_post;
#[cfg(test)]
mod svad_tests;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rustfft::num_complex::Complex;

use self::filterbank::HPSS_BINS;
use self::frame_eval::{StftScratch, analyze_stft_frame};
#[cfg(test)]
use self::hnr::AcfFftWorker;
pub(crate) use self::hpss::chroma_cosine;
use self::hpss::{compute_cens_chroma, compute_hpss_harmonic, estimate_global_tuning, make_odd};
pub(crate) use self::precondition::{PreconditionedAudio, precondition_audio};
pub(crate) use self::stft::main_frame_size;
use self::stft::{FrameIntermediate, HTK_DELTA_DENOM, HTK_DELTA_WINDOW, StftGrid};
use self::svad::{compute_svad, compute_vocal_masks};
use crate::dsp::math::check_cancelled;
use crate::dsp::types::{AnalysisStage, ProgressCallback, SILENCE_FLOOR_DB};
pub(crate) use crate::dsp::types::{NUM_BANDS, NUM_CONTRAST, NUM_MELS, NUM_MFCC};
use crate::error::AppError;
use crate::par::prelude::*;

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

fn extract_stft_chunks(
    pre: &PreconditionedAudio,
    grid: &StftGrid,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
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
                    on_progress(0.08 + 0.14 * frac, AnalysisStage::Features);
                }
                Ok(out)
            },
        )
        .collect();

    let mut inter = Vec::with_capacity(grid.num_frames);
    for chunk in chunk_results? {
        inter.extend(chunk);
    }
    Ok(inter)
}

fn separate_harmonic_and_cens(
    inter: &[FrameIntermediate],
    frames_per_sec: f64,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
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
    on_progress(0.27, AnalysisStage::ChromaVocal);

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
            for (m, &cur_m) in f.mel_log.iter().enumerate() {
                let m_lo = m.saturating_sub(1);
                let m_hi = (m + 1).min(NUM_MELS - 1);
                let ref_m = prev_mel[m_lo..=m_hi]
                    .iter()
                    .copied()
                    .fold(prev_mel[m_lo], f32::max);
                mel_flux += (cur_m - ref_m).max(0.0) as f64;
            }
            odf_mel_raw[t] = mel_flux / NUM_MELS as f64;
            odf_low_raw[t] = (f.low_energy - inter[t - 1].low_energy).max(0.0) as f64;
        }

        let mut e_sum = 0.0f64;
        let mut e_band = [0.0f64; NUM_MELS];
        for (dst, &ml) in e_band[4..].iter_mut().zip(&f.mel_log[4..]) {
            let e = (ml as f64).exp();
            *dst = e;
            e_sum += e;
        }
        if e_sum > 1e-12 && f.rms_db > SILENCE_FLOOR_DB {
            let mut kl = 0.0f64;
            for (pp, &eb) in prev_p[4..].iter_mut().zip(&e_band[4..]) {
                let pt = (eb / e_sum).max(1e-12);
                if t > 0 {
                    kl += pt * (pt / pp.max(1e-12)).ln();
                }
                *pp = pt;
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
    on_progress: &dyn ProgressCallback,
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
    on_progress(0.23, AnalysisStage::Hpss);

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
    let pairs: Vec<([f32; NUM_MFCC], f32)> = (0..num_frames)
        .into_par_iter()
        .map(|t| {
            let mut delta = [0.0f32; NUM_MFCC];
            let mut norm_sq = 0.0f64;
            for (c, dst) in delta.iter_mut().enumerate() {
                let mut num = 0.0f64;
                for n in 1..=HTK_DELTA_WINDOW {
                    let tp = (t as isize + n).clamp(0, num_frames as isize - 1) as usize;
                    let tm = (t as isize - n).clamp(0, num_frames as isize - 1) as usize;
                    num += n as f64 * (inter[tp].mfcc[c] - inter[tm].mfcc[c]) as f64;
                }
                let d = (num / HTK_DELTA_DENOM) as f32;
                *dst = d;
                if c >= 1 {
                    norm_sq += (d as f64) * (d as f64);
                }
            }
            (delta, norm_sq.sqrt() as f32)
        })
        .collect();
    let mut delta_all = Vec::with_capacity(num_frames);
    let mut norm_all = Vec::with_capacity(num_frames);
    for (d, n) in pairs {
        delta_all.push(d);
        norm_all.push(n);
    }
    (delta_all, norm_all)
}
