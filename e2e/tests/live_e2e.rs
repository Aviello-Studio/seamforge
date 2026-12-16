#![cfg(feature = "live-seamforge")]

use std::sync::atomic::AtomicBool;

use seamforge_core::audio_io::{ExportMode, WavFormat, export_loop_audio, export_wav};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisMode, AnalysisRegime, CrossfadeCurve, compute_seam_preview,
    find_musical_loops_with_config, render_seamless_loop, snap_to_zero_crossing,
};
use seamforge_core::error::AppError;
use seamforge_core::model::trim_audio;
use seamforge_e2e::evaluators::{AuditExpectation, AuditProfile, audit_wav_file};
use seamforge_e2e::fixtures::{FixtureSpec, WavEncoding, generate_fixture};
use seamforge_e2e::harness::{
    LiveWorkflowReport, RunOptions, bpm_matches, format_diagnostic_report,
    is_unpulsed_swell_fixture, load_wav_audio_data as decode_audio_file, regime_matches,
    run_fixture_workflow,
};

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
        Err(format!(
            "[{}] FAILED:\n  {}\n{}",
            rep.meta.id,
            errs.join("\n  "),
            diag
        ))
    }
}

fn check_standard(
    spec: FixtureSpec,
    sr: u32,
    enc: WavEncoding,
    seed: u64,
    opts: &RunOptions,
    check_bpb: bool,
) -> Result<LiveWorkflowReport, String> {
    check_variant(spec, sr, enc, seed, opts, check_bpb, |_| Vec::new())
}

fn run_options_with_mode(mode: AnalysisMode) -> RunOptions {
    RunOptions {
        config: AnalysisConfig {
            mode,
            ..Default::default()
        },
        ..Default::default()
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
    let default_opts = RunOptions::default();
    let phonk_opts = RunOptions {
        export_format: WavFormat::Pcm16,
        ..run_options_with_mode(AnalysisMode::Rhythmic)
    };

    let results = vec![
        check_variant(
            FixtureSpec::Edm128BuildupDrop,
            44_100,
            WavEncoding::Pcm24,
            101,
            &default_opts,
            true,
            |rep| {
                if rep.effective_start < 7.3 {
                    vec![format!(
                        "EDM start {:.3}s did not lock to drop (>=7.3s)",
                        rep.effective_start
                    )]
                } else {
                    Vec::new()
                }
            },
        ),
        check_standard(
            FixtureSpec::Dnb174BreakSub,
            44_100,
            WavEncoding::Pcm24,
            102,
            &default_opts,
            true,
        ),
        check_standard(
            FixtureSpec::Phonk75HalfTime,
            44_100,
            WavEncoding::Pcm16,
            103,
            &phonk_opts,
            true,
        ),
        check_standard(
            FixtureSpec::Techno132Driving,
            44_100,
            WavEncoding::Pcm24,
            104,
            &default_opts,
            true,
        ),
    ];

    assert_batch(results);
}

#[test]
fn live_vocal_pop_and_rap_genres() {
    let vocal_opts = RunOptions {
        export_format: WavFormat::Float32,
        ..run_options_with_mode(AnalysisMode::Vocal)
    };
    let cases = [
        (
            FixtureSpec::PopVocalCenter115 {
                different_verses: false,
            },
            201,
        ),
        (
            FixtureSpec::PopVocalCenter115 {
                different_verses: true,
            },
            202,
        ),
        (FixtureSpec::PopVocalWideDouble115, 203),
        (FixtureSpec::Rap92BeatAdlibs, 204),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, seed)| {
            check_standard(spec, 44_100, WavEncoding::Pcm24, seed, &vocal_opts, true)
        })
        .collect();

    assert_batch(results);
}

#[test]
fn live_rock_and_metal_genres() {
    let default_opts = RunOptions::default();
    let cases = [
        (FixtureSpec::Rock148LiveDrift, 301),
        (FixtureSpec::Metal206DoubleKick, 302),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, seed)| {
            check_standard(spec, 44_100, WavEncoding::Pcm24, seed, &default_opts, false)
        })
        .collect();
    assert_batch(results);
}

