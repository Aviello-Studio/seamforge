use std::f64::consts::TAU;
use std::sync::Arc;

use rustfft::{Fft, FftPlanner, num_complex::Complex};

/// Half-size packed real-to-complex and complex-to-real FFT pair for even power-of-two frames.
///
/// Packs `win_size = 2 * half` real samples into `half` complex numbers `(x[2m], x[2m+1])`,
/// halving forward and inverse FFT work while remaining mathematically identical to full-size
/// Hermitian-symmetric transforms.
pub(super) struct RealFftPair {
    half: usize,
    fft_fwd: Arc<dyn Fft<f32>>,
    fft_inv: Arc<dyn Fft<f32>>,
    twiddles: Vec<Complex<f32>>,
    scratch: Vec<Complex<f32>>,
    pub(super) buf: Vec<Complex<f32>>,
}

impl RealFftPair {
    pub(super) fn new(win_size: usize) -> Self {
        let half = win_size / 2;
        let mut planner = FftPlanner::<f32>::new();
        let fft_fwd = planner.plan_fft_forward(half);
        let fft_inv = planner.plan_fft_inverse(half);
        let scratch_len = fft_fwd
            .get_inplace_scratch_len()
            .max(fft_inv.get_inplace_scratch_len());
        let twiddles: Vec<Complex<f32>> = (0..half)
            .map(|k| {
                let angle = -TAU * k as f64 / win_size as f64;
                let (sin_a, cos_a) = angle.sin_cos();
                Complex::new(cos_a as f32, sin_a as f32)
            })
            .collect();
        Self {
            half,
            fft_fwd,
            fft_inv,
            twiddles,
            scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            buf: vec![Complex::new(0.0, 0.0); half],
        }
    }

    /// Runs the forward half-size FFT on `self.buf` (pre-packed with `Complex(x[2m], x[2m+1])`)
    /// and unpacks the `half + 1` Hermitian bins into `out_spec`.
    pub(super) fn forward_packed(&mut self, out_spec: &mut [Complex<f32>]) {
        self.fft_fwd
            .process_with_scratch(&mut self.buf, &mut self.scratch);

        let half = self.half;
        let z0 = self.buf[0];
        out_spec[0] = Complex::new(z0.re + z0.im, 0.0);
        out_spec[half] = Complex::new(z0.re - z0.im, 0.0);

        for (k, dst) in out_spec.iter_mut().enumerate().take(half).skip(1) {
            let a = self.buf[k];
            let b = self.buf[half - k].conj();
            let even = Complex::new(0.5 * (a.re + b.re), 0.5 * (a.im + b.im));
            let diff = a - b;
            let odd = Complex::new(0.5 * diff.im, -0.5 * diff.re);
            *dst = even + self.twiddles[k] * odd;
        }
    }

    /// Applies per-bin phase rotations `rot_phasor[1..half]` to `spec[0..=half]`, packs the
    /// conjugate-symmetric inverse input into `self.buf`, and runs the half-size inverse FFT.
    ///
    /// Leaves `win_size * (x[2m] + i * x[2m+1])` in `self.buf[m]`, matching full-size unnormalized
    /// inverse FFT scaling (`1.0 / win_size`).
    pub(super) fn inverse_rotated_packed(
        &mut self,
        spec: &[Complex<f32>],
        rot_phasor: &[Complex<f32>],
    ) {
        let half = self.half;
        let dc = spec[0].re;
        let nyq = spec[half].re;
        self.buf[0] = Complex::new(dc + nyq, dc - nyq);

        let quarter = half / 2;
        for k in 1..quarter {
            let mk = half - k;
            let a = spec[k] * rot_phasor[k];
            let b = (spec[mk] * rot_phasor[mk]).conj();
            let sum = a + b;
            let diff = a - b;
            let t = self.twiddles[k].conj() * diff;
            self.buf[k] = Complex::new(sum.re - t.im, sum.im + t.re);
            self.buf[mk] = Complex::new(sum.re + t.im, -sum.im + t.re);
        }
        if quarter > 0 && half.is_multiple_of(2) {
            let y_mid = spec[quarter] * rot_phasor[quarter];
            self.buf[quarter] = Complex::new(2.0 * y_mid.re, -2.0 * y_mid.im);
        }

        self.fft_inv
            .process_with_scratch(&mut self.buf, &mut self.scratch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_size_r2c_and_c2r_roundtrip_matches_full_fft() {
        for win_size in [256usize, 2048] {
            let half = win_size / 2;
            let signal: Vec<f32> = (0..win_size)
                .map(|n| {
                    let t = n as f64 / win_size as f64;
                    let nyq = if n % 2 == 0 { 0.15 } else { -0.15 };
                    (0.35 + nyq + 0.45 * (TAU * 3.0 * t + 0.2).cos()
                        - 0.25 * (TAU * 17.0 * t - 0.7).sin()
                        + 0.12 * (TAU * (half as f64 * 0.5) * t + 0.4).cos())
                        as f32
                })
                .collect();

            let mut planner = FftPlanner::<f32>::new();
            let full_fwd = planner.plan_fft_forward(win_size);
            let mut full_buf: Vec<Complex<f32>> =
                signal.iter().map(|&s| Complex::new(s, 0.0)).collect();
            full_fwd.process(&mut full_buf);

            let mut pair = RealFftPair::new(win_size);
            let (sig_pairs, _) = signal.as_chunks::<2>();
            for (dst, chunk) in pair.buf.iter_mut().zip(sig_pairs.iter()) {
                *dst = Complex::new(chunk[0], chunk[1]);
            }
            let mut spec = vec![Complex::new(0.0, 0.0); half + 1];
            pair.forward_packed(&mut spec);

            for (k, (&got, &expected)) in spec.iter().zip(&full_buf[..=half]).enumerate() {
                let err = (got - expected).norm();
                assert!(
                    err < 1e-3,
                    "win_size={win_size} bin {k}: forward R2C drift {err}"
                );
            }

            let unity_rot = vec![Complex::new(1.0, 0.0); half];
            pair.inverse_rotated_packed(&spec, &unity_rot);
            let inv_n = 1.0 / win_size as f32;
            for (m, chunk) in sig_pairs.iter().enumerate() {
                let r0 = pair.buf[m].re * inv_n;
                let r1 = pair.buf[m].im * inv_n;
                assert!(
                    (r0 - chunk[0]).abs() < 1e-5 && (r1 - chunk[1]).abs() < 1e-5,
                    "win_size={win_size} sample pair {m}: roundtrip drift"
                );
            }
        }
    }
}
