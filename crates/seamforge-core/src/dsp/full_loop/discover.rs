use super::bounds::BodyBounds;
use super::score_pair::{PairSpec, TrackContext, build_raw_pair, unaligned_pair};
use super::types::FullLoopRawCandidate;
use crate::dsp::candidates::{RawCandidate, discover_candidates};
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::{AnalysisMode, AnalysisRegime};
use crate::par::prelude::*;

#[derive(Clone, Copy)]
struct EdgeBounds {
    active_start: f64,
    active_end: f64,
    open_limit: f64,
    close_limit: f64,
    min_span: f64,
    active_span: f64,
}

pub(super) fn discover_edge_wrap_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    mode: AnalysisMode,
    active_start: f64,
    active_end: f64,
    body: BodyBounds,
    duration: f64,
) -> Vec<FullLoopRawCandidate> {
    let active_span = (active_end - active_start).max(1e-3);
    let base_margin = (active_span * 0.22).clamp(2.0f64.min(active_span * 0.30), 28.0);
    let max_edge_reach = active_span * 0.32;
    let intro_reach = ((body.body_start - active_start) + 12.0).min(max_edge_reach);
    let outro_reach = ((active_end - body.body_end) + 12.0).min(max_edge_reach);

    let open_limit = (active_start + base_margin.max(intro_reach)).min(active_end);
    let close_limit = (active_end - base_margin.max(outro_reach)).max(active_start);
    let min_span = if active_span < 1.0 {
        (active_span * 0.58).max(0.20)
    } else {
        (active_span * 0.58).max(0.50)
    }
    .min(active_span);

    let bounds = EdgeBounds {
        active_start,
        active_end,
        open_limit,
        close_limit,
        min_span,
        active_span,
    };
    let ctx = TrackContext::new(feat, rhythm, body, duration);

    let mut edge_pool = Vec::new();
    let metered =
        rhythm.regime != AnalysisRegime::BeatlessContinuous && rhythm.beat_times.len() >= 4;

    if metered {
        collect_metered_edge_pairs(&ctx, rhythm, bounds, &mut edge_pool);
    }
    if edge_pool.is_empty() {
        collect_continuous_edge_pairs(&ctx, rhythm.regime, bounds, &mut edge_pool);
    }

    edge_pool.sort_by(|a, b| {
        let sa =
            0.60 * a.musical_score + 0.40 * a.recurrence - a.seam_penalty - 0.30 * a.mid_vocal_cut;
        let sb =
            0.60 * b.musical_score + 0.40 * b.recurrence - b.seam_penalty - 0.30 * b.mid_vocal_cut;
        sb.total_cmp(&sa)
    });
    let edge_dedup = dedup_within_origin(edge_pool, 28);

    // Search the full self-similarity matrix for genuine long-span repeating sections
    // (e.g., Verse 1 -> Verse 3 or Chorus 1 -> Final Chorus). Keep origin distinct from
    // `edge_pool` so SSM point-seam scores never shadow edge overlap-trajectory pairs.
    let ssm_pool = collect_long_span_ssm_candidates(
        feat,
        rhythm,
        mode,
        active_start,
        active_end,
        active_span,
        duration,
    );
    let ssm_dedup = dedup_within_origin(ssm_pool, 32);

    let mut out = Vec::with_capacity(edge_dedup.len() + ssm_dedup.len());
    out.extend(edge_dedup.into_iter().map(|raw| FullLoopRawCandidate {
        raw,
        from_ssm: false,
    }));
    out.extend(ssm_dedup.into_iter().map(|raw| FullLoopRawCandidate {
        raw,
        from_ssm: true,
    }));
    out
}

