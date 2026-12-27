#![forbid(unsafe_code)]
//! A running GStreamer pipeline that delivers BGRA pictures.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use framelet_capture_api::{CaptureError, VideoFrame};
use framelet_core::ports::{MonotonicClock, PortError};
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSink;
use gstreamer_video::prelude::*;

use crate::feed::{Picture, PictureSource};
use crate::frame::owned_frame;

/// How long a source may take to deliver its first picture.
const FIRST_PICTURE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long to wait for the message that explains a failed call.
const ERROR_WAIT: gst::ClockTime = gst::ClockTime::from_mseconds(500);

/// Fails unless GStreamer was started, which only happens under the plugin
/// rules of ADR-0031. This crate never starts it.
pub fn require_gstreamer() -> Result<(), PortError> {
    if gst::INITIALIZED.load(Ordering::SeqCst) {
        Ok(())
    } else {
        Err(PortError::CaptureFailed("GStreamer is not running".into()))
    }
}

pub fn failed(reason: impl std::fmt::Display) -> PortError {
    PortError::CaptureFailed(reason.to_string())
}

/// Maps a GStreamer error to the reason the user can act on.
fn map_error(error: &gst::glib::Error) -> PortError {
    match error.kind::<gst::ResourceError>() {
        Some(gst::ResourceError::NotFound) => PortError::SourceUnavailable,
        Some(gst::ResourceError::NotAuthorized) => PortError::PermissionDenied,
        _ => failed(error),
    }
}

/// How a source behaves.
pub struct Behaviour {
    /// Longest silence before the source counts as lost. `None` for sources
    /// that send nothing while the picture stays the same.
    pub silence_limit: Option<Duration>,
    /// Whether the source tells when a picture was taken. Screen sources do
    /// not: after a pause without changes the time of the first new picture is
    /// the start of the pause. Their pictures count as taken on arrival, a few
    /// hundredths of a second late.
    pub timed: bool,
}

/// Runs `source ! tail ! appsink`.
pub struct Pictures {
    pipeline: gst::Pipeline,
    sink: AppSink,
    bus: gst::Bus,
    clock: Arc<dyn MonotonicClock>,
    behaviour: Behaviour,
    sequence: u64,
    newest: Duration,
    last_seen: Instant,
    /// Arrived while opening.
    first: Option<VideoFrame>,
    /// Released after the pipeline has stopped.
    _lease: Option<Box<dyn Send>>,
}

impl Pictures {
    /// Starts `source`, converts its pictures with the elements `tail`, and
    /// waits for the first one. `lease` lives as long as the pipeline.
    pub fn open(
        source: &gst::Element,
        tail: &str,
        clock: Arc<dyn MonotonicClock>,
        behaviour: Behaviour,
        lease: Option<Box<dyn Send>>,
    ) -> Result<Self, PortError> {
        let pipeline = gst::Pipeline::new();
        // A slow reader holds the source back; the queue that may drop, and
        // counts it, is the core's.
        let sink = AppSink::builder().sync(false).max_buffers(3).build();
        let tail = gst::parse::bin_from_description(tail, true).map_err(failed)?;
        pipeline
            .add_many([source, tail.upcast_ref(), sink.upcast_ref()])
            .map_err(failed)?;
        gst::Element::link_many([source, tail.upcast_ref(), sink.upcast_ref()]).map_err(failed)?;
        let bus = pipeline
            .bus()
            .ok_or_else(|| failed("the capture pipeline has no message bus"))?;
        let mut pictures = Self {
            pipeline,
            sink,
            bus,
            clock,
            behaviour,
            sequence: 0,
            newest: Duration::ZERO,
            last_seen: Instant::now(),
            first: None,
            _lease: lease,
        };
        if let Err(error) = pictures.pipeline.set_state(gst::State::Playing) {
            return Err(pictures.reason(error));
        }
        let deadline = Instant::now() + FIRST_PICTURE_TIMEOUT;
        while Instant::now() < deadline {
            pictures.last_seen = Instant::now();
            match pictures.receive(Duration::from_millis(100)) {
                Picture::Frame(frame) => {
                    pictures.first = Some(frame);
                    return Ok(pictures);
                }
                Picture::Nothing => {}
                Picture::Lost(error) => return Err(error),
            }
        }
        Err(failed("the source sends no picture"))
    }

    /// The posted error behind a failed call, which itself names no cause.
    fn reason(&self, fallback: impl std::fmt::Display) -> PortError {
        self.bus
            .timed_pop_filtered(ERROR_WAIT, &[gst::MessageType::Error])
            .and_then(|message| posted_error(&message))
            .unwrap_or_else(|| failed(fallback))
    }

    fn receive(&mut self, timeout: Duration) -> Picture {
        let timeout = gst::ClockTime::try_from(timeout).unwrap_or(gst::ClockTime::ZERO);
        if let Some(sample) = self.sink.try_pull_sample(timeout) {
            self.last_seen = Instant::now();
            return match self.convert(&sample) {
                Ok(frame) => Picture::Frame(frame),
                Err(error) => Picture::Lost(failed(format_args!("{error:?}"))),
            };
        }
        if let Some(error) = self
            .bus
            .pop_filtered(&[gst::MessageType::Error])
            .and_then(|message| posted_error(&message))
        {
            return Picture::Lost(error);
        }
        if self.sink.is_eos() {
            return Picture::Lost(PortError::SourceUnavailable);
        }
        match self.behaviour.silence_limit {
            Some(limit) if self.last_seen.elapsed() > limit => {
                Picture::Lost(PortError::SourceUnavailable)
            }
            _ => Picture::Nothing,
        }
    }

