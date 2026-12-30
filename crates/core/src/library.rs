//! Saved copies: which one answers an open, what a refresh replaces and what goes when space runs out.
//!
//! A download is named by the copy it will become, so a higher number always means a later start.

use crate::reference::{CopyId, Kind};
use std::{collections::HashMap, time::Duration};

/// Time since the session started.
pub type Now = Duration;

/// How long a complete response answers opens after its last open by URL.
pub const WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Reuse(CopyId),
    Join(CopyId),
    Start(CopyId),
}

/// How a download that saved something ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ending {
    Readable,
    /// The whole response arrived, but it isn't the requested content.
    Failed,
    /// The transfer stopped early.
    Partial,
}

/// Dropping a `T` must delete its files.
#[derive(Debug)]
pub struct Library<T> {
    /// The most bytes of saved files.
    limit: u64,
    /// How many bytes the files of a copy take.
    bytes: fn(&T) -> u64,
    copies: HashMap<CopyId, Entry<T>>,
    /// The copy that answers opens by URL, by that URL. It stays here after its files are gone, so that no older copy
    /// takes its place.
    current: HashMap<String, Current>,
    /// Downloads in progress and their URLs.
    running: HashMap<CopyId, String>,
    numbers: u32,
    uses: u64,
}

#[derive(Debug)]
struct Entry<T> {
    content: T,
    /// Higher means used more recently.
    used: u64,
}

/// A complete response.
#[derive(Debug)]
struct Current {
    copy: CopyId,
    readable: bool,
    /// Its last open by URL.
    opened: Now,
}

impl<T> Library<T> {
    pub fn new(limit: u64, bytes: fn(&T) -> u64) -> Self {
        let (copies, current, running) = (HashMap::new(), HashMap::new(), HashMap::new());
        Self { limit, bytes, copies, current, running, numbers: 0, uses: 0 }
    }

    /// Opens by URL. A refresh always starts its own download.
    pub fn open(&mut self, url: &str, refresh: bool, now: Now) -> Answer {
        if !refresh {
            if let Some(current) = self.current.get_mut(url).filter(|current| current.answers(&self.copies, now)) {
                current.opened = now;
                let copy = current.copy;
                self.touch(copy);
                return Answer::Reuse(copy);
            }
            let newest = self.running.iter().filter(|(_, other)| *other == url).max_by_key(|(copy, _)| copy.number);
            if let Some((copy, _)) = newest {
                return Answer::Join(*copy);
            }
        }
        let copy = self.number(Kind::Page);
        self.running.insert(copy, url.to_owned());
        Answer::Start(copy)
    }

    /// Saves what a download brought.
    pub fn finish(&mut self, copy: CopyId, ending: Ending, content: T, now: Now) {
        if let Some(url) = self.running.remove(&copy).filter(|_| ending != Ending::Partial) {
            let readable = ending == Ending::Readable;
            // A download that started earlier can end later.
            let is_better = |old: &Current| old.readable && (!readable || old.copy.number > copy.number);
            if !self.current.get(&url).is_some_and(|old| is_better(old) && old.answers(&self.copies, now)) {
                self.current.insert(url, Current { copy, readable, opened: now });
            }
        }
        self.add(copy, content);
    }

    /// Ends a download that saved nothing.
    pub fn abandon(&mut self, copy: CopyId) {
        self.running.remove(&copy);
    }

    /// Names the next copy.
    pub fn number(&mut self, kind: Kind) -> CopyId {
        self.numbers += 1;
        CopyId { kind, number: self.numbers }
    }

    pub fn add(&mut self, copy: CopyId, content: T) {
        self.copies.insert(copy, Entry { content, used: 0 });
        self.grow(copy);
    }

    /// Opens a copy by reference, which counts as a use.
    pub fn get(&mut self, copy: CopyId) -> Option<&T> {
        self.touch(copy);
        self.copies.get(&copy).map(|entry| &entry.content)
    }

    /// Makes room for the files of a copy. Call it after adding one.
    pub fn grow(&mut self, copy: CopyId) {
        self.touch(copy);
        self.make_room();
    }

