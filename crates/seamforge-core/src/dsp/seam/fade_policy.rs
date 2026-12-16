use crate::dsp::candidates::RawCandidate;
use crate::dsp::features::ExtractedFeatures;
use crate::dsp::types::CrossfadeCurve;
use crate::model::AudioData;

pub(super) struct SeamContext<'a> {
    pub data: &'a AudioData,
    pub feat: &'a ExtractedFeatures,
    pub raw: &'a RawCandidate,
    pub sr: f64,
    pub total_frames: usize,
    pub n_ch_f: f64,
    pub avg_sub_rms: f64,
    pub w_low_ncc: f64,
}

impl SeamContext<'_> {
    pub(super) fn use_sub_guard(&self) -> bool {
        self.w_low_ncc > 0.01 && self.avg_sub_rms >= 1e-4
    }
}

// Coherence bands for the piecewise adaptive fade: high coherence gets a short fade, medium
// coherence a longer one, and low coherence the longest fade within each material class.
const FADE_CORR_HIGH: f64 = 0.85;
const FADE_CORR_MED: f64 = 0.55;
const FADE_CORR_AMB_HIGH: f64 = 0.82;
const FADE_CORR_AMB_MED: f64 = 0.45;

#[derive(Clone, Copy)]
struct FadeLadder {
    high: f64,
    med: f64,
    high_base: f64,
    high_span: f64,
    med_base: f64,
    med_span: f64,
    low_base: f64,
    low_span: f64,
}

impl FadeLadder {
    fn eval(self, corr_in: f64) -> f64 {
        if corr_in >= self.high {
            self.high_base + (1.0 - corr_in) / (1.0 - self.high) * self.high_span
        } else if corr_in >= self.med {
            self.med_base + (self.high - corr_in) / (self.high - self.med) * self.med_span
        } else {
            self.low_base
                + (self.med - corr_in.clamp(-1.0, self.med)) / (self.med + 1.0) * self.low_span
        }
    }
}

const PERCUSSIVE_FADE_LADDER: FadeLadder = FadeLadder {
    high: FADE_CORR_HIGH,
    med: FADE_CORR_MED,
    high_base: 10.0,
    high_span: 10.0,
    med_base: 20.0,
    med_span: 22.0,
    low_base: 42.0,
    low_span: 36.0,
};

const AMBIENT_FADE_LADDER: FadeLadder = FadeLadder {
    high: FADE_CORR_AMB_HIGH,
    med: FADE_CORR_AMB_MED,
    high_base: 150.0,
    high_span: 120.0,
    med_base: 260.0,
    med_span: 260.0,
    low_base: 480.0,
    low_span: 400.0,
};

const GENERAL_FADE_LADDER: FadeLadder = FadeLadder {
    high: FADE_CORR_HIGH,
    med: FADE_CORR_MED,
    high_base: 18.0,
    high_span: 22.0,
    med_base: 40.0,
    med_span: 50.0,
    low_base: 90.0,
    low_span: 80.0,
};

const LEGATO_VOCAL_FADE_LADDER: FadeLadder = FadeLadder {
    high: FADE_CORR_AMB_HIGH,
    med: FADE_CORR_AMB_MED,
    high_base: 140.0,
    high_span: 70.0,
    med_base: 210.0,
    med_span: 110.0,
    low_base: 320.0,
    low_span: 130.0,
};

#[derive(Clone, Copy)]
pub(super) struct AdaptiveFadeConfig {
    pub is_percussive: bool,
    pub is_long_ambient: bool,
    pub is_legato_vocal: bool,
    pub cap_ms: f64,
    pub min_sub_xfade_ms: f64,
}

impl AdaptiveFadeConfig {
    pub(super) fn fade_samples(&self, corr_in: f64, period_samples: usize, sr: f64) -> usize {
        let period_sec = period_samples as f64 / sr;
        let ladder = if self.is_percussive {
            PERCUSSIVE_FADE_LADDER
        } else if self.is_legato_vocal {
            LEGATO_VOCAL_FADE_LADDER
        } else if self.is_long_ambient {
            AMBIENT_FADE_LADDER
        } else {
            GENERAL_FADE_LADDER
        };
        let raw_xf_ms = ladder.eval(corr_in);
        let period_cap_factor = if self.is_long_ambient || self.is_legato_vocal {
            220.0
        } else {
            140.0
        };
        let cap_ms = if self.cap_ms.is_finite() {
            self.cap_ms.max(0.0)
        } else {
            0.0
        };
        let min_cap_ms = 10.0f64.min(cap_ms);
        let max_xf_ms = (period_sec * period_cap_factor).clamp(min_cap_ms, cap_ms);
        let min_xf_ms = if self.is_legato_vocal {
            140.0f64.min(max_xf_ms)
        } else if self.is_long_ambient {
            100.0f64.min(max_xf_ms)
        } else {
            self.min_sub_xfade_ms.min(max_xf_ms)
        };
        let xf_ms = raw_xf_ms.clamp(min_xf_ms, max_xf_ms).round();
        ((xf_ms / 1000.0) * sr).round() as usize
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct FadePlacement {
    pub start_idx: usize,
    pub end_idx: usize,
    pub fade_samples: usize,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LagLock {
    pub locked_end: isize,
    pub avg_sub_rms: f64,
    pub sub_ratio: f64,
    pub w_low_ncc: f64,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct PocketShift {
    pub start_idx: usize,
    pub end_idx: usize,
    pub best_corr: f64,
    pub local_ref_rms: f64,
    pub eval_win: isize,
}

pub(super) fn select_crossfade_curve(
    is_percussive: bool,
    is_legato_vocal: bool,
    corr: f64,
) -> CrossfadeCurve {
    // Sustained legato vocal tracks default to EqualPower unless the seam is very strongly
    // phase-coherent (>= 0.92, where ConstantGain avoids any coherent midpoint bump).
    let min_constant_gain_corr = if is_legato_vocal {
        0.92
    } else if is_percussive {
        FADE_CORR_MED
    } else {
        FADE_CORR_HIGH
    };
    if corr >= min_constant_gain_corr {
        CrossfadeCurve::ConstantGain
    } else {
        CrossfadeCurve::EqualPower
    }
}

pub(super) fn place_fade_window(
    s_refined: usize,
    e_refined: usize,
    mut fade_samples: usize,
    total_frames: usize,
) -> FadePlacement {
    let (start_idx, end_idx, fade_samples) = if s_refined >= fade_samples {
        (s_refined - fade_samples, e_refined, fade_samples)
    } else if e_refined + fade_samples <= total_frames {
        (s_refined, e_refined + fade_samples, fade_samples)
    } else {
        let period = e_refined.saturating_sub(s_refined);
        let available = s_refined.max(total_frames.saturating_sub(e_refined));
        fade_samples = fade_samples.min(available.max((period / 6).max(1)));
        if s_refined >= fade_samples {
            (s_refined - fade_samples, e_refined, fade_samples)
        } else {
            (
                s_refined,
                (e_refined + fade_samples).min(total_frames),
                fade_samples,
            )
        }
    };
    FadePlacement {
        start_idx,
        end_idx,
        fade_samples,
    }
}
