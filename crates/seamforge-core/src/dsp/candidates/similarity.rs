use super::RawCandidate;
use crate::dsp::features::{FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC, chroma_cosine};
use crate::dsp::rhythm::BeatFeature;
use crate::par::prelude::*;

#[derive(Clone)]
pub(super) struct SuperFrame {
    pub(super) time_sec: f64,
    pub(super) chroma: [f32; 12],
    pub(super) mfcc: [f32; NUM_MFCC],
    pub(super) delta_mfcc: [f32; NUM_MFCC],
    pub(super) contrast: [f32; NUM_CONTRAST],
    pub(super) log_bands: [f32; NUM_BANDS],
    pub(super) rms_db: f32,
    pub(super) sub_bass_db: f32,
    pub(super) vocal_cut: f32,
    pub(super) consonant: f32,
    pub(super) onset: f32,
}

pub(super) struct SymMatrix {
    n: usize,
    data: Vec<f32>,
}

impl SymMatrix {
    pub(super) fn build(n: usize, cell: impl Fn(usize, usize) -> f32 + Sync) -> Self {
        if n == 0 {
            return Self {
                n: 0,
                data: Vec::new(),
            };
        }
        let mut data = vec![0.0f32; n * n];
        data.par_chunks_mut(n).enumerate().for_each(|(i, row)| {
            row[i] = 1.0;
            for (offset, slot) in row[i + 1..].iter_mut().enumerate() {
                *slot = cell(i, i + 1 + offset);
            }
        });
        for i in 0..n {
            let row_off = i * n;
            for j in (i + 1)..n {
                data[j * n + i] = data[row_off + j];
            }
        }
        Self { n, data }
    }

    #[inline]
    pub(super) fn dim(&self) -> usize {
        self.n
    }

    #[inline]
    pub(super) fn get(&self, i: usize, j: usize) -> f32 {
        self.data[i * self.n + j]
    }
}

#[inline]
pub(super) fn rms_distance(a: &[f32], b: &[f32]) -> f64 {
    debug_assert_eq!(a.len(), b.len());
    let (mut s0, mut s1, mut s2, mut s3) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    let (a_chunks, a_rem) = a.as_chunks::<4>();
    let (b_chunks, b_rem) = b.as_chunks::<4>();
    for (ca, cb) in a_chunks.iter().zip(b_chunks.iter()) {
        let d0 = (ca[0] - cb[0]) as f64;
        let d1 = (ca[1] - cb[1]) as f64;
        let d2 = (ca[2] - cb[2]) as f64;
        let d3 = (ca[3] - cb[3]) as f64;
        s0 += d0 * d0;
        s1 += d1 * d1;
        s2 += d2 * d2;
        s3 += d3 * d3;
    }
    let mut sq = (s0 + s1) + (s2 + s3);
    for (&x, &y) in a_rem.iter().zip(b_rem.iter()) {
        let d = (x - y) as f64;
        sq += d * d;
    }
    (sq / a.len() as f64).sqrt()
}

pub(super) fn mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    (-rms_distance(&a[1..], &b[1..]) * 0.24)
        .exp()
        .clamp(0.0, 1.0)
}

pub(super) fn delta_mfcc_similarity(a: &[f32; NUM_MFCC], b: &[f32; NUM_MFCC]) -> f64 {
    (-rms_distance(&a[1..], &b[1..]) * 0.55)
        .exp()
        .clamp(0.0, 1.0)
}

pub(super) fn contrast_similarity(a: &[f32; NUM_CONTRAST], b: &[f32; NUM_CONTRAST]) -> f64 {
    (-rms_distance(a, b) / 10.0).exp().clamp(0.0, 1.0)
}

pub(super) fn log_band_similarity(a: &[f32; NUM_BANDS], b: &[f32; NUM_BANDS]) -> f64 {
    (-rms_distance(a, b) * 0.65).exp().clamp(0.0, 1.0)
}

