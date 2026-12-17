use super::bounds::BodyBounds;
use super::dj_wrap_plan::planned_dj_wrap_bars_and_sec;
use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::{ExtractedFeatures, NUM_MFCC, chroma_cosine};
use crate::dsp::math::quantile_in_place;
use crate::dsp::rhythm::RhythmAnalysis;
use crate::dsp::types::AnalysisRegime;

const WINDOW_MIN_SEC: f64 = 0.25;
const WINDOW_MAX_SEC: f64 = 0.65;
const WINDOW_SAMPLES: usize = 7;
const TRAJ_STEPS: usize = 4;

#[derive(Clone, Copy)]
pub(super) struct PairSpec {
    pub start_sec: f64,
    pub end_sec: f64,
    pub start_beat: Option<usize>,
    pub end_beat: Option<usize>,
    pub regime: AnalysisRegime,
    pub phase_match: bool,
    pub downbeat_start: bool,
    pub phrase_aligned: bool,
    pub active_span: f64,
}

pub(super) struct TrackContext<'a> {
    pub feat: &'a ExtractedFeatures,
    pub body: BodyBounds,
    pub duration: f64,
    pub win_sec: f64,
    pub bar_sec: f64,
    pub track_is_percussive: bool,
}

impl<'a> TrackContext<'a> {
    pub(super) fn new(
        feat: &'a ExtractedFeatures,
        rhythm: &RhythmAnalysis,
        body: BodyBounds,
        duration: f64,
    ) -> Self {
        let (beat_sec, bar_sec) = if rhythm.bpm.is_finite() && rhythm.bpm > 20.0 {
            let bs = 60.0 / rhythm.bpm;
            (bs, bs * rhythm.beats_per_bar.max(1) as f64)
        } else {
            (0.5, 0.0)
        };
        let win_sec = (beat_sec * 0.75).clamp(WINDOW_MIN_SEC, WINDOW_MAX_SEC);
        let track_is_percussive =
            rhythm.regime == AnalysisRegime::Metered && has_crisp_percussive_onsets(feat);
        Self {
            feat,
            body,
            duration,
            win_sec,
            bar_sec,
            track_is_percussive,
        }
    }
}

pub(super) fn unaligned_pair(
    ctx: &TrackContext<'_>,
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
        downbeat_start: false,
        phrase_aligned: false,
        active_span,
    };
    build_raw_pair(ctx, spec)
}