#[test]
fn live_orchestral_ambient_acoustic_classical_genres() {
    let default_opts = RunOptions::default();
    let amb_opts = run_options_with_mode(AnalysisMode::Ambient);

    let results = vec![
        check_variant(
            FixtureSpec::OrchestralStringsBrass,
            44_100,
            WavEncoding::Pcm24,
            401,
            &default_opts,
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
        ),
        check_variant(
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
        ),
        check_standard(
            FixtureSpec::AcousticFingerpicked96,
            44_100,
            WavEncoding::Pcm24,
            403,
            &default_opts,
            true,
        ),
        check_standard(
            FixtureSpec::ClassicalSoloPiano96,
            44_100,
            WavEncoding::Pcm24,
            404,
            &default_opts,
            true,
        ),
    ];

    assert_batch(results);
}

#[test]
fn live_rubato_and_beatless_regimes() {
    let default_opts = RunOptions::default();
    let cases = [
        (FixtureSpec::RubatoPiano, 501),
        (FixtureSpec::BeatlessDrone, 502),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, seed)| {
            check_standard(spec, 44_100, WavEncoding::Pcm24, seed, &default_opts, false)
        })
        .collect();
    assert_batch(results);
}

#[test]
fn live_odd_and_compound_meters() {
    let default_opts = RunOptions::default();
    let cases = [
        (FixtureSpec::Odd3_4, 601),
        (FixtureSpec::Odd5_4, 602),
        (FixtureSpec::Odd7_8, 603),
        (FixtureSpec::Odd11_8, 604),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, seed)| {
            check_variant(
                spec,
                44_100,
                WavEncoding::Pcm24,
                seed,
                &default_opts,
                true,
                |rep| {
                    if rep.selected_candidate.seam_metrics.bar_phase_err != 0 {
                        vec![format!(
                            "bar_phase_err={} != 0",
                            rep.selected_candidate.seam_metrics.bar_phase_err
                        )]
                    } else {
                        Vec::new()
                    }
                },
            )
        })
        .collect();
    assert_batch(results);
}

#[test]
fn live_short_track_boundaries_2_4s_and_4_5s() {
    let default_opts = RunOptions::default();
    let cases = [(FixtureSpec::Short2_4s, 701), (FixtureSpec::Short4_5s, 702)];
    let results = cases
        .into_iter()
        .map(|(spec, seed)| {
            check_variant(
                spec,
                44_100,
                WavEncoding::Pcm16,
                seed,
                &default_opts,
                false,
                |rep| {
                    if rep.rendered.duration < 0.5 {
                        vec![format!(
                            "rendered duration too short: {:.3}s",
                            rep.rendered.duration
                        )]
                    } else {
                        Vec::new()
                    }
                },
            )
        })
        .collect();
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
                e.push(format!(
                    "expected >= 3 candidates on 5-min track, got {}",
                    cands.len()
                ));
            }
            let min_dur = cands
                .iter()
                .map(|c| c.loop_duration)
                .fold(f64::INFINITY, f64::min);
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
    let default_opts = RunOptions::default();
    let cases = [
        (FixtureSpec::SilenceAndFadeOutTails, WavEncoding::Pcm24, 901),
        (FixtureSpec::DcOffsetTrack, WavEncoding::Float32, 902),
        (FixtureSpec::HotClipping0dbfs, WavEncoding::Float32, 903),
        (FixtureSpec::QuietMinus40dbfs, WavEncoding::Float32, 904),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, enc, seed)| check_standard(spec, 44_100, enc, seed, &default_opts, false))
        .collect();
    assert_batch(results);
}

#[test]
fn live_channel_layouts_octave_traps_and_non440_tuning() {
    let default_opts = RunOptions::default();
    let cases = [
        (FixtureSpec::Mono1Ch, WavEncoding::Pcm16, 1001),
        (FixtureSpec::WideStereo2Ch, WavEncoding::Pcm16, 1002),
        (FixtureSpec::HalfTimeTrap72, WavEncoding::Pcm16, 1003),
        (FixtureSpec::DoubleTimeTrap176, WavEncoding::Pcm16, 1004),
        (FixtureSpec::Tuning432Hz, WavEncoding::Pcm24, 1005),
        (FixtureSpec::Tuning445Hz, WavEncoding::Pcm24, 1006),
    ];
    let results = cases
        .into_iter()
        .map(|(spec, enc, seed)| check_standard(spec, 44_100, enc, seed, &default_opts, true))
        .collect();
    assert_batch(results);
}

