use super::bounds::BodyBounds;
use super::score_pair::{PairSpec, TrackContext, build_raw_pair, unaligned_pair};
use super::types::FullLoopRawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::AnalysisRegime;

pub(super) fn discover_tail_foldback_candidates(
    feat: &ExtractedFeatures,
    rhythm: &RhythmAnalysis,
    active_start: f64,
    active_end: f64,
    body: BodyBounds,
    duration: f64,
) -> Vec<FullLoopRawCandidate> {
    let body_end = body.body_end;
    let active_span = (body_end - active_start).max(1e-3);
    let bpb = rhythm.beats_per_bar.max(1) as usize;
    let downbeat_mod = rhythm.downbeat_offset % bpb;
    let ctx = TrackContext::new(feat, rhythm, body, duration);
    let mut pool = Vec::new();

    let metered =
        rhythm.regime != AnalysisRegime::BeatlessContinuous && rhythm.beat_times.len() >= 4;
    if metered {
        let bar_sec = (60.0 / rhythm.bpm.max(20.0)) * bpb as f64;
        let start_search_limit = (body.body_start + bar_sec)
            .min(active_start + (active_span * 0.18).max(bar_sec).min(10.0));
        let end_search_min = (body_end - 2.0 * bar_sec)
            .min(active_start + active_span * 0.72)
            .max(active_start + active_span * 0.62);

        let first_beat = rhythm
            .beat_times
            .iter()
            .position(|&t| t >= active_start - 0.05)
            .unwrap_or(0);

        for (sb, &s_raw) in rhythm.beat_times.iter().enumerate().skip(first_beat) {
            let s_t = s_raw.clamp(0.0, duration);
            if s_t > start_search_limit + 0.05 {
                break;
            }
            let downbeat_start = (sb % bpb) == downbeat_mod;
            for (eb, &e_raw) in rhythm.beat_times.iter().enumerate().skip(sb + 1) {
                let e_t = e_raw.min(duration);
                if !(eb - sb).is_multiple_of(bpb) || e_t < end_search_min || e_t > active_end + 0.05
                {
                    continue;
                }
                let bars = (eb - sb) / bpb;
                let mut cand = build_raw_pair(
                    &ctx,
                    PairSpec {
                        start_sec: s_t,
                        end_sec: e_t,
                        start_beat: Some(sb),
                        end_beat: Some(eb),
                        regime: rhythm.regime,
                        phase_match: true,
                        downbeat_start,
                        phrase_aligned: bars >= 4 && bars.is_multiple_of(4),
                        active_span,
                    },
                );
                let dist = (e_t - body_end).abs() / (2.0 * bar_sec).max(1.0);
                let start_dist = (s_t - body.body_start).abs() / bar_sec.max(1.0);
                let body_prox = 0.22 * (1.0 - dist.min(1.0)) + 0.08 * (1.0 - start_dist.min(1.0));
                cand.musical_score = (cand.musical_score + body_prox).clamp(0.0, 1.0);
                pool.push(cand);
            }
        }
    }

    if body_end > body.body_start + 0.2 {
        pool.push(unaligned_pair(
            &ctx,
            body.body_start,
            body_end,
            rhythm.regime,
            active_span,
        ));
    }
    if body_end > active_start + 0.2 && (body.body_start - active_start).abs() > 0.15 {
        pool.push(unaligned_pair(
            &ctx,
            active_start,
            body_end,
            rhythm.regime,
            active_span,
        ));
    }
    if active_end > body_end + 0.15 {
        pool.push(unaligned_pair(
            &ctx,
            active_start,
            active_end,
            rhythm.regime,
            (active_end - active_start).max(1e-3),
        ));
    }

    pool.sort_by(|a, b| {
        let sa = a.musical_score - a.seam_penalty - 0.30 * a.mid_vocal_cut;
        let sb = b.musical_score - b.seam_penalty - 0.30 * b.mid_vocal_cut;
        sb.total_cmp(&sa)
    });
    pool.truncate(28);
    pool.into_iter()
        .map(|raw| FullLoopRawCandidate {
            raw,
            from_ssm: false,
        })
        .collect()
}
