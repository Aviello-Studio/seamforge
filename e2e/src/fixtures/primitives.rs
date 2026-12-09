use std::f64::consts::{PI, TAU};
use std::sync::OnceLock;

static SINE_LUT: OnceLock<Box<[f32; 4097]>> = OnceLock::new();

#[derive(Debug, Clone)]
pub struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    pub fn new(seed: u64) -> Self {
        let mut rng = Self {
            state: seed ^ 0x9E37_79B9_7F4A_7C15,
        };
        let _ = rng.next_u64();
        rng
    }

    #[inline]
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[inline]
    pub fn next_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) * (1.0 / ((1u64 << 53) as f64))
    }

    #[inline]
    pub fn next_bipolar(&mut self) -> f64 {
        self.next_f64() * 2.0 - 1.0
    }

    #[inline]
    pub fn next_bipolar_f32(&mut self) -> f32 {
        self.next_bipolar() as f32
    }

    #[inline]
    pub fn next_gaussian_approx(&mut self) -> f64 {
        let mut sum = 0.0;
        for _ in 0..6 {
            sum += self.next_f64();
        }
        (sum - 3.0) * std::f64::consts::SQRT_2
    }

    pub fn fork(&mut self, tag: u64) -> Self {
        let mixed = self.next_u64() ^ tag.wrapping_mul(0xD6E8_FEB8_6659_FD93);
        Self::new(mixed)
    }
}

pub struct SineLut;

impl SineLut {
    #[inline]
    pub fn table() -> &'static [f32; 4097] {
        SINE_LUT.get_or_init(|| {
            let mut arr = Box::new([0.0f32; 4097]);
            for (i, slot) in arr.iter_mut().enumerate() {
                *slot = (TAU * (i as f64) / 4096.0).sin() as f32;
            }
            arr
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PhaseOsc {
    pub phase: u32,
    pub inc: u32,
}

impl PhaseOsc {
    #[inline]
    pub fn new(freq_hz: f64, sample_rate: u32) -> Self {
        Self::with_phase(freq_hz, sample_rate, 0.0)
    }

    #[inline]
    pub fn with_phase(freq_hz: f64, sample_rate: u32, phase_rad: f64) -> Self {
        let norm = (phase_rad / TAU).rem_euclid(1.0);
        let phase = (norm * 4_294_967_296.0).round() as u32;
        Self {
            phase,
            inc: Self::freq_to_inc(freq_hz, sample_rate),
        }
    }

    #[inline]
    pub fn freq_to_inc(freq_hz: f64, sample_rate: u32) -> u32 {
        if sample_rate == 0 {
            return 0;
        }
        ((freq_hz / sample_rate as f64) * 4_294_967_296.0).round() as u32
    }

    #[inline]
    pub fn set_freq(&mut self, freq_hz: f64, sample_rate: u32) {
        self.inc = Self::freq_to_inc(freq_hz, sample_rate);
    }

    #[inline]
    pub fn next_sample(&mut self, lut: &[f32; 4097]) -> f32 {
        let idx = (self.phase >> 20) as usize;
        let frac = ((self.phase >> 10) & 0x3FF) as f32 * (1.0 / 1024.0);
        self.phase = self.phase.wrapping_add(self.inc);
        let a = lut[idx];
        let b = lut[idx + 1];
        a + frac * (b - a)
    }

    #[inline]
    pub fn next_saw(&mut self) -> f32 {
        let out = (self.phase as f32) * (2.0 / 4_294_967_296.0) - 1.0;
        self.phase = self.phase.wrapping_add(self.inc);
        out
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ExpDecay {
    pub val: f32,
    pub coeff: f32,
}

impl ExpDecay {
    #[inline]
    pub fn new(initial: f32, rate_per_sec: f64, sample_rate: u32) -> Self {
        let coeff = if sample_rate == 0 {
            0.0
        } else {
            (-rate_per_sec / sample_rate as f64).exp() as f32
        };
        Self {
            val: initial,
            coeff,
        }
    }

    #[inline]
    pub fn trigger(&mut self, amp: f32) {
        self.val = amp;
    }

    #[inline]
    pub fn step(&mut self) -> f32 {
        let out = self.val;
        self.val *= self.coeff;
        out
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    z1: f64,
    z2: f64,
}

impl Biquad {
    fn identity() -> Self {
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

    fn params(freq_hz: f64, q: f64, sample_rate: u32) -> (f64, f64, f64) {
        let sr = sample_rate.max(1) as f64;
        let fc = freq_hz.clamp(10.0, 0.45 * sr);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        (cos_w0, alpha, 1.0 + alpha)
    }

    fn set_coeffs(&mut self, b0: f64, b1: f64, b2: f64, cos_w0: f64, alpha: f64, a0: f64) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn bandpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self::identity();
        b.set_bandpass(freq_hz, q, sample_rate);
        b
    }

    pub fn lowpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self::identity();
        b.set_lowpass(freq_hz, q, sample_rate);
        b
    }

    pub fn highpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self::identity();
        b.set_highpass(freq_hz, q, sample_rate);
        b
    }

    pub fn set_bandpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let (cos_w0, alpha, a0) = Self::params(freq_hz, q, sample_rate);
        self.set_coeffs(alpha, 0.0, -alpha, cos_w0, alpha, a0);
    }

    pub fn set_lowpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let (cos_w0, alpha, a0) = Self::params(freq_hz, q, sample_rate);
        let omc = 1.0 - cos_w0;
        self.set_coeffs(0.5 * omc, omc, 0.5 * omc, cos_w0, alpha, a0);
    }

    pub fn set_highpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let (cos_w0, alpha, a0) = Self::params(freq_hz, q, sample_rate);
        let opc = 1.0 + cos_w0;
        self.set_coeffs(0.5 * opc, -opc, 0.5 * opc, cos_w0, alpha, a0);
    }

    #[inline]
    pub fn process(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

#[derive(Debug, Clone)]
struct DelayLine {
    buf: Vec<f32>,
    idx: usize,
}

impl DelayLine {
    fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(1)],
            idx: 0,
        }
    }

