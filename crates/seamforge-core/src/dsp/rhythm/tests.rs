use super::types::*;
use std::f64::consts::PI;

use super::*;
use crate::dsp::features::{extract_features, precondition_audio};

fn run_stage2(channels: Vec<Vec<f32>>, sr: u32, mode: AnalysisMode) -> RhythmAnalysis {
    let cancel = AtomicBool::new(false);
    let pre = precondition_audio(&channels, sr);
    let feat = extract_features(&pre, &cancel).unwrap();
    analyze_rhythm(&pre, &feat, mode, &cancel).unwrap()
}

struct TestLcg(u64);

impl TestLcg {
    fn next_f64(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64 / (u32::MAX as f64 / 2.0)) - 1.0
    }
}

fn synth_phonk_trap(sr: u32, bpm: f64, dur: f64) -> Vec<f32> {
    let beat_sec = 60.0 / bpm;
    let total = (dur * sr as f64).round() as usize;
    let mut sig = vec![0.0f32; total];
    let mut lcg = TestLcg(0xDEAD_BEEF);
    let mut hat_hp = 0.0f64;
    let mut prev_n = 0.0f64;
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let in_beat_pos = (t % (beat_sec * 4.0)) / beat_sec;
        let mut kick = 0.0;
        for &kt in &[0.0, 2.5] {
            let dt = (in_beat_pos - kt) * beat_sec;
            if (0.0..0.28).contains(&dt) {
                kick += (2.0 * PI * (45.0 + 95.0 * (-dt * 40.0).exp()) * dt).sin()
                    * (-dt * 14.0).exp()
                    * 0.58;
            }
        }
        let dt_snare = (in_beat_pos - 2.0) * beat_sec;
        let snare = if (0.0..0.15).contains(&dt_snare) {
            (lcg.next_f64() * 0.25 + (2.0 * PI * 190.0 * dt_snare).sin() * 0.22)
                * (-dt_snare * 30.0).exp()
        } else {
            0.0
        };
        let sub16 = t % (beat_sec * 0.25);
        let n_raw = lcg.next_f64();
        hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
        prev_n = n_raw;
        let hat = hat_hp * (-sub16 * 120.0).exp() * 0.22;
        *s = (kick + snare + hat).clamp(-0.98, 0.98) as f32;
    }
    sig
}

fn synth_twostep_dnb(
    sr: u32,
    bpm: f64,
    dur: f64,
    with_hats_and_ghosts: bool,
    reese_amp: f64,
    lcg: &mut TestLcg,
) -> Vec<f32> {
    let beat_sec = 60.0 / bpm;
    let total = (dur * sr as f64).round() as usize;
    let chords = [
        [220.0, 261.63, 329.63],
        [196.0, 246.94, 293.66],
        [174.61, 220.0, 261.63],
        [164.81, 196.0, 246.94],
    ];
    let snares_full = [(1.0f64, 0.50f64), (3.0, 0.50), (1.75, 0.16), (3.75, 0.16)];
    let snares_clean = [(1.0f64, 0.50f64), (3.0, 0.50)];
    let snares: &[(f64, f64)] = if with_hats_and_ghosts {
        &snares_full
    } else {
        &snares_clean
    };
    let mut hat_hp = 0.0f64;
    let mut prev_n = 0.0f64;
    let mut dnb = vec![0.0f32; total];
    for (i, s) in dnb.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let bar_sec = beat_sec * 4.0;
        let bar_idx = (t / bar_sec).floor() as usize;
        let in_bar_beats = (t % bar_sec) / beat_sec;
        let mut kick = 0.0;
        for &kt in &[0.0f64, 2.5f64] {
            let dt = (in_bar_beats - kt) * beat_sec;
            if (0.0..0.18).contains(&dt) {
                kick += (2.0 * PI * (50.0 + 120.0 * (-dt * 65.0).exp()) * dt).sin()
                    * (-dt * 38.0).exp()
                    * 0.58;
            }
        }
        let mut snare = 0.0;
        for &(st, amp) in snares {
            let dt = (in_bar_beats - st) * beat_sec;
            if (0.0..0.14).contains(&dt) {
                snare += (lcg.next_f64() * 0.35 + (2.0 * PI * 210.0 * dt).sin() * 0.25)
                    * (-dt * 32.0).exp()
                    * amp
                    * 2.0;
            }
        }
        let hat = if with_hats_and_ghosts {
            let n_raw = lcg.next_f64();
            hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
            prev_n = n_raw;
            hat_hp * (-(t % (beat_sec * 0.5)) * 110.0).exp() * 0.16
        } else {
            0.0
        };
        let ch = chords[bar_idx % 4];
        let reese = (2.0 * PI * 55.0 * t).sin() * reese_amp
            + ((2.0 * PI * ch[0] * t).sin() + (2.0 * PI * ch[1] * t).sin()) * 0.08;
        *s = (kick + snare + hat + reese).clamp(-0.98, 0.98) as f32;
    }
    dnb
}

