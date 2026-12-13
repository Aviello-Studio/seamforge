#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditProfile {
    StrictClean,
    Rhythmic,
    AmbientOrchestral,
    RubatoBeatless,
}

#[derive(Debug, Clone)]
pub struct AuditThresholds {
    pub min_sub_bass_wrap_coherence: f64,
    pub max_sub_bass_dip_db: f64,
    pub max_rms_jump_25ms_db: Option<f64>,
    pub max_rms_jump_100ms_db: f64,
    pub max_vocal_spectral_db: f64,
    pub max_full_spectral_db: f64,
    pub max_wrap_step_abs: f64,
    pub max_step_spike_ratio: f64,
    pub max_seam_dc_step: f64,
    pub max_global_dc: f64,
    pub max_beat_phase_err_ms: Option<f64>,
    pub max_bar_phase_err_beats: Option<f64>,
    pub min_circular_onset_acf: Option<f64>,
}

impl AuditThresholds {
    pub fn for_profile(profile: AuditProfile) -> Self {
        match profile {
            AuditProfile::StrictClean => Self {
                min_sub_bass_wrap_coherence: 0.90,
                max_sub_bass_dip_db: 2.0,
                max_rms_jump_25ms_db: Some(2.5),
                max_rms_jump_100ms_db: 1.5,
                max_vocal_spectral_db: 3.5,
                max_full_spectral_db: 4.5,
                max_wrap_step_abs: 0.03,
                max_step_spike_ratio: 3.0,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: Some(15.0),
                max_bar_phase_err_beats: Some(0.08),
                min_circular_onset_acf: Some(0.75),
            },
            AuditProfile::Rhythmic => Self {
                min_sub_bass_wrap_coherence: 0.75,
                max_sub_bass_dip_db: 4.5,
                max_rms_jump_25ms_db: None,
                max_rms_jump_100ms_db: 3.0,
                max_vocal_spectral_db: 6.0,
                max_full_spectral_db: 7.5,
                max_wrap_step_abs: 0.08,
                max_step_spike_ratio: 3.5,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: Some(35.0),
                max_bar_phase_err_beats: Some(0.18),
                min_circular_onset_acf: Some(0.50),
            },
            AuditProfile::AmbientOrchestral | AuditProfile::RubatoBeatless => Self {
                min_sub_bass_wrap_coherence: 0.70,
                max_sub_bass_dip_db: 5.0,
                max_rms_jump_25ms_db: Some(2.5),
                max_rms_jump_100ms_db: 2.5,
                max_vocal_spectral_db: 5.5,
                max_full_spectral_db: 6.5,
                max_wrap_step_abs: 0.05,
                max_step_spike_ratio: 3.0,
                max_seam_dc_step: 0.04,
                max_global_dc: 0.05,
                max_beat_phase_err_ms: None,
                max_bar_phase_err_beats: None,
                min_circular_onset_acf: None,
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuditExpectation {
    pub profile: AuditProfile,
    pub thresholds: AuditThresholds,
    pub fade_samples_hint: Option<usize>,
    pub expected_bpm: Option<f64>,
    pub expected_beats_per_bar: Option<u32>,
    pub min_duration_sec: f64,
}

impl AuditExpectation {
    pub fn new(profile: AuditProfile) -> Self {
        Self {
            profile,
            thresholds: AuditThresholds::for_profile(profile),
            fade_samples_hint: None,
            expected_bpm: None,
            expected_beats_per_bar: None,
            min_duration_sec: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SubBassContinuityMetrics {
    pub sub_bass_present: bool,
    pub wrap_phase_coherence: f64,
    pub cancellation_dip_db: f64,
    pub ref_sub_rms: f64,
    pub min_fade_sub_rms: f64,
}

#[derive(Debug, Clone)]
pub struct RmsJumpMetrics {
    pub jump_25ms_db: f64,
    pub jump_100ms_db: f64,
    pub pre_dbfs: f64,
    pub post_dbfs: f64,
}

#[derive(Debug, Clone)]
pub struct SpectralDistanceMetrics {
    pub vocal_shape_db: f64,
    pub vocal_raw_db: f64,
    pub vocal_cosine_dist: f64,
    pub full_shape_db: f64,
    pub full_raw_db: f64,
    pub full_cosine_dist: f64,
}

#[derive(Debug, Clone)]
pub struct ClickAndDcMetrics {
    pub wrap_step: f64,
    pub internal_max_step: f64,
    pub step_spike_ratio: f64,
    pub accel_jump: f64,
    pub global_dc: f64,
    pub seam_dc_step: f64,
}

#[derive(Debug, Clone)]
pub struct PeriodicityMetrics {
    pub duration_sec: f64,
    pub beat_phase_err_ms: Option<f64>,
    pub bar_phase_err_beats: Option<f64>,
    pub circular_onset_acf: f64,
    pub best_acf_bpm: f64,
}

#[derive(Debug, Clone)]
pub struct SeamAuditReport {
    pub passed: bool,
    pub failures: Vec<String>,
    pub sub_bass: SubBassContinuityMetrics,
    pub rms_jump: RmsJumpMetrics,
    pub spectral: SpectralDistanceMetrics,
    pub click_dc: ClickAndDcMetrics,
    pub periodicity: PeriodicityMetrics,
    pub duration_sec: f64,
    pub sample_rate: u32,
    pub channel_count: usize,
}
