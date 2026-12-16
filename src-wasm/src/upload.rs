use std::sync::Arc;

use seamforge_core::error::AppError;
use seamforge_core::model::AudioData;

pub(crate) const MAX_PCM_CHANNELS: usize = 32;
// 256M f32 samples = 1 GiB raw PCM ceiling to guard 32-bit wasm linear memory against OOM.
pub(crate) const MAX_TOTAL_PCM_SAMPLES: usize = 256 * 1024 * 1024;

pub(crate) struct PcmTrackMeta {
    pub(crate) file_name: String,
    pub(crate) file_path: String,
    pub(crate) format_label: String,
    pub(crate) bit_depth: Option<u32>,
}

pub(crate) struct PendingPcmUpload {
    pub(crate) channels: Vec<Vec<f32>>,
    pub(crate) total_frames: usize,
    pub(crate) sample_rate: u32,
    pub(crate) meta: PcmTrackMeta,
}

impl PendingPcmUpload {
    pub(crate) fn byte_capacity(&self) -> usize {
        self.channels
            .iter()
            .map(|ch| ch.capacity().saturating_mul(std::mem::size_of::<f32>()))
            .sum()
    }
}

pub(crate) fn build_audio_from_planar(
    planar_samples: &[f32],
    num_channels: usize,
    sample_rate: u32,
    meta: PcmTrackMeta,
) -> Result<Arc<AudioData>, AppError> {
    if num_channels == 0 || sample_rate == 0 || planar_samples.is_empty() {
        return Err(AppError::Decode("Empty audio buffer".to_string()));
    }
    if !planar_samples.len().is_multiple_of(num_channels) {
        return Err(AppError::Decode(
            "Channel buffer length is not aligned".to_string(),
        ));
    }

    let frames_per_channel = planar_samples.len() / num_channels;
    let channels: Vec<Vec<f32>> = planar_samples
        .chunks_exact(frames_per_channel)
        .map(<[f32]>::to_vec)
        .collect();

    Ok(Arc::new(AudioData::from_planar(
        channels,
        sample_rate,
        meta.file_name,
        meta.file_path,
        meta.format_label,
        meta.bit_depth,
    )?))
}

pub(crate) fn begin_upload_slot(
    slot: &mut Option<PendingPcmUpload>,
    num_channels: usize,
    total_frames: usize,
    sample_rate: u32,
    meta: PcmTrackMeta,
) -> Result<(), AppError> {
    if num_channels == 0 || total_frames == 0 || sample_rate == 0 {
        return Err(AppError::Decode("Empty audio buffer".to_string()));
    }
    if num_channels > MAX_PCM_CHANNELS {
        return Err(AppError::Decode("Unsupported channel count".to_string()));
    }
    let total_samples = num_channels
        .checked_mul(total_frames)
        .filter(|&samples| samples <= MAX_TOTAL_PCM_SAMPLES)
        .ok_or_else(|| {
            AppError::Decode("Audio buffer exceeds maximum supported size".to_string())
        })?;
    let _ = total_samples;

    // Release any abandoned upload before reserving buffers for the new track.
    *slot = None;

    let mut channels = Vec::with_capacity(num_channels);
    for _ in 0..num_channels {
        let mut buf = Vec::new();
        buf.try_reserve_exact(total_frames).map_err(|_| {
            AppError::Decode("Insufficient memory to allocate PCM channel buffer".to_string())
        })?;
        channels.push(buf);
    }

    *slot = Some(PendingPcmUpload {
        channels,
        total_frames,
        sample_rate,
        meta,
    });
    Ok(())
}

pub(crate) fn push_upload_chunk(
    slot: &mut Option<PendingPcmUpload>,
    channel_idx: usize,
    chunk: &[f32],
) -> Result<(), AppError> {
    let upload = slot
        .as_mut()
        .ok_or_else(|| AppError::Decode("No chunked PCM upload in progress".to_string()))?;
    let channel = upload
        .channels
        .get_mut(channel_idx)
        .ok_or_else(|| AppError::InvalidRange("Channel index out of bounds".to_string()))?;
    let next_len = channel
        .len()
        .checked_add(chunk.len())
        .ok_or_else(|| AppError::Decode("PCM chunk exceeds declared frame count".to_string()))?;
    if next_len > upload.total_frames {
        return Err(AppError::Decode(
            "PCM chunk exceeds declared frame count".to_string(),
        ));
    }
    channel.extend_from_slice(chunk);
    Ok(())
}

pub(crate) fn finish_upload_slot(
    slot: &mut Option<PendingPcmUpload>,
) -> Result<Arc<AudioData>, AppError> {
    let upload = slot
        .take()
        .ok_or_else(|| AppError::Decode("No chunked PCM upload in progress".to_string()))?;
    if upload
        .channels
        .iter()
        .any(|ch| ch.len() != upload.total_frames)
    {
        return Err(AppError::Decode(
            "Incomplete PCM upload: channel frame count mismatch".to_string(),
        ));
    }
    Ok(Arc::new(AudioData::from_planar(
        upload.channels,
        upload.sample_rate,
        upload.meta.file_name,
        upload.meta.file_path,
        upload.meta.format_label,
        upload.meta.bit_depth,
    )?))
}