fn synth_2bar_pop(sr: u32, bpm: f64) -> Vec<f32> {
    let beat_sec = 60.0 / bpm;
    let total = (16.0 * sr as f64).round() as usize;
    let chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63]];
    let mut lcg = TestLcg(0x1357_2468);
    let mut pop = vec![0.0f32; total];
    for (i, s) in pop.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / beat_sec).floor() as usize;
        let in_beat = t - b_idx as f64 * beat_sec;
        let bar = (b_idx / 4) % 2;
        let phase = b_idx % 4;
        let kick = if phase == 0 || phase == 2 {
            (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                * (-in_beat * 28.0).exp()
                * 0.58
        } else {
            0.0
        };
        let snare = if phase == 1 || phase == 3 {
            (lcg.next_f64() * 0.30 + (2.0 * PI * 200.0 * in_beat).sin() * 0.22)
                * (-in_beat * 30.0).exp()
        } else {
            0.0
        };
        let ch = chords[bar];
        let pad = ((2.0 * PI * ch[0] * t).sin()
            + 0.7 * (2.0 * PI * ch[1] * t).sin()
            + 0.5 * (2.0 * PI * ch[2] * t).sin())
            * 0.14;
        *s = (kick + snare + pad).clamp(-0.98, 0.98) as f32;
    }
    pop
}

fn synth_slow_ballad(sr: u32, bpm: f64, dur: f64) -> Vec<f32> {
    let beat_sec = 60.0 / bpm;
    let total = (dur * sr as f64).round() as usize;
    let chords = [
        [261.63, 329.63, 392.00],
        [220.00, 261.63, 329.63],
        [174.61, 220.00, 261.63],
        [196.00, 246.94, 293.66],
    ];
    let mut lcg = TestLcg(0xAAAA_5555);
    let mut ballad = vec![0.0f32; total];
    for (i, s) in ballad.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / beat_sec).floor() as usize;
        let in_beat = t - b_idx as f64 * beat_sec;
        let bar = (b_idx / 4) % 4;
        let phase = b_idx % 4;
        let kick = if phase == 0 || phase == 2 {
            (2.0 * PI * (52.0 + 95.0 * (-in_beat * 42.0).exp()) * in_beat).sin()
                * (-in_beat * 22.0).exp()
                * 0.56
        } else {
            0.0
        };
        let snare = if phase == 1 || phase == 3 {
            (lcg.next_f64() * 0.28 + (2.0 * PI * 195.0 * in_beat).sin() * 0.22)
                * (-in_beat * 26.0).exp()
        } else {
            0.0
        };
        let ch = chords[bar];
        let pno = ((2.0 * PI * ch[0] * t).sin()
            + 0.7 * (2.0 * PI * ch[1] * t).sin()
            + 0.5 * (2.0 * PI * ch[2] * t).sin())
            * 0.14
            * (-in_beat * 2.5).exp();
        *s = (kick + snare + pno).clamp(-0.98, 0.98) as f32;
    }
    ballad
}

