#![cfg(feature = "live-seamforge")]

use std::sync::atomic::AtomicBool;

use seamforge_e2e::evaluators::{AuditExpectation, AuditProfile, audit_wav_file};
use seamforge_e2e::fixtures::{FixtureSpec, WavEncoding, generate_fixture};
use seamforge_e2e::harness::{
    LiveWorkflowReport, RunOptions, bpm_matches, format_diagnostic_report,
    is_unpulsed_swell_fixture, regime_matches, run_fixture_workflow,
};
use seamforge_lib::audio_io::{WavFormat, decode_audio_file, export_wav, trim_audio};
use seamforge_lib::dsp::{
    AnalysisConfig, AnalysisMode, AnalysisRegime, CrossfadeCurve, compute_seam_preview,
    find_musical_loops_with_config, render_seamless_loop, snap_to_zero_crossing,
};
use seamforge_lib::error::AppError;

fn check_variant(
    spec: FixtureSpec,
    sr: u32,
    enc: WavEncoding,
    seed: u64,
    opts: &RunOptions,
    check_bpb: bool,
    extra_check: impl FnOnce(&LiveWorkflowReport) -> Vec<String>,
) -> Result<LiveWorkflowReport, String> {
    let rep = run_fixture_workflow(spec, sr, enc, seed, opts)?;
    let diag = format_diagnostic_report(&rep);
    eprint!("{diag}");

    let mut errs = Vec::new();
    if is_unpulsed_swell_fixture(spec) {
        if opts.config.mode == AnalysisMode::Ambient
            && rep.analysis.regime != AnalysisRegime::BeatlessContinuous
        {
            errs.push(format!(
                "unpulsed swell in Ambient mode expected BeatlessContinuous, got {:?}",
                rep.analysis.regime
            ));
        } else if rep.analysis.regime == AnalysisRegime::Metered {
            errs.push(format!(
                "unpulsed continuous swell falsely classified as Metered (bpm={:.2})",
                rep.analysis.bpm
            ));
        }
    } else {
        if !regime_matches(rep.analysis.regime, rep.meta.expected_regime) {
            errs.push(format!(
                "regime mismatch: got {:?}, expected {:?}",
                rep.analysis.regime, rep.meta.expected_regime
            ));
        }
        if !bpm_matches(rep.analysis.bpm, &rep.meta) {
            errs.push(format!(
                "bpm mismatch: got {:.2}, expected {:?} (tol={:.1}, half_double={})",
                rep.analysis.bpm,
                rep.meta.planted_bpm,
                rep.meta.bpm_tolerance,
                rep.meta.allow_half_double_bpm
            ));
        }
        if check_bpb
            && let Some(planted_bpb) = rep.meta.planted_beats_per_bar
            && rep.analysis.beats_per_bar != planted_bpb
        {
            errs.push(format!(
                "beats_per_bar mismatch: got {}, expected {}",
                rep.analysis.beats_per_bar, planted_bpb
            ));
        }
    }
    if !rep.forbidden_cut_hits.is_empty() {
        errs.push(format!(
            "cut landed in forbidden windows {:?}",
            rep.forbidden_cut_hits
        ));
    }
    if !rep.exported_wav_audit.passed {
        errs.push(format!(
            "audit_wav_file failed: {:?}",
            rep.exported_wav_audit.failures
        ));
    }
    errs.extend(extra_check(&rep));

    if errs.is_empty() {
        Ok(rep)
    } else {
        Err(format!("[{}] FAILED:\n  {}\n{}", rep.meta.id, errs.join("\n  "), diag))
    }
}

fn assert_batch(results: Vec<Result<LiveWorkflowReport, String>>) {
    let failures: Vec<String> = results.into_iter().filter_map(Result::err).collect();
    assert!(
        failures.is_empty(),
        "{} variant(s) failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn live_electronic_genres_edm_dnb_phonk_techno() {
    let mut results = Vec::new();

    results.push(check_variant(
        FixtureSpec::Edm128BuildupDrop,
        44_100,
        WavEncoding::Pcm24,
        101,
        &RunOptions::default(),
        true,
        |rep| {
            let mut e = Vec::new();
            if rep.effective_start < 7.3 {
                e.push(format!(
                    "EDM start {:.3}s did not lock to drop (>=7.3s)",
                    rep.effective_start
                ));
            }
            e
        },
    ));

    results.push(check_variant(
        FixtureSpec::Dnb174BreakSub,
        44_100,
        WavEncoding::Pcm24,
        102,
        &RunOptions::default(),
        true,
        |_| vec![],
    ));

    let phonk_opts = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Rhythmic,
            ..Default::default()
        },
        export_format: WavFormat::Pcm16,
        ..Default::default()
    };
    results.push(check_variant(
        FixtureSpec::Phonk75HalfTime,
        44_100,
        WavEncoding::Pcm16,
        103,
        &phonk_opts,
        true,
        |_| vec![],
    ));

    results.push(check_variant(
        FixtureSpec::Techno132Driving,
        44_100,
        WavEncoding::Pcm24,
        104,
        &RunOptions::default(),
        true,
        |_| vec![],
    ));

    assert_batch(results);
}

