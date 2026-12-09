use std::f64::consts::{PI, TAU};

use super::primitives::{
    Biquad, DeterministicRng, ExpDecay, FormantSegment, HatTone, KickTone, PhaseOsc,
    SchroederReverb, SineLut, Vowel, add_breath, add_formant_phrase_segment, add_hat, add_kick,
    add_snare, soft_limit_stereo,
};
use super::{ExpectedLoopRegion, ExpectedRegime, FixtureMetadata, FixtureSpec};

pub(super) fn synthesize_spec(
    spec: FixtureSpec,
    sample_rate: u32,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    match spec {
        FixtureSpec::Edm128BuildupDrop => synth_edm_128(sample_rate, rng),
        FixtureSpec::Dnb174BreakSub => synth_dnb_174(sample_rate, rng),
        FixtureSpec::Phonk75HalfTime => synth_phonk_75(sample_rate, rng),
        FixtureSpec::Techno132Driving => synth_techno_132(sample_rate, rng),
        FixtureSpec::PopVocalCenter115 { different_verses } => {
            synth_pop_vocal(sample_rate, false, different_verses, rng)
        }
        FixtureSpec::PopVocalWideDouble115 => synth_pop_vocal(sample_rate, true, false, rng),
        FixtureSpec::Rap92BeatAdlibs => synth_rap_92(sample_rate, rng),
        FixtureSpec::Rock148LiveDrift => synth_rock_metal(sample_rate, false, rng),
        FixtureSpec::Metal206DoubleKick => synth_rock_metal(sample_rate, true, rng),
        FixtureSpec::OrchestralStringsBrass => synth_orchestral(sample_rate, rng),
        FixtureSpec::AmbientPads30s => synth_ambient_pads(sample_rate, rng),
        FixtureSpec::AcousticFingerpicked96 => synth_acoustic_classical(sample_rate, false, rng),
        FixtureSpec::ClassicalSoloPiano96 => synth_acoustic_classical(sample_rate, true, rng),
        FixtureSpec::RubatoPiano => synth_rubato_piano(sample_rate, rng),
        FixtureSpec::BeatlessDrone => synth_beatless_drone(sample_rate, rng),
        FixtureSpec::Odd3_4 => synth_odd_meter(sample_rate, 3, 108.0, "odd_3_4", rng),
        FixtureSpec::Odd5_4 => synth_odd_meter(sample_rate, 5, 116.0, "odd_5_4", rng),
        FixtureSpec::Odd7_8 => synth_odd_meter(sample_rate, 7, 180.0, "odd_7_8", rng),
        FixtureSpec::Odd11_8 => synth_odd_meter(sample_rate, 11, 185.0, "odd_11_8", rng),
        FixtureSpec::Short2_4s => synth_short_track(sample_rate, 2.4, 1.0, "short_2_4s", rng),
        FixtureSpec::Short4_5s => synth_short_track(sample_rate, 4.5, 2.0, "short_4_5s", rng),
        FixtureSpec::LongTrack5MinPlus => synth_long_track(sample_rate, rng),
        FixtureSpec::SilenceAndFadeOutTails => synth_silence_fade_tails(sample_rate, rng),
        FixtureSpec::DcOffsetTrack => synth_dc_offset_track(sample_rate, rng),
        FixtureSpec::Mono1Ch => synth_mono_1ch(sample_rate, rng),
        FixtureSpec::WideStereo2Ch => synth_wide_stereo_2ch(sample_rate, rng),
        FixtureSpec::HotClipping0dbfs => synth_clipping_or_quiet(sample_rate, true, rng),
        FixtureSpec::QuietMinus40dbfs => synth_clipping_or_quiet(sample_rate, false, rng),
        FixtureSpec::HalfTimeTrap72 => synth_half_double_trap(sample_rate, true, rng),
        FixtureSpec::DoubleTimeTrap176 => synth_half_double_trap(sample_rate, false, rng),
        FixtureSpec::Tuning432Hz => synth_non440_tuning(sample_rate, 432.0, "tuning_432hz", rng),
        FixtureSpec::Tuning445Hz => synth_non440_tuning(sample_rate, 445.0, "tuning_445hz", rng),
    }
}