    fn touch(&mut self, copy: CopyId) {
        self.uses += 1;
        if let Some(entry) = self.copies.get_mut(&copy) {
            entry.used = self.uses;
        }
    }

    /// Removes the least recently used copies, but never the last one used, even if it's over the limit alone.
    fn make_room(&mut self) {
        while self.copies.len() > 1
            && self.copies.values().map(|entry| (self.bytes)(&entry.content)).sum::<u64>() > self.limit
        {
            let oldest = self.copies.iter().min_by_key(|(_, entry)| entry.used).map(|(copy, _)| *copy);
            oldest.and_then(|copy| self.copies.remove(&copy));
        }
    }
}

impl Current {
    fn answers<T>(&self, copies: &HashMap<CopyId, Entry<T>>, now: Now) -> bool {
        now < self.opened + WINDOW && copies.contains_key(&self.copy)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use std::{
        cell::Cell,
        collections::{HashMap, HashSet},
    };

    #[derive(Clone, Debug)]
    enum Act {
        Open { url: usize, refresh: bool },
        Finish { which: usize, ending: Ending, bytes: u64 },
        Abandon { which: usize },
        Reference { which: usize },
        Wait { minutes: u64 },
    }

    fn acts() -> impl Strategy<Value = Vec<Act>> {
        let ending = prop_oneof![Just(Ending::Readable), Just(Ending::Failed), Just(Ending::Partial)];
        let act = prop_oneof![
            4 => (0..2usize, any::<bool>()).prop_map(|(url, refresh)| Act::Open { url, refresh }),
            4 => (0..4usize, ending, 1..60u64).prop_map(|(which, ending, bytes)| Act::Finish { which, ending, bytes }),
            1 => (0..4usize).prop_map(|which| Act::Abandon { which }),
            2 => (0..12usize).prop_map(|which| Act::Reference { which }),
            2 => (0..12u64).prop_map(|minutes| Act::Wait { minutes }),
        ];
        prop::collection::vec(act, 1..60)
    }

    /// What callers have seen: every finished download in order, and every open by URL that a copy answered.
    #[derive(Default)]
    struct History {
        finished: Vec<(usize, CopyId, Ending, Now)>,
        reused: Vec<(CopyId, Now)>,
    }

    impl History {
        /// Whether a copy still answers opens by URL, going by its last open alone.
        fn unexpired(&self, copy: CopyId, now: Now) -> bool {
            let finished = self.finished.iter().filter(|(_, c, ..)| *c == copy).map(|(.., at)| *at);
            let reused = self.reused.iter().filter(|(c, _)| *c == copy).map(|(_, at)| *at);
            finished.chain(reused).max().is_some_and(|last| now - last < Duration::from_secs(900))
        }

        /// The newest readable copy of a URL, or the last failure if no visit ever succeeded.
        fn best(&self, url: usize) -> Option<CopyId> {
            let of_url = |ending| self.finished.iter().filter(move |(u, _, e, _)| *u == url && *e == ending);
            let readable = of_url(Ending::Readable).max_by_key(|(_, copy, ..)| copy.number);
            readable.or_else(|| of_url(Ending::Failed).next_back()).map(|(_, copy, ..)| *copy)
        }
    }

    proptest! {
        #[test]
        fn references_and_reuse_keep_their_promises(acts in acts()) {
            let mut library = Library::<(String, u64)>::new(100, |(_, bytes)| *bytes);
            let mut now = Now::ZERO;
            let mut running: Vec<(usize, CopyId)> = Vec::new();
            let mut history = History::default();
            let mut facts: HashMap<CopyId, (String, u64)> = HashMap::new();
            let mut gone: HashSet<CopyId> = HashSet::new();
            let mut started = 0;
            for act in acts {
                match act {
                    Act::Open { url, refresh } => {
                        let is_here = |copy: &CopyId| library.copies.contains_key(copy);
                        let best = history.best(url).filter(|copy| is_here(copy) && history.unexpired(*copy, now));
                        match library.open(&url.to_string(), refresh, now) {
                            Answer::Reuse(copy) => {
                                prop_assert!(!refresh && best.is_none_or(|best| best == copy));
                                prop_assert!(history.unexpired(copy, now) && !gone.contains(&copy));
                                let mut finished = history.finished.iter().skip_while(|(_, c, ..)| *c != copy);
                                let (u, _, ending, _) = finished.next().expect("a finished download");
                                prop_assert!(*u == url && *ending != Ending::Partial);
                                // A copy that a newer one replaced doesn't come back, even if the newer one is gone.
                                let is_replaced = finished.any(|(u, later, ending, _)| {
                                    *u == url && *ending == Ending::Readable && later.number > copy.number
                                });
                                prop_assert!(!is_replaced);
                                history.reused.push((copy, now));
                            }
                            Answer::Join(copy) => {
                                prop_assert!(!refresh && best.is_none());
                                prop_assert!(running.contains(&(url, copy)));
                            }
                            Answer::Start(copy) => {
                                prop_assert!(copy.number > started, "numbers are never reused");
                                started = copy.number;
                                prop_assert!(refresh || best.is_none() && running.iter().all(|(u, _)| *u != url));
                                running.push((url, copy));
                            }
                        }
                    }
                    Act::Finish { which, ending, bytes } if !running.is_empty() => {
                        let (url, copy) = running.remove(which % running.len());
                        let fact = (format!("what {copy} brought"), bytes);
                        library.finish(copy, ending, fact.clone(), now);
                        facts.insert(copy, fact);
                        history.finished.push((url, copy, ending, now));
                        prop_assert!(library.get(copy).is_some(), "the newest copy is never evicted");
                    }
                    Act::Abandon { which } if !running.is_empty() => {
                        library.abandon(running.remove(which % running.len()).1);
                    }
                    Act::Reference { which } if started > 0 => {
                        let copy = CopyId { kind: Kind::Page, number: which as u32 % started + 1 };
                        match library.get(copy) {
                            Some(content) => {
                                prop_assert!(!gone.contains(&copy), "an evicted copy came back");
                                prop_assert_eq!(content, &facts[&copy]);
                            }
                            None if facts.contains_key(&copy) => {
                                gone.insert(copy);
                            }
                            None => {}
                        }
                    }
                    Act::Wait { minutes } => now += Duration::from_secs(60 * minutes),
                    _ => {}
                }
                let kept: Vec<u64> = library.copies.keys().map(|copy| facts[copy].1).collect();
                prop_assert!(kept.len() == 1 || kept.iter().sum::<u64>() <= 100);
            }
        }
    }

    const URL: &str = "https://example.org/";

    fn start(library: &mut Library<u64>, refresh: bool, now: Now) -> CopyId {
        match library.open(URL, refresh, now) {
            Answer::Start(copy) => copy,
            other => panic!("expected a download, got {other:?}"),
        }
    }

    /// The table in the requirements, row by row, with an unexpired and an expired readable copy.
    #[test]
    fn a_refresh_follows_the_table() {
        for (ending, expired, reuses_new) in [
            (Ending::Readable, false, true),
            (Ending::Readable, true, true),
            (Ending::Failed, false, false),
            (Ending::Failed, true, true),
            (Ending::Partial, false, false),
        ] {
            let mut library = Library::new(1000, |bytes| *bytes);
            let first = start(&mut library, false, Now::ZERO);
            library.finish(first, Ending::Readable, 1, Now::ZERO);
            let now = if expired { WINDOW } else { WINDOW / 2 };
            let second = start(&mut library, true, now);
            library.finish(second, ending, 1, now);
            let expected = if reuses_new { second } else { first };
            assert_eq!(library.open(URL, false, now), Answer::Reuse(expected), "{ending:?}, expired: {expired}");
        }
    }

    #[test]
    fn the_least_recently_used_copy_goes_first() {
        let mut library = Library::new(10, Cell::get);
        let copies = [(); 3].map(|()| library.number(Kind::Search));
        library.add(copies[0], Cell::new(4));
        library.add(copies[1], Cell::new(4));
        library.get(copies[0]);
        library.add(copies[2], Cell::new(4));
        assert_eq!(copies.map(|copy| library.get(copy).is_some()), [true, false, true]);
        library.get(copies[2]).expect("the last copy").set(7);
        library.grow(copies[2]);
        assert_eq!(copies.map(|copy| library.get(copy).is_some()), [false, false, true]);
    }
}
