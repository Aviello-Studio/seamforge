use std::f64::consts::PI;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::dsp::features::{NUM_BANDS, NUM_CONTRAST, NUM_MELS, NUM_MFCC};

fn make_frame(chroma: [f32; 12], rms_db: f32, flatness: f32) -> FrameFeatures {
    FrameFeatures {
        bands4: [0.0; 4],
        cens_chroma: chroma,
        mel_log: [0.0; NUM_MELS],
        mfcc: [0.0; NUM_MFCC],
        delta_mfcc: [0.0; NUM_MFCC],
        delta_mfcc_norm: 0.0,
        contrast: [0.0; NUM_CONTRAST],
        svad: 0.0,
        consonant_mask: 0.0,
        vocal_cut_mask: 0.0,
        hnr_pitch: 0.0,
        log_bands: [0.0; NUM_BANDS],
        rms_db,
        sub_bass_db: rms_db,
        centroid: 1000.0,
        flatness,
    }
}

fn chord_chroma(root: usize, intervals: &[usize], weight: f32) -> [f32; 12] {
    let mut c = [0.0f32; 12];
    for &iv in intervals {
        c[(root + iv) % 12] += weight;
    }
    c
}

#[test]
fn exact_camelot_wheel_mapping() {
    let expected = [
        (0, KeyMode::Major, "8B"),
        (9, KeyMode::Minor, "8A"),
        (7, KeyMode::Major, "9B"),
        (4, KeyMode::Minor, "9A"),
        (2, KeyMode::Major, "10B"),
        (11, KeyMode::Minor, "10A"),
        (9, KeyMode::Major, "11B"),
        (6, KeyMode::Minor, "11A"),
        (4, KeyMode::Major, "12B"),
        (1, KeyMode::Minor, "12A"),
        (11, KeyMode::Major, "1B"),
        (8, KeyMode::Minor, "1A"),
        (6, KeyMode::Major, "2B"),
        (3, KeyMode::Minor, "2A"),
        (1, KeyMode::Major, "3B"),
        (10, KeyMode::Minor, "3A"),
        (8, KeyMode::Major, "4B"),
        (5, KeyMode::Minor, "4A"),
        (3, KeyMode::Major, "5B"),
        (0, KeyMode::Minor, "5A"),
        (10, KeyMode::Major, "6B"),
        (7, KeyMode::Minor, "6A"),
        (5, KeyMode::Major, "7B"),
        (2, KeyMode::Minor, "7A"),
    ];
    for (tonic, mode, code) in expected {
        let key = MusicalKey::new(tonic, mode, 0.9);
        assert_eq!(
            key.camelot, code,
            "mismatch for tonic={tonic}, mode={mode:?}"
        );
    }
}

#[test]
fn detects_all_24_major_and_minor_keys_from_triads_and_progressions() {
    for tonic in 0..12u8 {
        let mut maj_frames = Vec::new();
        let maj_chords = [
            chord_chroma(tonic as usize, &[0, 4, 7], 1.0),
            chord_chroma((tonic as usize + 5) % 12, &[0, 4, 7], 0.8),
            chord_chroma((tonic as usize + 7) % 12, &[0, 4, 7], 0.8),
            chord_chroma(tonic as usize, &[0, 4, 7], 1.0),
        ];
        for ch in maj_chords {
            for _ in 0..4 {
                maj_frames.push(make_frame(ch, -12.0, 0.1));
            }
        }
        maj_frames.push(make_frame([1.0; 12], -70.0, 0.9));

        let detected_maj = estimate_key_from_frames(&maj_frames);
        assert_eq!(detected_maj.tonic, tonic);
        assert_eq!(detected_maj.mode, KeyMode::Major);
        assert!(detected_maj.confidence > 0.35);

        let triad_maj = estimate_key_from_chroma(&chord_chroma(tonic as usize, &[0, 4, 7], 1.0));
        assert_eq!(triad_maj.tonic, tonic);
        assert_eq!(triad_maj.mode, KeyMode::Major);

        let mut min_frames = Vec::new();
        let min_chords = [
            chord_chroma(tonic as usize, &[0, 3, 7], 1.0),
            chord_chroma((tonic as usize + 5) % 12, &[0, 3, 7], 0.8),
            chord_chroma((tonic as usize + 7) % 12, &[0, 3, 7], 0.8),
            chord_chroma(tonic as usize, &[0, 3, 7], 1.0),
        ];
        for ch in min_chords {
            for _ in 0..4 {
                min_frames.push(make_frame(ch, -12.0, 0.1));
            }
        }
        let detected_min = estimate_key_from_frames(&min_frames);
        assert_eq!(detected_min.tonic, tonic);
        assert_eq!(detected_min.mode, KeyMode::Minor);
        assert!(detected_min.confidence > 0.35);

        let triad_min = estimate_key_from_chroma(&chord_chroma(tonic as usize, &[0, 3, 7], 1.0));
        assert_eq!(triad_min.tonic, tonic);
        assert_eq!(triad_min.mode, KeyMode::Minor);
    }
}