fn metered_meta(
    id: &'static str,
    sr: u32,
    frames: usize,
    bpm: f64,
    bpm_tolerance: f64,
) -> FixtureMetadata {
    FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: ExpectedRegime::Metered,
        planted_bpm: Some(bpm),
        bpm_tolerance,
        allow_half_double_bpm: false,
        planted_beats_per_bar: Some(4),
        planted_downbeat_sec: Some(0.0),
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: Vec::new(),
        forbidden_cut_windows: Vec::new(),
    }
}

fn unmetered_meta(
    id: &'static str,
    sr: u32,
    frames: usize,
    regime: ExpectedRegime,
) -> FixtureMetadata {
    FixtureMetadata {
        id,
        sample_rate: sr,
        channels: 2,
        duration_sec: frames as f64 / sr as f64,
        expected_regime: regime,
        planted_bpm: None,
        bpm_tolerance: 0.0,
        allow_half_double_bpm: false,
        planted_beats_per_bar: None,
        planted_downbeat_sec: None,
        tuning_a4_hz: 440.0,
        has_vocals: false,
        sub_bass_present: false,
        expected_loop_regions: Vec::new(),
        forbidden_cut_windows: Vec::new(),
    }
}

fn loop_region(
    start_sec: f64,
    end_sec: f64,
    period_sec: f64,
    bars: Option<u32>,
    tolerance_sec: f64,
) -> ExpectedLoopRegion {
    ExpectedLoopRegion {
        start_sec,
        end_sec,
        period_sec,
        bars,
        tolerance_sec,
    }
}

fn synth_edm_128(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 128.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec;
    let total_sec = 3.0 * phrase_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let chords = [174.61, 207.65, 261.63, 349.23];
    let mut saws_l: Vec<PhaseOsc> = chords
        .iter()
        .map(|&f| PhaseOsc::new(f * 1.004, sr))
        .collect();
    let mut saws_r: Vec<PhaseOsc> = chords
        .iter()
        .map(|&f| PhaseOsc::new(f * 0.996, sr))
        .collect();
    let mut sub_osc = PhaseOsc::new(58.27, sr);
    let mut buildup_hp_l = Biquad::highpass(260.0, 0.707, sr);
    let mut buildup_hp_r = Biquad::highpass(260.0, 0.707, sr);
    let mut hat_hp = Biquad::highpass(3200.0, 0.8, sr);

    let p1 = (phrase_sec * sr as f64).round() as usize;
    let beat_frames = beat_sec * sr as f64;

    for i in 0..frames {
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
    }

    let kick = KickTone {
        amp: 0.48,
        pitch_start: 183.0,
        pitch_end: 48.0,
        decay_rate: 34.0,
    };
    let open_hat = HatTone {
        amp: 0.20,
        open: true,
        pan: 0.15,
    };
    for b in 16..48 {
        let start = (b as f64 * beat_frames).round() as usize;
        if start < frames {
            add_kick(&mut l, &mut r, start, sr, kick);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, open_hat, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let mut meta = metered_meta("edm_128_buildup_drop", sr, frames, 128.0, 2.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.08,
    )];
    meta.forbidden_cut_windows = vec![(0.0, 7.3)];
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
    let kick = KickTone {
        amp: 0.50,
        pitch_start: 175.0,
        pitch_end: 52.0,
        decay_rate: 38.0,
    };
    let closed_hat = HatTone {
        amp: 0.13,
        open: false,
        pan: -0.2,
    };
    for bar in 0..16 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 2.5] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, kick);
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
                add_hat(&mut l, &mut r, idx, sr, closed_hat, rng);
            }
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let mut meta = metered_meta("dnb_174_break_sub", sr, frames, 174.0, 3.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.08,
    )];
    (vec![l, r], meta)
}

fn synth_phonk_75(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 75.0;
    let beat_sec = 60.0 / bpm;
    let bar_sec = 4.0 * beat_sec;
    let phrase_sec = 2.0 * bar_sec;
    let total_sec = 4.0 * phrase_sec;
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

    let kick = KickTone {
        amp: 0.48,
        pitch_start: 160.0,
        pitch_end: 44.0,
        decay_rate: 30.0,
    };
    let closed_hat = HatTone {
        amp: 0.14,
        open: false,
        pan: 0.25,
    };
    for bar in 0..8 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 0.75, 2.5] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, kick);
            }
        }
        let sn = ((bar_b + 2.0) * beat_frames).round() as usize;
        if sn < frames {
            add_snare(&mut l, &mut r, sn, sr, 0.45, rng);
        }
        for step in 0..16 {
            let idx = ((bar_b + step as f64 * 0.25) * beat_frames).round() as usize;
            if idx < frames {
                add_hat(&mut l, &mut r, idx, sr, closed_hat, rng);
            }
        }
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
    let mut meta = metered_meta("phonk_75_halftime", sr, frames, 75.0, 2.0);
    meta.allow_half_double_bpm = true;
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(2),
        0.08,
    )];
    (vec![l, r], meta)
}