fn dedup_within_origin(pool: Vec<RawCandidate>, limit: usize) -> Vec<RawCandidate> {
    let mut out: Vec<RawCandidate> = Vec::with_capacity(limit.min(pool.len()));
    for cand in pool {
        let dup = out.iter().any(|existing| {
            (existing.start_sec - cand.start_sec).abs() < 0.25
                && (existing.end_sec - cand.end_sec).abs() < 0.25
        });
        if !dup {
            out.push(cand);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

fn collect_long_span_ssm_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    mode: AnalysisMode,
    active_start: f64,
    active_end: f64,
    active_span: f64,
    duration: f64,
) -> Vec<RawCandidate> {
    if active_span < 4.0 {
        return Vec::new();
    }
    let min_frac = if active_span >= 45.0 { 0.44 } else { 0.52 };
    let ssm_min_dur = (active_span * min_frac).max(2.0).min(active_span * 0.85);
    let bpb = rhythm.beats_per_bar.max(1) as usize;
    let metered = rhythm.regime == AnalysisRegime::Metered && bpb >= 2;
    let all_in_bounds: Vec<RawCandidate> =
        discover_candidates(feat, rhythm, mode, duration, Some(ssm_min_dur))
            .into_iter()
            .filter(|c| {
                c.start_sec >= active_start - 0.15
                    && c.end_sec <= active_end + 0.15
                    && c.duration_sec >= ssm_min_dur
            })
            .collect();
    let mut cands: Vec<RawCandidate> = if metered {
        let bar_locked: Vec<RawCandidate> = all_in_bounds
            .iter()
            .filter(|c| {
                matches!((c.start_beat, c.end_beat), (Some(sb), Some(eb)) if eb > sb && (eb - sb).is_multiple_of(bpb))
            })
            .cloned()
            .collect();
        if bar_locked.is_empty() {
            all_in_bounds
        } else {
            bar_locked
        }
    } else {
        all_in_bounds
    };
    cands.sort_by(|a, b| {
        let cov_a = (a.duration_sec / active_span).clamp(0.0, 1.0);
        let cov_b = (b.duration_sec / active_span).clamp(0.0, 1.0);
        let sa = a.musical_score + 0.05 * cov_a - a.seam_penalty - 0.30 * a.mid_vocal_cut;
        let sb = b.musical_score + 0.05 * cov_b - b.seam_penalty - 0.30 * b.mid_vocal_cut;
        sb.total_cmp(&sa)
    });
    cands
}

fn collect_metered_edge_pairs(
    ctx: &TrackContext<'_>,
    rhythm: &RhythmAnalysis,
    bounds: EdgeBounds,
    out: &mut Vec<RawCandidate>,
) {
    let bpb = rhythm.beats_per_bar.max(1) as usize;
    let downbeat_mod = rhythm.downbeat_offset % bpb;
    let starts: Vec<usize> = rhythm
        .beat_times
        .iter()
        .enumerate()
        .filter(|(_, t)| **t >= bounds.active_start - 0.05 && **t <= bounds.open_limit + 0.05)
        .map(|(i, _)| i)
        .collect();
    let ends: Vec<usize> = rhythm
        .beat_times
        .iter()
        .enumerate()
        .filter(|(_, t)| **t >= bounds.close_limit - 0.05 && **t <= bounds.active_end + 0.05)
        .map(|(i, _)| i)
        .collect();

    let per_start: Vec<(Vec<RawCandidate>, Vec<RawCandidate>)> = starts
        .par_iter()
        .map(|&sb| {
            let s_t = rhythm.beat_times[sb].clamp(0.0, bounds.active_end);
            let downbeat_start = (sb % bpb) == downbeat_mod;
            let mut local_bar = Vec::new();
            let mut local_beat = Vec::new();
            for &eb in &ends {
                if eb <= sb {
                    continue;
                }
                let e_t = rhythm.beat_times[eb].clamp(s_t, bounds.active_end);
                if e_t - s_t < bounds.min_span {
                    continue;
                }
                let beat_diff = eb - sb;
                let phase_match = beat_diff.is_multiple_of(bpb);
                let bars = beat_diff / bpb;
                let phrase_aligned = phase_match && bars >= 4 && bars.is_multiple_of(4);
                let spec = PairSpec {
                    start_sec: s_t,
                    end_sec: e_t,
                    start_beat: Some(sb),
                    end_beat: Some(eb),
                    regime: rhythm.regime,
                    phase_match,
                    downbeat_start,
                    phrase_aligned,
                    active_span: bounds.active_span,
                };
                let cand = build_raw_pair(ctx, spec);
                if phase_match {
                    local_bar.push(cand);
                } else {
                    local_beat.push(cand);
                }
            }
            (local_bar, local_beat)
        })
        .collect();

    let mut bar_aligned = Vec::new();
    let mut beat_aligned = Vec::new();
    for (lb, lbt) in per_start {
        bar_aligned.extend(lb);
        beat_aligned.extend(lbt);
    }

    out.extend(if bar_aligned.is_empty() {
        beat_aligned
    } else {
        bar_aligned
    });
}

fn collect_continuous_edge_pairs(
    ctx: &TrackContext<'_>,
    regime: AnalysisRegime,
    bounds: EdgeBounds,
    out: &mut Vec<RawCandidate>,
) {
    let steps = 8usize;
    let open_span = (bounds.open_limit - bounds.active_start).max(0.0);
    let close_span = (bounds.active_end - bounds.close_limit).max(0.0);

    for si in 0..steps {
        let s_t = (bounds.active_start + open_span * (si as f64 / (steps - 1) as f64))
            .clamp(0.0, ctx.duration);
        for ei in 0..steps {
            let e_t = (bounds.close_limit + close_span * (ei as f64 / (steps - 1) as f64))
                .clamp(s_t, ctx.duration);
            if e_t - s_t < bounds.min_span {
                continue;
            }
            out.push(unaligned_pair(ctx, s_t, e_t, regime, bounds.active_span));
        }
    }

    if out.is_empty() && bounds.active_end > bounds.active_start + 0.05 {
        out.push(unaligned_pair(
            ctx,
            bounds.active_start,
            bounds.active_end,
            regime,
            bounds.active_span,
        ));
    }
}
