use super::filterbank::{HPSS_BINS, band_spectral_contrast_range};
use super::frame_eval::StftScratch;
use super::stft::{MEL_ENERGY_FLOOR, StftGrid};
use crate::dsp::math::parabolic_offset;
use crate::dsp::types::{NUM_BANDS, NUM_CONTRAST, NUM_MELS, NUM_MFCC};

pub(super) struct SpectralBandPowers {
    pub(super) bands4: [f32; 4],
    pub(super) p_voc: f64,
    pub(super) p_voc_norm: f64,
    pub(super) p_high_norm: f64,
    pub(super) p_lowmid_norm: f64,
    pub(super) voc_log_sum: f64,
    pub(super) voc_bins: usize,
    pub(super) top1_voc_conc: f32,
    pub(super) centroid: f32,
    pub(super) flatness: f32,
    pub(super) low_energy: f32,
}

pub(super) fn summarize_spectral_powers(
    grid: &StftGrid,
    st: &mut StftScratch,
) -> SpectralBandPowers {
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

pub(super) struct ProjectedDescriptors {
    pub(super) mel_log: [f32; NUM_MELS],
    pub(super) mfcc: [f32; NUM_MFCC],
    pub(super) contrast: [f32; NUM_CONTRAST],
    pub(super) log_bands: [f32; NUM_BANDS],
    pub(super) hpss_row: [f32; HPSS_BINS],
    pub(super) tuning_hist: [f64; 25],
}

pub(super) fn project_frame_descriptors(
    grid: &StftGrid,
    st: &mut StftScratch,
    rms_db: f32,
) -> ProjectedDescriptors {
    let mut mel_log = [0.0f32; NUM_MELS];
    for (dst, filter) in mel_log.iter_mut().zip(grid.mel_filters.iter()) {
        let mut e = 0.0f64;
        for &(k, w) in filter {
            e += w * st.pwr_main[k] * grid.norm_main;
        }
        *dst = e.max(MEL_ENERGY_FLOOR).ln() as f32;
    }

    let mut mfcc = [0.0f32; NUM_MFCC];
    for (dst, row) in mfcc.iter_mut().zip(grid.dct_matrix.iter()) {
        let mut s = 0.0f64;
        for (&ml, &coef) in mel_log.iter().zip(row.iter()) {
            s += ml as f64 * coef;
        }
        *dst = s as f32;
    }

    let mut contrast = [0.0f32; NUM_CONTRAST];
    contrast[0] = band_spectral_contrast_range(
        &st.pwr_long,
        grid.norm_long,
        grid.contrast_range_0.0,
        grid.contrast_range_0.1,
        &mut st.mag_buf,
    );
    for (dst, &(k_lo, k_hi)) in contrast[1..]
        .iter_mut()
        .zip(grid.contrast_ranges_main_bins.iter())
    {
        *dst =
            band_spectral_contrast_range(&st.pwr_main, grid.norm_main, k_lo, k_hi, &mut st.mag_buf);
    }

    let mut log_bands = [0.0f32; NUM_BANDS];
    let mag_scale_long_to_main = grid.frame_size_main as f64 / grid.frame_size_long as f64;
    for (dst, &(use_long, k_lo, k_hi)) in log_bands.iter_mut().zip(grid.band_bin_ranges.iter()) {
        let mag = if use_long {
            st.pwr_long[k_lo..k_hi]
                .iter()
                .map(|v| v.sqrt())
                .sum::<f64>()
                * mag_scale_long_to_main
        } else {
            st.mag_main[k_lo..k_hi].iter().sum()
        };
        *dst = (1.0 + mag).ln() as f32;
    }

    let mut hpss_row = [0.0f32; HPSS_BINS];
    for (dst, proj) in hpss_row.iter_mut().zip(grid.hpss_proj.iter()) {
        let (pwr, norm) = if proj.use_long {
            (&st.pwr_long, grid.norm_long)
        } else {
            (&st.pwr_main, grid.norm_main)
        };
        let mut p_sum = 0.0f64;
        for &(k, w) in &proj.weights {
            p_sum += w * pwr[k];
        }
        *dst = (2.0 * p_sum * norm) as f32;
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
