use std::f64::consts::{FRAC_1_SQRT_2, PI};

const LP_MIN_CUTOFF_HZ: f64 = 10.0;
const HP_MIN_CUTOFF_HZ: f64 = 5.0;
const NYQUIST_GUARD: f64 = 0.45;

/// Second-order Butterworth IIR section (Q = 1/sqrt(2)) in Direct Form II Transposed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn passthrough() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    fn butterworth(fc: f64, sr: f64, min_hz: f64, highpass: bool) -> Self {
        let max_hz = NYQUIST_GUARD * sr;
        if !sr.is_finite() || !fc.is_finite() || sr <= 0.0 || max_hz < 1.0 {
            return Self::passthrough();
        }
        let fc_clamped = fc.clamp(min_hz.min(max_hz), max_hz);
        let w0 = 2.0 * PI * fc_clamped / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() * FRAC_1_SQRT_2;
        let a0 = 1.0 + alpha;
        let num = if highpass { 1.0 + cos_w0 } else { 1.0 - cos_w0 };
        let b0 = num * 0.5 / a0;
        let b1 = if highpass { -num / a0 } else { num / a0 };
        Self {
            b0,
            b1,
            b2: b0,
            a1: (-2.0 * cos_w0) / a0,
            a2: (1.0 - alpha) / a0,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub(crate) fn lowpass(fc: f64, sr: f64) -> Self {
        Self::butterworth(fc, sr, LP_MIN_CUTOFF_HZ, false)
    }

    pub(crate) fn highpass(fc: f64, sr: f64) -> Self {
        Self::butterworth(fc, sr, HP_MIN_CUTOFF_HZ, true)
    }

    pub(crate) fn from_coeffs(b0: f64, b1: f64, b2: f64, a1: f64, a2: f64) -> Self {
        if !(b0.is_finite() && b1.is_finite() && b2.is_finite() && a1.is_finite() && a2.is_finite())
        {
            return Self::passthrough();
        }
        Self {
            b0,
            b1,
            b2,
            a1,
            a2,
            z1: 0.0,
            z2: 0.0,
        }
    }

    #[inline]
    pub(crate) fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}