    fn convert(&mut self, sample: &gst::Sample) -> Result<VideoFrame, CaptureError> {
        let invalid = CaptureError::InvalidVideoLayout;
        let timestamp = self.timestamp(sample);
        let info = sample
            .caps()
            .and_then(|caps| gstreamer_video::VideoInfo::from_caps(caps).ok())
            .ok_or_else(|| invalid.clone())?;
        let buffer = sample.buffer().ok_or_else(|| invalid.clone())?;
        // Knows the row length the driver really used.
        let mapped = gstreamer_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info)
            .map_err(|_| invalid.clone())?;
        let stride = mapped
            .plane_stride()
            .first()
            .copied()
            .ok_or_else(|| invalid.clone())?;
        let data = mapped.plane_data(0).map_err(|_| invalid)?;
        let frame = owned_frame(
            (mapped.width(), mapped.height()),
            stride,
            data,
            timestamp,
            self.sequence,
        )?;
        self.sequence = self.sequence.saturating_add(1);
        Ok(frame)
    }

    /// When the picture was taken, on the shared clock: now minus the time it
    /// spent in the pipeline. Never goes back.
    fn timestamp(&mut self, sample: &gst::Sample) -> Duration {
        let now = self.clock.now();
        let running = self.pipeline.current_running_time();
        let taken = sample
            .buffer()
            .and_then(gst::BufferRef::pts)
            .and_then(|pts| {
                sample
                    .segment()?
                    .downcast_ref::<gst::ClockTime>()?
                    .to_running_time(pts)
            });
        let age = match (running, taken) {
            (Some(running), Some(taken)) if self.behaviour.timed => running.saturating_sub(taken),
            _ => gst::ClockTime::ZERO,
        };
        self.newest = self.newest.max(now.saturating_sub(age.into()));
        self.newest
    }
}

fn posted_error(message: &gst::MessageRef) -> Option<PortError> {
    match message.view() {
        gst::MessageView::Error(error) => Some(map_error(&error.error())),
        _ => None,
    }
}

impl PictureSource for Pictures {
    fn next(&mut self, timeout: Duration) -> Picture {
        match self.first.take() {
            Some(frame) => Picture::Frame(frame),
            None => self.receive(timeout),
        }
    }
}

impl Drop for Pictures {
    fn drop(&mut self) {
        // Nothing can be reported here; the device is released either way.
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Clock(Instant);

    impl MonotonicClock for Clock {
        fn now(&self) -> Duration {
            self.0.elapsed()
        }
    }

    fn open(source: &str, tail: &str, silence: Option<Duration>) -> Result<Pictures, PortError> {
        gst::init().unwrap();
        let source = gst::parse::bin_from_description(source, true).unwrap();
        Pictures::open(
            source.upcast_ref(),
            tail,
            Arc::new(Clock(Instant::now())),
            Behaviour {
                silence_limit: silence,
                timed: silence.is_some(),
            },
            None,
        )
    }

    fn collect(pictures: &mut Pictures) -> (Vec<VideoFrame>, PortError) {
        let mut frames = Vec::new();
        loop {
            match pictures.next(Duration::from_millis(100)) {
                Picture::Frame(frame) => frames.push(frame),
                Picture::Nothing => {}
                Picture::Lost(error) => return (frames, error),
            }
        }
    }

    #[test]
    fn live_pictures_keep_their_distance_in_time_until_the_source_ends() {
        let mut pictures = open(
            "videotestsrc is-live=true num-buffers=10 pattern=red \
             ! capsfilter caps=video/x-raw,format=BGRA,width=62,height=30,framerate=20/1",
            "identity",
            Some(Duration::from_secs(5)),
        )
        .unwrap();
        let (frames, end) = collect(&mut pictures);
        assert_eq!(end, PortError::SourceUnavailable);
        assert_eq!(frames.len(), 10);
        for (index, frame) in frames.iter().enumerate() {
            assert_eq!((frame.metadata.width, frame.metadata.height), (62, 30));
            assert_eq!(frame.metadata.sequence, index as u64);
            assert_eq!(frame.data[..4], [0, 0, 255, 255]);
        }
        for pair in frames.windows(2) {
            let step = pair[1].metadata.timestamp - pair[0].metadata.timestamp;
            assert!(step.abs_diff(Duration::from_millis(50)) < Duration::from_millis(25));
        }
    }

    #[test]
    fn a_silent_source_is_lost_only_when_it_may_not_be_silent() {
        let source = "videotestsrc is-live=true \
                      ! capsfilter caps=video/x-raw,format=BGRA,width=16,height=16,framerate=1/2";
        let limit = Duration::from_millis(200);
        let (frames, end) = collect(&mut open(source, "identity", Some(limit)).unwrap());
        assert_eq!((frames.len(), end), (1, PortError::SourceUnavailable));

        let mut quiet = open(source, "identity", None).unwrap();
        assert!(matches!(quiet.next(limit), Picture::Frame(_)));
        assert!(matches!(quiet.next(limit * 2), Picture::Nothing));
    }

    #[test]
    fn errors_name_what_the_user_can_do() {
        let result = open("filesrc location=does-not-exist", "identity", None);
        assert_eq!(result.err(), Some(PortError::SourceUnavailable));
        let result = open(
            "videotestsrc ! capsfilter caps=video/x-raw,format=NV12",
            "capsfilter caps=video/x-raw,format=BGRA",
            None,
        );
        assert!(matches!(result.err(), Some(PortError::CaptureFailed(_))));
    }
}
