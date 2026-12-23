#![forbid(unsafe_code)]
//! Recording worker: maps audio packets onto the recording timeline and
//! writes them. It owns the stream, so every way it ends releases the sink.

use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use framelet_core::SourceKind;
use framelet_core::data_plane::{AudioPacket, AudioStream, Received};
use framelet_core::ports::{MonotonicClock, PortError};
use framelet_core::timeline::{MonotonicInstant, RecordingTimeline, TimelineMapping};

use crate::wav::{MediaOutput, WavFormat, WavWriter};

/// Upper bound for reacting to a command or an abort.
const POLL_INTERVAL: Duration = Duration::from_millis(20);
/// Start-to-start distance of two blocks that cannot be continuous audio.
/// Capture adapters mark stalls well below this, so an unmarked one is loss.
const DISCONTINUITY: Duration = Duration::from_secs(1);
/// How often the header is brought up to date for crash recovery.
const HEADER_INTERVAL: Duration = Duration::from_secs(5);
/// Alignment differences up to this are timestamp jitter, not missing audio.
const JITTER: Duration = Duration::from_millis(5);
/// Slack for the largest believable timestamp and silence length.
const CLOCK_SLACK: Duration = Duration::from_secs(1);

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

fn instant(value: Duration) -> MonotonicInstant {
    MonotonicInstant::from_nanos(u64::try_from(value.as_nanos()).unwrap_or(u64::MAX))
}

/// Sample frames in `nanos` at `rate`, rounded to the nearest frame.
fn frames_in(nanos: u64, rate: u32) -> u64 {
    let scaled = u128::from(nanos)
        .saturating_mul(u128::from(rate))
        .saturating_add(500_000_000);
    u64::try_from(scaled / 1_000_000_000).unwrap_or(u64::MAX)
}

struct Recording {
    clock: Arc<dyn MonotonicClock>,
    origin: Duration,
    timeline: RecordingTimeline,
    latest: MonotonicInstant,
    /// The next block must be placed by its timestamp: it is the first one,
    /// or it follows a pause or a marked loss.
    realign: bool,
    /// Pauses that ended before the last presented block. Commands may arrive
    /// while older blocks are still queued, so a pause takes effect when the
    /// audio crosses it, not when its command is applied.
    crossed_pauses: usize,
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
        let origin_instant = instant(origin);
        let mut recording = Recording {
            clock,
            origin,
            timeline: RecordingTimeline::new(origin_instant, instant(DISCONTINUITY).as_nanos()),
            latest: origin_instant,
            realign: true,
            crossed_pauses: 0,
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
            // timeline then decides by timestamp on which side a block falls.
            while let Ok(command) = commands.try_recv() {
                self.apply(command)?;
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

    fn apply(&mut self, command: Command) -> Result<(), PortError> {
        // A block mapped before the command arrived keeps its side.
        let after_mapped = |at: Duration| {
            let next = MonotonicInstant::from_nanos(self.latest.as_nanos().saturating_add(1));
            instant(at).max(next)
        };
        match command {
            Command::Pause(at) => self.timeline.begin_pause(after_mapped(at)),
            Command::Resume(at) => {
                let start = self.timeline.open_pause().unwrap_or(self.latest);
                self.timeline.end_pause(after_mapped(at).max(start))
            }
        }
        .map_err(|error| PortError::EncoderFailed(format!("pause handling failed: {error}")))?;
        self.latest = self.latest.max(
            self.timeline
                .open_pause()
                .or_else(|| self.timeline.pause_segments().last().map(|last| last.end()))
                .map_or(self.latest, |at| {
                    MonotonicInstant::from_nanos(at.as_nanos().saturating_sub(1))
                }),
        );
        Ok(())
    }

    fn packet(&mut self, packet: &AudioPacket) -> Result<(), PortError> {
        let block = &packet.block;
        let timestamp = instant(block.timestamp);
        let crossed_pauses = self
            .timeline
            .pause_segments()
            .partition_point(|pause| pause.end() <= timestamp);
        self.realign |= packet.gap_before.is_some() || crossed_pauses != self.crossed_pauses;
        self.crossed_pauses = crossed_pauses;
        if block.samples.is_empty() {
            return Ok(());
        }
        // An implausible future timestamp would otherwise be filled with
        // silence until the disk is full.
        if block.timestamp > self.clock.now().saturating_add(CLOCK_SLACK) {
            return Err(PortError::EncoderFailed(
                "audio timestamp lies in the future".into(),
            ));
        }
        let mapping = self
            .timeline
            .map(SourceKind::Microphone, timestamp)
            .map_err(|error| PortError::EncoderFailed(format!("timeline failed: {error}")))?;
        let pts = match mapping {
            TimelineMapping::Presented(pts) => pts,
            TimelineMapping::Discontinuity { pts, .. } if self.realign => pts,
            TimelineMapping::Discontinuity { .. } => {
                return Err(PortError::PipelineOverrun { lost_frames: 0 });
            }
            TimelineMapping::DuringPause => {
                self.latest = self.latest.max(timestamp);
                return Ok(());
            }
            TimelineMapping::BeforeOrigin => return Ok(()),
            TimelineMapping::Regression { .. } => {
                return Err(PortError::EncoderFailed(
                    "audio timestamps do not increase".into(),
                ));
            }
        };
        self.latest = self.latest.max(timestamp);

        let format = WavFormat {
            sample_rate: block.sample_rate,
            channels: block.channels,
            sample_format: block.sample_format(),
        };
        let writer = match (&mut self.writer, self.output.take()) {
            (Some(writer), _) => writer,
            (empty, Some(output)) => {
                empty.insert(WavWriter::new(output, format).map_err(|error| map_io_error(&error))?)
            }
            (None, None) => return Err(PortError::EncoderFailed("output is missing".into())),
        };
        if writer.format() != format {
            return Err(PortError::EncoderFailed(
                "the audio format changed during the recording".into(),
            ));
        }

        let mut skip = 0;
        if self.realign {
            let expected = frames_in(pts.as_nanos(), format.sample_rate);
            let written = writer.frames();
            let jitter = frames_in(instant(JITTER).as_nanos(), format.sample_rate);
            if expected > written.saturating_add(jitter) {
                writer
                    .write_silence(expected - written)
                    .map_err(|error| map_io_error(&error))?;
            } else if packet.gap_before.is_none() && written > expected.saturating_add(jitter) {
                // The block before a pause reached past the pause instant, so
                // the same presentation time is already filled.
                skip = written - expected;
                if skip >= u64::try_from(block.frame_count()).unwrap_or(u64::MAX) {
                    return Ok(());
                }
            }
            self.realign = false;
        }
        writer
            .write_samples(&block.samples, skip)
            .map_err(|error| map_io_error(&error))
    }

    /// Accounts for audio lost after the last block, which no packet marks.
    fn trailing_loss(&mut self, lost_frames: u64) -> Result<(), PortError> {
        let Some(writer) = self.writer.as_mut() else {
            return Ok(());
        };
        if self.timeline.open_pause().is_some() {
            return Ok(());
        }
        let elapsed = self
            .clock
            .now()
            .saturating_sub(self.origin)
            .saturating_add(CLOCK_SLACK);
        let possible = frames_in(instant(elapsed).as_nanos(), writer.format().sample_rate)
            .saturating_sub(writer.frames());
        writer
            .write_silence(lost_frames.min(possible))
            .map_err(|error| map_io_error(&error))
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