#[test]
fn rhythm_dnb_174bpm_tracks_174_not_87() {
    let sr = 44_100u32;
    let bpm = 174.0f64;
    let beat_sec = 60.0 / bpm;
    let dur = 16.0;
    let total = (dur * sr as f64).round() as usize;
    let mut sig = vec![0.0f32; total];
    let mut lcg = TestLcg(0x1122_3344);
    for (i, s) in sig.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let beat_idx = (t / beat_sec).floor() as usize;
        let in_beat = t - beat_idx as f64 * beat_sec;
        let b = beat_idx % 4;
        let kick = if b == 0 || b == 2 {
            (2.0 * PI * (50.0 + 125.0 * (-in_beat * 65.0).exp()) * in_beat).sin()
                * (-in_beat * 40.0).exp()
                * 0.55
        } else {
            0.0
        };
        let snare = if b == 1 || b == 3 {
            (lcg.next_f64() * 0.35 + (2.0 * PI * 215.0 * in_beat).sin() * 0.25)
                * (-in_beat * 34.0).exp()
        } else {
            0.0
        };
        let reese = (2.0 * PI * 55.0 * t).sin() * 0.25;
        *s = (kick + snare + reese).clamp(-0.98, 0.98) as f32;
    }
    let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
    assert_eq!(r.regime, AnalysisRegime::Metered);
    assert!(
        (r.bpm - 174.0).abs() <= 2.5,
        "DnB BPM wrong: got {:.2}",
        r.bpm
    );
    assert_eq!(r.beats_per_bar, 4);
    assert!(
        r.bpm_confidence >= 0.50,
        "DnB bpm_confidence too low: {}",
        r.bpm_confidence
    );
}

#[test]
fn rhythm_phonk_trap_75bpm_does_not_double_to_150() {
    let sr = 44_100u32;
    let sig = synth_phonk_trap(sr, 75.0, 19.2);
    let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
    assert_eq!(r.regime, AnalysisRegime::Metered);
    assert!(
        (r.bpm - 75.0).abs() <= 2.0,
        "Phonk/Trap 75 BPM doubled or drifted: got {:.2} (bpm_conf={:.3}, bpb={}, beats={})",
        r.bpm,
        r.bpm_confidence,
        r.beats_per_bar,
        r.beat_times.len()
    );
}

fn synth_meter_track(sr: u32, bpm: f64, meter: usize, offset: usize, bars: usize) -> Vec<f32> {
    let beat_sec = 60.0 / bpm;
    let total_beats = offset + bars * meter + 1;
    let total = (total_beats as f64 * beat_sec * sr as f64).round() as usize;
    let chords: [[f64; 3]; 3] = [
        [220.0, 261.63, 329.63],
        [174.61, 220.0, 261.63],
        [196.00, 246.94, 293.66],
    ];
    let mut out = vec![0.0f32; total];
    for (i, s) in out.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / beat_sec).floor() as usize;
        let in_beat = t - b_idx as f64 * beat_sec;
        let (bar_idx, phase) = if b_idx >= offset {
            let adj = b_idx - offset;
            (adj / meter, adj % meter)
        } else {
            (0, (b_idx + meter - offset) % meter)
        };
        let is_downbeat = b_idx >= offset && phase == 0;
        let is_secondary = meter == 6 && phase == 3;
        let kick_amp = if is_downbeat {
            0.65
        } else if is_secondary {
            0.30
        } else {
            0.15
        };
        let kick_f = if is_downbeat { 55.0 } else { 110.0 };
        let kick = (2.0 * PI * (kick_f + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
            * (-in_beat * 32.0).exp()
            * kick_amp;
        let ch = chords[bar_idx % chords.len()];
        let chord_sig = ((2.0 * PI * ch[0] * t).sin()
            + 0.7 * (2.0 * PI * ch[1] * t).sin()
            + 0.5 * (2.0 * PI * ch[2] * t).sin())
            * 0.14;
        *s = (kick + chord_sig).clamp(-0.98, 0.98) as f32;
    }
    out
}

#[test]
fn rhythm_multi_meter_dbn_odd_and_compound_meters_and_downbeat_offset() {
    let sr = 44_100u32;
    let cases: [(f64, usize, usize, usize); 5] = [
        (120.0, 4, 0, 8),
        (116.0, 3, 1, 10),
        (124.0, 5, 2, 8),
        (132.0, 7, 3, 7),
        (138.0, 6, 0, 8),
    ];
    for (bpm, meter, offset, bars) in cases {
        let sig = synth_meter_track(sr, bpm, meter, offset, bars);
        let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
        assert_eq!(
            r.beats_per_bar, meter as u32,
            "Meter mismatch for {meter} beats/bar (offset={offset}): got {}",
            r.beats_per_bar
        );
        assert_eq!(
            r.downbeat_offset, offset,
            "Downbeat offset mismatch for meter={meter}: got {}, expected {offset}",
            r.downbeat_offset
        );
        assert!(
            r.meter_confidence >= 0.35,
            "Meter confidence too low for meter={meter}: {} (bpm={:.2}, beats={})",
            r.meter_confidence,
            r.bpm,
            r.beat_times.len()
        );
    }
}

