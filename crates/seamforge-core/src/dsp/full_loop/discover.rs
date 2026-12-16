use super::bounds::estimate_musical_body_end;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{ExtractedFeatures, chroma_cosine};
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::AnalysisRegime;

#[derive(Clone, Copy)]
struct EdgeBounds {
    active_start: f64,
    active_end: f64,
    open_limit: f64,
    close_limit: f64,
    min_span: f64,
    active_span: f64,
}

#[derive(Clone, Copy)]
struct PairSpec {
    start_sec: f64,
    end_sec: f64,
    start_beat: Option<usize>,
    end_beat: Option<usize>,
    regime: AnalysisRegime,
    phase_match: bool,
    active_span: f64,
}

pub(super) fn discover_edge_wrap_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    active_start: f64,
    active_end: f64,
    duration: f64,
) -> Vec<RawCandidate> {
    let active_span = (active_end - active_start).max(1e-3);
    let margin = (active_span * 0.20).min(16.0);
    let bounds = EdgeBounds {
        active_start,
        active_end,
        open_limit: (active_start + margin).min(active_end),
        close_limit: (active_end - margin).max(active_start),
        min_span: if active_span < 1.0 {
            (active_span * 0.70).max(0.20)
        } else {
            (active_span * 0.70).max(0.50)
        }
        .min(active_span),
        active_span,
    };

    let mut pool = Vec::new();
    let metered =
        rhythm.regime != AnalysisRegime::BeatlessContinuous && rhythm.beat_times.len() >= 4;

    if metered {
        collect_metered_edge_pairs(feat, rhythm, bounds, &mut pool);
    }
    if pool.is_empty() {
        collect_continuous_edge_pairs(feat, rhythm.regime, bounds, duration, &mut pool);
    }

    pool.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pool.truncate(40);
    pool
}

fn collect_metered_edge_pairs(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    bounds: EdgeBounds,
    out: &mut Vec<RawCandidate>,
) {
    let bpb = rhythm.beats_per_bar.max(1) as usize;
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

    let mut bar_aligned = Vec::new();
    let mut beat_aligned = Vec::new();

    for &sb in &starts {
        let s_t = rhythm.beat_times[sb].clamp(0.0, bounds.active_end);
        for &eb in &ends {
            if eb <= sb {
                continue;
            }
            let e_t = rhythm.beat_times[eb].clamp(s_t, bounds.active_end);
            if e_t - s_t < bounds.min_span {
                continue;
            }
            let phase_match = (eb - sb).is_multiple_of(bpb);
            let spec = PairSpec {
                start_sec: s_t,
                end_sec: e_t,
                start_beat: Some(sb),
                end_beat: Some(eb),
                regime: rhythm.regime,
                phase_match,
                active_span: bounds.active_span,
            };
            let cand = build_raw_pair(feat, spec);
            if phase_match {
                bar_aligned.push(cand);
            } else {
                beat_aligned.push(cand);
            }
        }
    }

    out.extend(if bar_aligned.is_empty() {
        beat_aligned
    } else {
        bar_aligned
    });
}

fn unaligned_pair(
    feat: &ExtractedFeatures,
    start_sec: f64,
    end_sec: f64,
    regime: AnalysisRegime,
    active_span: f64,
) -> RawCandidate {
    let spec = PairSpec {
        start_sec,
        end_sec,
        start_beat: None,
        end_beat: None,
        regime,
        phase_match: true,
        active_span,
    };
    build_raw_pair(feat, spec)
}

fn collect_continuous_edge_pairs(
    feat: &ExtractedFeatures,
    regime: AnalysisRegime,
    bounds: EdgeBounds,
    duration: f64,
    out: &mut Vec<RawCandidate>,
) {
    let steps = 6usize;
    let open_span = (bounds.open_limit - bounds.active_start).max(0.0);
    let close_span = (bounds.active_end - bounds.close_limit).max(0.0);

    for si in 0..steps {
        let s_t = (bounds.active_start + open_span * (si as f64 / (steps - 1) as f64))
            .clamp(0.0, duration);
        for ei in 0..steps {
            let e_t = (bounds.close_limit + close_span * (ei as f64 / (steps - 1) as f64))
                .clamp(s_t, duration);
            if e_t - s_t < bounds.min_span {
                continue;
            }
            out.push(unaligned_pair(feat, s_t, e_t, regime, bounds.active_span));
        }
    }

    if out.is_empty() && bounds.active_end > bounds.active_start + 0.05 {
        out.push(unaligned_pair(
            feat,
            bounds.active_start,
            bounds.active_end,
            regime,
            bounds.active_span,
        ));
    }
}

