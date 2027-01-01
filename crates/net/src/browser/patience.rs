use serde::Deserialize;
use std::time::Duration;

pub const MOMENT: Duration = Duration::from_millis(100);
const READ_AGAIN: Duration = Duration::from_secs(1);
const LAST_READ_BEFORE_END: Duration = Duration::from_millis(500);
/// How long a page with enough to read may stay busy while it doesn't grow and no data arrives. Real pages that did so
/// were complete.
const STILL: Duration = Duration::from_secs(2);
/// How long timers count, and how long a page with little to read may go on loading. No later timer brought a page its
/// content. JetBrains sites wait ten seconds for a sign-in in a frame, which the browser doesn't load, before they
/// show the rest.
const PATIENCE: Duration = Duration::from_secs(12);

#[derive(Debug, Deserialize)]
pub struct Look {
    changes: u64,
    /// Milliseconds until each timer that could still bring something new.
    waits: Vec<u64>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Read,
    Wait(Duration),
    End,
}

/// What Katik has read of one document. All times count from its arrival.
#[derive(Debug, Default)]
pub struct Progress {
    last: Option<Read>,
    /// When more of an answer last arrived.
    data_at: Duration,
}

#[derive(Debug)]
struct Read {
    changes: u64,
    has_enough: bool,
    at: Duration,
    growth: Growth,
}

#[derive(Clone, Copy, Debug)]
struct Growth {
    length: usize,
    at: Duration,
}

impl Growth {
    fn is_within_a_percent_of(&self, length: usize) -> bool {
        self.length.abs_diff(length) <= self.length / 100
    }
}

impl Progress {
    pub fn read(&mut self, look: &Look, length: usize, has_enough: bool, now: Duration) {
        let last_growth =
            self.last.as_ref().map(|last| last.growth).filter(|growth| growth.is_within_a_percent_of(length));
        let growth = last_growth.unwrap_or(Growth { length, at: now });
        self.last = Some(Read { changes: look.changes, has_enough, at: now, growth });
    }

    pub fn receives(&mut self, now: Duration) {
        self.data_at = now;
    }

    pub fn is_unchanged(&self, look: &Look) -> bool {
        self.last.as_ref().is_some_and(|last| last.changes == look.changes)
    }

    pub fn has_enough(&self) -> bool {
        self.last.as_ref().is_some_and(|last| last.has_enough)
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_none()
    }

    pub fn next(&self, look: &Look, loading: bool, now: Duration, end: Duration) -> Next {
        let wait = look.waits.iter().copied().min().map(Duration::from_millis);
        let working = wait.is_some_and(|wait| wait < MOMENT);
        let (read, grown) = self.last.as_ref().map_or_default(|last| (last.at, last.growth.at));
        if loading || working {
            let last = end.saturating_sub(LAST_READ_BEFORE_END);
            let due = if read < last { last.min(read + READ_AGAIN) } else { read + READ_AGAIN };
            let suffices = self.has_enough() || now >= PATIENCE;
            return match self.is_unchanged(look) {
                true if suffices && now - grown.max(self.data_at) >= STILL => Next::End,
                false if now >= due => Next::Read,
                _ => Next::Wait(if loading { MOMENT } else { MOMENT / 4 }),
            };
        }
        match wait {
            _ if !self.is_unchanged(look) => Next::Read,
            Some(wait) if !self.has_enough() && now + wait < end.min(PATIENCE) => Next::Wait(wait),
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
            steps in prop::collection::vec(
                (0..3u64, prop::collection::vec(0..5000u64, 0..3), any::<bool>(), any::<bool>(), 1..30u64),
                1..40,
            ),
        ) {
            let end = seconds(200);
            let (mut progress, mut changes, mut now) = (Progress::default(), 0, Duration::ZERO);
            for (changed, waits, loading, has_enough, later) in steps {
                changes += changed;
                now += seconds(later);
                let look = Look { changes, waits };
                match progress.next(&look, loading, now, end) {
                    Next::Read => {
                        prop_assert!(!progress.is_unchanged(&look), "read twice for nothing");
                        progress.read(&look, 1000, has_enough, now);
                    }
                    Next::End => {
                        let comes = |wait: &u64| now + Duration::from_millis(*wait) < PATIENCE;
                        let pending = loading && now < PATIENCE || look.waits.iter().any(comes);
                        prop_assert!(progress.is_unchanged(&look), "ended on something else than what was read");
                        prop_assert!(progress.has_enough() || !pending, "gave up while something could still come");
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
        let mut progress = Progress::default();
        let reads = (0..34).filter(|tick| {
            let look = Look { changes: *tick, waits: vec![] };
            let next = progress.next(&look, true, seconds(*tick), seconds(34));
            if next == Next::Read {
                progress.read(&look, 1000, false, seconds(*tick));
            }
            next == Next::Read
        });
        assert_eq!(reads.collect::<Vec<_>>(), [10, 20, 29]);
    }

    #[test]
    fn a_page_that_never_rests_ends_once_nothing_grows_or_arrives() {
        for (loading, has_enough, last_data, expected) in
            [(true, true, 0, 50), (false, true, 90, 110), (true, false, 0, 120), (false, false, 0, 120)]
        {
            let mut progress = Progress::default();
            let mut ticks = 0;
            let end = (0..200).map(seconds).find(|now| {
                ticks += 1;
                if *now <= seconds(last_data) {
                    progress.receives(*now);
                }
                let look = Look { changes: ticks, waits: vec![10] };
                let length = 10_000 * now.as_secs().min(3) as usize + 5_000 + ticks as usize % 10;
                for _ in 0..2 {
                    match progress.next(&look, loading, *now, seconds(200)) {
                        Next::Read => progress.read(&look, length, has_enough && length > 20_000, *now),
                        next => return next == Next::End,
                    }
                }
                false
            });
            assert_eq!(end, Some(seconds(expected)));
        }
    }
}
