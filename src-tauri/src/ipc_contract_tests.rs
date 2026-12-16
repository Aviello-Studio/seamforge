use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use seamforge_core::audio_io::{ExportMode, ExportResult, WavFormat};
use seamforge_core::dsp::key::{KeyMode, MusicalKey};
use seamforge_core::dsp::{
    AnalysisConfig, AnalysisMode, AnalysisRegime, AnalysisResult, AnalysisStage, BassSource,
    CandidateDiagnostics, CrossfadeCurve, FullLoopConfig, FullLoopRenderParams, FullLoopStrategy,
    FullTrackLoopResult, LoopCandidate, LoopScope, MashupAnalysisResult, MashupCandidate,
    MashupConfig, MashupPreviewData, MashupRenderParams, MashupRole, RenderedLoop, SeamMetrics,
    SeamPreviewData, TransitionAnalysisResult, TransitionCandidate, TransitionConfig,
    TransitionPreviewData, TransitionRenderParams, TransitionStyle,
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

fn snake_to_camel(ident: &str) -> String {
    let mut out = String::with_capacity(ident.len());
    let mut upper_next = false;
    for ch in ident.chars() {
        if ch == '_' {
            upper_next = true;
        } else if upper_next {
            out.extend(ch.to_uppercase());
            upper_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// Extracts all single- or double-quoted string literals from a slice of TypeScript/Rust source.
fn extract_quoted_strings(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = source.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\'' || b == b'"' {
            let quote = b;
            let start = i + 1;
            let mut j = start;
            while j < bytes.len() && bytes[j] != quote {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    j += 2;
                } else {
                    j += 1;
                }
            }
            if j < bytes.len() {
                out.push(source[start..j].to_string());
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Extracts a balanced delimited body (`open`..`close`) starting at the index of `open`.
/// Set `single_quoted_strings` to `false` for Rust source so lifetime tokens like `'_'`
/// are not misread as string quotes.
fn extract_balanced(
    source: &str,
    open: char,
    close: char,
    single_quoted_strings: bool,
) -> Option<(&str, &str)> {
    let mut chars = source.char_indices();
    let (_, first) = chars.next()?;
    if first != open {
        return None;
    }
    let mut depth = 1usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for (idx, ch) in chars {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' => in_quote = Some('"'),
            '\'' if single_quoted_strings => in_quote = Some('\''),
            c if c == open => depth += 1,
            c if c == close => {
                depth -= 1;
                if depth == 0 {
                    return Some((
                        &source[open.len_utf8()..idx],
                        &source[idx + close.len_utf8()..],
                    ));
                }
            }
            _ => {}
        }
    }
    None
}

/// Splits a comma-separated list at top-level commas only (ignoring commas inside `<>`, `()`, `{}`, `[]`).
fn split_top_level_commas(input: &str, single_quoted_strings: bool) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0usize;
    let mut angle = 0usize;
    let mut paren = 0usize;
    let mut brace = 0usize;
    let mut bracket = 0usize;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;

    for (idx, ch) in input.char_indices() {
        if let Some(q) = in_quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' => in_quote = Some('"'),
            '\'' if single_quoted_strings => in_quote = Some('\''),
            '<' => angle += 1,
            '>' => angle = angle.saturating_sub(1),
            '(' => paren += 1,
            ')' => paren = paren.saturating_sub(1),
            '{' => brace += 1,
            '}' => brace = brace.saturating_sub(1),
            '[' => bracket += 1,
            ']' => bracket = bracket.saturating_sub(1),
            ',' if angle == 0 && paren == 0 && brace == 0 && bracket == 0 => {
                parts.push(&input[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&input[start..]);
    parts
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
/// Accepts both single- and double-quoted literals.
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
        let code = trimmed.split("//").next().unwrap_or(trimmed);
        out.extend(extract_quoted_strings(code));
    }
    out.sort();
    out
}

/// Extracts string entries from `const BACKEND_ERROR_KINDS ... = new Set([...])` in `src/api/backend.ts`.
fn ts_backend_error_kinds(source: &str) -> BTreeSet<String> {
    let needle = "const BACKEND_ERROR_KINDS";
    let start = source
        .find(needle)
        .expect("missing BACKEND_ERROR_KINDS in src/api/backend.ts");
    let after = &source[start..];
    let open_bracket = after
        .find('[')
        .expect("missing array literal in BACKEND_ERROR_KINDS");
    let (body, _) = extract_balanced(&after[open_bracket..], '[', ']', true)
        .expect("unterminated array literal in BACKEND_ERROR_KINDS");
    extract_quoted_strings(body).into_iter().collect()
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

/// Parses every `#[tauri::command]` function in `src-tauri/src/commands.rs` and returns
/// `command_name -> set of camelCase IPC parameter names` (excluding `State<...>` and `AppHandle`).
fn rust_command_params(source: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut map = BTreeMap::new();
    let mut cursor = source;
    while let Some(attr_idx) = cursor.find("#[tauri::command]") {
        let after_attr = &cursor[attr_idx + "#[tauri::command]".len()..];
        let fn_idx = after_attr
            .find("fn ")
            .expect("expected `fn` after #[tauri::command]");
        let after_fn = &after_attr[fn_idx + 3..];
        let open_paren = after_fn
            .find('(')
            .expect("expected parameter list in #[tauri::command] fn");
        let cmd_name = after_fn[..open_paren].trim().to_string();
        let (params_body, rest) = extract_balanced(&after_fn[open_paren..], '(', ')', false)
            .expect("unterminated parameter list in #[tauri::command] fn");

        let mut params = BTreeSet::new();
        for raw_param in split_top_level_commas(params_body, false) {
            let trimmed = raw_param.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Some((raw_name, raw_ty)) = trimmed.split_once(':') else {
                continue;
            };
            let ty = raw_ty.trim();
            if ty.starts_with("State<")
                || ty.starts_with("tauri::State<")
                || ty == "AppHandle"
                || ty == "tauri::AppHandle"
            {
                continue;
            }
            let name = raw_name.trim().trim_start_matches("mut ").trim();
            params.insert(snake_to_camel(name));
        }

        let prev = map.insert(cmd_name.clone(), params);
        assert!(prev.is_none(), "duplicate #[tauri::command] `{cmd_name}`");
        cursor = rest;
    }
    map
}

/// Extracts all `invoke('cmd', { ... })` / `invoke<T>('cmd', { ... })` calls from `src/api/backend.ts`
/// as `command_name -> set of argument object keys`.
fn ts_invoked_command_params(source: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut cmds = BTreeMap::new();
    let mut cursor = source;
    while let Some(idx) = cursor.find("invoke") {
        let after = &cursor[idx + 6..];
        let prev_ok = idx == 0
            || (!cursor.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && cursor.as_bytes()[idx - 1] != b'_');
        if prev_ok
            && (after.starts_with('<') || after.starts_with('('))
            && let Some(open_paren) = after.find('(')
            && let Some((call_args, rest)) = extract_balanced(&after[open_paren..], '(', ')', true)
        {
            let parts = split_top_level_commas(call_args, true);
            let cmd_literal = parts.first().copied().unwrap_or("").trim();
            let quoted = extract_quoted_strings(cmd_literal);
            if let Some(cmd_name) = quoted.into_iter().next() {
                let mut arg_keys = BTreeSet::new();
                if let Some(second_arg) = parts.get(1).map(|s| s.trim())
                    && let Some((obj_body, _)) = extract_balanced(second_arg, '{', '}', true)
                {
                    for raw_prop in split_top_level_commas(obj_body, true) {
                        let prop = raw_prop.split("//").next().unwrap_or(raw_prop).trim();
                        if prop.is_empty() {
                            continue;
                        }
                        let key = prop
                            .split(':')
                            .next()
                            .unwrap_or("")
                            .trim()
                            .trim_matches(|c| c == '\'' || c == '"');
                        if !key.is_empty() {
                            arg_keys.insert(key.to_string());
                        }
                    }
                }
                cmds.insert(cmd_name, arg_keys);
                cursor = rest;
                continue;
            }
        }
        cursor = after;
    }
    cmds
}

/// Extracts event channel names passed to `.emit("...", ...)` in `src-tauri/src/commands.rs`.
fn rust_emitted_events(source: &str) -> BTreeSet<String> {
    let mut events = BTreeSet::new();
    let mut cursor = source;
    while let Some(idx) = cursor.find(".emit(") {
        let after = &cursor[idx + ".emit".len()..];
        if let Some((args, rest)) = extract_balanced(after, '(', ')', false) {
            if let Some(first_arg) = split_top_level_commas(args, false).first()
                && let Some(name) = extract_quoted_strings(first_arg).into_iter().next()
            {
                events.insert(name);
            }
            cursor = rest;
        } else {
            cursor = after;
        }
    }
    events
}

/// Extracts event channel names passed to `listen('...', ...)` / `listen<T>('...', ...)` in `src/api/backend.ts`.
fn ts_listened_events(source: &str) -> BTreeSet<String> {
    let mut events = BTreeSet::new();
    let mut cursor = source;
    while let Some(idx) = cursor.find("listen") {
        let after = &cursor[idx + "listen".len()..];
        let prev_ok = idx == 0
            || (!cursor.as_bytes()[idx - 1].is_ascii_alphanumeric()
                && cursor.as_bytes()[idx - 1] != b'_');
        if prev_ok
            && (after.starts_with('<') || after.starts_with('('))
            && let Some(open_paren) = after.find('(')
            && let Some((args, rest)) = extract_balanced(&after[open_paren..], '(', ')', true)
        {
            if let Some(first_arg) = split_top_level_commas(args, true).first()
                && let Some(name) = extract_quoted_strings(first_arg).into_iter().next()
            {
                events.insert(name);
            }
            cursor = rest;
            continue;
        }
        cursor = after;
    }
    events
}

// Exhaustive enum helpers: adding a variant to any IPC enum causes a compile error here
// until the variant is added to both the match arm and the contract test list.
fn all_crossfade_curves() -> Vec<CrossfadeCurve> {
    let variants = vec![CrossfadeCurve::ConstantGain, CrossfadeCurve::EqualPower];
    for &v in &variants {
        match v {
            CrossfadeCurve::ConstantGain | CrossfadeCurve::EqualPower => {}
        }
    }
    variants
}

fn all_analysis_regimes() -> Vec<AnalysisRegime> {
    let variants = vec![
        AnalysisRegime::Metered,
        AnalysisRegime::ElasticRubato,
        AnalysisRegime::BeatlessContinuous,
    ];
    for &v in &variants {
        match v {
            AnalysisRegime::Metered
            | AnalysisRegime::ElasticRubato
            | AnalysisRegime::BeatlessContinuous => {}
        }
    }
    variants
}

fn all_analysis_stages() -> Vec<AnalysisStage> {
    let variants = vec![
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
    ];
    for &v in &variants {
        match v {
            AnalysisStage::Preparing
            | AnalysisStage::Features
            | AnalysisStage::Hpss
            | AnalysisStage::ChromaVocal
            | AnalysisStage::Tempo
            | AnalysisStage::Candidates
            | AnalysisStage::SeamAlign
            | AnalysisStage::Ranking
            | AnalysisStage::Rendering
            | AnalysisStage::Done => {}
        }
    }
    variants
}

fn all_analysis_modes() -> Vec<AnalysisMode> {
    let variants = vec![
        AnalysisMode::Auto,
        AnalysisMode::Rhythmic,
        AnalysisMode::Vocal,
        AnalysisMode::Ambient,
    ];
    for &v in &variants {
        match v {
            AnalysisMode::Auto
            | AnalysisMode::Rhythmic
            | AnalysisMode::Vocal
            | AnalysisMode::Ambient => {}
        }
    }
    variants
}

fn all_wav_formats() -> Vec<WavFormat> {
    let variants = vec![WavFormat::Pcm16, WavFormat::Pcm24, WavFormat::Float32];
    for &v in &variants {
        match v {
            WavFormat::Pcm16 | WavFormat::Pcm24 | WavFormat::Float32 => {}
        }
    }
    variants
}

fn all_export_modes() -> Vec<ExportMode> {
    let variants = vec![
        ExportMode::LoopOnly,
        ExportMode::TaggedWav,
        ExportMode::SplitIntroLoop,
    ];
    for &v in &variants {
        match v {
            ExportMode::LoopOnly | ExportMode::TaggedWav | ExportMode::SplitIntroLoop => {}
        }
    }
    variants
}

fn all_playback_modes() -> Vec<PlaybackMode> {
    let variants = vec![PlaybackMode::Idle, PlaybackMode::Loop, PlaybackMode::Trim];
    for &v in &variants {
        match v {
            PlaybackMode::Idle | PlaybackMode::Loop | PlaybackMode::Trim => {}
        }
    }
    variants
}

fn all_key_modes() -> Vec<KeyMode> {
    let variants = vec![KeyMode::Major, KeyMode::Minor];
    for &v in &variants {
        match v {
            KeyMode::Major | KeyMode::Minor => {}
        }
    }
    variants
}

fn all_loop_scopes() -> Vec<LoopScope> {
    let variants = vec![LoopScope::Section, LoopScope::FullTrack];
    for &v in &variants {
        match v {
            LoopScope::Section | LoopScope::FullTrack => {}
        }
    }
    variants
}

fn all_full_loop_strategies() -> Vec<FullLoopStrategy> {
    let variants = vec![FullLoopStrategy::EdgeWrap, FullLoopStrategy::TailFoldback];
    for &v in &variants {
        match v {
            FullLoopStrategy::EdgeWrap | FullLoopStrategy::TailFoldback => {}
        }
    }
    variants
}

fn all_transition_styles() -> Vec<TransitionStyle> {
    let variants = vec![
        TransitionStyle::EqBassSwap,
        TransitionStyle::SmoothCrossfade,
        TransitionStyle::FilterSweep,
        TransitionStyle::EchoOut,
    ];
    for &v in &variants {
        match v {
            TransitionStyle::EqBassSwap
            | TransitionStyle::SmoothCrossfade
            | TransitionStyle::FilterSweep
            | TransitionStyle::EchoOut => {}
        }
    }
    variants
}

fn all_mashup_roles() -> Vec<MashupRole> {
    let variants = vec![
        MashupRole::ABeatBVocal,
        MashupRole::BBeatAVocal,
        MashupRole::HarmonicBlend,
        MashupRole::Custom,
    ];
    for &v in &variants {
        match v {
            MashupRole::ABeatBVocal
            | MashupRole::BBeatAVocal
            | MashupRole::HarmonicBlend
            | MashupRole::Custom => {}
        }
    }
    variants
}

fn all_bass_sources() -> Vec<BassSource> {
    let variants = vec![
        BassSource::Auto,
        BassSource::TrackA,
        BassSource::TrackB,
        BassSource::Both,
    ];
    for &v in &variants {
        match v {
            BassSource::Auto | BassSource::TrackA | BassSource::TrackB | BassSource::Both => {}
        }
    }
    variants
}

fn all_app_errors() -> Vec<AppError> {
    let variants = vec![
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
    ];
    for err in &variants {
        match err {
            AppError::Io(_)
            | AppError::Decode(_)
            | AppError::NoAudioLoaded
            | AppError::NoPendingAudio
            | AppError::NoLoopRendered
            | AppError::InvalidRange(_)
            | AppError::Encode(_)
            | AppError::AudioDevice(_)
            | AppError::Cancelled
            | AppError::Internal(_) => {}
        }
    }
    variants
}

/// Cross-language contract guard: reads `src/api/types.ts` and `src/api/backend.ts` directly
/// and verifies every Rust DTO field set, wire enum union, error kind set, event channel,
/// registered IPC command, and command parameter map stays in exact lockstep with TypeScript.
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

    let key = MusicalKey::new(0, KeyMode::Minor, 0.9);
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&key).unwrap()),
        ts_interface_fields(&types_ts, "MusicalKey")
    );

    assert_eq!(
        sorted_json_keys(&serde_json::to_value(FullLoopConfig::default()).unwrap()),
        ts_interface_fields(&types_ts, "FullLoopConfig")
    );
    let full_render = FullLoopRenderParams {
        strategy: FullLoopStrategy::EdgeWrap,
        start_sec: 0.0,
        end_sec: 1.0,
        crossfade_ms: 40.0,
        curve: CrossfadeCurve::EqualPower,
        tail_ms: 2000.0,
        micro_stretch_ratio: 1.0,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(full_render).unwrap()),
        ts_interface_fields(&types_ts, "FullLoopRenderParams")
    );
    let full_result = FullTrackLoopResult {
        bpm: Some(120.0),
        beats_per_bar: Some(4),
        beat_times: vec![0.5],
        downbeat_offset: 0,
        regime: AnalysisRegime::Metered,
        key: key.clone(),
        duration_sec: 1.0,
        sample_rate: 48_000,
        active_start_sec: 0.0,
        active_end_sec: 1.0,
        candidates: vec![],
        recommended_micro_stretch: 1.0,
        recommended_tail_ms: 2000.0,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&full_result).unwrap()),
        ts_interface_fields(&types_ts, "FullTrackLoopResult")
    );

    assert_eq!(
        sorted_json_keys(&serde_json::to_value(TransitionConfig::default()).unwrap()),
        ts_interface_fields(&types_ts, "TransitionConfig")
    );
    let trans_cand = TransitionCandidate {
        id: 1,
        exit_a_sec: 10.0,
        entry_b_sec: 0.0,
        overlap_sec: 4.0,
        overlap_bars: 8,
        style: TransitionStyle::EqBassSwap,
        target_bpm: Some(124.0),
        speed_ratio_b: 1.0,
        pitch_shift_b: 0,
        confidence: 90.0,
        harmonic_compatibility: 0.9,
        camelot_distance: 0,
        vocal_clash_risk: 0.1,
        tempo_match_score: 0.95,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&trans_cand).unwrap()),
        ts_interface_fields(&types_ts, "TransitionCandidate")
    );
    let trans_analysis = TransitionAnalysisResult {
        bpm_a: Some(124.0),
        bpm_b: Some(128.0),
        key_a: key.clone(),
        key_b: key.clone(),
        camelot_distance: 0,
        recommended_pitch_shift_b: 0,
        duration_a_sec: 18.0,
        duration_b_sec: 18.0,
        beat_times_a: vec![0.5],
        beat_times_b: vec![0.5],
        candidates: vec![trans_cand],
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&trans_analysis).unwrap()),
        ts_interface_fields(&types_ts, "TransitionAnalysisResult")
    );
    let trans_render = TransitionRenderParams {
        exit_a_sec: 10.0,
        entry_b_sec: 0.0,
        overlap_sec: 4.0,
        style: TransitionStyle::EqBassSwap,
        enable_tempo_ramp: true,
        pitch_shift_b: 0,
        target_bpm: Some(124.0),
        bpm_a: Some(124.0),
        bpm_b: Some(128.0),
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(trans_render).unwrap()),
        ts_interface_fields(&types_ts, "TransitionRenderParams")
    );
    let trans_preview = TransitionPreviewData {
        curve_a_low: vec![1.0],
        curve_b_low: vec![0.0],
        curve_a_mid_high: vec![1.0],
        curve_b_mid_high: vec![0.0],
        transition_start_sec: 10.0,
        transition_end_sec: 14.0,
        total_duration_sec: 28.0,
        loudness_gain_b_db: 0.0,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&trans_preview).unwrap()),
        ts_interface_fields(&types_ts, "TransitionPreviewData")
    );

    assert_eq!(
        sorted_json_keys(&serde_json::to_value(MashupConfig::default()).unwrap()),
        ts_interface_fields(&types_ts, "MashupConfig")
    );
    let mash_cand = MashupCandidate {
        id: 1,
        role: MashupRole::ABeatBVocal,
        target_bpm: 120.0,
        speed_ratio_a: 1.0,
        speed_ratio_b: 1.0,
        pitch_shift_a: 0,
        pitch_shift_b: 0,
        offset_b_sec: 0.0,
        offset_bars_b: 0,
        mashability: 88.0,
        harmonic_score: 0.9,
        rhythm_score: 0.9,
        spectral_balance: 0.8,
        vocal_clash_risk: 0.1,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&mash_cand).unwrap()),
        ts_interface_fields(&types_ts, "MashupCandidate")
    );
    let mash_analysis = MashupAnalysisResult {
        bpm_a: Some(120.0),
        bpm_b: Some(128.0),
        key_a: key.clone(),
        key_b: key,
        camelot_distance: 0,
        duration_a_sec: 18.0,
        duration_b_sec: 18.0,
        candidates: vec![mash_cand],
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&mash_analysis).unwrap()),
        ts_interface_fields(&types_ts, "MashupAnalysisResult")
    );
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(MashupRenderParams::default()).unwrap()),
        ts_interface_fields(&types_ts, "MashupRenderParams")
    );
    let mash_preview = MashupPreviewData {
        energy_a: vec![0.5],
        energy_b: vec![0.5],
        ducking_curve: vec![0.0],
        total_duration_sec: 18.0,
        effective_bpm: 120.0,
        loudness_gain_a_db: 0.0,
        loudness_gain_b_db: 0.0,
    };
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(&mash_preview).unwrap()),
        ts_interface_fields(&types_ts, "MashupPreviewData")
    );

    // Verify wire enum unions against src/api/types.ts using exhaustive variant lists.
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
        all_crossfade_curves()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "AnalysisRegime",
        all_analysis_regimes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "AnalysisStageKey",
        all_analysis_stages()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "AnalysisMode",
        all_analysis_modes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "WavFormat",
        all_wav_formats()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "ExportMode",
        all_export_modes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "PlaybackMode",
        all_playback_modes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "KeyMode",
        all_key_modes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "LoopScope",
        all_loop_scopes()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "FullLoopStrategy",
        all_full_loop_strategies()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "TransitionStyle",
        all_transition_styles()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "MashupRole",
        all_mashup_roles()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );
    check_union(
        "BassSource",
        all_bass_sources()
            .into_iter()
            .map(|v| serialize_enum(serde_json::to_value(v).unwrap()))
            .collect(),
    );

    let rust_error_kinds: BTreeSet<String> = all_app_errors()
        .into_iter()
        .map(|err| {
            let serialized = serde_json::to_value(&err)
                .unwrap()
                .get("kind")
                .unwrap()
                .as_str()
                .unwrap()
                .to_string();
            assert_eq!(serialized, err.kind());
            serialized
        })
        .collect();
    check_union(
        "BackendErrorKind",
        rust_error_kinds.iter().cloned().collect(),
    );
    assert_eq!(
        rust_error_kinds,
        ts_backend_error_kinds(&backend_ts),
        "BACKEND_ERROR_KINDS in src/api/backend.ts drifted from Rust AppError::kind()"
    );

    // Verify every Tauri IPC command registered in Rust matches src/api/backend.ts
    // AND every command's camelCase parameter keys stay in exact lockstep.
    let commands_src = format!(
        "{}\n{}",
        include_str!("commands/mod.rs"),
        include_str!("commands/mix_commands.rs")
    );
    let registered = rust_registered_commands(include_str!("lib.rs"));
    let rust_params = rust_command_params(&commands_src);
    let ts_params = ts_invoked_command_params(&backend_ts);

    let rust_cmd_names: BTreeSet<String> = rust_params.keys().cloned().collect();
    let ts_cmd_names: BTreeSet<String> = ts_params.keys().cloned().collect();
    assert_eq!(
        registered, rust_cmd_names,
        "registered Tauri commands in src-tauri/src/lib.rs drifted from #[tauri::command] fns in commands/"
    );
    assert_eq!(
        registered, ts_cmd_names,
        "registered Tauri commands in src-tauri/src/lib.rs drifted from invoke() calls in src/api/backend.ts"
    );
    assert_eq!(
        rust_params, ts_params,
        "IPC command parameter keys in src-tauri/src/commands/ drifted from invoke() payloads in src/api/backend.ts"
    );

    // Verify emitted event channel names match frontend listen() subscriptions.
    let emitted = rust_emitted_events(&commands_src);
    let listened = ts_listened_events(&backend_ts);
    assert!(
        emitted.contains("analysis-progress"),
        "expected commands/ to emit `analysis-progress`"
    );
    assert_eq!(
        emitted, listened,
        "Tauri event channels in src-tauri/src/commands/ drifted from listen() calls in src/api/backend.ts"
    );
}

#[test]
fn rendered_loop_meta_serializes_expected_camel_case_keys() {
    let rendered = RenderedLoop {
        channels: vec![vec![0.0f32; 16], vec![0.0f32; 16]],
        sample_rate: 48_000,
        duration: 16.0 / 48_000.0,
        source_start_sec: 1.0,
        source_end_sec: 1.0 + 16.0 / 48_000.0,
        fade_samples: 4,
    };
    let meta = rendered.meta();
    assert_eq!(
        sorted_json_keys(&serde_json::to_value(meta).unwrap()),
        vec![
            "duration",
            "fadeSamples",
            "frameCount",
            "numChannels",
            "sampleRate",
            "sourceEndSec",
            "sourceStartSec",
        ]
    );
}

#[test]
fn ts_string_union_supports_single_and_double_quotes() {
    let mixed = r#"
export type MixedUnion =
  | 'alpha'
  | "beta"
  | 'gamma'
"#;
    assert_eq!(
        ts_string_union(mixed, "MixedUnion"),
        vec!["alpha", "beta", "gamma"]
    );
}
