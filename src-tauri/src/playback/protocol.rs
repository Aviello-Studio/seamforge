use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use seamforge_core::dsp::RenderedLoop;
use seamforge_core::model::AudioData;

pub(super) const COMMAND_QUEUE_CAPACITY: usize = 512;
pub(super) const GARBAGE_QUEUE_CAPACITY: usize = 512;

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

// Pre-allocated wait-free SPSC ring buffer (via `rtrb`) so the real-time CPAL callback never
// runs Arc::drop or frees Vec<Vec<f32>> sample memory on the audio thread.
pub(super) struct GarbageProducer {
    tx: rtrb::Producer<RetiredBuffer>,
    overflow: Arc<AtomicUsize>,
}

impl GarbageProducer {
    fn retire(&mut self, item: RetiredBuffer) {
        // Single wait-free push so the RT audio callback never spins or frees memory.
        // If the ring is full (only possible when the controller thread is stalled),
        // intentionally leak the Arc rather than deallocating inside the RT callback.
        if let Err(rtrb::PushError::Full(buf)) = self.tx.push(item) {
            self.overflow.fetch_add(1, Ordering::Relaxed);
            std::mem::forget(buf);
        }
    }

    pub(super) fn retire_loop(&mut self, buf: Arc<RenderedLoop>) {
        self.retire(RetiredBuffer::Loop(buf));
    }

    pub(super) fn retire_audio(&mut self, audio: Arc<AudioData>) {
        self.retire(RetiredBuffer::Audio(audio));
    }

    pub(super) fn retire_opt_loop(&mut self, buf: Option<Arc<RenderedLoop>>) {
        if let Some(b) = buf {
            self.retire_loop(b);
        }
    }

    pub(super) fn retire_opt_audio(&mut self, audio: Option<Arc<AudioData>>) {
        if let Some(a) = audio {
            self.retire_audio(a);
        }
    }
}

pub(super) struct GarbageConsumer {
    rx: rtrb::Consumer<RetiredBuffer>,
    overflow: Arc<AtomicUsize>,
}

impl GarbageConsumer {
    pub(super) fn drain(&mut self) -> usize {
        let mut count = 0usize;
        while let Ok(retired) = self.rx.pop() {
            match retired {
                RetiredBuffer::Loop(buf) => drop(buf),
                RetiredBuffer::Audio(audio) => drop(audio),
            }
            count += 1;
        }
        count
    }

    pub(super) fn overflow_count(&self) -> usize {
        self.overflow.load(Ordering::Relaxed)
    }
}

pub(super) fn garbage_queue() -> (GarbageProducer, GarbageConsumer) {
    let (tx, rx) = rtrb::RingBuffer::new(GARBAGE_QUEUE_CAPACITY);
    let overflow = Arc::new(AtomicUsize::new(0));
    (
        GarbageProducer {
            tx,
            overflow: Arc::clone(&overflow),
        },
        GarbageConsumer { rx, overflow },
    )
}