#[test]
fn live_vocal_pop_and_rap_genres() {
    let vocal_opts = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Vocal,
            ..Default::default()
        },
        export_format: WavFormat::Float32,
        ..Default::default()
    };
    let mut results = Vec::new();

    for (spec, seed) in [
        (FixtureSpec::PopVocalCenter115 { different_verses: false }, 201),
        (FixtureSpec::PopVocalCenter115 { different_verses: true }, 202),
        (FixtureSpec::PopVocalWideDouble115, 203),
        (FixtureSpec::Rap92BeatAdlibs, 204),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            WavEncoding::Pcm24,
            seed,
            &vocal_opts,
            true,
            |_| vec![],
        ));
    }

    assert_batch(results);
}

#[test]
fn live_rock_and_metal_genres() {
    let mut results = Vec::new();
    for (spec, seed) in [
        (FixtureSpec::Rock148LiveDrift, 301),
        (FixtureSpec::Metal206DoubleKick, 302),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            WavEncoding::Pcm24,
            seed,
            &RunOptions::default(),
            false,
            |_| vec![],
        ));
    }
    assert_batch(results);
}

#[test]
fn live_orchestral_ambient_acoustic_classical_genres() {
    let mut results = Vec::new();

    results.push(check_variant(
        FixtureSpec::OrchestralStringsBrass,
        44_100,
        WavEncoding::Pcm24,
        401,
        &RunOptions::default(),
        false,
        |rep| {
            let mut e = Vec::new();
            if rep.effective_crossfade_ms < 150.0 {
                e.push(format!(
                    "Orchestral crossfade {:.1}ms too short (<150ms)",
                    rep.effective_crossfade_ms
                ));
            }
            if rep.exported_wav_audit.sub_bass.wrap_phase_coherence < 0.70 {
                e.push(format!(
                    "Orchestral wrap_phase_coherence {:.3} < 0.70",
                    rep.exported_wav_audit.sub_bass.wrap_phase_coherence
                ));
            }
            e
        },
    ));

    let amb_opts = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Ambient,
            ..Default::default()
        },
        ..Default::default()
    };
    results.push(check_variant(
        FixtureSpec::AmbientPads30s,
        48_000,
        WavEncoding::Pcm24,
        402,
        &amb_opts,
        false,
        |rep| {
            let mut e = Vec::new();
            if rep.effective_crossfade_ms < 150.0 {
                e.push(format!(
                    "Ambient crossfade {:.1}ms < 150ms",
                    rep.effective_crossfade_ms
                ));
            }
            if rep.effective_curve != CrossfadeCurve::EqualPower {
                e.push(format!(
                    "Ambient expected EqualPower, got {:?}",
                    rep.effective_curve
                ));
            }
            e
        },
    ));

    results.push(check_variant(
        FixtureSpec::AcousticFingerpicked96,
        44_100,
        WavEncoding::Pcm24,
        403,
        &RunOptions::default(),
        true,
        |_| vec![],
    ));

    results.push(check_variant(
        FixtureSpec::ClassicalSoloPiano96,
        44_100,
        WavEncoding::Pcm24,
        404,
        &RunOptions::default(),
        true,
        |_| vec![],
    ));

    assert_batch(results);
}

#[test]
fn live_rubato_and_beatless_regimes() {
    let mut results = Vec::new();
    for (spec, seed) in [
        (FixtureSpec::RubatoPiano, 501),
        (FixtureSpec::BeatlessDrone, 502),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            WavEncoding::Pcm24,
            seed,
            &RunOptions::default(),
            false,
            |_| vec![],
        ));
    }
    assert_batch(results);
}

