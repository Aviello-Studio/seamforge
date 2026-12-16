use crate::dsp::key::{MusicalKey, camelot_distance};
use crate::dsp::stretch::{MAX_SPEED_RATIO, MIN_SPEED_RATIO};

use super::analyze::TrackProfile;
use super::{MashupCandidate, MashupRole, align_bpm_octave};

const MAX_CANDIDATES: usize = 6;
const IDEAL_SPECTRUM: [f32; 4] = [0.28, 0.28, 0.26, 0.18];

pub(super) struct CandidateQuery {
    pub(super) role: MashupRole,
    pub(super) target_bpm: f64,
    pub(super) speed_a: f64,
    pub(super) speed_b: f64,
    pub(super) shift_a: i8,
    pub(super) shift_b: i8,
    pub(super) bar_off: i32,
    pub(super) recommended_role: MashupRole,
}

pub(super) fn resolve_tempo_for_role(
    bpm_a: Option<f64>,
    bpm_b: Option<f64>,
    role: MashupRole,
    allow_tempo_match: bool,
) -> (f64, f64, f64) {
    if !allow_tempo_match {
        let target = bpm_a.or(bpm_b).unwrap_or(120.0);
        return (round_tenth(target), 1.0, 1.0);
    }
    let (Some(a), Some(b)) = (bpm_a, bpm_b) else {
        let target = bpm_a.or(bpm_b).unwrap_or(120.0);
        return (round_tenth(target), 1.0, 1.0);
    };
    let b_eff = align_bpm_octave(b, a);
    let natural_ratio = a / b_eff;
    let target = match role {
        MashupRole::ABeatBVocal if (0.75..=1.35).contains(&natural_ratio) => a,
        MashupRole::BBeatAVocal if (0.75..=1.35).contains(&(1.0 / natural_ratio)) => b_eff,
        _ => (a * b_eff).sqrt(),
    };
    let target_rounded = round_tenth(target.clamp(50.0, 220.0));
    let speed_a = (target_rounded / a).clamp(MIN_SPEED_RATIO, MAX_SPEED_RATIO);
    let speed_b = (target_rounded / b_eff).clamp(MIN_SPEED_RATIO, MAX_SPEED_RATIO);
    (target_rounded, speed_a, speed_b)
}

pub(super) fn score_candidate(
    prof_a: &TrackProfile,
    prof_b: &TrackProfile,
    q: CandidateQuery,
) -> MashupCandidate {
    let bpb = prof_a.beats_per_bar.max(1);
    let bar_sec = (60.0 / q.target_bpm.max(20.0)) * bpb as f64;
    let db_a = prof_a.downbeat_time_sec / q.speed_a;
    let db_b = prof_b.downbeat_time_sec / q.speed_b;
    let offset_b_sec = (db_a - db_b) + q.bar_off as f64 * bar_sec;

    let metrics = compute_overlap_metrics(prof_a, prof_b, &q, bpb);
    let total_shift = (q.shift_a.abs() + q.shift_b.abs()) as f32;
    let shift_penalty = (1.0 - 0.025 * total_shift).clamp(0.75, 1.0);
    let role_bonus = if q.role == q.recommended_role {
        1.0
    } else {
        0.96
    };

    let raw_mash = 100.0
        * (0.38 * metrics.harmonic
            + 0.22 * metrics.rhythm
            + 0.20 * metrics.spectral_balance
            + 0.20 * (1.0 - metrics.vocal_clash))
        * shift_penalty
        * role_bonus;

    MashupCandidate {
        id: 0,
        role: q.role,
        target_bpm: q.target_bpm,
        speed_ratio_a: q.speed_a,
        speed_ratio_b: q.speed_b,
        pitch_shift_a: q.shift_a,
        pitch_shift_b: q.shift_b,
        offset_b_sec,
        offset_bars_b: q.bar_off,
        mashability: raw_mash.clamp(0.0, 100.0),
        harmonic_score: metrics.harmonic,
        rhythm_score: metrics.rhythm,
        spectral_balance: metrics.spectral_balance,
        vocal_clash_risk: metrics.vocal_clash,
    }
}

struct OverlapMetrics {
    harmonic: f32,
    rhythm: f32,
    spectral_balance: f32,
    vocal_clash: f32,
}

struct BeatOverlapAccum {
    chroma_sum: f32,
    onset_dot: f32,
    onset_na: f32,
    onset_nb: f32,
    band_a: [f32; 4],
    band_b: [f32; 4],
    clash_sum: f32,
    count: usize,
}

