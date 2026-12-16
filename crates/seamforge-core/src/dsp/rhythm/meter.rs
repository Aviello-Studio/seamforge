use super::types::{BeatFeature, max_in_range, mean_square, slice_median, smoothstep};
use crate::dsp::features::chroma_cosine;
use crate::dsp::math::quantile_in_place;

const CANDIDATE_METERS: [usize; 10] = [2, 3, 4, 5, 6, 7, 8, 9, 11, 12];
const PHASE_SLIP_PENALTY: f64 = 7.0;

pub(super) struct MeterEstimate {
    pub beats_per_bar: u32,
    pub downbeat_offset: usize,
    pub confidence: f32,
}

fn mod_gated_zscore(vals: &[f64]) -> Vec<f64> {
    let n = vals.len();
    if n < 2 {
        return vec![0.0; n];
    }
    let end_i = if n > 4 { n - 1 } else { n };
    let interior = &vals[1..end_i];
    let ni = interior.len() as f64;
    let mean = interior.iter().sum::<f64>() / ni;
    let var = interior.iter().map(|&v| (v - mean).powi(2)).sum::<f64>() / ni;
    let mut scratch = interior.to_vec();
    let p10 = quantile_in_place(&mut scratch, 0.10).unwrap_or(0.0);
    let p96 = quantile_in_place(&mut scratch, 0.96).unwrap_or(0.0);
    let rel_mod = (p96 - p10) / (p96 + 1e-6);
    let mod_gate = smoothstep(((p96 - p10) - 0.08) / 0.16) * smoothstep((rel_mod - 0.26) / 0.20);
    let denom = (var + 0.08 * 0.08).sqrt();
    vals.iter()
        .map(|&v| mod_gate * (v - mean) / denom)
        .collect()
}

fn norm_by_p90(vals: &[f64], floor: f64) -> Vec<f64> {
    let mut nz: Vec<f64> = vals.iter().copied().filter(|&x| x > 1e-9).collect();
    let p90 = quantile_in_place(&mut nz, 0.90).map_or(floor, |v| v.max(floor));
    vals.iter().map(|&x| (x / p90).clamp(0.0, 1.5)).collect()
}

struct BeatAccents {
    nb: usize,
    d_low: Vec<f64>,
    d_drum: Vec<f64>,
    d_harm: Vec<f64>,
    u_low: Vec<f64>,
    u_drum: Vec<f64>,
    u_nov: Vec<f64>,
    u_harm: Vec<f64>,
    low_mod: bool,
    drum_mod: bool,
    harm_mod: bool,
}

impl BeatAccents {
    fn acf_norm(&self, sig: &[f64], lag: usize) -> f64 {
        if self.nb <= lag + 2 {
            return 0.0;
        }
        let (mut num, mut den_a, mut den_b) = (0.0f64, 0.0f64, 0.0f64);
        for b in 1..(self.nb - lag) {
            num += sig[b] * sig[b + lag];
            den_a += sig[b] * sig[b];
            den_b += sig[b + lag] * sig[b + lag];
        }
        let den = (den_a * den_b).sqrt();
        if den > 1e-6 {
            (num / den).clamp(-1.0, 1.0)
        } else {
            1.0
        }
    }

    fn rhy_acf(&self, lag: usize) -> f64 {
        let al = if self.low_mod {
            self.acf_norm(&self.u_low, lag)
        } else {
            0.0
        };
        let ad = if self.drum_mod {
            self.acf_norm(&self.u_drum, lag)
        } else {
            0.0
        };
        al.max(ad)
    }
}

