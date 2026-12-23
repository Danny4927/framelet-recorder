#![forbid(unsafe_code)]
//! Port contract and loss tests with a scripted device.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use framelet_capture_api::{AudioSamples, SourceKind};
use framelet_core::contract::capture::{self, CaptureSubject, MICROPHONE_SURFACE};
use framelet_core::contract::fakes::FakeClock;
use framelet_core::data_plane::{AudioStream, Received, StreamEnd, StreamMonitor, audio_channel};

use super::*;

const FORMAT: InputFormat = InputFormat {
    sample_rate: 1000,
    channels: 2,
};
/// 100 ms of stereo audio at 1000 Hz.
const BLOCK: usize = 200;

type Connection = (AudioTap, Arc<StreamStatus>);

/// Holds the callback side while the "device" is open.
#[derive(Clone, Default)]
struct Device(Arc<Mutex<Option<Connection>>>);

impl Device {
    fn lock(&self) -> MutexGuard<'_, Option<Connection>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn deliver(&self, samples: &[f32]) -> bool {
        self.lock()
            .as_mut()
            .map(|(tap, _)| tap.deliver(samples, Duration::ZERO))
            .is_some()
    }

    fn with_status(&self, action: impl FnOnce(&StreamStatus)) {
        if let Some((_, status)) = self.lock().as_ref() {
            action(status);
        }
    }
}

/// Closes the device when the adapter drops its stream.
struct OpenDevice(Device);

impl Drop for OpenDevice {
    fn drop(&mut self) {
        // CPAL's PipeWire host reports its own teardown as a disconnect.
        self.0.with_status(StreamStatus::report_lost);
        std::thread::sleep(Duration::from_millis(30));
        self.0.lock().take();
    }
}

struct ScriptedBackend(Device);

impl InputBackend for ScriptedBackend {
    fn list(&mut self) -> Result<Vec<SourceDescriptor>, PortError> {
        Ok(vec![SourceDescriptor {
            id: source("mic").id,
            name: "Scripted".into(),
            kind: SourceKind::Microphone,
        }])
    }

    fn open(
        &mut self,
        id: &SourceId,
        connect: &mut dyn FnMut(InputFormat) -> Result<Connection, PortError>,
    ) -> Result<Box<dyn Send>, PortError> {
        if id.as_str() != "mic" {
            return Err(PortError::SourceUnavailable);
        }
        *self.0.lock() = Some(connect(FORMAT)?);
        Ok(Box::new(OpenDevice(self.0.clone())))
    }
}

