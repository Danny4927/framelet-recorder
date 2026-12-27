#![forbid(unsafe_code)]
//! One running GStreamer pipeline that encodes an audio track into a file.
//!
//! Every wait is bounded and ends early when the recording is aborted. The
//! pipeline accepts at most one second of audio ahead of the encoder; beyond
//! that the caller waits and the core's bounded queue takes over.

use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use framelet_capture_api::{AudioBlock, AudioSamples};
use framelet_core::ports::PortError;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSrc;

/// How long the encoder may accept nothing before it counts as stuck.
pub const STALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the audio still queued at stop may take to be encoded.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long finishing the file may take.
const FINISH_TIMEOUT: Duration = Duration::from_secs(10);
/// Pause between two looks at a full queue or a missing end of stream.
const WAIT: Duration = Duration::from_millis(5);
/// How long to wait for the message that explains a failed call.
const ERROR_WAIT: gst::ClockTime = gst::ClockTime::from_mseconds(500);
/// Bytes of one sample; the pipeline is always fed 32-bit floats.
pub const SAMPLE_BYTES: u64 = 4;
/// Silence is encoded in pieces of a tenth of a second.
const SILENCE_PIECES_PER_SECOND: u32 = 10;

/// Ends the work of one recording from outside, also while the encoder is slow.
#[derive(Default)]
pub struct Interrupt {
    aborted: AtomicBool,
    drain_deadline: OnceLock<Instant>,
}

impl Interrupt {
    /// The recording is discarded; nothing more has to be written.
    pub fn abort(&self) {
        self.aborted.store(true, Ordering::Release);
    }

    /// Capture has stopped; what is still queued has to be encoded in time.
    pub fn start_drain(&self) {
        let _ = self.drain_deadline.set(Instant::now() + DRAIN_TIMEOUT);
    }

    pub fn check_abort(&self) -> Result<(), PortError> {
        if self.aborted.load(Ordering::Acquire) {
            return Err(PortError::Failed("recording aborted".into()));
        }
        Ok(())
    }

    /// How much was lost is unknown: the rest was never looked at.
    pub fn check_drain(&self) -> Result<(), PortError> {
        match self.drain_deadline.get() {
            Some(deadline) if Instant::now() > *deadline => {
                Err(PortError::PipelineOverrun { lost_frames: 0 })
            }
            _ => Ok(()),
        }
    }
}

/// Encodes one track. Dropping it stops GStreamer and keeps the file as is.
pub struct AudioPipeline {
    pipeline: gst::Pipeline,
    source: AppSrc,
    bus: gst::Bus,
    path: PathBuf,
    interrupt: Arc<Interrupt>,
    sample_rate: u32,
    /// Channels that are encoded, see [`encoded_channels`].
    channels: u16,
    max_queued_bytes: u64,
    frames: u64,
}

/// Mono and stereo are kept. A device with more channels gives no reliable
/// speaker layout, so its channels are mixed to mono in equal parts.
pub const fn encoded_channels(channels: u16) -> u16 {
    if channels <= 2 { channels } else { 1 }
}

/// Little-endian float samples as they are encoded, without `skip` frames.
pub fn encoded_bytes(block: &AudioBlock, skip: usize) -> Vec<u8> {
    let channels = usize::from(block.channels.max(1));
    let start = skip.saturating_mul(channels);
    let samples: Vec<f32> = match &block.samples {
        AudioSamples::F32(samples) => samples.iter().skip(start).copied().collect(),
        AudioSamples::I16(samples) => samples
            .iter()
            .skip(start)
            .map(|sample| f32::from(*sample) / 32_768.0)
            .collect(),
    };
    if encoded_channels(block.channels) == block.channels {
        return samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    }
    samples
        .chunks_exact(channels)
        .flat_map(|frame| (frame.iter().sum::<f32>() / f32::from(block.channels)).to_le_bytes())
        .collect()
}

pub fn failed(reason: impl std::fmt::Display) -> PortError {
    PortError::EncoderFailed(reason.to_string())
}

/// Maps a GStreamer error to the reason the user can act on.
fn map_error(error: &gst::glib::Error) -> PortError {
    match error.kind::<gst::ResourceError>() {
        Some(gst::ResourceError::NoSpaceLeft) => PortError::StorageExhausted,
        Some(gst::ResourceError::NotAuthorized) => PortError::PermissionDenied,
        _ => failed(format_args!("the media pipeline failed: {error}")),
    }
}

