//! Contract suite for the capture ports (ADR-0020).
//!
//! Screen, camera, and microphone ports share one contract; a subject adapts
//! a concrete port and supplies a scripted way to produce media and to lose
//! the source (a synthetic source or a fault seam in a real adapter).

use framelet_capture_api::{AudioSamples, SourceDescriptor};

use crate::data_plane::{
    AudioSink, AudioStream, Received, StreamEnd, StreamMonitor, VideoSink, VideoStream,
    audio_channel, video_channel,
};
use crate::ports::{
    CameraCapturePort, CaptureSessionId, MicrophoneCapturePort, PortError, ScreenCapturePort,
    SelectedSource,
};

/// Capacity of the sinks the capture suites hand to an adapter; large enough
/// that the suites never trigger the overload policy.
const SUITE_CAPACITY: usize = 16;

/// A sink type a capture port accepts. Implemented for [`VideoSink`] and
/// [`AudioSink`].
pub trait ContractSink: Send + Sized + 'static {
    /// Consuming end kept alive by the suite.
    type Stream: Send;
    /// Creates a bounded channel and a monitor for it.
    fn bounded(capacity: usize) -> (Self, Self::Stream, StreamMonitor);
    /// Takes the next payload out of the stream *by value* and returns its
    /// sample buffer as bytes. Implementations destructure the payload into
    /// its owned `Vec`, so a payload that borrowed from or shared a buffer
    /// with the adapter would not compile here.
    fn take_payload(stream: &mut Self::Stream) -> Option<Vec<u8>>;
}

impl ContractSink for VideoSink {
    type Stream = VideoStream;
    fn bounded(capacity: usize) -> (Self, Self::Stream, StreamMonitor) {
        match video_channel(capacity) {
            Ok((sink, stream)) => {
                let monitor = sink.monitor();
                (sink, stream, monitor)
            }
            Err(error) => panic!("suite capacity rejected: {error}"),
        }
    }
    fn take_payload(stream: &mut Self::Stream) -> Option<Vec<u8>> {
        match stream.try_recv() {
            Received::Item(frame) => {
                let owned: Vec<u8> = frame.data;
                Some(owned)
            }
            Received::Empty | Received::Ended(_) => None,
        }
    }
}

impl ContractSink for AudioSink {
    type Stream = AudioStream;
    fn bounded(capacity: usize) -> (Self, Self::Stream, StreamMonitor) {
        match audio_channel(capacity) {
            Ok((sink, stream)) => {
                let monitor = sink.monitor();
                (sink, stream, monitor)
            }
            Err(error) => panic!("suite capacity rejected: {error}"),
        }
    }
    fn take_payload(stream: &mut Self::Stream) -> Option<Vec<u8>> {
        match stream.try_recv() {
            Received::Item(packet) => Some(match packet.block.samples {
                AudioSamples::F32(owned) => owned.into_iter().flat_map(f32::to_le_bytes).collect(),
                AudioSamples::I16(owned) => owned.into_iter().flat_map(i16::to_le_bytes).collect(),
            }),
            Received::Empty | Received::Ended(_) => None,
        }
    }
}

type ListFn<P> = fn(&mut P) -> Result<Vec<SourceDescriptor>, PortError>;
type StartFn<P, S> = fn(&mut P, &SelectedSource, S) -> Result<CaptureSessionId, PortError>;
type StopFn<P> = fn(&mut P, &CaptureSessionId) -> Result<(), PortError>;

/// The complete surface of a capture port: enumerate, start with an owned
/// sink, stop. The types are spelled out in core-owned terms, so a port
/// method that changed its signature to an adapter or borrowed payload type
/// stops this module from compiling (REQ-CAP-02).
pub struct PortSurface<P: ?Sized, S>(ListFn<P>, StartFn<P, S>, StopFn<P>);

/// Surface of [`ScreenCapturePort`].
pub const SCREEN_SURFACE: PortSurface<dyn ScreenCapturePort, VideoSink> = PortSurface(
    <dyn ScreenCapturePort>::list_sources,
    <dyn ScreenCapturePort>::start,
    <dyn ScreenCapturePort>::stop,
);
/// Surface of [`CameraCapturePort`].
pub const CAMERA_SURFACE: PortSurface<dyn CameraCapturePort, VideoSink> = PortSurface(
    <dyn CameraCapturePort>::list_sources,
    <dyn CameraCapturePort>::start,
    <dyn CameraCapturePort>::stop,
);
/// Surface of [`MicrophoneCapturePort`].
pub const MICROPHONE_SURFACE: PortSurface<dyn MicrophoneCapturePort, AudioSink> = PortSurface(
    <dyn MicrophoneCapturePort>::list_sources,
    <dyn MicrophoneCapturePort>::start,
    <dyn MicrophoneCapturePort>::stop,
);

impl<P: ?Sized, S> PortSurface<P, S> {
    /// Enumerates and starts the first source through the surface alone, then
    /// stops it: these three operations are all a capture port needs.
    pub fn exercise(&self, port: &mut P, sink: S) {
        let sources = (self.0)(port).unwrap_or_else(|error| panic!("list failed: {error}"));
        let descriptor = sources
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("no source enumerated"));
        let source = SelectedSource {
            id: descriptor.id,
            display_name: descriptor.name,
        };
        let session = (self.1)(port, &source, sink)
            .unwrap_or_else(|error| panic!("start of an enumerated source failed: {error}"));
        assert_eq!((self.2)(port, &session), Ok(()));
    }
}

