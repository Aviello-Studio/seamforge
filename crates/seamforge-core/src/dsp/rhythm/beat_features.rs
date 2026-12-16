use super::types::{BeatFeature, max_in_range};
use crate::dsp::features::{FrameFeatures, NUM_BANDS, NUM_CONTRAST, NUM_MFCC};

pub(super) fn build_beat_features(
    frames: &[FrameFeatures],
    onset_flux: &[f64],
    beat_frames: &[usize],
    frames_per_sec: f64,
) -> Vec<BeatFeature> {
    let mut out = Vec::with_capacity(beat_frames.len());
    let total = frames.len();
    if total == 0 {
        return out;
    }
    let boundary_rad = ((0.055 * frames_per_sec).round() as usize).max(2);
    let tail_len = ((0.120 * frames_per_sec).round() as usize).max(3);

    for i in 0..beat_frames.len() {
        let start = beat_frames[i].min(total.saturating_sub(1));
        let end = if i + 1 < beat_frames.len() {
            beat_frames[i + 1].min(total)
        } else {
            total
        }
        .max(start + 1)
        .min(total);

        let count = (end - start) as f64;
        let mut chroma = [0.0f64; 12];
        let mut log_bands = [0.0f64; NUM_BANDS];
        let mut mfcc_sum = [0.0f64; NUM_MFCC];
        let mut dmfcc_sum = [0.0f64; NUM_MFCC];
        let mut contrast_sum = [0.0f64; NUM_CONTRAST];
        let mut rms_sum = 0.0f64;
        let mut sub_db_sum = 0.0f64;
        let mut centroid_sum = 0.0f64;
        let mut flatness_sum = 0.0f64;
        let mut vocal_sum = 0.0f64;

        for f in &frames[start..end] {
            for (dst, &v) in chroma.iter_mut().zip(f.cens_chroma.iter()) {
                *dst += v as f64;
            }
            for (dst, &v) in log_bands.iter_mut().zip(f.log_bands.iter()) {
                *dst += v as f64;
            }
            for ((m_dst, dm_dst), (&m_v, &dm_v)) in mfcc_sum
                .iter_mut()
                .zip(dmfcc_sum.iter_mut())
                .zip(f.mfcc.iter().zip(f.delta_mfcc.iter()))
            {
                *m_dst += m_v as f64;
                *dm_dst += dm_v as f64;
            }
            for (dst, &v) in contrast_sum.iter_mut().zip(f.contrast.iter()) {
                *dst += v as f64;
            }
            rms_sum += f.rms_db as f64;
            sub_db_sum += f.sub_bass_db as f64;
            centroid_sum += f.centroid as f64;
            flatness_sum += f.flatness as f64;
            vocal_sum += f.vocal_cut_mask as f64;
        }

        let norm: f64 = chroma.iter().map(|v| v * v).sum::<f64>().sqrt();
        let mut chroma_f32 = [0.0f32; 12];
        if norm > 1e-12 {
            for (dst, &v) in chroma_f32.iter_mut().zip(chroma.iter()) {
                *dst = (v / norm) as f32;
            }
        }

        let bands_f32: [f32; NUM_BANDS] = std::array::from_fn(|b| (log_bands[b] / count) as f32);
        let mfcc_f32: [f32; NUM_MFCC] = std::array::from_fn(|m| (mfcc_sum[m] / count) as f32);
        let dmfcc_f32: [f32; NUM_MFCC] = std::array::from_fn(|m| (dmfcc_sum[m] / count) as f32);
        let contrast_f32: [f32; NUM_CONTRAST] =
            std::array::from_fn(|k| (contrast_sum[k] / count) as f32);

        let onset_lo = start.saturating_sub(1);
        let onset_hi = (start + 2).min(onset_flux.len());
        let onset = max_in_range(onset_flux, onset_lo, onset_hi) as f32;

        let vb_lo = start.saturating_sub(boundary_rad);
        let vb_hi = (start + boundary_rad + 1).min(total);
        let (vocal_at_boundary, consonant_at_boundary) = if vb_hi > vb_lo {
            let denom = (vb_hi - vb_lo) as f64;
            let v_mean = frames[vb_lo..vb_hi]
                .iter()
                .map(|f| f.vocal_cut_mask as f64)
                .sum::<f64>()
                / denom;
            let c_peak = frames[vb_lo..vb_hi]
                .iter()
                .map(|f| f.consonant_mask)
                .fold(0.0f32, f32::max);
            (v_mean as f32, c_peak)
        } else {
            (0.0, 0.0)
        };

        let vt_lo = start.saturating_sub(tail_len);
        let vocal_prev_tail = if start > vt_lo {
            (frames[vt_lo..start]
                .iter()
                .map(|f| f.vocal_cut_mask as f64)
                .sum::<f64>()
                / (start - vt_lo) as f64) as f32
        } else {
            0.0
        };

        out.push(BeatFeature {
            beat_frame: start,
            chroma: chroma_f32,
            log_bands: bands_f32,
            mfcc: mfcc_f32,
            delta_mfcc: dmfcc_f32,
            contrast: contrast_f32,
            rms_db: (rms_sum / count) as f32,
            sub_bass_db: (sub_db_sum / count) as f32,
            centroid: (centroid_sum / count) as f32,
            flatness: (flatness_sum / count) as f32,
            onset,
            vocal_level: (vocal_sum / count) as f32,
            vocal_at_boundary,
            vocal_prev_tail,
            consonant_at_boundary,
        });
    }
    out
}