#[test]
fn live_s1_edm_trim_buildup_and_pcm24_export() {
    let opts = RunOptions {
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
            if (rep.analysis.duration_sec - 15.0).abs() > 0.05 {
                vec![format!(
                    "trimmed duration expected ~15.0s, got {:.3}s",
                    rep.analysis.duration_sec
                )]
            } else {
                Vec::new()
            }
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
                e.push(format!(
                    "expected BeatlessContinuous, got {:?}",
                    rep.analysis.regime
                ));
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
    let r_voc = check_standard(
        FixtureSpec::PopVocalWideDouble115,
        44_100,
        WavEncoding::Pcm24,
        1202,
        &voc_cfg,
        true,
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
                vec![format!(
                    "snap moved beyond +/-15ms: ds={ds:.4}s de={de:.4}s"
                )]
            } else {
                Vec::new()
            }
        },
    );

    let dc_fx = generate_fixture(
        FixtureSpec::DcOffsetTrack,
        44_100,
        WavEncoding::Float32,
        1302,
    )
    .expect("dc fixture");
    let dc_audio = decode_audio_file(dc_fx.wav.path()).expect("decode dc");
    let t_probe = 4.0005;
    let snapped = snap_to_zero_crossing(&dc_audio.channels, dc_audio.sample_rate, t_probe);
    assert!(
        (snapped - t_probe).abs() <= 0.0155,
        "DC snap moved out of +/-15ms window: {snapped} vs {t_probe}"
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
    let cases = [
        (
            WavFormat::Pcm16,
            WavEncoding::Pcm16,
            44_100,
            FixtureSpec::Techno132Driving,
            1401,
        ),
        (
            WavFormat::Pcm24,
            WavEncoding::Pcm24,
            44_100,
            FixtureSpec::Techno132Driving,
            1402,
        ),
        (
            WavFormat::Float32,
            WavEncoding::Float32,
            44_100,
            FixtureSpec::Techno132Driving,
            1403,
        ),
        (
            WavFormat::Pcm24,
            WavEncoding::Pcm24,
            96_000,
            FixtureSpec::AmbientPads30s,
            1404,
        ),
    ];
    let results = cases
        .into_iter()
        .map(|(fmt, enc, sr, spec, seed)| {
            let opts = RunOptions {
                export_format: fmt,
                ..Default::default()
            };
            check_variant(spec, sr, enc, seed, &opts, false, |rep| {
                if rep.rendered.sample_rate != sr {
                    vec![format!(
                        "sample_rate mismatch: {} != {}",
                        rep.rendered.sample_rate, sr
                    )]
                } else {
                    Vec::new()
                }
            })
        })
        .collect();
    assert_batch(results);
}

#[test]
fn live_cancellation_preview_consistency_and_edge_errors() {
    let fx = generate_fixture(FixtureSpec::Short4_5s, 44_100, WavEncoding::Pcm16, 1501)
        .expect("short fixture");
    let audio = decode_audio_file(fx.wav.path()).expect("decode");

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

    let out_path =
        std::env::temp_dir().join(format!("sf_e2e_edge_check_{}.wav", std::process::id()));
    export_wav(
        &out_path,
        &rendered.channels,
        rendered.sample_rate,
        WavFormat::Pcm16,
    )
    .expect("export");
    let mut exp = AuditExpectation::new(AuditProfile::Rhythmic);
    exp.fade_samples_hint = Some(rendered.fade_samples);
    exp.expected_bpm = Some(120.0);
    let report = audit_wav_file(&out_path, &exp).expect("audit");
    let _ = std::fs::remove_file(&out_path);
    assert!(
        report.passed,
        "Short4_5s edge audit failed: {:?}",
        report.failures
    );
}

#[derive(Debug, PartialEq, Eq)]
struct RiffSmplLoop {
    sample_period_ns: u32,
    midi_unity_note: u32,
    num_loops: u32,
    loop_type: u32,
    loop_start: u32,
    loop_end: u32,
    play_count: u32,
}