#[test]
fn rhythm_live_rock_metal_tempo_drift_and_cymbal_wash() {
    let sr = 44_100u32;
    let dur = 16.0f64;
    let total = (dur * sr as f64).round() as usize;

    let mut true_beats = Vec::new();
    let mut t = 0.0f64;
    while t < dur {
        true_beats.push(t);
        let bpm_t = 130.0 + 10.0 * (t / dur);
        t += 60.0 / bpm_t;
    }

    let mut sig = vec![0.0f32; total];
    let mut lcg = TestLcg(0xFACE_B00C);
    let mut cym_hp = 0.0f64;
    let mut prev_n = 0.0f64;
    let mut b_ptr = 0usize;
    for (i, s) in sig.iter_mut().enumerate() {
        let cur_t = i as f64 / sr as f64;
        while b_ptr + 1 < true_beats.len() && cur_t >= true_beats[b_ptr + 1] {
            b_ptr += 1;
        }
        let in_beat = (cur_t - true_beats[b_ptr]).max(0.0);
        let kick = (2.0 * PI * (60.0 + 115.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
            * (-in_beat * 26.0).exp()
            * 0.55;
        let guitar = ((2.0 * PI * 110.0 * cur_t).sin() + 0.7 * (2.0 * PI * 165.0 * cur_t).sin())
            .tanh()
            * 0.24;
        let n_raw = lcg.next_f64();
        cym_hp = 0.65 * (cym_hp + n_raw - prev_n);
        prev_n = n_raw;
        let cymbal = cym_hp * 0.14;
        *s = (kick + guitar + cymbal).clamp(-0.98, 0.98) as f32;
    }

    let r = run_stage2(vec![sig], sr, AnalysisMode::Auto);
    assert_ne!(r.regime, AnalysisRegime::BeatlessContinuous);

    let mut errs_ms: Vec<f64> = true_beats[2..true_beats.len() - 2]
        .iter()
        .map(|&tb| {
            r.beat_times
                .iter()
                .map(|&eb| (eb - tb).abs() * 1000.0)
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    errs_ms.sort_by(|a, b| a.total_cmp(b));
    let med_err = errs_ms[errs_ms.len() / 2];
    assert!(
        med_err <= 40.0,
        "Median beat tracking error under rock drift too large: {med_err:.2} ms"
    );
}

#[test]
fn rhythm_beatless_ambient_routes_to_beatless_continuous() {
    let sr = 44_100u32;
    let dur = 16.0f64;
    let total = (dur * sr as f64).round() as usize;
    let freqs = [146.83f64, 220.0, 293.66, 329.63];
    let sig: Vec<f32> = (0..total)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let swell = 0.5 + 0.45 * (2.0 * PI * 0.125 * t).sin();
            let mut acc = 0.0;
            for &f in &freqs {
                acc += (2.0 * PI * f * t).sin() * 0.12;
            }
            (acc * swell) as f32
        })
        .collect();

    for mode in [AnalysisMode::Auto, AnalysisMode::Ambient] {
        let r = run_stage2(vec![sig.clone()], sr, mode);
        assert_eq!(
            r.regime,
            AnalysisRegime::BeatlessContinuous,
            "Ambient swells failed to route to BeatlessContinuous in {mode:?} (bpm={:.2}, bpm_conf={:.3}, beats={})",
            r.bpm,
            r.bpm_confidence,
            r.beat_times.len()
        );
        assert!(
            r.bpm_confidence < 0.30,
            "Ambient bpm_confidence too high: {}",
            r.bpm_confidence
        );
        assert!(r.beat_times.windows(2).all(|w| w[1] > w[0]));
        assert!(r.beat_times.iter().all(|t| t.is_finite()));
    }
}

#[test]
fn rhythm_edge_cases_short_3s_clip_silence_and_dc() {
    let sr = 44_100u32;
    let n_short = sr as usize * 3;
    let beat_sec = 0.5;
    let short_120: Vec<f32> = (0..n_short)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let in_beat = t % beat_sec;
            let kick = (2.0 * PI * (55.0 + 110.0 * (-in_beat * 45.0).exp()) * in_beat).sin()
                * (-in_beat * 28.0).exp()
                * 0.55;
            let pad = (2.0 * PI * 220.0 * t).sin() * 0.15;
            (kick + pad).clamp(-0.98, 0.98) as f32
        })
        .collect();
    let r_short = run_stage2(vec![short_120], sr, AnalysisMode::Auto);
    assert!(
        (r_short.bpm - 120.0).abs() <= 3.5,
        "Short 3s 120 BPM clip wrong: {:.2}",
        r_short.bpm
    );

    let n_sil = sr as usize * 6;
    let silence_dc = vec![0.4f32; n_sil];
    let r_sil = run_stage2(vec![silence_dc], sr, AnalysisMode::Auto);
    assert_eq!(r_sil.regime, AnalysisRegime::BeatlessContinuous);
    assert_eq!(r_sil.meter_confidence, 0.0);
    assert!(r_sil.bpm.is_finite());
    assert!(r_sil.beat_times.iter().all(|t| t.is_finite()));
}