#[test]
fn live_odd_and_compound_meters() {
    let mut results = Vec::new();
    for (spec, seed) in [
        (FixtureSpec::Odd3_4, 601),
        (FixtureSpec::Odd5_4, 602),
        (FixtureSpec::Odd7_8, 603),
        (FixtureSpec::Odd11_8, 604),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            WavEncoding::Pcm24,
            seed,
            &RunOptions::default(),
            true,
            |rep| {
                if rep.selected_candidate.seam_metrics.bar_phase_err != 0 {
                    vec![format!(
                        "bar_phase_err={} != 0",
                        rep.selected_candidate.seam_metrics.bar_phase_err
                    )]
                } else {
                    vec![]
                }
            },
        ));
    }
    assert_batch(results);
}

#[test]
fn live_short_track_boundaries_2_4s_and_4_5s() {
    let mut results = Vec::new();
    for (spec, seed) in [
        (FixtureSpec::Short2_4s, 701),
        (FixtureSpec::Short4_5s, 702),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            WavEncoding::Pcm16,
            seed,
            &RunOptions::default(),
            false,
            |rep| {
                if rep.rendered.duration < 0.5 {
                    vec![format!("rendered duration too short: {:.3}s", rep.rendered.duration)]
                } else {
                    vec![]
                }
            },
        ));
    }
    assert_batch(results);
}

#[test]
fn live_long_5min_track_and_candidate_diversity() {
    let res = check_variant(
        FixtureSpec::LongTrack5MinPlus,
        44_100,
        WavEncoding::Pcm16,
        801,
        &RunOptions::default(),
        true,
        |rep| {
            let mut e = Vec::new();
            let cands = &rep.analysis.candidates;
            if cands.len() < 3 {
                e.push(format!("expected >= 3 candidates on 5-min track, got {}", cands.len()));
            }
            let min_dur = cands.iter().map(|c| c.loop_duration).fold(f64::INFINITY, f64::min);
            let max_dur = cands.iter().map(|c| c.loop_duration).fold(0.0f64, f64::max);
            if max_dur - min_dur < 1.0 && cands.len() >= 2 {
                e.push(format!(
                    "candidates lack duration diversity: min={min_dur:.2}s max={max_dur:.2}s"
                ));
            }
            e
        },
    );
    assert_batch(vec![res]);
}

#[test]
fn live_silence_margins_dc_offset_and_level_extremes() {
    let mut results = Vec::new();
    for (spec, enc, seed) in [
        (FixtureSpec::SilenceAndFadeOutTails, WavEncoding::Pcm24, 901),
        (FixtureSpec::DcOffsetTrack, WavEncoding::Float32, 902),
        (FixtureSpec::HotClipping0dbfs, WavEncoding::Float32, 903),
        (FixtureSpec::QuietMinus40dbfs, WavEncoding::Float32, 904),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            enc,
            seed,
            &RunOptions::default(),
            false,
            |_| vec![],
        ));
    }
    assert_batch(results);
}

#[test]
fn live_channel_layouts_octave_traps_and_non440_tuning() {
    let mut results = Vec::new();
    for (spec, enc, seed) in [
        (FixtureSpec::Mono1Ch, WavEncoding::Pcm16, 1001),
        (FixtureSpec::WideStereo2Ch, WavEncoding::Pcm16, 1002),
        (FixtureSpec::HalfTimeTrap72, WavEncoding::Pcm16, 1003),
        (FixtureSpec::DoubleTimeTrap176, WavEncoding::Pcm16, 1004),
        (FixtureSpec::Tuning432Hz, WavEncoding::Pcm24, 1005),
        (FixtureSpec::Tuning445Hz, WavEncoding::Pcm24, 1006),
    ] {
        results.push(check_variant(
            spec,
            44_100,
            enc,
            seed,
            &RunOptions::default(),
            true,
            |_| vec![],
        ));
    }
    assert_batch(results);
}

#[test]
fn live_s1_edm_trim_buildup_and_pcm24_export() {
    // S1: decode -> trim buildup [7.5..22.5s] -> analyze(Auto) -> render -> export(Pcm24) -> audit
    let opts = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Auto,
            max_crossfade_ms: None,
            min_loop_sec: None,
        },
        trim_range: Some((7.5, 22.5)),
        export_format: WavFormat::Pcm24,
        ..Default::default()
    };
    let res = check_variant(
        FixtureSpec::Edm128BuildupDrop,
        44_100,
        WavEncoding::Pcm24,
        1101,
        &opts,
        true,
        |rep| {
            let mut e = Vec::new();
            if (rep.analysis.duration_sec - 15.0).abs() > 0.05 {
                e.push(format!(
                    "trimmed duration expected ~15.0s, got {:.3}s",
                    rep.analysis.duration_sec
                ));
            }
            e
        },
    );
    assert_batch(vec![res]);
}