fn parse_riff_loop_chunks(path: &std::path::Path) -> (Option<RiffSmplLoop>, Option<String>) {
    let bytes = std::fs::read(path).expect("read exported WAV bytes");
    assert!(bytes.len() >= 12, "WAV file smaller than RIFF header");
    assert_eq!(&bytes[0..4], b"RIFF", "missing RIFF magic");
    assert_eq!(&bytes[8..12], b"WAVE", "missing WAVE form type");

    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    assert_eq!(
        riff_size + 8,
        bytes.len(),
        "RIFF master chunk size does not match file byte length"
    );

    let read_u32 = |buf: &[u8], off: usize| -> u32 {
        u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
    };

    let mut pos = 12usize;
    let mut smpl = None;
    let mut icmt = None;

    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = read_u32(&bytes, pos + 4) as usize;
        let data_start = pos + 8;
        let data_end = data_start + size;
        assert!(
            data_end <= bytes.len(),
            "RIFF chunk {:?} extends past EOF ({data_end} > {})",
            std::str::from_utf8(id),
            bytes.len()
        );
        let body = &bytes[data_start..data_end];

        if id == b"smpl" && size >= 60 {
            smpl = Some(RiffSmplLoop {
                sample_period_ns: read_u32(body, 8),
                midi_unity_note: read_u32(body, 12),
                num_loops: read_u32(body, 28),
                loop_type: read_u32(body, 40),
                loop_start: read_u32(body, 44),
                loop_end: read_u32(body, 48),
                play_count: read_u32(body, 56),
            });
        } else if id == b"LIST" && size >= 4 && &body[0..4] == b"INFO" {
            let mut sub = 4usize;
            while sub + 8 <= body.len() {
                let sub_id = &body[sub..sub + 4];
                let sub_size = read_u32(body, sub + 4) as usize;
                let sub_start = sub + 8;
                let sub_end = sub_start + sub_size;
                assert!(sub_end <= body.len(), "LIST/INFO subchunk out of bounds");
                if sub_id == b"ICMT" {
                    let mut raw = body[sub_start..sub_end].to_vec();
                    while raw.last() == Some(&0) {
                        raw.pop();
                    }
                    icmt = Some(String::from_utf8(raw).expect("valid UTF-8 ICMT tag"));
                }
                sub = sub_end + (sub_size % 2);
            }
        }

        pos = data_end + (size % 2);
    }

    (smpl, icmt)
}

struct TempPathsGuard(Vec<std::path::PathBuf>);