fn synth_techno_132(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 132.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec;
    let total_sec = 3.0 * phrase_sec;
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
            let rum =
                rumble_lp.process(rumble_hp.process(rng.next_bipolar())) as f32 * rumble_env * 2.2;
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

    let kick = KickTone {
        amp: 0.50,
        pitch_start: 196.0,
        pitch_end: 46.0,
        decay_rate: 36.0,
    };
    let open_hat = HatTone {
        amp: 0.19,
        open: true,
        pan: 0.0,
    };
    for b in 0..48 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, kick);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, open_hat, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let mut meta = metered_meta("techno_132_driving", sr, frames, 132.0, 2.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.08,
    )];
    meta.forbidden_cut_windows = vec![(0.0, 7.1)];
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
    let phrase_sec = 4.0 * bar_sec;
    let total_sec = 3.0 * phrase_sec;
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
    let kick = KickTone {
        amp: 0.34,
        pitch_start: 150.0,
        pitch_end: 54.0,
        decay_rate: 32.0,
    };
    for b in 0..48 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, kick);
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
                FormantSegment {
                    start: s,
                    len: seg_len,
                    sr,
                    f0_hz: f0,
                    vowel,
                    amp: 0.38,
                    wide_double,
                    consonants: true,
                },
                rng,
            );
        }

        let b_start = p_end.saturating_sub(breath_frames);
        add_breath(&mut l, &mut r, b_start, breath_frames, sr, 0.04, rng);

        // Internal barlines fall mid-vocal phrase.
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

    let mut meta = metered_meta(id, sr, frames, 115.0, 2.0);
    meta.has_vocals = true;
    if !different_verses {
        meta.expected_loop_regions = vec![loop_region(
            phrase_sec,
            2.0 * phrase_sec,
            phrase_sec,
            Some(4),
            0.12,
        )];
    }
    meta.forbidden_cut_windows = forbidden;
    (vec![l, r], meta)
}

fn synth_rap_92(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 92.0;
    let beat_sec = 60.0 / bpm;
    let bar_sec = 4.0 * beat_sec;
    let phrase_sec = 4.0 * bar_sec;
    let total_sec = 3.0 * phrase_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let beat_frames = beat_sec * sr as f64;

    let mut sub = PhaseOsc::new(49.0, sr);
    let mut rhodes1 = PhaseOsc::new(220.0, sr);
    let mut rhodes2 = PhaseOsc::new(261.63, sr);
    for i in 0..frames {
        let s = sub.next_sample(lut) * 0.28;
        let rh = (rhodes1.next_sample(lut) + 0.7 * rhodes2.next_sample(lut)) * 0.10;
        l[i] = s + rh;
        r[i] = s + rh * 0.94;
    }

    let kick = KickTone {
        amp: 0.45,
        pitch_start: 165.0,
        pitch_end: 49.0,
        decay_rate: 32.0,
    };
    for bar in 0..12 {
        let bar_b = (bar * 4) as f64;
        for &kb in &[0.0, 1.5, 2.75] {
            let idx = ((bar_b + kb) * beat_frames).round() as usize;
            if idx < frames {
                add_kick(&mut l, &mut r, idx, sr, kick);
            }
        }
        for &sb in &[1.0, 3.0] {
            let idx = ((bar_b + sb) * beat_frames).round() as usize;
            if idx < frames {
                add_snare(&mut l, &mut r, idx, sr, 0.40, rng);
            }
        }
        if bar % 2 == 1 {
            let ad_start = ((bar_b + 3.5) * beat_frames).round() as usize;
            let ad_len = (0.28 * beat_frames).round() as usize;
            let mut ad_l = vec![0.0f32; ad_len];
            let mut ad_r = vec![0.0f32; ad_len];
            add_formant_phrase_segment(
                &mut ad_l,
                &mut ad_r,
                FormantSegment {
                    start: 0,
                    len: ad_len,
                    sr,
                    f0_hz: 185.0,
                    vowel: Vowel::A,
                    amp: 0.30,
                    wide_double: false,
                    consonants: true,
                },
                rng,
            );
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
            add_formant_phrase_segment(
                &mut l,
                &mut r,
                FormantSegment {
                    start: cursor,
                    len: syl_len,
                    sr,
                    f0_hz: f0,
                    vowel: v,
                    amp: 0.34,
                    wide_double: false,
                    consonants: true,
                },
                rng,
            );
            cursor += syl_len;
            idx += 1;
        }
        add_breath(
            &mut l,
            &mut r,
            p_end.saturating_sub(breath_frames),
            breath_frames,
            sr,
            0.04,
            rng,
        );
        for bar in 1..=3 {
            let t_bar = p_start_sec + bar as f64 * bar_sec;
            forbidden.push((t_bar - 0.15, t_bar + 0.15));
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let mut meta = metered_meta("rap_92_beat_adlibs", sr, frames, 92.0, 2.5);
    meta.has_vocals = true;
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.15,
    )];
    meta.forbidden_cut_windows = forbidden;
    (vec![l, r], meta)
}

