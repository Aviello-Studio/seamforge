use super::types::MI_BINS;

pub(super) fn directional_phase_entropy(
    beats_a: &[f64],
    beats_b: &[f64],
    trim_lo: f64,
    trim_hi: f64,
) -> f64 {
    let mut hist = [0.0f64; MI_BINS];
    let mut count = 0.0f64;
    if beats_b.len() < 2 {
        return (MI_BINS as f64).log2();
    }

    for &ta in beats_a {
        if ta < trim_lo || ta > trim_hi {
            continue;
        }
        let idx = beats_b.partition_point(|&tb| tb < ta);
        let (nearest_b, ibi) = if idx == 0 {
            (beats_b[0], (beats_b[1] - beats_b[0]).max(0.05))
        } else if idx >= beats_b.len() {
            let last = beats_b.len() - 1;
            (beats_b[last], (beats_b[last] - beats_b[last - 1]).max(0.05))
        } else {
            let d_prev = (ta - beats_b[idx - 1]).abs();
            let d_next = (beats_b[idx] - ta).abs();
            let local_ibi = (beats_b[idx] - beats_b[idx - 1]).max(0.05);
            if d_prev <= d_next {
                (beats_b[idx - 1], local_ibi)
            } else {
                (beats_b[idx], local_ibi)
            }
        };

        let mut e = (ta - nearest_b) / ibi;
        while e > 0.5 {
            e -= 1.0;
        }
        while e < -0.5 {
            e += 1.0;
        }
        let bin =
            (((e + 0.5) * MI_BINS as f64).floor() as isize).rem_euclid(MI_BINS as isize) as usize;
        let prev_bin = (bin + MI_BINS - 1) % MI_BINS;
        let next_bin = (bin + 1) % MI_BINS;
        hist[prev_bin] += 0.15;
        hist[bin] += 0.70;
        hist[next_bin] += 0.15;
        count += 1.0;
    }

    if count < 2.0 {
        return (MI_BINS as f64).log2();
    }

    let mut entropy = 0.0f64;
    for &c in &hist {
        if c > 0.0 {
            let p = c / count;
            entropy -= p * p.log2();
        }
    }
    entropy
}

pub(super) fn mutual_agreement_gate(
    trackers: &[(&[usize], &[f64])],
    duration_sec: f64,
    conf_peak: f64,
    low_tracker_idx: Option<usize>,
) -> (f64, usize) {
    let k = trackers.len();
    if k == 0 {
        return (0.0, 0);
    }
    if k == 1 {
        return ((0.5 * conf_peak).clamp(0.0, 1.0), 0);
    }

    let trim_sec = (0.10 * duration_sec).min(1.5);
    let trim_lo = trim_sec;
    let trim_hi = (duration_sec - trim_sec).max(trim_lo + 0.2);
    let max_h = (MI_BINS as f64).log2();

    let num_pairs = k * (k - 1) / 2;
    let mut pair_scores = Vec::with_capacity(num_pairs);
    let mut pair_weights = Vec::with_capacity(num_pairs);
    let mut per_tracker_sum = vec![0.0f64; k];
    let mut per_tracker_w = vec![0.0f64; k];

    for i in 0..k {
        for j in (i + 1)..k {
            let h_ab = directional_phase_entropy(trackers[i].1, trackers[j].1, trim_lo, trim_hi);
            let h_ba = directional_phase_entropy(trackers[j].1, trackers[i].1, trim_lo, trim_hi);
            let len_min = trackers[i].1.len().min(trackers[j].1.len()) as f64;
            let len_max = trackers[i].1.len().max(trackers[j].1.len()).max(1) as f64;
            let cnt_ratio = len_min / len_max;
            let has_low = low_tracker_idx == Some(i) || low_tracker_idx == Some(j);
            let h_eff = if (0.40..=0.60).contains(&cnt_ratio) {
                0.65 * h_ab.min(h_ba) + 0.35 * h_ab.max(h_ba)
            } else if cnt_ratio < 0.85 && has_low {
                0.60 * h_ab.min(h_ba) + 0.40 * h_ab.max(h_ba)
            } else {
                h_ab.max(h_ba)
            };
            let i_sym = ((max_h - h_eff) / max_h).clamp(0.0, 1.0);
            let pw = if has_low { 2.5 } else { 1.0 };
            pair_scores.push(i_sym);
            pair_weights.push(pw);
            per_tracker_sum[i] += i_sym * pw;
            per_tracker_sum[j] += i_sym * pw;
            per_tracker_w[i] += pw;
            per_tracker_w[j] += pw;
        }
    }

    let conf_agree = if pair_scores.len() >= 3 {
        let w_tot: f64 = pair_weights.iter().sum();
        let all_mean = pair_scores
            .iter()
            .zip(pair_weights.iter())
            .map(|(&s, &w)| s * w)
            .sum::<f64>()
            / w_tot.max(1e-9);
        let mut sorted = pair_scores.clone();
        sorted.sort_by(|a, b| b.total_cmp(a));
        let top_n = sorted.len().div_ceil(2);
        let top_mean = sorted[..top_n].iter().sum::<f64>() / top_n as f64;
        0.70 * top_mean + 0.30 * all_mean
    } else {
        pair_scores.iter().sum::<f64>() / pair_scores.len() as f64
    };

    let mut winner = 0usize;
    let mut best_mean = f64::NEG_INFINITY;
    for (i, (&sum, &w)) in per_tracker_sum.iter().zip(per_tracker_w.iter()).enumerate() {
        let m = if w > 1e-9 { sum / w } else { 0.0 };
        if m > best_mean {
            best_mean = m;
            winner = i;
        }
    }
    if let Some(low_i) = low_tracker_idx
        && low_i < k
        && per_tracker_w[low_i] > 1e-9
    {
        let m_low = per_tracker_sum[low_i] / per_tracker_w[low_i];
        if m_low >= 0.70 * best_mean || m_low >= 0.55 {
            winner = low_i;
        }
    }

    (conf_agree.clamp(0.0, 1.0), winner)
}

pub(super) fn compute_ibi_cv(beat_times: &[f64]) -> f64 {
    if beat_times.len() < 4 {
        return 0.0;
    }
    let count = (beat_times.len() - 1) as f64;
    let mean = beat_times
        .windows(2)
        .map(|w| (w[1] - w[0]).max(1e-4))
        .sum::<f64>()
        / count;
    if mean <= 1e-6 {
        return 0.0;
    }
    let var = beat_times
        .windows(2)
        .map(|w| ((w[1] - w[0]).max(1e-4) - mean).powi(2))
        .sum::<f64>()
        / count;
    var.sqrt() / mean
}
