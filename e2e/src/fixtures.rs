use std::error::Error;
use std::f64::consts::{PI, TAU};
use std::fmt;
use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use hound::{SampleFormat as HoundSampleFormat, WavReader, WavSpec, WavWriter};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);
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
    pub fn bandpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        b.set_bandpass(freq_hz, q, sample_rate);
        b
    }

    pub fn lowpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        b.set_lowpass(freq_hz, q, sample_rate);
        b
    }

    pub fn highpass(freq_hz: f64, q: f64, sample_rate: u32) -> Self {
        let mut b = Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
            z1: 0.0,
            z2: 0.0,
        };
        b.set_highpass(freq_hz, q, sample_rate);
        b
    }

    pub fn set_bandpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let sr = sample_rate.max(1) as f64;
        let fc = freq_hz.clamp(10.0, 0.45 * sr);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.b1 = 0.0;
        self.b2 = -alpha / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn set_lowpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let sr = sample_rate.max(1) as f64;
        let fc = freq_hz.clamp(10.0, 0.45 * sr);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        let omc = 1.0 - cos_w0;
        self.b0 = (0.5 * omc) / a0;
        self.b1 = omc / a0;
        self.b2 = (0.5 * omc) / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    pub fn set_highpass(&mut self, freq_hz: f64, q: f64, sample_rate: u32) {
        let sr = sample_rate.max(1) as f64;
        let fc = freq_hz.clamp(10.0, 0.45 * sr);
        let w0 = TAU * fc / sr;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q.max(0.1));
        let a0 = 1.0 + alpha;
        let opc = 1.0 + cos_w0;
        self.b0 = (0.5 * opc) / a0;
        self.b1 = -opc / a0;
        self.b2 = (0.5 * opc) / a0;
        self.a1 = (-2.0 * cos_w0) / a0;
        self.a2 = (1.0 - alpha) / a0;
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

        Self {
            combs_l: [
                DelayLine::new(make_len(base_combs[0], 0)),
                DelayLine::new(make_len(base_combs[1], 0)),
                DelayLine::new(make_len(base_combs[2], 0)),
                DelayLine::new(make_len(base_combs[3], 0)),
            ],
            combs_r: [
                DelayLine::new(make_len(base_combs[0], r_offsets[0])),
                DelayLine::new(make_len(base_combs[1], r_offsets[1])),
                DelayLine::new(make_len(base_combs[2], r_offsets[2])),
                DelayLine::new(make_len(base_combs[3], r_offsets[3])),
            ],
            comb_lp_l: [0.0; 4],
            comb_lp_r: [0.0; 4],
            comb_feedback,
            allpass_l: [
                DelayLine::new(make_len(base_ap[0], 0)),
                DelayLine::new(make_len(base_ap[1], 0)),
            ],
            allpass_r: [
                DelayLine::new(make_len(base_ap[0], 11)),
                DelayLine::new(make_len(base_ap[1], 19)),
            ],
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WavEncoding {
    Pcm16,
    Pcm24,
    Float32,
}

#[derive(Debug)]
pub struct FixtureError(pub String);

impl fmt::Display for FixtureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FixtureError: {}", self.0)
    }
}

impl Error for FixtureError {}

impl From<std::io::Error> for FixtureError {
    fn from(err: std::io::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<hound::Error> for FixtureError {
    fn from(err: hound::Error) -> Self {
        Self(err.to_string())
    }
}

#[derive(Debug)]
pub struct TempWav {
    path: PathBuf,
    sample_rate: u32,
    channels: usize,
    frames: usize,
    encoding: WavEncoding,
    delete_on_drop: bool,
}

impl TempWav {
    pub fn write(
        prefix: &str,
        channels: &[Vec<f32>],
        sample_rate: u32,
        encoding: WavEncoding,
    ) -> Result<Self, FixtureError> {
        Self::write_with_seed(prefix, channels, sample_rate, encoding, 0x9E37_79B9_7F4A_7C15)
    }

    pub fn write_with_seed(
        prefix: &str,
        channels: &[Vec<f32>],
        sample_rate: u32,
        encoding: WavEncoding,
        dither_seed: u64,
    ) -> Result<Self, FixtureError> {
        if channels.is_empty() || channels[0].is_empty() || sample_rate == 0 {
            return Err(FixtureError("cannot write empty WAV buffer".to_string()));
        }
        let frames = channels[0].len();
        if channels.iter().any(|c| c.len() != frames) {
            return Err(FixtureError("channel length mismatch".to_string()));
        }

        let safe_prefix: String = prefix
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "sf_e2e_{}_{}_{}.wav",
            safe_prefix,
            std::process::id(),
            id
        ));

        let (bits_per_sample, sample_format) = match encoding {
            WavEncoding::Pcm16 => (16, HoundSampleFormat::Int),
            WavEncoding::Pcm24 => (24, HoundSampleFormat::Int),
            WavEncoding::Float32 => (32, HoundSampleFormat::Float),
        };
        let spec = WavSpec {
            channels: u16::try_from(channels.len())
                .map_err(|_| FixtureError("too many channels".to_string()))?,
            sample_rate,
            bits_per_sample,
            sample_format,
        };

        let file = File::create(&path)?;
        let mut buf = BufWriter::with_capacity(262_144, file);

        // Fast chunked PCM16 stereo writer avoids 27M+ non-inlined write_sample calls in debug builds
        if encoding == WavEncoding::Pcm16 && channels.len() == 2 && frames.saturating_mul(4) <= (u32::MAX as usize - 36) {
            use std::io::Write;
            let data_bytes = (frames * 4) as u32;
            let riff_size = 36u32 + data_bytes;
            let byte_rate = sample_rate * 4;
            let mut hdr = [0u8; 44];
            hdr[0..4].copy_from_slice(b"RIFF");
            hdr[4..8].copy_from_slice(&riff_size.to_le_bytes());
            hdr[8..12].copy_from_slice(b"WAVE");
            hdr[12..16].copy_from_slice(b"fmt ");
            hdr[16..20].copy_from_slice(&16u32.to_le_bytes());
            hdr[20..22].copy_from_slice(&1u16.to_le_bytes());
            hdr[22..24].copy_from_slice(&2u16.to_le_bytes());
            hdr[24..28].copy_from_slice(&sample_rate.to_le_bytes());
            hdr[28..32].copy_from_slice(&byte_rate.to_le_bytes());
            hdr[32..34].copy_from_slice(&4u16.to_le_bytes());
            hdr[34..36].copy_from_slice(&16u16.to_le_bytes());
            hdr[36..40].copy_from_slice(b"data");
            hdr[40..44].copy_from_slice(&data_bytes.to_le_bytes());
            buf.write_all(&hdr)?;

            let ch0 = &channels[0];
            let ch1 = &channels[1];
            let mut rng_state = dither_seed ^ 0x9E37_79B9_7F4A_7C15;
            if rng_state == 0 {
                rng_state = 0x9E37_79B9_7F4A_7C15;
            }
            let mut chunk = [0u8; 65_536];
            let mut pos = 0usize;
            for i in 0..frames {
                rng_state ^= rng_state << 13;
                rng_state ^= rng_state >> 7;
                rng_state ^= rng_state << 17;
                let tpdf0 = ((rng_state >> 48) as i64) - (((rng_state >> 32) & 0xFFFF) as i64);
                let s0 = ch0[i];
                let q0 = if s0.is_finite() {
                    let scaled = (s0.clamp(-1.0, 1.0) as f64 * (32_767.0 * 65_536.0)) as i64;
                    ((scaled + tpdf0 + 32_768) >> 16).clamp(-32_768, 32_767) as i16
                } else {
                    0
                };

                rng_state ^= rng_state << 13;
                rng_state ^= rng_state >> 7;
                rng_state ^= rng_state << 17;
                let tpdf1 = ((rng_state >> 48) as i64) - (((rng_state >> 32) & 0xFFFF) as i64);
                let s1 = ch1[i];
                let q1 = if s1.is_finite() {
                    let scaled = (s1.clamp(-1.0, 1.0) as f64 * (32_767.0 * 65_536.0)) as i64;
                    ((scaled + tpdf1 + 32_768) >> 16).clamp(-32_768, 32_767) as i16
                } else {
                    0
                };

                let b0 = q0.to_le_bytes();
                let b1 = q1.to_le_bytes();
                chunk[pos] = b0[0];
                chunk[pos + 1] = b0[1];
                chunk[pos + 2] = b1[0];
                chunk[pos + 3] = b1[1];
                pos += 4;
                if pos == chunk.len() {
                    buf.write_all(&chunk)?;
                    pos = 0;
                }
            }
            if pos > 0 {
                buf.write_all(&chunk[..pos])?;
            }
            buf.flush()?;
        } else {
            let mut writer = WavWriter::new(buf, spec)?;

            match encoding {
                WavEncoding::Pcm16 => {
                    let mut rng = DeterministicRng::new(dither_seed);
                    for i in 0..frames {
                        for ch in channels {
                            let s = ch[i];
                            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) as f64 } else { 0.0 };
                            let dither = (rng.next_f64() - rng.next_f64()) / 32_768.0;
                            let q = ((clamped + dither) * 32_767.0)
                                .round()
                                .clamp(-32_768.0, 32_767.0) as i16;
                            writer.write_sample(q)?;
                        }
                    }
                }
                WavEncoding::Pcm24 => {
                    for i in 0..frames {
                        for ch in channels {
                            let s = ch[i];
                            let clamped = if s.is_finite() { s.clamp(-1.0, 1.0) as f64 } else { 0.0 };
                            let q = (clamped * 8_388_607.0)
                                .round()
                                .clamp(-8_388_608.0, 8_388_607.0) as i32;
                            writer.write_sample(q)?;
                        }
                    }
                }
                WavEncoding::Float32 => {
                    for i in 0..frames {
                        for ch in channels {
                            let s = ch[i];
                            let val = if s.is_finite() { s } else { 0.0 };
                            writer.write_sample(val)?;
                        }
                    }
                }
            }

