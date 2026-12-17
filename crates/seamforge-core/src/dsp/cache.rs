use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::dsp::features::{ExtractedFeatures, extract_features_with_progress, precondition_audio};
use crate::dsp::math::check_cancelled;
use crate::dsp::rhythm::{RhythmAnalysis, analyze_rhythm};
use crate::dsp::types::{AnalysisMode, AnalysisStage, ProgressCallback};
use crate::error::AppError;
use crate::model::AudioData;

/// Per-track cached MIR features, rhythm analysis, integrated LUFS, and waveform peaks.
///
/// Attached to active/secondary slots in `Session`; swapped on `swap_tracks` and cleared on
/// track replacement, trim, or clear.
#[derive(Clone, Default)]
pub struct TrackAnalysisCache {
    pub(crate) features: Option<Arc<ExtractedFeatures>>,
    pub(crate) rhythm: Option<(AnalysisMode, Arc<RhythmAnalysis>)>,
    pub(crate) lufs: Option<(u32, usize, f32)>,
    pub(crate) peaks: Option<Arc<[[f32; 2]]>>,
}

impl TrackAnalysisCache {
    pub fn has_features(&self) -> bool {
        self.features.is_some()
    }

    pub fn has_rhythm_for(&self, mode: AnalysisMode) -> bool {
        self.rhythm.as_ref().is_some_and(|(m, _)| *m == mode)
    }

    pub fn lufs_for(&self, sample_rate: u32, num_channels: usize) -> Option<f32> {
        self.lufs
            .and_then(|(sr, ch, val)| (sr == sample_rate && ch == num_channels).then_some(val))
    }

    pub(crate) fn set_lufs(&mut self, sample_rate: u32, num_channels: usize, lufs: f32) {
        self.lufs = Some((sample_rate, num_channels, lufs));
    }

    pub fn peaks(&self) -> Option<Vec<[f32; 2]>> {
        self.peaks.as_deref().map(<[[f32; 2]]>::to_vec)
    }

    pub fn set_peaks(&mut self, peaks: Vec<[f32; 2]>) {
        self.peaks = Some(Arc::from(peaks));
    }

    pub(crate) fn merge_from(&mut self, other: Self) {
        if let Some(f) = other.features {
            self.features = Some(f);
        }
        if let Some(r) = other.rhythm {
            self.rhythm = Some(r);
        }
        if let Some(l) = other.lufs {
            self.lufs = Some(l);
        }
        if let Some(p) = other.peaks {
            self.peaks = Some(p);
        }
    }
}

pub(crate) fn extract_features_and_rhythm_cached(
    data: &AudioData,
    mode: AnalysisMode,
    cache: &mut TrackAnalysisCache,
    cancel: &AtomicBool,
    on_progress: &dyn ProgressCallback,
    feat_progress: f32,
    tempo_progress: f32,
) -> Result<(Arc<ExtractedFeatures>, Arc<RhythmAnalysis>), AppError> {
    if let (Some(feat), Some((cached_mode, rhythm))) = (&cache.features, &cache.rhythm)
        && *cached_mode == mode
    {
        on_progress(tempo_progress, AnalysisStage::Tempo);
        return Ok((Arc::clone(feat), Arc::clone(rhythm)));
    }

    let pre = precondition_audio(&data.channels, data.sample_rate);
    check_cancelled(cancel)?;

    let feat = if let Some(cached) = &cache.features {
        Arc::clone(cached)
    } else {
        on_progress(feat_progress, AnalysisStage::Features);
        let extracted = Arc::new(extract_features_with_progress(&pre, cancel, on_progress)?);
        cache.features = Some(Arc::clone(&extracted));
        extracted
    };

    check_cancelled(cancel)?;
    on_progress(tempo_progress, AnalysisStage::Tempo);

    let rhythm = Arc::new(analyze_rhythm(&pre, &feat, mode, cancel)?);
    drop(pre);
    cache.rhythm = Some((mode, Arc::clone(&rhythm)));

    Ok((feat, rhythm))
}
