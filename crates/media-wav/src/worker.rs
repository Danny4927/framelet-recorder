#![forbid(unsafe_code)]
//! Recording worker: maps audio packets onto the recording timeline and
//! writes them. It owns the stream, so every way it ends releases the sink.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use framelet_core::audio_track::AudioTrack;
use framelet_core::data_plane::{AudioPacket, AudioStream, Received};
use framelet_core::ports::{MonotonicClock, PortError};

use crate::wav::{MediaOutput, WavFormat, WavWriter};

/// Upper bound for reacting to a command or an abort.
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How often the header is brought up to date for crash recovery.
const HEADER_INTERVAL: Duration = Duration::from_secs(5);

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
    pub output: Box<dyn MediaOutput>,
}

/// A drained recording whose header still has to be finalized.
pub type Drained = WavWriter<Box<dyn MediaOutput>>;

impl MediaOutput for Box<dyn MediaOutput> {
    fn sync(&mut self) -> io::Result<()> {
        (**self).sync()
    }
}

/// Translates an I/O failure into the port's vocabulary.
pub fn map_io_error(error: &io::Error) -> PortError {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => PortError::StorageExhausted,
        io::ErrorKind::PermissionDenied => PortError::PermissionDenied,
        _ => PortError::EncoderFailed(format!("writing the WAV file failed: {error}")),
    }
}

struct Recording {
    clock: Arc<dyn MonotonicClock>,
    track: AudioTrack,
    output: Option<Box<dyn MediaOutput>>,
    writer: Option<Drained>,
    patched_at: Duration,
}

impl Worker {
    /// Consumes the stream until it ended. On failure the stream is released
    /// immediately and the header is updated as far as possible, so storage
    /// keeps a playable candidate.
    pub fn run(self) -> Result<Drained, PortError> {
        let Self {
            mut stream,
            commands,
            abort,
            clock,
            origin,
            output,
        } = self;
        let mut recording = Recording {
            clock,
            track: AudioTrack::new(origin),
            output: Some(output),
            writer: None,
            patched_at: origin,
        };
        let result = recording.consume(&mut stream, &commands, &abort);
        drop(stream);
        if result.is_err()
            && let Some(writer) = recording.writer.as_mut()
        {
            // Best effort: the original failure is what gets reported.
            let _ = writer.patch_header();
        }
        result?;
        recording
            .writer
            .ok_or_else(|| PortError::EncoderFailed("no audio was received".into()))
    }
}

impl Recording {
    fn consume(
        &mut self,
        stream: &mut AudioStream,
        commands: &Receiver<Command>,
        abort: &AtomicBool,
    ) -> Result<(), PortError> {
        loop {
            if abort.load(Ordering::Acquire) {
                return Err(PortError::Failed("recording aborted".into()));
            }
            let received = stream.recv_timeout(POLL_INTERVAL);
            // Commands issued before this packet was taken apply first; the
            // track then decides by timestamp on which side a block falls.
            while let Ok(command) = commands.try_recv() {
                match command {
                    Command::Pause(at) => self.track.pause(at)?,
                    Command::Resume(at) => self.track.resume(at)?,
                }
            }
            match received {
                Received::Item(packet) => self.packet(&packet)?,
                Received::Empty => {}
                Received::Ended(_) => {
                    return self.trailing_loss(
                        stream.stats().pending_gap.map_or(0, |gap| gap.lost_frames),
                    );
                }
            }
            self.refresh_header()?;
        }
    }

    fn packet(&mut self, packet: &AudioPacket) -> Result<(), PortError> {
        let Some(placement) = self.track.place(packet, self.clock.now())? else {
            return Ok(());
        };
        let block = &packet.block;
        let writer = match (&mut self.writer, self.output.take()) {
            (Some(writer), _) => writer,
            (empty, Some(output)) => {
                let format = WavFormat {
                    sample_rate: block.sample_rate,
                    channels: block.channels,
                    sample_format: block.sample_format(),
                };
                empty.insert(WavWriter::new(output, format).map_err(|error| map_io_error(&error))?)
            }
            (None, None) => return Err(PortError::EncoderFailed("output is missing".into())),
        };
        writer
            .write_silence(placement.silence_frames)
            .and_then(|()| writer.write_samples(&block.samples, placement.skip_frames))
            .map_err(|error| map_io_error(&error))
    }

    /// Accounts for audio lost after the last block, which no packet marks.
    fn trailing_loss(&mut self, lost_frames: u64) -> Result<(), PortError> {
        let silence = self.track.trailing_silence(lost_frames, self.clock.now())?;
        self.writer.as_mut().map_or(Ok(()), |writer| {
            writer
                .write_silence(silence)
                .map_err(|error| map_io_error(&error))
        })
    }

    fn refresh_header(&mut self) -> Result<(), PortError> {
        let now = self.clock.now();
        if now.saturating_sub(self.patched_at) < HEADER_INTERVAL {
            return Ok(());
        }
        self.patched_at = now;
        self.writer.as_mut().map_or(Ok(()), |writer| {
            writer.patch_header().map_err(|error| map_io_error(&error))
        })
    }
}

#[cfg(test)]
#[path = "worker_tests.rs"]
mod tests;