impl Drop for TempPathsGuard {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[test]
fn live_export_loop_audio_all_modes_riff_tags_and_split_continuity() {
    let sr = 48_000u32;
    let fx = generate_fixture(FixtureSpec::Edm128BuildupDrop, sr, WavEncoding::Pcm24, 1601)
        .expect("generate EDM fixture");
    let audio = decode_audio_file(fx.wav.path()).expect("decode EDM fixture");

    let cancel = AtomicBool::new(false);
    let analysis =
        find_musical_loops_with_config(&audio, &AnalysisConfig::default(), &cancel, &|_, _| {})
            .expect("analyze EDM fixture");
    let cand = &analysis.candidates[0];
    assert!(
        cand.start >= 7.3,
        "expected drop loop start after buildup (>=7.3s), got {:.3}s",
        cand.start
    );

    let rendered = render_seamless_loop(
        &audio.channels,
        audio.sample_rate,
        cand.start,
        cand.end,
        cand.crossfade_ms,
        cand.curve,
    )
    .expect("render seamless loop");
    let loop_frames = rendered.channels[0].len() as u64;
    assert!(loop_frames > 0);

    let pid = std::process::id();
    let dir = std::env::temp_dir();
    let loop_only_path = dir.join(format!("sf_e2e_mode_loop_only_{pid}.wav"));
    let tagged_path = dir.join(format!("sf_e2e_mode_tagged_{pid}.wav"));
    let split_stem = format!("sf_e2e_mode_split_{pid}");
    let split_req_path = dir.join(format!("{split_stem}-seamless.wav"));
    let expected_intro_path = dir.join(format!("{split_stem}-intro.wav"));
    let expected_loop_path = dir.join(format!("{split_stem}-loop.wav"));

    let _cleanup = TempPathsGuard(vec![
        loop_only_path.clone(),
        tagged_path.clone(),
        split_req_path.clone(),
        expected_intro_path.clone(),
        expected_loop_path.clone(),
    ]);

    // 1. ExportMode::LoopOnly
    let res_only = export_loop_audio(
        &loop_only_path,
        Some(&audio),
        &rendered,
        WavFormat::Pcm24,
        ExportMode::LoopOnly,
    )
    .expect("ExportMode::LoopOnly failed");
    assert_eq!(res_only.files.len(), 1);
    assert_eq!(res_only.sample_rate, sr);
    assert_eq!(res_only.loop_start_sample, 0);
    assert_eq!(res_only.loop_length_samples, loop_frames);

    let (smpl_only, icmt_only) = parse_riff_loop_chunks(&loop_only_path);
    assert_eq!(
        smpl_only,
        Some(RiffSmplLoop {
            sample_period_ns: 1_000_000_000 / sr,
            midi_unity_note: 60,
            num_loops: 1,
            loop_type: 0,
            loop_start: 0,
            loop_end: (loop_frames - 1) as u32,
            play_count: 0,
        })
    );
    assert_eq!(
        icmt_only.as_deref(),
        Some(format!("LOOPSTART=0 LOOPLENGTH={loop_frames}").as_str())
    );
    let dec_only = decode_audio_file(&loop_only_path).expect("decode LoopOnly WAV");
    assert_eq!(dec_only.frame_count() as u64, loop_frames);

    // 2. ExportMode::TaggedWav
    let res_tagged = export_loop_audio(
        &tagged_path,
        Some(&audio),
        &rendered,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect("ExportMode::TaggedWav failed");
    assert_eq!(res_tagged.files.len(), 1);
    assert_eq!(res_tagged.sample_rate, sr);
    assert!(
        res_tagged.loop_start_sample > 0,
        "expected non-zero intro frames before loop start"
    );
    assert_eq!(res_tagged.loop_length_samples, loop_frames);

    let intro_frames = res_tagged.loop_start_sample as usize;
    let total_frames = intro_frames + loop_frames as usize;
    let (smpl_tagged, icmt_tagged) = parse_riff_loop_chunks(&tagged_path);
    assert_eq!(
        smpl_tagged,
        Some(RiffSmplLoop {
            sample_period_ns: 1_000_000_000 / sr,
            midi_unity_note: 60,
            num_loops: 1,
            loop_type: 0,
            loop_start: intro_frames as u32,
            loop_end: (total_frames - 1) as u32,
            play_count: 0,
        })
    );
    assert_eq!(
        icmt_tagged.as_deref(),
        Some(
            format!(
                "LOOPSTART={} LOOPLENGTH={}",
                res_tagged.loop_start_sample, res_tagged.loop_length_samples
            )
            .as_str()
        )
    );
    let dec_tagged = decode_audio_file(&tagged_path).expect("decode TaggedWav");
    assert_eq!(dec_tagged.frame_count(), total_frames);

    // 3. ExportMode::SplitIntroLoop
    let res_split = export_loop_audio(
        &split_req_path,
        Some(&audio),
        &rendered,
        WavFormat::Float32,
        ExportMode::SplitIntroLoop,
    )
    .expect("ExportMode::SplitIntroLoop failed");
    assert_eq!(res_split.files.len(), 2);
    assert_eq!(res_split.loop_start_sample, res_tagged.loop_start_sample);
    assert_eq!(res_split.loop_length_samples, loop_frames);
    assert_eq!(
        std::path::Path::new(&res_split.files[0]),
        expected_intro_path
    );
    assert_eq!(
        std::path::Path::new(&res_split.files[1]),
        expected_loop_path
    );

    let (smpl_intro, icmt_intro) = parse_riff_loop_chunks(&expected_intro_path);
    assert!(
        smpl_intro.is_none(),
        "intro WAV must not embed smpl loop chunk"
    );
    assert!(
        icmt_intro.is_none(),
        "intro WAV must not embed LOOPSTART ICMT"
    );

    let (smpl_split_loop, icmt_split_loop) = parse_riff_loop_chunks(&expected_loop_path);
    assert_eq!(
        smpl_split_loop,
        Some(RiffSmplLoop {
            sample_period_ns: 1_000_000_000 / sr,
            midi_unity_note: 60,
            num_loops: 1,
            loop_type: 0,
            loop_start: 0,
            loop_end: (loop_frames - 1) as u32,
            play_count: 0,
        })
    );
    assert_eq!(
        icmt_split_loop.as_deref(),
        Some(format!("LOOPSTART=0 LOOPLENGTH={loop_frames}").as_str())
    );

    let dec_intro = decode_audio_file(&expected_intro_path).expect("decode split intro WAV");
    let dec_split_loop = decode_audio_file(&expected_loop_path).expect("decode split loop WAV");
    assert_eq!(dec_intro.frame_count(), intro_frames);
    assert_eq!(dec_split_loop.frame_count(), loop_frames as usize);

    let margin = (0.025 * sr as f64).round() as usize;
    for ch_idx in 0..audio.channels.len() {
        // Split intro + split loop concatenation must match the single TaggedWav stream identically.
        assert_eq!(
            &dec_intro.channels[ch_idx][..],
            &dec_tagged.channels[ch_idx][..intro_frames],
            "split intro channel {ch_idx} diverged from TaggedWav intro region"
        );
        assert_eq!(
            &dec_split_loop.channels[ch_idx][..],
            &dec_tagged.channels[ch_idx][intro_frames..],
            "split loop channel {ch_idx} diverged from TaggedWav loop region"
        );

        let intro_ch = &dec_intro.channels[ch_idx];
        let loop_ch = &dec_split_loop.channels[ch_idx];
        let mut local_max_step = 0.0f32;
        for w in intro_ch[intro_frames - margin..].windows(2) {
            local_max_step = local_max_step.max((w[1] - w[0]).abs());
        }
        for w in loop_ch[..margin].windows(2) {
            local_max_step = local_max_step.max((w[1] - w[0]).abs());
        }

        let intro_to_loop_step = (loop_ch[0] - intro_ch[intro_frames - 1]).abs();
        let max_allowed_step = (local_max_step * 3.5).max(0.08);
        assert!(
            intro_to_loop_step <= max_allowed_step,
            "Intro->Loop discontinuity on ch {ch_idx}: step={intro_to_loop_step:.5} > {max_allowed_step:.5}"
        );

        let wrap_step = (loop_ch[0] - loop_ch[loop_ch.len() - 1]).abs();
        assert!(
            wrap_step <= 0.08,
            "LoopEnd->LoopStart wrap discontinuity on ch {ch_idx}: step={wrap_step:.5}"
        );
    }
}

fn synth_live_formant_vowel(phase: f64, f0: f64, f1: f64, f2: f64) -> f64 {
    let mut sum = 0.0f64;
    let mut norm = 0.0f64;
    for k in 1..=12 {
        let fk = k as f64 * f0;
        if fk > 3500.0 {
            break;
        }
        let g1 = 1.0 / ((1.0 - (fk / f1).powi(2)).powi(2) + (fk / (6.0 * f1)).powi(2)).sqrt();
        let g2 = 0.7 / ((1.0 - (fk / f2).powi(2)).powi(2) + (fk / (8.0 * f2)).powi(2)).sqrt();
        let amp = (g1 + g2) / k as f64;
        sum += amp * (k as f64 * phase).sin();
        norm += amp;
    }
    sum / norm.max(1.0)
}

#[test]
fn live_instrumental_expressive_leads_have_no_false_vocal_cut_risk() -> Result<(), AppError> {
    use seamforge_core::model::AudioData;
    use std::f64::consts::PI;

    let sr = 44_100u32;
    let dur_sec = 16.0;
    let n = (sr as f64 * dur_sec).round() as usize;
    let cancel = AtomicBool::new(false);

    // 1. EDM supersaw chord + resonant filter sweep over 120 BPM kick/sub.
    let detunes = [-18.0f64, -7.0, 0.0, 8.0, 19.0];
    let chords = [
        [220.0f64, 261.63, 329.63],
        [174.61, 220.0, 261.63],
        [196.0, 246.94, 293.66],
        [164.81, 196.0, 246.94],
    ];
    let mut edm_l = vec![0.0f32; n];
    let mut edm_r = vec![0.0f32; n];
    let mut lp_s = 0.0f64;
    let mut lp_b = 0.0f64;
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let in_beat = t % 0.5;
        let kick = (2.0 * PI * (55.0 + 70.0 * (-in_beat * 35.0).exp()) * in_beat).sin()
            * (-in_beat * 18.0).exp()
            * 0.35;
        let sub = 0.22 * (2.0 * PI * 55.0 * t).sin();
        let chord = chords[((t / 2.0) as usize) % chords.len()];
        let mut saw = 0.0f64;
        for &root in &chord {
            for &ct in &detunes {
                let fc = root * 2.0f64.powf(ct / 1200.0);
                for k in 1..=20 {
                    saw += (2.0 * PI * k as f64 * fc * t).sin() / k as f64;
                }
            }
        }
        let cutoff = 350.0 + 4650.0 * (0.5 - 0.5 * (2.0 * PI * 0.25 * t).cos());
        let g = (2.0 * PI * cutoff / sr as f64).min(0.65);
        let hp = saw * 0.03 - lp_s - 0.45 * lp_b;
        lp_b += g * hp;
        lp_s += g * lp_b;
        let s = (kick + sub + lp_s).clamp(-0.95, 0.95) as f32;
        edm_l[i] = s;
        edm_r[i] = s;
    }

    // 2. Synth portamento lead + bass.
    let lead_notes = [329.63f64, 392.00, 440.00, 349.23];
    let mut lead_ch = vec![0.0f32; n];
    let mut ph = 0.0f64;
    let mut f_cur = lead_notes[0];
    for (i, slot) in lead_ch.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let target = lead_notes[((t / 1.0) as usize) % lead_notes.len()];
        f_cur += (target - f_cur) * (1.0 - (-1.0 / (0.04 * sr as f64)).exp());
        let f_vib = f_cur * 2.0f64.powf((24.0 * (2.0 * PI * 5.2 * t).sin()) / 1200.0);
        ph += 2.0 * PI * f_vib / sr as f64;
        let mut s = 0.0f64;
        for k in 1..=16 {
            s += (k as f64 * ph).sin() / k as f64;
        }
        *slot = (s * 0.22 + 0.18 * (2.0 * PI * 110.0 * t).sin()).clamp(-0.95, 0.95) as f32;
    }