pub fn posted_error(message: &gst::MessageRef) -> Option<PortError> {
    match message.view() {
        gst::MessageView::Error(error) => Some(map_error(&error.error())),
        _ => None,
    }
}

/// A recording that is encoded except for the end of its file.
pub trait Unfinished: Send {
    /// Encodes everything accepted, completes the container, closes the file,
    /// and forces it to the storage device.
    fn finish(self: Box<Self>) -> Result<(), PortError>;
}

/// Waits for the end of the stream, which was announced before, closes the
/// file, and forces it to the storage device.
pub fn complete(
    pipeline: &gst::Pipeline,
    bus: &gst::Bus,
    interrupt: &Interrupt,
    path: &Path,
) -> Result<(), PortError> {
    let deadline = Instant::now() + FINISH_TIMEOUT;
    // Nothing but this loop may read the bus now: it must see the end.
    loop {
        interrupt.check_abort()?;
        let end = bus.timed_pop_filtered(
            gst::ClockTime::from_mseconds(20),
            &[gst::MessageType::Eos, gst::MessageType::Error],
        );
        match end.as_ref().map(|message| message.view()) {
            Some(gst::MessageView::Eos(_)) => break,
            Some(gst::MessageView::Error(error)) => return Err(map_error(&error.error())),
            _ if Instant::now() > deadline => {
                return Err(failed("the recording could not be finished in time"));
            }
            _ => {}
        }
    }
    // The file is closed on the way to this state; a failure shows here.
    pipeline
        .set_state(gst::State::Null)
        .map_err(|error| reason(bus, error))?;
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| map_io_error(&error))
}

/// The posted error behind a failed call, which itself names no cause.
pub fn reason(bus: &gst::Bus, fallback: impl std::fmt::Display) -> PortError {
    bus.timed_pop_filtered(ERROR_WAIT, &[gst::MessageType::Error])
        .and_then(|message| posted_error(&message))
        .unwrap_or_else(|| failed(format_args!("the media pipeline failed: {fallback}")))
}

