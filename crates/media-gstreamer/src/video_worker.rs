#![forbid(unsafe_code)]
//! Recording worker for everything with a picture (ADR-0039).
//!
//! Turns the irregular pictures of screen and camera and the blocks of the
//! microphone into one video with thirty pictures per second. The core's
//! [`VideoTrack`] and [`AudioTrack`] decide what belongs where; both start at
//! the same instant, the first one for which every source has delivered.
//!
//! The worker stays a tenth of a second behind the present. Pictures need
//! that long to arrive, and a pause is known before the first picture it
//! affects is encoded. It never waits for one input while another has
//! something to do. When the encoder is too slow, the worker takes fewer
//! pictures and the core's bounded queues drop and count the rest.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use framelet_capture_api::VideoFrame;
use framelet_core::audio_track::AudioTrack;
use framelet_core::composition::{CameraBubble, PictureSize, VideoQuality};
use framelet_core::data_plane::{AudioPacket, AudioStream, Received, VideoStream};
use framelet_core::ports::{MonotonicClock, PortError};
use framelet_core::video_track::{VideoSlot, VideoTrack};
use gstreamer as gst;

use crate::Encoded;
use crate::compose::{Bubble, Picture, canvas, overlay, size_of};
use crate::format::VideoFormat;
use crate::pipeline::{Interrupt, STALL_TIMEOUT, Unfinished, failed};
use crate::video_pipeline::VideoPipeline;
use crate::worker::Command;

/// Distance to the present, see the module documentation.
const HOLD: Duration = Duration::from_millis(100);
/// Pictures of one source taken out of its queue ahead of time. At thirty
/// per second this covers twice the distance to the present.
const TAKEN_PICTURES: usize = 6;
/// Slots left behind by a slow encoder are skipped beyond this.
const CATCH_UP: Duration = Duration::from_millis(500);
/// How long the microphone may take to deliver after the pictures did.
const MICROPHONE_START: Duration = Duration::from_secs(5);
/// Pause when there is nothing to do.
const IDLE: Duration = Duration::from_millis(4);
/// Encoders refuse smaller pictures; a smaller window gets a black border.
const SMALLEST_SIDE: u32 = 160;

/// Pictures of one source.
pub struct Layer {
    stream: VideoStream,
    taken: VecDeque<VideoFrame>,
    current: Option<VideoFrame>,
    first: Option<Duration>,
    ended: bool,
}

impl Layer {
    pub fn new(stream: VideoStream) -> Self {
        Self {
            stream,
            taken: VecDeque::with_capacity(TAKEN_PICTURES),
            current: None,
            first: None,
            ended: false,
        }
    }

    fn pull(&mut self) {
        while !self.ended && self.taken.len() < TAKEN_PICTURES {
            match self.stream.try_recv() {
                Received::Item(frame) => {
                    self.first.get_or_insert(frame.metadata.timestamp);
                    self.taken.push_back(frame);
                }
                Received::Empty => break,
                Received::Ended(_) => self.ended = true,
            }
        }
    }

    /// Goes on to the newest picture taken at or before `until`. Returns
    /// whether that is another one.
    fn advance(&mut self, until: Duration) -> bool {
        let due = self
            .taken
            .iter()
            .take_while(|frame| frame.metadata.timestamp <= until)
            .count();
        let newest = self.taken.drain(..due).next_back();
        let changed = newest.is_some();
        self.current = newest.or_else(|| self.current.take());
        changed
    }

    /// Selects the picture for `slot`. One from a pause is replaced by the
    /// first one after it. When there is none, the source sends nothing
    /// because nothing changes, and it still looks like that.
    fn show(&mut self, slot: VideoSlot, track: &VideoTrack) -> bool {
        let changed = self.advance(slot.instant);
        let shown = self
            .current
            .as_ref()
            .is_some_and(|frame| track.may_show(frame.metadata.timestamp));
        if !shown && let Some(next) = self.taken.pop_front() {
            self.current = Some(next);
            return true;
        }
        changed
    }
}

/// What a recording shows: one source fills the picture, and the camera may
/// cover a corner of it.
pub struct Scene {
    pub background: Layer,
    pub camera: Option<(Layer, CameraBubble)>,
}