pub(super) fn build_raw_pair(ctx: &TrackContext<'_>, spec: PairSpec) -> RawCandidate {
    let feat = ctx.feat;
    let duration_sec = (spec.end_sec - spec.start_sec).max(0.0);
    let (harmony, timbre, rms_match, traj_sim, rms_start, rms_end) = if !feat.frames.is_empty() {
        let win = ctx.win_sec;
        let pre_end = sample_window_stats(feat, (spec.end_sec - win).max(0.0), spec.end_sec);
        let at_start = sample_window_stats(
            feat,
            spec.start_sec,
            (spec.start_sec + win).min(ctx.duration),
        );
        let post_end_avail = ctx.duration - spec.end_sec >= win * 0.4;
        let pre_start_avail = spec.start_sec >= win * 0.4;

        let (h_a, t_a, r_a) = if post_end_avail {
            let post_end =
                sample_window_stats(feat, spec.end_sec, (spec.end_sec + win).min(ctx.duration));
            compare_windows(&post_end, &at_start)
        } else {
            compare_windows(&pre_end, &at_start)
        };

        let (h_b, t_b, r_b) = if pre_start_avail {
            let pre_start =
                sample_window_stats(feat, (spec.start_sec - win).max(0.0), spec.start_sec);
            compare_windows(&pre_end, &pre_start)
        } else {
            (h_a, t_a, r_a)
        };

        let boundary_h = 0.55 * h_a + 0.45 * h_b;
        let boundary_t = 0.55 * t_a + 0.45 * t_b;
        let boundary_r = 0.55 * r_a + 0.45 * r_b;

        // Compare the exact planned multi-bar overlap trajectory `[end - wrap .. end]` against
        // `[start .. start + wrap]` so chord progressions and energy contours align bar-for-bar.
        let (_, traj_span) = planned_dj_wrap_bars_and_sec(duration_sec, ctx.bar_sec, spec.regime);
        let (th, tt, tr) = if traj_span >= 0.8 {
            compare_overlap_trajectory(feat, spec.start_sec, spec.end_sec, traj_span)
        } else {
            (boundary_h, boundary_t, boundary_r)
        };
        let h = 0.45 * boundary_h + 0.55 * th;
        let t = 0.45 * boundary_t + 0.55 * tt;
        let r = 0.45 * boundary_r + 0.55 * tr;
        let t_sim = (0.50 * th + 0.35 * tt + 0.15 * tr).clamp(0.0, 1.0);
        (h, t, r, t_sim, at_start.rms_db, pre_end.rms_db)
    } else {
        (0.7, 0.7, 0.8, 0.7, -18.0, -18.0)
    };

    let mid_vocal_cut = compute_boundary_vocal_risk(feat, spec.start_sec, spec.end_sec);
    let quiet_floor = ctx.body.p85_rms_db - 13.0;
    let quiet_start_deficit = (quiet_floor - rms_start).max(0.0) as f64;
    let quiet_end_deficit = (quiet_floor - rms_end).max(0.0) as f64;
    let quiet_edge_pen = ((quiet_start_deficit + quiet_end_deficit) / 36.0).clamp(0.0, 0.34);
    let rms_jump_db = (rms_start - rms_end).abs() as f64;
    let energy_jump_pen = ((rms_jump_db - 3.5).max(0.0) / 12.0).clamp(0.0, 0.24);
    let seam_penalty = (quiet_edge_pen + energy_jump_pen).clamp(0.0, 0.45);

    let coverage = (duration_sec / spec.active_span.max(1e-3)).clamp(0.0, 1.0);
    let rhythm_base: f64 = if spec.phase_match { 0.90 } else { 0.42 };
    let rhythm_bonus =
        if spec.downbeat_start { 0.06 } else { 0.0 } + if spec.phrase_aligned { 0.04 } else { 0.0 };
    let rhythm_score = (rhythm_base + rhythm_bonus).clamp(0.0, 1.0);
    let recurrence = traj_sim;
    let musical_score =
        (0.32 * harmony + 0.26 * timbre + 0.20 * rms_match + 0.18 * rhythm_score + 0.04 * coverage)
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
        seam_penalty,
        mid_vocal_cut,
        vocal_hook_match: 0.0,
        duration_sec,
        is_percussive: ctx.track_is_percussive,
    }
}

struct WindowStats {
    chroma: [f32; 12],
    mfcc: [f32; NUM_MFCC],
    rms_db: f32,
}

fn sample_window_stats(feat: &ExtractedFeatures, t0: f64, t1: f64) -> WindowStats {
    let fps = feat.frames_per_sec.max(1.0);
    let n_frames = feat.frames.len();
    let mut chroma = [0.0f64; 12];
    let mut mfcc = [0.0f64; NUM_MFCC];
    let mut rms_sum = 0.0f64;
    let span = (t1 - t0).max(0.0);

    for i in 0..WINDOW_SAMPLES {
        let u = (i as f64 + 0.5) / WINDOW_SAMPLES as f64;
        let t = t0 + u * span;
        let idx = ((t * fps).round() as usize).min(n_frames.saturating_sub(1));
        let fr = &feat.frames[idx];
        for (acc, &c) in chroma.iter_mut().zip(&fr.cens_chroma) {
            if c.is_finite() {
                *acc += c as f64;
            }
        }
        for (acc, &m) in mfcc.iter_mut().zip(&fr.mfcc) {
            if m.is_finite() {
                *acc += m as f64;
            }
        }
        if fr.rms_db.is_finite() {
            rms_sum += fr.rms_db as f64;
        }
    }

    let inv = 1.0 / WINDOW_SAMPLES as f64;
    let mut out_chroma = [0.0f32; 12];
    for (dst, src) in out_chroma.iter_mut().zip(chroma) {
        *dst = (src * inv) as f32;
    }
    let mut out_mfcc = [0.0f32; NUM_MFCC];
    for (dst, src) in out_mfcc.iter_mut().zip(mfcc) {
        *dst = (src * inv) as f32;
    }
    WindowStats {
        chroma: out_chroma,
        mfcc: out_mfcc,
        rms_db: (rms_sum * inv) as f32,
    }
}