/// A capture adapter under test.
pub trait CaptureSubject {
    /// Sink type of the adapter's port.
    type Sink: ContractSink;
    /// Returns a source the adapter can start.
    fn source(&mut self) -> SelectedSource;
    /// Returns a source that does not exist.
    fn missing_source(&mut self) -> SelectedSource;
    /// Calls the port's `start`.
    fn start(
        &mut self,
        source: &SelectedSource,
        sink: Self::Sink,
    ) -> Result<CaptureSessionId, PortError>;
    /// Calls the port's `stop`.
    fn stop(&mut self, session: &CaptureSessionId) -> Result<(), PortError>;
    /// Makes the source of `session` produce `count` media items.
    fn produce(&mut self, session: &CaptureSessionId, count: usize);
    /// Makes the source of `session` disappear.
    fn lose_source(&mut self, session: &CaptureSessionId);
}

fn started<S: CaptureSubject>(
    subject: &mut S,
) -> (
    CaptureSessionId,
    StreamMonitor,
    <S::Sink as ContractSink>::Stream,
) {
    let (sink, stream, monitor) = S::Sink::bounded(SUITE_CAPACITY);
    let source = subject.source();
    let session = subject
        .start(&source, sink)
        .unwrap_or_else(|error| panic!("start failed: {error}"));
    (session, monitor, stream)
}

/// Produced media reaches the sink in order and stop ends the stream.
pub fn delivers_produced_media_to_its_sink<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (session, monitor, _stream) = started(&mut subject);
    subject.produce(&session, 3);
    let stats = monitor.stats();
    assert_eq!(stats.accepted, 3, "every produced item must reach the sink");
    assert_eq!(stats.end, None, "stream must stay open while capturing");
    assert_eq!(subject.stop(&session), Ok(()));
    assert_eq!(monitor.stats().end, Some(StreamEnd::Stopped));
}

/// Stop releases the sink before returning and can be repeated (REQ-LIFE-11).
pub fn stop_is_idempotent_and_releases_sink<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (session, monitor, _stream) = started(&mut subject);
    assert_eq!(subject.stop(&session), Ok(()));
    assert_eq!(
        monitor.stats().end,
        Some(StreamEnd::Stopped),
        "stop must release the sink before returning"
    );
    assert_eq!(subject.stop(&session), Ok(()), "second stop must succeed");
    subject.produce(&session, 1);
    assert_eq!(
        monitor.stats().accepted,
        0,
        "nothing is delivered after stop"
    );
}

/// A start that fails reports a typed error and releases the sink.
pub fn failed_start_is_typed_and_releases_sink<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (sink, _stream, monitor) = S::Sink::bounded(SUITE_CAPACITY);
    let missing = subject.missing_source();
    assert_eq!(
        subject.start(&missing, sink),
        Err(PortError::SourceUnavailable),
        "a missing source must be reported as SourceUnavailable"
    );
    assert_eq!(
        monitor.stats().end,
        Some(StreamEnd::Stopped),
        "a failed start must not keep the sink"
    );
}

/// Source loss is reported through the sink, never silently, and a later
/// stop still succeeds.
pub fn source_loss_is_reported_through_the_sink<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (session, monitor, _stream) = started(&mut subject);
    subject.produce(&session, 1);
    subject.lose_source(&session);
    assert!(
        monitor.source_lost(),
        "loss must end the stream as SourceLost"
    );
    assert_eq!(monitor.stats().accepted, 1, "media before the loss is kept");
    assert_eq!(
        subject.stop(&session),
        Ok(()),
        "stop after loss must succeed"
    );
    assert_eq!(monitor.stats().end, Some(StreamEnd::SourceLost));
}

/// Two sessions of the same adapter get distinct identities.
pub fn sessions_are_distinct<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (first, _, _first_stream) = started(&mut subject);
    assert_eq!(subject.stop(&first), Ok(()));
    let (second, _, _second_stream) = started(&mut subject);
    assert_ne!(first, second, "capture session ids must not be reused");
    assert_eq!(subject.stop(&second), Ok(()));
}

/// Payloads are owned: they stay intact while the adapter keeps producing and
/// after the adapter itself is gone (REQ-CAP-02).
pub fn payloads_are_owned_and_outlive_the_adapter<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    let mut subject = make();
    let (session, _monitor, mut stream) = started(&mut subject);
    subject.produce(&session, 1);
    let taken = S::Sink::take_payload(&mut stream)
        .unwrap_or_else(|| panic!("produced payload must be receivable"));
    let before = taken.clone();
    subject.produce(&session, 2);
    assert_eq!(subject.stop(&session), Ok(()));
    drop(subject);
    assert!(!taken.is_empty(), "payload must carry samples");
    assert_eq!(taken, before, "a received payload must never change");
    let mut remaining = 0;
    while S::Sink::take_payload(&mut stream).is_some() {
        remaining += 1;
    }
    assert_eq!(remaining, 2, "queued payloads must outlive the adapter");
}

/// Runs every capture suite.
pub fn run_all<S: CaptureSubject>(mut make: impl FnMut() -> S) {
    delivers_produced_media_to_its_sink(&mut make);
    stop_is_idempotent_and_releases_sink(&mut make);
    failed_start_is_typed_and_releases_sink(&mut make);
    source_loss_is_reported_through_the_sink(&mut make);
    sessions_are_distinct(&mut make);
    payloads_are_owned_and_outlive_the_adapter(&mut make);
}