fn synth_rock_metal(
    sr: u32,
    is_metal: bool,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm0 = if is_metal { 206.0 } else { 148.0 };
    let total_sec = if is_metal { 21.0 } else { 26.0 };
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];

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

    let metal_kick_main = KickTone {
        amp: 0.42,
        pitch_start: 160.0,
        pitch_end: 56.0,
        decay_rate: 42.0,
    };
    let metal_kick_double = KickTone {
        amp: 0.38,
        pitch_start: 160.0,
        pitch_end: 56.0,
        decay_rate: 42.0,
    };
    let rock_kick = KickTone {
        amp: 0.44,
        pitch_start: 155.0,
        pitch_end: 52.0,
        decay_rate: 36.0,
    };

    let mut t_beat = 0.0f64;
    let mut k = 0usize;
    let mut crash_hp = Biquad::highpass(3000.0, 0.7, sr);
    while t_beat < total_sec - 0.1 {
        let idx = (t_beat * sr as f64).round() as usize;
        if idx < frames {
            if is_metal {
                add_kick(&mut l, &mut r, idx, sr, metal_kick_main);
                let half_idx = ((t_beat + 30.0 / bpm0) * sr as f64).round() as usize;
                if half_idx < frames {
                    add_kick(&mut l, &mut r, half_idx, sr, metal_kick_double);
                }
            } else if k.is_multiple_of(2) {
                add_kick(&mut l, &mut r, idx, sr, rock_kick);
            }
            if k % 4 == 1 || k % 4 == 3 {
                add_snare(&mut l, &mut r, idx, sr, 0.40, rng);
            }
            if k.is_multiple_of(16) {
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
    let id = if is_metal {
        "metal_206_double_kick"
    } else {
        "rock_148_live_drift"
    };
    let mut meta = metered_meta(id, sr, frames, bpm0, 8.0);
    meta.allow_half_double_bpm = is_metal;
    (vec![l, r], meta)
}

fn synth_orchestral(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 84.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec;
    let total_sec = 3.0 * phrase_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let freqs = [87.31, 130.81, 174.61, 220.0];
    let mut str_l: Vec<PhaseOsc> = freqs
        .iter()
        .map(|&f| PhaseOsc::new(f * 1.003, sr))
        .collect();
    let mut str_r: Vec<PhaseOsc> = freqs
        .iter()
        .map(|&f| PhaseOsc::new(f * 0.997, sr))
        .collect();
    let mut vib = PhaseOsc::new(5.2, sr);
    let mut brass_lp = Biquad::lowpass(1200.0, 0.707, sr);
    let mut rev = SchroederReverb::new(sr, 1.8);
    let p_frames = (phrase_sec * sr as f64).round() as usize;

    for i in 0..frames {
        let local = i % p_frames.max(1);
        let t_local = local as f64 / sr as f64;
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
    let mut meta = metered_meta("orchestral_strings_brass", sr, frames, 84.0, 4.0);
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.20,
    )];
    (vec![l, r], meta)
}

fn synth_ambient_pads(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 30.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();

    let freqs = [130.81, 196.00, 293.66, 329.63];
    let mut osc_l: Vec<PhaseOsc> = freqs.iter().map(|&f| PhaseOsc::new(f, sr)).collect();
    let mut osc_r: Vec<PhaseOsc> = freqs
        .iter()
        .map(|&f| PhaseOsc::with_phase(f * 1.002, sr, 0.8))
        .collect();
    let mut dis_osc = PhaseOsc::new(277.18, sr);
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
    let mut meta = unmetered_meta(
        "ambient_pads_30s",
        sr,
        frames,
        ExpectedRegime::BeatlessContinuous,
    );
    meta.expected_loop_regions = vec![
        loop_region(4.0, 10.0, 6.0, None, 0.5),
        loop_region(18.0, 24.0, 6.0, None, 0.5),
    ];
    meta.forbidden_cut_windows = vec![(11.5, 15.5)];
    (vec![l, r], meta)
}

fn synth_acoustic_classical(
    sr: u32,
    is_classical_piano: bool,
    _rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let bpm = 96.0;
    let beat_sec = 60.0 / bpm;
    let phrase_sec = 16.0 * beat_sec;
    let total_sec = 2.5 * phrase_sec;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let mut rev = SchroederReverb::new(sr, 0.7);

    let arp_freqs = if is_classical_piano {
        [
            261.63, 329.63, 392.00, 523.25, 440.00, 392.00, 329.63, 293.66,
        ]
    } else {
        [
            196.00, 246.94, 293.66, 392.00, 329.63, 293.66, 246.94, 220.00,
        ]
    };

    let eighth = beat_sec * 0.5;
    let num_steps = (total_sec / eighth).floor() as usize;
    let p1 = (phrase_sec * sr as f64).round() as usize;
    let partials = [1.0, 0.55, 0.30, 0.16, 0.08];
    let decay_rates = [3.5, 4.7, 6.0, 7.2, 8.4];

    for step in 0..num_steps {
        let start = (step as f64 * eighth * sr as f64).round() as usize;
        if start >= frames {
            break;
        }
        let len = ((0.65 * sr as f64) as usize).min(frames.saturating_sub(start));
        let f0 = arp_freqs[step % arp_freqs.len()];
        let dyn_gain = if start < p1 { 0.25 } else { 0.65 };
        let mut oscs: [PhaseOsc; 5] =
            std::array::from_fn(|p| PhaseOsc::new(f0 * (p + 1) as f64, sr));
        let mut envs: [ExpDecay; 5] =
            std::array::from_fn(|p| ExpDecay::new(partials[p] * dyn_gain, decay_rates[p], sr));
        let attack = ((0.006 * sr as f64) as usize).max(4);
        for k in 0..len {
            let atk = if k < attack {
                k as f32 / attack as f32
            } else {
                1.0
            };
            let mut s = 0.0f32;
            for p in 0..5 {
                s += oscs[p].next_sample(lut) * envs[p].step();
            }
            s *= atk * 0.28;
            // Center-panned dry signal tests SVAD resilience against false vocal detection.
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
    let id = if is_classical_piano {
        "classical_solo_piano_96"
    } else {
        "acoustic_fingerpicked_96"
    };
    let mut meta = metered_meta(id, sr, frames, 96.0, 3.0);
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.15,
    )];
    (vec![l, r], meta)
}

fn synth_rubato_piano(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let total_sec = 26.0;
    let frames = (total_sec * sr as f64).round() as usize;
    let mut l = vec![0.0f32; frames];
    let mut r = vec![0.0f32; frames];
    let lut = SineLut::table();
    let motif = [
        261.63, 293.66, 329.63, 392.00, 440.00, 392.00, 349.23, 329.63,
    ];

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

    let mut t = 0.2;
    let mut idx = 0usize;
    while t < total_sec - 0.5 {
        if (2.0..10.0).contains(&t) || (14.0..22.0).contains(&t) {
            // Reserve motif windows for the identical repeated phrases stamped below.
            t += 0.5;
            continue;
        }
        let s = (t * sr as f64).round() as usize;
        render_note(&mut l, &mut r, s, motif[idx % motif.len()], sr);
        let bpm = 78.0 + 18.0 * (TAU * t / 9.0).sin();
        t += 60.0 / bpm;
        idx += 1;
    }

    let offsets = [0.0, 0.72, 1.50, 2.38, 3.40, 4.55, 5.85, 7.20];
    for &base in &[2.0, 14.0] {
        for (n_i, &off) in offsets.iter().enumerate() {
            let s = ((base + off) * sr as f64).round() as usize;
            render_note(&mut l, &mut r, s, motif[n_i], sr);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let mut meta = unmetered_meta("rubato_piano", sr, frames, ExpectedRegime::ElasticRubato);
    meta.expected_loop_regions = vec![loop_region(2.25, 14.25, 12.0, None, 0.4)];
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
        let base = d1.next_sample(lut) * 0.25
            + d2.next_sample(lut) * 0.18
            + d3.next_sample(lut) * 0.14 * sh;
        l[i] = base;
        r[i] = base * 0.85 + d4_r.next_sample(lut) * 0.12;
    }

    let mut meta = unmetered_meta(
        "beatless_drone",
        sr,
        frames,
        ExpectedRegime::BeatlessContinuous,
    );
    meta.expected_loop_regions = vec![loop_region(3.0, 15.0, 12.0, None, 0.5)];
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

    let chord_roots = [110.0, 146.83, 196.00, 130.81];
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

    let k_34_54 = KickTone {
        amp: 0.52,
        pitch_start: 165.0,
        pitch_end: 48.0,
        decay_rate: 32.0,
    };
    let k_54_sub = KickTone {
        amp: 0.36,
        pitch_start: 150.0,
        pitch_end: 52.0,
        decay_rate: 36.0,
    };
    let k_78_118 = KickTone {
        amp: 0.54,
        pitch_start: 170.0,
        pitch_end: 48.0,
        decay_rate: 32.0,
    };
    let k_78_118_sub = KickTone {
        amp: 0.34,
        pitch_start: 150.0,
        pitch_end: 52.0,
        decay_rate: 36.0,
    };

    for bar in 0..bars {
        for beat in 0..beats_per_bar {
            let idx = ((bar * beats_per_bar + beat) as f64 * beat_frames).round() as usize;
            if idx >= frames {
                continue;
            }
            match beats_per_bar {
                3 => {
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, k_34_54);
                    } else {
                        add_hat(
                            &mut l,
                            &mut r,
                            idx,
                            sr,
                            HatTone {
                                amp: 0.22,
                                open: false,
                                pan: 0.2,
                            },
                            rng,
                        );
                    }
                }
                5 => {
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, k_34_54);
                    } else if beat == 3 {
                        add_kick(&mut l, &mut r, idx, sr, k_54_sub);
                    }
                    if beat == 2 || beat == 4 {
                        add_snare(&mut l, &mut r, idx, sr, 0.30, rng);
                    }
                }
                7 => {
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, k_78_118);
                    } else if beat == 2 || beat == 4 {
                        add_kick(&mut l, &mut r, idx, sr, k_78_118_sub);
                        add_snare(&mut l, &mut r, idx, sr, 0.34, rng);
                    } else {
                        add_hat(
                            &mut l,
                            &mut r,
                            idx,
                            sr,
                            HatTone {
                                amp: 0.18,
                                open: false,
                                pan: 0.0,
                            },
                            rng,
                        );
                    }
                }
                _ => {
                    if beat == 0 {
                        add_kick(&mut l, &mut r, idx, sr, k_78_118);
                    } else if beat == 2 || beat == 7 {
                        add_snare(&mut l, &mut r, idx, sr, 0.35, rng);
                    } else if beat == 4 || beat == 9 {
                        add_kick(&mut l, &mut r, idx, sr, k_78_118_sub);
                    } else {
                        add_hat(
                            &mut l,
                            &mut r,
                            idx,
                            sr,
                            HatTone {
                                amp: 0.16,
                                open: false,
                                pan: 0.0,
                            },
                            rng,
                        );
                    }
                }
            }
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let phrase_sec = 4.0 * bar_sec;
    let mut meta = metered_meta(id, sr, frames, bpm, 3.0);
    meta.planted_beats_per_bar = Some(beats_per_bar);
    meta.expected_loop_regions = vec![loop_region(
        phrase_sec,
        2.0 * phrase_sec,
        phrase_sec,
        Some(4),
        0.10,
    )];
    (vec![l, r], meta)
}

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
    let kick = KickTone {
        amp: 0.35,
        pitch_start: 160.0,
        pitch_end: 50.0,
        decay_rate: 35.0,
    };
    let hat = HatTone {
        amp: 0.15,
        open: false,
        pan: 0.0,
    };
    let mut b = 0usize;
    while (b as f64 * beat_frames) < frames as f64 {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, kick);
        }
        let off = ((b as f64 + 0.5) * beat_frames).round() as usize;
        if off < frames {
            add_hat(&mut l, &mut r, off, sr, hat, rng);
        }
        b += 1;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let mut meta = metered_meta(id, sr, frames, 120.0, 5.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(0.0, period_sec, period_sec, None, 0.10)];
    (vec![l, r], meta)
}

