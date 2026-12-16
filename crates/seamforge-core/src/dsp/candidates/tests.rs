use super::metered::*;
use super::nms::*;
use super::similarity::*;
use super::*;
use crate::dsp::features::NUM_MELS;
use crate::dsp::features::{NUM_BANDS, NUM_CONTRAST, chroma_cosine};
use crate::dsp::rhythm::BeatFeature;

fn dummy_candidate(start_sec: f64, end_sec: f64, musical_score: f64) -> RawCandidate {
    RawCandidate {
        start_sec,
        end_sec,
        start_beat: None,
        end_beat: None,
        regime: AnalysisRegime::Metered,
        musical_score,
        harmony: musical_score,
        timbre: musical_score,
        recurrence: musical_score,
        rhythm: musical_score,
        seam_penalty: 0.0,
        mid_vocal_cut: 0.0,
        vocal_hook_match: 0.0,
        duration_sec: end_sec - start_sec,
        is_percussive: true,
    }
}

fn make_frame(pitch_class: usize, mfcc_seed: f32, hnr_pitch: f32, rms_db: f32) -> FrameFeatures {
    let mut cens_chroma = [0.0f32; 12];
    cens_chroma[pitch_class % 12] = 1.0;
    let mfcc = std::array::from_fn(|i| mfcc_seed + i as f32 * 0.4);
    let delta_mfcc = std::array::from_fn(|i| mfcc_seed * 0.2 - i as f32 * 0.05);
    FrameFeatures {
        bands4: [-18.0; 4],
        cens_chroma,
        mel_log: [-4.0; NUM_MELS],
        mfcc,
        delta_mfcc,
        delta_mfcc_norm: 0.25,
        contrast: [1.5; NUM_CONTRAST],
        svad: 0.0,
        consonant_mask: 0.0,
        vocal_cut_mask: 0.0,
        hnr_pitch,
        log_bands: [0.8; NUM_BANDS],
        rms_db,
        sub_bass_db: rms_db - 6.0,
        centroid: 1200.0,
        flatness: 0.08,
    }
}

fn make_beat(beat_frame: usize, pitch_class: usize, timbral_seed: f32) -> BeatFeature {
    let mut chroma = [0.0f32; 12];
    chroma[pitch_class % 12] = 1.0;
    BeatFeature {
        beat_frame,
        chroma,
        log_bands: std::array::from_fn(|i| 0.5 + timbral_seed + i as f32 * 0.03),
        mfcc: std::array::from_fn(|i| timbral_seed * 2.0 + i as f32 * 0.2),
        delta_mfcc: std::array::from_fn(|i| timbral_seed * 0.3 - i as f32 * 0.02),
        contrast: [1.4 + timbral_seed; NUM_CONTRAST],
        rms_db: -14.0,
        sub_bass_db: -18.0,
        centroid: 1100.0 + timbral_seed * 150.0,
        flatness: 0.06,
        onset: 0.45,
        vocal_level: 0.0,
        vocal_at_boundary: 0.0,
        vocal_prev_tail: 0.0,
        consonant_at_boundary: 0.0,
    }
}

fn make_extracted(frames: Vec<FrameFeatures>, fps: f64) -> ExtractedFeatures {
    let n = frames.len();
    ExtractedFeatures {
        frames,
        odf_mel_raw: vec![0.0; n],
        odf_complex_raw: vec![0.0; n],
        odf_low_raw: vec![0.0; n],
        odf_infogain_raw: vec![0.0; n],
        frame_size_main: 2048,
        frame_size_long: 4096,
        hop_size: 512,
        frames_per_sec: fps,
        tuning_cents: 0.0,
    }
}

