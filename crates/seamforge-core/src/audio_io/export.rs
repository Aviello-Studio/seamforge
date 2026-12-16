use std::borrow::Cow;
use std::path::{Path, PathBuf};

use super::riff_meta::append_wav_loop_metadata_bytes;
use super::wav_encode::{export_wav_bytes, export_wav_with_optional_tags};
use super::{ExportMode, ExportResult, WavFormat};
use crate::dsp::RenderedLoop;
use crate::error::AppError;
use crate::model::{AudioData, finite_or_zero, validate_uniform_channels};

fn clean_split_export_stem(file_name: &str) -> &str {
    let raw_stem = match file_name.rfind('.') {
        Some(dot_idx) => &file_name[..dot_idx],
        None => file_name,
    };

    const SUFFIXES: [&str; 4] = ["-seamless", "-loop", "_seamless", "_loop"];
    let mut stem = raw_stem;
    while let Some(next) = SUFFIXES.iter().find_map(|suffix| {
        stem.len()
            .checked_sub(suffix.len())
            .filter(|&cut| stem.is_char_boundary(cut) && stem[cut..].eq_ignore_ascii_case(suffix))
            .map(|cut| &stem[..cut])
    }) {
        stem = next;
    }

    if stem.is_empty() || stem.trim_matches('.').is_empty() {
        "audio"
    } else {
        stem
    }
}

pub fn derive_split_export_names(base_name: &str) -> (String, String) {
    let file_name = base_name
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or("");
    let clean_stem = clean_split_export_stem(file_name);
    (
        format!("{clean_stem}-intro.wav"),
        format!("{clean_stem}-loop.wav"),
    )
}

pub fn derive_split_export_paths(base_path: &Path) -> (PathBuf, PathBuf) {
    let file_name = base_path.file_name().and_then(|s| s.to_str()).unwrap_or("");
    let (intro_name, loop_name) = derive_split_export_names(file_name);

    match base_path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => {
            (parent.join(intro_name), parent.join(loop_name))
        }
        _ => (PathBuf::from(intro_name), PathBuf::from(loop_name)),
    }
}

fn resolve_export_intro<'a>(
    active: Option<&'a AudioData>,
    rendered: &RenderedLoop,
) -> Option<(&'a AudioData, usize)> {
    let active = active?;
    if active.sample_rate != rendered.sample_rate
        || active.channels.len() != rendered.channels.len()
        || active.frame_count() == 0
        || !rendered.source_start_sec.is_finite()
    {
        return None;
    }
    let active_frames = active.frame_count();
    let sr = rendered.sample_rate as f64;
    let start_idx = ((rendered.source_start_sec.max(0.0) * sr).round() as usize).min(active_frames);
    if start_idx == 0 {
        return None;
    }
    // RenderedLoop starts at start_idx + fade_samples so the loop tail blends into the head.
    // Ending the intro at the same frame keeps both intro-to-loop and wraparound continuous.
    let loop_start_frame = start_idx
        .saturating_add(rendered.fade_samples)
        .min(active_frames);
    (loop_start_frame > 0).then_some((active, loop_start_frame))
}

fn build_intro_channels(
    active: &AudioData,
    rendered: &RenderedLoop,
    loop_start_frame: usize,
) -> Vec<Vec<f32>> {
    let sr = active.sample_rate.max(1) as usize;
    let ramp_max = (sr / 100).clamp(16, 512);
    active
        .channels
        .iter()
        .enumerate()
        .map(|(ci, ch)| {
            let mut intro: Vec<f32> = ch[..loop_start_frame]
                .iter()
                .map(|&v| finite_or_zero(v))
                .collect();

            if loop_start_frame < ch.len() && !rendered.channels[ci].is_empty() {
                let src_next = finite_or_zero(ch[loop_start_frame]);
                let loop_first = finite_or_zero(rendered.channels[ci][0]);
                let dc_delta = loop_first - src_next;
                if dc_delta.abs() > 1e-5 {
                    let ramp_len = intro.len().min(ramp_max);
                    let ramp_start = intro.len() - ramp_len;
                    for (k, sample) in intro[ramp_start..].iter_mut().enumerate() {
                        let t = (k + 1) as f32 / (ramp_len + 1) as f32;
                        let w = 0.5 - 0.5 * (std::f32::consts::PI * t).cos();
                        *sample = (*sample + dc_delta * w).clamp(-1.0, 1.0);
                    }
                }
            }
            intro
        })
        .collect()
}

enum PreparedExportKind<'a> {
    SingleTagged {
        channels: Cow<'a, [Vec<f32>]>,
        loop_start_sample: u64,
    },
    Split {
        intro_channels: Option<Vec<Vec<f32>>>,
        loop_channels: &'a [Vec<f32>],
        loop_start_sample: u64,
    },
}

struct PreparedExport<'a> {
    kind: PreparedExportKind<'a>,
    loop_length_samples: u64,
    sample_rate: u32,
}

