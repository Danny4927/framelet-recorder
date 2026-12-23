#![forbid(unsafe_code)]
//! Recording worker: places audio packets on the core's [`AudioTrack`] and
//! encodes them. It owns the stream, so every way it ends releases the sink.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use framelet_core::audio_track::AudioTrack;
use framelet_core::data_plane::{AudioPacket, AudioStream, Received};
use framelet_core::ports::{MonotonicClock, PortError};

use crate::format::MicrophoneFormat;
use crate::pipeline::AudioPipeline;

/// Upper bound for reacting to a command, an abort, or an encoder error.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Control message; instants come from the shared monotonic clock.
#[derive(Clone, Copy, Debug)]
pub enum Command {
    Pause(Duration),
    Resume(Duration),
}

/// Everything one worker needs.
pub struct Worker {
    pub stream: AudioStream,
    pub commands: Receiver<Command>,
    pub abort: Arc<AtomicBool>,
    pub clock: Arc<dyn MonotonicClock>,
    pub origin: Duration,
    pub format: MicrophoneFormat,
    pub path: PathBuf,
}

struct Recording {
    clock: Arc<dyn MonotonicClock>,
    track: AudioTrack,
    /// Starts with the first presented block, which fixes the audio layout.
    pipeline: Option<AudioPipeline>,
    /// Set when the pipeline itself failed or the recording was aborted:
    /// finishing the file is then neither possible nor wanted.
    broken: bool,
}

impl Worker {
    /// Consumes the stream until it ended and returns the pipeline, whose
    /// file still has to be finished. When the input was the problem, the
    /// audio up to then is completed, so storage keeps a playable candidate.
    pub fn run(self) -> Result<AudioPipeline, PortError> {
        let mut recording = Recording {
            clock: Arc::clone(&self.clock),
            track: AudioTrack::new(self.origin),
            pipeline: None,
            broken: false,
        };
        let result = recording.consume(self);
        match (result, recording.pipeline) {
            (Ok(()), Some(pipeline)) => Ok(pipeline),
            (Ok(()), None) => Err(PortError::EncoderFailed("no audio was received".into())),
            (Err(error), Some(pipeline)) if !recording.broken => {
                // Best effort: the original failure is what gets reported.
                let _ = pipeline.finish();
                Err(error)
            }
            (Err(error), _) => Err(error),
        }
    }
}

impl Recording {
    /// Owns the worker, so the stream is released before this returns.
    fn consume(&mut self, mut worker: Worker) -> Result<(), PortError> {
        loop {
            let received = worker.stream.recv_timeout(POLL_INTERVAL);
            if worker.abort.load(std::sync::atomic::Ordering::Acquire) {
                self.broken = true;
                return Err(PortError::Failed("recording aborted".into()));
            }
            // Commands issued before this packet was taken apply first; the
            // track then decides by timestamp on which side a block falls.
            while let Ok(command) = worker.commands.try_recv() {
                match command {
                    Command::Pause(at) => self.track.pause(at)?,
                    Command::Resume(at) => self.track.resume(at)?,
                }
            }
            match received {
                Received::Item(packet) => self.packet(&packet, &worker)?,
                Received::Empty => self.encode(|pipeline| pipeline.check())?,
                Received::Ended(_) => {
                    let lost = worker.stream.stats().pending_gap;
                    let silence = self.track.trailing_silence(
                        lost.map_or(0, |gap| gap.lost_frames),
                        self.clock.now(),
                    )?;
                    return self.encode(|pipeline| pipeline.write_silence(silence));
                }
            }
        }
    }

    fn packet(&mut self, packet: &AudioPacket, worker: &Worker) -> Result<(), PortError> {
        let Some(placement) = self.track.place(packet, self.clock.now())? else {
            return Ok(());
        };
        if self.pipeline.is_none() {
            self.pipeline = Some(AudioPipeline::start(
                worker.format,
                &worker.path,
                &packet.block,
                Arc::clone(&worker.abort),
            )?);
        }
        self.encode(|pipeline| {
            pipeline.write_silence(placement.silence_frames)?;
            pipeline.write_block(&packet.block, placement.skip_frames)
        })
    }

    fn encode(
        &mut self,
        step: impl FnOnce(&mut AudioPipeline) -> Result<(), PortError>,
    ) -> Result<(), PortError> {
        let result = self.pipeline.as_mut().map_or(Ok(()), step);
        self.broken |= result.is_err();
        result
    }
}
