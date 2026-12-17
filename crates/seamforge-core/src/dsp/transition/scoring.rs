use std::sync::atomic::AtomicBool;

use super::analyze::TrackSummary;
use super::{TransitionCandidate, TransitionStyle};
use crate::dsp::math::check_cancelled;
use crate::error::AppError;

const MAX_TRANSITION_CANDIDATES: usize = 6;
const MIN_OVERLAP_SEC: f64 = 0.5;
const FALLBACK_OVERLAP_SEC: f64 = 4.0;
const OVERLAP_SAMPLE_POINTS: usize = 32;

pub(super) struct PairScoringContext<'a> {
    pub sum_a: &'a TrackSummary,
    pub sum_b: &'a TrackSummary,
    pub style: TransitionStyle,
    pub target_bpm: Option<f64>,
    pub speed_ratio_b: f64,
    pub pitch_shift_b: i8,
    pub eff_camelot_dist: u8,
    pub tempo_score: f32,
}

pub(super) struct ScoredPair {
    pub exit_a_sec: f64,
    pub entry_b_sec: f64,
    pub overlap_sec: f64,
    pub overlap_bars: u32,
    pub confidence: f32,
    pub harmonic_compatibility: f32,
    pub vocal_clash_risk: f32,
    pub tempo_match_score: f32,
}

struct OverlapWindow {
    exit_a: f64,
    entry_b: f64,
    overlap_a: f64,
    overlap_b: f64,
    bars: u32,
    base_bars: u32,
    bar_aligned: bool,
}

pub(super) fn discover_and_score_pairs(
    ctx: &PairScoringContext<'_>,
    base_bars: u32,
    cancel: &AtomicBool,
) -> Result<Vec<ScoredPair>, AppError> {
    let overlap_options = build_overlap_options(ctx.sum_a, ctx.sum_b, base_bars);
    let mut scored = Vec::new();

    for (bars, overlap_a) in overlap_options {
        check_cancelled(cancel)?;
        let overlap_b = (overlap_a * ctx.speed_ratio_b).min(ctx.sum_b.duration * 0.85);
        let cues_a = collect_exit_cues(ctx.sum_a, overlap_a);
        let cues_b = collect_entry_cues(ctx.sum_b, overlap_b);

        for &(exit_a, a_aligned) in &cues_a {
            for &(entry_b, b_aligned) in &cues_b {
                let win = OverlapWindow {
                    exit_a,
                    entry_b,
                    overlap_a,
                    overlap_b,
                    bars,
                    base_bars,
                    bar_aligned: a_aligned && b_aligned,
                };
                scored.push(score_pair(ctx, &win));
            }
        }
    }

    scored.sort_by(|x, y| y.confidence.total_cmp(&x.confidence));
    Ok(scored)
}

pub(super) fn select_diverse_candidates(
    ctx: &PairScoringContext<'_>,
    scored: Vec<ScoredPair>,
) -> Vec<TransitionCandidate> {
    let mut selected: Vec<TransitionCandidate> = Vec::with_capacity(MAX_TRANSITION_CANDIDATES);

    for pair in scored {
        let duplicate = selected.iter().any(|kept| {
            (kept.exit_a_sec - pair.exit_a_sec).abs() < 1.5
                && (kept.entry_b_sec - pair.entry_b_sec).abs() < 1.5
                && kept.overlap_bars == pair.overlap_bars
        });
        if duplicate {
            continue;
        }
        selected.push(TransitionCandidate {
            id: selected.len() + 1,
            exit_a_sec: pair.exit_a_sec,
            entry_b_sec: pair.entry_b_sec,
            overlap_sec: pair.overlap_sec,
            overlap_bars: pair.overlap_bars,
            style: ctx.style,
            target_bpm: ctx.target_bpm,
            speed_ratio_b: ctx.speed_ratio_b,
            pitch_shift_b: ctx.pitch_shift_b,
            confidence: pair.confidence,
            harmonic_compatibility: pair.harmonic_compatibility,
            camelot_distance: ctx.eff_camelot_dist,
            vocal_clash_risk: pair.vocal_clash_risk,
            tempo_match_score: pair.tempo_match_score,
        });
        if selected.len() >= MAX_TRANSITION_CANDIDATES {
            break;
        }
    }

    if selected.is_empty() {
        let min_dur = ctx.sum_a.duration.min(ctx.sum_b.duration);
        let overlap_sec = (min_dur * 0.4).clamp(1e-6, FALLBACK_OVERLAP_SEC);
        selected.push(TransitionCandidate {
            id: 1,
            exit_a_sec: (ctx.sum_a.duration - overlap_sec).max(0.0),
            entry_b_sec: 0.0,
            overlap_sec,
            overlap_bars: 4,
            style: ctx.style,
            target_bpm: ctx.target_bpm,
            speed_ratio_b: ctx.speed_ratio_b,
            pitch_shift_b: ctx.pitch_shift_b,
            confidence: 55.0,
            harmonic_compatibility: camelot_compatibility_score(ctx.eff_camelot_dist),
            camelot_distance: ctx.eff_camelot_dist,
            vocal_clash_risk: 0.0,
            tempo_match_score: ctx.tempo_score,
        });
    }

    selected
}

