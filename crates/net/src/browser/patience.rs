//! When a page is done.

use serde::Deserialize;
use std::time::Duration;

/// Work that a page puts off for less than this belongs to what it's doing now.
pub const MOMENT: Duration = Duration::from_millis(100);
/// How often a page that stays busy gets read.
const READ_AGAIN: Duration = Duration::from_secs(1);
/// When time is about to run out, so that a busy page gets read once more.
const LAST_READ: Duration = Duration::from_millis(500);
/// How long an accepted page may stay busy without growing. Real pages that did so were complete.
const STILL: Duration = Duration::from_secs(2);

/// What a page is up to.
#[derive(Debug, Deserialize)]
pub struct Look {
    /// How often the page has changed so far.
    changes: u64,
    /// Milliseconds until each timer that could still bring something new.
    waits: Vec<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Read,
    /// Look again after this long, or sooner if an answer arrives.
    Wait(Duration),
    /// The page is good enough, or nothing more will come.
    End,
}

/// What Katik has read of one document. All times count from its arrival.
#[derive(Debug, Default)]
pub struct Reading {
    last: Option<Read>,
}

#[derive(Debug)]
struct Read {
    changes: u64,
    good: bool,
    length: usize,
    at: Duration,
    /// When the page was first read at about this length.
    grown: Duration,
}

impl Reading {
    pub fn read(&mut self, look: &Look, length: usize, good: bool, now: Duration) {
        let same = self.last.as_ref().filter(|last| last.length.abs_diff(length) <= last.length / 100);
        // Small steps add up, so the length stays the one from when the page last grew.
        let (length, grown) = same.map_or((length, now), |last| (last.length, last.grown));
        self.last = Some(Read { changes: look.changes, good, length, at: now, grown });
    }

    /// Whether the page is still as it was read.
    pub fn shows(&self, look: &Look) -> bool {
        self.last.as_ref().is_some_and(|last| last.changes == look.changes)
    }

    /// Whether what was read last is good enough.
    pub fn is_good(&self) -> bool {
        self.last.as_ref().is_some_and(|last| last.good)
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_none()
    }

    /// `loading` says whether requests are in flight. No time is left at `end`.
    pub fn next(&self, look: &Look, loading: bool, now: Duration, end: Duration) -> Next {
        let wait = look.waits.iter().copied().min().map(Duration::from_millis);
        let working = wait.is_some_and(|wait| wait < MOMENT);
        let (read, good, grown) = self.last.as_ref().map_or_default(|last| (last.at, last.good, last.grown));
        if loading || working {
            let last = end.saturating_sub(LAST_READ);
            let due = if read < last { last.min(read + READ_AGAIN) } else { read + READ_AGAIN };
            return match self.shows(look) {
                true if good && now - grown >= STILL => Next::End,
                false if now >= due => Next::Read,
                _ => Next::Wait(if loading { MOMENT } else { MOMENT / 4 }),
            };
        }
        match wait {
            _ if !self.shows(look) => Next::Read,
            Some(wait) if !good && now + wait < end => Next::Wait(wait),
            _ => Next::End,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn seconds(tenths: u64) -> Duration {
        Duration::from_millis(tenths * 100)
    }

    proptest! {
        #[test]
        fn a_page_ends_only_as_it_was_read(
            steps in prop::collection::vec((0..3u64, prop::collection::vec(0..5000u64, 0..3), any::<bool>(), any::<bool>(), 1..30u64), 1..40),
        ) {
            let end = seconds(200);
            let (mut reading, mut changes, mut now, mut accepted) = (Reading::default(), 0, Duration::ZERO, false);
            for (changed, waits, loading, good, later) in steps {
                changes += changed;
                now += seconds(later);
                let look = Look { changes, waits };
                match reading.next(&look, loading, now, end) {
                    Next::Read => {
                        prop_assert!(!reading.shows(&look), "read twice for nothing");
                        reading.read(&look, 1000, good, now);
                        accepted = good;
                    }
                    Next::End => {
                        let pending = loading || look.waits.iter().any(|wait| now + Duration::from_millis(*wait) < end);
                        prop_assert!(reading.shows(&look), "ended on something else than what was read");
                        prop_assert!(accepted || !pending, "gave up while something could still come");
                    }
                    Next::Wait(time) => {
                        prop_assert!(time >= MOMENT / 4);
                        prop_assert!(loading || !look.waits.is_empty(), "waited for nothing");
                    }
                }
            }
        }
    }

    #[test]
    fn a_busy_page_is_read_every_second_and_shortly_before_time_runs_out() {
        let mut reading = Reading::default();
        let reads = (0..34).filter(|tick| {
            let look = Look { changes: *tick, waits: vec![] };
            let next = reading.next(&look, true, seconds(*tick), seconds(34));
            if next == Next::Read {
                reading.read(&look, 1000, false, seconds(*tick));
            }
            next == Next::Read
        });
        assert_eq!(reads.collect::<Vec<_>>(), [10, 20, 29]);
    }

    #[test]
    fn a_page_that_never_rests_ends_once_it_stops_growing() {
        let mut reading = Reading::default();
        let mut ticks = 0;
        // Grows until 3.0 s and keeps a clock after that.
        let end = (0..200).map(seconds).find(|now| {
            ticks += 1;
            let look = Look { changes: ticks, waits: vec![10] };
            let length = 10_000 * now.as_secs().min(3) as usize + 5_000 + ticks as usize % 10;
            for _ in 0..2 {
                match reading.next(&look, true, *now, seconds(200)) {
                    Next::Read => reading.read(&look, length, length > 20_000, *now),
                    next => return next == Next::End,
                }
            }
            false
        });
        assert_eq!(end, Some(seconds(50)));
    }
}