impl Scene {
    fn layers(&mut self) -> impl Iterator<Item = &mut Layer> {
        std::iter::once(&mut self.background).chain(self.camera.as_mut().map(|(layer, _)| layer))
    }
}

/// Everything one worker needs.
pub struct VideoWorker {
    pub scene: Scene,
    pub microphone: Option<AudioStream>,
    pub commands: Receiver<Command>,
    pub interrupt: Arc<Interrupt>,
    pub clock: Arc<dyn MonotonicClock>,
    pub format: VideoFormat,
    pub quality: VideoQuality,
    pub path: PathBuf,
}

/// Sound that was placed on the track but not handed over yet.
enum Sound {
    Silence(u64),
    Block { packet: AudioPacket, skip: u64 },
}

/// The microphone from its queue to the encoder.
struct Microphone {
    stream: AudioStream,
    track: AudioTrack,
    /// The next block, whose turn has not come yet.
    held: Option<AudioPacket>,
    placed: VecDeque<Sound>,
    ended: bool,
}

struct Recording {
    video: VideoTrack,
    microphone: Option<Microphone>,
    pipeline: VideoPipeline,
    size: PictureSize,
    bubble: Option<Bubble>,
    /// The picture shown last, already as the encoder takes it.
    last: Option<gst::Buffer>,
}

impl VideoWorker {
    /// Consumes the streams until they ended and returns the pipeline, whose
    /// file still has to be finished. When an input was the problem, the
    /// video up to then is completed, so storage keeps a playable candidate.
    pub fn run(mut self) -> Encoded {
        let mut microphone = self.microphone.take();
        let (origin, first) = self.wait_for_sources(&mut microphone)?;
        let size = self.canvas_size()?;
        let pipeline = VideoPipeline::start(
            self.format,
            self.quality.kilobits_per_second(),
            &self.path,
            size,
            first.as_ref().map(|packet| &packet.block),
            Arc::clone(&self.interrupt),
        )?;
        let mut recording = Recording {
            video: VideoTrack::new(origin),
            microphone: microphone
                .filter(|_| first.is_some())
                .map(|stream| Microphone {
                    stream,
                    track: AudioTrack::beginning_at(origin),
                    held: first,
                    placed: VecDeque::new(),
                    ended: false,
                }),
            pipeline,
            size,
            bubble: None,
            last: None,
        };
        match recording.consume(&mut self, origin) {
            Ok(()) => Ok(Box::new(recording.pipeline)),
            Err(error) => {
                if recording.pipeline.check().is_ok() {
                    // Best effort: the original failure is what gets reported.
                    let _ = Box::new(recording.pipeline).finish();
                }
                Err(error)
            }
        }
    }

    /// Waits until every source has delivered something. Returns the instant
    /// from which on all of them have and the first block of sound.
    fn wait_for_sources(
        &mut self,
        microphone: &mut Option<AudioStream>,
    ) -> Result<(Duration, Option<AudioPacket>), PortError> {
        let mut first = None;
        let mut pictures_since: Option<Instant> = None;
        loop {
            self.interrupt.check_abort()?;
            let mut origin = Some(Duration::ZERO);
            for layer in self.scene.layers() {
                layer.pull();
                if layer.ended && layer.first.is_none() {
                    return Err(failed("no picture was received"));
                }
                // Only the newest one can still be shown.
                let outdated = layer.taken.len().saturating_sub(1);
                layer.taken.drain(..outdated);
                origin = origin
                    .zip(layer.first)
                    .map(|(origin, first)| origin.max(first));
            }
            if first.is_none()
                && let Some(stream) = microphone.as_mut()
            {
                match stream.try_recv() {
                    Received::Item(packet) => first = Some(packet),
                    Received::Empty => {}
                    // Optional here: the application reports its loss.
                    Received::Ended(_) => *microphone = None,
                }
            }
            if let Some(origin) = origin {
                match &first {
                    Some(packet) => {
                        return Ok((origin.max(packet.block.timestamp), first));
                    }
                    None if microphone.is_none() => return Ok((origin, None)),
                    None => {}
                }
                let since = *pictures_since.get_or_insert_with(Instant::now);
                if since.elapsed() > MICROPHONE_START {
                    return Err(failed("the microphone delivers no sound"));
                }
            }
            std::thread::sleep(IDLE);
        }
    }