fn build_overlap_options(
    sum_a: &TrackSummary,
    sum_b: &TrackSummary,
    base_bars: u32,
) -> Vec<(u32, f64)> {
    let min_dur = sum_a.duration.min(sum_b.duration);
    let max_fit_sec = (min_dur * 0.75).max(1e-6);
    let min_overlap = MIN_OVERLAP_SEC.min(max_fit_sec);
    let Some(bpm_a) = sum_a.bpm else {
        let dur = FALLBACK_OVERLAP_SEC.min(max_fit_sec).max(min_overlap);
        return vec![(base_bars, dur)];
    };

    let bar_sec = (60.0 / bpm_a) * sum_a.beats_per_bar as f64;
    let mut bar_choices = vec![
        base_bars,
        (base_bars / 2).max(2),
        (base_bars * 2).min(32),
        4,
        2,
    ];
    bar_choices.sort_unstable();
    bar_choices.dedup();

    let mut options: Vec<(u32, f64)> = bar_choices
        .into_iter()
        .filter_map(|bars| {
            let sec = bars as f64 * bar_sec;
            (sec >= min_overlap && sec <= max_fit_sec).then_some((bars, sec))
        })
        .collect();

    if options.is_empty() {
        let clamped = max_fit_sec.min(min_dur * 0.5).max(1e-6);
        options.push((2, clamped));
    }
    options
}

fn collect_exit_cues(track: &TrackSummary, overlap_sec: f64) -> Vec<(f64, bool)> {
    let max_exit = (track.duration - overlap_sec).max(0.0);
    let min_exit = if max_exit > track.duration * 0.55 {
        track.duration * 0.55
    } else {
        (max_exit * 0.40).max(0.0)
    };
    let mut cues: Vec<(f64, bool)> = downbeat_times(track)
        .into_iter()
        .filter(|&t| t >= min_exit && t <= max_exit)
        .map(|t| (t, true))
        .collect();

    if cues.is_empty() {
        let span = (max_exit - min_exit).max(0.0);
        for i in 0..4 {
            cues.push((min_exit + span * (i as f64 / 3.0), false));
        }
    }
    thin_cues(cues, 8)
}

fn collect_entry_cues(track: &TrackSummary, overlap_sec: f64) -> Vec<(f64, bool)> {
    let max_entry = (track.duration * 0.40).min((track.duration - overlap_sec).max(0.0));
    let mut cues: Vec<(f64, bool)> = downbeat_times(track)
        .into_iter()
        .filter(|&t| t >= 0.0 && t <= max_entry)
        .map(|t| (t, true))
        .collect();

    if cues.is_empty() {
        for i in 0..4 {
            cues.push((max_entry * (i as f64 / 3.0), false));
        }
    }
    thin_cues(cues, 8)
}

fn downbeat_times(track: &TrackSummary) -> Vec<f64> {
    if track.beat_times.is_empty() {
        return Vec::new();
    }
    let step = track.beats_per_bar.max(1) as usize;
    let start = track.downbeat_offset % step;
    track
        .beat_times
        .iter()
        .skip(start)
        .step_by(step)
        .copied()
        .collect()
}

fn thin_cues(cues: Vec<(f64, bool)>, max_count: usize) -> Vec<(f64, bool)> {
    if cues.len() <= max_count {
        return cues;
    }
    let last = cues.len() - 1;
    (0..max_count)
        .map(|i| cues[(i * last) / (max_count - 1)])
        .collect()
}

fn score_pair(ctx: &PairScoringContext<'_>, win: &OverlapWindow) -> ScoredPair {
    let vocal_clash = compute_vocal_clash(ctx.sum_a, ctx.sum_b, win);
    let chroma_sim = compute_overlap_chroma_sim(ctx.sum_a, ctx.sum_b, win, ctx.pitch_shift_b);
    let camelot_score = camelot_compatibility_score(ctx.eff_camelot_dist);
    let harmonic = (0.62 * camelot_score + 0.38 * chroma_sim).clamp(0.0, 1.0);
    let energy_score = compute_energy_contour_score(ctx.sum_a, ctx.sum_b, win);
    let phase_score = if win.bar_aligned { 1.0f32 } else { 0.62f32 };
    let bars_pref = if win.bars == win.base_bars {
        0.04f32
    } else {
        0.0f32
    };

    let raw = (0.26 * harmonic
        + 0.22 * ctx.tempo_score
        + 0.26 * (1.0 - vocal_clash)
        + 0.14 * energy_score
        + 0.12 * phase_score
        + bars_pref)
        .clamp(0.0, 1.0);

    ScoredPair {
        exit_a_sec: win.exit_a,
        entry_b_sec: win.entry_b,
        overlap_sec: win.overlap_a,
        overlap_bars: win.bars,
        confidence: (raw * 100.0).clamp(0.0, 100.0),
        harmonic_compatibility: harmonic,
        vocal_clash_risk: vocal_clash,
        tempo_match_score: ctx.tempo_score,
    }
}