fn accumulate_beat_overlap(
    prof_a: &TrackProfile,
    prof_b: &TrackProfile,
    q: &CandidateQuery,
    bpb: usize,
) -> BeatOverlapAccum {
    let shift_beats = q.bar_off * bpb as i32;
    let na = prof_a.beats.len().saturating_sub(prof_a.downbeat_offset);
    let nb = prof_b.beats.len().saturating_sub(prof_b.downbeat_offset);
    let mut acc = BeatOverlapAccum {
        chroma_sum: 0.0,
        onset_dot: 0.0,
        onset_na: 0.0,
        onset_nb: 0.0,
        band_a: [0.0; 4],
        band_b: [0.0; 4],
        clash_sum: 0.0,
        count: 0,
    };

    for i in 0..na.max(nb) {
        let ia_rel = i as i32;
        let ib_rel = ia_rel - shift_beats;
        if ia_rel < 0 || ib_rel < 0 || (ia_rel as usize) >= na || (ib_rel as usize) >= nb {
            continue;
        }
        let ba = &prof_a.beats[prof_a.downbeat_offset + ia_rel as usize];
        let bb = &prof_b.beats[prof_b.downbeat_offset + ib_rel as usize];
        let ca = rotate_chroma(&ba.chroma, q.shift_a);
        let cb = rotate_chroma(&bb.chroma, q.shift_b);
        acc.chroma_sum += chroma_dot(&ca, &cb);
        acc.onset_dot += ba.onset * bb.onset;
        acc.onset_na += ba.onset * ba.onset;
        acc.onset_nb += bb.onset * bb.onset;
        for k in 0..4 {
            acc.band_a[k] += ba.bands4[k];
            acc.band_b[k] += bb.bands4[k];
        }
        acc.clash_sum += (ba.svad * bb.svad).sqrt();
        acc.count += 1;
    }
    acc
}

