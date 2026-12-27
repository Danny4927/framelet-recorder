#![forbid(unsafe_code)]
//! The even picture sequence of a video recording (ADR-0038).
//!
//! Screens and cameras deliver frames whenever they like, while a video needs
//! a picture at every thirtieth of a second. The [`VideoTrack`] therefore
//! asks the other way round: for every *slot* of the finished video it names
//! the instant of the shared monotonic clock the slot shows. A media adapter
//! shows the newest frame that is not younger than that instant, so a slow
//! source repeats its picture and a fast one skips some, and screen, camera,
//! and sound stay together (REQ-TIME-01, REQ-TIME-07). Pauses are left out.

use std::time::Duration;

use crate::composition::FRAMES_PER_SECOND;
use crate::timeline::{MonotonicInstant, RecordingTimeline, TimelineError};

const NANOS_PER_SECOND: u64 = 1_000_000_000;

/// One picture of the finished video.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VideoSlot {
    /// Position in the video, starting at zero.
    pub index: u64,
    /// Instant of the monotonic clock whose picture belongs here.
    pub instant: Duration,
}

/// Aggregate root of one recording's picture sequence.
#[derive(Clone, Debug)]
pub struct VideoTrack {
    timeline: RecordingTimeline,
    next: u64,
}

fn instant(value: Duration) -> MonotonicInstant {
    MonotonicInstant::from_nanos(u64::try_from(value.as_nanos()).unwrap_or(u64::MAX))
}

/// Start of a slot in the finished video, in nanoseconds. Computed from the
/// index, so rounding never adds up.
#[must_use]
pub fn slot_nanos(index: u64) -> u64 {
    let nanos = u128::from(index)
        .saturating_mul(u128::from(NANOS_PER_SECOND))
        .checked_div(u128::from(FRAMES_PER_SECOND))
        .unwrap_or(u128::MAX);
    u64::try_from(nanos).unwrap_or(u64::MAX)
}

impl VideoTrack {
    /// Starts an empty sequence at the recording origin T0.
    #[must_use]
    pub fn new(origin: Duration) -> Self {
        Self {
            timeline: RecordingTimeline::new(instant(origin), u64::MAX),
            next: 0,
        }
    }

    /// Slots taken so far.
    #[must_use]
    pub const fn slots(&self) -> u64 {
        self.next
    }

    /// Begins a pause.
    ///
    /// # Errors
    /// Returns the [`TimelineError`] of a pause that is already open or lies
    /// before the previous one.
    pub fn pause(&mut self, at: Duration) -> Result<(), TimelineError> {
        self.timeline.begin_pause(instant(at))
    }

    /// Ends the pause.
    ///
    /// # Errors
    /// Returns the [`TimelineError`] of a resume without a pause.
    pub fn resume(&mut self, at: Duration) -> Result<(), TimelineError> {
        self.timeline.end_pause(instant(at))
    }

    /// Whether a frame captured at `at` may appear in the video. What was
    /// captured during a pause or before the start must never be shown.
    #[must_use]
    pub fn may_show(&self, at: Duration) -> bool {
        let at = instant(at);
        at >= self.timeline.origin()
            && self.timeline.open_pause().is_none_or(|start| at < start)
            && !self
                .timeline
                .pause_segments()
                .iter()
                .any(|pause| pause.start() <= at && at < pause.end())
    }

    /// The instant shown by slot `index`, or `None` when the slot lies behind
    /// an open pause and its instant is therefore not known yet.
    fn instant_of(&self, index: u64) -> Option<MonotonicInstant> {
        let mut at = self
            .timeline
            .origin()
            .as_nanos()
            .saturating_add(slot_nanos(index));
        for pause in self.timeline.pause_segments() {
            if at < pause.start().as_nanos() {
                break;
            }
            at = at.saturating_add(pause.duration_nanos());
        }
        let known = self
            .timeline
            .open_pause()
            .is_none_or(|start| at < start.as_nanos());
        known.then(|| MonotonicInstant::from_nanos(at))
    }

    /// The next slot, if its instant is not after `until`. Does not take it.
    #[must_use]
    pub fn due(&self, until: Duration) -> Option<VideoSlot> {
        self.instant_of(self.next)
            .filter(|at| *at <= instant(until))
            .map(|at| VideoSlot {
                index: self.next,
                instant: Duration::from_nanos(at.as_nanos()),
            })
    }

    /// Takes the slot [`Self::due`] returned.
    pub fn advance(&mut self) {
        self.next = self.next.saturating_add(1);
    }