            writer.finalize()?;
        }

        Ok(Self {
            path,
            sample_rate,
            channels: channels.len(),
            frames,
            encoding,
            delete_on_drop: true,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    pub fn channels(&self) -> usize {
        self.channels
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn duration_sec(&self) -> f64 {
        self.frames as f64 / self.sample_rate as f64
    }

    pub fn encoding(&self) -> WavEncoding {
        self.encoding
    }

    pub fn set_delete_on_drop(&mut self, delete: bool) {
        self.delete_on_drop = delete;
    }
}

impl Drop for TempWav {
    fn drop(&mut self) {
        if self.delete_on_drop {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedWav {
    pub channels: Vec<Vec<f32>>,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub encoding: WavEncoding,
    pub frames: usize,
    pub duration_sec: f64,
}

pub fn read_wav(path: &Path) -> Result<DecodedWav, FixtureError> {
    let mut reader = WavReader::open(path)?;
    let spec = reader.spec();
    let num_ch = spec.channels.max(1) as usize;
    let sr = spec.sample_rate;
    let total_samples = reader.len() as usize;
    let est_frames = total_samples / num_ch;
    let mut channels = vec![Vec::with_capacity(est_frames); num_ch];

    let encoding = match (spec.sample_format, spec.bits_per_sample) {
        (HoundSampleFormat::Int, 16) => {
            for (idx, sample) in reader.samples::<i16>().enumerate() {
                let s = sample? as f32 / 32_768.0;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm16
        }
        (HoundSampleFormat::Int, 24) => {
            for (idx, sample) in reader.samples::<i32>().enumerate() {
                let s = sample? as f32 / 8_388_608.0;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm24
        }
        (HoundSampleFormat::Int, 32) => {
            for (idx, sample) in reader.samples::<i32>().enumerate() {
                let s = (sample? as f64 / 2_147_483_648.0) as f32;
                channels[idx % num_ch].push(s);
            }
            WavEncoding::Pcm24
        }
        (HoundSampleFormat::Float, 32) => {
            for (idx, sample) in reader.samples::<f32>().enumerate() {
                channels[idx % num_ch].push(sample?);
            }
            WavEncoding::Float32
        }
        (fmt, bits) => {
            return Err(FixtureError(format!(
                "unsupported WAV format: {:?} {} bits",
                fmt, bits
            )));
        }
    };

    let frames = channels.first().map_or(0, Vec::len);
    Ok(DecodedWav {
        channels,
        sample_rate: sr,
        bits_per_sample: spec.bits_per_sample,
        encoding,
        frames,
        duration_sec: frames as f64 / sr.max(1) as f64,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpectedRegime {
    Metered,
    ElasticRubato,
    BeatlessContinuous,
}

#[derive(Debug, Clone)]
pub struct ExpectedLoopRegion {
    pub start_sec: f64,
    pub end_sec: f64,
    pub period_sec: f64,
    pub bars: Option<u32>,
    pub tolerance_sec: f64,
}

#[derive(Debug, Clone)]
pub struct FixtureMetadata {
    pub id: &'static str,
    pub sample_rate: u32,
    pub channels: usize,
    pub duration_sec: f64,
    pub expected_regime: ExpectedRegime,
    pub planted_bpm: Option<f64>,
    pub bpm_tolerance: f64,
    pub allow_half_double_bpm: bool,
    pub planted_beats_per_bar: Option<u32>,
    pub planted_downbeat_sec: Option<f64>,
    pub tuning_a4_hz: f64,
    pub has_vocals: bool,
    pub sub_bass_present: bool,
    pub expected_loop_regions: Vec<ExpectedLoopRegion>,
    pub forbidden_cut_windows: Vec<(f64, f64)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureSpec {
    // 12 Genre families
    Edm128BuildupDrop,
    Dnb174BreakSub,
    Phonk75HalfTime,
    Techno132Driving,
    PopVocalCenter115 { different_verses: bool },
    PopVocalWideDouble115,
    Rap92BeatAdlibs,
    Rock148LiveDrift,
    Metal206DoubleKick,
    OrchestralStringsBrass,
    AmbientPads30s,
    AcousticFingerpicked96,
    ClassicalSoloPiano96,
    RubatoPiano,
    BeatlessDrone,
    Odd3_4,
    Odd5_4,
    Odd7_8,
    Odd11_8,
    // 8 Boundary families
    Short2_4s,
    Short4_5s,
    LongTrack5MinPlus,
    SilenceAndFadeOutTails,
    DcOffsetTrack,
    Mono1Ch,
    WideStereo2Ch,
    HotClipping0dbfs,
    QuietMinus40dbfs,
    HalfTimeTrap72,
    DoubleTimeTrap176,
    Tuning432Hz,
    Tuning445Hz,
}

#[derive(Debug)]
pub struct GeneratedFixture {
    pub wav: TempWav,
    pub channels: Vec<Vec<f32>>,
    pub meta: FixtureMetadata,
}

pub fn generate_fixture(
    spec: FixtureSpec,
    sample_rate: u32,
    encoding: WavEncoding,
    seed: u64,
) -> Result<GeneratedFixture, FixtureError> {
    if sample_rate == 0 {
        return Err(FixtureError("sample_rate must be > 0".to_string()));
    }
    let mut rng = DeterministicRng::new(seed);
    let (channels, meta) = match spec {
        FixtureSpec::Edm128BuildupDrop => synth_edm_128(sample_rate, &mut rng),
        FixtureSpec::Dnb174BreakSub => synth_dnb_174(sample_rate, &mut rng),
        FixtureSpec::Phonk75HalfTime => synth_phonk_75(sample_rate, &mut rng),
        FixtureSpec::Techno132Driving => synth_techno_132(sample_rate, &mut rng),
        FixtureSpec::PopVocalCenter115 { different_verses } => {
            synth_pop_vocal(sample_rate, false, different_verses, &mut rng)
        }
        FixtureSpec::PopVocalWideDouble115 => synth_pop_vocal(sample_rate, true, false, &mut rng),
        FixtureSpec::Rap92BeatAdlibs => synth_rap_92(sample_rate, &mut rng),
        FixtureSpec::Rock148LiveDrift => synth_rock_metal(sample_rate, false, &mut rng),
        FixtureSpec::Metal206DoubleKick => synth_rock_metal(sample_rate, true, &mut rng),
        FixtureSpec::OrchestralStringsBrass => synth_orchestral(sample_rate, &mut rng),
        FixtureSpec::AmbientPads30s => synth_ambient_pads(sample_rate, &mut rng),
        FixtureSpec::AcousticFingerpicked96 => synth_acoustic_classical(sample_rate, false, &mut rng),
        FixtureSpec::ClassicalSoloPiano96 => synth_acoustic_classical(sample_rate, true, &mut rng),
        FixtureSpec::RubatoPiano => synth_rubato_piano(sample_rate, &mut rng),
        FixtureSpec::BeatlessDrone => synth_beatless_drone(sample_rate, &mut rng),
        FixtureSpec::Odd3_4 => synth_odd_meter(sample_rate, 3, 108.0, "odd_3_4", &mut rng),
        FixtureSpec::Odd5_4 => synth_odd_meter(sample_rate, 5, 116.0, "odd_5_4", &mut rng),
        FixtureSpec::Odd7_8 => synth_odd_meter(sample_rate, 7, 180.0, "odd_7_8", &mut rng),
        FixtureSpec::Odd11_8 => synth_odd_meter(sample_rate, 11, 185.0, "odd_11_8", &mut rng),
        FixtureSpec::Short2_4s => synth_short_track(sample_rate, 2.4, 1.0, "short_2_4s", &mut rng),
        FixtureSpec::Short4_5s => synth_short_track(sample_rate, 4.5, 2.0, "short_4_5s", &mut rng),
        FixtureSpec::LongTrack5MinPlus => synth_long_track(sample_rate, &mut rng),
        FixtureSpec::SilenceAndFadeOutTails => synth_silence_fade_tails(sample_rate, &mut rng),
        FixtureSpec::DcOffsetTrack => synth_dc_offset_track(sample_rate, &mut rng),
        FixtureSpec::Mono1Ch => synth_mono_1ch(sample_rate, &mut rng),
        FixtureSpec::WideStereo2Ch => synth_wide_stereo_2ch(sample_rate, &mut rng),
        FixtureSpec::HotClipping0dbfs => synth_clipping_or_quiet(sample_rate, true, &mut rng),
        FixtureSpec::QuietMinus40dbfs => synth_clipping_or_quiet(sample_rate, false, &mut rng),
        FixtureSpec::HalfTimeTrap72 => synth_half_double_trap(sample_rate, true, &mut rng),
        FixtureSpec::DoubleTimeTrap176 => synth_half_double_trap(sample_rate, false, &mut rng),
        FixtureSpec::Tuning432Hz => synth_non440_tuning(sample_rate, 432.0, "tuning_432hz", &mut rng),
        FixtureSpec::Tuning445Hz => synth_non440_tuning(sample_rate, 445.0, "tuning_445hz", &mut rng),
    };

    let wav = TempWav::write_with_seed(meta.id, &channels, sample_rate, encoding, seed)?;
    Ok(GeneratedFixture { wav, channels, meta })
}

// ============================================================================
// Shared Synthesis Helpers
// ============================================================================

fn add_kick(l: &mut [f32], r: &mut [f32], start: usize, sr: u32, amp: f32, pitch_start: f64, pitch_end: f64, decay_rate: f64) {
    let lut = SineLut::table();
    let len = ((0.35 * sr as f64) as usize).min(l.len().saturating_sub(start));
    let mut osc = PhaseOsc::new(pitch_start, sr);
    let mut env = ExpDecay::new(amp, decay_rate, sr);
    let sr_f = sr as f64;
    for i in 0..len {
        let t = i as f64 / sr_f;
        let f = pitch_end + (pitch_start - pitch_end) * (-55.0 * t).exp();
        osc.set_freq(f, sr);
        let s = osc.next_sample(lut) * env.step();
        l[start + i] += s;
        r[start + i] += s;
    }
}

fn add_snare(l: &mut [f32], r: &mut [f32], start: usize, sr: u32, amp: f32, rng: &mut DeterministicRng) {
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

fn add_hat(l: &mut [f32], r: &mut [f32], start: usize, sr: u32, amp: f32, open: bool, pan: f32, rng: &mut DeterministicRng) {
    let dur = if open { 0.25 } else { 0.06 };
    let decay = if open { 14.0 } else { 65.0 };
    let len = ((dur * sr as f64) as usize).min(l.len().saturating_sub(start));
    let mut env = ExpDecay::new(amp, decay, sr);
    let mut hp = Biquad::highpass(4200.0, 0.8, sr);
    let lg = (1.0 - pan).clamp(0.2, 1.4);
    let rg = (1.0 + pan).clamp(0.2, 1.4);
    for i in 0..len {
        let n = hp.process(rng.next_bipolar()) as f32 * env.step();
        l[start + i] += n * lg;
        r[start + i] += n * rg;
    }
}

#[derive(Clone, Copy)]
enum Vowel {
    A,
    I,
    O,
    E,
}

impl Vowel {
    fn formants(self) -> [(f64, f64, f64); 3] {
        match self {
            Vowel::A => [(730.0, 9.0, 1.0), (1090.0, 11.0, 0.65), (2440.0, 15.0, 0.3)],
            Vowel::I => [(270.0, 8.0, 1.0), (2290.0, 12.0, 0.55), (3010.0, 16.0, 0.35)],
            Vowel::O => [(570.0, 8.5, 1.0), (840.0, 10.5, 0.7), (2410.0, 15.0, 0.25)],
            Vowel::E => [(530.0, 8.5, 1.0), (1840.0, 11.5, 0.6), (2480.0, 15.0, 0.3)],
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn add_formant_phrase_segment(
    out_l: &mut [f32],
    out_r: &mut [f32],
    start: usize,
    len: usize,
    sr: u32,
    f0_hz: f64,
    vowel: Vowel,
    amp: f32,
    wide_double: bool,
    consonants: bool,
    rng: &mut DeterministicRng,
) {
    let lut = SineLut::table();
    let end = (start + len).min(out_l.len());
    if start >= end {
        return;
    }
    let actual_len = end - start;
    let formants = vowel.formants();
    let mut f1_l = Biquad::bandpass(formants[0].0, formants[0].1, sr);
    let mut f2_l = Biquad::bandpass(formants[1].0, formants[1].1, sr);
    let mut f3_l = Biquad::bandpass(formants[2].0, formants[2].1, sr);
    let mut f1_r = Biquad::bandpass(formants[0].0, formants[0].1, sr);
    let mut f2_r = Biquad::bandpass(formants[1].0, formants[1].1, sr);
    let mut f3_r = Biquad::bandpass(formants[2].0, formants[2].1, sr);

    let mut vib = PhaseOsc::new(5.5, sr);
    let mut osc_l = PhaseOsc::new(f0_hz, sr);
    let mut osc_r = PhaseOsc::new(if wide_double { f0_hz * 0.996 } else { f0_hz }, sr);

    let delay_samples = if wide_double { ((0.009 * sr as f64).round() as usize).max(1) } else { 0 };
    let mut delay_buf = vec![0.0f32; delay_samples.max(1)];
    let mut d_idx = 0usize;

    let plosive_len = ((0.018 * sr as f64) as usize).min(actual_len / 6);
    let fric_start = actual_len.saturating_sub(((0.065 * sr as f64) as usize).min(actual_len / 4));
    let mut fric_hp = Biquad::highpass(4800.0, 0.9, sr);
    let fade_edge = ((0.015 * sr as f64) as usize).max(16).min(actual_len / 4);

    for i in 0..actual_len {
        let v = vib.next_sample(lut) as f64 * 0.012;
        osc_l.set_freq(f0_hz * (1.0 + v), sr);
        osc_r.set_freq((if wide_double { f0_hz * 1.004 } else { f0_hz }) * (1.0 - v), sr);

        let src_l = osc_l.next_saw() as f64;
        let glottal_l = (f1_l.process(src_l) * formants[0].2
            + f2_l.process(src_l) * formants[1].2
            + f3_l.process(src_l) * formants[2].2) as f32;

        let mut env = 1.0f32;
        if i < fade_edge {
            env *= i as f32 / fade_edge as f32;
        } else if i + fade_edge > actual_len {
            env *= (actual_len - i) as f32 / fade_edge as f32;
        }

        let mut cons = 0.0f32;
        if consonants {
            if i < plosive_len {
                cons += rng.next_bipolar_f32() * 0.35 * (1.0 - i as f32 / plosive_len as f32);
            }
            if i >= fric_start {
                cons += fric_hp.process(rng.next_bipolar()) as f32 * 0.28;
            }
        }

        let sample_l = (glottal_l * 1.6 * env + cons) * amp;
        if wide_double {
            let src_r = osc_r.next_saw() as f64;
            let glottal_r = (f1_r.process(src_r) * formants[0].2
                + f2_r.process(src_r) * formants[1].2
                + f3_r.process(src_r) * formants[2].2) as f32;
            let raw_r = (glottal_r * 1.6 * env + cons) * amp;
            let delayed_r = delay_buf[d_idx];
            delay_buf[d_idx] = raw_r;
            d_idx = (d_idx + 1) % delay_buf.len();
            out_l[start + i] += sample_l;
            out_r[start + i] += delayed_r;
        } else {
            out_l[start + i] += sample_l;
            out_r[start + i] += sample_l;
        }
    }
}

fn add_breath(l: &mut [f32], r: &mut [f32], start: usize, len: usize, sr: u32, amp: f32, rng: &mut DeterministicRng) {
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

fn soft_limit_stereo(l: &mut [f32], r: &mut [f32], peak_target: f32) {
    let mut max_abs = 0.0f32;
    for &x in l.iter().chain(r.iter()) {
        max_abs = max_abs.max(x.abs());
    }
    if max_abs > peak_target && max_abs > 1e-9 {
        let g = peak_target / max_abs;
        for x in l.iter_mut() {
            *x *= g;
        }
        for x in r.iter_mut() {
            *x *= g;
        }
    }
}

// ============================================================================
// 12 Genre Fixtures
// ============================================================================

fn synth_edm_128(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 128.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec; // 7.500s
    let total_sec = 3.0 * phrase_sec; // 22.500s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let chords = [174.61, 207.65, 261.63, 349.23];
    let mut saws_l: Vec<PhaseOsc> = chords.iter().map(|&f| PhaseOsc::new(f * 1.004, sr)).collect();
    let mut saws_r: Vec<PhaseOsc> = chords.iter().map(|&f| PhaseOsc::new(f * 0.996, sr)).collect();
    let mut sub_osc = PhaseOsc::new(58.27, sr);
    let mut buildup_hp_l = Biquad::highpass(260.0, 0.707, sr);
    let mut buildup_hp_r = Biquad::highpass(260.0, 0.707, sr);
    let mut hat_hp = Biquad::highpass(3200.0, 0.8, sr);

    let p1 = (phrase_sec * sr as f64).round() as usize;
    let beat_frames = beat_sec * sr as f64;

    for i in 0..frames {
        let t = i as f64 / sr as f64;
        let in_drop = i >= p1;

        let mut pad_l = 0.0f32;
        let mut pad_r = 0.0f32;
        for c in 0..4 {
            pad_l += saws_l[c].next_saw() * 0.08;
            pad_r += saws_r[c].next_saw() * 0.08;
        }

        if !in_drop {
            let progress = (i as f64 / p1 as f64).clamp(0.0, 1.0) as f32;
            let hp_l = buildup_hp_l.process(pad_l as f64) as f32;
            let hp_r = buildup_hp_r.process(pad_r as f64) as f32;
            let sub_beat = ((i as f64) / (beat_frames * 0.25)).fract();
            let roll_env = (-24.0 * sub_beat).exp() as f32 * (0.03 + 0.17 * progress);
            let roll_noise = hat_hp.process(rng.next_bipolar()) as f32 * roll_env;
            l[i] = hp_l + roll_noise;
            r[i] = hp_r + roll_noise;
        } else {
            let t_drop = (i - p1) as f64 / sr as f64;
            let t_b = (t_drop % beat_sec).max(0.0);
            let duck = (1.0 - (-18.0 * t_b).exp()) as f32;
            let sub = sub_osc.next_sample(lut) * 0.38 * duck;
            l[i] = sub + pad_l * (0.55 + 0.45 * duck);
            r[i] = sub + pad_r * (0.55 + 0.45 * duck);
        }
        let _ = t;
    }

    // Drop kicks and offbeat hats in phrases 1 and 2
    for b in 16..48 {
        let start = (b as f64 * beat_frames).round() as usize;
        if start < frames {
            add_kick(&mut l, &mut r, start, sr, 0.48, 183.0, 48.0, 34.0);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, 0.20, true, 0.15, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: "edm_128_buildup_drop",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(128.0),
        bpm_tolerance: 2.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.08,
        }],
        forbidden_cut_windows: vec![(0.0, 7.3)],
    };
    (vec![l, r], meta)
}

fn synth_dnb_174(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 174.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec;
    let total_sec = 4.0 * phrase_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut sub = PhaseOsc::new(55.0, sr);
    let mut reese_l = PhaseOsc::new(110.4, sr);
    let mut reese_r = PhaseOsc::new(109.6, sr);

    for i in 0..frames {
        let s = sub.next_sample(lut) * 0.35;
        l[i] = s + reese_l.next_saw() * 0.12;
        r[i] = s + reese_r.next_saw() * 0.12;
    }

    let beat_frames = beat_sec * sr as f64;
    for bar in 0..16 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 2.5] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, 0.50, 175.0, 52.0, 38.0);
            }
        }
        for &sb in &[1.0, 3.0] {
            let idx = ((bar_b + sb) * beat_frames).round() as usize;
            if idx < frames {
                add_snare(&mut l, &mut r, idx, sr, 0.45, rng);
            }
        }
        for &gb in &[1.75, 3.75] {
            let idx = ((bar_b + gb) * beat_frames).round() as usize;
            if idx < frames {
                add_snare(&mut l, &mut r, idx, sr, 0.14, rng);
            }
        }
        for step in 0..16 {
            let idx = ((bar_b + step as f64 * 0.25) * beat_frames).round() as usize;
            if idx < frames {
                add_hat(&mut l, &mut r, idx, sr, 0.13, false, -0.2, rng);
            }
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: "dnb_174_break_sub",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(174.0),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.08,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_phonk_75(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 75.0;
    let beat_sec = 60.0 / bpm; // 0.800s
    let bar_sec = 4.0 * beat_sec; // 3.200s
    let phrase_sec = 2.0 * bar_sec; // 6.400s
    let total_sec = 4.0 * phrase_sec; // 25.600s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let beat_frames = beat_sec * sr as f64;

    let mut bass_osc = PhaseOsc::new(43.65, sr);
    for i in 0..frames {
        let t_bar = (i as f64 / sr as f64) % bar_sec;
        let f = if t_bar < 2.0 * beat_sec { 43.65 } else { 51.91 };
        bass_osc.set_freq(f, sr);
        let raw = (bass_osc.next_sample(lut) * 1.8).tanh() * 0.34;
        l[i] = raw;
        r[i] = raw;
    }

    for bar in 0..8 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 0.75, 2.5] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, 0.48, 160.0, 44.0, 30.0);
            }
        }
        // Half-time clap/snare on beat 2
        let sn = ((bar_b + 2.0) * beat_frames).round() as usize;
        if sn < frames {
            add_snare(&mut l, &mut r, sn, sr, 0.45, rng);
        }
        // Dense 16th hi-hats (0.200s grid)
        for step in 0..16 {
            let idx = ((bar_b + step as f64 * 0.25) * beat_frames).round() as usize;
            if idx < frames {
                add_hat(&mut l, &mut r, idx, sr, 0.14, false, 0.25, rng);
            }
        }
        // Syncopated Memphis cowbell
        for &cb in &[0.5, 1.25, 2.25, 3.0, 3.5] {
            let start = ((bar_b + cb) * beat_frames).round() as usize;
            let len = ((0.18 * sr as f64) as usize).min(frames.saturating_sub(start));
            let mut c1 = PhaseOsc::new(540.0, sr);
            let mut c2 = PhaseOsc::new(800.0, sr);
            let mut env = ExpDecay::new(0.22, 18.0, sr);
            for k in 0..len {
                let s = (c1.next_sample(lut) + 0.7 * c2.next_sample(lut)) * env.step();
                l[start + k] += s * 0.9;
                r[start + k] += s * 1.1;
            }
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: "phonk_75_halftime",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(75.0),
        bpm_tolerance: 2.0,
        allow_half_double_bpm: true, // 75 or 150 BPM
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(2),
            tolerance_sec: 0.08,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_techno_132(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 132.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec; // 7.2727s
    let total_sec = 3.0 * phrase_sec; // 21.818s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let p1 = (phrase_sec * sr as f64).round() as usize;
    let beat_frames = beat_sec * sr as f64;

    let mut rumble_lp = Biquad::lowpass(95.0, 0.8, sr);
    let mut rumble_hp = Biquad::highpass(40.0, 0.707, sr);
    let mut acid_car = PhaseOsc::new(110.0, sr);
    let mut acid_mod = PhaseOsc::new(220.0, sr);

    for i in 0..frames {
        if i >= p1 {
            let t_b = ((i - p1) as f64 / sr as f64) % beat_sec;
            let rumble_env = ((t_b / beat_sec) * PI).sin() as f32 * 0.45;
            let rum = rumble_lp.process(rumble_hp.process(rng.next_bipolar())) as f32 * rumble_env * 2.2;
            let acid_step = (((i - p1) as f64 / (beat_frames * 0.25)) as usize) % 4;
            let acid_f = [110.0, 110.0, 146.83, 164.81][acid_step];
            acid_car.set_freq(acid_f, sr);
            acid_mod.set_freq(acid_f * 2.0, sr);
            let m = acid_mod.next_sample(lut) * 0.8;
            let acid = (acid_car.next_sample(lut) + m * 0.5).tanh() * 0.14;
            l[i] += rum + acid;
            r[i] += rum + acid * 0.92;
        }
    }

    for b in 0..48 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, 0.50, 196.0, 46.0, 36.0);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, 0.19, true, 0.0, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: "techno_132_driving",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(132.0),
        bpm_tolerance: 2.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.08,
        }],
        forbidden_cut_windows: vec![(0.0, 7.1)],
    };
    (vec![l, r], meta)
}

fn synth_pop_vocal(
    sr: u32,
    wide_double: bool,
    different_verses: bool,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 115.0;
    let beat_sec = 60.0 / bpm;
    let bar_sec = 4.0 * beat_sec;
    let phrase_sec = 4.0 * bar_sec; // 8.3478s
    let total_sec = 3.0 * phrase_sec; // 25.043s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let mut p1_l = PhaseOsc::new(220.0, sr);
    let mut p2_l = PhaseOsc::new(261.63, sr);
    let mut p3_l = PhaseOsc::new(329.63, sr);
    let mut p1_r = PhaseOsc::with_phase(220.0, sr, PI * 0.45);
    let mut p2_r = PhaseOsc::with_phase(261.63, sr, PI * 0.45);
    let mut p3_r = PhaseOsc::with_phase(329.63, sr, PI * 0.45);

    for i in 0..frames {
        l[i] = (p1_l.next_sample(lut) + p2_l.next_sample(lut) + p3_l.next_sample(lut)) * 0.09;
        r[i] = (p1_r.next_sample(lut) + p2_r.next_sample(lut) + p3_r.next_sample(lut)) * 0.09;
    }

    let beat_frames = beat_sec * sr as f64;
    for b in 0..48 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, 0.34, 150.0, 54.0, 32.0);
        }
        if b % 2 == 1 {
            add_snare(&mut l, &mut r, idx, sr, 0.24, rng);
        }
    }

    let chorus_melody = [
        (261.63, Vowel::A),
        (293.66, Vowel::E),
        (329.63, Vowel::I),
        (293.66, Vowel::O),
        (261.63, Vowel::A),
        (246.94, Vowel::E),
    ];
    let alt_melody_a = [
        (220.00, Vowel::O),
        (246.94, Vowel::A),
        (261.63, Vowel::E),
        (246.94, Vowel::I),
        (220.00, Vowel::O),
        (196.00, Vowel::A),
    ];
    let alt_melody_b = [
        (349.23, Vowel::I),
        (329.63, Vowel::E),
        (293.66, Vowel::A),
        (329.63, Vowel::O),
        (392.00, Vowel::I),
        (349.23, Vowel::A),
    ];

    let mut forbidden = Vec::new();
    let breath_frames = (0.30 * sr as f64).round() as usize;

    for phrase in 0..3 {
        let p_start_sec = phrase as f64 * phrase_sec;
        let p_start = (p_start_sec * sr as f64).round() as usize;
        let p_end = (((phrase + 1) as f64 * phrase_sec) * sr as f64).round() as usize;
        let active_start = p_start + breath_frames / 2;
        let active_end = p_end.saturating_sub(breath_frames / 2);

        let melody = if different_verses {
            match phrase {
                0 => &alt_melody_a,
                1 => &chorus_melody,
                _ => &alt_melody_b,
            }
        } else if phrase == 0 {
            &alt_melody_a
        } else {
            &chorus_melody
        };

        let seg_total = active_end.saturating_sub(active_start);
        let seg_len = seg_total / melody.len();
        for (idx, &(f0, vowel)) in melody.iter().enumerate() {
            let s = active_start + idx * seg_len;
            add_formant_phrase_segment(
                &mut l,
                &mut r,
                s,
                seg_len,
                sr,
                f0,
                vowel,
                0.38,
                wide_double,
                true,
                rng,
            );
        }

        // Breath gap at phrase end
        let b_start = p_end.saturating_sub(breath_frames);
        add_breath(&mut l, &mut r, b_start, breath_frames, sr, 0.04, rng);

        // Internal barlines (bars 1, 2, 3 inside phrase) have active singing
        for bar in 1..=3 {
            let t_bar = p_start_sec + bar as f64 * bar_sec;
            forbidden.push((t_bar - 0.15, t_bar + 0.15));
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let id = match (wide_double, different_verses) {
        (true, _) => "pop_vocal_wide_double_115",
        (false, true) => "pop_vocal_different_verses_115",
        (false, false) => "pop_vocal_center_115",
    };

    let expected_regions = if different_verses {
        vec![]
    } else {
        vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.12,
        }]
    };

    let meta = FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(115.0),
        bpm_tolerance: 2.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: true,
        sub_bass_present: false,
        expected_loop_regions: expected_regions,
        forbidden_cut_windows: forbidden,
    };
    (vec![l, r], meta)
}

fn synth_rap_92(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 92.0;
    let beat_sec = 60.0 / bpm;
    let bar_sec = 4.0 * beat_sec;
    let phrase_sec = 4.0 * bar_sec; // 10.4348s
    let total_sec = 3.0 * phrase_sec; // 31.304s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let beat_frames = beat_sec * sr as f64;

    // 2-bar Rhodes + 49 Hz 808
    let mut sub = PhaseOsc::new(49.0, sr);
    let mut rhodes1 = PhaseOsc::new(220.0, sr);
    let mut rhodes2 = PhaseOsc::new(261.63, sr);
    for i in 0..frames {
        let s = sub.next_sample(lut) * 0.28;
        let rh = (rhodes1.next_sample(lut) + 0.7 * rhodes2.next_sample(lut)) * 0.10;
        l[i] = s + rh;
        r[i] = s + rh * 0.94;
    }

    for bar in 0..12 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 1.5, 2.75] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, 0.45, 165.0, 49.0, 32.0);
            }
        }
        for &sb in &[1.0, 3.0] {
            let idx = ((bar_b + sb) * beat_frames).round() as usize;
            if idx < frames {
                add_snare(&mut l, &mut r, idx, sr, 0.40, rng);
            }
        }
        // Panned ad-libs on bars 2 & 4 (bar % 4 == 1 or 3) at beat 3.5
        if bar % 2 == 1 {
            let ad_start = ((bar_b + 3.5) * beat_frames).round() as usize;
            let ad_len = (0.28 * beat_frames).round() as usize;
            let mut ad_l = vec![0.0f32; ad_len];
            let mut ad_r = vec![0.0f32; ad_len];
            add_formant_phrase_segment(&mut ad_l, &mut ad_r, 0, ad_len, sr, 185.0, Vowel::A, 0.30, false, true, rng);
            let pan_l = if bar % 4 == 1 { 0.85 } else { 0.15 };
            let pan_r = 1.0 - pan_l;
            for k in 0..ad_len {
                if ad_start + k < frames {
                    l[ad_start + k] += ad_l[k] * pan_l;
                    r[ad_start + k] += ad_r[k] * pan_r;
                }
            }
        }
    }

    let vowels = [Vowel::A, Vowel::E, Vowel::I, Vowel::O];
    let breath_frames = (0.35 * sr as f64).round() as usize;
    let mut forbidden = Vec::new();
    for phrase in 0..3 {
        let p_start_sec = phrase as f64 * phrase_sec;
        let p_start = (p_start_sec * sr as f64).round() as usize;
        let p_end = (((phrase + 1) as f64 * phrase_sec) * sr as f64).round() as usize;
        let active_start = p_start + breath_frames / 2;
        let active_end = p_end.saturating_sub(breath_frames / 2);
        let syl_len = (0.16 * sr as f64).round() as usize;
        let mut cursor = active_start;
        let mut idx = 0usize;
        while cursor + syl_len < active_end {
            let f0 = 115.0 + ((idx * 17) % 35) as f64;
            let v = vowels[idx % vowels.len()];
            add_formant_phrase_segment(&mut l, &mut r, cursor, syl_len, sr, f0, v, 0.34, false, true, rng);
            cursor += syl_len;
            idx += 1;
        }
        add_breath(&mut l, &mut r, p_end.saturating_sub(breath_frames), breath_frames, sr, 0.04, rng);
        for bar in 1..=3 {
            let t_bar = p_start_sec + bar as f64 * bar_sec;
            forbidden.push((t_bar - 0.15, t_bar + 0.15));
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: "rap_92_beat_adlibs",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(92.0),
        bpm_tolerance: 2.5,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: true,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.15,
        }],
        forbidden_cut_windows: forbidden,
    };
    (vec![l, r], meta)
}