fn compute_overlap_metrics(
    prof_a: &TrackProfile,
    prof_b: &TrackProfile,
    q: &CandidateQuery,
    bpb: usize,
) -> OverlapMetrics {
    let acc = accumulate_beat_overlap(prof_a, prof_b, q, bpb);
    let gca = rotate_chroma(&prof_a.global_chroma, q.shift_a);
    let gcb = rotate_chroma(&prof_b.global_chroma, q.shift_b);
    let global_chroma_sim = chroma_dot(&gca, &gcb).clamp(0.0, 1.0);
    let beat_chroma_sim = if acc.count > 0 {
        (acc.chroma_sum / acc.count as f32).clamp(0.0, 1.0)
    } else {
        global_chroma_sim
    };
    let key_a_s = shifted_key(&prof_a.key, q.shift_a);
    let key_b_s = shifted_key(&prof_b.key, q.shift_b);
    let key_compat = (1.0 - camelot_distance(&key_a_s, &key_b_s) as f32 / 6.0).clamp(0.0, 1.0);
    let key_w = 0.35
        * prof_a
            .key
            .confidence
            .min(prof_b.key.confidence)
            .clamp(0.2, 1.0);
    let harmonic = ((1.0 - key_w) * (0.65 * beat_chroma_sim + 0.35 * global_chroma_sim)
        + key_w * key_compat)
        .clamp(0.0, 1.0);

    let onset_sync = if acc.count > 0 && acc.onset_na > 1e-8 && acc.onset_nb > 1e-8 {
        (acc.onset_dot / (acc.onset_na * acc.onset_nb).sqrt()).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let stretch_mag = (q.speed_a.ln().abs() + q.speed_b.ln().abs()) as f32;
    let rhythm = (0.60 * onset_sync + 0.40 * (-2.2 * stretch_mag).exp()).clamp(0.0, 1.0);

    let (ba_mean, bb_mean) = if acc.count > 0 {
        let inv = 1.0 / acc.count as f32;
        (acc.band_a.map(|v| v * inv), acc.band_b.map(|v| v * inv))
    } else {
        (prof_a.global_bands4, prof_b.global_bands4)
    };
    let spectral_balance = score_spectral_balance(&ba_mean, &bb_mean);

    let raw_clash = if acc.count > 0 {
        (acc.clash_sum / acc.count as f32).clamp(0.0, 1.0)
    } else {
        (prof_a.vocal_density * prof_b.vocal_density)
            .sqrt()
            .clamp(0.0, 1.0)
    };
    let role_mitigation = match q.role {
        MashupRole::ABeatBVocal | MashupRole::BBeatAVocal => 0.65,
        MashupRole::HarmonicBlend | MashupRole::Custom => 1.0,
    };

    OverlapMetrics {
        harmonic,
        rhythm,
        spectral_balance,
        vocal_clash: (raw_clash * role_mitigation).clamp(0.0, 1.0),
    }
}

fn score_spectral_balance(ba: &[f32; 4], bb: &[f32; 4]) -> f32 {
    let mut l1_err = 0.0f32;
    let mut dot = 0.0f32;
    let mut na = 0.0f32;
    let mut nb = 0.0f32;
    for k in 0..4 {
        let mix_k = 0.5 * (ba[k] + bb[k]);
        l1_err += (mix_k - IDEAL_SPECTRUM[k]).abs();
        dot += ba[k] * bb[k];
        na += ba[k] * ba[k];
        nb += bb[k] * bb[k];
    }
    let balance_fit = (1.0 - 0.5 * l1_err).clamp(0.0, 1.0);
    let cos = if na > 1e-8 && nb > 1e-8 {
        (dot / (na * nb).sqrt()).clamp(0.0, 1.0)
    } else {
        0.5
    };
    let complementarity = (1.0 - 0.35 * cos).clamp(0.0, 1.0);
    (0.70 * balance_fit + 0.30 * complementarity).clamp(0.0, 1.0)
}

pub(super) fn select_diverse_candidates(
    mut raw: Vec<MashupCandidate>,
    prof_a: &TrackProfile,
    prof_b: &TrackProfile,
    rec_role: MashupRole,
) -> Vec<MashupCandidate> {
    raw.sort_by(|a, b| {
        b.mashability
            .total_cmp(&a.mashability)
            .then_with(|| {
                (a.pitch_shift_a.abs() + a.pitch_shift_b.abs())
                    .cmp(&(b.pitch_shift_a.abs() + b.pitch_shift_b.abs()))
            })
            .then_with(|| a.offset_bars_b.abs().cmp(&b.offset_bars_b.abs()))
    });

    let mut kept: Vec<MashupCandidate> = Vec::with_capacity(MAX_CANDIDATES);
    let mut deferred: Vec<MashupCandidate> = Vec::new();
    for cand in raw {
        let dup = kept.iter().any(|k| {
            k.role == cand.role
                && k.pitch_shift_a == cand.pitch_shift_a
                && k.pitch_shift_b == cand.pitch_shift_b
                && k.offset_bars_b == cand.offset_bars_b
        });
        if dup {
            continue;
        }
        let same_shift = kept
            .iter()
            .filter(|k| {
                k.pitch_shift_a == cand.pitch_shift_a && k.pitch_shift_b == cand.pitch_shift_b
            })
            .count();
        if same_shift >= 2 {
            deferred.push(cand);
            continue;
        }
        kept.push(cand);
        if kept.len() >= MAX_CANDIDATES {
            break;
        }
    }

    for cand in deferred {
        if kept.len() >= MAX_CANDIDATES {
            break;
        }
        kept.push(cand);
    }

    if kept.is_empty() {
        let fallback_bpm = prof_a.bpm.or(prof_b.bpm).unwrap_or(prof_a.raw_bpm);
        kept.push(MashupCandidate {
            id: 1,
            role: rec_role,
            target_bpm: round_tenth(fallback_bpm),
            speed_ratio_a: 1.0,
            speed_ratio_b: 1.0,
            pitch_shift_a: 0,
            pitch_shift_b: 0,
            offset_b_sec: 0.0,
            offset_bars_b: 0,
            mashability: 50.0,
            harmonic_score: 0.5,
            rhythm_score: 0.5,
            spectral_balance: 0.5,
            vocal_clash_risk: 0.0,
        });
    }

    for (idx, cand) in kept.iter_mut().enumerate() {
        cand.id = idx + 1;
    }
    kept
}

fn rotate_chroma(chroma: &[f32; 12], shift: i8) -> [f32; 12] {
    let mut out = [0.0f32; 12];
    for (pc, &v) in chroma.iter().enumerate() {
        let dst = (pc as i8 + shift).rem_euclid(12) as usize;
        out[dst] = v;
    }
    out
}

fn chroma_dot(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let mut acc = 0.0f32;
    for k in 0..12 {
        acc += a[k] * b[k];
    }
    acc
}

fn shifted_key(key: &MusicalKey, shift: i8) -> MusicalKey {
    let tonic = (key.tonic as i8 + shift).rem_euclid(12) as u8;
    MusicalKey::new(tonic, key.mode, key.confidence)
}

fn round_tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}