#[test]
fn live_s3_s5_analysis_modes_and_max_crossfade_1200ms() {
    let amb_1200 = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Ambient,
            max_crossfade_ms: Some(1200),
            min_loop_sec: Some(4.0),
        },
        ..Default::default()
    };
    let r_amb = check_variant(
        FixtureSpec::AmbientPads30s,
        48_000,
        WavEncoding::Pcm24,
        1201,
        &amb_1200,
        false,
        |rep| {
            let mut e = Vec::new();
            if rep.analysis.regime != AnalysisRegime::BeatlessContinuous {
                e.push(format!("expected BeatlessContinuous, got {:?}", rep.analysis.regime));
            }
            if rep.selected_candidate.loop_duration < 3.9 {
                e.push(format!(
                    "min_loop_sec=4.0 violated: {:.2}s",
                    rep.selected_candidate.loop_duration
                ));
            }
            if rep.selected_candidate.crossfade_ms > 1200.0 {
                e.push(format!(
                    "crossfade exceeded 1200ms ceiling: {:.1}ms",
                    rep.selected_candidate.crossfade_ms
                ));
            }
            e
        },
    );

    let voc_cfg = RunOptions {
        config: AnalysisConfig {
            mode: AnalysisMode::Vocal,
            max_crossfade_ms: Some(300),
            min_loop_sec: Some(4.0),
        },
        ..Default::default()
    };
    let r_voc = check_variant(
        FixtureSpec::PopVocalWideDouble115,
        44_100,
        WavEncoding::Pcm24,
        1202,
        &voc_cfg,
        true,
        |_| vec![],
    );

    let r_orch = check_variant(
        FixtureSpec::OrchestralStringsBrass,
        44_100,
        WavEncoding::Pcm24,
        1203,
        &amb_1200,
        false,
        |rep| {
            let mut e = Vec::new();
            if rep.analysis.regime != AnalysisRegime::BeatlessContinuous {
                e.push(format!(
                    "expected BeatlessContinuous for OrchestralStringsBrass in Ambient mode, got {:?}",
                    rep.analysis.regime
                ));
            }
            if rep.effective_crossfade_ms < 150.0 {
                e.push(format!(
                    "Orchestral Ambient crossfade {:.1}ms < 150ms",
                    rep.effective_crossfade_ms
                ));
            }
            if rep.selected_candidate.crossfade_ms > 1200.0 {
                e.push(format!(
                    "Orchestral crossfade exceeded 1200ms ceiling: {:.1}ms",
                    rep.selected_candidate.crossfade_ms
                ));
            }
            if rep.exported_wav_audit.sub_bass.wrap_phase_coherence < 0.70 {
                e.push(format!(
                    "Orchestral Ambient wrap_phase_coherence {:.3} < 0.70",
                    rep.exported_wav_audit.sub_bass.wrap_phase_coherence
                ));
            }
            e
        },
    );

    assert_batch(vec![r_amb, r_voc, r_orch]);
}

#[test]
fn live_s7_rubato_snap_to_zero_crossing_and_dc_snap() {
    // S7: RubatoPiano with snap_to_zero_crossing + DcOffsetTrack snap accuracy
    let snap_opts = RunOptions {
        snap_start: true,
        snap_end: true,
        ..Default::default()
    };
    let r_rubato = check_variant(
        FixtureSpec::RubatoPiano,
        44_100,
        WavEncoding::Pcm24,
        1301,
        &snap_opts,
        false,
        |rep| {
            let ds = (rep.effective_start - rep.selected_candidate.start).abs();
            let de = (rep.effective_end - rep.selected_candidate.end).abs();
            if ds > 0.016 || de > 0.016 {
                vec![format!("snap moved beyond ±15ms: ds={ds:.4}s de={de:.4}s")]
            } else {
                vec![]
            }
        },
    );

    // DC-offset track snap test: verify snap_to_zero_crossing removes DC and stays near center
    let dc_fx = generate_fixture(FixtureSpec::DcOffsetTrack, 44_100, WavEncoding::Float32, 1302)
        .expect("dc fixture");
    let dc_audio = decode_audio_file(dc_fx.wav.path()).expect("decode dc");
    let t_probe = 4.0005;
    let snapped = snap_to_zero_crossing(&dc_audio.channels, dc_audio.sample_rate, t_probe);
    assert!(
        (snapped - t_probe).abs() <= 0.0155,
        "DC snap moved out of ±15ms window: {snapped} vs {t_probe}"
    );
    let idx = ((snapped * dc_audio.sample_rate as f64).round() as usize)
        .min(dc_audio.channels[0].len() - 1);
    let mid_ac = 0.5 * ((dc_audio.channels[0][idx] - 0.18) + (dc_audio.channels[1][idx] + 0.12));
    assert!(
        mid_ac.abs() < 0.25,
        "DC-removed snap missed local AC crossing: mid_ac={mid_ac}"
    );

    assert_batch(vec![r_rubato]);
}

