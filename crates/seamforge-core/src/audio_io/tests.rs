use std::fs::File;
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use hound::SampleFormat as HoundSampleFormat;

use super::*;
use crate::error::AppError;
use crate::model::AudioData;
use crate::model::{compute_waveform_peaks, trim_audio};
use hound::WavReader;
use std::f64::consts::PI;

#[derive(Debug, Clone, PartialEq, Eq)]
struct WavLoopMetadata {
    sample_period_ns: u32,
    midi_unity_note: u32,
    loop_type: u32,
    loop_start: u32,
    loop_end: u32,
    play_count: u32,
    info_comment: Option<String>,
}

fn read_wav_loop_metadata_reader<R: Read + Seek>(
    reader: &mut R,
    total_len: u64,
) -> Result<Option<WavLoopMetadata>, AppError> {
    if total_len < 12 {
        return Err(AppError::Decode(
            "WAV file is too short for a RIFF header".to_string(),
        ));
    }

    reader.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; 12];
    reader.read_exact(&mut header)?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError::Decode("Invalid RIFF WAVE header".to_string()));
    }
    let riff_size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]) as u64;
    if riff_size + 8 != total_len {
        return Err(AppError::Decode(format!(
            "RIFF size ({}) does not match file size ({})",
            riff_size + 8,
            total_len
        )));
    }

    let mut pos = 12u64;
    let mut smpl_meta: Option<WavLoopMetadata> = None;
    let mut info_comment: Option<String> = None;

    while pos + 8 <= total_len {
        reader.seek(SeekFrom::Start(pos))?;
        let mut chunk_hdr = [0u8; 8];
        reader.read_exact(&mut chunk_hdr)?;
        let chunk_id = &chunk_hdr[0..4];
        let chunk_size =
            u32::from_le_bytes([chunk_hdr[4], chunk_hdr[5], chunk_hdr[6], chunk_hdr[7]]) as u64;
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or_else(|| AppError::Decode("WAV chunk offset overflow".to_string()))?;
        if data_end > total_len {
            return Err(AppError::Decode(
                "WAV chunk size extends past end of file".to_string(),
            ));
        }

        if chunk_id == b"smpl" && chunk_size >= 60 {
            let mut body = [0u8; 60];
            reader.read_exact(&mut body)?;
            let read_u32 = |off: usize| -> u32 {
                u32::from_le_bytes([body[off], body[off + 1], body[off + 2], body[off + 3]])
            };
            let num_loops = read_u32(28);
            if num_loops >= 1 {
                smpl_meta = Some(WavLoopMetadata {
                    sample_period_ns: read_u32(8),
                    midi_unity_note: read_u32(12),
                    loop_type: read_u32(40),
                    loop_start: read_u32(44),
                    loop_end: read_u32(48),
                    play_count: read_u32(56),
                    info_comment: None,
                });
            }
        } else if chunk_id == b"LIST" && chunk_size >= 4 {
            let mut list_type = [0u8; 4];
            reader.read_exact(&mut list_type)?;
            if &list_type == b"INFO" {
                let mut sub_pos = data_start + 4;
                while sub_pos + 8 <= data_end {
                    reader.seek(SeekFrom::Start(sub_pos))?;
                    let mut sub_hdr = [0u8; 8];
                    reader.read_exact(&mut sub_hdr)?;
                    let sub_id = &sub_hdr[0..4];
                    let sub_size =
                        u32::from_le_bytes([sub_hdr[4], sub_hdr[5], sub_hdr[6], sub_hdr[7]]) as u64;
                    let sub_data_start = sub_pos + 8;
                    let sub_data_end = sub_data_start + sub_size;
                    if sub_data_end > data_end {
                        break;
                    }
                    if sub_id == b"ICMT" {
                        let mut text_buf = vec![0u8; sub_size as usize];
                        reader.read_exact(&mut text_buf)?;
                        while text_buf.last() == Some(&0) {
                            text_buf.pop();
                        }
                        info_comment = Some(String::from_utf8_lossy(&text_buf).into_owned());
                    }
                    sub_pos = sub_data_end + (sub_size % 2);
                }
            }
        }

        pos = data_end + (chunk_size % 2);
    }

    if let Some(mut meta) = smpl_meta {
        meta.info_comment = info_comment;
        Ok(Some(meta))
    } else {
        Ok(None)
    }
}