#[test]
fn rhythm_twostep_dnb_174_and_fast_odd_compound_avoid_quarter_and_third_collapse() {
    let sr = 44_100u32;
    let mut lcg = TestLcg(0xBEEF_4321);
    let dnb = synth_twostep_dnb(sr, 174.0, 16.0, true, 0.24, &mut lcg);
    let r_dnb = run_stage2(vec![dnb], sr, AnalysisMode::Auto);
    assert_eq!(
        r_dnb.regime,
        AnalysisRegime::Metered,
        "Two-step DnB regime wrong: got {:?} (bpm={:.2}, conf={:.3}, bpb={}, beats={})",
        r_dnb.regime,
        r_dnb.bpm,
        r_dnb.bpm_confidence,
        r_dnb.beats_per_bar,
        r_dnb.beat_times.len()
    );
    assert!(
        (r_dnb.bpm - 174.0).abs() <= 2.5,
        "Two-step DnB collapsed from 174 BPM: got {:.2} (bpb={})",
        r_dnb.bpm,
        r_dnb.beats_per_bar
    );
    assert_eq!(r_dnb.beats_per_bar, 4);

    let r_78_fast = run_stage2(
        vec![synth_meter_track(sr, 180.0, 7, 2, 10)],
        sr,
        AnalysisMode::Auto,
    );
    assert_eq!(r_78_fast.regime, AnalysisRegime::Metered);
    assert!(
        (r_78_fast.bpm - 180.0).abs() <= 2.5,
        "Fast 7/8 180 BPM collapsed: got {:.2}",
        r_78_fast.bpm
    );
    assert_eq!(r_78_fast.beats_per_bar, 7);
    assert_eq!(r_78_fast.downbeat_offset, 2);

    let r_68_fast = run_stage2(
        vec![synth_meter_track(sr, 165.0, 6, 0, 10)],
        sr,
        AnalysisMode::Auto,
    );
    assert_eq!(r_68_fast.regime, AnalysisRegime::Metered);
    assert!(
        (r_68_fast.bpm - 165.0).abs() <= 2.5,
        "Fast 6/8 165 BPM collapsed: got {:.2}",
        r_68_fast.bpm
    );
    assert_eq!(r_68_fast.beats_per_bar, 6);
    assert_eq!(r_68_fast.downbeat_offset, 0);

    let dnb_clean = synth_twostep_dnb(sr, 174.0, 16.0, false, 0.24, &mut lcg);
    let r_dnb_clean = run_stage2(vec![dnb_clean], sr, AnalysisMode::Auto);
    assert_eq!(r_dnb_clean.regime, AnalysisRegime::Metered);
    assert!(
        (r_dnb_clean.bpm - 174.0).abs() <= 2.5,
        "Clean two-step DnB collapsed from 174 BPM: got {:.2} (bpb={})",
        r_dnb_clean.bpm,
        r_dnb_clean.beats_per_bar
    );
}

