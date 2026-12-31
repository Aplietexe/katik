use katik_core::judge::Rest;
use serde::Deserialize;
use std::time::Duration;

pub const MOMENT: Duration = Duration::from_millis(100);
const READ_AGAIN: Duration = Duration::from_secs(1);
const LAST_READ_BEFORE_END: Duration = Duration::from_millis(500);
/// How long a page with enough to read may stay busy while it doesn't grow and no data arrives. Real pages that did so
/// were complete.
const STILL: Duration = Duration::from_secs(2);
/// How long timers count, and how long a page with only a little to read may go on loading. No later timer brought a page
/// its content. JetBrains sites wait ten seconds for a sign-in in a frame, which the browser doesn't load, before they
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
pub struct Reading {
    last: Option<Read>,
    /// When more of an answer last arrived.
    data_at: Duration,
}

#[derive(Debug)]
struct Read {
    changes: u64,
    rest: Rest,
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

impl Reading {
    pub fn read(&mut self, look: &Look, length: usize, rest: Rest, now: Duration) {
        let last_growth =
            self.last.as_ref().map(|last| last.growth).filter(|growth| growth.is_within_a_percent_of(length));
        let growth = last_growth.unwrap_or(Growth { length, at: now });
        self.last = Some(Read { changes: look.changes, rest, at: now, growth });
    }

    pub fn receives(&mut self, now: Duration) {
        self.data_at = now;
    }

    pub fn is_unchanged(&self, look: &Look) -> bool {
        self.last.as_ref().is_some_and(|last| last.changes == look.changes)
    }

    pub fn rest(&self) -> Rest {
        self.last.as_ref().map_or_default(|last| last.rest)
    }

    pub fn is_empty(&self) -> bool {
        self.last.is_none()
    }

    pub fn next(&self, look: &Look, loading: bool, now: Duration, end: Duration) -> Next {
        let wait = look.waits.iter().copied().min().map(Duration::from_millis);
        let working = wait.is_some_and(|wait| wait < MOMENT);
        let (read, rest, grown) = self.last.as_ref().map_or_default(|last| (last.at, last.rest, last.growth.at));
        if loading || working {
            let last = end.saturating_sub(LAST_READ_BEFORE_END);
            let due = if read < last { last.min(read + READ_AGAIN) } else { read + READ_AGAIN };
            let suffices = match rest {
                Rest::Nothing => true,
                Rest::More => now >= PATIENCE,
                Rest::Content => now >= PATIENCE && !loading,
            };
            return match self.is_unchanged(look) {
                true if suffices && now - grown.max(self.data_at) >= STILL => Next::End,
                false if now >= due => Next::Read,
                _ => Next::Wait(if loading { MOMENT } else { MOMENT / 4 }),
            };
        }
        match wait {
            _ if !self.is_unchanged(look) => Next::Read,
            Some(wait) if rest != Rest::Nothing && now + wait < end.min(PATIENCE) => Next::Wait(wait),
            _ => Next::End,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const RESTS: [Rest; 3] = [Rest::Nothing, Rest::More, Rest::Content];

    fn seconds(tenths: u64) -> Duration {
        Duration::from_millis(tenths * 100)
    }

    proptest! {
        #[test]
        fn a_page_ends_only_as_it_was_read(
            steps in prop::collection::vec(
                (0..3u64, prop::collection::vec(0..5000u64, 0..3), any::<bool>(), prop::sample::select(&RESTS[..]), 1..30u64),
                1..40,
            ),
        ) {
            let end = seconds(200);
            let (mut reading, mut changes, mut now, mut last_rest) = (Reading::default(), 0, Duration::ZERO, Rest::Content);
            for (changed, waits, loading, rest, later) in steps {
                changes += changed;
                now += seconds(later);
                let look = Look { changes, waits };
                match reading.next(&look, loading, now, end) {
                    Next::Read => {
                        prop_assert!(!reading.is_unchanged(&look), "read twice for nothing");
                        reading.read(&look, 1000, rest, now);
                        last_rest = rest;
                    }
                    Next::End => {
                        let loads = loading && (last_rest == Rest::Content || now < PATIENCE);
                        let pending = loads || look.waits.iter().any(|wait| now + Duration::from_millis(*wait) < PATIENCE);
                        prop_assert!(reading.is_unchanged(&look), "ended on something else than what was read");
                        prop_assert!(last_rest == Rest::Nothing || !pending, "gave up while something could still come");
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
                reading.read(&look, 1000, Rest::Content, seconds(*tick));
            }
            next == Next::Read
        });
        assert_eq!(reads.collect::<Vec<_>>(), [10, 20, 29]);
    }

    #[test]
    fn a_page_that_never_rests_ends_once_nothing_grows_or_arrives() {
        for (loading, rest, last_data, expected) in [
            (true, Rest::Nothing, 0, 50),
            (false, Rest::Nothing, 90, 110),
            (true, Rest::More, 0, 120),
            (false, Rest::Content, 0, 120),
        ] {
            let mut reading = Reading::default();
            let mut ticks = 0;
            let end = (0..200).map(seconds).find(|now| {
                ticks += 1;
                if *now <= seconds(last_data) {
                    reading.receives(*now);
                }
                let look = Look { changes: ticks, waits: vec![10] };
                let length = 10_000 * now.as_secs().min(3) as usize + 5_000 + ticks as usize % 10;
                for _ in 0..2 {
                    match reading.next(&look, loading, *now, seconds(200)) {
                        Next::Read if length > 20_000 => reading.read(&look, length, rest, *now),
                        Next::Read => reading.read(&look, length, Rest::Content, *now),
                        next => return next == Next::End,
                    }
                }
                false
            });
            assert_eq!(end, Some(seconds(expected)));
        }
    }
}
