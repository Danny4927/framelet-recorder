#![forbid(unsafe_code)]
//! Placement of captured audio on the recording's one continuous audio track.
//!
//! An audio encoder needs an unbroken run of sample frames, while a capture
//! device delivers blocks with timestamps, pauses, and marked losses. The
//! [`AudioTrack`] decides for every block how much silence belongs before it
//! and how much of it is already covered, so every media adapter produces the
//! same track (REQ-TIME-08, REQ-FLOW-03). It never touches samples.

use std::fmt;
use std::time::Duration;

use framelet_capture_api::SampleFormat;

use crate::data_plane::AudioPacket;
use crate::domain::SourceKind;
use crate::ports::PortError;
use crate::timeline::{MonotonicInstant, RecordingTimeline, TimelineError, TimelineMapping};

/// Start-to-start distance of two blocks that cannot be continuous audio.
/// Capture adapters mark stalls well below this, so an unmarked one is loss.
const DISCONTINUITY: Duration = Duration::from_secs(1);
/// Alignment differences up to this are timestamp jitter, not missing audio.
const JITTER: Duration = Duration::from_millis(5);
/// Slack for the largest believable timestamp and silence length.
const CLOCK_SLACK: Duration = Duration::from_secs(1);

/// Sample layout of the track; fixed by the first presented block.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AudioTrackFormat {
    /// Sample frames per second.
    pub sample_rate: u32,
    /// Interleaved channels.
    pub channels: u16,
    /// Sample encoding.
    pub sample_format: SampleFormat,
}

/// What a media adapter writes for one presented block, in this order:
/// silence, then the block without its first `skip_frames` frames.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BlockPlacement {
    /// Silent sample frames before the block.
    pub silence_frames: u64,
    /// Leading sample frames of the block the track already covers.
    pub skip_frames: u64,
}

/// Why the track cannot continue.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AudioTrackError {
    /// A block claims to be captured in the future; filling up to it with
    /// silence could fill the disk.
    FutureTimestamp,
    /// Block timestamps do not increase.
    Regression,
    /// Audio is missing although no loss was marked.
    UnmarkedGap,
    /// The device changed rate, channels, or sample format.
    FormatChanged,
    /// The timeline rejected a pause, a resume, or a timestamp.
    Timeline(TimelineError),
    /// The track is longer than can be counted.
    Overflow,
}

impl fmt::Display for AudioTrackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FutureTimestamp => f.write_str("audio timestamp lies in the future"),
            Self::Regression => f.write_str("audio timestamps do not increase"),
            Self::UnmarkedGap => f.write_str("audio is missing without a marked loss"),
            Self::FormatChanged => f.write_str("the audio format changed during the recording"),
            Self::Timeline(error) => write!(f, "audio timeline failed: {error}"),
            Self::Overflow => f.write_str("recording length overflows"),
        }
    }
}

impl std::error::Error for AudioTrackError {}

impl From<TimelineError> for AudioTrackError {
    fn from(error: TimelineError) -> Self {
        Self::Timeline(error)
    }
}

impl From<AudioTrackError> for PortError {
    fn from(error: AudioTrackError) -> Self {
        match error {
            AudioTrackError::UnmarkedGap => Self::PipelineOverrun { lost_frames: 0 },
            other => Self::EncoderFailed(other.to_string()),
        }
    }
}

/// Aggregate root of one recording's audio track. All instants come from the
/// monotonic clock shared by the capture and media adapters.
#[derive(Clone, Debug)]
pub struct AudioTrack {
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
    /// Presentation time at which the track begins, set by the first
    /// presented block. Opening a device can take seconds; that wait is not
    /// part of the recording.
    start: Option<Duration>,
    format: Option<AudioTrackFormat>,
    frames: u64,
}

fn instant(value: Duration) -> MonotonicInstant {
    MonotonicInstant::from_nanos(u64::try_from(value.as_nanos()).unwrap_or(u64::MAX))
}

