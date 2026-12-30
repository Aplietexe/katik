use crate::{
    args::MAX_PATTERNS,
    listing::{Line, Listing},
    matching::Match,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::RangeInclusive,
};

const CONTEXT_LINES: usize = 2;
const MAX_PASSAGES: usize = 20;

const LOCATION_BYTES: usize = 28;
const NUMBER_AND_MARK_BYTES: usize = 10;
const CUT_LINE_NOTE_BYTES: usize = 120;

/// Lines to show. Matches whose contexts overlap or touch belong to one passage, and so do neighboring chosen lines.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Passages {
    pub lines: Vec<Excerpt>,
    /// How many passages show at least one of their matches or chosen lines.
    pub shown: usize,
    /// How many there are in all. If one ends early for lack of room, its rest counts as another.
    pub total: usize,
}

/// A line, or only `length` bytes of it from byte `from` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub line: usize,
    pub from: usize,
    pub length: usize,
}

/// Matches in context, in at most `room` bytes of a reply. Patterns take turns, so that many matches of one leave room
/// for the others. The lines that introduce a PDF page or a search result come along with a match.
pub fn of_matches(
    listing: &Listing,
    mut patterns: Vec<impl Iterator<Item = Match> + Clone>,
    heading_lines: usize,
    room: usize,
) -> Passages {
    let mut wanted = vec![false; listing.total() + 1];
    for matches in &patterns {
        matches.clone().for_each(|m| wanted[m.first..=m.last].fill(true));
    }
    let passage_starts: Vec<usize> =
        split_into_passages(&numbers(&wanted), CONTEXT_LINES).map(|passage| passage[0]).collect();
    let mut begun = BTreeSet::new();
    let mut admits = |m: &Match| {
        let passage = passage_starts.partition_point(|start| *start <= m.first);
        begun.contains(&passage) || begun.len() < MAX_PASSAGES && begun.insert(passage)
    };
    let room_for_first_matches = room / 2;
    let mut choice = Choice::new(listing, room, room_for_first_matches / MAX_PATTERNS);
    for m in patterns.iter().filter_map(|matches| matches.clone().next()) {
        if admits(&m) {
            choice.add(m.first..=m.last, m.byte);
        }
    }
    while !choice.full && !patterns.is_empty() {
        patterns.retain_mut(|matches| {
            let Some(m) = matches.next() else { return false };
            if admits(&m) {
                choice.full |= !choice.has_room_for(&around(&m));
                choice.add(m.first..=m.last, m.byte);
                choice.add(around(&m), 0);
                choice.add_heading(m.first, heading_lines);
            }
            true
        });
    }
    choice.finish(&wanted, CONTEXT_LINES)
}

fn around(m: &Match) -> RangeInclusive<usize> {
    m.first.saturating_sub(CONTEXT_LINES)..=m.last + CONTEXT_LINES
}

fn numbers(wanted: &[bool]) -> Vec<usize> {
    (1..wanted.len()).filter(|line| wanted[*line]).collect()
}

fn split_into_passages(lines: &[usize], context: usize) -> impl Iterator<Item = &[usize]> {
    lines.chunk_by(move |a, b| b - a <= 2 * context + 1)
}

/// Chosen lines without context. The first ranges matter most.
pub fn of_lines(listing: &Listing, ranges: &[RangeInclusive<usize>], heading_lines: usize, room: usize) -> Passages {
    let mut wanted = vec![false; listing.total() + 1];
    let mut choice = Choice::new(listing, room, room / 2);
    for range in ranges {
        wanted[range.clone()].fill(true);
        choice.add(range.clone(), 0);
        choice.add_heading(*range.start(), heading_lines);
    }
    choice.finish(&wanted, 0)
}

struct Choice<'a> {
    listing: &'a Listing,
    bytes_left: usize,
    most_bytes_per_line: usize,
    lines: BTreeMap<usize, Excerpt>,
    full: bool,
}