fn source(id: &str) -> SelectedSource {
    SelectedSource {
        id: SourceId::new(id).unwrap(),
        display_name: id.to_owned(),
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

struct Subject {
    device: Device,
    clock: FakeClock,
    port: MicrophoneCapture,
    monitor: Option<StreamMonitor>,
}

impl Subject {
    fn new() -> Self {
        let device = Device::default();
        let clock = FakeClock::default();
        let port = MicrophoneCapture::with_backend(
            Arc::new(clock.clone()),
            Box::new(ScriptedBackend(device.clone())),
        );
        Self {
            device,
            clock,
            port,
            monitor: None,
        }
    }

    fn accepted(&self) -> u64 {
        self.monitor
            .as_ref()
            .map_or(0, |monitor| monitor.stats().accepted)
    }

    fn open(&mut self) -> (CaptureSessionId, AudioStream) {
        let (sink, stream) = audio_channel(64).unwrap();
        let session = CaptureSubject::start(self, &source("mic"), sink).unwrap();
        (session, stream)
    }

    /// Delivers one block of 100 frames and waits until the worker took it.
    fn block(&self) {
        let before = self.accepted();
        self.clock.advance(Duration::from_millis(100));
        assert!(self.device.deliver(&[0.25; BLOCK]));
        wait_until("the block", || self.accepted() > before);
    }
}

impl CaptureSubject for Subject {
    type Sink = AudioSink;

    fn source(&mut self) -> SelectedSource {
        source("mic")
    }
    fn missing_source(&mut self) -> SelectedSource {
        source("unplugged")
    }
    fn start(
        &mut self,
        source: &SelectedSource,
        sink: AudioSink,
    ) -> Result<CaptureSessionId, PortError> {
        self.monitor = Some(sink.monitor());
        self.port.start(source, sink)
    }
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError> {
        self.port.stop(session)
    }
    fn produce(&mut self, _session: &CaptureSessionId, count: usize) {
        for _ in 0..count {
            let before = self.accepted();
            self.clock.advance(Duration::from_millis(100));
            // After stop the device is closed and nothing can be delivered.
            if self.device.deliver(&[0.25; BLOCK]) {
                wait_until("the block", || self.accepted() > before);
            }
        }
    }
    fn lose_source(&mut self, _session: &CaptureSessionId) {
        self.device.with_status(StreamStatus::report_lost);
        let monitor = self.monitor.clone().unwrap();
        wait_until("the loss", || monitor.stats().end.is_some());
    }
}

#[test]
fn microphone_adapter_fulfils_the_capture_contract() {
    capture::run_all(Subject::new);
}

#[test]
fn microphone_adapter_is_complete_with_three_operations() {
    let mut subject = Subject::new();
    let (sink, _stream) = audio_channel(4).unwrap();
    MICROPHONE_SURFACE.exercise(&mut subject.port, sink);
}

#[test]
fn blocks_carry_layout_time_and_position() {
    let mut subject = Subject::new();
    let (session, mut stream) = subject.open();
    subject.block();
    subject.block();
    subject.port.stop(&session).unwrap();
    for (millis, position) in [(100, 0), (200, 100)] {
        let Received::Item(packet) = stream.try_recv() else {
            panic!("block missing");
        };
        assert_eq!(packet.gap_before, None);
        assert_eq!(packet.block.sample_rate, 1000);
        assert_eq!(packet.block.channels, 2);
        assert_eq!(packet.block.timestamp, Duration::from_millis(millis));
        assert_eq!(packet.block.first_sample_position, Some(position));
        assert_eq!(packet.block.samples, AudioSamples::F32(vec![0.25; BLOCK]));
    }
    assert_eq!(stream.try_recv(), Received::Ended(StreamEnd::Stopped));
}

#[test]
fn audio_delivered_just_before_stop_is_kept() {
    let mut subject = Subject::new();
    let (session, stream) = subject.open();
    for _ in 0..20 {
        assert!(subject.device.deliver(&[0.0; 2]));
    }
    subject.port.stop(&session).unwrap();
    assert_eq!(stream.stats().accepted, 20);
}

#[test]
fn ring_overflow_is_reported_as_trailing_loss() {
    let mut subject = Subject::new();
    let (session, stream) = subject.open();
    // One callback larger than the whole ring can never be accepted.
    assert!(subject.device.deliver(&vec![0.0; 20_000]));
    subject.port.stop(&session).unwrap();
    let stats = stream.stats();
    assert_eq!(stats.lost_audio_frames, 10_000);
    assert_eq!(stats.discontinuities, 1);
    assert_eq!(stats.pending_gap.unwrap().lost_frames, 10_000);
}

#[test]
fn ring_overflow_is_marked_on_the_next_block() {
    let mut subject = Subject::new();
    let (session, mut stream) = subject.open();
    assert!(subject.device.deliver(&vec![0.0; 20_000]));
    subject.block();
    subject.port.stop(&session).unwrap();
    let Received::Item(packet) = stream.try_recv() else {
        panic!("block missing");
    };
    assert_eq!(packet.gap_before.unwrap().lost_frames, 10_000);
    assert_eq!(stream.stats().lost_audio_frames, 10_000);
}

#[test]
fn device_stall_and_overrun_are_marked_as_loss() {
    let mut subject = Subject::new();
    let (session, mut stream) = subject.open();
    subject.block();
    subject.block();
    // 300 ms without a callback: more than jitter.
    subject.clock.advance(Duration::from_millis(300));
    subject.block();
    // The device says it discarded audio but the clock shows no hole.
    subject.device.with_status(StreamStatus::report_overrun);
    std::thread::sleep(Duration::from_millis(30));
    subject.block();
    subject.block();
    subject.port.stop(&session).unwrap();
    let mut gaps = Vec::new();
    while let Received::Item(packet) = stream.try_recv() {
        gaps.push(packet.gap_before.map(|gap| gap.lost_frames));
    }
    assert_eq!(gaps, [None, None, Some(300), Some(1), None]);
}

#[test]
fn scheduling_jitter_is_not_loss() {
    let mut subject = Subject::new();
    let (session, stream) = subject.open();
    subject.block();
    subject.clock.advance(Duration::from_millis(200));
    subject.block();
    subject.port.stop(&session).unwrap();
    assert_eq!(stream.stats().discontinuities, 0);
}

#[test]
fn unusable_samples_are_lost_audio_not_a_crash() {
    let mut subject = Subject::new();
    let (session, stream) = subject.open();
    assert!(subject.device.deliver(&[f32::NAN; BLOCK]));
    subject.port.stop(&session).unwrap();
    assert_eq!(stream.stats().accepted, 0);
    assert_eq!(stream.stats().lost_audio_frames, 100);
}

#[test]
fn timestamps_increase_even_if_the_device_clock_does_not() {
    let mut subject = Subject::new();
    let (session, mut stream) = subject.open();
    for _ in 0..3 {
        assert!(subject.device.deliver(&[0.0; 2]));
    }
    subject.port.stop(&session).unwrap();
    let mut last = None;
    while let Received::Item(packet) = stream.try_recv() {
        assert!(Some(packet.block.timestamp) > last);
        last = Some(packet.block.timestamp);
    }
    assert!(last.is_some());
}

/// A device that opens but never delivers must not record nothing forever.
#[test]
fn silent_device_is_reported_as_lost() {
    let mut subject = Subject::new();
    let (session, _stream) = subject.open();
    subject.block();
    subject.clock.advance(worker::SILENT_DEVICE);
    let monitor = subject.monitor.clone().unwrap();
    wait_until("the watchdog", || monitor.source_lost());
    subject.port.stop(&session).unwrap();
}

#[test]
fn dropping_the_adapter_closes_the_device() {
    let mut subject = Subject::new();
    let (_session, stream) = subject.open();
    drop(subject.port);
    assert!(!subject.device.deliver(&[0.0; 2]));
    assert_eq!(stream.stats().end, Some(StreamEnd::Stopped));
}

#[test]
fn device_latency_dates_the_first_frame_within_limits() {
    let (producer, mut consumer) = ring::ring(64).unwrap();
    let clock = FakeClock::default();
    clock.advance(Duration::from_secs(10));
    let mut tap = AudioTap::new(producer, Arc::new(clock), 1);
    tap.deliver(&[0_i16], Duration::from_millis(20));
    tap.deliver(&[0_i16], Duration::from_secs(100));
    let mut samples = Vec::new();
    let mut time = || consumer.pop(&mut samples).unwrap().timestamp_nanos;
    assert_eq!(time(), 9_980_000_000);
    assert_eq!(time(), 9_000_000_000);
}

#[test]
fn device_samples_convert_to_the_nominal_float_range() {
    use crate::tap::DeviceSample;
    assert_eq!(i16::MIN.to_f32(), -1.0);
    assert_eq!(16_384_i16.to_f32(), 0.5);
    assert_eq!(i32::MIN.to_f32(), -1.0);
    assert_eq!((1_i32 << 30).to_f32(), 0.5);
    assert_eq!(0_u16.to_f32(), -1.0);
    assert_eq!(32_768_u16.to_f32(), 0.0);
    assert_eq!(0.25_f32.to_f32(), 0.25);
}

#[test]
fn incomplete_trailing_frame_is_cut_off() {
    let (producer, mut consumer) = ring::ring(64).unwrap();
    let mut tap = AudioTap::new(producer, Arc::new(FakeClock::default()), 2);
    tap.deliver(&[1.0_f32, 2.0, 3.0], Duration::ZERO);
    tap.deliver(&[1.0_f32], Duration::ZERO);
    let mut samples = Vec::new();
    assert!(consumer.pop(&mut samples).is_some());
    assert_eq!(samples, [1.0, 2.0]);
    assert!(consumer.pop(&mut samples).is_none());
}