fn extract_beat_accents(
    beats: &[BeatFeature],
    beat_frames: &[usize],
    low_int: &[f64],
    odf_drum: &[f64],
    odf_mix: &[f64],
    fps: f64,
) -> BeatAccents {
    let nb = beats.len().min(beat_frames.len());
    let n_odf = low_int.len().min(odf_drum.len()).min(odf_mix.len());
    let phys_rad = ((0.032 * fps).round() as usize).clamp(1, 10);
    let med_rad = ((0.35 * fps).round() as usize).clamp(4, 60);
    let mut raw_low = vec![0.0; nb];
    let mut raw_drum = vec![0.0; nb];
    let mut d_nov = vec![0.0; nb];
    let mut d_harm = vec![0.0; nb];
    let mut med_buf = Vec::with_capacity(med_rad * 2 + 1);

    if n_odf > 0 {
        for b in 0..nb {
            let bf = beat_frames[b].min(n_odf - 1);
            let lo = bf.saturating_sub(phys_rad);
            let hi = (bf + phys_rad + 1).min(n_odf);
            raw_low[b] = max_in_range(low_int, lo, hi);
            raw_drum[b] = max_in_range(odf_drum, lo, hi);
            let mix_pk = max_in_range(odf_mix, lo, hi);
            let m_lo = bf.saturating_sub(med_rad);
            let m_hi = (bf + med_rad + 1).min(n_odf);
            let med_val = slice_median(&odf_mix[m_lo..m_hi], &mut med_buf);
            d_nov[b] = (mix_pk / (med_val + 0.12)).clamp(0.0, 2.0) / 2.0;
            d_harm[b] = if b > 0 {
                1.0 - chroma_cosine(&beats[b - 1].chroma, &beats[b].chroma)
            } else {
                0.0
            };
        }
    }

    let d_low = norm_by_p90(&raw_low, 0.02);
    let d_drum = norm_by_p90(&raw_drum, 0.05);
    let u_low = mod_gated_zscore(&d_low);
    let u_drum = mod_gated_zscore(&d_drum);
    let u_nov = mod_gated_zscore(&d_nov);
    let u_harm = mod_gated_zscore(&d_harm);

    let low_mod = mean_square(&u_low).sqrt() > 0.10;
    let drum_mod = mean_square(&u_drum).sqrt() > 0.10;
    let harm_mod = mean_square(&u_harm).sqrt() > 0.10;

    BeatAccents {
        nb,
        d_low,
        d_drum,
        d_harm,
        u_low,
        u_drum,
        u_nov,
        u_harm,
        low_mod,
        drum_mod,
        harm_mod,
    }
}

struct BarRecurrence {
    even_drum_groove: bool,
    u_rhythm: Vec<f64>,
    u_bar_accent: Vec<f64>,
    u_downbeat: Vec<f64>,
    r_bar_cache: [f64; 13],
    r_harm_cache: [f64; 13],
}

fn build_bar_recurrence(acc: &BeatAccents) -> BarRecurrence {
    let nb = acc.nb;
    let even_rhy_acf = [2usize, 4]
        .into_iter()
        .filter(|&lag| nb > lag + 2)
        .map(|lag| acc.rhy_acf(lag))
        .fold(0.0f64, f64::max);
    let odd_rhy_acf = [3usize, 5, 7, 11]
        .into_iter()
        .filter(|&lag| nb > lag + 2)
        .map(|lag| acc.rhy_acf(lag))
        .fold(0.0f64, f64::max);
    let even_drum_groove =
        (acc.low_mod || acc.drum_mod) && even_rhy_acf >= 0.35 && odd_rhy_acf < even_rhy_acf - 0.18;

    let (w_l_bar, w_d_bar, w_h_bar) = if even_drum_groove {
        (0.50, 0.30, 0.12)
    } else {
        (0.45, 0.22, 0.30)
    };
    let (w_l_r, w_d_r, w_h_r) = if even_drum_groove {
        (0.45, 0.43, 0.12)
    } else {
        (0.40, 0.35, 0.25)
    };

    let mut u_rhythm = vec![0.0f64; nb];
    let mut u_bar_accent = vec![0.0f64; nb];
    let mut u_downbeat = vec![0.0f64; nb];
    for b in 0..nb {
        u_rhythm[b] = 0.55 * acc.u_low[b] + 0.30 * acc.u_drum[b] + 0.15 * acc.u_nov[b];
        u_bar_accent[b] = w_l_bar * acc.u_low[b]
            + w_d_bar * acc.u_drum[b]
            + 0.08 * acc.u_nov[b]
            + w_h_bar * acc.u_harm[b];
        u_downbeat[b] = 0.58 * acc.u_low[b] + 0.34 * acc.u_harm[b] + 0.08 * acc.u_drum[b];
    }

    let mut r_bar_cache = [0.0f64; 13];
    let mut r_harm_cache = [0.0f64; 13];
    for m in 2..=12 {
        if nb <= m + 2 {
            continue;
        }
        let acf_l = acc.acf_norm(&acc.u_low, m);
        let acf_d = acc.acf_norm(&acc.u_drum, m);
        let acf_h = acc.acf_norm(&acc.u_harm, m);
        let (mut s_sum, mut cnt) = (0.0f64, 0usize);
        for b in 1..(nb.saturating_sub(1 + m)) {
            let r_l = (1.0 - (acc.d_low[b] - acc.d_low[b + m]).abs()).clamp(0.0, 1.0);
            let r_d = (1.0 - (acc.d_drum[b] - acc.d_drum[b + m]).abs()).clamp(0.0, 1.0);
            let r_h = (1.0 - (acc.d_harm[b] - acc.d_harm[b + m]).abs()).clamp(0.0, 1.0);
            s_sum += w_l_r * r_l + w_d_r * r_d + w_h_r * r_h;
            cnt += 1;
        }
        let l1_sim = if cnt > 0 { s_sum / cnt as f64 } else { 0.0 };
        let pearson = w_l_r * acf_l + w_d_r * acf_d + w_h_r * acf_h;
        r_bar_cache[m] = 0.45 * l1_sim + 0.55 * (0.5 * (pearson + 1.0));
        r_harm_cache[m] = 0.5 * (acf_h + 1.0);
    }

    BarRecurrence {
        even_drum_groove,
        u_rhythm,
        u_bar_accent,
        u_downbeat,
        r_bar_cache,
        r_harm_cache,
    }
}

