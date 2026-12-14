#![deny(unsafe_code)]

mod commands;
pub(crate) mod decode;
pub mod playback;
mod runtime;

use tauri::{Manager, RunEvent};

use crate::runtime::AppState;

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::load_audio,
            commands::apply_trim,
            commands::cancel_trim,
            commands::clear_audio,
            commands::analyze_loops,
            commands::cancel_analysis,
            commands::update_loop_params,
            commands::preview_seam_params,
            commands::snap_to_zero_crossing,
            commands::play_loop,
            commands::audition_seam,
            commands::play_trim_preview,
            commands::pause_playback,
            commands::seek_playback,
            commands::get_playback_state,
            commands::set_playback_volume,
            commands::export_loop,
        ])
        .build(tauri::generate_context!())
        .expect("error while building SeamForge application");

    let _ = app.run_return(|app_handle, event| match event {
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { .. },
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
        }
        RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Destroyed,
            ..
        } if label == "main" => {
            app_handle.state::<AppState>().shutdown();
            #[cfg(target_os = "macos")]
            app_handle.exit(0);
        }
        RunEvent::Exit => {
            app_handle.state::<AppState>().shutdown();
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use seamforge_core::audio_io::{ExportMode, ExportResult, WavFormat};
    use seamforge_core::dsp::{
        AnalysisConfig, AnalysisMode, AnalysisRegime, AnalysisResult, AnalysisStage,
        CandidateDiagnostics, CrossfadeCurve, LoopCandidate, SeamMetrics, SeamPreviewData,
    };
    use seamforge_core::error::AppError;
    use seamforge_core::model::AudioData;

    use crate::commands::AnalysisProgressEvent;
    use crate::playback::{PlaybackMode, PlaybackState};

    fn sorted_json_keys(value: &serde_json::Value) -> Vec<String> {
        let mut keys: Vec<String> = value
            .as_object()
            .expect("DTO must serialize as a JSON object")
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    }

    fn read_frontend_file(rel_path: &str) -> String {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(rel_path);
        std::fs::read_to_string(&path)
            .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
    }

    /// Extracts sorted field names from `export interface <name> { ... }` in `src/api/types.ts`.
    fn ts_interface_fields(source: &str, name: &str) -> Vec<String> {
        let needle = format!("export interface {name} {{");
        let start = source
            .find(&needle)
            .unwrap_or_else(|| panic!("missing TS interface {name}"))
            + needle.len();
        let mut fields = Vec::new();
        let mut terminated = false;
        for line in source[start..].lines() {
            let trimmed = line.trim();
            if trimmed == "}" {
                terminated = true;
                break;
            }
            if trimmed.is_empty() || trimmed.starts_with("//") {
                continue;
            }
            if let Some(field) = trimmed.split(':').next() {
                let clean = field.trim().trim_end_matches('?');
                if !clean.is_empty() {
                    fields.push(clean.to_string());
                }
            }
        }
        assert!(terminated, "unterminated TS interface {name}");
        fields.sort();
        fields
    }

    /// Extracts sorted string-literal members from `export type <name> = ...` in `src/api/types.ts`.
    fn ts_string_union(source: &str, name: &str) -> Vec<String> {
        let needle = format!("export type {name} =");
        let start = source
            .find(&needle)
            .unwrap_or_else(|| panic!("missing TS type {name}"))
            + needle.len();
        let rest = &source[start..];
        let mut out = Vec::new();
        for line in rest.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("export ") {
                break;
            }
            if trimmed.is_empty() && !out.is_empty() {
                break;
            }
            let mut cursor = trimmed;
            while let Some(open) = cursor.find('\'') {
                let after = &cursor[open + 1..];
                let Some(close) = after.find('\'') else {
                    break;
                };
                out.push(after[..close].to_string());
                cursor = &after[close + 1..];
            }
        }
        out.sort();
        out
    }

    /// Extracts command names registered in `tauri::generate_handler![...]` in `src-tauri/src/lib.rs`.
    fn rust_registered_commands(source: &str) -> BTreeSet<String> {
        let needle = "tauri::generate_handler![";
        let start = source
            .find(needle)
            .expect("missing tauri::generate_handler![ in lib.rs")
            + needle.len();
        let rest = &source[start..];
        let end = rest
            .find(']')
            .expect("unterminated tauri::generate_handler![ in lib.rs");
        rest[..end]
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with("//"))
            .map(|line| {
                line.trim_end_matches(',')
                    .rsplit("::")
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .filter(|name| !name.is_empty())
            .collect()
    }

    /// Extracts all command names passed to `invoke('cmd'` or `invoke<...>('cmd'` in `src/api/backend.ts`.
    fn ts_invoked_commands(source: &str) -> BTreeSet<String> {
        let mut cmds = BTreeSet::new();
        let mut cursor = source;
        while let Some(idx) = cursor.find("invoke") {
            let after = &cursor[idx + 6..];
            let prev_ok = idx == 0
                || !cursor.as_bytes()[idx - 1].is_ascii_alphanumeric()
                    && cursor.as_bytes()[idx - 1] != b'_';
            if prev_ok
                && (after.starts_with('<') || after.starts_with('('))
                && let Some(open_paren) = after.find('(')
            {
                let arg_start = after[open_paren + 1..].trim_start();
                if let Some(quote) = arg_start
                    .bytes()
                    .next()
                    .filter(|&b| b == b'\'' || b == b'"')
                {
                    let rest = &arg_start[1..];
                    if let Some(close_quote) = rest.find(quote as char) {
                        cmds.insert(rest[..close_quote].to_string());
                        cursor = &rest[close_quote + 1..];
                        continue;
                    }
                }
            }
            cursor = after;
        }
        cmds
    }

    /// Cross-language contract guard: reads `src/api/types.ts` and `src/api/backend.ts` directly
    /// and verifies every Rust DTO field set, wire enum union, and registered IPC command matches
    /// the TypeScript frontend contract verbatim.
    #[test]
    fn rust_and_typescript_ipc_contracts_stay_in_exact_lockstep() {
        let types_ts = read_frontend_file("src/api/types.ts");
        let backend_ts = read_frontend_file("src/api/backend.ts");

        let summary = AudioData {
            channels: vec![vec![0.0f32; 8]],
            sample_rate: 48_000,
            duration: 8.0 / 48_000.0,
            file_name: "t.wav".to_string(),
            file_path: "t.wav".to_string(),
            bit_depth: Some(16),
            format_label: "WAV".to_string(),
        }
        .summary(4);
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&summary).unwrap()),
            ts_interface_fields(&types_ts, "AudioSummary")
        );

        let export = ExportResult {
            files: vec!["loop.wav".to_string()],
            loop_start_sample: 0,
            loop_length_samples: 8,
            sample_rate: 48_000,
        };
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&export).unwrap()),
            ts_interface_fields(&types_ts, "ExportResult")
        );

        let candidate = LoopCandidate {
            id: 1,
            start: 0.0,
            end: 1.0,
            loop_duration: 1.0,
            confidence: 90,
            crossfade_ms: 40.0,
            curve: CrossfadeCurve::EqualPower,
            bars: Some(4),
            diagnostics: CandidateDiagnostics {
                harmony: 0.5,
                recurrence: 0.5,
                rhythm: 0.5,
                phase: 0.5,
                timbre: 0.5,
            },
            seam_metrics: SeamMetrics::default(),
            bar_phase: 0,
        };
        let candidate_val = serde_json::to_value(&candidate).unwrap();
        assert_eq!(
            sorted_json_keys(&candidate_val),
            ts_interface_fields(&types_ts, "LoopCandidate")
        );
        assert_eq!(
            sorted_json_keys(candidate_val.get("diagnostics").unwrap()),
            ts_interface_fields(&types_ts, "CandidateDiagnostics")
        );
        assert_eq!(
            sorted_json_keys(candidate_val.get("seamMetrics").unwrap()),
            ts_interface_fields(&types_ts, "SeamMetrics")
        );

        let analysis = AnalysisResult {
            bpm: 120.0,
            beats_per_bar: 4,
            beat_times: vec![0.5],
            candidates: vec![candidate],
            downbeat_offset: 0,
            regime: AnalysisRegime::Metered,
            meter_confidence: 0.9,
            bpm_confidence: 0.9,
            duration_sec: 1.0,
            sample_rate: 48_000,
        };
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&analysis).unwrap()),
            ts_interface_fields(&types_ts, "AnalysisResult")
        );

        let config = AnalysisConfig::default();
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(config).unwrap()),
            ts_interface_fields(&types_ts, "AnalysisConfig")
        );

        let preview = SeamPreviewData {
            tail: vec![0.0],
            head: vec![0.0],
            blended: vec![0.0],
            crossfade_start_ratio: 0.2,
            crossfade_end_ratio: 0.8,
            phase_correlation: 0.9,
            seam_continuity: 0.9,
            loop_duration: 1.0,
        };
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&preview).unwrap()),
            ts_interface_fields(&types_ts, "SeamPreviewData")
        );

        let playback = PlaybackState {
            playing: false,
            mode: PlaybackMode::Idle,
            position_sec: 0.0,
            loop_offset_sec: 0.0,
            loop_duration_sec: 0.0,
            audio_available: true,
            audio_error: None,
        };
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&playback).unwrap()),
            ts_interface_fields(&types_ts, "PlaybackState")
        );

        let progress = AnalysisProgressEvent {
            progress: 0.5,
            stage: AnalysisStage::Features,
        };
        assert_eq!(
            sorted_json_keys(&serde_json::to_value(&progress).unwrap()),
            ts_interface_fields(&types_ts, "AnalysisProgressEvent")
        );

        // Verify wire enum unions against src/api/types.ts.
        let serialize_enum = |v: serde_json::Value| v.as_str().unwrap().to_string();
        let check_union = |ts_name: &str, mut rust_vals: Vec<String>| {
            rust_vals.sort();
            rust_vals.dedup();
            assert_eq!(
                rust_vals,
                ts_string_union(&types_ts, ts_name),
                "wire enum {ts_name} drifted from src/api/types.ts"
            );
        };

        check_union(
            "CrossfadeCurve",
            [CrossfadeCurve::ConstantGain, CrossfadeCurve::EqualPower]
                .into_iter()
                .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
                .collect(),
        );
        check_union(
            "AnalysisRegime",
            [
                AnalysisRegime::Metered,
                AnalysisRegime::ElasticRubato,
                AnalysisRegime::BeatlessContinuous,
            ]
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
        );
        check_union(
            "AnalysisStageKey",
            [
                AnalysisStage::Preparing,
                AnalysisStage::Features,
                AnalysisStage::Hpss,
                AnalysisStage::ChromaVocal,
                AnalysisStage::Tempo,
                AnalysisStage::Candidates,
                AnalysisStage::SeamAlign,
                AnalysisStage::Ranking,
                AnalysisStage::Rendering,
                AnalysisStage::Done,
            ]
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
        );
        check_union(
            "AnalysisMode",
            [
                AnalysisMode::Auto,
                AnalysisMode::Rhythmic,
                AnalysisMode::Vocal,
                AnalysisMode::Ambient,
            ]
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
        );
        check_union(
            "WavFormat",
            [WavFormat::Pcm16, WavFormat::Pcm24, WavFormat::Float32]
                .into_iter()
                .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
                .collect(),
        );
        check_union(
            "ExportMode",
            [
                ExportMode::LoopOnly,
                ExportMode::TaggedWav,
                ExportMode::SplitIntroLoop,
            ]
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
        );
        check_union(
            "PlaybackMode",
            [PlaybackMode::Idle, PlaybackMode::Loop, PlaybackMode::Trim]
                .into_iter()
                .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
                .collect(),
        );
        check_union(
            "BackendErrorKind",
            [
                AppError::Io(std::io::Error::other("x")),
                AppError::Decode("x".into()),
                AppError::NoAudioLoaded,
                AppError::NoPendingAudio,
                AppError::NoLoopRendered,
                AppError::InvalidRange("x".into()),
                AppError::Encode("x".into()),
                AppError::AudioDevice("x".into()),
                AppError::Cancelled,
                AppError::Internal("x".into()),
            ]
            .into_iter()
            .map(|err| {
                serde_json::to_value(&err)
                    .unwrap()
                    .get("kind")
                    .unwrap()
                    .as_str()
                    .unwrap()
                    .to_string()
            })
            .collect(),
        );

        // Verify every Tauri IPC command registered in Rust matches src/api/backend.ts.
        let registered = rust_registered_commands(include_str!("lib.rs"));
        let invoked = ts_invoked_commands(&backend_ts);
        assert_eq!(
            registered, invoked,
            "registered Tauri commands in src-tauri/src/lib.rs drifted from invoke() calls in src/api/backend.ts"
        );
    }
}