fn camelot_compatibility_score(dist: u8) -> f32 {
    match dist {
        0 => 1.0,
        1 => 0.90,
        2 => 0.72,
        3 => 0.48,
        4 => 0.28,
        _ => 0.15,
    }
}

fn compute_vocal_clash(sum_a: &TrackSummary, sum_b: &TrackSummary, win: &OverlapWindow) -> f32 {
    if sum_a.svad.is_empty() || sum_b.svad.is_empty() {
        return 0.0;
    }
    let mut acc = 0.0f32;
    for i in 0..OVERLAP_SAMPLE_POINTS {
        let u = (i as f64 + 0.5) / OVERLAP_SAMPLE_POINTS as f64;
        let va = sample_series(
            &sum_a.svad,
            sum_a.frames_per_sec,
            win.exit_a + u * win.overlap_a,
        );
        let vb = sample_series(
            &sum_b.svad,
            sum_b.frames_per_sec,
            win.entry_b + u * win.overlap_b,
        );
        acc += va.clamp(0.0, 1.0) * vb.clamp(0.0, 1.0);
    }
    (acc / OVERLAP_SAMPLE_POINTS as f32).clamp(0.0, 1.0)
}

fn compute_overlap_chroma_sim(
    sum_a: &TrackSummary,
    sum_b: &TrackSummary,
    win: &OverlapWindow,
    pitch_shift_b: i8,
) -> f32 {
    if sum_a.chroma.is_empty() || sum_b.chroma.is_empty() {
        return 0.5;
    }
    let mean_a = mean_chroma_over_span(sum_a, win.exit_a, win.overlap_a);
    let mean_b = mean_chroma_over_span(sum_b, win.entry_b, win.overlap_b);
    let shift = pitch_shift_b.rem_euclid(12) as usize;
    let (mut dot, mut norm_a, mut norm_b) = (0.0f64, 0.0f64, 0.0f64);
    for pc in 0..12 {
        let a = mean_a[pc];
        let b = mean_b[(pc + 12 - shift) % 12];
        dot += a * b;
        norm_a += a * a;
        norm_b += b * b;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 1e-12 {
        0.5
    } else {
        (dot / denom).clamp(0.0, 1.0) as f32
    }
}

fn mean_chroma_over_span(track: &TrackSummary, start_sec: f64, span_sec: f64) -> [f64; 12] {
    let mut acc = [0.0f64; 12];
    for i in 0..OVERLAP_SAMPLE_POINTS {
        let u = (i as f64 + 0.5) / OVERLAP_SAMPLE_POINTS as f64;
        let idx = time_to_index(
            track.chroma.len(),
            track.frames_per_sec,
            start_sec + u * span_sec,
        );
        for (dst, &v) in acc.iter_mut().zip(&track.chroma[idx]) {
            if v.is_finite() && v > 0.0 {
                *dst += v as f64;
            }
        }
    }
    acc
}

fn compute_energy_contour_score(
    sum_a: &TrackSummary,
    sum_b: &TrackSummary,
    win: &OverlapWindow,
) -> f32 {
    if sum_a.rms_db.is_empty() || sum_b.rms_db.is_empty() {
        return 0.7;
    }
    let half_a = win.overlap_a * 0.5;
    let half_b = win.overlap_b * 0.5;
    let a_first = mean_rms(sum_a, win.exit_a, half_a);
    let a_second = mean_rms(sum_a, win.exit_a + half_a, half_a);
    let b_first = mean_rms(sum_b, win.entry_b, half_b);
    let b_second = mean_rms(sum_b, win.entry_b + half_b, half_b);

    let a_trend = ((a_first - a_second + 3.0) / 9.0).clamp(0.0, 1.0);
    let b_trend = ((b_second - b_first + 3.0) / 9.0).clamp(0.0, 1.0);
    // Reward matched energy levels across the overlap so quiet intro/outro gaps don't win.
    let level_match = (-((a_first - b_second).abs() / 10.0)).exp().clamp(0.0, 1.0);
    let active_a = ((a_first + 42.0) / 24.0).clamp(0.0, 1.0);
    let active_b = ((b_second + 42.0) / 24.0).clamp(0.0, 1.0);
    (0.40 * (0.5 * (a_trend + b_trend)) + 0.35 * level_match + 0.25 * active_a.min(active_b))
        .clamp(0.0, 1.0)
}

fn mean_rms(track: &TrackSummary, start_sec: f64, span_sec: f64) -> f32 {
    let mut sum = 0.0f32;
    for i in 0..8 {
        let u = (i as f64 + 0.5) / 8.0;
        sum += sample_series(
            &track.rms_db,
            track.frames_per_sec,
            start_sec + u * span_sec,
        );
    }
    sum / 8.0
}

fn sample_series(series: &[f32], fps: f64, time_sec: f64) -> f32 {
    let val = series[time_to_index(series.len(), fps, time_sec)];
    if val.is_finite() { val } else { 0.0 }
}

fn time_to_index(len: usize, fps: f64, time_sec: f64) -> usize {
    if len == 0 {
        return 0;
    }
    ((time_sec.max(0.0) * fps).round() as usize).min(len - 1)
}