#[test]
fn cross_bucket_nms_preserves_global_winners_near_12s_28s_65s_and_short_boundaries() {
    // Long track (> 60s): weaker candidates just below 12.0s, 28.0s, and 65.0s must never
    // NMS-suppress higher-scoring global winners just above each boundary.
    let mut long_cands = vec![
        dummy_candidate(10.30, 21.90, 0.72), // 11.60s (0..12 bucket), within 1.0s NMS of 12.20s winner
        dummy_candidate(10.00, 22.20, 0.98), // 12.20s (12..28 bucket), global #1
        dummy_candidate(20.25, 47.95, 0.70), // 27.70s (12..28 bucket), within 1.0s NMS of 28.30s winner
        dummy_candidate(20.00, 48.30, 0.96), // 28.30s (28..65 bucket), global #2
        dummy_candidate(5.30, 69.90, 0.68), // 64.60s (28..65 bucket), within 1.0s NMS of 65.20s winner
        dummy_candidate(5.00, 70.20, 0.95), // 65.20s (65..inf bucket), global #3
    ];
    // Add well-separated filler across all buckets so quotas are exercised rather than trivial fallback.
    for k in 0..80usize {
        let start = 2.0 + k as f64 * 1.5;
        let dur = match k % 4 {
            0 => 8.0,
            1 => 18.0,
            2 => 36.0,
            _ => 72.0,
        };
        long_cands.push(dummy_candidate(start, start + dur, 0.50 - k as f64 * 0.002));
    }

    for pooled in [
        stratified_pool(long_cands.clone(), 160.0, 40),
        stratified_pool_with_nms(long_cands, 160.0, 40, 0.30),
    ] {
        for &(exp_s, exp_e) in &[(10.00, 22.20), (20.00, 48.30), (5.00, 70.20)] {
            assert!(
                    pooled
                        .iter()
                        .any(|c| (c.start_sec - exp_s).abs() < 1e-9
                            && (c.end_sec - exp_e).abs() < 1e-9),
                    "long-track pool dropped cross-bucket global winner ({exp_s}, {exp_e})"
                );
        }
        for &(sup_s, sup_e) in &[(10.30, 21.90), (20.25, 47.95), (5.30, 69.90)] {
            assert!(
                    !pooled
                        .iter()
                        .any(|c| (c.start_sec - sup_s).abs() < 1e-9
                            && (c.end_sec - sup_e).abs() < 1e-9),
                    "weaker cross-bucket NMS neighbor ({sup_s}, {sup_e}) should have been suppressed"
                );
        }
    }

    // <= 60s beatless pool (`stratified_pool_with_nms`): boundaries at 0.18, 0.42, 0.68 of duration.
    // On a 41.2s track, 0.68 * 41.2 = 28.016s; on a 28.6s track, 0.42 * 28.6 = 12.012s.
    let short_beatless = vec![
        dummy_candidate(4.08, 16.20, 0.74), // 12.12s (>= 0.42 * 28.6, longer bucket visited before 0.18..0.42)
        dummy_candidate(4.00, 15.95, 0.97), // 11.95s (< 0.42 * 28.6, global winner within 0.30s NMS)
        dummy_candidate(2.05, 21.65, 0.73), // 19.60s (>= 0.68 * 28.6)
        dummy_candidate(2.00, 21.40, 0.95), // 19.40s (< 0.68 * 28.6, global #2 within 0.30s NMS)
    ];
    let pooled_beatless = stratified_pool_with_nms(short_beatless, 28.6, 32, 0.30);
    assert!(
        pooled_beatless
            .iter()
            .any(|c| (c.start_sec - 4.00).abs() < 1e-9 && (c.end_sec - 15.95).abs() < 1e-9),
        "short beatless pool lost 12s-boundary global winner"
    );
    assert!(
        pooled_beatless
            .iter()
            .any(|c| (c.start_sec - 2.00).abs() < 1e-9 && (c.end_sec - 21.40).abs() < 1e-9),
        "short beatless pool lost 0.68-boundary global winner"
    );

    // <= 60s metered pool (`stratified_pool`): global winners near 12.0s (0.20 * 60s) and 27.0s (0.45 * 60s)
    // must survive stratification across 60.0s boundary tracks.
    let mut short_metered = vec![
        dummy_candidate(5.00, 16.90, 0.99), // 11.90s (< 0.20 * 60.0, outside top 3 fractional buckets)
        dummy_candidate(5.00, 17.20, 0.75), // 12.20s (>= 0.20 * 60.0)
        dummy_candidate(8.00, 34.90, 0.97), // 26.90s (< 0.45 * 60.0)
        dummy_candidate(8.00, 35.20, 0.74), // 27.20s (>= 0.45 * 60.0)
    ];
    for k in 0..40usize {
        let start = 1.0 + k as f64 * 0.5;
        short_metered.push(dummy_candidate(
            start,
            start + 44.0,
            0.60 - k as f64 * 0.005,
        ));
    }
    let pooled_metered = stratified_pool(short_metered, 60.0, 32);
    assert!(
        pooled_metered
            .iter()
            .any(|c| (c.start_sec - 5.00).abs() < 1e-9 && (c.end_sec - 16.90).abs() < 1e-9),
        "<=60s metered pool dropped sub-0.20 global winner near 12s"
    );
    assert!(
        pooled_metered
            .iter()
            .any(|c| (c.start_sec - 8.00).abs() < 1e-9 && (c.end_sec - 34.90).abs() < 1e-9),
        "<=60s metered pool dropped 26.9s global winner near 27s/28s"
    );
}