fn synth_long_track(sr: u32, _rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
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

    let intro = synth_section(55.0, 220.0, 0.25);
    let verse = synth_section(61.74, 246.94, 0.35);
    let chorus = synth_section(55.0, 277.18, 0.42);
    let bridge = synth_section(49.0, 196.0, 0.30);
    let outro = synth_section(55.0, 220.0, 0.20);

    let pattern = [
        &intro, &intro, &intro, &intro, &verse, &verse, &verse, &verse, &chorus, &chorus, &chorus,
        &chorus, &verse, &verse, &verse, &verse, &chorus, &chorus, &chorus, &chorus, &bridge,
        &bridge, &bridge, &bridge, &verse, &verse, &chorus, &chorus, &chorus, &chorus, &bridge,
        &bridge, &chorus, &chorus, &chorus, &chorus, &outro, &outro, &outro, &outro,
    ];

    let mut l = Vec::with_capacity(total_frames);
    let mut r = Vec::with_capacity(total_frames);
    for sec in pattern {
        l.extend_from_slice(&sec.0);
        r.extend_from_slice(&sec.1);
    }

    let chorus_a_start = 8.0 * sec_len_sec;
    let chorus_b_start = 16.0 * sec_len_sec;
    let mut meta = metered_meta("long_track_5min_plus", sr, total_frames, 124.0, 2.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(
        chorus_a_start,
        chorus_b_start,
        4.0 * sec_len_sec,
        Some(16),
        0.25,
    )];
    (vec![l, r], meta)
}

