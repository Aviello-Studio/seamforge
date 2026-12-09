use std::f64::consts::PI;

use super::primitives::{Biquad, DeterministicRng, KickTone, PhaseOsc, SineLut, add_kick};
use super::wav_io::{FixtureError, TempWav, WavEncoding};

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

pub type RenderedLoopFixture = (
    TempWav,
    Vec<Vec<f32>>,
    Option<usize>,
    Option<f64>,
    Option<u32>,
);

pub fn generate_rendered_loop_fixture(
    defect: PlantedDefect,
    sample_rate: u32,
    encoding: WavEncoding,
    seed: u64,
) -> Result<RenderedLoopFixture, FixtureError> {
    if sample_rate == 0 {
        return Err(FixtureError("sample_rate must be > 0".to_string()));
    }
    let mut rng = DeterministicRng::new(seed);
    let bpm = 120.0;
    let beat_sec = 0.5;
    let total_sec = match defect {
        PlantedDefect::OffBeatPeriodicityCut => 6.740,
        _ => 8.000,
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
        let vow =
            (f1.process(g_src) + 0.65 * f2.process(g_src) + 0.30 * f3.process(g_src)) as f32 * 0.22;
        base_buf[i] = pad.next_sample(lut) * 0.20 + vow;
    }

    // Periodic kick groove keeps circular onset ACF high without exceeding the 25 ms RMS threshold.
    let beat_frames = (beat_sec * sample_rate as f64).round() as usize;
    let mut groove_l = vec![0.0f32; frames];
    let mut groove_r = vec![0.0f32; frames];
    let mut b = 0usize;
    let groove_kick = KickTone {
        amp: 0.30,
        pitch_start: 145.0,
        pitch_end: 56.0,
        decay_rate: 42.0,
    };
    while b * beat_frames + (0.36 * sample_rate as f64) as usize <= frames {
        let idx = b * beat_frames;
        add_kick(&mut groove_l, &mut groove_r, idx, sample_rate, groove_kick);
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
            // Splice a level-matched /i/ vowel and /s/ fricative at the loop start.
            let win = 4096usize.min(frames / 4);
            let mut g_i = PhaseOsc::new(165.0, sample_rate);
            let mut fi1 = Biquad::bandpass(270.0, 8.0, sample_rate);
            let mut fi2 = Biquad::bandpass(2290.0, 12.0, sample_rate);
            let mut fi3 = Biquad::bandpass(3010.0, 16.0, sample_rate);
            let mut fric_hp = Biquad::highpass(4800.0, 0.9, sample_rate);

            let orig_rms = (l[..win]
                .iter()
                .map(|x| (*x as f64) * (*x as f64))
                .sum::<f64>()
                / win as f64)
                .sqrt();
            let mut rep = vec![0.0f32; win];
            for k in 0..win {
                let src = g_i.next_saw() as f64;
                let vow_i = (fi1.process(src) + 0.55 * fi2.process(src) + 0.35 * fi3.process(src))
                    as f32
                    * 0.22;
                let s_noise = fric_hp.process(rng.next_bipolar()) as f32 * 0.14;
                rep[k] = sub_buf[k] + pad.next_sample(lut) * 0.15 + vow_i + s_noise;
            }
            let rep_rms = (rep.iter().map(|x| (*x as f64) * (*x as f64)).sum::<f64>() / win as f64)
                .sqrt()
                .max(1e-6);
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
    let wav = TempWav::write_with_seed(
        &prefix,
        &[l.clone(), r.clone()],
        sample_rate,
        encoding,
        seed,
    )?;
    Ok((wav, vec![l, r], fade_hint, Some(bpm), Some(4)))
}