    /// The first picture decides the size of the video for good.
    fn canvas_size(&self) -> Result<PictureSize, PortError> {
        self.scene
            .background
            .taken
            .back()
            .and_then(size_of)
            .map(|size| size.limited_to(self.quality.picture_limit()))
            .and_then(|size| {
                PictureSize::new(
                    size.width().max(SMALLEST_SIDE),
                    size.height().max(SMALLEST_SIDE),
                )
            })
            .map(PictureSize::padded_to_even)
            .ok_or_else(|| failed("the first picture is missing"))
    }
}

impl Recording {
    fn consume(&mut self, worker: &mut VideoWorker, origin: Duration) -> Result<(), PortError> {
        let mut end: Option<Duration> = None;
        let mut progress = Instant::now();
        loop {
            for layer in worker.scene.layers() {
                layer.pull();
            }
            if let Some(microphone) = &mut self.microphone {
                microphone.pull(worker.clock.now())?;
            }
            // Read after the streams: whatever was commanded before they
            // ended is applied.
            while let Ok(command) = worker.commands.try_recv() {
                self.apply(command, origin)?;
            }
            let now = worker.clock.now();
            // The sources are gone, although some media may still be queued.
            let ended = worker
                .scene
                .layers()
                .all(|layer| layer.stream.stats().end.is_some())
                && self
                    .microphone
                    .as_ref()
                    .is_none_or(|sound| sound.stream.stats().end.is_some());
            if ended {
                end.get_or_insert(now);
            }
            let until = end.unwrap_or_else(|| now.saturating_sub(HOLD));

            let sound = self.sound(until, now, ended)?;
            let picture = self.picture(worker, until, ended)?;
            self.pipeline.check()?;
            match (sound, picture) {
                (Step::Nothing, Step::Nothing) => {
                    if self.is_done(&mut worker.scene) {
                        return self.show_something(worker);
                    }
                    progress = Instant::now();
                    std::thread::sleep(IDLE);
                }
                (Step::Done, _) | (_, Step::Done) => progress = Instant::now(),
                _ => {
                    if progress.elapsed() > STALL_TIMEOUT {
                        return Err(failed("the encoder accepts nothing more"));
                    }
                    std::thread::sleep(IDLE);
                }
            }
        }
    }

    /// Everything that was captured has been used.
    fn is_done(&self, scene: &mut Scene) -> bool {
        scene
            .layers()
            .all(|layer| layer.ended && layer.taken.is_empty())
            && self
                .microphone
                .as_ref()
                .is_none_or(|sound| sound.ended && sound.held.is_none())
    }

    fn apply(&mut self, command: Command, origin: Duration) -> Result<(), PortError> {
        // A pause may begin before every source has delivered.
        let video = match command {
            Command::Pause(at) => self.video.pause(at.max(origin)),
            Command::Resume(at) => self.video.resume(at.max(origin)),
        };
        video.map_err(failed)?;
        if let Some(microphone) = &mut self.microphone {
            match command {
                Command::Pause(at) => microphone.track.pause(at.max(origin))?,
                Command::Resume(at) => microphone.track.resume(at.max(origin))?,
            }
        }
        Ok(())
    }

    /// Hands over the next piece of sound that is due.
    fn sound(&mut self, until: Duration, now: Duration, ended: bool) -> Result<Step, PortError> {
        let Some(microphone) = &mut self.microphone else {
            return Ok(Step::Nothing);
        };
        if microphone.placed.is_empty() {
            let until = if ended { Duration::MAX } else { until };
            microphone.place(until, now)?;
        }
        if microphone.placed.is_empty() {
            if microphone.ended && microphone.held.is_none() {
                self.pipeline.end_sound()?;
            }
            return Ok(Step::Nothing);
        }
        if !self.pipeline.has_room_for_sound() {
            return Ok(Step::NoRoom);
        }
        match microphone.placed.pop_front() {
            Some(Sound::Silence(frames)) => {
                let missing = self.pipeline.push_silence(frames)?;
                if missing > 0 {
                    microphone.placed.push_front(Sound::Silence(missing));
                }
            }
            Some(Sound::Block { packet, skip }) => {
                self.pipeline.push_block(&packet.block, skip)?;
            }
            None => {}
        }
        Ok(Step::Done)
    }

