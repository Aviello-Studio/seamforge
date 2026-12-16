use std::sync::Arc;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    FromSample, I24, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig,
    SupportedStreamConfig,
};

use seamforge_core::error::AppError;

use super::atomics::PlaybackAtomics;
use super::engine::AudioEngineState;
use super::protocol::{
    COMMAND_QUEUE_CAPACITY, GarbageConsumer, GarbageProducer, SequencedCommand, garbage_queue,
};

pub(super) struct OutputStreamHandle {
    pub stream: Option<Stream>,
    pub cb_tx: rtrb::Producer<SequencedCommand>,
    pub garbage_rx: GarbageConsumer,
}

impl OutputStreamHandle {
    pub(super) fn stop_and_drop(self) {
        let Self {
            stream,
            cb_tx,
            mut garbage_rx,
        } = self;
        drop(cb_tx);
        if let Some(stream) = stream {
            let _ = stream.pause();
            drop(stream);
        }
        garbage_rx.drain();
        let leaked = garbage_rx.overflow_count();
        if leaked > 0 {
            eprintln!("SeamForge audio: reclamation ring overflowed {leaked} buffer(s)");
        }
    }
}

pub(super) fn create_output_stream(
    atomics: Arc<PlaybackAtomics>,
) -> Result<OutputStreamHandle, AppError> {
    let default_host = cpal::default_host();
    let default_id = default_host.id();
    let mut hosts = vec![default_host];

    for host_id in cpal::available_hosts() {
        if host_id != default_id
            && let Ok(host) = cpal::host_from_id(host_id)
        {
            hosts.push(host);
        }
    }

    let mut last_err: Option<AppError> = None;

    for host in &hosts {
        let mut tried_default_id = None;
        if let Some(device) = host.default_output_device() {
            tried_default_id = device.id().ok();
            match open_device_stream(&device, Arc::clone(&atomics)) {
                Ok(handle) => return Ok(handle),
                Err(err) => last_err = Some(err),
            }
        }

        if let Ok(devices) = host.output_devices() {
            for device in devices {
                if let Some(ref default_id) = tried_default_id
                    && device.id().ok().as_ref() == Some(default_id)
                {
                    continue;
                }
                match open_device_stream(&device, Arc::clone(&atomics)) {
                    Ok(handle) => return Ok(handle),
                    Err(err) => last_err = Some(err),
                }
            }
        }
    }

    Err(last_err
        .unwrap_or_else(|| AppError::AudioDevice("No audio output device found".to_string())))
}

fn open_device_stream(
    device: &cpal::Device,
    atomics: Arc<PlaybackAtomics>,
) -> Result<OutputStreamHandle, AppError> {
    let mut last_err: Option<AppError> = None;

    if let Ok(supported) = device.default_output_config() {
        match open_stream_with_config(device, supported, Arc::clone(&atomics)) {
            Ok(handle) => return Ok(handle),
            Err(err) => last_err = Some(err),
        }
    }

    if let Some(fallback) = select_fallback_output_config(device) {
        match open_stream_with_config(device, fallback, atomics) {
            Ok(handle) => return Ok(handle),
            Err(err) => last_err = Some(err),
        }
    }

    Err(last_err.unwrap_or_else(|| {
        AppError::AudioDevice("Failed to select a supported audio output configuration".to_string())
    }))
}

fn select_fallback_output_config(device: &cpal::Device) -> Option<SupportedStreamConfig> {
    let ranges = device.supported_output_configs().ok()?;
    let mut best: Option<(i32, SupportedStreamConfig)> = None;

    for range in ranges {
        let fmt = range.sample_format();
        let fmt_score = match fmt {
            SampleFormat::F32 => 50,
            SampleFormat::I16 => 40,
            SampleFormat::I32 => 35,
            SampleFormat::I24 => 30,
            SampleFormat::F64 => 25,
            _ => continue,
        };

        let ch = range.channels();
        if ch == 0 {
            continue;
        }
        let ch_score = match ch {
            2 => 30,
            1 => 20,
            _ => 10 - (ch as i32).min(10),
        };

        let target_rate = [48_000u32, 44_100u32]
            .into_iter()
            .find(|&r| r >= range.min_sample_rate() && r <= range.max_sample_rate());
        let (rate_score, chosen) = match target_rate {
            Some(48_000) => (20, range.with_sample_rate(48_000)),
            Some(rate) => (18, range.with_sample_rate(rate)),
            None => (5, range.with_max_sample_rate()),
        };

        let total_score = fmt_score + ch_score + rate_score;
        if best.as_ref().is_none_or(|(score, _)| total_score > *score) {
            best = Some((total_score, chosen));
        }
    }

    best.map(|(_, cfg)| cfg)
}

fn open_stream_with_config(
    device: &cpal::Device,
    supported: SupportedStreamConfig,
    atomics: Arc<PlaybackAtomics>,
) -> Result<OutputStreamHandle, AppError> {
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.into();
    let (cb_tx, cb_rx) = rtrb::RingBuffer::new(COMMAND_QUEUE_CAPACITY);
    let (garbage_tx, garbage_rx) = garbage_queue();

    let stream = match sample_format {
        SampleFormat::F32 => build_typed_stream::<f32>(device, config, cb_rx, atomics, garbage_tx)?,
        SampleFormat::F64 => build_typed_stream::<f64>(device, config, cb_rx, atomics, garbage_tx)?,
        SampleFormat::I16 => build_typed_stream::<i16>(device, config, cb_rx, atomics, garbage_tx)?,
        SampleFormat::I24 => build_typed_stream::<I24>(device, config, cb_rx, atomics, garbage_tx)?,
        SampleFormat::I32 => build_typed_stream::<i32>(device, config, cb_rx, atomics, garbage_tx)?,
        other => {
            return Err(AppError::AudioDevice(format!(
                "Unsupported output sample format: {other:?}"
            )));
        }
    };

    stream
        .play()
        .map_err(|err| AppError::AudioDevice(err.to_string()))?;
    Ok(OutputStreamHandle {
        stream: Some(stream),
        cb_tx,
        garbage_rx,
    })
}

fn build_typed_stream<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut cb_rx: rtrb::Consumer<SequencedCommand>,
    atomics: Arc<PlaybackAtomics>,
    garbage_tx: GarbageProducer,
) -> Result<Stream, AppError>
where
    T: SizedSample + FromSample<f32>,
{
    let device_sr = (config.sample_rate as f64).max(1.0);
    let out_channels = (config.channels as usize).max(1);
    let err_atomics = Arc::clone(&atomics);
    let writer = atomics.create_snapshot_writer();
    let mut engine = AudioEngineState::new(device_sr, out_channels, writer, garbage_tx);

    device
        .build_output_stream(
            config,
            move |data: &mut [T], _info: &OutputCallbackInfo| {
                while let Ok(sequenced) = cb_rx.pop() {
                    engine.handle_sequenced_command(sequenced);
                }
                engine.render(data);
            },
            move |err: cpal::Error| {
                err_atomics.record_stream_error(&err);
            },
            None,
        )
        .map_err(|err| AppError::AudioDevice(err.to_string()))
}
