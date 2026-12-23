#![forbid(unsafe_code)]
//! Capture worker: turns ring records into owned blocks for the core's sink
//! and makes every loss explicit.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use framelet_capture_api::AudioBlock;
use framelet_core::data_plane::{AudioDelivery, AudioSink};
use framelet_core::ports::MonotonicClock;

use crate::InputFormat;
use crate::ring::{Consumer, Record};
use crate::tap::StreamStatus;

const POLL_INTERVAL: Duration = Duration::from_millis(10);
/// Hole between two callbacks that is loss even if the device reports none.
/// Callback scheduling jitter stays far below it.
const STALL: Duration = Duration::from_millis(250);
/// A device that delivers nothing for this long is treated as lost.
pub const SILENT_DEVICE: Duration = Duration::from_secs(5);

/// Everything one capture worker owns.
pub struct Worker {
    pub consumer: Consumer,
    pub sink: AudioSink,
    pub status: Arc<StreamStatus>,
    pub stop: Arc<AtomicBool>,
    pub clock: Arc<dyn MonotonicClock>,
    pub format: InputFormat,
}

/// Progress of the stream so far.
struct Position {
    /// Capture time of the last delivered record.
    last_timestamp: Option<u64>,
    /// Where the next record should start if nothing is missing.
    expected: Option<u64>,
    /// Ring losses already reported to the sink.
    reported: u32,
    /// Frames delivered or reported lost so far.
    frames: u64,
    overrun: bool,
}

impl Worker {
    /// Runs until the adapter stops the stream or the device is lost.
    pub fn run(mut self) {
        let mut position = Position {
            last_timestamp: None,
            expected: None,
            reported: 0,
            frames: 0,
            overrun: false,
        };
        let mut samples = Vec::new();
        let mut last_audio = self.clock.now();
        loop {
            // Read the flags first: whatever was written before they were set
            // is then guaranteed to be drained below.
            let stopping = self.stop.load(Ordering::Acquire);
            let lost = self.status.is_lost();
            position.overrun |= self.status.take_overrun();
            while let Some(record) = self.consumer.pop(&mut samples) {
                last_audio = self.clock.now();
                self.deliver(&mut position, record, std::mem::take(&mut samples));
            }
            let silent = self.clock.now().saturating_sub(last_audio) >= SILENT_DEVICE;
            if stopping || lost || silent {
                self.report_ring_loss(&mut position, self.consumer.lost_frames(), 0);
                if !stopping {
                    self.sink.report_source_lost();
                }
                return;
            }
            std::thread::park_timeout(POLL_INTERVAL);
        }
    }

    /// Reports the larger of the ring's own count and `observed`: both
    /// describe the same hole.
    fn report_ring_loss(&mut self, position: &mut Position, total: u32, observed: u64) {
        let ring = u64::from(total.wrapping_sub(position.reported));
        position.reported = total;
        let lost = ring.max(observed);
        self.sink.report_lost_frames(lost);
        position.frames = position.frames.saturating_add(lost);
    }

    fn deliver(&mut self, position: &mut Position, record: Record, samples: Vec<f32>) {
        let rate = u64::from(self.format.sample_rate.max(1));
        let frames = samples.len() as u64 / u64::from(self.format.channels.max(1));
        let hole = position.expected.map_or(0, |expected| {
            record.timestamp_nanos.saturating_sub(expected)
        });
        let overrun = std::mem::take(&mut position.overrun);
        let mut observed = 0;
        if overrun || u128::from(hole) >= STALL.as_nanos() {
            observed = frames_in(hole, rate);
        }
        if overrun {
            // The device names no amount; the loss must still be visible.
            observed = observed.max(1);
        }
        self.report_ring_loss(position, record.lost_frames, observed);

        // Callback times jitter; the timeline needs strictly increasing ones.
        let timestamp = position
            .last_timestamp
            .map_or(record.timestamp_nanos, |last| {
                record.timestamp_nanos.max(last.saturating_add(1))
            });
        position.last_timestamp = Some(timestamp);
        position.expected =
            Some(timestamp.saturating_add(frames.saturating_mul(1_000_000_000) / rate));
        let block = AudioBlock::new(
            self.format.sample_rate,
            self.format.channels,
            Duration::from_nanos(timestamp),
            Some(position.frames),
            samples,
        );
        position.frames = position.frames.saturating_add(frames);
        match block {
            // A full queue marks the gap itself; a closed one means the media
            // pipeline ended and the application is about to stop us.
            Ok(block) => match self.sink.try_send(block) {
                AudioDelivery::Accepted
                | AudioDelivery::Discontinuity { .. }
                | AudioDelivery::Closed => {}
            },
            // Non-finite samples from the device: unusable, so lost.
            Err(_) => self.sink.report_lost_frames(frames),
        }
    }
}

fn frames_in(nanos: u64, rate: u64) -> u64 {
    u64::try_from(u128::from(nanos).saturating_mul(u128::from(rate)) / 1_000_000_000)
        .unwrap_or(u64::MAX)
}