#[test]
fn live_wav_format_roundtrips_pcm16_pcm24_float32_and_96khz() {
    let mut results = Vec::new();
    for &(fmt, enc, sr, spec, seed) in &[
        (WavFormat::Pcm16, WavEncoding::Pcm16, 44_100, FixtureSpec::Techno132Driving, 1401),
        (WavFormat::Pcm24, WavEncoding::Pcm24, 44_100, FixtureSpec::Techno132Driving, 1402),
        (WavFormat::Float32, WavEncoding::Float32, 44_100, FixtureSpec::Techno132Driving, 1403),
        (WavFormat::Pcm24, WavEncoding::Pcm24, 96_000, FixtureSpec::AmbientPads30s, 1404),
    ] {
        let opts = RunOptions {
            export_format: fmt,
            ..Default::default()
        };
        results.push(check_variant(spec, sr, enc, seed, &opts, false, |rep| {
            if rep.rendered.sample_rate != sr {
                vec![format!("sample_rate mismatch: {} != {}", rep.rendered.sample_rate, sr)]
            } else {
                vec![]
            }
        }));
    }
    assert_batch(results);
}

#[test]
fn live_cancellation_preview_consistency_and_edge_errors() {
    let fx = generate_fixture(FixtureSpec::Short4_5s, 44_100, WavEncoding::Pcm16, 1501)
        .expect("short fixture");
    let audio = decode_audio_file(fx.wav.path()).expect("decode");

    // 1. Cancellation token honored
    let cancel_true = AtomicBool::new(true);
    let cancelled = find_musical_loops_with_config(
        &audio,
        &AnalysisConfig::default(),
        &cancel_true,
        &|_, _| {},
    );
    assert!(
        matches!(cancelled, Err(AppError::Cancelled)),
        "expected AppError::Cancelled, got {:?}",
        cancelled
    );

    // 2. Normal analysis + preview/render duration consistency + invalid trim error
    let cancel_false = AtomicBool::new(false);
    let res = find_musical_loops_with_config(
        &audio,
        &AnalysisConfig::default(),
        &cancel_false,
        &|_, _| {},
    )
    .expect("analysis ok");
    let cand = &res.candidates[0];
    let preview = compute_seam_preview(
        &audio.channels,
        audio.sample_rate,
        cand.start,
        cand.end,
        cand.crossfade_ms,
        cand.curve,
    )
    .expect("preview ok");
    let rendered = render_seamless_loop(
        &audio.channels,
        audio.sample_rate,
        cand.start,
        cand.end,
        cand.crossfade_ms,
        cand.curve,
    )
    .expect("render ok");
    assert!((preview.loop_duration - rendered.duration).abs() < 1e-3);
    assert_eq!(preview.tail.len(), preview.head.len());
    assert_eq!(preview.tail.len(), preview.blended.len());

    assert!(trim_audio(&audio, 3.0, 2.0).is_err());

    let out_path = std::env::temp_dir().join(format!("sf_e2e_edge_check_{}.wav", std::process::id()));
    export_wav(&out_path, &rendered.channels, rendered.sample_rate, WavFormat::Pcm16)
        .expect("export");
    let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
    exp.fade_samples_hint = Some(rendered.fade_samples);
    exp.expected_bpm = Some(120.0);
    let report = audit_wav_file(&out_path, &exp).expect("audit");
    let _ = std::fs::remove_file(&out_path);
    assert!(report.passed, "Short4_5s edge audit failed: {:?}", report.failures);
}