#[test]
fn sparse_beat_step_guard_preserves_odd_meters_5_and_7_and_disables_in_rubato() {
    // Below or at 650 beats, guard never skips any beat span.
    for len_beats in 2..=25 {
        assert!(!should_skip_sparse_beat_step(
            650,
            len_beats,
            5,
            AnalysisRegime::Metered
        ));
    }

    // Above 650 beats in Metered 5/4: odd bar multiples (5, 15, 25) and even spans survive;
    // non-bar odd spans (3, 7, 9, 11, 13) are skipped.
    for keep in [4usize, 5, 6, 8, 10, 12, 15, 20, 25] {
        assert!(
            !should_skip_sparse_beat_step(660, keep, 5, AnalysisRegime::Metered),
            "5/4 sparse guard wrongly skipped len_beats={keep}"
        );
    }
    for skip in [3usize, 7, 9, 11, 13, 17] {
        assert!(
            should_skip_sparse_beat_step(660, skip, 5, AnalysisRegime::Metered),
            "5/4 sparse guard failed to skip non-bar odd len_beats={skip}"
        );
    }

    // Above 650 beats in Metered 7/8: odd bar multiples (7, 21, 35) and even spans survive;
    // non-bar odd spans (3, 5, 9, 11, 13, 15) are skipped.
    for keep in [6usize, 7, 8, 14, 16, 21, 28, 35] {
        assert!(
            !should_skip_sparse_beat_step(660, keep, 7, AnalysisRegime::Metered),
            "7/8 sparse guard wrongly skipped len_beats={keep}"
        );
    }
    for skip in [3usize, 5, 9, 11, 13, 15] {
        assert!(
            should_skip_sparse_beat_step(660, skip, 7, AnalysisRegime::Metered),
            "7/8 sparse guard failed to skip non-bar odd len_beats={skip}"
        );
    }

    // In ElasticRubato, sparse step guard is disabled even when n > 650.
    for len_beats in [3usize, 5, 7, 9, 11, 13] {
        assert!(
            !should_skip_sparse_beat_step(660, len_beats, 4, AnalysisRegime::ElasticRubato),
            "ElasticRubato must not skip odd beat span {len_beats}"
        );
        assert!(
            !should_skip_sparse_beat_step(660, len_beats, 5, AnalysisRegime::ElasticRubato),
            "ElasticRubato 5/4 must not skip odd beat span {len_beats}"
        );
    }
}