impl<'a> Choice<'a> {
    fn new(listing: &'a Listing, room: usize, most_bytes_per_line: usize) -> Self {
        Self { listing, bytes_left: room, most_bytes_per_line, lines: BTreeMap::new(), full: false }
    }

    fn add_heading(&mut self, line: usize, heading_lines: usize) {
        if let Some(start) = self.listing.part_of(line).and_then(|part| self.listing.part_start(part)) {
            self.add(start..=start + heading_lines - 1, 0);
        }
    }

    fn add(&mut self, lines: RangeInclusive<usize>, first_line_byte_to_show: usize) {
        let first = *lines.start();
        for line in lines {
            let byte_to_show = if line == first { first_line_byte_to_show } else { 0 };
            let Some((excerpt, cost)) = self.excerpt_and_cost(line, byte_to_show) else { continue };
            let is_near = self.lines.range(line - 1..=line + 1).next().is_some();
            let location = if is_near { 0 } else { LOCATION_BYTES };
            self.full |= cost + location > self.bytes_left;
            if self.full {
                return;
            }
            self.bytes_left -= cost + location;
            self.lines.insert(line, excerpt);
        }
    }

    fn has_room_for(&self, lines: &RangeInclusive<usize>) -> bool {
        lines.clone().filter_map(|line| self.excerpt_and_cost(line, 0)).map(|(_, cost)| cost).sum::<usize>()
            + LOCATION_BYTES
            <= self.bytes_left
    }

    fn excerpt_and_cost(&self, line: usize, byte_to_show: usize) -> Option<(Excerpt, usize)> {
        let (Line::Site(text) | Line::Katik(text)) = self.listing.line(line)?;
        let excerpt = cut(line, text, byte_to_show, self.most_bytes_per_line);
        let note = if excerpt.length < text.len() { CUT_LINE_NOTE_BYTES } else { 0 };
        let cost = NUMBER_AND_MARK_BYTES + excerpt.length + note;
        (!self.lines.contains_key(&line)).then_some((excerpt, cost))
    }

    fn finish(self, wanted: &[bool], context: usize) -> Passages {
        let is_shown = |line: &usize| self.lines.contains_key(line);
        let mut missing = numbers(wanted);
        let shown = split_into_passages(&missing, context).filter(|passage| passage.iter().any(is_shown)).count();
        missing.retain(|line| !is_shown(line));
        let total = shown + split_into_passages(&missing, context).count();
        Passages { lines: self.lines.into_values().collect(), shown, total }
    }
}