    // 3. Orchestral brass swell.
    let mut brass_ch = vec![0.0f32; n];
    let mut ph_b = 0.0f64;
    for (i, slot) in brass_ch.iter_mut().enumerate() {
        let t = i as f64 / sr as f64;
        let swell = 0.30 + 0.70 * (0.5 - 0.5 * (2.0 * PI * 0.25 * t).cos());
        let f0 = 233.08 * 2.0f64.powf((16.0 * (2.0 * PI * 4.8 * t).sin()) / 1200.0);
        ph_b += 2.0 * PI * f0 / sr as f64;
        let mut s = 0.0f64;
        for k in 1..=16 {
            let roll = 1.0 / (k as f64).powf(1.8 - 0.9 * swell);
            s += roll * (k as f64 * ph_b).sin();
        }
        *slot = (s * swell * 0.22).clamp(-0.95, 0.95) as f32;
    }

    for (name, channels) in [
        ("edm_supersaw_sweep", vec![edm_l, edm_r]),
        ("synth_portamento_lead", vec![lead_ch.clone(), lead_ch]),
        ("brass_swell", vec![brass_ch.clone(), brass_ch]),
    ] {
        let audio = AudioData::from_planar(
            channels,
            sr,
            format!("{name}.wav"),
            format!("{name}.wav"),
            "WAV".to_string(),
            Some(32),
        )?;
        let res = find_musical_loops_with_config(
            &audio,
            &AnalysisConfig::default(),
            &cancel,
            &|_, _| {},
        )?;
        assert!(!res.candidates.is_empty(), "{name}: no candidates");
        for cand in res.candidates.iter().take(4) {
            assert!(
                cand.seam_metrics.vocal_cut_risk <= 0.15,
                "{name}: false vocal_cut_risk={} on candidate #{} ({:.2}..{:.2}s)",
                cand.seam_metrics.vocal_cut_risk,
                cand.id,
                cand.start,
                cand.end
            );
        }
    }
    Ok(())
}