#[test]
fn rhythm_four_four_with_two_bar_chords_does_not_inflate_to_eight_and_7_8_136_holds() {
    let sr = 44_100u32;
    let chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63]];
    let r_pop = run_stage2(vec![synth_2bar_pop(sr, 120.0)], sr, AnalysisMode::Auto);
    assert_eq!(r_pop.regime, AnalysisRegime::Metered);
    assert!(
        (r_pop.bpm - 120.0).abs() <= 2.0,
        "4/4 pop BPM drifted: {:.2}",
        r_pop.bpm
    );
    assert_eq!(
        r_pop.beats_per_bar, 4,
        "4/4 with 2-bar alternating chords inflated to {}/4",
        r_pop.beats_per_bar
    );

    let r_78 = run_stage2(
        vec![synth_meter_track(sr, 136.0, 7, 2, 9)],
        sr,
        AnalysisMode::Auto,
    );
    assert_eq!(r_78.regime, AnalysisRegime::Metered);
    assert!(
        (r_78.bpm - 136.0).abs() <= 2.5,
        "7/8 136 BPM wrong: {:.2}",
        r_78.bpm
    );
    assert_eq!(r_78.beats_per_bar, 7);
    assert_eq!(r_78.downbeat_offset, 2);

    let beat68 = 60.0 / 138.0;
    let tot68 = (beat68 * 6.0 * 10.0 * sr as f64).round() as usize;
    let mut sig68 = vec![0.0f32; tot68];
    for (i, s) in sig68.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let b_idx = (t / beat68).floor() as usize;
        let in_beat = t - b_idx as f64 * beat68;
        let bar = (b_idx / 6) % 2;
        let phase = b_idx % 6;
        let amp = if phase == 0 {
            0.65
        } else if phase == 3 {
            0.32
        } else {
            0.15
        };
        let kf = if phase == 0 { 55.0 } else { 110.0 };
        let kick = (2.0 * PI * (kf + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
            * (-in_beat * 32.0).exp()
            * amp;
        let ch = chords[bar];
        let pad = ((2.0 * PI * ch[0] * t).sin()
            + 0.7 * (2.0 * PI * ch[1] * t).sin()
            + 0.5 * (2.0 * PI * ch[2] * t).sin())
            * 0.14;
        *s = (kick + pad).clamp(-0.98, 0.98) as f32;
    }
    let r_68 = run_stage2(vec![sig68], sr, AnalysisMode::Auto);
    assert_eq!(r_68.regime, AnalysisRegime::Metered);
    assert_eq!(
        r_68.beats_per_bar,
        6,
        "6/8 with 2-bar alternating chords inflated to {}/8 (bpm={:.2}, m_conf={:.3}, beats={}, offset={})",
        r_68.beats_per_bar,
        r_68.bpm,
        r_68.meter_confidence,
        r_68.beat_times.len(),
        r_68.downbeat_offset
    );
}

#[test]
fn rhythm_slow_ballad_62bpm_is_metered_and_cosine_ambient_pad_is_beatless_in_auto() {
    let sr = 44_100u32;
    let r_ballad = run_stage2(
        vec![synth_slow_ballad(sr, 62.0, 24.0)],
        sr,
        AnalysisMode::Auto,
    );
    assert_eq!(
        r_ballad.regime,
        AnalysisRegime::Metered,
        "62 BPM slow ballad misrouted (bpm={:.2}, conf={:.3}, bpb={})",
        r_ballad.bpm,
        r_ballad.bpm_confidence,
        r_ballad.beats_per_bar
    );
    assert!((r_ballad.bpm - 62.0).abs() <= 2.0);
    assert_eq!(r_ballad.beats_per_bar, 4);

    for period_sec in [4.0f64, 5.3f64] {
        let n_amb = sr as usize * 18;
        let c0 = [174.61f64, 220.00, 261.63, 329.63];
        let c1 = [196.00f64, 246.94, 293.66, 392.00];
        let pad: Vec<f32> = (0..n_amb)
            .map(|i| {
                let t = i as f64 / sr as f64;
                let w1 = 0.5 - 0.5 * (2.0 * PI * t / period_sec).cos();
                let w0 = 1.0 - w1;
                let mut s0 = 0.0;
                let mut s1 = 0.0;
                for k in 0..4 {
                    s0 += (2.0 * PI * c0[k] * t).sin() * 0.10;
                    s1 += (2.0 * PI * c1[k] * t).sin() * 0.10;
                }
                (w0 * s0 + w1 * s1) as f32
            })
            .collect();
        let r_pad = run_stage2(vec![pad], sr, AnalysisMode::Auto);
        assert_eq!(
            r_pad.regime,
            AnalysisRegime::BeatlessContinuous,
            "Cosine ambient pad ({period_sec}s) misrouted in Auto (bpm={:.2}, conf={:.3})",
            r_pad.bpm,
            r_pad.bpm_confidence
        );
        assert!(r_pad.bpm_confidence < 0.26);
    }
}