fn synth_silence_fade_tails(
    sr: u32,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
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
    let kick = KickTone {
        amp: 0.36,
        pitch_start: 160.0,
        pitch_end: 50.0,
        decay_rate: 34.0,
    };
    let hat = HatTone {
        amp: 0.14,
        open: false,
        pan: 0.0,
    };
    let mut pos = f2;
    while pos < f14 {
        add_kick(&mut l, &mut r, pos, sr, kick);
        if pos + beat_frames / 2 < f14 {
            add_hat(&mut l, &mut r, pos + beat_frames / 2, sr, hat, rng);
        }
        pos += beat_frames;
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let mut meta = metered_meta("silence_and_fade_tails", sr, frames, 120.0, 3.0);
    meta.planted_downbeat_sec = Some(2.0);
    meta.sub_bass_present = true;
    meta.expected_loop_regions = vec![loop_region(2.0, 10.0, 8.0, Some(4), 0.1)];
    meta.forbidden_cut_windows = vec![(0.0, 2.0), (14.0, 20.0)];
    (vec![l, r], meta)
}

fn synth_dc_offset_track(sr: u32, rng: &mut DeterministicRng) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let (mut ch, meta) = synth_short_track(sr, 16.0, 8.0, "dc_offset_track", rng);
    for s in &mut ch[0] {
        *s = (*s * 0.7 + 0.18).clamp(-0.99, 0.99);
    }
    for s in &mut ch[1] {
        *s = (*s * 0.7 - 0.12).clamp(-0.99, 0.99);
    }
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
            add_hat(
                &mut l,
                &mut r,
                idx,
                sr,
                HatTone {
                    amp: 0.22,
                    open: false,
                    pan: if b % 2 == 0 { -0.8 } else { 0.8 },
                },
                rng,
            );
        }
    }
    soft_limit_stereo(&mut l, &mut r, 0.90);
    let meta = metered_meta("wide_stereo_2ch", sr, frames, 120.0, 3.0);
    (vec![l, r], meta)
}