fn synth_rock_metal(sr: u32, is_metal: bool, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm0 = if is_metal { 206.0 } else { 148.0 };
    let total_sec = if is_metal { 21.0 } else { 26.0 };
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];

    // Power-chord distorted guitars (E2, B2, E3) + cab LP
    let mut g1_l = PhaseOsc::new(82.41, sr);
    let mut g2_l = PhaseOsc::new(123.47, sr);
    let mut g3_l = PhaseOsc::new(164.81, sr);
    let mut g1_r = PhaseOsc::new(82.41 * 1.003, sr);
    let mut g2_r = PhaseOsc::new(123.47 * 0.997, sr);
    let mut g3_r = PhaseOsc::new(164.81 * 1.002, sr);
    let mut cab_l = Biquad::lowpass(4800.0, 0.75, sr);
    let mut cab_r = Biquad::lowpass(4800.0, 0.75, sr);

    for i in 0..frames {
        let raw_l = (g1_l.next_saw() + 0.8 * g2_l.next_saw() + 0.6 * g3_l.next_saw()) * 0.35;
        let raw_r = (g1_r.next_saw() + 0.8 * g2_r.next_saw() + 0.6 * g3_r.next_saw()) * 0.35;
        let dist_l = (6.5 * raw_l as f64 + 0.15).tanh();
        let dist_r = (6.5 * raw_r as f64 + 0.15).tanh();
        l[i] = cab_l.process(dist_l) as f32 * 0.28;
        r[i] = cab_r.process(dist_r) as f32 * 0.28;
    }

    // Live drummer timing drift
    let mut t_beat = 0.0f64;
    let mut k = 0usize;
    let mut crash_hp = Biquad::highpass(3000.0, 0.7, sr);
    while t_beat < total_sec - 0.1 {
        let idx = (t_beat * sr as f64).round() as usize;
        if idx < frames {
            if is_metal {
                add_kick(&mut l, &mut r, idx, sr, 0.42, 160.0, 56.0, 42.0);
                // Double-kick 8th note between beats
                let half_idx = ((t_beat + 30.0 / bpm0) * sr as f64).round() as usize;
                if half_idx < frames {
                    add_kick(&mut l, &mut r, half_idx, sr, 0.38, 160.0, 56.0, 42.0);
                }
            } else if k % 2 == 0 {
                add_kick(&mut l, &mut r, idx, sr, 0.44, 155.0, 52.0, 36.0);
            }
            if k % 4 == 1 || k % 4 == 3 {
                add_snare(&mut l, &mut r, idx, sr, 0.40, rng);
            }
            if k % 16 == 0 {
                // 1.4s crash cymbal wash over barlines
                let clen = ((1.4 * sr as f64) as usize).min(frames.saturating_sub(idx));
                let mut c_env = ExpDecay::new(0.24, 2.5, sr);
                for c in 0..clen {
                    let s = crash_hp.process(rng.next_bipolar()) as f32 * c_env.step();
                    l[idx + c] += s * 0.9;
                    r[idx + c] += s * 1.1;
                }
            }
        }
        let drift_bpm = bpm0 + 4.5 * (TAU * k as f64 / 16.0).sin();
        let jitter = rng.next_bipolar() * 0.008;
        t_beat += (60.0 / drift_bpm + jitter).max(0.18);
        k += 1;
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: if is_metal { "metal_206_double_kick" } else { "rock_148_live_drift" },
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(bpm0),
        bpm_tolerance: 8.0,
        allow_half_double_bpm: is_metal,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_orchestral(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 84.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec; // 11.4286s
    let total_sec = 3.0 * phrase_sec; // 34.286s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let freqs = [87.31, 130.81, 174.61, 220.0]; // F2, C3, F3, A3
    let mut str_l: Vec<PhaseOsc> = freqs.iter().map(|&f| PhaseOsc::new(f * 1.003, sr)).collect();
    let mut str_r: Vec<PhaseOsc> = freqs.iter().map(|&f| PhaseOsc::new(f * 0.997, sr)).collect();
    let mut vib = PhaseOsc::new(5.2, sr);
    let mut brass_lp = Biquad::lowpass(1200.0, 0.707, sr);
    let mut rev = SchroederReverb::new(sr, 1.8);
    let p_frames = (phrase_sec * sr as f64).round() as usize;

    for i in 0..frames {
        let local = i % p_frames.max(1);
        let t_local = local as f64 / sr as f64;
        // 180 ms slow bow-in & phrase swell
        let bow = (t_local / 0.18).min(1.0) * ((phrase_sec - t_local).max(0.0) / 0.25).min(1.0);
        let swell = 0.5 + 0.5 * (PI * (t_local / phrase_sec)).sin();
        let v = vib.next_sample(lut) as f64 * 0.006;

        let mut dry_l = 0.0f32;
        let mut dry_r = 0.0f32;
        for (idx, &f) in freqs.iter().enumerate() {
            str_l[idx].set_freq(f * (1.0 + v) * 1.002, sr);
            str_r[idx].set_freq(f * (1.0 - v) * 0.998, sr);
            dry_l += str_l[idx].next_saw() * 0.09;
            dry_r += str_r[idx].next_saw() * 0.09;
        }
        let cutoff = 500.0 + 2300.0 * swell;
        if i % 64 == 0 {
            brass_lp.set_lowpass(cutoff, 0.707, sr);
        }
        let b_l = brass_lp.process(dry_l as f64) as f32 * bow as f32;
        let b_r = dry_r * bow as f32;
        let (wl, wr) = rev.process_stereo(b_l, b_r);
        l[i] = b_l * 0.65 + wl * 0.45;
        r[i] = b_r * 0.65 + wr * 0.45;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id: "orchestral_strings_brass",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(84.0),
        bpm_tolerance: 4.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.20,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_ambient_pads(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 30.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let freqs = [130.81, 196.00, 293.66, 329.63]; // C3, G3, D4, E4
    let mut osc_l: Vec<PhaseOsc> = freqs.iter().map(|&f| PhaseOsc::new(f, sr)).collect();
    let mut osc_r: Vec<PhaseOsc> = freqs.iter().map(|&f| PhaseOsc::with_phase(f * 1.002, sr, 0.8)).collect();
    let mut dis_osc = PhaseOsc::new(277.18, sr); // C#4 dissonant swell
    let mut lfo1 = PhaseOsc::new(1.0 / 6.0, sr);
    let mut lfo2 = PhaseOsc::new(2.0 / 6.0, sr);
    let mut lfo3 = PhaseOsc::new(3.0 / 6.0, sr);
    let mut rev = SchroederReverb::new(sr, 2.4);

    for i in 0..frames {
        let t = i as f64 / sr as f64;
        let m1 = 0.78 + 0.22 * lfo1.next_sample(lut);
        let m2 = 0.78 + 0.22 * lfo2.next_sample(lut);
        let m3 = 0.78 + 0.22 * lfo3.next_sample(lut);

        let mut dry_l = 0.0f32;
        let mut dry_r = 0.0f32;
        for c in 0..4 {
            let mod_g = match c {
                0 => m1,
                1 => m2,
                _ => m3,
            };
            dry_l += osc_l[c].next_sample(lut) * 0.14 * mod_g;
            dry_r += osc_r[c].next_sample(lut) * 0.14 * mod_g;
        }
        // Dissonant bright swell in [11.5..15.5s]
        if (11.5..=15.5).contains(&t) {
            let env = (PI * ((t - 11.5) / 4.0)).sin() as f32 * 0.35;
            let dis = dis_osc.next_saw() * env;
            dry_l += dis;
            dry_r += dis * 0.9;
        }
        let (wl, wr) = rev.process_stereo(dry_l, dry_r);
        l[i] = dry_l * 0.5 + wl * 0.55;
        r[i] = dry_r * 0.5 + wr * 0.55;
    }

    soft_limit_stereo(&mut l, &mut r, 0.88);
    let meta = FixtureMetadata {
        id: "ambient_pads_30s",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::BeatlessContinuous,
        planted_bpm: None,
        bpm_tolerance: 0.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: None,
        planted_downbeat_sec: None,
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![
            ExpectedLoopRegion {
                start_sec: 4.0,
                end_sec: 10.0,
                period_sec: 6.0,
                bars: None,
                tolerance_sec: 0.5,
            },
            ExpectedLoopRegion {
                start_sec: 18.0,
                end_sec: 24.0,
                period_sec: 6.0,
                bars: None,
                tolerance_sec: 0.5,
            },
        ],
        forbidden_cut_windows: vec![(11.5, 15.5)],
    };
    (vec![l, r], meta)
}

fn synth_acoustic_classical(
    sr: u32,
    is_classical_piano: bool,
    _rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 96.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec; // 10.0s
    let total_sec = 2.5 * phrase_sec; // 25.0s
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut rev = SchroederReverb::new(sr, 0.7);

    // Center-panned 300-3000 Hz fingerpicked guitar or solo piano arpeggios
    let arp_freqs = if is_classical_piano {
        [261.63, 329.63, 392.00, 523.25, 440.00, 392.00, 329.63, 293.66]
    } else {
        [196.00, 246.94, 293.66, 392.00, 329.63, 293.66, 246.94, 220.00]
    };

    let eighth = beat_sec * 0.5;
    let num_steps = (total_sec / eighth).floor() as usize;
    let p1 = (phrase_sec * sr as f64).round() as usize;

    for step in 0..num_steps {
        let start = (step as f64 * eighth * sr as f64).round() as usize;
        if start >= frames {
            break;
        }
        let len = ((0.65 * sr as f64) as usize).min(frames.saturating_sub(start));
        let f0 = arp_freqs[step % arp_freqs.len()];
        let dyn_gain = if start < p1 { 0.25 } else { 0.65 }; // pp -> mf arc
        let partials = [1.0, 0.55, 0.30, 0.16, 0.08];
        let mut oscs = [
            PhaseOsc::new(f0, sr),
            PhaseOsc::new(f0 * 2.0, sr),
            PhaseOsc::new(f0 * 3.0, sr),
            PhaseOsc::new(f0 * 4.0, sr),
            PhaseOsc::new(f0 * 5.0, sr),
        ];
        let mut envs = [
            ExpDecay::new(partials[0] * dyn_gain, 3.5, sr),
            ExpDecay::new(partials[1] * dyn_gain, 4.7, sr),
            ExpDecay::new(partials[2] * dyn_gain, 6.0, sr),
            ExpDecay::new(partials[3] * dyn_gain, 7.2, sr),
            ExpDecay::new(partials[4] * dyn_gain, 8.4, sr),
        ];
        let attack = ((0.006 * sr as f64) as usize).max(4);
        for k in 0..len {
            let atk = if k < attack { k as f32 / attack as f32 } else { 1.0 };
            let mut s = 0.0f32;
            for p in 0..5 {
                s += oscs[p].next_sample(lut) * envs[p].step();
            }
            s *= atk * 0.28;
            // Strictly center-panned dry signal to test SVAD resilience against false vocal detection
            l[start + k] += s;
            r[start + k] += s;
        }
    }

    for i in 0..frames {
        let (wl, wr) = rev.process_stereo(l[i], r[i]);
        l[i] = l[i] * 0.85 + wl * 0.20;
        r[i] = r[i] * 0.85 + wr * 0.20;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id: if is_classical_piano {
            "classical_solo_piano_96"
        } else {
            "acoustic_fingerpicked_96"
        },
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(96.0),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.15,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_rubato_piano(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 26.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let motif = [261.63, 293.66, 329.63, 392.00, 440.00, 392.00, 349.23, 329.63];

    let render_note = |l: &mut [f32], r: &mut [f32], start: usize, f0: f64, sr: u32| {
        let len = ((1.40 * sr as f64) as usize).min(l.len().saturating_sub(start));
        let atk = ((0.008 * sr as f64).round() as usize).max(1);
        let rel = ((0.060 * sr as f64).round() as usize).max(1);
        let mut o1 = PhaseOsc::new(f0, sr);
        let mut o2 = PhaseOsc::new(f0 * 2.0, sr);
        let mut o3 = PhaseOsc::new(f0 * 3.0, sr);
        let mut e1 = ExpDecay::new(0.28, 1.2, sr);
        let mut e2 = ExpDecay::new(0.14, 2.4, sr);
        let mut e3 = ExpDecay::new(0.06, 4.0, sr);
        for k in 0..len {
            let env_atk = if k < atk { k as f32 / atk as f32 } else { 1.0 };
            let env_rel = if len.saturating_sub(k) < rel {
                len.saturating_sub(k) as f32 / rel as f32
            } else {
                1.0
            };
            let env = env_atk * env_rel;
            let s = (o1.next_sample(lut) * e1.step()
                + o2.next_sample(lut) * e2.step()
                + o3.next_sample(lut) * e3.step())
                * env;
            l[start + k] += s;
            r[start + k] += s * 0.96;
        }
    };

    // Elastic rubato curve across the track + identical 8.0s motif at [2..10s] and [14..22s]
    let mut t = 0.2;
    let mut idx = 0usize;
    while t < total_sec - 0.5 {
        if (2.0..10.0).contains(&t) || (14.0..22.0).contains(&t) {
            // Skip random curve inside motif windows so we can stamp identical motifs
            t += 0.5;
            continue;
        }
        let s = (t * sr as f64).round() as usize;
        render_note(&mut l, &mut r, s, motif[idx % motif.len()], sr);
        let bpm = 78.0 + 18.0 * (TAU * t / 9.0).sin();
        t += 60.0 / bpm;
        idx += 1;
    }

    // Identical 8.0s expressive motif at [2.0..10.0s] and [14.0..22.0s] with internal ritardando
    let offsets = [0.0, 0.72, 1.50, 2.38, 3.40, 4.55, 5.85, 7.20];
    for &base in &[2.0, 14.0] {
        for (n_i, &off) in offsets.iter().enumerate() {
            let s = ((base + off) * sr as f64).round() as usize;
            render_note(&mut l, &mut r, s, motif[n_i], sr);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id: "rubato_piano",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::ElasticRubato,
        planted_bpm: None,
        bpm_tolerance: 0.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: None,
        planted_downbeat_sec: None,
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: 2.25,
            end_sec: 14.25,
            period_sec: 12.0,
            bars: None,
            tolerance_sec: 0.4,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_beatless_drone(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 24.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let mut d1 = PhaseOsc::new(110.0, sr);
    let mut d2 = PhaseOsc::new(165.0, sr);
    let mut d3 = PhaseOsc::new(220.0, sr);
    let mut d4_r = PhaseOsc::with_phase(110.35, sr, 0.7);
    let mut shimmer = PhaseOsc::new(0.11, sr);

    for i in 0..frames {
        let sh = 0.7 + 0.3 * shimmer.next_sample(lut);
        let base = d1.next_sample(lut) * 0.25 + d2.next_sample(lut) * 0.18 + d3.next_sample(lut) * 0.14 * sh;
        l[i] = base;
        r[i] = base * 0.85 + d4_r.next_sample(lut) * 0.12;
    }

    let meta = FixtureMetadata {
        id: "beatless_drone",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::BeatlessContinuous,
        planted_bpm: None,
        bpm_tolerance: 0.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: None,
        planted_downbeat_sec: None,
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: 3.0,
            end_sec: 15.0,
            period_sec: 12.0,
            bars: None,
            tolerance_sec: 0.5,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_odd_meter(
    sr: u32,
    beats_per_bar: u32,
    bpm: f64,
    id: &'static str,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let beat_sec = 60.0 / bpm;
    let bar_sec = beat_sec * beats_per_bar as f64;
    let bars = if beats_per_bar >= 7 { 8 } else { 12 };
    let total_sec = bars as f64 * bar_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let beat_frames = beat_sec * sr as f64;

    // 4-bar harmonic cycle matching meter
    let chord_roots = [110.0, 146.83, 196.00, 130.81]; // Am, Dm, G, C
    let mut bass = PhaseOsc::new(chord_roots[0], sr);
    let mut fifth = PhaseOsc::new(chord_roots[0] * 1.5, sr);
    for i in 0..frames {
        let bar_idx = ((i as f64 / sr as f64) / bar_sec) as usize;
        let root = chord_roots[bar_idx % chord_roots.len()];
        bass.set_freq(root, sr);
        fifth.set_freq(root * 1.5, sr);
        let s = bass.next_sample(lut) * 0.18 + fifth.next_sample(lut) * 0.10;
        l[i] = s;
        r[i] = s * 0.96;
    }

    for bar in 0..bars {
        for beat in 0..beats_per_bar {
            let idx = ((bar * beats_per_bar + beat) as f64 * beat_frames).round() as usize;
            if idx >= frames {
                continue;
            }
            match beats_per_bar {
                3 => {
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, 0.52, 165.0, 48.0, 32.0);
                    } else {
                        add_hat(&mut l, &mut r, idx, sr, 0.22, false, 0.2, rng);
                    }
                }
                5 => {
                    // 3+2 Take-Five accent
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, 0.52, 165.0, 48.0, 32.0);
                    } else if beat == 3 {
                        add_kick(&mut l, &mut r, idx, sr, 0.36, 150.0, 52.0, 36.0);
                    }
                    if beat == 2 || beat == 4 {
                        add_snare(&mut l, &mut r, idx, sr, 0.30, rng);
                    }
                }
                7 => {
                    // 2+2+3 eighth-pulse accent
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, 0.54, 170.0, 48.0, 32.0);
                    } else if beat == 2 || beat == 4 {
                        add_kick(&mut l, &mut r, idx, sr, 0.34, 150.0, 52.0, 36.0);
                        add_snare(&mut l, &mut r, idx, sr, 0.34, rng);
                    } else {
                        add_hat(&mut l, &mut r, idx, sr, 0.18, false, 0.0, rng);
                    }
                }
                _ => {
                    // 11/8: 2+2+3+2+2
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, 0.54, 170.0, 48.0, 32.0);
                    } else if beat == 2 || beat == 7 {
                        add_snare(&mut l, &mut r, idx, sr, 0.35, rng);
                    } else if beat == 4 || beat == 9 {
                        add_kick(&mut l, &mut r, idx, sr, 0.34, 150.0, 52.0, 36.0);
                    } else {
                        add_hat(&mut l, &mut r, idx, sr, 0.16, false, 0.0, rng);
                    }
                }
            }
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let phrase_sec = 4.0 * bar_sec;
    let meta = FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(bpm),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(beats_per_bar),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: phrase_sec,
            end_sec: 2.0 * phrase_sec,
            period_sec: phrase_sec,
            bars: Some(4),
            tolerance_sec: 0.10,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

// ============================================================================
// 8 Boundary Fixtures
// ============================================================================

fn synth_short_track(
    sr: u32,
    total_sec: f64,
    period_sec: f64,
    id: &'static str,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut sub = PhaseOsc::new(60.0, sr);
    let mut pad = PhaseOsc::new(240.0, sr);
    for i in 0..frames {
        let s = sub.next_sample(lut) * 0.25 + pad.next_sample(lut) * 0.15;
        l[i] = s;
        r[i] = s;
    }
    let beat_frames = 0.5 * sr as f64;
    let mut b = 0usize;
    while (b as f64 * beat_frames) < frames as f64 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, 0.35, 160.0, 50.0, 35.0);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, 0.15, false, 0.0, rng);
        }
        b += 1;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(120.0),
        bpm_tolerance: 5.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: 0.0,
            end_sec: period_sec,
            period_sec,
            bars: None,
            tolerance_sec: 0.10,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_long_track(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    // 124 BPM, 4/4 -> 4-bar section = 16 * (60/124) = 7.741935s. 40 sections = 309.68s (>= 300s)
    let bpm = 124.0;
    let beat_sec = 60.0 / bpm;
    let sec_len_sec = 16.0 * beat_sec;
    let sec_frames = (sec_len_sec * sr as f64).round() as usize;
    let num_sections = 40usize;
    let total_frames = sec_frames * num_sections;
    let lut = SineLut::table();

    let synth_section = |root_hz: f64, pad_hz: f64, kick_amp: f32| -> (Vec<f32>, Vec<f32>) {
        let mut sl = vec![0.0f32; sec_frames];
        let mut sr_buf = vec![0.0f32; sec_frames];
        let mut sub_p = 0u32;
        let sub_inc = PhaseOsc::freq_to_inc(root_hz, sr);
        let mut pad_lp = 0u32;
        let pad_l_inc = PhaseOsc::freq_to_inc(pad_hz, sr);
        let mut pad_rp = 0u32;
        let pad_r_inc = PhaseOsc::freq_to_inc(pad_hz * 1.003, sr);
        let beat_f = (beat_sec * sr as f64).round() as usize;
        let mut kick_env = 0.0f32;
        let kick_coeff = (-32.0 / sr as f64).exp() as f32;
        let mut kick_p = 0u32;
        let kick_inc = PhaseOsc::freq_to_inc(55.0, sr);

        for i in 0..sec_frames {
            if i % beat_f == 0 {
                kick_env = kick_amp;
            }
            let k = lut[(kick_p >> 20) as usize] * kick_env;
            kick_p = kick_p.wrapping_add(kick_inc);
            kick_env *= kick_coeff;

            let s = lut[(sub_p >> 20) as usize] * 0.28 + k;
            sub_p = sub_p.wrapping_add(sub_inc);

            sl[i] = s + lut[(pad_lp >> 20) as usize] * 0.14;
            sr_buf[i] = s + lut[(pad_rp >> 20) as usize] * 0.14;
            pad_lp = pad_lp.wrapping_add(pad_l_inc);
            pad_rp = pad_rp.wrapping_add(pad_r_inc);
        }
        (sl, sr_buf)
    };

    // 5 distinct 4-bar prototypes (intro, verse, chorus, bridge, outro) assembled across 40 sections
    let intro = synth_section(55.0, 220.0, 0.25);
    let verse = synth_section(61.74, 246.94, 0.35);
    let chorus = synth_section(55.0, 277.18, 0.42);
    let bridge = synth_section(49.0, 196.0, 0.30);
    let outro = synth_section(55.0, 220.0, 0.20);

    let pattern = [
        &intro, &intro, &intro, &intro,
        &verse, &verse, &verse, &verse,
        &chorus, &chorus, &chorus, &chorus,
        &verse, &verse, &verse, &verse,
        &chorus, &chorus, &chorus, &chorus,
        &bridge, &bridge, &bridge, &bridge,
        &verse, &verse,
        &chorus, &chorus, &chorus, &chorus,
        &bridge, &bridge,
        &chorus, &chorus, &chorus, &chorus,
        &outro, &outro, &outro, &outro,
    ];

    let mut l = Vec::with_capacity(total_frames);
    let mut r = Vec::with_capacity(total_frames);
    for sec in pattern {
        l.extend_from_slice(&sec.0);
        r.extend_from_slice(&sec.1);
    }

    let chorus_a_start = 8.0 * sec_len_sec;
    let chorus_b_start = 16.0 * sec_len_sec;
    let meta = FixtureMetadata {
        id: "long_track_5min_plus",
        sample_rate: sr,
        channels: 2,
        duration_sec: total_frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(124.0),
        bpm_tolerance: 2.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: chorus_a_start,
            end_sec: chorus_b_start,
            period_sec: 4.0 * sec_len_sec,
            bars: Some(16),
            tolerance_sec: 0.25,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_silence_fade_tails(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 20.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let f2 = (2.0 * sr as f64) as usize;
    let f14 = (14.0 * sr as f64) as usize;
    let f18 = (18.0 * sr as f64) as usize;

    let mut sub = PhaseOsc::new(55.0, sr);
    let mut pad = PhaseOsc::new(220.0, sr);
    for i in f2..f18 {
        let mut gain = 1.0f32;
        if i >= f14 {
            let dt = (i - f14) as f64 / sr as f64;
            gain = (-1.5 * dt).exp() as f32;
        }
        let s = (sub.next_sample(lut) * 0.30 + pad.next_sample(lut) * 0.20) * gain;
        l[i] = s;
        r[i] = s;
    }

    let beat_frames = (0.5 * sr as f64).round() as usize;
    let mut pos = f2;
    while pos < f14 {
        add_kick(&mut l, &mut r, pos, sr, 0.36, 160.0, 50.0, 34.0);
        if pos + beat_frames / 2 < f14 {
            add_hat(&mut l, &mut r, pos + beat_frames / 2, sr, 0.14, false, 0.0, rng);
        }
        pos += beat_frames;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id: "silence_and_fade_tails",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(120.0),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(2.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: 2.0,
            end_sec: 10.0,
            period_sec: 8.0,
            bars: Some(4),
            tolerance_sec: 0.1,
        }],
        forbidden_cut_windows: vec![(0.0, 2.0), (14.0, 20.0)],
    };
    (vec![l, r], meta)
}

fn synth_dc_offset_track(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let (mut ch, mut meta) = synth_short_track(sr, 16.0, 8.0, "dc_offset_track", rng);
    for s in &mut ch[0] {
        *s = (*s * 0.7 + 0.18).clamp(-0.99, 0.99);
    }
    for s in &mut ch[1] {
        *s = (*s * 0.7 - 0.12).clamp(-0.99, 0.99);
    }
    meta.id = "dc_offset_track";
    (ch, meta)
}

fn synth_mono_1ch(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let (ch, mut meta) = synth_pop_vocal(sr, false, false, rng);
    let len_16s = (16.0 * sr as f64).round() as usize;
    let mono = ch[0][..len_16s.min(ch[0].len())].to_vec();
    meta.id = "mono_1ch";
    meta.channels = 1;
    meta.duration_sec = mono.len() as f64 / sr as f64;
    meta.expected_loop_regions = vec![];
    (vec![mono], meta)
}

fn synth_wide_stereo_2ch(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 16.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut s_l = PhaseOsc::new(261.63, sr);
    let mut s_r = PhaseOsc::with_phase(261.63, sr, PI * 0.5);
    let mut s2_l = PhaseOsc::new(392.0, sr);
    let mut s2_r = PhaseOsc::with_phase(392.0, sr, PI * 0.75);
    for i in 0..frames {
        l[i] = s_l.next_sample(lut) * 0.25 + s2_l.next_sample(lut) * 0.18;
        r[i] = s_r.next_sample(lut) * 0.25 - s2_r.next_sample(lut) * 0.18;
    }
    let beat_frames = (0.5 * sr as f64).round() as usize;
    for b in 0..32 {
        let idx = b * beat_frames;
        if idx < frames {
            add_hat(&mut l, &mut r, idx, sr, 0.22, false, if b % 2 == 0 { -0.8 } else { 0.8 }, rng);
        }
    }
    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id: "wide_stereo_2ch",
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(120.0),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_clipping_or_quiet(sr: u32, hot_clip: bool, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let (mut ch, mut meta) = synth_short_track(sr, 16.0, 8.0, "clipping_or_quiet", rng);
    if hot_clip {
        for c in &mut ch {
            for s in c.iter_mut() {
                *s = (*s * 2.2).clamp(-1.0, 1.0);
            }
        }
        meta.id = "hot_clipping_0dbfs";
    } else {
        let mut peak = 0.0f32;
        for c in &ch {
            for &s in c {
                peak = peak.max(s.abs());
            }
        }
        let scale = if peak > 1e-9 { 0.01 / peak } else { 0.01 };
        for c in &mut ch {
            for s in c.iter_mut() {
                *s *= scale;
            }
        }
        meta.id = "quiet_minus_40dbfs";
    }
    (ch, meta)
}

fn synth_half_double_trap(sr: u32, half_time_72: bool, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = if half_time_72 { 72.0 } else { 176.0 };
    let beat_sec = 60.0 / bpm;
    let total_sec = 24.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut sub = PhaseOsc::new(55.0, sr);
    for i in 0..frames {
        let s = sub.next_sample(lut) * 0.30;
        l[i] = s;
        r[i] = s;
    }

    let beat_frames = beat_sec * sr as f64;
    let total_beats = (total_sec / beat_sec).floor() as usize;
    for b in 0..total_beats {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx >= frames {
            break;
        }
        if half_time_72 {
            if b % 4 == 0 || b % 4 == 2 {
                add_kick(&mut l, &mut r, idx, sr, 0.48, 160.0, 48.0, 30.0);
            }
            if b % 4 == 2 {
                add_snare(&mut l, &mut r, idx, sr, 0.44, rng);
            }
            // 288/min 16th hi-hats
            for sub_step in 0..4 {
                let h_idx = ((b as f64 + sub_step as f64 * 0.25) * beat_frames).round() as usize;
                if h_idx < frames {
                    add_hat(&mut l, &mut r, h_idx, sr, 0.14, false, 0.15, rng);
                }
            }
        } else {
            if b % 2 == 0 {
                add_kick(&mut l, &mut r, idx, sr, 0.48, 175.0, 52.0, 38.0);
            } else {
                add_snare(&mut l, &mut r, idx, sr, 0.44, rng);
            }
            add_hat(&mut l, &mut r, idx, sr, 0.12, false, -0.15, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let meta = FixtureMetadata {
        id: if half_time_72 { "half_time_trap_72" } else { "double_time_trap_176" },
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(bpm),
        bpm_tolerance: 3.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: true,
        expected_loop_regions: vec![],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

fn synth_non440_tuning(
    sr: u32,
    a4_hz: f64,
    id: &'static str,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 120.0;
    let beat_sec = 0.5;
    let bar_sec = 2.0;
    let total_sec = 16.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let ratio = a4_hz / 440.0;

    // Am, F, C, G tuned to a4_hz
    let chords = [
        [220.0, 261.6256, 329.6276],
        [174.6141, 220.0, 261.6256],
        [130.8128, 164.8138, 195.9977],
        [195.9977, 246.9417, 293.6648],
    ];

    let mut oscs = [
        PhaseOsc::new(chords[0][0] * ratio, sr),
        PhaseOsc::new(chords[0][1] * ratio, sr),
        PhaseOsc::new(chords[0][2] * ratio, sr),
    ];
    for i in 0..frames {
        let bar = ((i as f64 / sr as f64) / bar_sec) as usize;
        let chord = chords[bar % 4];
        for c in 0..3 {
            oscs[c].set_freq(chord[c] * ratio, sr);
        }
        let s = (oscs[0].next_sample(lut) + oscs[1].next_sample(lut) + oscs[2].next_sample(lut)) * 0.16;
        l[i] = s;
        r[i] = s * 0.96;
    }

    let beat_frames = (beat_sec * sr as f64).round() as usize;
    for b in 0..32 {
        let idx = b * beat_frames;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, 0.34, 155.0, 50.0, 34.0);
        }
        if b % 2 == 1 && idx < frames {
            add_hat(&mut l, &mut r, idx, sr, 0.14, false, 0.0, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(bpm),
        bpm_tolerance: 2.5,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: a4_hz,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: vec![ExpectedLoopRegion {
            start_sec: 0.0,
            end_sec: 8.0,
            period_sec: 8.0,
            bars: Some(4),
            tolerance_sec: 0.1,
        }],
        forbidden_cut_windows: vec![],
    };
    (vec![l, r], meta)
}

// ============================================================================
// Planted-Defect Rendered Loop Generator (for Evaluator Self-Testing)
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlantedDefect {
    NoneClean,
    PhaseInvertedSubBassHardCut,
    PhaseInvertedSubBassCrossfaded,
    MidWordVocalCut,
    RmsStepJump,
    ClickDiscontinuity,
    DcStepJump,
    OffBeatPeriodicityCut,
}

pub fn generate_rendered_loop_fixture(
    defect: PlantedDefect,
    sample_rate: u32,
    encoding: WavEncoding,
    seed: u64,
) -> Result<(TempWav, Vec<Vec<f32>>, Option<usize>, Option<f64>, Option<u32>), FixtureError> {
    if sample_rate == 0 {
        return Err(FixtureError("sample_rate must be > 0".to_string()));
    }
    let mut rng = DeterministicRng::new(seed);
    let bpm = 120.0;
    let beat_sec = 0.5;
    let total_sec = match defect {
        PlantedDefect::OffBeatPeriodicityCut => 6.740, // 3.37 bars @ 120 BPM
        _ => 8.000,                                    // exact 4 bars @ 120 BPM
    };
    let frames = (total_sec * sample_rate as f64).round() as usize;
    let fade_samples = (0.040 * sample_rate as f64).round() as usize;

    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let mut sub = PhaseOsc::new(56.0, sample_rate);
    let mut pad = PhaseOsc::new(220.0, sample_rate);
    let mut glottal = PhaseOsc::new(164.0, sample_rate);
    let mut f1 = Biquad::bandpass(730.0, 9.0, sample_rate);
    let mut f2 = Biquad::bandpass(1090.0, 11.0, sample_rate);
    let mut f3 = Biquad::bandpass(2440.0, 15.0, sample_rate);

    let mut sub_buf = vec![0.0f32; frames];
    let mut base_buf = vec![0.0f32; frames];
    for i in 0..frames {
        sub_buf[i] = sub.next_sample(lut) * 0.36;
        let g_src = glottal.next_saw() as f64;
        let vow = (f1.process(g_src) + 0.65 * f2.process(g_src) + 0.30 * f3.process(g_src)) as f32 * 0.22;
        base_buf[i] = pad.next_sample(lut) * 0.20 + vow;
    }

    // Periodic 120 BPM groove (kick + subtle offbeat hat) so StrictClean 25ms RMS jump stays <= 2.5 dB
    // while circular_onset_acf stays > 0.80
    let beat_frames = (beat_sec * sample_rate as f64).round() as usize;
    let mut groove_l = vec![0.0f32; frames];
    let mut groove_r = vec![0.0f32; frames];
    let mut b = 0usize;
    while b * beat_frames + (0.36 * sample_rate as f64) as usize <= frames {
        let idx = b * beat_frames;
        add_kick(&mut groove_l, &mut groove_r, idx, sample_rate, 0.30, 145.0, 56.0, 42.0);
        b += 1;
    }

    for i in 0..frames {
        l[i] = sub_buf[i] + base_buf[i] + groove_l[i];
        r[i] = sub_buf[i] + base_buf[i] + groove_r[i];
    }

    let mut fade_hint = Some(fade_samples);

    match defect {
        PlantedDefect::NoneClean | PlantedDefect::OffBeatPeriodicityCut => {}
        PlantedDefect::PhaseInvertedSubBassHardCut => {
            fade_hint = None;
            for i in (frames / 2)..frames {
                l[i] -= 2.0 * sub_buf[i];
                r[i] -= 2.0 * sub_buf[i];
            }
        }
        PlantedDefect::PhaseInvertedSubBassCrossfaded => {
            // Invert sub-bass in second half, then equal-power blend back to positive phase in [frames - fade .. frames]
            for i in (frames / 2)..(frames - fade_samples) {
                l[i] -= 2.0 * sub_buf[i];
                r[i] -= 2.0 * sub_buf[i];
            }
            for k in 0..fade_samples {
                let i = frames - fade_samples + k;
                let u = (k as f64 / fade_samples as f64) * (PI * 0.5);
                let w_tail = u.cos() as f32;
                let w_head = u.sin() as f32;
                let blended_sub = w_tail * (-sub_buf[i]) + w_head * sub_buf[i];
                l[i] = blended_sub + base_buf[i] + groove_l[i];
                r[i] = blended_sub + base_buf[i] + groove_r[i];
            }
        }
        PlantedDefect::MidWordVocalCut => {
            // Replace [0 .. 4096] with /i/ vowel + /s/ fricative at matched RMS
            let win = 4096usize.min(frames / 4);
            let mut g_i = PhaseOsc::new(165.0, sample_rate);
            let mut fi1 = Biquad::bandpass(270.0, 8.0, sample_rate);
            let mut fi2 = Biquad::bandpass(2290.0, 12.0, sample_rate);
            let mut fi3 = Biquad::bandpass(3010.0, 16.0, sample_rate);
            let mut fric_hp = Biquad::highpass(4800.0, 0.9, sample_rate);

            // Measure original RMS in [0..win]
            let orig_rms = (l[..win].iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / win as f64).sqrt();
            let mut rep = vec![0.0f32; win];
            for k in 0..win {
                let src = g_i.next_saw() as f64;
                let vow_i = (fi1.process(src) + 0.55 * fi2.process(src) + 0.35 * fi3.process(src)) as f32 * 0.22;
                let s_noise = fric_hp.process(rng.next_bipolar()) as f32 * 0.14;
                rep[k] = sub_buf[k] + pad.next_sample(lut) * 0.15 + vow_i + s_noise;
            }
            let rep_rms = (rep.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / win as f64).sqrt().max(1e-6);
            let scale = (orig_rms / rep_rms) as f32;
            for k in 0..win {
                let v = rep[k] * scale;
                l[k] = v;
                r[k] = v;
            }
        }
        PlantedDefect::RmsStepJump => {
            fade_hint = None;
            for i in 0..(frames / 2) {
                l[i] *= 0.20;
                r[i] *= 0.20;
            }
        }
        PlantedDefect::ClickDiscontinuity => {
            fade_hint = None;
            let ramp = 2048usize.min(frames / 4);
            for k in 0..ramp {
                let i = frames - ramp + k;
                let off = 0.45 * (k as f32 / (ramp - 1).max(1) as f32);
                l[i] = (l[i] + off).clamp(-0.99, 0.99);
                r[i] = (r[i] + off).clamp(-0.99, 0.99);
            }
        }
        PlantedDefect::DcStepJump => {
            fade_hint = None;
            let half = frames / 2;
            for i in 0..half {
                l[i] = (l[i] * 0.7 - 0.10).clamp(-0.99, 0.99);
                r[i] = (r[i] * 0.7 - 0.10).clamp(-0.99, 0.99);
            }
            let ramp = (frames / 4).max(1);
            for i in half..frames {
                let t = ((i - half) as f32 / ramp as f32).min(1.0);
                let dc = -0.10 + 0.35 * t;
                l[i] = (l[i] * 0.7 + dc).clamp(-0.99, 0.99);
                r[i] = (r[i] * 0.7 + dc).clamp(-0.99, 0.99);
            }
        }
    }

    let prefix = format!("defect_{:?}", defect);
    let wav = TempWav::write_with_seed(&prefix, &[l.clone(), r.clone()], sample_rate, encoding, seed)?;
    Ok((wav, vec![l, r], fade_hint, Some(bpm), Some(4)))
}