    #[inline]
    fn read(&self) -> f32 {
        self.buf[self.idx]
    }

    #[inline]
    fn write_advance(&mut self, val: f32) {
        self.buf[self.idx] = val;
        self.idx += 1;
        if self.idx >= self.buf.len() {
            self.idx = 0;
        }
    }
}

#[derive(Debug, Clone)]
pub struct SchroederReverb {
    combs_l: [DelayLine; 4],
    combs_r: [DelayLine; 4],
    comb_lp_l: [f32; 4],
    comb_lp_r: [f32; 4],
    comb_feedback: [f32; 4],
    allpass_l: [DelayLine; 2],
    allpass_r: [DelayLine; 2],
    damp: f32,
}

impl SchroederReverb {
    pub fn new(sample_rate: u32, rt60_sec: f64) -> Self {
        let scale = sample_rate.max(8000) as f64 / 44_100.0;
        let base_combs = [1307usize, 1559, 1847, 2111];
        let r_offsets = [17usize, 23, 29, 37];
        let base_ap = [241usize, 353];
        let rt60 = rt60_sec.clamp(0.2, 6.0);

        let mut comb_feedback = [0.8f32; 4];
        for (i, &c) in base_combs.iter().enumerate() {
            let delay_sec = (c as f64 * scale) / sample_rate.max(1) as f64;
            comb_feedback[i] = (10.0f64.powf(-3.0 * delay_sec / rt60)).clamp(0.4, 0.96) as f32;
        }

        let make_len = |base: usize, extra: usize| -> usize {
            (((base + extra) as f64 * scale).round() as usize).max(16)
        };

        let ap_r_offsets = [11usize, 19];
        Self {
            combs_l: std::array::from_fn(|i| DelayLine::new(make_len(base_combs[i], 0))),
            combs_r: std::array::from_fn(|i| DelayLine::new(make_len(base_combs[i], r_offsets[i]))),
            comb_lp_l: [0.0; 4],
            comb_lp_r: [0.0; 4],
            comb_feedback,
            allpass_l: std::array::from_fn(|i| DelayLine::new(make_len(base_ap[i], 0))),
            allpass_r: std::array::from_fn(|i| {
                DelayLine::new(make_len(base_ap[i], ap_r_offsets[i]))
            }),
            damp: 0.25,
        }
    }

    #[inline]
    pub fn process_stereo(&mut self, in_l: f32, in_r: f32) -> (f32, f32) {
        let mut acc_l = 0.0f32;
        let mut acc_r = 0.0f32;
        let damp = self.damp;
        let one_minus_damp = 1.0 - damp;

        for i in 0..4 {
            let dl = self.combs_l[i].read();
            self.comb_lp_l[i] = dl * one_minus_damp + self.comb_lp_l[i] * damp;
            self.combs_l[i].write_advance(in_l * 0.25 + self.comb_lp_l[i] * self.comb_feedback[i]);
            acc_l += dl;

            let dr = self.combs_r[i].read();
            self.comb_lp_r[i] = dr * one_minus_damp + self.comb_lp_r[i] * damp;
            self.combs_r[i].write_advance(in_r * 0.25 + self.comb_lp_r[i] * self.comb_feedback[i]);
            acc_r += dr;
        }

        let mut out_l = acc_l * 0.25;
        let mut out_r = acc_r * 0.25;
        let ap_g = 0.5f32;
        for i in 0..2 {
            let dl = self.allpass_l[i].read();
            let vl = out_l + dl * ap_g;
            self.allpass_l[i].write_advance(vl);
            out_l = dl - ap_g * vl;

            let dr = self.allpass_r[i].read();
            let vr = out_r + dr * ap_g;
            self.allpass_r[i].write_advance(vr);
            out_r = dr - ap_g * vr;
        }

        (out_l, out_r)
    }
}