fn compare_overlap_trajectory(
    feat: &ExtractedFeatures,
    start_sec: f64,
    end_sec: f64,
    span_sec: f64,
) -> (f64, f64, f64) {
    let step = span_sec / TRAJ_STEPS as f64;
    let tail_origin = (end_sec - span_sec).max(0.0);
    let mut h_sum = 0.0f64;
    let mut t_sum = 0.0f64;
    let mut r_sum = 0.0f64;
    for k in 0..TRAJ_STEPS {
        let off = k as f64 * step;
        let a = sample_window_stats(feat, tail_origin + off, tail_origin + off + step);
        let b = sample_window_stats(feat, start_sec + off, start_sec + off + step);
        let (h, t, r) = compare_windows(&a, &b);
        h_sum += h;
        t_sum += t;
        r_sum += r;
    }
    let inv = 1.0 / TRAJ_STEPS as f64;
    (h_sum * inv, t_sum * inv, r_sum * inv)
}

fn compare_windows(a: &WindowStats, b: &WindowStats) -> (f64, f64, f64) {
    let h = chroma_cosine(&a.chroma, &b.chroma);
    let t = mfcc_similarity(&a.mfcc, &b.mfcc);
    let r = (-((a.rms_db - b.rms_db).abs() as f64) / 6.5).exp();
    (h, t, r)
}

fn compute_boundary_vocal_risk(feat: &ExtractedFeatures, start_sec: f64, end_sec: f64) -> f64 {
    if feat.frames.is_empty() || feat.frames_per_sec <= 0.0 {
        return 0.0;
    }
    let risk_s = local_vocal_cut_mask(feat, start_sec);
    let risk_e = local_vocal_cut_mask(feat, end_sec);
    risk_s.max(risk_e).clamp(0.0, 1.0)
}

fn local_vocal_cut_mask(feat: &ExtractedFeatures, center_sec: f64) -> f64 {
    let fps = feat.frames_per_sec;
    let n = feat.frames.len();
    let lo = (((center_sec - 0.18).max(0.0) * fps).floor() as usize).min(n - 1);
    let hi = (((center_sec + 0.18).max(0.0) * fps).ceil() as usize).min(n - 1);
    let mut sum = 0.0f64;
    let mut peak = 0.0f64;
    let count = (hi - lo + 1) as f64;
    for fr in &feat.frames[lo..=hi] {
        let v = if fr.vocal_cut_mask.is_finite() {
            fr.vocal_cut_mask.clamp(0.0, 1.0) as f64
        } else {
            0.0
        };
        sum += v;
        peak = peak.max(v);
    }
    0.65 * peak + 0.35 * (sum / count)
}

fn has_crisp_percussive_onsets(feat: &ExtractedFeatures) -> bool {
    if feat.odf_mel_raw.len() < 16 {
        return true;
    }
    let mut vals: Vec<f64> = feat
        .odf_mel_raw
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    if vals.len() < 16 {
        return true;
    }
    let mean = vals.iter().sum::<f64>() / vals.len() as f64;
    let p95 = quantile_in_place(&mut vals, 0.95).unwrap_or(0.0);
    p95 / (mean + 1e-6) >= 3.8
}

fn mfcc_similarity(a: &[f32], b: &[f32]) -> f64 {
    let mut dist_sq = 0.0f64;
    for (&x, &y) in a.iter().skip(1).zip(b.iter().skip(1)) {
        let d = (x - y) as f64;
        dist_sq += d * d;
    }
    (-dist_sq.sqrt() / 16.0).exp().clamp(0.0, 1.0)
}
