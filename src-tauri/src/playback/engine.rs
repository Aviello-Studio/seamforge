use std::sync::Arc;

use cpal::{FromSample, SizedSample};

use seamforge_core::dsp::{LoopTiming, RenderedLoop};
use seamforge_core::model::AudioData;

use super::atomics::{EngineSnapshot, PlaybackMode, SnapshotWriter};
use super::mixer::{FrameMix, PlaybackEnvelope, fill_silence, perceptual_gain, write_mixed_frame};
use super::protocol::{CallbackCommand, GarbageProducer, SequencedCommand};

pub(super) struct AudioEngineState {
    device_sr: f64,
    out_channels: usize,
    writer: SnapshotWriter,
    garbage: GarbageProducer,
    last_cmd_seq: u64,

    mode: PlaybackMode,
    env: PlaybackEnvelope,

    loop_buf: Option<Arc<RenderedLoop>>,
    trim_audio: Option<Arc<AudioData>>,
    trim_start_idx: usize,
    trim_end_idx: usize,
    trim_start_sec: f64,
    trim_end_sec: f64,

    src_pos: f64,

    prev_out: Vec<f32>,
    xfade_hold: Vec<f32>,
}

impl AudioEngineState {
    pub(super) fn new(
        device_sr: f64,
        out_channels: usize,
        writer: SnapshotWriter,
        garbage: GarbageProducer,
    ) -> Self {
        let init_vol = perceptual_gain(writer.volume());
        Self {
            device_sr,
            out_channels,
            writer,
            garbage,
            last_cmd_seq: 0,
            mode: PlaybackMode::Idle,
            env: PlaybackEnvelope::new(device_sr, init_vol),
            loop_buf: None,
            trim_audio: None,
            trim_start_idx: 0,
            trim_end_idx: 0,
            trim_start_sec: 0.0,
            trim_end_sec: 0.0,
            src_pos: 0.0,
            prev_out: vec![0.0; out_channels],
            xfade_hold: vec![0.0; out_channels],
        }
    }

    fn reset_to_idle(&mut self) {
        self.env.reset();
        self.mode = PlaybackMode::Idle;
        self.src_pos = 0.0;
        self.prev_out.fill(0.0);
        self.publish_atomics();
    }

    pub(super) fn handle_sequenced_command(&mut self, sequenced: SequencedCommand) {
        self.last_cmd_seq = sequenced.seq;
        self.handle_command(sequenced.command);
    }

    fn trigger_continuity_fade(&mut self) {
        self.xfade_hold.copy_from_slice(&self.prev_out);
        self.env.xfade_remaining = self.env.fade_len;
    }

    fn begin_playback(&mut self, mode: PlaybackMode) {
        let was_playing = self.env.is_active();
        self.mode = mode;
        self.env.playing = true;
        self.env.pausing = false;
        if was_playing {
            self.trigger_continuity_fade();
            self.env.gain_ramp = 1.0;
        } else {
            self.env.gain_ramp = 0.0;
        }
    }