#[test]
fn live_sustained_legato_vocal_avoids_mid_vowel_cuts() -> Result<(), AppError> {
    use seamforge_core::model::AudioData;
    use std::f64::consts::PI;

    let sr = 44_100u32;
    // 24 s sustained legato vocal track: 4-second repeating ambient chord cycle (A minor)
    // with 3.2 s held sung vowels separated by 0.8 s breath pauses (pauses at [3.2..4.0], [7.2..8.0], ...).
    let dur_sec = 24.0;
    let n = (sr as f64 * dur_sec).round() as usize;
    let vowel_cycle: [(f64, f64, f64); 3] = [
        (220.0, 730.0, 1090.0),  // "aaaaah"
        (246.94, 290.0, 2260.0), // "eeeeeh"
        (220.0, 440.0, 880.0),   // "oooooh"
    ];

    let mut ch_l = vec![0.0f32; n];
    let mut ch_r = vec![0.0f32; n];
    let mut ph = 0.0f64;
    let mut rng_state = 0x5EED_CAFE_1234_5678u64;
    let mut next_air = || -> f64 {
        rng_state = rng_state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let u = ((rng_state >> 33) as f64 / (1u64 << 31) as f64) * 2.0 - 1.0;
        u * 0.08
    };
    let (mut air_l, mut air_r) = (0.0f64, 0.0f64);
    for i in 0..n {
        let t = i as f64 / sr as f64;
        let cycle_idx = (t / 4.0).floor() as usize;
        let in_cycle = t - cycle_idx as f64 * 4.0;
        // Slowly evolving chorus-modulated ambient pad + soft uncorrelated air mimics real reverb.
        air_l = 0.90 * air_l + 0.10 * next_air();
        air_r = 0.90 * air_r + 0.10 * next_air();
        let drift_l = 1.8 * (0.41 * t).sin();
        let drift_r = 1.8 * (0.37 * t + 1.1).sin();
        let pad_l = 0.06 * (2.0 * PI * 110.0 * t + drift_l).sin()
            + 0.05 * (2.0 * PI * 164.81 * t + 1.3 * drift_l).sin()
            + 0.04 * (2.0 * PI * 220.0 * t + 1.7 * drift_l).sin()
            + air_l;
        let pad_r = 0.06 * (2.0 * PI * 110.35 * t + drift_r).sin()
            + 0.05 * (2.0 * PI * 165.40 * t + 1.3 * drift_r).sin()
            + 0.04 * (2.0 * PI * 220.60 * t + 1.7 * drift_r).sin()
            + air_r;
        let mut voc = 0.0f64;
        if in_cycle < 3.2 {
            let (base_f0, f1, f2) = vowel_cycle[cycle_idx % vowel_cycle.len()];
            let env = (in_cycle / 0.08).min(1.0) * ((3.2 - in_cycle) / 0.08).min(1.0);
            let f0 = base_f0 * 2.0f64.powf((26.0 * (2.0 * PI * 5.4 * t).sin()) / 1200.0);
            ph += 2.0 * PI * f0 / sr as f64;
            voc = 0.42 * env * synth_live_formant_vowel(ph, f0, f1, f2);
        }
        ch_l[i] = (pad_l + voc).clamp(-0.95, 0.95) as f32;
        ch_r[i] = (pad_r + voc).clamp(-0.95, 0.95) as f32;
    }

    let audio = AudioData::from_planar(
        vec![ch_l, ch_r],
        sr,
        "sustained_legato_vocal.wav".to_string(),
        "sustained_legato_vocal.wav".to_string(),
        "WAV".to_string(),
        Some(32),
    )?;
    let cancel = AtomicBool::new(false);
    let cfg = AnalysisConfig {
        mode: AnalysisMode::Vocal,
        ..Default::default()
    };
    let res = find_musical_loops_with_config(&audio, &cfg, &cancel, &|_, _| {})?;
    assert!(!res.candidates.is_empty());

    let best = &res.candidates[0];
    assert!(
        best.seam_metrics.vocal_cut_risk <= 0.25,
        "Top legato vocal candidate cut mid-vowel: vocal_cut_risk={:.3} ({:.2}..{:.2}s)",
        best.seam_metrics.vocal_cut_risk,
        best.start,
        best.end
    );
    assert!(
        (120.0..=450.0).contains(&best.crossfade_ms) && best.curve == CrossfadeCurve::EqualPower,
        "Sustained legato vocal expected 120..=450 ms EqualPower crossfade, got {:.1} ms {:?}",
        best.crossfade_ms,
        best.curve
    );
    Ok(())
}