// Cyclic DBN Viterbi over bar phase phi in 0..m: normal step (phi - 1) mod m -> phi has cost 0,
// while phase slips stay (phi -> phi) or skip ((phi - 2) mod m -> phi) incur PHASE_SLIP_PENALTY.
fn decode_cyclic_meter_viterbi(m: usize, u_bar_accent: &[f64]) -> Vec<usize> {
    let nb = u_bar_accent.len();
    let mut weights = [0.0f64; 12];
    weights[0] = 1.0;
    if m >= 4 && m.is_multiple_of(2) {
        weights[m / 2] = 0.20;
        let w_weak = -1.20 / (m - 2) as f64;
        for (phi, w) in weights[..m].iter_mut().enumerate() {
            if phi != 0 && phi != m / 2 {
                *w = w_weak;
            }
        }
    } else {
        let w_weak = -1.0 / (m - 1) as f64;
        weights[1..m].fill(w_weak);
    }

    let mut dp_prev = [f64::NEG_INFINITY; 12];
    let mut dp_curr = [f64::NEG_INFINITY; 12];
    let mut back = vec![0usize; nb * m];
    for phi in 0..m {
        dp_prev[phi] = weights[phi] * u_bar_accent[0];
    }
    for (b, &accent) in u_bar_accent[..nb].iter().enumerate().skip(1) {
        let row = b * m;
        for phi in 0..m {
            let emit = weights[phi] * accent;
            let (prev_normal, prev_stay, prev_skip) = ((phi + m - 1) % m, phi, (phi + m - 2) % m);
            let (mut best_p, mut best_v) = (prev_normal, dp_prev[prev_normal]);
            let stay_v = dp_prev[prev_stay] - PHASE_SLIP_PENALTY;
            if stay_v > best_v {
                best_v = stay_v;
                best_p = prev_stay;
            }
            if m > 2 {
                let skip_v = dp_prev[prev_skip] - PHASE_SLIP_PENALTY;
                if skip_v > best_v {
                    best_v = skip_v;
                    best_p = prev_skip;
                }
            }
            dp_curr[phi] = best_v + emit;
            back[row + phi] = best_p;
        }
        dp_prev[..m].copy_from_slice(&dp_curr[..m]);
    }

    let mut cur_phi = 0usize;
    let mut best_final = dp_prev[0];
    for (phi, &v) in dp_prev[..m].iter().enumerate().skip(1) {
        if v > best_final {
            best_final = v;
            cur_phi = phi;
        }
    }
    let mut path = vec![0usize; nb];
    path[nb - 1] = cur_phi;
    for b in (1..nb).rev() {
        path[b - 1] = back[b * m + path[b]];
    }
    path
}

struct MeterHypothesis {
    meter: usize,
    downbeat_offset: usize,
    score: f64,
}