impl AudioPipeline {
    /// Starts a pipeline for audio with the layout of `block`. `encoding`
    /// names the elements between raw audio and file.
    pub fn start(
        encoding: &str,
        path: &Path,
        block: &AudioBlock,
        interrupt: Arc<Interrupt>,
    ) -> Result<Self, PortError> {
        let sample_rate = block.sample_rate;
        let channels = encoded_channels(block.channels);
        let max_queued_bytes = u64::from(sample_rate)
            .saturating_mul(u64::from(channels))
            .saturating_mul(SAMPLE_BYTES);
        // One fixed encoder rate: Opus supports few, and 48 kHz is the only
        // one that loses nothing from any common microphone (ADR-0030).
        let description = format!(
            "appsrc name=source format=time block=false max-bytes={max_queued_bytes} \
             caps=audio/x-raw,format=F32LE,layout=interleaved,rate={sample_rate},channels={channels} \
             ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels={channels} \
             ! {encoding} ! filesink name=output buffer-mode=unbuffered"
        );
        let pipeline = gst::parse::launch(&description)
            .map_err(failed)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| failed("the media pipeline has an unexpected type"))?;
        let source = pipeline
            .by_name("source")
            .and_then(|element| element.downcast::<AppSrc>().ok())
            .ok_or_else(|| failed("the media pipeline has no source"))?;
        let output = pipeline
            .by_name("output")
            .ok_or_else(|| failed("the media pipeline has no output"))?;
        // Set apart from the description, so no path is ever parsed.
        output.set_property("location", path);
        let bus = pipeline
            .bus()
            .ok_or_else(|| failed("the media pipeline has no message bus"))?;
        let started = Self {
            pipeline,
            source,
            bus,
            path: path.to_path_buf(),
            interrupt,
            sample_rate,
            channels,
            max_queued_bytes,
            frames: 0,
        };
        if let Err(error) = started.pipeline.set_state(gst::State::Playing) {
            return Err(started.reason(error));
        }
        Ok(started)
    }

    /// Appends `frames` frames of silence.
    pub fn write_silence(&mut self, mut frames: u64) -> Result<(), PortError> {
        let piece = u64::from((self.sample_rate / SILENCE_PIECES_PER_SECOND).max(1));
        while frames > 0 {
            let length = frames.min(piece);
            let bytes = length
                .checked_mul(u64::from(self.channels).saturating_mul(SAMPLE_BYTES))
                .and_then(|bytes| usize::try_from(bytes).ok())
                .ok_or_else(|| failed("silence length overflows"))?;
            self.push(vec![0; bytes], length)?;
            frames = frames.saturating_sub(length);
        }
        Ok(())
    }

    /// Appends a block without its first `skip` frames.
    pub fn write_block(&mut self, block: &AudioBlock, skip: u64) -> Result<(), PortError> {
        let skip = usize::try_from(skip).unwrap_or(usize::MAX);
        let frames = block.frame_count().saturating_sub(skip);
        self.push(
            encoded_bytes(block, skip),
            u64::try_from(frames).unwrap_or(u64::MAX),
        )
    }

    fn push(&mut self, bytes: Vec<u8>, frames: u64) -> Result<(), PortError> {
        if frames == 0 {
            return Ok(());
        }
        self.wait_for_room()?;
        let end = self
            .frames
            .checked_add(frames)
            .ok_or_else(|| failed("recording length overflows"))?;
        let (start_time, end_time) = (self.time(self.frames)?, self.time(end)?);
        let mut buffer = gst::Buffer::from_mut_slice(bytes);
        if let Some(buffer) = buffer.get_mut() {
            buffer.set_pts(start_time);
            buffer.set_duration(end_time.saturating_sub(start_time));
        }
        self.source
            .push_buffer(buffer)
            .map_err(|error| self.reason(error))?;
        self.frames = end;
        Ok(())
    }

    /// Presentation time of a frame. Computed from the count, so rounding
    /// never adds up.
    fn time(&self, frame: u64) -> Result<gst::ClockTime, PortError> {
        let nanos = u128::from(frame)
            .saturating_mul(1_000_000_000)
            .checked_div(u128::from(self.sample_rate))
            .and_then(|nanos| u64::try_from(nanos).ok())
            .filter(|nanos| *nanos < u64::MAX)
            .ok_or_else(|| failed("recording length overflows"))?;
        Ok(gst::ClockTime::from_nseconds(nanos))
    }

    fn wait_for_room(&self) -> Result<(), PortError> {
        let mut level = self.source.current_level_bytes();
        let mut progress = Instant::now();
        loop {
            self.check()?;
            let now = self.source.current_level_bytes();
            if now < self.max_queued_bytes {
                return Ok(());
            }
            if now < level {
                progress = Instant::now();
            }
            level = now;
            if progress.elapsed() > STALL_TIMEOUT {
                return Err(failed("the encoder accepts no more audio"));
            }
            std::thread::sleep(WAIT);
        }
    }

    /// Reports an abort, a missed deadline, or an error GStreamer posted
    /// since the last look.
    pub fn check(&self) -> Result<(), PortError> {
        self.interrupt.check_abort()?;
        self.interrupt.check_drain()?;
        // Not `timed_pop_filtered`: with a zero timeout it never looks.
        self.bus
            .pop_filtered(&[gst::MessageType::Error])
            .and_then(|message| posted_error(&message))
            .map_or(Ok(()), Err)
    }

    fn reason(&self, fallback: impl std::fmt::Display) -> PortError {
        reason(&self.bus, fallback)
    }
}

impl Unfinished for AudioPipeline {
    fn finish(self: Box<Self>) -> Result<(), PortError> {
        self.source
            .end_of_stream()
            .map_err(|error| self.reason(error))?;
        complete(&self.pipeline, &self.bus, &self.interrupt, &self.path)
    }
}

impl Drop for AudioPipeline {
    fn drop(&mut self) {
        // Nothing can be reported here; every path that matters checked first.
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}

/// Maps a filesystem error of the output file.
pub fn map_io_error(error: &io::Error) -> PortError {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => PortError::StorageExhausted,
        io::ErrorKind::PermissionDenied => PortError::PermissionDenied,
        _ => failed(format_args!("the recording file failed: {error}")),
    }
}

#[cfg(test)]
#[path = "pipeline_tests.rs"]
mod tests;