fn read_wav_loop_metadata(path: &Path) -> Result<Option<WavLoopMetadata>, AppError> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    read_wav_loop_metadata_reader(&mut file, len)
}

fn decode_wav_bytes(bytes: &[u8]) -> (u32, Vec<Vec<f32>>) {
    let mut reader = WavReader::new(Cursor::new(bytes)).expect("open wav bytes");
    let spec = reader.spec();
    let ch_count = spec.channels as usize;
    let samples_f32: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (HoundSampleFormat::Float, 32) => reader
            .samples::<f32>()
            .map(|s| s.expect("read f32"))
            .collect(),
        (HoundSampleFormat::Int, 16) => reader
            .samples::<i16>()
            .map(|s| s.expect("read i16") as f32 / 32_768.0)
            .collect(),
        (HoundSampleFormat::Int, 24) => reader
            .samples::<i32>()
            .map(|s| s.expect("read i24") as f32 / 8_388_608.0)
            .collect(),
        other => panic!("unexpected test wav spec: {other:?}"),
    };
    let frames = samples_f32.len() / ch_count;
    let mut channels = vec![Vec::with_capacity(frames); ch_count];
    for (idx, sample) in samples_f32.into_iter().enumerate() {
        channels[idx % ch_count].push(sample);
    }
    (spec.sample_rate, channels)
}

fn temp_wav_path(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "seamforge_core_test_{}_{}_{}.wav",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos())
    ))
}

#[test]
fn trim_audio_preserves_exact_samples_and_sample_rate() {
    let sr = 48_000u32;
    let frames = sr as usize;
    let left: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 440.0 * i as f64 / sr as f64).sin() as f32 * 0.5)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 660.0 * i as f64 / sr as f64).cos() as f32 * 0.4)
        .collect();

    let data = AudioData {
        channels: vec![left.clone(), right.clone()],
        sample_rate: sr,
        duration: 1.0,
        file_name: "test.wav".to_string(),
        file_path: "test.wav".to_string(),
        bit_depth: Some(24),
        format_label: "WAV".to_string(),
    };

    let trimmed = trim_audio(&data, 0.25, 0.75).expect("trim should succeed");
    assert_eq!(trimmed.sample_rate, sr);
    assert_eq!(trimmed.channels.len(), 2);
    assert_eq!(trimmed.frame_count(), 24_000);
    assert!((trimmed.duration - 0.5).abs() < 1e-6);
    assert_eq!(trimmed.channels[0], left[12_000..36_000]);
    assert_eq!(trimmed.channels[1], right[12_000..36_000]);

    assert!(trim_audio(&data, 0.6, 0.4).is_err());
}

#[test]
fn compute_waveform_peaks_clamps_and_captures_extrema() {
    let mut ch0 = vec![0.0f32; 1000];
    let mut ch1 = vec![0.0f32; 1000];
    ch0[150] = 0.85;
    ch1[151] = -0.92;
    ch0[800] = 1.5;

    let peaks = compute_waveform_peaks(&[ch0, ch1], 100);
    assert_eq!(peaks.len(), 100);
    assert!((peaks[15][0] - (-0.92)).abs() < 1e-5);
    assert!((peaks[15][1] - 0.85).abs() < 1e-5);
    assert_eq!(peaks[80][1], 1.0);
}