fn cut(line: usize, text: &str, byte_to_show: usize, most: usize) -> Excerpt {
    if text.len() <= most {
        return Excerpt { line, from: 0, length: text.len() };
    }
    let context_before = most / 4;
    let from = text.floor_char_boundary(byte_to_show.saturating_sub(context_before).min(text.len() - most));
    Excerpt { line, from, length: text.floor_char_boundary(from + most) - from }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Remote;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    fn at(line: usize) -> Match {
        Match { first: line, last: line, byte: 0 }
    }

    fn numbers(passages: &Passages) -> Vec<usize> {
        passages.lines.iter().map(|excerpt| excerpt.line).collect()
    }

    #[test]
    fn a_match_far_into_a_long_line_is_visible() {
        let text = format!("short\n{}needle{}", "é".repeat(30_000), "é".repeat(30_000));
        let listing = Listing::site(&Remote::new(&text));
        let found = of_matches(&listing, vec![[Match { first: 2, last: 2, byte: 59_904 }].into_iter()], 1, 8_192);
        let Excerpt { from, length, .. } = found.lines[1];
        let line = text.lines().nth(1).expect("the long line");
        assert!(line[from..from + length].contains("needle") && length <= 512);
    }

    #[test]
    fn a_rare_pattern_is_among_the_first_twenty_passages() {
        let listing = Listing::site(&Remote::new(&"x\n".repeat(1_000)));
        let patterns = vec![(1..=100).map(|n| n * 9).collect::<Vec<_>>(), vec![999]];
        let patterns = patterns.into_iter().map(|lines| lines.into_iter().map(at)).collect();
        let found = of_matches(&listing, patterns, 1, 30_000);
        assert_eq!((found.shown, found.total), (20, 101));
        assert_eq!((numbers(&found)[0], numbers(&found).last()), (7, Some(&1_000)));
    }

    #[test]
    fn a_match_in_a_search_brings_the_title_and_address_of_its_result() {
        let mut listing = Listing::default();
        for _ in 0..2 {
            listing.start_part("Result");
            listing.push_site(&Remote::new("title\naddress\n1\n2\n3\n4\n5\n6"));
        }
        let found = of_matches(&listing, vec![[at(17)].into_iter()], 3, 8_192);
        assert_eq!(numbers(&found), [10, 11, 12, 15, 16, 17, 18]);
        assert_eq!((found.shown, found.total), (1, 1));
        let chosen = of_lines(&listing, &[17..=18, 5..=5], 3, 8_192);
        assert_eq!(numbers(&chosen), [1, 2, 3, 5, 10, 11, 12, 17, 18]);
        assert_eq!((chosen.shown, chosen.total), (2, 2));
    }

    proptest! {
        #[test]
        fn passages_keep_to_their_limits_and_say_what_is_missing(
            lengths in prop_oneof![
                prop::collection::vec(0..20usize, 1..400),
                prop::collection::vec(0..300usize, 1..400),
                prop::collection::vec(0..3_000usize, 1..400),
            ],
            patterns in prop::collection::vec(prop::collection::btree_set(1..400usize, 0..60), 1..=8),
            room in 4_000..40_000usize,
        ) {
            let text: String = lengths.iter().map(|length| "x".repeat(*length) + "\n").collect();
            let listing = Listing::site(&Remote::new(&text));
            let patterns: Vec<BTreeSet<usize>> =
                patterns.iter().map(|lines| lines.iter().copied().filter(|line| *line <= lengths.len()).collect()).collect();
            let found =
                of_matches(&listing, patterns.iter().map(|lines| lines.iter().copied().map(at)).collect(), 1, room);

            let shown: BTreeSet<usize> = numbers(&found).into_iter().collect();
            prop_assert!(shown.iter().copied().eq(numbers(&found)));
            prop_assert!(found.lines.iter().map(|e| e.length + 4).sum::<usize>() <= room);
            prop_assert!(found.shown <= 20);
            for lines in &patterns {
                prop_assert!(lines.first().is_none_or(|line| shown.contains(line)), "a pattern's first match is missing");
            }

            let matched: BTreeSet<usize> = patterns.into_iter().flatten().collect();
            let around = |matches: &BTreeSet<usize>| -> Vec<usize> {
                let lines: BTreeSet<usize> = matches.iter().flat_map(|line| line.saturating_sub(2)..=line + 2).collect();
                lines.into_iter().filter(|line| (1..=lengths.len()).contains(line)).collect()
            };
            let count = |lines: &[usize]| lines.chunk_by(|a, b| a + 1 == *b).count();
            let windows = around(&matched);
            prop_assert!(shown.iter().all(|line| windows.contains(line)));
            prop_assert_eq!(found.total - found.shown, count(&around(&matched.difference(&shown).copied().collect())));
            let separate = count(&windows);
            let no_line_is_cut = lengths.iter().all(|length| *length <= room / 16);
            let number_and_location_bytes = 60;
            let all_lines_fit = lengths.iter().sum::<usize>() + number_and_location_bytes * lengths.len() < room;
            if no_line_is_cut && all_lines_fit {
                prop_assert_eq!((found.shown, found.total), (separate.min(20), separate));
                prop_assert!(separate > 20 || numbers(&found) == windows);
            }
        }
    }
}