fn synth_clipping_or_quiet(
    sr: u32,
    hot_clip: bool,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
    let (mut ch, mut meta) = synth_short_track(sr, 16.0, 8.0, "clipping_or_quiet", rng);
    if hot_clip {
        for s in ch.iter_mut().flat_map(|c| c.iter_mut()) {
            *s = (*s * 2.2).clamp(-1.0, 1.0);
        }
        meta.id = "hot_clipping_0dbfs";
    } else {
        let peak = ch
            .iter()
            .flat_map(|c| c.iter())
            .map(|s| s.abs())
            .fold(0.0f32, f32::max);
        let scale = if peak > 1e-9 { 0.01 / peak } else { 0.01 };
        for s in ch.iter_mut().flat_map(|c| c.iter_mut()) {
            *s *= scale;
        }
        meta.id = "quiet_minus_40dbfs";
    }
    (ch, meta)
}

fn synth_half_double_trap(
    sr: u32,
    half_time_72: bool,
    rng: &mut DeterministicRng,
) -> (Vec<Vec<f32>>, FixtureMetadata) {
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

    let ht_kick = KickTone {
        amp: 0.48,
        pitch_start: 160.0,
        pitch_end: 48.0,
        decay_rate: 30.0,
    };
    let ht_hat = HatTone {
        amp: 0.14,
        open: false,
        pan: 0.15,
    };
    let dt_kick = KickTone {
        amp: 0.48,
        pitch_start: 175.0,
        pitch_end: 52.0,
        decay_rate: 38.0,
    };
    let dt_hat = HatTone {
        amp: 0.12,
        open: false,
        pan: -0.15,
    };

    let beat_frames = beat_sec * sr as f64;
    let total_beats = (total_sec / beat_sec).floor() as usize;
    for b in 0..total_beats {
        let idx = (b as f64 * beat_frames).round() as usize;
        if idx >= frames {
            break;
        }
        if half_time_72 {
            if b % 4 == 0 || b % 4 == 2 {
                add_kick(&mut l, &mut r, idx, sr, ht_kick);
            }
            if b % 4 == 2 {
                add_snare(&mut l, &mut r, idx, sr, 0.44, rng);
            }
            for sub_step in 0..4 {
                let h_idx = ((b as f64 + sub_step as f64 * 0.25) * beat_frames).round() as usize;
                if h_idx < frames {
                    add_hat(&mut l, &mut r, h_idx, sr, ht_hat, rng);
                }
            }
        } else {
            if b % 2 == 0 {
                add_kick(&mut l, &mut r, idx, sr, dt_kick);
            } else {
                add_snare(&mut l, &mut r, idx, sr, 0.44, rng);
            }
            add_hat(&mut l, &mut r, idx, sr, dt_hat, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.92);
    let id = if half_time_72 {
        "half_time_trap_72"
    } else {
        "double_time_trap_176"
    };
    let mut meta = metered_meta(id, sr, frames, bpm, 3.0);
    meta.sub_bass_present = true;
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
        let s =
            (oscs[0].next_sample(lut) + oscs[1].next_sample(lut) + oscs[2].next_sample(lut)) * 0.16;
        l[i] = s;
        r[i] = s * 0.96;
    }

    let beat_frames = (beat_sec * sr as f64).round() as usize;
    let kick = KickTone {
        amp: 0.34,
        pitch_start: 155.0,
        pitch_end: 50.0,
        decay_rate: 34.0,
    };
    let hat = HatTone {
        amp: 0.14,
        open: false,
        pan: 0.0,
    };
    for b in 0..32 {
        let idx = b * beat_frames;
        if idx < frames {
            add_kick(&mut l, &mut r, idx, sr, kick);
        }
        if b % 2 == 1 && idx < frames {
            add_hat(&mut l, &mut r, idx, sr, hat, rng);
        }
    }

    soft_limit_stereo(&mut l, &mut r, 0.90);
    let mut meta = metered_meta(id, sr, frames, bpm, 2.5);
    meta.tuning_a4_hz = a4_hz;
    meta.expected_loop_regions = vec![loop_region(0.0, 8.0, 8.0, Some(4), 0.1)];
    (vec![l, r], meta)
}