#[test]
fn export_wav_file_and_bytes_match_identically_across_all_formats() {
    let sr = 48_000u32;
    let frames = 4800usize;
    let left: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 330.0 * i as f64 / sr as f64).sin() as f32 * 0.7)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 550.0 * i as f64 / sr as f64).cos() as f32 * 0.6)
        .collect();
    let channels = vec![left, right];

    for (format, tol, tag) in [
        (WavFormat::Pcm16, 2.0e-4f32, "pcm16"),
        (WavFormat::Pcm24, 5.0e-6f32, "pcm24"),
        (WavFormat::Float32, 1.0e-6f32, "f32"),
    ] {
        let path = temp_wav_path(tag);
        export_wav(&path, &channels, sr, format).expect("export file should succeed");
        let file_bytes = std::fs::read(&path).expect("read exported wav");
        let _ = std::fs::remove_file(&path);

        let mem_bytes =
            export_wav_bytes(&channels, sr, format).expect("export bytes should succeed");
        assert_eq!(
            file_bytes, mem_bytes,
            "disk and in-memory WAV encoders must be bit-identical for {tag}"
        );

        let (dec_sr, dec_ch) = decode_wav_bytes(&mem_bytes);
        assert_eq!(dec_sr, sr);
        assert_eq!(dec_ch.len(), 2);
        assert_eq!(dec_ch[0].len(), frames);

        let mut max_err = 0.0f32;
        for (dec, src) in dec_ch.iter().zip(&channels) {
            for (&a, &b) in dec.iter().zip(src) {
                max_err = max_err.max((a - b).abs());
            }
        }
        assert!(
            max_err <= tol,
            "roundtrip error {max_err} exceeded tolerance {tol} for {tag}"
        );
    }

    let det_a = export_wav_bytes(&channels, sr, WavFormat::Pcm16).expect("det a");
    let det_b = export_wav_bytes(&channels, sr, WavFormat::Pcm16).expect("det b");
    assert_eq!(det_a, det_b, "PCM16 TPDF dithering must be deterministic");
}

#[test]
fn wav_loop_metadata_roundtrip_all_formats_and_odd_mono_24bit() {
    let sr = 48_000u32;
    let frames = 2400usize;
    let left: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 220.0 * i as f64 / sr as f64).sin() as f32 * 0.65)
        .collect();
    let right: Vec<f32> = (0..frames)
        .map(|i| (2.0 * PI * 330.0 * i as f64 / sr as f64).cos() as f32 * 0.55)
        .collect();
    let stereo = vec![left, right];

    for (format, tag, start, len) in [
        (WavFormat::Pcm16, "meta_pcm16", 0u64, frames as u64),
        (WavFormat::Pcm24, "meta_pcm24", 400u64, 2000u64),
        (WavFormat::Float32, "meta_f32", 123u64, 2277u64),
    ] {
        let path = temp_wav_path(tag);
        export_wav(&path, &stereo, sr, format).expect("export wav");
        append_wav_loop_metadata(&path, sr, start, len).expect("append loop metadata");

        let meta = read_wav_loop_metadata(&path)
            .expect("read metadata")
            .expect("smpl chunk should exist");
        let disk_bytes = std::fs::read(&path).expect("read tagged file");
        let _ = std::fs::remove_file(&path);

        let mut mem_bytes = export_wav_bytes(&stereo, sr, format).expect("export mem wav");
        append_wav_loop_metadata_bytes(&mut mem_bytes, sr, start, len)
            .expect("append mem loop metadata");
        assert_eq!(disk_bytes, mem_bytes, "tagged WAV parity for {tag}");

        assert_eq!(
            meta.sample_period_ns,
            (1_000_000_000.0 / sr as f64).round() as u32
        );
        assert_eq!(meta.midi_unity_note, 60);
        assert_eq!(meta.loop_type, 0);
        assert_eq!(meta.loop_start, start as u32);
        assert_eq!(meta.loop_end, (start + len - 1) as u32);
        assert_eq!(meta.play_count, 0);
        assert_eq!(
            meta.info_comment.as_deref(),
            Some(format!("LOOPSTART={start} LOOPLENGTH={len}").as_str())
        );
    }

    // Odd byte count in the data chunk exercises RIFF word-alignment padding.
    let odd_frames = 101usize;
    let mono: Vec<f32> = (0..odd_frames)
        .map(|i| (2.0 * PI * 440.0 * i as f64 / 44_100.0).sin() as f32 * 0.5)
        .collect();
    let odd_path = temp_wav_path("meta_mono24_odd");
    export_wav(
        &odd_path,
        std::slice::from_ref(&mono),
        44_100,
        WavFormat::Pcm24,
    )
    .expect("export odd mono 24-bit");
    append_wav_loop_metadata(&odd_path, 44_100, 10, 91).expect("append on odd data chunk");

    let odd_meta = read_wav_loop_metadata(&odd_path)
        .expect("read odd metadata")
        .expect("smpl chunk present");
    let odd_disk = std::fs::read(&odd_path).expect("read odd disk");
    let _ = std::fs::remove_file(&odd_path);

    let mut odd_mem = export_wav_bytes(&[mono], 44_100, WavFormat::Pcm24).expect("export odd mem");
    append_wav_loop_metadata_bytes(&mut odd_mem, 44_100, 10, 91).expect("append odd mem metadata");
    assert_eq!(odd_disk, odd_mem);
    assert_eq!(odd_meta.sample_period_ns, 22_676); // round(1e9 / 44100), not truncation
    assert_eq!(odd_meta.loop_start, 10);
    assert_eq!(odd_meta.loop_end, 100);
    assert_eq!(
        odd_meta.info_comment.as_deref(),
        Some("LOOPSTART=10 LOOPLENGTH=91")
    );
}

