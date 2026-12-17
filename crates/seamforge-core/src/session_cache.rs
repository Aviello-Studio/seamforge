use crate::dsp::TrackAnalysisCache;
use crate::error::AppError;
use crate::model::{AudioSummary, DEFAULT_WAVEFORM_BUCKETS};
use crate::session::Session;

impl Session {
    pub fn active_cache(&self) -> TrackAnalysisCache {
        self.active_cache.clone()
    }

    pub fn secondary_cache(&self) -> TrackAnalysisCache {
        self.secondary_cache.clone()
    }

    pub fn update_active_cache(
        &mut self,
        expected_gen: u64,
        patch: TrackAnalysisCache,
    ) -> Result<(), AppError> {
        self.verify_generation(expected_gen)?;
        self.active_cache.merge_from(patch);
        Ok(())
    }

    pub fn update_dual_caches(
        &mut self,
        expected_gen: u64,
        patch_a: TrackAnalysisCache,
        patch_b: TrackAnalysisCache,
    ) -> Result<(), AppError> {
        self.verify_generation(expected_gen)?;
        self.active_cache.merge_from(patch_a);
        self.secondary_cache.merge_from(patch_b);
        Ok(())
    }

    pub fn set_active_peaks(&mut self, expected_gen: u64, peaks: Vec<[f32; 2]>) {
        if self.generation() == expected_gen {
            self.active_cache.set_peaks(peaks);
        }
    }

    pub fn set_secondary_peaks(&mut self, expected_gen: u64, peaks: Vec<[f32; 2]>) {
        if self.generation() == expected_gen {
            self.secondary_cache.set_peaks(peaks);
        }
    }

    /// Builds `[summary_a, summary_b]` for the current dual tracks, reusing cached waveform peaks
    /// when available so `swap_tracks` avoids rescanning full PCM buffers.
    pub fn dual_summaries(&mut self) -> Result<[AudioSummary; 2], AppError> {
        let track_a = self.active_audio.as_ref().ok_or(AppError::NoAudioLoaded)?;
        let track_b = self
            .secondary_audio
            .as_ref()
            .ok_or(AppError::NoAudioLoaded)?;
        let summary_a = match self.active_cache.peaks() {
            Some(peaks) => track_a.summary_with_peaks(peaks),
            None => {
                let s = track_a.summary(DEFAULT_WAVEFORM_BUCKETS);
                self.active_cache.set_peaks(s.peaks.clone());
                s
            }
        };
        let summary_b = match self.secondary_cache.peaks() {
            Some(peaks) => track_b.summary_with_peaks(peaks),
            None => {
                let s = track_b.summary(DEFAULT_WAVEFORM_BUCKETS);
                self.secondary_cache.set_peaks(s.peaks.clone());
                s
            }
        };
        Ok([summary_a, summary_b])
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::model::AudioData;

    fn sample_audio(name: &str, sample_value: f32) -> Arc<AudioData> {
        Arc::new(AudioData {
            channels: vec![vec![sample_value; 4800]],
            sample_rate: 48_000,
            duration: 0.1,
            file_name: format!("{name}.wav"),
            file_path: format!("{name}.wav"),
            bit_depth: Some(16),
            format_label: "WAV".to_string(),
        })
    }

    #[test]
    fn session_analysis_cache_swaps_and_invalidates_on_replace_clear_or_trim()
    -> Result<(), AppError> {
        let mut session = Session::new();
        let track_a = sample_audio("track_a", 0.25);
        let track_b = sample_audio("track_b", 0.75);

        let g1 = session.stage_pending_audio(Arc::clone(&track_a));
        let g2 = session.commit_trimmed_audio(g1, Arc::clone(&track_a))?;
        session.set_active_peaks(g2, vec![[-0.25, 0.25]]);
        let mut patch_a = TrackAnalysisCache::default();
        patch_a.set_lufs(48_000, 1, -12.0);
        session.update_active_cache(g2, patch_a)?;
        assert_eq!(session.active_cache().lufs_for(48_000, 1), Some(-12.0));
        assert_eq!(session.active_cache().peaks(), Some(vec![[-0.25, 0.25]]));

        assert!(matches!(
            session.update_active_cache(g1, TrackAnalysisCache::default()),
            Err(AppError::Cancelled)
        ));

        let g3 = session.stage_secondary_audio(Arc::clone(&track_b));
        session.set_secondary_peaks(g3, vec![[-0.75, 0.75]]);
        let mut patch_b = TrackAnalysisCache::default();
        patch_b.set_lufs(48_000, 1, -6.0);
        session.update_dual_caches(g3, TrackAnalysisCache::default(), patch_b)?;
        assert_eq!(session.secondary_cache().lufs_for(48_000, 1), Some(-6.0));

        session.swap_tracks()?;
        assert_eq!(session.active_cache().lufs_for(48_000, 1), Some(-6.0));
        assert_eq!(session.secondary_cache().lufs_for(48_000, 1), Some(-12.0));
        let summaries = session.dual_summaries()?;
        assert_eq!(summaries[0].peaks, vec![[-0.75, 0.75]]);
        assert_eq!(summaries[1].peaks, vec![[-0.25, 0.25]]);

        session.clear_secondary();
        assert_eq!(session.secondary_cache().lufs_for(48_000, 1), None);
        assert_eq!(session.active_cache().lufs_for(48_000, 1), Some(-6.0));

        let g_trim = session.stage_pending_audio(Arc::clone(&track_a));
        session.commit_trimmed_audio(g_trim, Arc::clone(&track_a))?;
        assert_eq!(session.active_cache().lufs_for(48_000, 1), None);
        assert_eq!(session.active_cache().peaks(), None);

        session.clear();
        assert_eq!(session.active_cache().lufs_for(48_000, 1), None);
        assert_eq!(session.secondary_cache().lufs_for(48_000, 1), None);
        Ok(())
    }
}