#[test]
fn detects_key_end_to_end_from_synthetic_audio() -> Result<(), AppError> {
    let sr = 44_100u32;
    let len = sr as usize * 2;
    // Synthesize an A minor triad (A3=220, C4=261.63, E4=329.63) with warm harmonics.
    let freqs = [220.0f64, 261.6256, 329.6276, 440.0];
    let ch: Vec<f32> = (0..len)
        .map(|i| {
            let t = i as f64 / sr as f64;
            let sum: f64 = freqs.iter().map(|&f| (2.0 * PI * f * t).sin()).sum();
            (0.18 * sum) as f32
        })
        .collect();
    let cancel = AtomicBool::new(false);
    let key = estimate_key_from_audio(&[ch.clone(), ch], sr, &cancel)?;
    assert_eq!(key.tonic, 9);
    assert_eq!(key.mode, KeyMode::Minor);
    assert_eq!(key.camelot, "8A");
    assert_eq!(key.label, "A minor");
    Ok(())
}

#[test]
fn silence_returns_zero_confidence_fallback() {
    let silent = vec![make_frame([0.0; 12], -80.0, 0.5); 8];
    let k = estimate_key_from_frames(&silent);
    assert_eq!(k.confidence, 0.0);
    assert_eq!(k.camelot, "8B");

    // Unnormalized u8 tonic values (e.g. 255) never overflow.
    assert_eq!(
        camelot_number(255, KeyMode::Minor),
        camelot_number(3, KeyMode::Minor)
    );
    let raw_key = MusicalKey {
        tonic: 255,
        mode: KeyMode::Minor,
        label: String::new(),
        camelot: String::new(),
        confidence: 1.0,
    };
    let c_maj = MusicalKey::new(0, KeyMode::Major, 1.0);
    assert_eq!(
        optimal_semitone_shift(&c_maj, &raw_key, true),
        optimal_semitone_shift(&c_maj, &MusicalKey::new(3, KeyMode::Minor, 1.0), true)
    );
}

#[test]
fn camelot_distance_matches_wheel_geometry() {
    let c_maj = MusicalKey::new(0, KeyMode::Major, 0.9);
    let a_min = MusicalKey::new(9, KeyMode::Minor, 0.9);
    let g_maj = MusicalKey::new(7, KeyMode::Major, 0.9);
    let f_maj = MusicalKey::new(5, KeyMode::Major, 0.9);
    let d_maj = MusicalKey::new(2, KeyMode::Major, 0.9);
    let e_min = MusicalKey::new(4, KeyMode::Minor, 0.9);
    let fs_maj = MusicalKey::new(6, KeyMode::Major, 0.9);

    assert_eq!(camelot_distance(&c_maj, &c_maj), 0);
    assert_eq!(camelot_distance(&c_maj, &a_min), 1);
    assert_eq!(camelot_distance(&c_maj, &g_maj), 1);
    assert_eq!(camelot_distance(&c_maj, &f_maj), 1);
    assert_eq!(camelot_distance(&c_maj, &d_maj), 2);
    assert_eq!(camelot_distance(&c_maj, &e_min), 2);
    assert_eq!(camelot_distance(&c_maj, &fs_maj), 6);
}

#[test]
fn optimal_semitone_shift_is_minimal_and_symmetric() {
    let c_maj = MusicalKey::new(0, KeyMode::Major, 0.9);
    let a_min = MusicalKey::new(9, KeyMode::Minor, 0.9);
    assert_eq!(optimal_semitone_shift(&c_maj, &a_min, true), 0);
    assert_eq!(optimal_semitone_shift(&a_min, &c_maj, true), 0);
    assert_eq!(optimal_semitone_shift(&c_maj, &a_min, false), -3);
    assert_eq!(optimal_semitone_shift(&a_min, &c_maj, false), 3);

    for allow_rel in [false, true] {
        for t1 in 0..12u8 {
            for m1 in [KeyMode::Major, KeyMode::Minor] {
                let k1 = MusicalKey::new(t1, m1, 0.8);
                for t2 in 0..12u8 {
                    for m2 in [KeyMode::Major, KeyMode::Minor] {
                        let k2 = MusicalKey::new(t2, m2, 0.8);
                        let s12 = optimal_semitone_shift(&k1, &k2, allow_rel);
                        let s21 = optimal_semitone_shift(&k2, &k1, allow_rel);
                        assert!((-5..=6).contains(&s12));
                        assert!((-5..=6).contains(&s21));
                        if s12 == 6 {
                            assert_eq!(s21, 6);
                        } else {
                            assert_eq!(s12, -s21);
                        }
                    }
                }
            }
        }
    }
}