#[test]
fn derive_split_export_paths_and_names_handle_extensions_and_edge_cases() {
    let cases = [
        (
            "boss-theme-seamless.wav",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        (
            "boss-theme-loop.wav",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        (
            "boss_theme_LOOP.wav",
            "boss_theme-intro.wav",
            "boss_theme-loop.wav",
        ),
        (
            "boss-theme.Wav",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        (
            "boss-theme-Seamless.wAv",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        (
            "boss-theme.mp3",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        (
            "boss-theme-loop.FLAC",
            "boss-theme-intro.wav",
            "boss-theme-loop.wav",
        ),
        ("boss.v2.wav", "boss.v2-intro.wav", "boss.v2-loop.wav"),
        ("boss-seamless-loop.wav", "boss-intro.wav", "boss-loop.wav"),
        ("battle.wav", "battle-intro.wav", "battle-loop.wav"),
        ("battle", "battle-intro.wav", "battle-loop.wav"),
        (".wav", "audio-intro.wav", "audio-loop.wav"),
        (".Wav", "audio-intro.wav", "audio-loop.wav"),
        (".mp3", "audio-intro.wav", "audio-loop.wav"),
        ("-loop.wav", "audio-intro.wav", "audio-loop.wav"),
        ("_SEAMLESS.Wav", "audio-intro.wav", "audio-loop.wav"),
        ("", "audio-intro.wav", "audio-loop.wav"),
        ("музыка-seamless.Wav", "музыка-intro.wav", "музыка-loop.wav"),
    ];

    let dir = Path::new("exports");
    for (input, expected_intro, expected_loop) in cases {
        let (intro_name, loop_name) = derive_split_export_names(input);
        assert_eq!(intro_name, expected_intro, "intro name for '{input}'");
        assert_eq!(loop_name, expected_loop, "loop name for '{input}'");

        if !input.is_empty() {
            let (intro_path, loop_path) = derive_split_export_paths(&dir.join(input));
            assert_eq!(
                intro_path,
                dir.join(expected_intro),
                "intro path for '{input}'"
            );
            assert_eq!(
                loop_path,
                dir.join(expected_loop),
                "loop path for '{input}'"
            );
        }
    }

    let (no_dir_intro, no_dir_loop) = derive_split_export_paths(Path::new(".Wav"));
    assert_eq!(no_dir_intro, PathBuf::from("audio-intro.wav"));
    assert_eq!(no_dir_loop, PathBuf::from("audio-loop.wav"));

    let (nested_intro, nested_loop) =
        derive_split_export_names("C:\\music\\ost\\stage1-seamless.Wav");
    assert_eq!(nested_intro, "stage1-intro.wav");
    assert_eq!(nested_loop, "stage1-loop.wav");
}

#[test]
fn export_loop_audio_and_bytes_guarantee_continuity_and_parity_across_modes() {
    use crate::dsp::{CrossfadeCurve, render_seamless_loop};

    let sr = 48_000u32;
    let total_frames = sr as usize;
    // Integer cycles over the loop period give an exact analytic discontinuity bound.
    let f_l = 100.0;
    let f_r = 200.0;
    let left: Vec<f32> = (0..total_frames)
        .map(|i| (2.0 * PI * f_l * i as f64 / sr as f64).sin() as f32 * 0.6)
        .collect();
    let right: Vec<f32> = (0..total_frames)
        .map(|i| (2.0 * PI * f_r * i as f64 / sr as f64).cos() as f32 * 0.5)
        .collect();

    let active = AudioData {
        channels: vec![left, right],
        sample_rate: sr,
        duration: 1.0,
        file_name: "theme.wav".to_string(),
        file_path: "theme.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };

    let rendered = render_seamless_loop(
        &active.channels,
        sr,
        0.25,
        0.75,
        40.0,
        CrossfadeCurve::ConstantGain,
    )
    .expect("render loop");
    assert_eq!(rendered.fade_samples, 1920);
    assert_eq!(rendered.channels[0].len(), 22_080);

    let p_loop = temp_wav_path("mode_loop_only");
    let res_loop = export_loop_audio(
        &p_loop,
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::LoopOnly,
    )
    .expect("LoopOnly export");
    let (mem_res_loop, mem_payloads_loop) = export_loop_bytes(
        "theme.wav",
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::LoopOnly,
    )
    .expect("LoopOnly bytes export");
    let disk_loop_bytes = std::fs::read(&p_loop).expect("read LoopOnly");
    let meta_loop = read_wav_loop_metadata(&p_loop).unwrap().unwrap();
    let _ = std::fs::remove_file(&p_loop);
    assert_eq!(disk_loop_bytes, mem_payloads_loop[0]);
    assert_eq!(res_loop.loop_start_sample, 0);
    assert_eq!(mem_res_loop.loop_start_sample, 0);
    assert_eq!(res_loop.loop_length_samples, 22_080);
    assert_eq!(meta_loop.loop_start, 0);
    assert_eq!(meta_loop.loop_end, 22_079);

    let p_tagged = temp_wav_path("mode_tagged");
    let res_tagged = export_loop_audio(
        &p_tagged,
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect("TaggedWav export");
    let (_, mem_payloads_tagged) = export_loop_bytes(
        "theme.wav",
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect("TaggedWav bytes export");
    let disk_tagged_bytes = std::fs::read(&p_tagged).expect("read TaggedWav");
    let meta_tagged = read_wav_loop_metadata(&p_tagged).unwrap().unwrap();
    let _ = std::fs::remove_file(&p_tagged);
    assert_eq!(disk_tagged_bytes, mem_payloads_tagged[0]);
    assert_eq!(res_tagged.loop_start_sample, 13_920);
    assert_eq!(res_tagged.loop_length_samples, 22_080);
    assert_eq!(meta_tagged.loop_start, 13_920);
    assert_eq!(meta_tagged.loop_end, 35_999);

    let (_, dec_tagged_ch) = decode_wav_bytes(&disk_tagged_bytes);
    assert_eq!(dec_tagged_ch[0].len(), 36_000);

    let expected_step_l = (2.0 * PI * f_l / sr as f64 * 0.6) as f32 + 1e-4;
    let expected_step_r = (2.0 * PI * f_r / sr as f64 * 0.5) as f32 + 1e-4;
    let intro_junc_l = (dec_tagged_ch[0][13_920] - dec_tagged_ch[0][13_919]).abs();
    let intro_junc_r = (dec_tagged_ch[1][13_920] - dec_tagged_ch[1][13_919]).abs();
    assert!(intro_junc_l <= expected_step_l);
    assert!(intro_junc_r <= expected_step_r);

    let wrap_junc_l = (dec_tagged_ch[0][13_920] - dec_tagged_ch[0][35_999]).abs();
    let wrap_junc_r = (dec_tagged_ch[1][13_920] - dec_tagged_ch[1][35_999]).abs();
    assert!(wrap_junc_l <= expected_step_l);
    assert!(wrap_junc_r <= expected_step_r);

    let base_split = temp_wav_path("mode_split-seamless");
    let res_split = export_loop_audio(
        &base_split,
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::SplitIntroLoop,
    )
    .expect("SplitIntroLoop export");
    let (mem_res_split, mem_payloads_split) = export_loop_bytes(
        "mode_split-seamless.Wav",
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::SplitIntroLoop,
    )
    .expect("SplitIntroLoop bytes export");
    assert_eq!(res_split.files.len(), 2);
    assert_eq!(
        mem_res_split.files,
        vec![
            "mode_split-intro.wav".to_string(),
            "mode_split-loop.wav".to_string()
        ]
    );
    let intro_path = Path::new(&res_split.files[0]);
    let loop_path = Path::new(&res_split.files[1]);
    assert!(read_wav_loop_metadata(intro_path).unwrap().is_none());
    let split_loop_meta = read_wav_loop_metadata(loop_path).unwrap().unwrap();
    assert_eq!(split_loop_meta.loop_start, 0);
    assert_eq!(split_loop_meta.loop_end, 22_079);

    let disk_intro = std::fs::read(intro_path).expect("read intro");
    let disk_split_loop = std::fs::read(loop_path).expect("read loop");
    let _ = std::fs::remove_file(intro_path);
    let _ = std::fs::remove_file(loop_path);
    assert_eq!(disk_intro, mem_payloads_split[0]);
    assert_eq!(disk_split_loop, mem_payloads_split[1]);
}

#[test]
fn export_loop_audio_handles_dc_offset_smoothly_at_intro_junction() {
    use crate::dsp::{CrossfadeCurve, render_seamless_loop};

    let sr = 48_000u32;
    let total_frames = sr as usize;
    let ch: Vec<f32> = (0..total_frames)
        .map(|i| 0.25 + (2.0 * PI * 100.0 * i as f64 / sr as f64).sin() as f32 * 0.4)
        .collect();
    let active = AudioData {
        channels: vec![ch],
        sample_rate: sr,
        duration: 1.0,
        file_name: "dc.wav".to_string(),
        file_path: "dc.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };
    let rendered = render_seamless_loop(
        &active.channels,
        sr,
        0.25,
        0.75,
        40.0,
        CrossfadeCurve::ConstantGain,
    )
    .expect("render dc loop");

    let (res, payloads) = export_loop_bytes(
        "dc.wav",
        Some(&active),
        &rendered,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect("dc TaggedWav");
    let (_, dec_ch) = decode_wav_bytes(&payloads[0]);
    let j = res.loop_start_sample as usize;
    let jump = (dec_ch[0][j] - dec_ch[0][j - 1]).abs();
    assert!(
        jump < 0.015,
        "DC-biased TaggedWav should transition smoothly at Intro->Loop junction, got jump={jump}"
    );
}

#[test]
fn append_wav_loop_metadata_rejects_invalid_headers_and_overflows_and_handles_extreme_sr() {
    // Truncated (< 12 bytes) and invalid RIFF/WAVE magic.
    for bad_stream in [
        Vec::new(),
        vec![0u8; 11],
        b"JUNK\x04\x00\x00\x00WAVE".to_vec(),
        b"RIFF\x04\x00\x00\x00JUNK".to_vec(),
    ] {
        let mut buf = bad_stream;
        let err = append_wav_loop_metadata_bytes(&mut buf, 44_100, 0, 100)
            .expect_err("invalid WAV header must fail");
        assert_eq!(err.kind(), "io");
    }

    let valid_base = export_wav_bytes(&[vec![0.0f32; 64]], 44_100, WavFormat::Pcm16).unwrap();

    // sample_rate == 0, loop_length == 0, and u32::MAX overflows.
    for (sr, start, len) in [
        (0u32, 0u64, 64u64),
        (44_100, 0, 0),
        (44_100, u32::MAX as u64 + 1, 10),
        (44_100, u32::MAX as u64, 2),
        (44_100, u64::MAX, 10),
    ] {
        let mut buf = valid_base.clone();
        let err = append_wav_loop_metadata_bytes(&mut buf, sr, start, len)
            .expect_err("invalid metadata params must fail");
        assert_eq!(err.kind(), "io");
    }

    // Extreme valid sample rates: 1 Hz and 384_000 Hz.
    for (sr, expected_period_ns) in [(1u32, 1_000_000_000u32), (384_000, 2_604)] {
        let mut buf = export_wav_bytes(&[vec![0.1f32; 32]], sr, WavFormat::Float32).unwrap();
        append_wav_loop_metadata_bytes(&mut buf, sr, 4, 20).expect("extreme SR metadata ok");
        let total = buf.len() as u64;
        let mut cursor = Cursor::new(buf);
        let meta = read_wav_loop_metadata_reader(&mut cursor, total)
            .unwrap()
            .expect("smpl chunk present");
        assert_eq!(meta.sample_period_ns, expected_period_ns);
        assert_eq!(meta.loop_start, 4);
        assert_eq!(meta.loop_end, 23);
        assert_eq!(
            meta.info_comment.as_deref(),
            Some("LOOPSTART=4 LOOPLENGTH=20")
        );
    }
}

#[test]
fn export_loop_bytes_edge_cases_zero_start_mismatch_and_clamped_intro() {
    use crate::dsp::RenderedLoop;

    let sr = 44_100u32;
    let active = AudioData {
        channels: vec![vec![0.2f32; 1000], vec![-0.2f32; 1000]],
        sample_rate: sr,
        duration: 1000.0 / sr as f64,
        file_name: "edge.wav".to_string(),
        file_path: "edge.wav".to_string(),
        bit_depth: Some(32),
        format_label: "WAV".to_string(),
    };

    // source_start_sec == 0.0 -> no intro in TaggedWav or SplitIntroLoop.
    let zero_start_rendered = RenderedLoop {
        channels: vec![vec![0.1f32; 400], vec![-0.1f32; 400]],
        sample_rate: sr,
        duration: 400.0 / sr as f64,
        source_start_sec: 0.0,
        source_end_sec: 450.0 / sr as f64,
        fade_samples: 50,
    };
    for mode in [ExportMode::TaggedWav, ExportMode::SplitIntroLoop] {
        let (res, payloads) = export_loop_bytes(
            "zero.wav",
            Some(&active),
            &zero_start_rendered,
            WavFormat::Float32,
            mode,
        )
        .expect("zero-start export ok");
        assert_eq!(res.files.len(), 1);
        assert_eq!(payloads.len(), 1);
        assert_eq!(res.loop_start_sample, 0);
        assert_eq!(res.loop_length_samples, 400);
    }

    // Active vs rendered sample-rate mismatch and channel-count mismatch omit intro safely.
    let rendered_with_intro = RenderedLoop {
        channels: vec![vec![0.1f32; 400], vec![-0.1f32; 400]],
        sample_rate: sr,
        duration: 400.0 / sr as f64,
        source_start_sec: 0.01,
        source_end_sec: 0.02,
        fade_samples: 20,
    };
    let wrong_sr_active = AudioData {
        sample_rate: 48_000,
        ..active.clone()
    };
    let wrong_ch_active = AudioData {
        channels: vec![vec![0.2f32; 1000]],
        ..active.clone()
    };
    for mismatched in [&wrong_sr_active, &wrong_ch_active] {
        let (res, payloads) = export_loop_bytes(
            "mismatch.wav",
            Some(mismatched),
            &rendered_with_intro,
            WavFormat::Pcm16,
            ExportMode::TaggedWav,
        )
        .expect("mismatched active omits intro cleanly");
        assert_eq!(res.loop_start_sample, 0);
        assert_eq!(res.loop_length_samples, 400);
        let (_, dec) = decode_wav_bytes(&payloads[0]);
        assert_eq!(dec[0].len(), 400);
    }

    // loop_start_frame >= active.frame_count() clamps cleanly without panic or OOB.
    let past_end_rendered = RenderedLoop {
        channels: vec![vec![0.1f32; 200], vec![-0.1f32; 200]],
        sample_rate: sr,
        duration: 200.0 / sr as f64,
        source_start_sec: 5.0,
        source_end_sec: 6.0,
        fade_samples: 500,
    };
    let (res, payloads) = export_loop_bytes(
        "clamped.wav",
        Some(&active),
        &past_end_rendered,
        WavFormat::Float32,
        ExportMode::TaggedWav,
    )
    .expect("clamped loop_start_frame export ok");
    assert_eq!(res.loop_start_sample, active.frame_count() as u64);
    let (_, dec) = decode_wav_bytes(&payloads[0]);
    assert_eq!(dec[0].len(), active.frame_count() + 200);
}