    /// Hands over the next picture that is due.
    fn picture(
        &mut self,
        worker: &mut VideoWorker,
        until: Duration,
        ended: bool,
    ) -> Result<Step, PortError> {
        let Some(slot) = self.video.due(until) else {
            // Pictures of a pause and all older ones are not needed any more.
            let until = if ended { Duration::MAX } else { until };
            for layer in worker.scene.layers() {
                if layer.advance(until) {
                    self.last = None;
                    self.bubble = None;
                }
            }
            return Ok(Step::Nothing);
        };
        if !self.pipeline.has_room_for_picture() {
            return Ok(Step::NoRoom);
        }
        let slot = if until.saturating_sub(slot.instant) > CATCH_UP {
            self.video.catch_up(until);
            self.video.due(until).unwrap_or(slot)
        } else {
            slot
        };
        self.push(worker, slot)?;
        self.video.advance();
        Ok(Step::Done)
    }

    fn push(&mut self, worker: &mut VideoWorker, slot: VideoSlot) -> Result<(), PortError> {
        let scene = &mut worker.scene;
        let mut changed = scene.background.show(slot, &self.video);
        if let Some((camera, _)) = &mut scene.camera
            && camera.show(slot, &self.video)
        {
            changed = true;
            self.bubble = None;
        }
        let picture = match self.last.take().filter(|_| !changed) {
            Some(last) => last,
            None => self
                .compose(scene)
                .map(|picture| gst::Buffer::from_mut_slice(picture.into_pixels()))
                .ok_or_else(|| failed("a picture could not be composed"))?,
        };
        self.last = Some(picture.clone());
        self.pipeline.push_picture(picture, slot.index)
    }

    fn compose(&mut self, scene: &Scene) -> Option<Picture> {
        let mut picture = canvas(scene.background.current.as_ref()?, self.size)?;
        if let Some((camera, place)) = &scene.camera {
            let frame = camera.current.as_ref()?;
            if self.bubble.is_none() {
                let area = place.area(self.size, size_of(frame)?);
                self.bubble = Some(Bubble {
                    area,
                    picture: Picture::scaled(frame, area.size)?,
                });
            }
            overlay(&mut picture, self.bubble.as_ref()?);
        }
        Some(picture)
    }

    /// A recording stopped at once still has one picture.
    fn show_something(&mut self, worker: &mut VideoWorker) -> Result<(), PortError> {
        if self.video.slots() > 0 {
            return Ok(());
        }
        self.push(
            worker,
            VideoSlot {
                index: 0,
                instant: Duration::MAX,
            },
        )?;
        self.video.advance();
        Ok(())
    }
}

/// What one input did in a round.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Step {
    /// Nothing is due.
    Nothing,
    /// Something is due, but the encoder is full.
    NoRoom,
    Done,
}

impl Microphone {
    fn pull(&mut self, now: Duration) -> Result<(), PortError> {
        if self.held.is_some() || self.ended {
            return Ok(());
        }
        match self.stream.try_recv() {
            Received::Item(packet) => self.held = Some(packet),
            Received::Empty => {}
            Received::Ended(_) => {
                self.ended = true;
                let lost = self.stream.stats().pending_gap;
                let silence = self
                    .track
                    .trailing_silence(lost.map_or(0, |gap| gap.lost_frames), now)?;
                self.placed.push_back(Sound::Silence(silence));
            }
        }
        Ok(())
    }

    /// Puts the held block on the track once its turn has come.
    fn place(&mut self, until: Duration, now: Duration) -> Result<(), PortError> {
        let Some(packet) = self.held.take_if(|packet| packet.block.timestamp <= until) else {
            return Ok(());
        };
        if let Some(placement) = self.track.place(&packet, now)? {
            if placement.silence_frames > 0 {
                self.placed
                    .push_back(Sound::Silence(placement.silence_frames));
            }
            self.placed.push_back(Sound::Block {
                packet,
                skip: placement.skip_frames,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "video_tests.rs"]
mod tests;
