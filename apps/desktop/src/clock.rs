#![forbid(unsafe_code)]
//! Process clock and recording identities.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use framelet_core::RecordingId;
use framelet_core::ports::MonotonicClock;

/// Monotonic time since the program started. One instance is shared by every
/// capture and media adapter (ADR-0026).
#[derive(Clone, Copy, Debug)]
pub struct ProcessClock(Instant);

impl ProcessClock {
    pub fn start() -> Self {
        Self(Instant::now())
    }
}

impl MonotonicClock for ProcessClock {
    fn now(&self) -> Duration {
        self.0.elapsed()
    }
}

/// Identity for a recording started now: the UTC date and time as digits
/// (`20261223140509`), so file names sort by time. Wall-clock time is used
/// for naming only, never for timing; storage keeps equal names apart.
pub fn recording_id_now() -> RecordingId {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    RecordingId::new(utc_digits(seconds))
}

/// `YYYYMMDDhhmmss` for seconds since the Unix epoch (proleptic Gregorian
/// calendar, civil-from-days algorithm).
fn utc_digits(seconds: u64) -> u64 {
    let days = seconds / 86_400 + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + u64::from(month <= 2);
    [
        month,
        day,
        seconds / 3_600 % 24,
        seconds / 60 % 60,
        seconds % 60,
    ]
    .into_iter()
    .fold(year, |digits, part| {
        digits.saturating_mul(100).saturating_add(part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identities_are_readable_utc_timestamps() {
        for (seconds, expected) in [
            (0, 19_700_101_000_000),
            (951_782_399, 20_000_228_235_959),
            (951_782_400, 20_000_229_000_000),
            (1_798_034_709, 20_261_223_140_509),
            (4_107_542_400, 21_000_301_000_000),
        ] {
            assert_eq!(utc_digits(seconds), expected);
        }
    }
}