#[test]
fn vocal_hook_exception_verifies_match_and_grants_score_rebate() {
    let fps = 50.0;
    let n_frames = 300;
    let mut frames: Vec<FrameFeatures> = (0..n_frames)
        .map(|i| make_frame(i % 12, (i % 7) as f32 * 0.3, 0.25, -16.0))
        .collect();

    // Plant an identical 2-second vocal hook centered around frames 60 and 180,
    // and a contrasting verse around frame 240.
    let hook_s = 60usize;
    let hook_e = 180usize;
    let verse_e = 240usize;
    for offset in -45isize..=45 {
        let pattern_pc = ((offset + 48) as usize / 8) % 12;
        let pattern_seed = 1.5 + (offset as f32 * 0.04).sin();
        let pattern_hnr = 0.82;
        let pattern_rms = -11.5;
        let hook_frame = make_frame(pattern_pc, pattern_seed, pattern_hnr, pattern_rms);
        frames[(hook_s as isize + offset) as usize] = hook_frame.clone();
        frames[(hook_e as isize + offset) as usize] = hook_frame;

        let contrast_frame = make_frame((pattern_pc + 6) % 12, -pattern_seed * 2.5, 0.30, -24.0);
        frames[(verse_e as isize + offset) as usize] = contrast_frame;
    }

    let match_same = verify_vocal_hook_match(&frames, hook_s, hook_e, fps);
    let match_diff = verify_vocal_hook_match(&frames, hook_s, verse_e, fps);
    assert!(
        match_same >= 0.99,
        "identical vocal hook neighborhood should score ~1.0, got {match_same}"
    );
    assert!(
        match_diff < 0.65,
        "contrasting verse neighborhood should score well below 0.90, got {match_diff}"
    );
    assert_eq!(verify_vocal_hook_match(&[], 0, 0, fps), 0.0);
    assert_eq!(verify_vocal_hook_match(&frames, n_frames, 0, fps), 0.0);

    let mut hook_cand = RawCandidate {
        musical_score: 0.72,
        mid_vocal_cut: 0.60,
        ..dummy_candidate(1.2, 3.6, 0.72)
    };
    apply_vocal_hook_rebate(&mut hook_cand, &frames, hook_s, hook_e, fps, 0.05);
    assert!(hook_cand.vocal_hook_match >= 0.99);
    let expected_rebate =
        0.05 * 0.60 * ((hook_cand.vocal_hook_match - 0.90) / 0.10).clamp(0.0, 1.0);
    assert!(
        (hook_cand.musical_score - (0.72 + expected_rebate)).abs() < 1e-9,
        "expected vocal hook score rebate {:.4}, got {:.4}",
        0.72 + expected_rebate,
        hook_cand.musical_score
    );

    let mut verse_cand = RawCandidate {
        musical_score: 0.72,
        mid_vocal_cut: 0.60,
        ..dummy_candidate(1.2, 4.8, 0.72)
    };
    apply_vocal_hook_rebate(&mut verse_cand, &frames, hook_s, verse_e, fps, 0.05);
    assert!(verse_cand.vocal_hook_match < 0.90);
    assert!(
        (verse_cand.musical_score - 0.72).abs() < 1e-12,
        "non-matching vocal cut must not receive hook rebate"
    );
}

#[test]
fn clean_vocal_breath_entry_shifts_seam_blending_to_post_boundary() {
    let mut beats: Vec<BeatFeature> = (0..16).map(|i| make_beat(i * 20, 0, 0.1)).collect();

    // Beat 4 and beat 12: quiet pre-boundary tail + quiet boundary + strong vocal phrase pickup.
    for &idx in &[4usize, 12] {
        beats[idx].vocal_prev_tail = 0.04;
        beats[idx].vocal_at_boundary = 0.06;
        beats[idx].vocal_level = 0.10;
        beats[idx + 1].vocal_level = 0.55;
    }
    assert!(is_clean_phrase_entry(&beats, 4));
    assert!(is_clean_phrase_entry(&beats, 12));

    // Sustained vocal across boundary or flat instrumental beat must not qualify as clean breath entry.
    let mut sustained = beats.clone();
    sustained[4].vocal_prev_tail = 0.25;
    assert!(!is_clean_phrase_entry(&sustained, 4));
    assert!(!is_clean_phrase_entry(&beats, 2));

    // Make pre-seam beats (3 vs 11) clash in harmony/timbre/energy while post-seam beats (4,5 vs 12,13) match.
    beats[3] = make_beat(60, 1, -0.8);
    beats[3].rms_db = -24.0;
    beats[11] = make_beat(220, 7, 1.4);
    beats[11].rms_db = -9.0;

    let beat_times: Vec<f64> = (0..16).map(|i| i as f64 * 0.5).collect();
    let recurrence = build_recurrence_matrix(&beats);
    let active_prefix: Vec<u32> = (0..=16).map(|i| i as u32).collect();
    let cfg = CandidateSearchCfg {
        mode: AnalysisMode::Vocal,
        regime: AnalysisRegime::Metered,
        duration: 8.0,
        min_dur: 2.0,
        ref_rms_db: -12.0,
        track_is_silent: false,
        is_percussive: true,
    };
    let ctx_breath = MeteredEvalCtx {
        beats: &beats,
        beat_times: &beat_times,
        recurrence: &recurrence,
        active_prefix: &active_prefix,
        cfg: &cfg,
        bpb: 4,
        path_span: 6,
        quiet_threshold: -38.0,
        med_ibi: 0.5,
        sustained_legato: false,
    };
    let cand_breath = ctx_breath.evaluate_pair(4, 12, false, true);

    // Compare against identical acoustics without vocal pickup after the boundary (no breath-entry shift).
    let mut no_entry_beats = beats.clone();
    for &idx in &[4usize, 5, 12, 13] {
        no_entry_beats[idx].vocal_level = 0.04;
    }
    let rec_no_entry = build_recurrence_matrix(&no_entry_beats);
    let ctx_plain = MeteredEvalCtx {
        beats: &no_entry_beats,
        recurrence: &rec_no_entry,
        ..ctx_breath
    };
    let cand_plain = ctx_plain.evaluate_pair(4, 12, false, true);

    assert!(
        cand_breath.harmony > cand_plain.harmony && cand_breath.timbre > cand_plain.timbre,
        "clean breath entry should weight matching post-boundary context higher: breath=({:.3}, {:.3}) vs plain=({:.3}, {:.3})",
        cand_breath.harmony,
        cand_breath.timbre,
        cand_plain.harmony,
        cand_plain.timbre
    );
    assert!(
        cand_breath.musical_score > cand_plain.musical_score,
        "clean breath entry should improve musical_score when pre-seam tails diverge: {:.4} vs {:.4}",
        cand_breath.musical_score,
        cand_plain.musical_score
    );
}