    pub(super) fn handle_command(&mut self, cmd: CallbackCommand) {
        match cmd {
            CallbackCommand::PlayLoop {
                buffer,
                start_from_sec,
            } => {
                let loop_frames = buffer.frame_count();
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.garbage.retire_loop(buffer);
                    self.reset_to_idle();
                    return;
                }

                let target_offset_sec = match start_from_sec {
                    Some(pos) if pos.is_finite() => {
                        LoopTiming::from_rendered(&buffer).source_sec_to_offset(pos)
                    }
                    Some(_) => 0.0,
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

                let next_src_pos =
                    (target_offset_sec * buffer.sample_rate as f64).rem_euclid(loop_frames as f64);
                self.src_pos = if next_src_pos.is_finite() {
                    next_src_pos
                } else {
                    0.0
                };
                let old = self.loop_buf.replace(buffer);
                self.garbage.retire_opt_loop(old);
                self.begin_playback(PlaybackMode::Loop);
                self.publish_atomics();
            }
            CallbackCommand::UpdateLoopBuffer { buffer } => {
                let loop_frames = buffer.frame_count();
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
                    if self.env.is_active() {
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
                let loop_frames = buffer.frame_count();
                if loop_frames == 0 || buffer.sample_rate == 0 {
                    self.garbage.retire_loop(buffer);
                    self.reset_to_idle();
                    return;
                }
                let offset =
                    LoopTiming::from_rendered(&buffer).compute_audition_offset(lead_seconds);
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
                if self.env.is_active() {
                    self.env.pausing = true;
                }
                self.publish_atomics();
            }
            CallbackCommand::Seek { position_sec } => {
                match self.mode {
                    PlaybackMode::Loop => {
                        if let Some(ref buf) = self.loop_buf {
                            let frames = buf.frame_count();
                            if frames > 0 {
                                let offset = LoopTiming::from_rendered(buf)
                                    .source_sec_to_offset(position_sec);
                                self.src_pos =
                                    (offset * buf.sample_rate as f64).rem_euclid(frames as f64);
                                if self.env.is_active() {
                                    self.trigger_continuity_fade();
                                }
                            }
                        }
                    }
                    PlaybackMode::Trim => {
                        if let Some(ref audio) = self.trim_audio {
                            let sr = audio.sample_rate as f64;
                            let safe_pos = if position_sec.is_finite() {
                                position_sec
                            } else {
                                self.trim_start_sec
                            };
                            let target = (safe_pos * sr).clamp(
                                self.trim_start_idx as f64,
                                self.trim_end_idx.saturating_sub(1) as f64,
                            );
                            self.src_pos = target;
                            if self.env.is_active() {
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
        if self.writer.has_fatal_stream_error() {
            if self.env.playing || self.mode != PlaybackMode::Idle {
                self.reset_to_idle();
            }
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }
        if !self.env.playing {
            fill_silence(output);
            self.prev_out.fill(0.0);
            return;
        }

        let out_ch = self.out_channels;
        let target_vol = perceptual_gain(self.writer.volume());

        match self.mode {
            PlaybackMode::Loop => {
                let Some(buf) = self.loop_buf.as_deref() else {
                    self.env.playing = false;
                    fill_silence(output);
                    self.prev_out.fill(0.0);
                    self.publish_atomics();
                    return;
                };
                let frames = buf.frame_count();
                if frames == 0 {
                    self.env.playing = false;
                    fill_silence(output);
                    self.prev_out.fill(0.0);
                    self.publish_atomics();
                    return;
                }
                let sr_step = buf.sample_rate as f64 / self.device_sr;
                let frames_f = frames as f64;
                for frame in output.chunks_exact_mut(out_ch) {
                    let Some((gain, xfade_alpha)) = self.env.step(target_vol) else {
                        fill_silence(frame);
                        self.prev_out.fill(0.0);
                        continue;
                    };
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
                    self.src_pos += sr_step;
                    while self.src_pos >= frames_f {
                        self.src_pos -= frames_f;
                    }
                }
            }
            PlaybackMode::Trim => {
                let Some(audio) = self.trim_audio.as_deref() else {
                    self.env.playing = false;
                    fill_silence(output);
                    self.prev_out.fill(0.0);
                    self.publish_atomics();
                    return;
                };
                if audio.channels.is_empty() || self.trim_end_idx <= self.trim_start_idx {
                    self.env.playing = false;
                    fill_silence(output);
                    self.prev_out.fill(0.0);
                    self.publish_atomics();
                    return;
                }
                let sr_step = audio.sample_rate as f64 / self.device_sr;
                let last_idx = self.trim_end_idx - 1;
                let end_f = self.trim_end_idx as f64;
                for frame in output.chunks_exact_mut(out_ch) {
                    let Some((gain, xfade_alpha)) = self.env.step(target_vol) else {
                        fill_silence(frame);
                        self.prev_out.fill(0.0);
                        continue;
                    };
                    let idx0 = (self.src_pos.floor() as usize).clamp(self.trim_start_idx, last_idx);
                    let idx1 = (idx0 + 1).min(last_idx);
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
                    self.src_pos += sr_step;
                    if self.src_pos >= end_f {
                        self.src_pos = end_f;
                        self.env.pausing = true;
                    }
                }
            }
            PlaybackMode::Idle => {
                self.env.playing = false;
                fill_silence(output);
                self.prev_out.fill(0.0);
            }
        }

        self.publish_atomics();
    }

    fn publish_atomics(&mut self) {
        let is_playing = self.env.is_active();
        match self.mode {
            PlaybackMode::Loop => {
                if let Some(ref buf) = self.loop_buf {
                    let offset =
                        (self.src_pos / buf.sample_rate.max(1) as f64).clamp(0.0, buf.duration);
                    let pos = LoopTiming::from_rendered(buf).offset_to_source_sec(offset);
                    self.writer.publish(EngineSnapshot {
                        playing: is_playing,
                        mode: PlaybackMode::Loop,
                        position_sec: pos,
                        loop_offset_sec: offset,
                        loop_duration_sec: buf.duration,
                        applied_cmd_seq: self.last_cmd_seq,
                    });
                } else {
                    self.writer.publish_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Trim => {
                if let Some(ref audio) = self.trim_audio {
                    let sr = audio.sample_rate.max(1) as f64;
                    let pos = (self.src_pos / sr).clamp(self.trim_start_sec, self.trim_end_sec);
                    let offset = (pos - self.trim_start_sec).max(0.0);
                    let dur = (self.trim_end_sec - self.trim_start_sec).max(0.0);
                    self.writer.publish(EngineSnapshot {
                        playing: is_playing,
                        mode: PlaybackMode::Trim,
                        position_sec: pos,
                        loop_offset_sec: offset,
                        loop_duration_sec: dur,
                        applied_cmd_seq: self.last_cmd_seq,
                    });
                } else {
                    self.writer.publish_idle(self.last_cmd_seq);
                }
            }
            PlaybackMode::Idle => {
                self.writer.publish_idle(self.last_cmd_seq);
            }
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
pub(super) mod tests;