fn prepare_loop_export<'a>(
    active: Option<&'a AudioData>,
    rendered: &'a RenderedLoop,
    mode: ExportMode,
) -> Result<PreparedExport<'a>, AppError> {
    let loop_channels = rendered.channels.as_slice();
    let sample_rate = rendered.sample_rate;
    let loop_frames = validate_uniform_channels(loop_channels)?;
    if let Some(active_audio) = active {
        validate_uniform_channels(&active_audio.channels)?;
    }

    if loop_channels.is_empty() || loop_frames == 0 || sample_rate == 0 {
        return Err(AppError::Encode("No audio data to export".to_string()));
    }

    let intro_source = resolve_export_intro(active, rendered);
    let loop_len = loop_frames as u64;

    let kind = match (mode, intro_source) {
        (ExportMode::LoopOnly, _) | (ExportMode::TaggedWav, None) => {
            PreparedExportKind::SingleTagged {
                channels: Cow::Borrowed(loop_channels),
                loop_start_sample: 0,
            }
        }
        (ExportMode::TaggedWav, Some((active_audio, loop_start_frame))) => {
            let combined: Vec<Vec<f32>> =
                build_intro_channels(active_audio, rendered, loop_start_frame)
                    .into_iter()
                    .zip(loop_channels.iter())
                    .map(|(mut intro, loop_ch)| {
                        intro.reserve(loop_ch.len());
                        intro.extend_from_slice(loop_ch);
                        intro
                    })
                    .collect();
            PreparedExportKind::SingleTagged {
                channels: Cow::Owned(combined),
                loop_start_sample: loop_start_frame as u64,
            }
        }
        (ExportMode::SplitIntroLoop, intro) => {
            let (intro_channels, loop_start_sample) = match intro {
                Some((active_audio, loop_start_frame)) => (
                    Some(build_intro_channels(
                        active_audio,
                        rendered,
                        loop_start_frame,
                    )),
                    loop_start_frame as u64,
                ),
                None => (None, 0),
            };
            PreparedExportKind::Split {
                intro_channels,
                loop_channels,
                loop_start_sample,
            }
        }
    };

    Ok(PreparedExport {
        kind,
        loop_length_samples: loop_len,
        sample_rate,
    })
}

fn emit_prepared_export<K>(
    prepared: PreparedExport<'_>,
    single_target: K,
    split_targets: impl FnOnce() -> (K, K),
    mut emit: impl FnMut(&K, &[Vec<f32>], Option<(u64, u64)>) -> Result<String, AppError>,
) -> Result<ExportResult, AppError> {
    let sample_rate = prepared.sample_rate;
    let loop_len = prepared.loop_length_samples;

    match prepared.kind {
        PreparedExportKind::SingleTagged {
            channels,
            loop_start_sample,
        } => {
            let label = emit(
                &single_target,
                &channels,
                Some((loop_start_sample, loop_len)),
            )?;
            Ok(ExportResult {
                files: vec![label],
                loop_start_sample,
                loop_length_samples: loop_len,
                sample_rate,
            })
        }
        PreparedExportKind::Split {
            intro_channels,
            loop_channels,
            loop_start_sample,
        } => {
            let (intro_target, loop_target) = split_targets();
            let mut files = Vec::with_capacity(2);
            if let Some(intro) = intro_channels {
                files.push(emit(&intro_target, &intro, None)?);
            }
            files.push(emit(&loop_target, loop_channels, Some((0, loop_len)))?);
            Ok(ExportResult {
                files,
                loop_start_sample,
                loop_length_samples: loop_len,
                sample_rate,
            })
        }
    }
}

pub fn export_loop_audio(
    output_path: &Path,
    active: Option<&AudioData>,
    rendered: &RenderedLoop,
    format: WavFormat,
    mode: ExportMode,
) -> Result<ExportResult, AppError> {
    let prepared = prepare_loop_export(active, rendered, mode)?;
    let sample_rate = prepared.sample_rate;
    emit_prepared_export(
        prepared,
        output_path.to_path_buf(),
        || derive_split_export_paths(output_path),
        |path, channels, loop_tags| {
            export_wav_with_optional_tags(path, channels, sample_rate, format, loop_tags)?;
            Ok(path.to_string_lossy().to_string())
        },
    )
}

pub fn export_loop_bytes(
    output_name: &str,
    active: Option<&AudioData>,
    rendered: &RenderedLoop,
    format: WavFormat,
    mode: ExportMode,
) -> Result<(ExportResult, Vec<Vec<u8>>), AppError> {
    let prepared = prepare_loop_export(active, rendered, mode)?;
    let sample_rate = prepared.sample_rate;
    let mut payloads = Vec::with_capacity(2);
    let result = emit_prepared_export(
        prepared,
        output_name.to_string(),
        || derive_split_export_names(output_name),
        |name, channels, loop_tags| {
            let mut bytes = export_wav_bytes(channels, sample_rate, format)?;
            if let Some((loop_start, loop_len)) = loop_tags {
                append_wav_loop_metadata_bytes(&mut bytes, sample_rate, loop_start, loop_len)?;
            }
            payloads.push(bytes);
            Ok(name.clone())
        },
    )?;
    Ok((result, payloads))
}