/// Duration of `frames` at `rate`, rounded down.
fn duration_of(frames: u64, rate: u32) -> Duration {
    let nanos = u128::from(frames)
        .saturating_mul(1_000_000_000)
        .checked_div(u128::from(rate))
        .unwrap_or(0);
    Duration::from_nanos(u64::try_from(nanos).unwrap_or(u64::MAX))
}

/// Sample frames in `nanos` at `rate`, rounded to the nearest frame.
fn frames_in(nanos: u64, rate: u32) -> u64 {
    let scaled = u128::from(nanos)
        .saturating_mul(u128::from(rate))
        .saturating_add(500_000_000);
    u64::try_from(scaled / 1_000_000_000).unwrap_or(u64::MAX)
}

impl AudioTrack {
    /// Starts an empty track. Audio from before the recording origin T0 is not
    /// presented; the track itself begins with the first presented block, or
    /// with the marked loss directly before it.
    #[must_use]
    pub fn new(origin: Duration) -> Self {
        Self {
            origin,
            timeline: RecordingTimeline::new(instant(origin), instant(DISCONTINUITY).as_nanos()),
            latest: instant(origin),
            realign: true,
            crossed_pauses: 0,
            start: None,
            format: None,
            frames: 0,
        }
    }

    /// Starts an empty track that begins at `origin` itself, together with the
    /// picture of a video. The time until the first presented block becomes
    /// silence, because sound that began earlier would run ahead of the picture.
    #[must_use]
    pub fn beginning_at(origin: Duration) -> Self {
        Self {
            start: Some(Duration::ZERO),
            ..Self::new(origin)
        }
    }

    /// Layout of the track once a block was presented.
    #[must_use]
    pub const fn format(&self) -> Option<AudioTrackFormat> {
        self.format
    }

    /// Sample frames of the track so far, silence included.
    #[must_use]
    pub const fn frames(&self) -> u64 {
        self.frames
    }

    /// Begins a pause. A block placed before the command arrived keeps its
    /// side, so the pause then begins right after it.
    ///
    /// # Errors
    /// Returns [`AudioTrackError::Timeline`] when the timeline rejects it.
    pub fn pause(&mut self, at: Duration) -> Result<(), AudioTrackError> {
        let at = self.after_mapped(at);
        self.timeline.begin_pause(at)?;
        self.advance_to_boundary(at);
        Ok(())
    }

    /// Ends the pause.
    ///
    /// # Errors
    /// Returns [`AudioTrackError::Timeline`] when the timeline rejects it.
    pub fn resume(&mut self, at: Duration) -> Result<(), AudioTrackError> {
        let start = self.timeline.open_pause().unwrap_or(self.latest);
        let at = self.after_mapped(at).max(start);
        self.timeline.end_pause(at)?;
        self.advance_to_boundary(at);
        Ok(())
    }

    fn after_mapped(&self, at: Duration) -> MonotonicInstant {
        let next = MonotonicInstant::from_nanos(self.latest.as_nanos().saturating_add(1));
        instant(at).max(next)
    }

    /// The next boundary may lie at `boundary` again, but not before it.
    fn advance_to_boundary(&mut self, boundary: MonotonicInstant) {
        self.latest = self.latest.max(MonotonicInstant::from_nanos(
            boundary.as_nanos().saturating_sub(1),
        ));
    }

