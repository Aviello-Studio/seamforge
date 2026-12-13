use std::cell::UnsafeCell;
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use cpal::{FromSample, SizedSample};

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::model::AudioData;

use super::atomics::{PlaybackAtomics, PlaybackMode};

const ANTI_CLICK_SEC: f64 = 0.004;
pub(super) const GARBAGE_QUEUE_CAPACITY: usize = 512;
// Bounded spin budget before treating a full garbage ring as overflow. Spins are only
// reached when the consumer thread is stalled, so this is the last-resort path.
const OVERFLOW_SPIN_LIMIT: usize = 512;
const VOLUME_TAPER_EXP: f32 = 1.6;
const MIN_AUDITION_LEAD_SEC: f64 = 0.1;
const MAX_AUDITION_DURATION_FRAC: f64 = 0.45;

pub(super) enum CallbackCommand {
    PlayLoop {
        buffer: Arc<RenderedLoop>,
        start_from_sec: Option<f64>,
    },
    UpdateLoopBuffer {
        buffer: Arc<RenderedLoop>,
    },
    AuditionSeam {
        buffer: Arc<RenderedLoop>,
        lead_seconds: f64,
    },
    PlayTrim {
        audio: Arc<AudioData>,
        start_sec: f64,
        end_sec: f64,
        from_sec: Option<f64>,
    },
    Pause,
    Seek {
        position_sec: f64,
    },
    Reset,
}

pub(super) struct SequencedCommand {
    pub seq: u64,
    pub command: CallbackCommand,
}

enum RetiredBuffer {
    Loop(Arc<RenderedLoop>),
    Audio(Arc<AudioData>),
}

// Pre-allocated lock-free SPSC ring buffer so the real-time CPAL callback never runs Arc::drop
// or frees Vec<Vec<f32>> sample memory on the audio thread.
struct SpscGarbageRing {
    head: AtomicUsize,
    tail: AtomicUsize,
    overflow: AtomicUsize,
    slots: [UnsafeCell<MaybeUninit<RetiredBuffer>>; GARBAGE_QUEUE_CAPACITY],
}

impl SpscGarbageRing {
    fn new() -> Self {
        const { assert!(GARBAGE_QUEUE_CAPACITY.is_power_of_two()) };
        Self {
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
            overflow: AtomicUsize::new(0),
            slots: std::array::from_fn(|_| UnsafeCell::new(MaybeUninit::uninit())),
        }
    }

    // Real-time safe: single lock-free atomic store, no allocation or blocking.
    fn record_overflow(&self) {
        self.overflow.fetch_add(1, Ordering::Relaxed);
    }

    #[cfg(test)]
    fn overflow_count(&self) -> usize {
        self.overflow.load(Ordering::Relaxed)
    }

