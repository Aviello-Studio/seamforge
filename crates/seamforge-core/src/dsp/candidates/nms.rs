use super::RawCandidate;
use crate::dsp::types::LONG_TRACK_SEC;

#[derive(Clone, Copy)]
struct PoolPass {
    min_val: f64,
    max_val: f64,
    cap: usize,
    nms_sec: f64,
}

fn is_nms_duplicate(chosen: &[RawCandidate], cand: &RawCandidate, nms_sec: f64) -> bool {
    nms_sec > 0.0
        && chosen.iter().any(|k| {
            (k.start_sec - cand.start_sec).abs() < nms_sec
                && (k.end_sec - cand.end_sec).abs() < nms_sec
        })
}

fn take_matching_candidates(
    all_candidates: &[RawCandidate],
    picked: &mut [bool],
    chosen: &mut Vec<RawCandidate>,
    limit: usize,
    cap: usize,
    nms_sec: f64,
    matches: impl Fn(&RawCandidate) -> bool,
) {
    let mut taken = 0usize;
    for (idx, cand) in all_candidates.iter().enumerate() {
        if taken >= cap || chosen.len() >= limit {
            break;
        }
        if picked[idx] || !matches(cand) || is_nms_duplicate(chosen, cand, nms_sec) {
            continue;
        }
        picked[idx] = true;
        chosen.push(cand.clone());
        taken += 1;
    }
}

fn run_pool_passes(
    mut all_candidates: Vec<RawCandidate>,
    limit: usize,
    duration_scale: f64,
    passes: &[PoolPass],
) -> Vec<RawCandidate> {
    all_candidates.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    let mut chosen = Vec::with_capacity(limit.min(all_candidates.len()));
    let mut picked = vec![false; all_candidates.len()];

    for pass in passes {
        take_matching_candidates(
            &all_candidates,
            &mut picked,
            &mut chosen,
            limit,
            pass.cap,
            pass.nms_sec,
            |c| {
                let val = c.duration_sec * duration_scale;
                val >= pass.min_val && val < pass.max_val
            },
        );
        if chosen.len() >= limit {
            break;
        }
    }
    chosen
}

pub(super) fn stratified_pool(
    all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
) -> Vec<RawCandidate> {
    if duration > LONG_TRACK_SEC {
        return stratified_pool_long_nms(all_candidates, limit, 1.0);
    }
    let inv_dur = 1.0 / duration.max(1e-6);
    let passes = [
        PoolPass {
            min_val: 0.70,
            max_val: 1.01,
            cap: (limit * 5) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.45,
            max_val: 0.70,
            cap: (limit * 5) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.20,
            max_val: 0.45,
            cap: (limit * 4) / 16,
            nms_sec: 0.0,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: 0.0,
        },
    ];
    run_pool_passes(all_candidates, limit, inv_dur, &passes)
}

pub(super) fn stratified_pool_long_nms(
    all_candidates: Vec<RawCandidate>,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    // Admit global top-scoring peaks before per-duration-bucket quotas so a weaker candidate
    // in an earlier bucket (e.g. 0..12s) cannot NMS-suppress a global winner in 12..28s.
    let top_cap = (limit / 4).max(24);
    let per_bucket = (limit / 5).max(8);
    let passes = [
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: top_cap,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: 12.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 12.0,
            max_val: 28.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 28.0,
            max_val: 65.0,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 65.0,
            max_val: f64::INFINITY,
            cap: per_bucket,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: nms_sec * 0.75,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: 0.0,
        },
    ];
    run_pool_passes(all_candidates, limit, 1.0, &passes)
}

pub(super) fn stratified_pool_with_nms(
    all_candidates: Vec<RawCandidate>,
    duration: f64,
    limit: usize,
    nms_sec: f64,
) -> Vec<RawCandidate> {
    if duration > LONG_TRACK_SEC {
        return stratified_pool_long_nms(all_candidates, limit, nms_sec.max(1.0));
    }
    let inv_dur = 1.0 / duration.max(1e-6);
    // Admit global top-scoring peaks before bucket stratification so a weaker candidate
    // in a longer-duration bucket cannot NMS-suppress a global winner.
    let passes = [
        PoolPass {
            min_val: 0.0,
            max_val: 1.01,
            cap: (limit / 3).max(24),
            nms_sec,
        },
        PoolPass {
            min_val: 0.68,
            max_val: 1.01,
            cap: (limit * 4) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.42,
            max_val: 0.68,
            cap: (limit * 4) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.18,
            max_val: 0.42,
            cap: (limit * 3) / 16,
            nms_sec,
        },
        PoolPass {
            min_val: 0.0,
            max_val: f64::INFINITY,
            cap: limit,
            nms_sec: nms_sec * 0.75,
        },
    ];
    run_pool_passes(all_candidates, limit, inv_dur, &passes)
}
