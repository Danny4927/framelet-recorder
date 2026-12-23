#![forbid(unsafe_code)]
//! Optional countdown between the user's Start and the start of capture
//! (REQ-UX-06). A pure value over [`MonotonicClock`](crate::ports::MonotonicClock)
//! readings: whoever drives it starts capture only when [`Countdown::tick`]
//! returns [`CountdownTick::Due`], so abandoning it starts nothing.

use std::time::Duration;

/// Length of the countdown (Spec §4.5).
pub const COUNTDOWN_LENGTH: Duration = Duration::from_secs(3);

/// A running countdown (value object).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Countdown {
    started_at: Duration,
}

/// State of a countdown at one clock reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CountdownTick {
    /// Capture must not start yet.
    Waiting {
        /// Whole seconds left, rounded up: 3, 2, 1.
        seconds_left: u64,
    },
    /// The countdown elapsed; capture may start.
    Due,
}

impl Countdown {
    /// Starts a countdown at a monotonic clock reading.
    #[must_use]
    pub const fn starting_at(now: Duration) -> Self {
        Self { started_at: now }
    }

    /// Returns the state at a later clock reading.
    #[must_use]
    pub fn tick(self, now: Duration) -> CountdownTick {
        let elapsed = now.saturating_sub(self.started_at);
        let left = COUNTDOWN_LENGTH.saturating_sub(elapsed);
        if left.is_zero() {
            return CountdownTick::Due;
        }
        let seconds_left = left
            .as_secs()
            .saturating_add(u64::from(left.subsec_nanos() > 0));
        CountdownTick::Waiting { seconds_left }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_due_exactly_after_three_seconds() {
        let start = Duration::from_secs(100);
        let countdown = Countdown::starting_at(start);
        for (elapsed_millis, expected) in [
            (0, CountdownTick::Waiting { seconds_left: 3 }),
            (1, CountdownTick::Waiting { seconds_left: 3 }),
            (1_000, CountdownTick::Waiting { seconds_left: 2 }),
            (2_999, CountdownTick::Waiting { seconds_left: 1 }),
            (3_000, CountdownTick::Due),
            (60_000, CountdownTick::Due),
        ] {
            let now = start + Duration::from_millis(elapsed_millis);
            assert_eq!(countdown.tick(now), expected, "{elapsed_millis} ms");
        }
    }

    #[test]
    fn a_reading_before_the_start_never_shortens_it() {
        let countdown = Countdown::starting_at(Duration::from_secs(5));
        assert_eq!(
            countdown.tick(Duration::ZERO),
            CountdownTick::Waiting { seconds_left: 3 }
        );
    }
}
