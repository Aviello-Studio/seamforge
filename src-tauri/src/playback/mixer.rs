use cpal::{FromSample, SizedSample};

const ANTI_CLICK_SEC: f64 = 0.004;
const VOLUME_TAPER_EXP: f32 = 1.6;

pub(super) fn perceptual_gain(volume: f32) -> f32 {
    // Perceptual taper for finer control at low slider positions.
    volume.clamp(0.0, 1.0).powf(VOLUME_TAPER_EXP)
}

pub(super) struct PlaybackEnvelope {
    pub(super) fade_len: usize,
    pub(super) playing: bool,
    pub(super) pausing: bool,
    pub(super) gain_ramp: f32,
    gain_step: f32,
    smoothed_volume: f32,
    pub(super) xfade_remaining: usize,
}

impl PlaybackEnvelope {
    pub(super) fn new(device_sr: f64, init_vol: f32) -> Self {
        let fade_len = ((ANTI_CLICK_SEC * device_sr).round() as usize).max(1);
        Self {
            fade_len,
            playing: false,
            pausing: false,
            gain_ramp: 0.0,
            gain_step: 1.0 / fade_len as f32,
            smoothed_volume: init_vol,
            xfade_remaining: 0,
        }
    }

    #[inline]
    pub(super) fn is_active(&self) -> bool {
        self.playing && !self.pausing
    }

    pub(super) fn reset(&mut self) {
        self.playing = false;
        self.pausing = false;
        self.gain_ramp = 0.0;
        self.xfade_remaining = 0;
    }

    #[inline]
    pub(super) fn step(&mut self, target_vol: f32) -> Option<(f32, f32)> {
        if !self.playing {
            return None;
        }
        if self.pausing {
            self.gain_ramp = (self.gain_ramp - self.gain_step).max(0.0);
            if self.gain_ramp <= 0.0 {
                self.playing = false;
                self.pausing = false;
                return None;
            }
        } else if self.gain_ramp < 1.0 {
            self.gain_ramp = (self.gain_ramp + self.gain_step).min(1.0);
        }

        let delta = target_vol - self.smoothed_volume;
        if delta.abs() <= self.gain_step {
            self.smoothed_volume = target_vol;
        } else {
            self.smoothed_volume += delta.signum() * self.gain_step;
        }
        let gain = self.gain_ramp * self.smoothed_volume;
        let xfade_alpha = if self.xfade_remaining > 0 {
            let a = self.xfade_remaining as f32 / self.fade_len as f32;
            self.xfade_remaining -= 1;
            a
        } else {
            0.0
        };
        Some((gain, xfade_alpha))
    }
}

#[inline]
pub(super) fn fill_silence<T: SizedSample + FromSample<f32>>(buf: &mut [T]) {
    for sample in buf.iter_mut() {
        *sample = T::from_sample(0.0f32);
    }
}

#[derive(Clone, Copy)]
pub(super) struct FrameMix {
    pub(super) idx0: usize,
    pub(super) idx1: usize,
    pub(super) frac: f32,
    pub(super) gain: f32,
    pub(super) xfade_alpha: f32,
}

#[inline]
pub(super) fn write_mixed_frame<T: SizedSample + FromSample<f32>>(
    channels: &[Vec<f32>],
    mix: FrameMix,
    xfade_hold: &[f32],
    prev_out: &mut [f32],
    frame: &mut [T],
) {
    let out_ch = frame.len();
    for (c, out_slot) in frame.iter_mut().enumerate() {
        let raw = sample_for_output_channel(channels, mix.idx0, mix.idx1, mix.frac, c, out_ch);
        let mut sample = raw * mix.gain;
        if mix.xfade_alpha > 0.0 {
            sample = xfade_hold[c] * mix.xfade_alpha + sample * (1.0 - mix.xfade_alpha);
        }
        let clamped = sample.clamp(-1.0, 1.0);
        prev_out[c] = clamped;
        *out_slot = T::from_sample(clamped);
    }
}

#[inline]
pub(super) fn sample_for_output_channel(
    channels: &[Vec<f32>],
    idx0: usize,
    idx1: usize,
    frac: f32,
    out_ch_idx: usize,
    out_channels: usize,
) -> f32 {
    let src_ch = channels.len();
    if src_ch == 0 {
        return 0.0;
    }
    let w0 = 1.0 - frac;
    if out_channels == 1 && src_ch > 1 {
        let mut sum = 0.0f32;
        for ch in channels {
            let s0 = ch.get(idx0).copied().unwrap_or(0.0);
            let s1 = ch.get(idx1).copied().unwrap_or(0.0);
            sum += s0 * w0 + s1 * frac;
        }
        return sum / src_ch as f32;
    }
    if src_ch == 1 {
        return if out_ch_idx < 2 {
            let s0 = channels[0].get(idx0).copied().unwrap_or(0.0);
            let s1 = channels[0].get(idx1).copied().unwrap_or(0.0);
            s0 * w0 + s1 * frac
        } else {
            0.0
        };
    }
    if let Some(ch) = channels.get(out_ch_idx) {
        let s0 = ch.get(idx0).copied().unwrap_or(0.0);
        let s1 = ch.get(idx1).copied().unwrap_or(0.0);
        s0 * w0 + s1 * frac
    } else {
        0.0
    }
}