#[test]
fn rhythm_phonk_trap_and_dnb_continuous_sweeps() {
    let sr = 44_100u32;
    for bpm in [72.0f64, 75.0, 80.0, 83.0, 85.0, 90.0] {
        let dur = (60.0 / bpm) * 24.0;
        let r = run_stage2(vec![synth_phonk_trap(sr, bpm, dur)], sr, AnalysisMode::Auto);
        assert_eq!(r.regime, AnalysisRegime::Metered);
        assert!(
            (r.bpm - bpm).abs() <= 2.0,
            "Phonk {bpm} BPM sweep failed: got {:.2}",
            r.bpm
        );
        assert_eq!(r.beats_per_bar, 4);
    }

    for bpm in [160.0f64, 164.0, 166.0, 170.0, 174.0, 178.0] {
        let mut lcg = TestLcg(0xBEEF_4321);
        let dnb = synth_twostep_dnb(sr, bpm, 16.0, true, 0.34, &mut lcg);
        let r = run_stage2(vec![dnb], sr, AnalysisMode::Auto);
        assert_eq!(r.regime, AnalysisRegime::Metered);
        assert!(
            (r.bpm - bpm).abs() <= 2.5,
            "DnB {bpm} BPM sweep failed: got {:.2}",
            r.bpm
        );
        assert_eq!(r.beats_per_bar, 4);
        assert_eq!(r.downbeat_offset, 0);
    }
}

#[test]
fn rhythm_meter_sweeps_2bar_uniform_compound_odd_and_192khz() {
    let sr = 44_100u32;
    let chords = [[220.0, 261.63, 329.63], [174.61, 220.0, 261.63]];

    for bpm in [105.0f64, 115.0, 125.0, 128.0, 132.0, 138.0] {
        let r = run_stage2(vec![synth_2bar_pop(sr, bpm)], sr, AnalysisMode::Auto);
        assert_eq!(r.regime, AnalysisRegime::Metered);
        assert_eq!(
            r.beats_per_bar, 4,
            "4/4 2-bar pop failed at {bpm} BPM: got {}",
            r.beats_per_bar
        );
    }

    let r_192 = run_stage2(
        vec![synth_2bar_pop(192_000, 120.0)],
        192_000,
        AnalysisMode::Auto,
    );
    assert_eq!(r_192.regime, AnalysisRegime::Metered);
    assert!((r_192.bpm - 120.0).abs() <= 2.0);
    assert_eq!(r_192.beats_per_bar, 4);

    let uniform_total = (14.0 * sr as f64).round() as usize;
    let uniform: Vec<f32> = (0..uniform_total)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let in_beat = t % 0.5;
            let kick = (2.0 * PI * (55.0 + 110.0 * (-in_beat * 48.0).exp()) * in_beat).sin()
                * (-in_beat * 28.0).exp()
                * 0.60;
            let pad = (2.0 * PI * 220.0 * t).sin() * 0.12;
            (kick + pad).clamp(-0.98, 0.98) as f32
        })
        .collect();
    let r_uni = run_stage2(vec![uniform], sr, AnalysisMode::Auto);
    assert_eq!(r_uni.regime, AnalysisRegime::Metered);
    assert_eq!(r_uni.beats_per_bar, 4);

    for bpm68 in [138.0f64, 165.0] {
        let beat68 = 60.0 / bpm68;
        let tot68 = (beat68 * 6.0 * 10.0 * sr as f64).round() as usize;
        let mut lcg = TestLcg(0x9988_7766);
        let mut hat_hp = 0.0f64;
        let mut prev_n = 0.0f64;
        let mut sig68 = vec![0.0f32; tot68];
        for (i, s) in sig68.iter_mut().enumerate() {
            let t = i as f64 / sr as f64;
            let b_idx = (t / beat68).floor() as usize;
            let in_beat = t - b_idx as f64 * beat68;
            let bar = (b_idx / 6) % 2;
            let phase = b_idx % 6;
            let kick = if phase == 0 {
                (2.0 * PI * (55.0 + 90.0 * (-in_beat * 50.0).exp()) * in_beat).sin()
                    * (-in_beat * 32.0).exp()
                    * 0.65
            } else {
                0.0
            };
            let snare = if phase == 3 {
                (lcg.next_f64() * 0.25 + (2.0 * PI * 195.0 * in_beat).sin() * 0.20)
                    * (-in_beat * 30.0).exp()
            } else {
                0.0
            };
            let n_raw = lcg.next_f64();
            hat_hp = 0.72 * (hat_hp + n_raw - prev_n);
            prev_n = n_raw;
            let hat = hat_hp * (-in_beat * 95.0).exp() * 0.14;
            let ch = chords[bar];
            let pad = ((2.0 * PI * ch[0] * t).sin() + 0.7 * (2.0 * PI * ch[1] * t).sin()) * 0.14;
            *s = (kick + snare + hat + pad).clamp(-0.98, 0.98) as f32;
        }
        let r_68 = run_stage2(vec![sig68], sr, AnalysisMode::Auto);
        assert_eq!(r_68.regime, AnalysisRegime::Metered);
        assert_eq!(
            r_68.beats_per_bar, 6,
            "6/8+snare+hats failed at {bpm68} BPM: got {}",
            r_68.beats_per_bar
        );
        assert_eq!(r_68.downbeat_offset, 0);
    }

    let r_11 = run_stage2(
        vec![synth_meter_track(sr, 154.0, 11, 3, 6)],
        sr,
        AnalysisMode::Auto,
    );
    assert_eq!(r_11.regime, AnalysisRegime::Metered);
    assert!(
        (r_11.bpm - 154.0).abs() <= 2.5,
        "11/8 154 BPM halved: got {:.2}",
        r_11.bpm
    );
    assert_eq!(r_11.beats_per_bar, 11);
    assert_eq!(r_11.downbeat_offset, 3);
}