pub(super) fn timbre_similarity(a: &BeatFeature, b: &BeatFeature) -> f64 {
    let band_sim = log_band_similarity(&a.log_bands, &b.log_bands);
    let cent_diff =
        ((a.centroid - b.centroid).abs() as f64) / (a.centroid.max(b.centroid).max(200.0) as f64);
    let cent_sim = (-cent_diff * 1.4).exp();
    let flat_sim = (1.0 - (a.flatness - b.flatness).abs() as f64).clamp(0.0, 1.0);
    let mfcc_sim = mfcc_similarity(&a.mfcc, &b.mfcc);
    let contrast_sim = contrast_similarity(&a.contrast, &b.contrast);

    (0.36 * band_sim + 0.32 * mfcc_sim + 0.14 * contrast_sim + 0.11 * cent_sim + 0.07 * flat_sim)
        .clamp(0.0, 1.0)
}

pub(super) fn energy_similarity(db_a: f32, db_b: f32) -> f64 {
    (-((db_a - db_b).abs() as f64) / 8.5).exp().clamp(0.0, 1.0)
}

pub(super) fn sub_bass_similarity(sub_a: f32, sub_b: f32) -> f64 {
    (-((sub_a - sub_b).abs() as f64) / 7.5)
        .exp()
        .clamp(0.0, 1.0)
}

pub(super) fn superframe_similarity(a: &SuperFrame, b: &SuperFrame) -> f64 {
    let h = chroma_cosine(&a.chroma, &b.chroma);
    let m = mfcc_similarity(&a.mfcc, &b.mfcc);
    let dm = delta_mfcc_similarity(&a.delta_mfcc, &b.delta_mfcc);
    let c = contrast_similarity(&a.contrast, &b.contrast);
    let lb = log_band_similarity(&a.log_bands, &b.log_bands);
    let e = energy_similarity(a.rms_db, b.rms_db);
    let sb = sub_bass_similarity(a.sub_bass_db, b.sub_bass_db);
    (0.30 * h + 0.22 * m + 0.08 * dm + 0.12 * c + 0.12 * lb + 0.10 * e + 0.06 * sb).clamp(0.0, 1.0)
}

pub(super) fn build_recurrence_matrix(beats: &[BeatFeature]) -> SymMatrix {
    SymMatrix::build(beats.len(), |i, j| {
        let h = chroma_cosine(&beats[i].chroma, &beats[j].chroma);
        let t = timbre_similarity(&beats[i], &beats[j]);
        let dm = delta_mfcc_similarity(&beats[i].delta_mfcc, &beats[j].delta_mfcc);
        let e = energy_similarity(beats[i].rms_db, beats[j].rms_db);
        let sb = sub_bass_similarity(beats[i].sub_bass_db, beats[j].sub_bass_db);
        let v = (1.0 - (beats[i].vocal_level - beats[j].vocal_level).abs() as f64).clamp(0.0, 1.0);
        (0.32 * h + 0.28 * t + 0.10 * dm + 0.12 * e + 0.10 * sb + 0.08 * v) as f32
    })
}

pub(super) fn recurrence_path_score_weighted(
    matrix: &SymMatrix,
    a: usize,
    b: usize,
    span: usize,
    pre_weight: f64,
) -> f64 {
    let n = matrix.dim();
    if n == 0 || a >= n || b >= n {
        return 0.0;
    }
    let half = (span / 2).max(1) as isize;
    let mut weighted_sum = 0.0f64;
    let mut weight_total = 0.0f64;

    for k in -half..=half {
        let ia = a as isize + k;
        let ib = b as isize + k;
        if ia >= 0 && ib >= 0 && (ia as usize) < n && (ib as usize) < n {
            let base_w = 1.0 - (k.abs() as f64) / (half as f64 + 1.5);
            let w = if k < 0 { base_w * pre_weight } else { base_w };
            weighted_sum += matrix.get(ia as usize, ib as usize) as f64 * w;
            weight_total += w;
        }
    }

    if weight_total > 1e-9 {
        (weighted_sum / weight_total).clamp(0.0, 1.0)
    } else {
        matrix.get(a, b) as f64
    }
}

pub(super) fn is_clean_phrase_entry(beats: &[BeatFeature], idx: usize) -> bool {
    let next_voc = if idx + 1 < beats.len() {
        beats[idx + 1].vocal_level
    } else {
        beats[idx].vocal_level
    };
    let post_voc = beats[idx].vocal_level.max(next_voc);
    beats[idx].vocal_prev_tail < 0.14
        && beats[idx].vocal_at_boundary < 0.16
        && post_voc > beats[idx].vocal_prev_tail + 0.08
}