    /// Places one packet and extends the track by it. `None` means nothing of
    /// the block is presented. `now` is the current reading of the clock.
    ///
    /// # Errors
    /// Returns an [`AudioTrackError`] when the block cannot belong to a
    /// continuous track; the recording must then fail.
    pub fn place(
        &mut self,
        packet: &AudioPacket,
        now: Duration,
    ) -> Result<Option<BlockPlacement>, AudioTrackError> {
        let block = &packet.block;
        let timestamp = instant(block.timestamp);
        let crossed_pauses = self
            .timeline
            .pause_segments()
            .partition_point(|pause| pause.end() <= timestamp);
        self.realign |= packet.gap_before.is_some() || crossed_pauses != self.crossed_pauses;
        self.crossed_pauses = crossed_pauses;
        let block_frames = u64::try_from(block.frame_count()).unwrap_or(u64::MAX);
        if block_frames == 0 {
            return Ok(None);
        }
        if block.timestamp > now.saturating_add(CLOCK_SLACK) {
            return Err(AudioTrackError::FutureTimestamp);
        }
        let pts = match self.timeline.map(SourceKind::Microphone, timestamp)? {
            TimelineMapping::Presented(pts) => pts,
            TimelineMapping::Discontinuity { pts, .. } if self.realign => pts,
            TimelineMapping::Discontinuity { .. } => return Err(AudioTrackError::UnmarkedGap),
            TimelineMapping::DuringPause => {
                self.latest = self.latest.max(timestamp);
                return Ok(None);
            }
            TimelineMapping::BeforeOrigin => return Ok(None),
            TimelineMapping::Regression { .. } => return Err(AudioTrackError::Regression),
        };
        self.latest = self.latest.max(timestamp);

        let format = AudioTrackFormat {
            sample_rate: block.sample_rate,
            channels: block.channels,
            sample_format: block.sample_format(),
        };
        if *self.format.get_or_insert(format) != format {
            return Err(AudioTrackError::FormatChanged);
        }

        let pts = Duration::from_nanos(pts.as_nanos());
        let start = *self.start.get_or_insert_with(|| {
            let lost = packet.gap_before.map_or(0, |gap| gap.lost_frames);
            pts.saturating_sub(duration_of(lost, format.sample_rate))
        });

        let mut placement = BlockPlacement {
            silence_frames: 0,
            skip_frames: 0,
        };
        if self.realign {
            let expected = frames_in(
                instant(pts.saturating_sub(start)).as_nanos(),
                format.sample_rate,
            );
            let jitter = frames_in(instant(JITTER).as_nanos(), format.sample_rate);
            if expected > self.frames.saturating_add(jitter) {
                placement.silence_frames = expected.saturating_sub(self.frames);
            } else if packet.gap_before.is_none() && self.frames > expected.saturating_add(jitter) {
                // The block before a pause reached past the pause instant, so
                // the same presentation time is already filled.
                placement.skip_frames = self.frames.saturating_sub(expected);
                if placement.skip_frames >= block_frames {
                    return Ok(None);
                }
            }
            self.realign = false;
        }
        self.extend(placement.silence_frames)?;
        self.extend(block_frames.saturating_sub(placement.skip_frames))?;
        Ok(Some(placement))
    }

    /// Accounts for audio lost after the last block, which no packet marks.
    /// Extends the track by the returned number of silent frames, which never
    /// exceeds the time that really passed until `now`.
    ///
    /// # Errors
    /// Returns [`AudioTrackError::Overflow`] when the length overflows.
    pub fn trailing_silence(
        &mut self,
        lost_frames: u64,
        now: Duration,
    ) -> Result<u64, AudioTrackError> {
        let (Some(format), Some(start)) = (self.format, self.start) else {
            return Ok(0);
        };
        if self.timeline.open_pause().is_some() {
            return Ok(0);
        }
        let elapsed = now
            .saturating_sub(self.origin)
            .saturating_sub(start)
            .saturating_add(CLOCK_SLACK);
        let possible =
            frames_in(instant(elapsed).as_nanos(), format.sample_rate).saturating_sub(self.frames);
        let silence = lost_frames.min(possible);
        self.extend(silence)?;
        Ok(silence)
    }

    fn extend(&mut self, frames: u64) -> Result<(), AudioTrackError> {
        self.frames = self
            .frames
            .checked_add(frames)
            .ok_or(AudioTrackError::Overflow)?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "audio_track_tests.rs"]
mod tests;
