use std::fs::OpenOptions;
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;

use crate::error::AppError;

fn build_wav_loop_metadata_chunks(
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<Vec<u8>, AppError> {
    if sample_rate == 0 {
        return Err(AppError::Encode(
            "Sample rate for WAV loop metadata cannot be 0".to_string(),
        ));
    }
    if loop_length == 0 {
        return Err(AppError::Encode(
            "Loop length for WAV metadata cannot be 0".to_string(),
        ));
    }

    // smpl dwLoopEnd is written inclusive (last looped sample); the authoritative
    // LOOPSTART/LOOPLENGTH pair lives in the ICMT comment below.
    let loop_end_u64 = loop_start
        .checked_add(loop_length - 1)
        .ok_or_else(|| AppError::Encode("Loop end position overflow".to_string()))?;
    let dw_start = u32::try_from(loop_start).map_err(|_| {
        AppError::Encode("Loop start position exceeds RIFF WAV u32 limit".to_string())
    })?;
    let dw_end = u32::try_from(loop_end_u64).map_err(|_| {
        AppError::Encode("Loop end position exceeds RIFF WAV u32 limit".to_string())
    })?;

    // Nearest-integer sample period keeps smpl-aware players at the true playback rate;
    // truncation (e.g. 22675 instead of 22676 ns at 44.1 kHz) would drift ~0.003%.
    let sample_period_ns = (1_000_000_000.0 / sample_rate as f64).round() as u32;
    let comment = format!("LOOPSTART={loop_start} LOOPLENGTH={loop_length}\0");
    let icmt_bytes = comment.as_bytes();
    let icmt_size = u32::try_from(icmt_bytes.len())
        .map_err(|_| AppError::Encode("ICMT tag exceeds u32 length".to_string()))?;
    let icmt_pad = icmt_bytes.len() % 2;
    let list_body_size = 4u32
        .checked_add(8)
        .and_then(|v| v.checked_add(icmt_size))
        .and_then(|v| v.checked_add(icmt_pad as u32))
        .ok_or_else(|| AppError::Encode("LIST chunk size overflow".to_string()))?;

    let mut out = Vec::with_capacity(68 + 8 + list_body_size as usize);
    out.extend_from_slice(b"smpl");
    // RIFF smpl layout: 36-byte header + one 24-byte forward infinite loop entry at MIDI C4 (60).
    let smpl_fields: [u32; 16] = [
        60,
        0,
        0,
        sample_period_ns,
        60,
        0,
        0,
        0,
        1,
        0,
        0,
        0,
        dw_start,
        dw_end,
        0,
        0,
    ];
    for field in smpl_fields {
        out.extend_from_slice(&field.to_le_bytes());
    }

    out.extend_from_slice(b"LIST");
    out.extend_from_slice(&list_body_size.to_le_bytes());
    out.extend_from_slice(b"INFO");
    out.extend_from_slice(b"ICMT");
    out.extend_from_slice(&icmt_size.to_le_bytes());
    out.extend_from_slice(icmt_bytes);
    if icmt_pad == 1 {
        out.push(0);
    }

    Ok(out)
}

pub(super) fn append_wav_loop_metadata_io<T: Read + Write + Seek>(
    io: &mut T,
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<(), AppError> {
    let chunks = build_wav_loop_metadata_chunks(sample_rate, loop_start, loop_length)?;

    let existing_len = io.seek(SeekFrom::End(0))?;
    if existing_len < 12 {
        return Err(AppError::Encode(
            "Container is not a valid RIFF WAVE stream".to_string(),
        ));
    }

    io.seek(SeekFrom::Start(0))?;
    let mut header = [0u8; 12];
    io.read_exact(&mut header)
        .map_err(|err| AppError::Encode(format!("Failed to read RIFF WAV header: {err}")))?;
    if &header[0..4] != b"RIFF" || &header[8..12] != b"WAVE" {
        return Err(AppError::Encode(
            "Container is not a valid RIFF WAVE stream".to_string(),
        ));
    }

    let pre_pad = existing_len % 2;
    let appended_len = pre_pad + chunks.len() as u64;
    let new_total_len = existing_len
        .checked_add(appended_len)
        .ok_or_else(|| AppError::Encode("WAV file size overflow".to_string()))?;
    let new_riff_size = u32::try_from(new_total_len - 8)
        .map_err(|_| AppError::Encode("WAV file size exceeds RIFF 4 GiB limit".to_string()))?;

    io.seek(SeekFrom::End(0))?;
    if pre_pad == 1 {
        io.write_all(&[0u8])?;
    }
    io.write_all(&chunks)?;

    io.seek(SeekFrom::Start(4))?;
    io.write_all(&new_riff_size.to_le_bytes())?;
    io.flush()?;
    Ok(())
}

pub fn append_wav_loop_metadata(
    path: &Path,
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<(), AppError> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    append_wav_loop_metadata_io(&mut file, sample_rate, loop_start, loop_length)
}

pub fn append_wav_loop_metadata_bytes(
    wav: &mut Vec<u8>,
    sample_rate: u32,
    loop_start: u64,
    loop_length: u64,
) -> Result<(), AppError> {
    let mut cursor = Cursor::new(wav);
    append_wav_loop_metadata_io(&mut cursor, sample_rate, loop_start, loop_length)
}