fn compute_subbar_penalty(
    m: usize,
    acc: &BeatAccents,
    rec: &BarRecurrence,
    u_bar: &[f64; 12],
    u_rhy_bar: &[f64; 12],
    u_harm_bar: &[f64; 12],
) -> f64 {
    if m < 6 {
        return 0.0;
    }
    let r_bar = rec.r_bar_cache[m];
    let mut sub_pen = 0.0f64;
    for div in [2usize, 3usize] {
        if m.is_multiple_of(div) && m / div >= 2 {
            let step = m / div;
            let step_rhy_acf = acc.rhy_acf(step);
            if m == 6 && step_rhy_acf < 0.20 && acc.rhy_acf(6) >= 0.35 {
                continue;
            }
            let (mut min_du, mut min_du_rhy, mut min_du_harm) =
                (f64::INFINITY, f64::INFINITY, f64::INFINITY);
            for k in 1..div {
                min_du = min_du.min(u_bar[0] - u_bar[k * step]);
                min_du_rhy = min_du_rhy.min(u_rhy_bar[0] - u_rhy_bar[k * step]);
                min_du_harm = min_du_harm.min(u_harm_bar[0] - u_harm_bar[k * step]);
            }
            let strong_4beat_subbar = m >= 8
                && m.is_multiple_of(4)
                && step_rhy_acf >= 0.70
                && rec.r_bar_cache[step] >= 0.75;
            let same_drum_subbar = rec.even_drum_groove
                && step_rhy_acf >= 0.45
                && (min_du_rhy < 0.55 || strong_4beat_subbar);
            let eff_du = if m >= 8 {
                let base_du = min_du.min(min_du_rhy + 0.10);
                if same_drum_subbar {
                    base_du
                } else if u_harm_bar[0] > 0.25 {
                    base_du.min(0.25 * base_du + 0.75 * min_du_harm)
                } else {
                    base_du
                }
            } else {
                min_du
            };
            let raw_dr = r_bar - rec.r_bar_cache[step];
            let dr = if m >= 8 && u_harm_bar[0] > 0.25 && !same_drum_subbar {
                raw_dr.min((rec.r_harm_cache[m] - rec.r_harm_cache[step]) + 0.05)
            } else {
                raw_dr
            };
            let (dr_thresh, du_thresh) = if same_drum_subbar {
                (0.16, 1.15)
            } else if m >= 8 {
                (0.16, 0.78)
            } else {
                (0.12, 0.65)
            };
            sub_pen = sub_pen.max(
                0.62 * smoothstep((du_thresh - eff_du) / 0.35)
                    * smoothstep((dr_thresh - dr) / 0.09),
            );
            if same_drum_subbar && strong_4beat_subbar {
                sub_pen = sub_pen.max(0.62 * smoothstep((0.24 - raw_dr) / 0.10));
            }
        }
    }
    sub_pen
}

fn score_meter_hypothesis(
    m: usize,
    acc: &BeatAccents,
    rec: &BarRecurrence,
) -> Option<MeterHypothesis> {
    let nb = acc.nb;
    if nb < m + 2 || (m >= 7 && m % 2 == 1 && nb < 2 * m) {
        return None;
    }

    let path = decode_cyclic_meter_viterbi(m, &rec.u_bar_accent);

    let mut phase_sum = [0.0f64; 12];
    let mut phase_rhy_sum = [0.0f64; 12];
    let mut phase_harm_sum = [0.0f64; 12];
    let mut phase_cnt = [0usize; 12];
    let mut offset_votes = [0usize; 12];
    let mut offset_downbeat_score = [0.0f64; 12];
    for b in 0..nb {
        let p = path[b];
        if b > 0 && (b + 1 < nb || nb <= 6) {
            phase_sum[p] += rec.u_bar_accent[b];
            phase_rhy_sum[p] += rec.u_rhythm[b];
            phase_harm_sum[p] += acc.u_harm[b];
            phase_cnt[p] += 1;
            offset_downbeat_score[b % m] += rec.u_downbeat[b];
        }
        let off = (b as isize - p as isize).rem_euclid(m as isize) as usize;
        offset_votes[off] += 1;
    }

    let phase_means = |sums: &[f64; 12]| -> [f64; 12] {
        std::array::from_fn(|p| {
            if p < m && phase_cnt[p] > 0 {
                sums[p] / phase_cnt[p] as f64
            } else {
                0.0
            }
        })
    };
    let u_bar = phase_means(&phase_sum);
    let u_rhy_bar = phase_means(&phase_rhy_sum);
    let u_harm_bar = phase_means(&phase_harm_sum);
    let u_max_other = u_bar[1..m]
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);

    let contrast = if m == 4 {
        let u_mean_weak = 0.5 * (u_bar[1] + u_bar[3]);
        0.80 * (u_bar[0] - u_mean_weak) + 0.20 * (u_bar[0] - u_bar[2]).max(0.0)
    } else if m == 6 {
        let u_mean_weak = 0.25 * (u_bar[1] + u_bar[2] + u_bar[4] + u_bar[5]);
        0.82 * (u_bar[0] - u_mean_weak) + 0.18 * (u_bar[0] - u_bar[3]).max(0.0)
    } else if m >= 8 && m.is_multiple_of(2) {
        let (mut weak_sum, mut weak_cnt) = (0.0, 0);
        for (phi, &val) in u_bar[..m].iter().enumerate() {
            if phi != 0 && phi != m / 2 {
                weak_sum += val;
                weak_cnt += 1;
            }
        }
        0.65 * (u_bar[0] - weak_sum / weak_cnt.max(1) as f64) + 0.35 * (u_bar[0] - u_max_other)
    } else if m >= 5 && m % 2 == 1 {
        let u_mean_other = u_bar[1..m].iter().sum::<f64>() / (m - 1).max(1) as f64;
        0.55 * (u_bar[0] - u_mean_other) + 0.45 * (u_bar[0] - u_max_other)
    } else {
        u_bar[0] - u_max_other
    };

    let sub_pen = compute_subbar_penalty(m, acc, rec, &u_bar, &u_rhy_bar, &u_harm_bar);
    let prior = match m {
        4 => {
            if acc.rhy_acf(6) > acc.rhy_acf(4) + 0.25
                && acc.rhy_acf(3) < 0.25
                && rec.r_bar_cache[6] > rec.r_bar_cache[4] + 0.05
            {
                0.02
            } else {
                0.12
            }
        }
        3 => 0.03,
        2 => -0.24,
        5 | 7 | 9 | 11
            if (rec.even_drum_groove
                || (acc.rhy_acf(m) < 0.25 && (!acc.harm_mod || rec.r_harm_cache[m] < 0.65))) =>
        {
            -0.14
        }
        _ => 0.0,
    };

    let score =
        0.45 * contrast + 0.45 * rec.r_bar_cache[m] - sub_pen - 0.04 * (m as f64).ln() + prior;
    let modal_offset = offset_votes[..m]
        .iter()
        .enumerate()
        .max_by_key(|&(_, &cnt)| cnt)
        .map_or(0, |(off, _)| off);
    let best_db_off = offset_downbeat_score[..m]
        .iter()
        .enumerate()
        .max_by(|a, b| a.1.total_cmp(b.1))
        .map_or(modal_offset, |(off, _)| off);
    let slips = path.windows(2).filter(|w| w[1] != (w[0] + 1) % m).count();
    let downbeat_offset = if slips == 0
        && offset_downbeat_score[best_db_off] > offset_downbeat_score[modal_offset] + 0.15
    {
        best_db_off
    } else {
        modal_offset
    };

    Some(MeterHypothesis {
        meter: m,
        downbeat_offset,
        score,
    })
}

