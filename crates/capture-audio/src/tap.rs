#![forbid(unsafe_code)]
//! What the device callbacks may do: copy into the ring and set flags.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use framelet_core::ports::MonotonicClock;

use crate::ring::Producer;

/// Largest device latency believed when dating a callback's first frame.
const MAX_LATENCY: Duration = Duration::from_secs(1);

/// Stream conditions reported by the device, read by the worker.
#[derive(Debug, Default)]
pub struct StreamStatus {
    closing: AtomicBool,
    lost: AtomicBool,
    overrun: AtomicBool,
}

impl StreamStatus {
    /// The adapter is about to close the stream itself.
    pub fn begin_closing(&self) {
        self.closing.store(true, Ordering::Release);
    }

    /// The device disappeared or the stream cannot continue. Ignored once the
    /// adapter closes the stream: CPAL's PipeWire host reports its own
    /// teardown as a disconnect, which must not turn a stop into a loss.
    pub fn report_lost(&self) {
        if !self.closing.load(Ordering::Acquire) {
            self.lost.store(true, Ordering::Release);
        }
    }

    /// The device discarded audio before the callback saw it.
    pub fn report_overrun(&self) {
        self.overrun.store(true, Ordering::Release);
    }

    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::Acquire)
    }

    pub fn take_overrun(&self) -> bool {
        self.overrun.swap(false, Ordering::AcqRel)
    }
}

/// Sample types the adapter accepts from a device.
pub trait DeviceSample: Copy {
    /// Converts to the nominal range -1.0..=1.0.
    fn to_f32(self) -> f32;
}

impl DeviceSample for f32 {
    fn to_f32(self) -> f32 {
        self
    }
}

impl DeviceSample for i16 {
    fn to_f32(self) -> f32 {
        f32::from(self) / 32_768.0
    }
}

impl DeviceSample for i32 {
    fn to_f32(self) -> f32 {
        // 24 significant bits remain, which is what 32-bit devices deliver.
        (f64::from(self) / 2_147_483_648.0) as f32
    }
}

impl DeviceSample for u16 {
    fn to_f32(self) -> f32 {
        (f32::from(self) - 32_768.0) / 32_768.0
    }
}

/// Owned by the device's data callback.
pub struct AudioTap {
    producer: Producer,
    clock: Arc<dyn MonotonicClock>,
    channels: u16,
}

impl AudioTap {
    pub fn new(producer: Producer, clock: Arc<dyn MonotonicClock>, channels: u16) -> Self {
        Self {
            producer,
            clock,
            channels,
        }
    }

    /// Takes one callback's interleaved samples. Real-time safe: one clock
    /// read, then a bounded copy into preallocated memory. `latency` is the
    /// device's estimate of the first frame's age.
    pub fn deliver<S: DeviceSample>(&mut self, samples: &[S], latency: Duration) {
        let channels = usize::from(self.channels.max(1));
        let frames = samples.len() / channels;
        let complete = frames.saturating_mul(channels);
        if frames == 0 {
            return;
        }
        let captured = self.clock.now().saturating_sub(latency.min(MAX_LATENCY));
        // A rejected record is counted inside the ring.
        let _written = self.producer.push(
            u64::try_from(captured.as_nanos()).unwrap_or(u64::MAX),
            u32::try_from(frames).unwrap_or(u32::MAX),
            samples.iter().take(complete).map(|sample| sample.to_f32()),
        );
    }
}