#[test]
fn rhythm_slow_ballad_sweep_and_beatless_ambient_variants() {
    let sr = 44_100u32;
    for bpm in [52.0f64, 54.0, 56.0, 57.5, 59.0, 62.0, 66.0] {
        let dur = if bpm < 55.0 { 26.0 } else { 24.0 };
        let r = run_stage2(
            vec![synth_slow_ballad(sr, bpm, dur)],
            sr,
            AnalysisMode::Auto,
        );
        assert_eq!(
            r.regime,
            AnalysisRegime::Metered,
            "Slow ballad {bpm} BPM cliffed: conf={:.3}",
            r.bpm_confidence
        );
        assert!((r.bpm - bpm).abs() <= 2.0);
        assert_eq!(r_ballad_bpb(&r), 4);
    }

    let n_amb = sr as usize * 16;
    let drone: Vec<f32> = (0..n_amb)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let swell = 0.5 + 0.45 * (2.0 * PI * 0.15 * t).sin();
            ((2.0 * PI * 55.0 * t).sin() * 0.35 * swell) as f32
        })
        .collect();
    let r_drone = run_stage2(vec![drone], sr, AnalysisMode::Auto);
    assert_eq!(r_drone.regime, AnalysisRegime::BeatlessContinuous);
    assert!(r_drone.bpm_confidence < 0.26);

    let mut lcg = TestLcg(0x1234_5678);
    let mut lp = 0.0f64;
    let ocean: Vec<f32> = (0..n_amb)
        .map(|i| {
            let t = i as f64 / sr as f64;
            lp = 0.96 * lp + 0.04 * lcg.next_f64();
            let swell = 0.45 + 0.40 * (2.0 * PI * 0.12 * t).sin();
            (lp * swell * 0.5) as f32
        })
        .collect();
    let r_ocean = run_stage2(vec![ocean], sr, AnalysisMode::Auto);
    assert_eq!(r_ocean.regime, AnalysisRegime::BeatlessContinuous);
    assert!(r_ocean.bpm_confidence < 0.26);
}

fn r_ballad_bpb(r: &RhythmAnalysis) -> u32 {
    r.beats_per_bar
}
