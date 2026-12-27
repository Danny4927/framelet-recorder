#![forbid(unsafe_code)]
//! One running GStreamer pipeline that encodes pictures and, if recorded,
//! sound into a file.
//!
//! Nothing here waits: the worker asks for room before it hands something
//! over, so a full input for pictures never keeps sound from arriving and the
//! other way round. The queues behind the encoders hold compressed media
//! until the container has both kinds.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use framelet_capture_api::AudioBlock;
use framelet_core::composition::{FRAMES_PER_SECOND, PictureSize};
use framelet_core::ports::PortError;
use framelet_core::video_track::slot_nanos;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app::AppSrc;

use crate::format::VideoFormat;
use crate::pipeline::{
    Interrupt, SAMPLE_BYTES, Unfinished, complete, encoded_bytes, encoded_channels, failed,
    posted_error, reason,
};

/// Pictures that may wait for the encoder. One of the largest size takes 8 MB.
const QUEUED_PICTURES: u64 = 6;
/// Compressed media of one kind that may wait for the other kind.
const WAITING: &str = "queue max-size-buffers=0 max-size-bytes=0 max-size-time=10000000000";

/// The sound input; it exists only when sound was recorded.
struct Sound {
    source: AppSrc,
    sample_rate: u32,
    channels: u16,
    max_queued_bytes: u64,
    frames: u64,
    ended: bool,
}

/// Encodes one recording. Dropping it stops GStreamer and keeps the file.
pub struct VideoPipeline {
    pipeline: gst::Pipeline,
    pictures: AppSrc,
    picture_bytes: u64,
    sound: Option<Sound>,
    bus: gst::Bus,
    path: PathBuf,
    interrupt: Arc<Interrupt>,
}

fn source(pipeline: &gst::Pipeline, name: &str) -> Result<AppSrc, PortError> {
    pipeline
        .by_name(name)
        .and_then(|element| element.downcast::<AppSrc>().ok())
        .ok_or_else(|| failed("the media pipeline has no source"))
}

impl VideoPipeline {
    /// Starts a pipeline for pictures of `size` and sound with the layout of
    /// `sound`.
    pub fn start(
        format: VideoFormat,
        kilobits_per_second: u32,
        path: &Path,
        size: PictureSize,
        sound: Option<&AudioBlock>,
        interrupt: Arc<Interrupt>,
    ) -> Result<Self, PortError> {
        let mut description = format!(
            "{} name=container ! filesink name=output buffer-mode=unbuffered \
             appsrc name=pictures format=time block=false max-bytes=0 \
             caps=video/x-raw,format=BGRx,width={},height={},framerate={FRAMES_PER_SECOND}/1 \
             ! videoconvert n-threads=2 ! {} ! {WAITING} ! container.",
            format.container(),
            size.width(),
            size.height(),
            format.video_encoding(kilobits_per_second),
        );
        if let Some(block) = sound {
            let (rate, channels) = (block.sample_rate, encoded_channels(block.channels));
            description.push_str(&format!(
                " appsrc name=sound format=time block=false max-bytes=0 \
                 caps=audio/x-raw,format=F32LE,layout=interleaved,rate={rate},channels={channels} \
                 ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels={channels} \
                 ! {} ! {WAITING} ! container.",
                format.audio_encoding()
            ));
        }
        let pipeline = gst::parse::launch(&description)
            .map_err(failed)?
            .downcast::<gst::Pipeline>()
            .map_err(|_| failed("the media pipeline has an unexpected type"))?;
        let output = pipeline
            .by_name("output")
            .ok_or_else(|| failed("the media pipeline has no output"))?;
        // Set apart from the description, so no path is ever parsed.
        output.set_property("location", path);
        let sound = match sound {
            None => None,
            Some(block) => {
                let channels = encoded_channels(block.channels);
                Some(Sound {
                    source: source(&pipeline, "sound")?,
                    sample_rate: block.sample_rate,
                    channels,
                    max_queued_bytes: u64::from(block.sample_rate)
                        .saturating_mul(u64::from(channels))
                        .saturating_mul(SAMPLE_BYTES),
                    frames: 0,
                    ended: false,
                })
            }
        };
        let started = Self {
            pictures: source(&pipeline, "pictures")?,
            picture_bytes: u64::from(size.width())
                .saturating_mul(u64::from(size.height()))
                .saturating_mul(4),
            sound,
            bus: pipeline
                .bus()
                .ok_or_else(|| failed("the media pipeline has no message bus"))?,
            pipeline,
            path: path.to_path_buf(),
            interrupt,
        };
        if let Err(error) = started.pipeline.set_state(gst::State::Playing) {
            return Err(reason(&started.bus, error));
        }
        Ok(started)
    }

