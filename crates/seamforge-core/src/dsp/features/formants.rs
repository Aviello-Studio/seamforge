use super::stft::{FormantInvariants, StftGrid};

const ANC_HZ: [f64; 7] = [320.0, 470.0, 690.0, 1015.0, 1490.0, 2190.0, 3200.0];
const VOC_BANDS: [(f64, f64); 6] = [
    (280.0, 500.0),
    (500.0, 820.0),
    (820.0, 1280.0),
    (1280.0, 1950.0),
    (1950.0, 2750.0),
    (2750.0, 3500.0),
];

#[inline]
fn subtract_mean(vals: &mut [f64]) {
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    for v in vals {
        *v -= mean;
    }
}

#[inline]
fn harmonic_peak_power(pwr: &[f64], norm: f64, df: f64, f_k: f64, f0_hz: f64) -> f64 {
    let half = pwr.len();
    let k_est = (f_k / df).round() as usize;
    if half <= 1 || k_est >= half {
        return 0.0;
    }
    let rad = ((0.04 * f_k / df).round() as usize).min((0.40 * f0_hz / df).floor() as usize);
    let lo = k_est.saturating_sub(rad).clamp(1, half - 1);
    let hi = (k_est + rad).clamp(lo, half - 1);
    let mut k_star = lo;
    let mut pk_best = f64::NEG_INFINITY;
    for (bin, &val) in pwr.iter().enumerate().take(hi + 1).skip(lo) {
        if val > pk_best {
            pk_best = val;
            k_star = bin;
        }
    }
    let s_lo = k_star.saturating_sub(1).max(1);
    let s_hi = (k_star + 1).min(half - 1);
    pwr[s_lo..=s_hi].iter().sum::<f64>() * norm
}

// Extracts 3 mean-centered log-amplitude envelopes: fixed-Hz formant anchors `e_freq`,
// harmonic-index ratios `h_idx` (k=1..=8), and vocal sub-bands `b_voc` (280..3500 Hz).
pub(super) fn extract_formant_invariants(
    grid: &StftGrid,
    pwr_main: &[f64],
    pwr_long: &[f64],
    pwr_side_main: Option<&[f64]>,
    f0_hz: f64,
) -> FormantInvariants {
    let df_main = grid.sr / grid.frame_size_main as f64;
    let df_long = grid.sr / grid.frame_size_long as f64;
    let voc_k_lo = ((280.0 / df_main).floor() as usize).max(1);
    let voc_k_hi = ((3500.0 / df_main).ceil() as usize + 1).min(grid.bin_freq_main.len());
    let mut b_sums = [0.0f64; 6];
    for k in voc_k_lo..voc_k_hi {
        let f = grid.bin_freq_main[k];
        if (280.0..=3500.0).contains(&f) {
            let p = (pwr_main[k] + pwr_side_main.map_or(0.0, |ps| ps[k])) * grid.norm_main;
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
        for (dst, &sum) in b_voc.iter_mut().zip(b_sums.iter()) {
            *dst = 0.5 * sum.max(b_floor).ln();
        }
        subtract_mean(&mut b_voc);
    }

    let max_harm_hz = (0.45 * grid.sr).min(5500.0);
    let k_max = (max_harm_hz / f0_hz.max(40.0)).floor().clamp(1.0, 36.0) as usize;
    let mut p_harm = [0.0f64; 36];
    let mut log_fk = [0.0f64; 36];
    let mut p_max = 0.0f64;

    for idx_h in 0..k_max {
        let f_k = (idx_h + 1) as f64 * f0_hz;
        log_fk[idx_h] = f_k.ln();

        let (pwr, norm, df) = if f_k < 880.0 {
            (pwr_long, grid.norm_long, df_long)
        } else {
            (pwr_main, grid.norm_main, df_main)
        };
        let p_mono = harmonic_peak_power(pwr, norm, df, f_k, f0_hz);
        let p_side = match pwr_side_main {
            Some(pwr_s) if f_k >= 300.0 => {
                harmonic_peak_power(pwr_s, grid.norm_main, df_main, f_k, f0_hz)
            }
            _ => 0.0,
        };

        let pk = p_mono + p_side;
        p_harm[idx_h] = pk;
        if pk > p_max {
            p_max = pk;
        }
    }

    if p_max <= 1e-18 {
        return FormantInvariants {
            e_freq: [0.0; 7],
            h_idx: [0.0; 8],
            b_voc,
        };
    }

    let floor_p = 10.0f64.powf(-3.5) * p_max;
    let y_min = 0.5 * floor_p.ln();
    let mut y = [0.0f64; 36];
    for (dst, &ph) in y[..k_max].iter_mut().zip(&p_harm[..k_max]) {
        *dst = 0.5 * ph.max(floor_p).ln();
    }

    let mut e_freq = [0.0f64; 7];
    for (dst, &anc) in e_freq.iter_mut().zip(ANC_HZ.iter()) {
        let ax = anc.ln();
        *dst = if ax <= log_fk[0] {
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
    }
    subtract_mean(&mut e_freq);

    let mut h_idx = [0.0f64; 8];
    for (j, dst) in h_idx.iter_mut().enumerate() {
        *dst = if j < k_max { y[j] } else { y_min };
    }
    subtract_mean(&mut h_idx);

    FormantInvariants {
        e_freq,
        h_idx,
        b_voc,
    }
}