    fn try_push(&self, item: RetiredBuffer) -> Result<(), RetiredBuffer> {
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head.wrapping_sub(tail) == GARBAGE_QUEUE_CAPACITY {
            return Err(item);
        }
        let slot = head & (GARBAGE_QUEUE_CAPACITY - 1);
        // SAFETY: Only the single GarbageProducer writes to `slots[slot]` after Acquire-observing
        // `tail` has advanced past `slot`, and publishes initialization via Release store to `head`.
        unsafe {
            (*self.slots[slot].get()).write(item);
        }
        self.head.store(head.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    fn try_pop(&self) -> Option<RetiredBuffer> {
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail == head {
            return None;
        }
        let slot = tail & (GARBAGE_QUEUE_CAPACITY - 1);
        // SAFETY: Only the single GarbageConsumer reads `slots[slot]` after Acquire-observing
        // `head != tail`, and frees the slot for reuse via Release store to `tail`.
        let item = unsafe { (*self.slots[slot].get()).assume_init_read() };
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Some(item)
    }
}

impl Drop for SpscGarbageRing {
    fn drop(&mut self) {
        while self.try_pop().is_some() {}
    }
}

pub(super) struct GarbageProducer {
    ring: Arc<SpscGarbageRing>,
}

// SAFETY: GarbageProducer is not Clone or Sync, guaranteeing unique producer ownership across threads.
unsafe impl Send for GarbageProducer {}

impl GarbageProducer {
    fn retire(&self, item: RetiredBuffer) {
        // The controller throttles unapplied commands to <= GARBAGE_QUEUE_CAPACITY / 2, so the
        // ring normally has free capacity. If the consumer is stalled we spin briefly, then take
        // the last resort: never free on the RT thread. Overflow is counted (observable via
        // GarbageConsumer::overflow_count) and the Arc is intentionally leaked (bounded by the
        // number of overflow events) instead of dropped inside the audio callback.
        let mut pending = Some(item);
        for _ in 0..OVERFLOW_SPIN_LIMIT {
            let Some(buf) = pending.take() else {
                return;
            };
            match self.ring.try_push(buf) {
                Ok(()) => return,
                Err(buf) => {
                    pending = Some(buf);
                    std::hint::spin_loop();
                }
            }
        }
        if let Some(buf) = pending {
            self.ring.record_overflow();
            std::mem::forget(buf);
        }
    }

    fn retire_loop(&self, buf: Arc<RenderedLoop>) {
        self.retire(RetiredBuffer::Loop(buf));
    }

    fn retire_audio(&self, audio: Arc<AudioData>) {
        self.retire(RetiredBuffer::Audio(audio));
    }

    fn retire_opt_loop(&self, buf: Option<Arc<RenderedLoop>>) {
        if let Some(b) = buf {
            self.retire_loop(b);
        }
    }

    fn retire_opt_audio(&self, audio: Option<Arc<AudioData>>) {
        if let Some(a) = audio {
            self.retire_audio(a);
        }
    }
}

pub(super) struct GarbageConsumer {
    ring: Arc<SpscGarbageRing>,
}

// SAFETY: GarbageConsumer is not Clone or Sync, guaranteeing unique consumer ownership across threads.
unsafe impl Send for GarbageConsumer {}

impl GarbageConsumer {
    pub(super) fn drain(&self) -> usize {
        let mut count = 0usize;
        while let Some(retired) = self.ring.try_pop() {
            match retired {
                RetiredBuffer::Loop(buf) => drop(buf),
                RetiredBuffer::Audio(audio) => drop(audio),
            }
            count += 1;
        }
        count
    }

    #[cfg(test)]
    pub(super) fn overflow_count(&self) -> usize {
        self.ring.overflow_count()
    }
}

#[allow(clippy::arc_with_non_send_sync)]
pub(super) fn garbage_queue() -> (GarbageProducer, GarbageConsumer) {
    // SpscGarbageRing is intentionally !Sync; cross-thread sharing is mediated solely by the
    // non-Clone GarbageProducer and GarbageConsumer handles.
    let ring = Arc::new(SpscGarbageRing::new());
    (
        GarbageProducer {
            ring: Arc::clone(&ring),
        },
        GarbageConsumer { ring },
    )
}

#[derive(Debug, Clone, Copy)]
pub(super) struct LoopTiming {
    pub duration: f64,
    pub source_start_sec: f64,
    pub source_end_sec: f64,
    pub fade_samples: usize,
    pub sample_rate: u32,
}

impl LoopTiming {
    pub(super) fn from_rendered(buffer: &RenderedLoop) -> Self {
        Self {
            duration: buffer.duration,
            source_start_sec: buffer.source_start_sec,
            source_end_sec: buffer.source_end_sec,
            fade_samples: buffer.fade_samples,
            sample_rate: buffer.sample_rate,
        }
    }

    pub(super) fn offset_to_source_sec(self, loop_offset_sec: f64) -> f64 {
        if self.duration <= 0.0 {
            return self.source_start_sec;
        }
        let fade_sec = self.fade_samples as f64 / self.sample_rate.max(1) as f64;
        let offset = loop_offset_sec.rem_euclid(self.duration);
        (self.source_start_sec + fade_sec + offset)
            .clamp(self.source_start_sec, self.source_end_sec)
    }

    pub(super) fn source_sec_to_offset(self, position_sec: f64) -> f64 {
        if self.duration <= 0.0 {
            return 0.0;
        }
        let fade_sec = self.fade_samples as f64 / self.sample_rate.max(1) as f64;
        let body_dur = (self.duration - fade_sec).max(0.0);
        let p = position_sec.clamp(self.source_start_sec, self.source_end_sec);
        let body_start_sec = self.source_start_sec + fade_sec;
        if p >= body_start_sec {
            (p - body_start_sec).clamp(0.0, self.duration)
        } else {
            (body_dur + (p - self.source_start_sec)).clamp(0.0, self.duration)
        }
    }
}

pub fn loop_offset_to_source_sec(buffer: &RenderedLoop, loop_offset_sec: f64) -> f64 {
    LoopTiming::from_rendered(buffer).offset_to_source_sec(loop_offset_sec)
}

pub fn source_sec_to_loop_offset(buffer: &RenderedLoop, position_sec: f64) -> f64 {
    LoopTiming::from_rendered(buffer).source_sec_to_offset(position_sec)
}

pub(super) fn perceptual_gain(volume: f32) -> f32 {
    // Perceptual taper for finer control at low slider positions.
    volume.clamp(0.0, 1.0).powf(VOLUME_TAPER_EXP)
}

pub(super) fn compute_audition_offset(buffer: &RenderedLoop, lead_seconds: f64) -> f64 {
    if buffer.duration <= 0.0 {
        return 0.0;
    }
    let lead = lead_seconds
        .max(MIN_AUDITION_LEAD_SEC)
        .min(buffer.duration * MAX_AUDITION_DURATION_FRAC);
    (buffer.duration - lead).max(0.0)
}

pub(super) struct AudioEngineState {
    device_sr: f64,
    out_channels: usize,
    fade_len: usize,
    atomics: Arc<PlaybackAtomics>,
    garbage: GarbageProducer,
    last_cmd_seq: u64,

    mode: PlaybackMode,
    playing: bool,
    pausing: bool,

    loop_buf: Option<Arc<RenderedLoop>>,
    trim_audio: Option<Arc<AudioData>>,
    trim_start_idx: usize,
    trim_end_idx: usize,
    trim_start_sec: f64,
    trim_end_sec: f64,

    src_pos: f64,

    gain_ramp: f32,
    gain_step: f32,
    smoothed_volume: f32,
    xfade_remaining: usize,
    prev_out: Vec<f32>,
    xfade_hold: Vec<f32>,
}

impl AudioEngineState {
    pub(super) fn new(
        device_sr: f64,
        out_channels: usize,
        atomics: Arc<PlaybackAtomics>,
        garbage: GarbageProducer,
    ) -> Self {
        let fade_len = ((ANTI_CLICK_SEC * device_sr).round() as usize).max(1);
        let init_vol = perceptual_gain(atomics.volume());
        Self {
            device_sr,
            out_channels,
            fade_len,
            atomics,
            garbage,
            last_cmd_seq: 0,
            mode: PlaybackMode::Idle,
            playing: false,
            pausing: false,
            loop_buf: None,
            trim_audio: None,
            trim_start_idx: 0,
            trim_end_idx: 0,
            trim_start_sec: 0.0,
            trim_end_sec: 0.0,
            src_pos: 0.0,
            gain_ramp: 0.0,
            gain_step: 1.0 / fade_len as f32,
            smoothed_volume: init_vol,
            xfade_remaining: 0,
            prev_out: vec![0.0; out_channels],
            xfade_hold: vec![0.0; out_channels],
        }
    }

    fn reset_to_idle(&mut self) {
        self.playing = false;
        self.pausing = false;
        self.mode = PlaybackMode::Idle;
        self.src_pos = 0.0;
        self.gain_ramp = 0.0;
        self.xfade_remaining = 0;
        self.prev_out.fill(0.0);
        self.publish_atomics();
    }

    pub(super) fn handle_sequenced_command(&mut self, sequenced: SequencedCommand) {
        self.last_cmd_seq = sequenced.seq;
        self.handle_command(sequenced.command);
    }

    fn trigger_continuity_fade(&mut self) {
        self.xfade_hold.copy_from_slice(&self.prev_out);
        self.xfade_remaining = self.fade_len;
    }

    fn begin_playback(&mut self, mode: PlaybackMode) {
        let was_playing = self.playing && !self.pausing;
        self.mode = mode;
        self.playing = true;
        self.pausing = false;
        if was_playing {
            self.trigger_continuity_fade();
            self.gain_ramp = 1.0;
        } else {
            self.gain_ramp = 0.0;
        }
    }

    pub(super) fn handle_command(&mut self, cmd: CallbackCommand) {
        match cmd {
            CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.garbage.retire_loop(buffer);
                    self.reset_to_idle();
                    return;
                }

                let target_offset_sec = match start_from_sec {
                    Some(pos) => source_sec_to_loop_offset(&buffer, pos),
                    None if self.mode == PlaybackMode::Loop => {
                        // Resume in the currently loaded loop: src_pos counts frames of the OLD
                        // buffer, so elapsed time must be measured against its sample rate even
                        // when the incoming buffer runs at a different rate.
                        let old_sr = self
                            .loop_buf
                            .as_ref()
                            .map_or(buffer.sample_rate, |old| old.sample_rate);
                        let cur_sec = self.src_pos / old_sr.max(1) as f64;
                        if cur_sec.is_finite() && cur_sec < buffer.duration {
                            cur_sec.max(0.0)
                        } else {
                            0.0
                        }
                    }
                    None => 0.0,
                };

                self.src_pos =
                    (target_offset_sec * buffer.sample_rate as f64).rem_euclid(loop_frames as f64);
                let old = self.loop_buf.replace(buffer);
                self.garbage.retire_opt_loop(old);
                self.begin_playback(PlaybackMode::Loop);
                self.publish_atomics();
            }
            CallbackCommand::UpdateLoopBuffer { buffer } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    let old = self.loop_buf.take();
                    self.garbage.retire_opt_loop(old);
                    self.garbage.retire_loop(buffer);
                    if self.mode == PlaybackMode::Loop {
                        self.reset_to_idle();
                    } else {
                        self.publish_atomics();
                    }
                    return;
                }
                let old_sr = self
                    .loop_buf
                    .as_ref()
                    .map_or(buffer.sample_rate, |b| b.sample_rate);
                let cur_offset_sec = self.src_pos / old_sr.max(1) as f64;

                if self.mode == PlaybackMode::Loop {
                    self.src_pos =
                        (cur_offset_sec * buffer.sample_rate as f64).rem_euclid(loop_frames as f64);
                    if self.playing && !self.pausing {
                        self.trigger_continuity_fade();
                    }
                }
                let old = self.loop_buf.replace(buffer);
                self.garbage.retire_opt_loop(old);
                self.publish_atomics();
            }
            CallbackCommand::AuditionSeam {
                buffer,
                lead_seconds,
            } => {
                let loop_frames = buffer.channels.first().map_or(0, Vec::len);
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.garbage.retire_loop(buffer);
                    self.reset_to_idle();
                    return;
                }
                let offset = compute_audition_offset(&buffer, lead_seconds);
                self.src_pos = (offset * buffer.sample_rate as f64).rem_euclid(loop_frames as f64);
                let old = self.loop_buf.replace(buffer);
                self.garbage.retire_opt_loop(old);
                self.begin_playback(PlaybackMode::Loop);
                self.publish_atomics();
            }
            CallbackCommand::PlayTrim {
                audio,
                start_sec,
                end_sec,
                from_sec,
            } => {
                let total = audio.frame_count();
                if total == 0 || audio.sample_rate == 0 {
                    self.garbage.retire_audio(audio);
                    self.reset_to_idle();
                    return;
                }
                let sr = audio.sample_rate as f64;
                let s_idx = ((start_sec.clamp(0.0, audio.duration) * sr).round() as usize)
                    .min(total.saturating_sub(1));
                let e_idx = ((end_sec.clamp(0.0, audio.duration) * sr).round() as usize)
                    .clamp(s_idx + 1, total);
                let start_pos = match from_sec {
                    Some(f) if f >= start_sec && f < end_sec => {
                        (f * sr).clamp(s_idx as f64, (e_idx - 1) as f64)
                    }
                    _ => s_idx as f64,
                };

                let old = self.trim_audio.replace(audio);
                self.garbage.retire_opt_audio(old);
                self.trim_start_idx = s_idx;
                self.trim_end_idx = e_idx;
                self.trim_start_sec = s_idx as f64 / sr;
                self.trim_end_sec = e_idx as f64 / sr;
                self.src_pos = start_pos;
                self.begin_playback(PlaybackMode::Trim);
                self.publish_atomics();
            }
            CallbackCommand::Pause => {
                if self.playing && !self.pausing {
                    self.pausing = true;
                }
                self.publish_atomics();
            }
            CallbackCommand::Seek { position_sec } => {
                match self.mode {
                    PlaybackMode::Loop => {
                        if let Some(ref buf) = self.loop_buf {
                            let frames = buf.channels.first().map_or(0, Vec::len);
                            if frames > 0 {
                                let offset = source_sec_to_loop_offset(buf, position_sec);
                                self.src_pos =
                                    (offset * buf.sample_rate as f64).rem_euclid(frames as f64);
                                if self.playing && !self.pausing {
                                    self.trigger_continuity_fade();
                                }
                            }
                        }
                    }
                    PlaybackMode::Trim => {
                        if let Some(ref audio) = self.trim_audio {
                            let sr = audio.sample_rate as f64;
                            let target = (position_sec * sr).clamp(
                                self.trim_start_idx as f64,
                                self.trim_end_idx.saturating_sub(1) as f64,
                            );
                            self.src_pos = target;
                            if self.playing && !self.pausing {
                                self.trigger_continuity_fade();
                            }
                        }
                    }
                    PlaybackMode::Idle => {}
                }
                self.publish_atomics();
            }
            CallbackCommand::Reset => {
                let old_loop = self.loop_buf.take();
                let old_audio = self.trim_audio.take();
                self.garbage.retire_opt_loop(old_loop);
                self.garbage.retire_opt_audio(old_audio);
                self.trim_start_idx = 0;
                self.trim_end_idx = 0;
                self.trim_start_sec = 0.0;
                self.trim_end_sec = 0.0;
                self.reset_to_idle();
            }
        }
    }

    pub(super) fn render<T>(&mut self, output: &mut [T])
    where
        T: SizedSample + FromSample<f32>,
    {
        if self.atomics.has_fatal_stream_error() {
            if self.playing || self.mode != PlaybackMode::Idle {
                self.reset_to_idle();
            }
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }
        if !self.playing {
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }

        let out_ch = self.out_channels;
        for frame in output.chunks_exact_mut(out_ch) {
            if !self.playing {
                fill_silence(frame);
                self.prev_out.fill(0.0);
                continue;
            }

            if self.pausing {
                self.gain_ramp = (self.gain_ramp - self.gain_step).max(0.0);
                if self.gain_ramp <= 0.0 {
                    self.playing = false;
                    self.pausing = false;
                    fill_silence(frame);
                    self.prev_out.fill(0.0);
                    continue;
                }
            } else if self.gain_ramp < 1.0 {
                self.gain_ramp = (self.gain_ramp + self.gain_step).min(1.0);
            }

            let target_vol = perceptual_gain(self.atomics.volume());
            let delta = target_vol - self.smoothed_volume;
            if delta.abs() <= self.gain_step {
                self.smoothed_volume = target_vol;
            } else {
                self.smoothed_volume += delta.signum() * self.gain_step;
            }
            let gain = self.gain_ramp * self.smoothed_volume;
            let xfade_alpha = if self.xfade_remaining > 0 {
                let a = self.xfade_remaining as f32 / self.fade_len as f32;
                self.xfade_remaining -= 1;
                a
            } else {
                0.0
            };

            match self.mode {
                PlaybackMode::Loop => {
                    let Some(ref buf) = self.loop_buf else {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    };
                    let frames = buf.channels.first().map_or(0, Vec::len);
                    if frames == 0 || buf.channels.is_empty() {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    }

                    let idx0 = (self.src_pos.floor() as usize) % frames;
                    let idx1 = (idx0 + 1) % frames;
                    let frac = (self.src_pos - self.src_pos.floor()) as f32;

                    write_mixed_frame(
                        &buf.channels,
                        FrameMix {
                            idx0,
                            idx1,
                            frac,
                            gain,
                            xfade_alpha,
                        },
                        &self.xfade_hold,
                        &mut self.prev_out,
                        frame,
                    );

                    self.src_pos += buf.sample_rate as f64 / self.device_sr;
                    while self.src_pos >= frames as f64 {
                        self.src_pos -= frames as f64;
                    }
                }
                PlaybackMode::Trim => {
                    let Some(ref audio) = self.trim_audio else {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    };
                    if audio.channels.is_empty() || self.trim_end_idx <= self.trim_start_idx {
                        self.playing = false;
                        fill_silence(frame);
                        continue;
                    }

                    let idx0 = (self.src_pos.floor() as usize)
                        .clamp(self.trim_start_idx, self.trim_end_idx - 1);
                    let idx1 = (idx0 + 1).min(self.trim_end_idx - 1);
                    let frac = (self.src_pos - self.src_pos.floor()) as f32;

                    write_mixed_frame(
                        &audio.channels,
                        FrameMix {
                            idx0,
                            idx1,
                            frac,
                            gain,
                            xfade_alpha,
                        },
                        &self.xfade_hold,
                        &mut self.prev_out,
                        frame,
                    );

                    self.src_pos += audio.sample_rate as f64 / self.device_sr;
                    if self.src_pos >= self.trim_end_idx as f64 {
                        self.src_pos = self.trim_end_idx as f64;
                        self.pausing = true;
                    }
                }
                PlaybackMode::Idle => {
                    self.playing = false;
                    fill_silence(frame);
                }
            }
        }

        self.publish_atomics();
    }

    fn publish_atomics(&self) {
        let is_playing = self.playing && !self.pausing;
        match self.mode {
            PlaybackMode::Loop => {
                if let Some(ref buf) = self.loop_buf {
                    let offset =
                        (self.src_pos / buf.sample_rate.max(1) as f64).clamp(0.0, buf.duration);
                    let pos = loop_offset_to_source_sec(buf, offset);
                    self.atomics.store_all(
                        is_playing,
                        PlaybackMode::Loop,
                        pos,
                        offset,
                        buf.duration,
                        self.last_cmd_seq,
                    );
                } else {
                    self.atomics.store_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Trim => {
                if let Some(ref audio) = self.trim_audio {
                    let sr = audio.sample_rate.max(1) as f64;
                    let pos = (self.src_pos / sr).clamp(self.trim_start_sec, self.trim_end_sec);
                    let offset = (pos - self.trim_start_sec).max(0.0);
                    let dur = (self.trim_end_sec - self.trim_start_sec).max(0.0);
                    self.atomics.store_all(
                        is_playing,
                        PlaybackMode::Trim,
                        pos,
                        offset,
                        dur,
                        self.last_cmd_seq,
                    );
                } else {
                    self.atomics.store_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Idle => {
                self.atomics.store_idle(self.last_cmd_seq);
            }
        }
    }
}

#[inline]
fn fill_silence<T: SizedSample + FromSample<f32>>(buf: &mut [T]) {
    for sample in buf.iter_mut() {
        *sample = T::from_sample(0.0f32);
    }
}

#[derive(Clone, Copy)]
struct FrameMix {
    idx0: usize,
    idx1: usize,
    frac: f32,
    gain: f32,
    xfade_alpha: f32,
}

#[inline]
fn write_mixed_frame<T: SizedSample + FromSample<f32>>(
    channels: &[Vec<f32>],
    mix: FrameMix,
    xfade_hold: &[f32],
    prev_out: &mut [f32],
    frame: &mut [T],
) {
    let out_ch = frame.len();
    for (c, out_slot) in frame.iter_mut().enumerate() {
        let raw = sample_for_output_channel(channels, mix.idx0, mix.idx1, mix.frac, c, out_ch);
        let mut sample = raw * mix.gain;
        if mix.xfade_alpha > 0.0 {
            sample = xfade_hold[c] * mix.xfade_alpha + sample * (1.0 - mix.xfade_alpha);
        }
        let clamped = sample.clamp(-1.0, 1.0);
        prev_out[c] = clamped;
        *out_slot = T::from_sample(clamped);
    }
}

#[inline]
fn sample_for_output_channel(
    channels: &[Vec<f32>],
    idx0: usize,
    idx1: usize,
    frac: f32,
    out_ch_idx: usize,
    out_channels: usize,
) -> f32 {
    let src_ch = channels.len();
    if src_ch == 0 {
        return 0.0;
    }
    let w0 = 1.0 - frac;
    if out_channels == 1 && src_ch > 1 {
        let mut sum = 0.0f32;
        for ch in channels {
            sum += ch[idx0] * w0 + ch[idx1] * frac;
        }
        return sum / src_ch as f32;
    }
    if src_ch == 1 {
        return if out_ch_idx < 2 {
            channels[0][idx0] * w0 + channels[0][idx1] * frac
        } else {
            0.0
        };
    }
    if out_ch_idx < src_ch {
        let ch = &channels[out_ch_idx];
        ch[idx0] * w0 + ch[idx1] * frac
    } else {
        0.0
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(in crate::playback) fn make_test_loop(frames: usize) -> Arc<RenderedLoop> {
        let sr = 48_000u32;
        let duration = frames as f64 / sr as f64;
        Arc::new(RenderedLoop {
            channels: vec![vec![0.25; frames], vec![-0.25; frames]],
            sample_rate: sr,
            duration,
            source_start_sec: 0.0,
            source_end_sec: duration,
            fade_samples: 0,
        })
    }

    pub(in crate::playback) fn make_test_audio(frames: usize) -> Arc<AudioData> {
        let sr = 48_000u32;
        let duration = frames as f64 / sr as f64;
        Arc::new(AudioData {
            channels: vec![vec![0.25; frames]],
            sample_rate: sr,
            duration,
            file_name: "test.wav".to_string(),
            file_path: "test.wav".to_string(),
            bit_depth: Some(16),
            format_label: "WAV".to_string(),
        })
    }

    #[test]
    fn loop_position_mapping_roundtrips_cleanly() {
        let sr = 48_000u32;
        let fade_samples = 1920;
        let loop_buf = RenderedLoop {
            channels: vec![vec![0.0; sr as usize * 8]],
            sample_rate: sr,
            duration: 8.0,
            source_start_sec: 2.0,
            source_end_sec: 10.04,
            fade_samples,
        };

        let pos0 = loop_offset_to_source_sec(&loop_buf, 0.0);
        assert!((pos0 - 2.04).abs() < 1e-6);
        assert!(source_sec_to_loop_offset(&loop_buf, pos0).abs() < 1e-6);

        let pos_mid = loop_offset_to_source_sec(&loop_buf, 4.0);
        assert!((pos_mid - 6.04).abs() < 1e-6);
        assert!((source_sec_to_loop_offset(&loop_buf, pos_mid) - 4.0).abs() < 1e-6);

        let offset_head = source_sec_to_loop_offset(&loop_buf, 2.02);
        assert!((offset_head - 7.98).abs() < 1e-6);
    }

    #[test]
    fn channel_mapping_handles_mono_downmix_stereo_upmix_and_multichannel_interfaces() {
        let stereo = vec![vec![0.8, 0.8], vec![-0.2, -0.2]];
        let mono = sample_for_output_channel(&stereo, 0, 1, 0.0, 0, 1);
        assert!((mono - 0.3).abs() < 1e-6);

        assert!((sample_for_output_channel(&stereo, 0, 1, 0.0, 0, 6) - 0.8).abs() < 1e-6);
        assert!((sample_for_output_channel(&stereo, 0, 1, 0.0, 1, 6) - (-0.2)).abs() < 1e-6);
        assert_eq!(sample_for_output_channel(&stereo, 0, 1, 0.0, 2, 6), 0.0);
        assert_eq!(sample_for_output_channel(&stereo, 0, 1, 0.0, 5, 6), 0.0);

        let mono_src = vec![vec![0.5, 0.5]];
        assert!((sample_for_output_channel(&mono_src, 0, 1, 0.0, 0, 4) - 0.5).abs() < 1e-6);
        assert!((sample_for_output_channel(&mono_src, 0, 1, 0.0, 1, 4) - 0.5).abs() < 1e-6);
        assert_eq!(sample_for_output_channel(&mono_src, 0, 1, 0.0, 2, 4), 0.0);
        assert_eq!(sample_for_output_channel(&mono_src, 0, 1, 0.0, 3, 4), 0.0);
    }

    #[test]
    fn audio_engine_renders_loop_across_sample_rate_mismatch() {
        let atomics = Arc::new(PlaybackAtomics::new());
        atomics.set_volume(1.0);
        let (garbage_tx, _garbage_rx) = garbage_queue();
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics), garbage_tx);
        let loop_buf = Arc::new(RenderedLoop {
            channels: vec![vec![0.5; 4410], vec![-0.5; 4410]],
            sample_rate: 44_100,
            duration: 0.1,
            source_start_sec: 0.0,
            source_end_sec: 0.1,
            fade_samples: 0,
        });

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: loop_buf,
            start_from_sec: Some(0.0),
        });

        // Render past the fade-in ramp so output reaches steady-state gain.
        let mut out = vec![0.0f32; 480 * 2];
        engine.render(&mut out);

        let last_l = out[out.len() - 2];
        let last_r = out[out.len() - 1];
        assert!((last_l - 0.5).abs() < 1e-3, "expected ~0.5 L, got {last_l}");
        assert!(
            (last_r + 0.5).abs() < 1e-3,
            "expected ~-0.5 R, got {last_r}"
        );
        assert!(atomics.snapshot().playing);
    }

    #[test]
    fn empty_buffer_play_loop_audition_seam_and_play_trim_reset_to_idle() {
        let atomics = Arc::new(PlaybackAtomics::new());
        let (garbage_tx, garbage_rx) = garbage_queue();
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics), garbage_tx);
        let valid_loop = make_test_loop(4800);
        let empty_loop = make_test_loop(0);
        let empty_audio = make_test_audio(0);

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: Arc::clone(&valid_loop),
            start_from_sec: Some(0.05),
        });
        assert!(atomics.snapshot().playing);
        assert_eq!(atomics.snapshot().mode, PlaybackMode::Loop);

        engine.handle_command(CallbackCommand::AuditionSeam {
            buffer: Arc::clone(&empty_loop),
            lead_seconds: 1.0,
        });
        let snap = atomics.snapshot();
        assert_eq!(snap.mode, PlaybackMode::Idle);
        assert!(!snap.playing);
        assert_eq!(snap.position_sec, 0.0);
        assert_eq!(snap.loop_offset_sec, 0.0);
        assert_eq!(snap.loop_duration_sec, 0.0);
        assert_eq!(engine.src_pos, 0.0);

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: Arc::clone(&valid_loop),
            start_from_sec: Some(0.05),
        });
        assert!(atomics.snapshot().playing);

        engine.handle_command(CallbackCommand::PlayTrim {
            audio: empty_audio,
            start_sec: 0.0,
            end_sec: 0.0,
            from_sec: None,
        });
        let snap = atomics.snapshot();
        assert_eq!(snap.mode, PlaybackMode::Idle);
        assert!(!snap.playing);
        assert_eq!(snap.position_sec, 0.0);
        assert_eq!(snap.loop_offset_sec, 0.0);
        assert_eq!(snap.loop_duration_sec, 0.0);
        assert_eq!(engine.src_pos, 0.0);

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: valid_loop,
            start_from_sec: Some(0.05),
        });
        assert!(atomics.snapshot().playing);

        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: empty_loop,
            start_from_sec: None,
        });
        let snap = atomics.snapshot();
        assert_eq!(snap.mode, PlaybackMode::Idle);
        assert!(!snap.playing);
        assert_eq!(snap.position_sec, 0.0);
        assert_eq!(snap.loop_duration_sec, 0.0);
        assert_eq!(engine.src_pos, 0.0);

        garbage_rx.drain();
    }

    #[test]
    fn play_loop_resume_maps_elapsed_time_through_the_old_buffers_sample_rate() {
        let atomics = Arc::new(PlaybackAtomics::new());
        let (garbage_tx, _garbage_rx) = garbage_queue();
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics), garbage_tx);

        // Old loop: 48 kHz, 1.0 s, playhead parked at 0.5 s (frame 24_000).
        let old_buf = Arc::new(RenderedLoop {
            channels: vec![vec![0.0; 48_000]],
            sample_rate: 48_000,
            duration: 1.0,
            source_start_sec: 0.0,
            source_end_sec: 1.0,
            fade_samples: 0,
        });
        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: Arc::clone(&old_buf),
            start_from_sec: Some(0.0),
        });
        engine.src_pos = 24_000.0;

        // Resume into a 44.1 kHz loop: 0.5 s elapsed must land on frame 22_050, not 22_676.
        let new_buf = Arc::new(RenderedLoop {
            channels: vec![vec![0.0; 44_100]],
            sample_rate: 44_100,
            duration: 1.0,
            source_start_sec: 0.0,
            source_end_sec: 1.0,
            fade_samples: 0,
        });
        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: new_buf,
            start_from_sec: None,
        });
        assert!(
            (engine.src_pos - 22_050.0).abs() < 1.0,
            "expected resume at 44.1 kHz frame 22_050, got {}",
            engine.src_pos
        );
    }

    #[test]
    fn garbage_ring_overflow_never_frees_on_rt_thread_and_is_counted() {
        let (producer, consumer) = garbage_queue();
        let mut weak_refs = Vec::with_capacity(GARBAGE_QUEUE_CAPACITY + 8);

        for _ in 0..(GARBAGE_QUEUE_CAPACITY + 8) {
            let buf = make_test_loop(64);
            weak_refs.push(Arc::downgrade(&buf));
            producer.retire_loop(buf);
        }

        let drained = consumer.drain();
        assert_eq!(drained, GARBAGE_QUEUE_CAPACITY);
        assert_eq!(consumer.overflow_count(), 8);

        // Drained items were freed off the RT thread; overflowed items were leaked, so their
        // Arcs still hold strong_count == 1 and were never dropped on the producing thread.
        for weak in weak_refs.iter().take(GARBAGE_QUEUE_CAPACITY) {
            assert_eq!(weak.strong_count(), 0);
        }
        for weak in weak_refs.iter().skip(GARBAGE_QUEUE_CAPACITY) {
            assert_eq!(
                weak.strong_count(),
                1,
                "overflowed buffer must not be freed on RT thread"
            );
        }
    }

    #[test]
    fn perceptual_gain_taper_curves_smoothly_between_endpoints() {
        assert!((perceptual_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((perceptual_gain(1.0) - 1.0).abs() < 1e-6);
        assert!(perceptual_gain(0.5) < 0.5 && perceptual_gain(0.5) > 0.2);
    }

    #[test]
    fn retired_arc_buffers_keep_strong_count_until_garbage_queue_drains() {
        let atomics = Arc::new(PlaybackAtomics::new());
        let (garbage_tx, garbage_rx) = garbage_queue();
        let mut engine = AudioEngineState::new(48_000.0, 2, Arc::clone(&atomics), garbage_tx);

        let loop1 = make_test_loop(2400);
        let loop2 = make_test_loop(3600);
        let loop3 = make_test_loop(4800);
        let empty_loop = make_test_loop(0);
        let audio1 = make_test_audio(2400);
        let audio2 = make_test_audio(4800);

        let w_loop1 = Arc::downgrade(&loop1);
        let w_loop2 = Arc::downgrade(&loop2);
        let w_loop3 = Arc::downgrade(&loop3);
        let w_empty_loop = Arc::downgrade(&empty_loop);
        let w_audio1 = Arc::downgrade(&audio1);
        let w_audio2 = Arc::downgrade(&audio2);

        // Move sole owning Arcs into engine commands and retire them across all replacement paths.
        engine.handle_command(CallbackCommand::PlayLoop {
            buffer: loop1,
            start_from_sec: Some(0.0),
        });
        engine.handle_command(CallbackCommand::UpdateLoopBuffer { buffer: loop2 });
        engine.handle_command(CallbackCommand::AuditionSeam {
            buffer: loop3,
            lead_seconds: 0.02,
        });
        engine.handle_command(CallbackCommand::PlayTrim {
            audio: audio1,
            start_sec: 0.0,
            end_sec: 0.05,
            from_sec: None,
        });
        engine.handle_command(CallbackCommand::PlayTrim {
            audio: audio2,
            start_sec: 0.0,
            end_sec: 0.1,
            from_sec: None,
        });
        engine.handle_command(CallbackCommand::UpdateLoopBuffer { buffer: empty_loop });
        engine.handle_command(CallbackCommand::Reset);

        // Every replaced or cleared Arc must remain alive (strong_count == 1 in garbage queue)
        // so zero heap deallocation occurred during real-time callback command handling.
        assert_eq!(w_loop1.strong_count(), 1, "loop1 dropped on RT thread");
        assert_eq!(w_loop2.strong_count(), 1, "loop2 dropped on RT thread");
        assert_eq!(w_loop3.strong_count(), 1, "loop3 dropped on RT thread");
        assert_eq!(
            w_empty_loop.strong_count(),
            1,
            "empty_loop dropped on RT thread"
        );
        assert_eq!(w_audio1.strong_count(), 1, "audio1 dropped on RT thread");
        assert_eq!(w_audio2.strong_count(), 1, "audio2 dropped on RT thread");

        let drained = garbage_rx.drain();
        assert_eq!(drained, 6);

        assert_eq!(w_loop1.strong_count(), 0);
        assert_eq!(w_loop2.strong_count(), 0);
        assert_eq!(w_loop3.strong_count(), 0);
        assert_eq!(w_empty_loop.strong_count(), 0);
        assert_eq!(w_audio1.strong_count(), 0);
        assert_eq!(w_audio2.strong_count(), 0);
    }
}