pub(super) fn discover_tail_foldback_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    active_start: f64,
    active_end: f64,
    duration: f64,
) -> Vec<RawCandidate> {
    let body_end = estimate_musical_body_end(feat, active_start, active_end);
    let active_span = (body_end - active_start).max(1e-3);
    let bpb = rhythm.beats_per_bar.max(1) as usize;
    let mut pool = Vec::new();

    let metered =
        rhythm.regime != AnalysisRegime::BeatlessContinuous && rhythm.beat_times.len() >= 4;
    if metered {
        let first_beat = rhythm
            .beat_times
            .iter()
            .position(|&t| t >= active_start - 0.05)
            .unwrap_or(0);
        let max_sb = (first_beat + bpb).min(rhythm.beat_times.len() - 1);

        for sb in first_beat..=max_sb {
            let s_t = rhythm.beat_times[sb].clamp(0.0, duration);
            if s_t > active_start + (active_span * 0.15).min(4.0) {
                break;
            }
            for (eb, &e_t) in rhythm.beat_times.iter().enumerate().skip(sb + 1) {
                if !(eb - sb).is_multiple_of(bpb)
                    || e_t < active_start + active_span * 0.70
                    || e_t > active_end + 0.05
                {
                    continue;
                }
                let mut cand = build_raw_pair(
                    feat,
                    PairSpec {
                        start_sec: s_t,
                        end_sec: e_t.min(duration),
                        start_beat: Some(sb),
                        end_beat: Some(eb),
                        regime: rhythm.regime,
                        phase_match: true,
                        active_span,
                    },
                );
                let dist = (e_t - body_end).abs() / active_span.max(1.0);
                cand.musical_score =
                    (cand.musical_score + 0.25 * (1.0 - dist.min(1.0))).clamp(0.0, 1.0);
                pool.push(cand);
            }
        }
    }

    if body_end > active_start + 0.2 {
        pool.push(unaligned_pair(
            feat,
            active_start,
            body_end,
            rhythm.regime,
            active_span,
        ));
    }
    if active_end > body_end + 0.15 {
        pool.push(unaligned_pair(
            feat,
            active_start,
            active_end,
            rhythm.regime,
            (active_end - active_start).max(1e-3),
        ));
    }

    pool.sort_by(|a, b| b.musical_score.total_cmp(&a.musical_score));
    pool.truncate(24);
    pool
}

fn build_raw_pair(feat: &ExtractedFeatures, spec: PairSpec) -> RawCandidate {
    let fps = feat.frames_per_sec.max(1.0);
    let n_frames = feat.frames.len();
    let fi = ((spec.start_sec * fps).round() as usize).min(n_frames.saturating_sub(1));
    let fj = ((spec.end_sec * fps).round() as usize).min(n_frames.saturating_sub(1));

    let (harmony, timbre, rms_match) = if n_frames > 0 {
        let a = &feat.frames[fi];
        let b = &feat.frames[fj];
        let h = chroma_cosine(&a.cens_chroma, &b.cens_chroma);
        let t = mfcc_similarity(&a.mfcc, &b.mfcc);
        let rm = (-((a.rms_db - b.rms_db).abs() as f64) / 8.0).exp();
        (h, t, rm)
    } else {
        (0.7, 0.7, 0.8)
    };

    let duration_sec = (spec.end_sec - spec.start_sec).max(0.0);
    let coverage = (duration_sec / spec.active_span.max(1e-3)).clamp(0.0, 1.0);
    let rhythm_score = if spec.phase_match { 1.0 } else { 0.45 };
    let recurrence = (0.5 * harmony + 0.5 * timbre).clamp(0.0, 1.0);
    let musical_score =
        (0.28 * harmony + 0.22 * timbre + 0.20 * rms_match + 0.18 * rhythm_score + 0.12 * coverage)
            .clamp(0.0, 1.0);

    RawCandidate {
        start_sec: spec.start_sec,
        end_sec: spec.end_sec,
        start_beat: spec.start_beat,
        end_beat: spec.end_beat,
        regime: spec.regime,
        musical_score,
        harmony,
        timbre,
        recurrence,
        rhythm: rhythm_score,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 0.0,
        duration_sec,
        is_percussive: spec.regime == AnalysisRegime::Metered,
    }
}

fn mfcc_similarity(a: &[f32], b: &[f32]) -> f64 {
    let mut dist_sq = 0.0f64;
    for (&x, &y) in a.iter().skip(1).zip(b.iter().skip(1)) {
        let d = (x - y) as f64;
        dist_sq += d * d;
    }
    (-dist_sq.sqrt() / 18.0).exp().clamp(0.0, 1.0)
}