#[derive(Clone, Copy)]
pub(super) struct KickTone {
    pub amp: f32,
    pub pitch_start: f64,
    pub pitch_end: f64,
    pub decay_rate: f64,
}

pub(super) fn add_kick(l: &mut [f32], r: &mut [f32], start: usize, sr: u32, tone: KickTone) {
    let lut = SineLut::table();
    let len = ((0.35 * sr as f64) as usize).min(l.len().saturating_sub(start));
    let mut osc = PhaseOsc::new(tone.pitch_start, sr);
    let mut env = ExpDecay::new(tone.amp, tone.decay_rate, sr);
    let sr_f = sr as f64;
    for i in 0..len {
        let t = i as f64 / sr_f;
        let f = tone.pitch_end + (tone.pitch_start - tone.pitch_end) * (-55.0 * t).exp();
        osc.set_freq(f, sr);
        let s = osc.next_sample(lut) * env.step();
        l[start + i] += s;
        r[start + i] += s;
    }
}

pub(super) fn add_snare(
    l: &mut [f32],
    r: &mut [f32],
    start: usize,
    sr: u32,
    amp: f32,
    rng: &mut DeterministicRng,
) {
    let lut = SineLut::table();
    let len = ((0.22 * sr as f64) as usize).min(l.len().saturating_sub(start));
    let mut body = PhaseOsc::new(195.0, sr);
    let mut body_env = ExpDecay::new(amp * 0.55, 28.0, sr);
    let mut noise_env = ExpDecay::new(amp * 0.75, 22.0, sr);
    let mut hp = Biquad::highpass(1500.0, 0.7, sr);
    let mut lp = Biquad::lowpass(6500.0, 0.7, sr);
    for i in 0..len {
        let n = lp.process(hp.process(rng.next_bipolar())) as f32;
        let s = body.next_sample(lut) * body_env.step() + n * noise_env.step();
        l[start + i] += s * 0.95;
        r[start + i] += s * 1.05;
    }
}

#[derive(Clone, Copy)]
pub(super) struct HatTone {
    pub amp: f32,
    pub open: bool,
    pub pan: f32,
}

pub(super) fn add_hat(
    l: &mut [f32],
    r: &mut [f32],
    start: usize,
    sr: u32,
    tone: HatTone,
    rng: &mut DeterministicRng,
) {
    let dur = if tone.open { 0.25 } else { 0.06 };
    let decay = if tone.open { 14.0 } else { 65.0 };
    let len = ((dur * sr as f64) as usize).min(l.len().saturating_sub(start));
    let mut env = ExpDecay::new(tone.amp, decay, sr);
    let mut hp = Biquad::highpass(4200.0, 0.8, sr);
    let lg = (1.0 - tone.pan).clamp(0.2, 1.4);
    let rg = (1.0 + tone.pan).clamp(0.2, 1.4);
    for i in 0..len {
        let n = hp.process(rng.next_bipolar()) as f32 * env.step();
        l[start + i] += n * lg;
        r[start + i] += n * rg;
    }
}

#[derive(Clone, Copy)]
pub(super) enum Vowel {
    A,
    I,
    O,
    E,
}