    /// Continues with the newest slot that is due at `until`, leaving out the
    /// ones before it. Used when the encoder fell behind: the last picture
    /// stays visible for longer, and time stays correct.
    pub fn catch_up(&mut self, until: Duration) {
        while self
            .instant_of(self.next.saturating_add(1))
            .is_some_and(|at| at <= instant(until))
        {
            self.advance();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: Duration = Duration::from_secs(100);

    fn at(millis: u64) -> Duration {
        T0 + Duration::from_millis(millis)
    }

    /// Takes every slot due at `until`.
    fn take(track: &mut VideoTrack, until: Duration) -> Vec<VideoSlot> {
        std::iter::from_fn(|| {
            let slot = track.due(until)?;
            track.advance();
            Some(slot)
        })
        .collect()
    }

    #[test]
    fn slots_are_a_thirtieth_of_a_second_apart_without_drift() {
        assert_eq!(slot_nanos(0), 0);
        assert_eq!(slot_nanos(1), 33_333_333);
        assert_eq!(slot_nanos(30), NANOS_PER_SECOND);
        // Ten hours later still exact.
        assert_eq!(slot_nanos(30 * 36_000), 36_000 * NANOS_PER_SECOND);
        assert_eq!(slot_nanos(u64::MAX), u64::MAX);
    }

    #[test]
    fn a_second_has_thirty_pictures() {
        let mut track = VideoTrack::new(T0);
        assert_eq!(track.due(T0 - Duration::from_nanos(1)), None);
        let slots = take(&mut track, at(999));
        assert_eq!(slots.len(), 30);
        assert_eq!(slots[0].instant, T0);
        assert_eq!(slots[29].index, 29);
        assert_eq!(track.slots(), 30);
        assert_eq!(take(&mut track, at(1_000)).len(), 1);
    }

    #[test]
    fn a_pause_takes_no_place_in_the_video() {
        let mut track = VideoTrack::new(T0);
        track.pause(at(500)).unwrap();
        // Slots 0 to 14 lie before 500 ms; slot 15 is exactly there.
        assert_eq!(take(&mut track, at(9_000)).len(), 15);
        track.resume(at(5_500)).unwrap();
        let slots = take(&mut track, at(6_000));
        assert_eq!(slots[0].index, 15);
        assert_eq!(slots[0].instant, at(5_500));
        // The second half second after five seconds of pause.
        assert_eq!(track.slots(), 31);
    }

    #[test]
    fn every_later_slot_is_moved_by_every_earlier_pause() {
        let mut track = VideoTrack::new(T0);
        for (start, end) in [(100, 200), (300, 1_300), (1_300, 1_400)] {
            track.pause(at(start)).unwrap();
            track.resume(at(end)).unwrap();
        }
        let slots = take(&mut track, at(2_200));
        // 2200 ms minus 1200 ms of pauses is one second.
        assert_eq!(slots.last().unwrap().index, 30);
        assert_eq!(slots.last().unwrap().instant, at(2_200));
        assert!(
            slots
                .windows(2)
                .all(|pair| pair[0].instant < pair[1].instant)
        );
        assert!(slots.iter().all(|slot| track.may_show(slot.instant)));
    }

    #[test]
    fn frames_of_a_pause_or_before_the_start_are_never_shown() {
        let mut track = VideoTrack::new(T0);
        assert!(!track.may_show(T0 - Duration::from_millis(1)));
        assert!(track.may_show(T0));
        track.pause(at(100)).unwrap();
        assert!(track.may_show(at(99)));
        assert!(!track.may_show(at(100)));
        assert!(!track.may_show(at(5_000)));
        track.resume(at(200)).unwrap();
        assert!(!track.may_show(at(199)));
        assert!(track.may_show(at(200)));
    }

    #[test]
    fn catching_up_leaves_slots_out_but_keeps_the_time() {
        let mut track = VideoTrack::new(T0);
        track.catch_up(at(1_000));
        let slot = track.due(at(1_000)).unwrap();
        assert_eq!((slot.index, slot.instant), (30, at(1_000)));
        track.catch_up(at(1_000));
        assert_eq!(track.due(at(1_000)), Some(slot));
    }

    #[test]
    fn catching_up_stops_at_an_open_pause() {
        let mut track = VideoTrack::new(T0);
        track.pause(at(500)).unwrap();
        track.catch_up(at(9_000));
        assert_eq!(track.slots(), 14);
    }

    #[test]
    fn pauses_out_of_order_are_refused() {
        let mut track = VideoTrack::new(T0);
        assert_eq!(track.resume(at(1)), Err(TimelineError::NotPaused));
        track.pause(at(10)).unwrap();
        assert_eq!(track.pause(at(20)), Err(TimelineError::AlreadyPaused));
        assert_eq!(track.resume(at(5)), Err(TimelineError::ResumeBeforePause));
    }
}