#[test]
fn tempo_and_phrase_drift_penalties_are_monotonic_in_metered_and_zero_in_rubato() {
    let n_beats = 28usize;
    let base_ibi = 0.5f64;
    let beats: Vec<BeatFeature> = (0..n_beats)
        .map(|i| make_beat(i * 20, i % 4, 0.1))
        .collect();

    let build_drifted_times = |accel: f64| -> Vec<f64> {
        let mut times = Vec::with_capacity(n_beats);
        let mut t = 0.0f64;
        for k in 0..n_beats {
            times.push(t);
            let frac = k as f64 / n_beats as f64;
            t += base_ibi * (1.0 + accel * frac);
        }
        times
    };

    // 4-bar span (s=2..e=18, len=16, four_bar_mult=true): drift penalty increases monotonically in Metered.
    let mut prev_pen = -1.0f64;
    for accel in [0.0, 0.02, 0.05, 0.10] {
        let times = build_drifted_times(accel);
        let med = median_beat_interval(&times);
        let pen_metered =
            compute_metered_drift_penalty(&beats, &times, 2, 18, med, 4, AnalysisRegime::Metered);
        let pen_rubato = compute_metered_drift_penalty(
            &beats,
            &times,
            2,
            18,
            med,
            4,
            AnalysisRegime::ElasticRubato,
        );
        assert_eq!(pen_rubato, 0.0, "ElasticRubato drift penalty must be 0.0");
        if accel == 0.0 {
            assert!(
                pen_metered.abs() < 1e-12,
                "uniform grid must have 0 drift penalty"
            );
        } else {
            assert!(
                pen_metered > prev_pen,
                "Metered drift penalty not monotonic at accel={accel}: {pen_metered} <= {prev_pen}"
            );
        }
        prev_pen = pen_metered;
    }

    // 5-bar non-4-bar-multiple span (s=2..e=22, bar_count=5) under tempo drift incurs extra phrase_drift_pen
    // compared to 4-bar span (s=2..e=18, bar_count=4) and stays 0.0 in ElasticRubato.
    let drifted_times = build_drifted_times(0.12);
    let med_drifted = median_beat_interval(&drifted_times);
    let pen_4bar = compute_metered_drift_penalty(
        &beats,
        &drifted_times,
        2,
        18,
        med_drifted,
        4,
        AnalysisRegime::Metered,
    );
    let pen_5bar = compute_metered_drift_penalty(
        &beats,
        &drifted_times,
        2,
        22,
        med_drifted,
        4,
        AnalysisRegime::Metered,
    );
    assert!(
        pen_5bar >= pen_4bar + 0.12,
        "5-bar drifting loop should incur phrase_drift_pen over 4-bar loop: 5bar={pen_5bar:.4}, 4bar={pen_4bar:.4}"
    );
    assert_eq!(
        compute_metered_drift_penalty(
            &beats,
            &drifted_times,
            2,
            22,
            med_drifted,
            4,
            AnalysisRegime::ElasticRubato
        ),
        0.0
    );

    // End-to-end metered collection confirms higher drift lowers musical_score in Metered.
    let feat = make_extracted(vec![make_frame(0, 0.1, 0.2, -14.0); n_beats * 20], 40.0);
    let rec = build_recurrence_matrix(&beats);
    let cfg = CandidateSearchCfg {
        mode: AnalysisMode::Rhythmic,
        regime: AnalysisRegime::Metered,
        duration: 14.0,
        min_dur: 2.0,
        ref_rms_db: -14.0,
        track_is_silent: false,
        is_percussive: true,
    };
    let steady_rhythm = RhythmAnalysis {
        bpm: 120.0,
        bpm_confidence: 0.9,
        beats_per_bar: 4,
        downbeat_offset: 0,
        meter_confidence: 0.9,
        regime: AnalysisRegime::Metered,
        beat_times: build_drifted_times(0.0),
        onset_flux: vec![0.3; n_beats * 20],
        beat_features: beats.clone(),
    };
    let steady_cands = collect_metered_candidates(&feat, &steady_rhythm, &rec, &cfg);
    let drifted_rhythm = RhythmAnalysis {
        beat_times: drifted_times,
        ..steady_rhythm
    };
    let drifted_cands = collect_metered_candidates(&feat, &drifted_rhythm, &rec, &cfg);
    let steady_5bar = steady_cands
        .iter()
        .find(|c| c.start_beat == Some(0) && c.end_beat == Some(20))
        .expect("steady 5-bar candidate");
    let drifted_5bar = drifted_cands
        .iter()
        .find(|c| c.start_beat == Some(0) && c.end_beat == Some(20))
        .expect("drifted 5-bar candidate");
    assert!(steady_5bar.musical_score > drifted_5bar.musical_score + 0.10);
}