impl Vowel {
    fn formants(self) -> [(f64, f64, f64); 3] {
        match self {
            Vowel::A => [(730.0, 9.0, 1.0), (1090.0, 11.0, 0.65), (2440.0, 15.0, 0.3)],
            Vowel::I => [
                (270.0, 8.0, 1.0),
                (2290.0, 12.0, 0.55),
                (3010.0, 16.0, 0.35),
            ],
            Vowel::O => [(570.0, 8.5, 1.0), (840.0, 10.5, 0.7), (2410.0, 15.0, 0.25)],
            Vowel::E => [(530.0, 8.5, 1.0), (1840.0, 11.5, 0.6), (2480.0, 15.0, 0.3)],
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct FormantSegment {
    pub start: usize,
    pub len: usize,
    pub sr: u32,
    pub f0_hz: f64,
    pub vowel: Vowel,
    pub amp: f32,
    pub wide_double: bool,
    pub consonants: bool,
}

pub(super) fn add_formant_phrase_segment(
    out_l: &mut [f32],
    out_r: &mut [f32],
    seg: FormantSegment,
    rng: &mut DeterministicRng,
) {
    let lut = SineLut::table();
    let end = (seg.start + seg.len).min(out_l.len());
    if seg.start >= end {
        return;
    }
    let actual_len = end - seg.start;
    let formants = seg.vowel.formants();
    let mut f_l: [Biquad; 3] =
        std::array::from_fn(|j| Biquad::bandpass(formants[j].0, formants[j].1, seg.sr));
    let mut f_r: [Biquad; 3] =
        std::array::from_fn(|j| Biquad::bandpass(formants[j].0, formants[j].1, seg.sr));

    let mut vib = PhaseOsc::new(5.5, seg.sr);
    let mut osc_l = PhaseOsc::new(seg.f0_hz, seg.sr);
    let mut osc_r = PhaseOsc::new(
        if seg.wide_double {
            seg.f0_hz * 0.996
        } else {
            seg.f0_hz
        },
        seg.sr,
    );

    let delay_samples = if seg.wide_double {
        ((0.009 * seg.sr as f64).round() as usize).max(1)
    } else {
        0
    };
    let mut delay_buf = vec![0.0f32; delay_samples.max(1)];
    let mut d_idx = 0usize;

    let plosive_len = ((0.018 * seg.sr as f64) as usize).min(actual_len / 6);
    let fric_start =
        actual_len.saturating_sub(((0.065 * seg.sr as f64) as usize).min(actual_len / 4));
    let mut fric_hp = Biquad::highpass(4800.0, 0.9, seg.sr);
    let fade_edge = ((0.015 * seg.sr as f64) as usize)
        .max(16)
        .min(actual_len / 4);

    let filter_formants = |bank: &mut [Biquad; 3], src: f64| -> f32 {
        (bank[0].process(src) * formants[0].2
            + bank[1].process(src) * formants[1].2
            + bank[2].process(src) * formants[2].2) as f32
    };

    for i in 0..actual_len {
        let v = vib.next_sample(lut) as f64 * 0.012;
        osc_l.set_freq(seg.f0_hz * (1.0 + v), seg.sr);
        osc_r.set_freq(
            (if seg.wide_double {
                seg.f0_hz * 1.004
            } else {
                seg.f0_hz
            }) * (1.0 - v),
            seg.sr,
        );

        let src_l = osc_l.next_saw() as f64;
        let glottal_l = filter_formants(&mut f_l, src_l);

        let mut env = 1.0f32;
        if i < fade_edge {
            env *= i as f32 / fade_edge as f32;
        } else if i + fade_edge > actual_len {
            env *= (actual_len - i) as f32 / fade_edge as f32;
        }

        let mut cons = 0.0f32;
        if seg.consonants {
            if i < plosive_len {
                cons += rng.next_bipolar_f32() * 0.35 * (1.0 - i as f32 / plosive_len as f32);
            }
            if i >= fric_start {
                cons += fric_hp.process(rng.next_bipolar()) as f32 * 0.28;
            }
        }

        let sample_l = (glottal_l * 1.6 * env + cons) * seg.amp;
        if seg.wide_double {
            let src_r = osc_r.next_saw() as f64;
            let glottal_r = filter_formants(&mut f_r, src_r);
            let raw_r = (glottal_r * 1.6 * env + cons) * seg.amp;
            let delayed_r = delay_buf[d_idx];
            delay_buf[d_idx] = raw_r;
            d_idx = (d_idx + 1) % delay_buf.len();
            out_l[seg.start + i] += sample_l;
            out_r[seg.start + i] += delayed_r;
        } else {
            out_l[seg.start + i] += sample_l;
            out_r[seg.start + i] += sample_l;
        }
    }
}

pub(super) fn add_breath(
    l: &mut [f32],
    r: &mut [f32],
    start: usize,
    len: usize,
    sr: u32,
    amp: f32,
    rng: &mut DeterministicRng,
) {
    let end = (start + len).min(l.len());
    if start >= end {
        return;
    }
    let actual = end - start;
    let mut bp = Biquad::bandpass(1200.0, 0.8, sr);
    for i in 0..actual {
        let env = (PI * i as f64 / actual as f64).sin() as f32;
        let b = bp.process(rng.next_bipolar()) as f32 * env * amp;
        l[start + i] += b;
        r[start + i] += b * 0.96;
    }
}

pub(super) fn soft_limit_stereo(l: &mut [f32], r: &mut [f32], peak_target: f32) {
    let max_abs = l
        .iter()
        .chain(r.iter())
        .map(|x| x.abs())
        .fold(0.0f32, f32::max);
    if max_abs > peak_target && max_abs > 1e-9 {
        let g = peak_target / max_abs;
        for x in l.iter_mut().chain(r.iter_mut()) {
            *x *= g;
        }
    }
}