pub(super) fn verify_vocal_hook_match(
    frames: &[FrameFeatures],
    frame_s: usize,
    frame_e: usize,
    fps: f64,
) -> f64 {
    let n = frames.len();
    if n == 0 || frame_s >= n || frame_e >= n {
        return 0.0;
    }
    // Widen symmetric phrase-context comparison when either boundary sits inside a sustained
    // legato vocal passage so two different held phrases over identical chords cannot falsely match.
    let local_span = ((1.25 * fps).round() as usize).clamp(4, 140);
    let local_sustained = |center: usize| -> bool {
        let lo = center.saturating_sub(local_span);
        let hi = (center + local_span + 1).min(n);
        let stride = ((hi - lo) / 16).max(1);
        let (mut active, mut total) = (0usize, 0usize);
        let mut idx = lo;
        while idx < hi {
            if frames[idx].svad >= 0.35 {
                active += 1;
            }
            total += 1;
            idx += stride;
        }
        total > 0 && (active as f64 / total as f64) >= 0.65
    };
    let span_sec = if local_sustained(frame_s) || local_sustained(frame_e) {
        1.25
    } else {
        0.85
    };
    let half_span = ((span_sec * fps).round() as isize).clamp(4, 140);
    let step = (half_span / 12).max(1);

    let mut sum = 0.0f64;
    let mut w_total = 0.0f64;
    let mut k = -half_span;
    while k <= half_span {
        let is = frame_s as isize + k;
        let ie = frame_e as isize + k;
        if is >= 0 && ie >= 0 && (is as usize) < n && (ie as usize) < n {
            let fs = &frames[is as usize];
            let fe = &frames[ie as usize];
            let m_sim = mfcc_similarity(&fs.mfcc, &fe.mfcc);
            let dm_sim = delta_mfcc_similarity(&fs.delta_mfcc, &fe.delta_mfcc);
            let c_sim = chroma_cosine(&fs.cens_chroma, &fe.cens_chroma);
            let p_sim = (1.0 - (fs.hnr_pitch - fe.hnr_pitch).abs() as f64).clamp(0.0, 1.0);
            let e_sim = energy_similarity(fs.rms_db, fe.rms_db);
            let frame_sim =
                0.36 * m_sim + 0.24 * dm_sim + 0.20 * c_sim + 0.10 * p_sim + 0.10 * e_sim;
            let w = 1.0 - 0.5 * (k.abs() as f64 / (half_span as f64 + 1.0));
            sum += frame_sim * w;
            w_total += w;
        }
        k += step;
    }

    if w_total > 1e-9 {
        (sum / w_total).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

pub(super) fn apply_vocal_hook_rebate(
    cand: &mut RawCandidate,
    frames: &[FrameFeatures],
    frame_s: usize,
    frame_e: usize,
    fps: f64,
    rebate_scale: f64,
) {
    if cand.mid_vocal_cut <= 0.08 {
        return;
    }
    let hook = verify_vocal_hook_match(frames, frame_s, frame_e, fps);
    cand.vocal_hook_match = hook;
    if hook >= 0.90 {
        let discount = ((hook - 0.90) / 0.10).clamp(0.0, 1.0);
        let rebate = rebate_scale * cand.mid_vocal_cut * discount;
        cand.musical_score = (cand.musical_score + rebate).clamp(0.0, 1.0);
    }
}

#[inline]
pub(super) fn boundary_consonant(beat: &BeatFeature) -> f64 {
    if beat.vocal_at_boundary > 0.08 || beat.vocal_prev_tail > 0.08 {
        beat.consonant_at_boundary as f64
    } else {
        0.0
    }
}

#[inline]
pub(super) fn blend_seam_3(pre: f64, post: f64, next: f64, clean_breath: bool) -> f64 {
    if clean_breath {
        0.65 * post + 0.25 * next + 0.10 * pre
    } else {
        0.50 * post + 0.30 * pre + 0.20 * next
    }
}

#[inline]
pub(super) fn blend_seam_2(pre: f64, post: f64, clean_breath: bool) -> f64 {
    if clean_breath {
        0.85 * post + 0.15 * pre
    } else {
        0.60 * post + 0.40 * pre
    }
}