#[test]
fn similarity_kernels_satisfy_bounds_symmetry_identity_and_mfcc0_invariance() {
    let a_beat = make_beat(0, 2, -0.6);
    let mut b_beat = make_beat(40, 9, 1.7);
    b_beat.rms_db = -32.0;
    b_beat.sub_bass_db = -45.0;
    b_beat.flatness = 0.65;

    let check_kernel = |name: &str, sim_aa: f64, sim_bb: f64, sim_ab: f64, sim_ba: f64| {
        for (tag, v) in [
            ("aa", sim_aa),
            ("bb", sim_bb),
            ("ab", sim_ab),
            ("ba", sim_ba),
        ] {
            assert!(
                v.is_finite() && (0.0..=1.0).contains(&v),
                "{name} ({tag}) out of [0, 1]: {v}"
            );
        }
        assert!(
            (sim_aa - 1.0).abs() < 1e-12,
            "{name} identity failed: {sim_aa}"
        );
        assert!(
            (sim_bb - 1.0).abs() < 1e-12,
            "{name} identity failed: {sim_bb}"
        );
        assert!(
            (sim_ab - sim_ba).abs() < 1e-12,
            "{name} symmetry failed: {sim_ab} vs {sim_ba}"
        );
        assert!(sim_ab < 1.0, "{name} distinct inputs should score < 1.0");
    };

    check_kernel(
        "mfcc_similarity",
        mfcc_similarity(&a_beat.mfcc, &a_beat.mfcc),
        mfcc_similarity(&b_beat.mfcc, &b_beat.mfcc),
        mfcc_similarity(&a_beat.mfcc, &b_beat.mfcc),
        mfcc_similarity(&b_beat.mfcc, &a_beat.mfcc),
    );
    check_kernel(
        "delta_mfcc_similarity",
        delta_mfcc_similarity(&a_beat.delta_mfcc, &a_beat.delta_mfcc),
        delta_mfcc_similarity(&b_beat.delta_mfcc, &b_beat.delta_mfcc),
        delta_mfcc_similarity(&a_beat.delta_mfcc, &b_beat.delta_mfcc),
        delta_mfcc_similarity(&b_beat.delta_mfcc, &a_beat.delta_mfcc),
    );
    check_kernel(
        "contrast_similarity",
        contrast_similarity(&a_beat.contrast, &a_beat.contrast),
        contrast_similarity(&b_beat.contrast, &b_beat.contrast),
        contrast_similarity(&a_beat.contrast, &b_beat.contrast),
        contrast_similarity(&b_beat.contrast, &a_beat.contrast),
    );
    check_kernel(
        "log_band_similarity",
        log_band_similarity(&a_beat.log_bands, &a_beat.log_bands),
        log_band_similarity(&b_beat.log_bands, &b_beat.log_bands),
        log_band_similarity(&a_beat.log_bands, &b_beat.log_bands),
        log_band_similarity(&b_beat.log_bands, &a_beat.log_bands),
    );
    check_kernel(
        "timbre_similarity",
        timbre_similarity(&a_beat, &a_beat),
        timbre_similarity(&b_beat, &b_beat),
        timbre_similarity(&a_beat, &b_beat),
        timbre_similarity(&b_beat, &a_beat),
    );
    check_kernel(
        "energy_similarity",
        energy_similarity(a_beat.rms_db, a_beat.rms_db),
        energy_similarity(b_beat.rms_db, b_beat.rms_db),
        energy_similarity(a_beat.rms_db, b_beat.rms_db),
        energy_similarity(b_beat.rms_db, a_beat.rms_db),
    );
    check_kernel(
        "sub_bass_similarity",
        sub_bass_similarity(a_beat.sub_bass_db, a_beat.sub_bass_db),
        sub_bass_similarity(b_beat.sub_bass_db, b_beat.sub_bass_db),
        sub_bass_similarity(a_beat.sub_bass_db, b_beat.sub_bass_db),
        sub_bass_similarity(b_beat.sub_bass_db, a_beat.sub_bass_db),
    );
    check_kernel(
        "chroma_cosine",
        chroma_cosine(&a_beat.chroma, &a_beat.chroma),
        chroma_cosine(&b_beat.chroma, &b_beat.chroma),
        chroma_cosine(&a_beat.chroma, &b_beat.chroma),
        chroma_cosine(&b_beat.chroma, &a_beat.chroma),
    );

    let sf_a = SuperFrame {
        time_sec: 1.0,
        chroma: a_beat.chroma,
        mfcc: a_beat.mfcc,
        delta_mfcc: a_beat.delta_mfcc,
        contrast: a_beat.contrast,
        log_bands: a_beat.log_bands,
        rms_db: a_beat.rms_db,
        sub_bass_db: a_beat.sub_bass_db,
        vocal_cut: 0.0,
        consonant: 0.0,
        onset: 0.1,
    };
    let sf_b = SuperFrame {
        time_sec: 5.0,
        chroma: b_beat.chroma,
        mfcc: b_beat.mfcc,
        delta_mfcc: b_beat.delta_mfcc,
        contrast: b_beat.contrast,
        log_bands: b_beat.log_bands,
        rms_db: b_beat.rms_db,
        sub_bass_db: b_beat.sub_bass_db,
        vocal_cut: 0.4,
        consonant: 0.2,
        onset: 0.6,
    };
    check_kernel(
        "superframe_similarity",
        superframe_similarity(&sf_a, &sf_a),
        superframe_similarity(&sf_b, &sf_b),
        superframe_similarity(&sf_a, &sf_b),
        superframe_similarity(&sf_b, &sf_a),
    );

    // mfcc[0] and delta_mfcc[0] carry overall log-energy / loudness and must be ignored.
    let mut loud_beat = a_beat.clone();
    loud_beat.mfcc[0] = a_beat.mfcc[0] + 125.0;
    loud_beat.delta_mfcc[0] = a_beat.delta_mfcc[0] - 90.0;
    assert!(
        (mfcc_similarity(&a_beat.mfcc, &loud_beat.mfcc) - 1.0).abs() < 1e-12,
        "mfcc_similarity must be invariant to mfcc[0] loudness offset"
    );
    assert!(
        (delta_mfcc_similarity(&a_beat.delta_mfcc, &loud_beat.delta_mfcc) - 1.0).abs() < 1e-12,
        "delta_mfcc_similarity must be invariant to delta_mfcc[0]"
    );
    assert!(
        (timbre_similarity(&a_beat, &loud_beat) - 1.0).abs() < 1e-12,
        "timbre_similarity must be invariant to mfcc[0]"
    );
    assert!(
        (mfcc_similarity(&loud_beat.mfcc, &b_beat.mfcc)
            - mfcc_similarity(&a_beat.mfcc, &b_beat.mfcc))
        .abs()
            < 1e-12
    );
}