    /// Whether the encoder can take another picture now.
    pub fn has_room_for_picture(&self) -> bool {
        self.pictures.current_level_bytes() < self.picture_bytes.saturating_mul(QUEUED_PICTURES)
    }

    /// Whether the encoder can take more sound now.
    pub fn has_room_for_sound(&self) -> bool {
        self.sound
            .as_ref()
            .is_none_or(|sound| sound.source.current_level_bytes() < sound.max_queued_bytes)
    }

    /// Shows `picture` from slot `index` on. Buffers share their pixels, so
    /// repeating a picture copies nothing.
    pub fn push_picture(&self, mut picture: gst::Buffer, index: u64) -> Result<(), PortError> {
        let start = gst::ClockTime::from_nseconds(slot_nanos(index));
        let end = gst::ClockTime::from_nseconds(slot_nanos(index.saturating_add(1)));
        let buffer = picture.make_mut();
        buffer.set_pts(start);
        buffer.set_duration(end.saturating_sub(start));
        self.pictures
            .push_buffer(picture)
            .map(drop)
            .map_err(|error| reason(&self.bus, error))
    }

    /// Appends up to a tenth of a second of silence and returns how many of
    /// `frames` are still missing.
    pub fn push_silence(&mut self, frames: u64) -> Result<u64, PortError> {
        let Some(sound) = &self.sound else {
            return Ok(0);
        };
        let piece = frames.min(u64::from((sound.sample_rate / 10).max(1)));
        let bytes = piece
            .checked_mul(u64::from(sound.channels).saturating_mul(SAMPLE_BYTES))
            .and_then(|bytes| usize::try_from(bytes).ok())
            .ok_or_else(|| failed("silence length overflows"))?;
        self.push_sound(vec![0; bytes], piece)?;
        Ok(frames.saturating_sub(piece))
    }

    /// Appends a block without its first `skip` frames.
    pub fn push_block(&mut self, block: &AudioBlock, skip: u64) -> Result<(), PortError> {
        let skip = usize::try_from(skip).unwrap_or(usize::MAX);
        let frames = block.frame_count().saturating_sub(skip);
        self.push_sound(
            encoded_bytes(block, skip),
            u64::try_from(frames).unwrap_or(u64::MAX),
        )
    }

    fn push_sound(&mut self, bytes: Vec<u8>, frames: u64) -> Result<(), PortError> {
        let Some(sound) = self.sound.as_mut().filter(|_| frames > 0) else {
            return Ok(());
        };
        let end = sound
            .frames
            .checked_add(frames)
            .ok_or_else(|| failed("recording length overflows"))?;
        let time = |frame: u64| -> Result<gst::ClockTime, PortError> {
            let nanos = u128::from(frame)
                .saturating_mul(1_000_000_000)
                .checked_div(u128::from(sound.sample_rate))
                .and_then(|nanos| u64::try_from(nanos).ok())
                .filter(|nanos| *nanos < u64::MAX)
                .ok_or_else(|| failed("recording length overflows"))?;
            Ok(gst::ClockTime::from_nseconds(nanos))
        };
        let (start_time, end_time) = (time(sound.frames)?, time(end)?);
        let mut buffer = gst::Buffer::from_mut_slice(bytes);
        if let Some(buffer) = buffer.get_mut() {
            buffer.set_pts(start_time);
            buffer.set_duration(end_time.saturating_sub(start_time));
        }
        sound
            .source
            .push_buffer(buffer)
            .map_err(|error| reason(&self.bus, error))?;
        sound.frames = end;
        Ok(())
    }

    /// No more sound will come. Without this, the container would wait for it
    /// before it takes any more pictures. Idempotent.
    pub fn end_sound(&mut self) -> Result<(), PortError> {
        let Some(sound) = self.sound.as_mut().filter(|sound| !sound.ended) else {
            return Ok(());
        };
        sound.ended = true;
        sound
            .source
            .end_of_stream()
            .map(drop)
            .map_err(|error| reason(&self.bus, error))
    }

    /// Reports an abort, a missed deadline, or an error GStreamer posted
    /// since the last look.
    pub fn check(&self) -> Result<(), PortError> {
        self.interrupt.check_abort()?;
        self.interrupt.check_drain()?;
        self.bus
            .pop_filtered(&[gst::MessageType::Error])
            .and_then(|message| posted_error(&message))
            .map_or(Ok(()), Err)
    }
}

impl Unfinished for VideoPipeline {
    fn finish(mut self: Box<Self>) -> Result<(), PortError> {
        self.end_sound()?;
        self.pictures
            .end_of_stream()
            .map_err(|error| reason(&self.bus, error))?;
        complete(&self.pipeline, &self.bus, &self.interrupt, &self.path)
    }
}

impl Drop for VideoPipeline {
    fn drop(&mut self) {
        // Nothing can be reported here; every path that matters checked first.
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}