pub(super) fn detect_meter_dbn(
    beats: &[BeatFeature],
    beat_frames: &[usize],
    low_int: &[f64],
    odf_drum: &[f64],
    odf_mix: &[f64],
    fps: f64,
) -> MeterEstimate {
    if beats.len() < 4
        || beat_frames.len() < beats.len()
        || low_int.is_empty()
        || odf_drum.is_empty()
        || odf_mix.is_empty()
    {
        return MeterEstimate {
            beats_per_bar: 4,
            downbeat_offset: 0,
            confidence: 0.0,
        };
    }

    let acc = extract_beat_accents(beats, beat_frames, low_int, odf_drum, odf_mix, fps);
    if !acc.low_mod && !acc.drum_mod && !acc.harm_mod {
        return MeterEstimate {
            beats_per_bar: 4,
            downbeat_offset: 0,
            confidence: 0.50,
        };
    }
    let rec = build_bar_recurrence(&acc);

    let mut scores: Vec<MeterHypothesis> = CANDIDATE_METERS
        .iter()
        .filter_map(|&m| score_meter_hypothesis(m, &acc, &rec))
        .collect();

    if scores.is_empty() {
        return MeterEstimate {
            beats_per_bar: 4,
            downbeat_offset: 0,
            confidence: 0.0,
        };
    }

    scores.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut best_m = scores[0].meter;
    let mut best_off = scores[0].downbeat_offset;
    let best_s = scores[0].score;
    let second_s = scores.get(1).map_or(best_s - 0.25, |x| x.score);
    let mut confidence = ((best_s - second_s) / 0.25).clamp(0.0, 1.0) as f32;

    if !acc.harm_mod
        && (best_m == 3 || best_m == 6)
        && confidence < 0.20
        && let Some(h4) = scores.iter().find(|x| x.meter == 4)
        && best_s - h4.score < 0.12
    {
        best_m = h4.meter;
        best_off = h4.downbeat_offset;
        confidence = 0.25;
    }

    MeterEstimate {
        beats_per_bar: best_m as u32,
        downbeat_offset: best_off,
        confidence,
    }
}
