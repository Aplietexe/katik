use crate::{
    listing::Listing,
    matching::Match,
    rows::{Excerpt, ROW_BYTES, Rows},
};
use std::{collections::BTreeSet, ops::RangeInclusive};

const CONTEXT_ROWS: usize = 2;
const MAX_PASSAGES: usize = 20;

const LOCATION_BYTES: usize = 28;
const NUMBER_AND_MARK_BYTES: usize = 10;
const CUT_LINE_NOTE_BYTES: usize = 120;

/// Lines to show. Matches whose contexts overlap or touch belong to one passage, and so do neighboring chosen lines. In a
/// long line, a passage ends with the context of its first match, so that a minified file doesn't fill the reply.
#[derive(Debug)]
pub struct Passages {
    pub lines: Vec<Excerpt>,
    /// How many passages show at least one of their matches or chosen lines.
    pub shown: usize,
    /// How many there are in all. If one ends early for lack of room, its rest counts as another.
    pub total: usize,
}

/// The matches of a listing in context. Finding them takes long in a large text, and showing them doesn't.
#[derive(Debug)]
pub struct Candidates {
    rows: Rows,
    matched: Vec<bool>,
    passage_starts: Vec<usize>,
    begun: BTreeSet<usize>,
    /// The rows to show, for as long as there's room.
    order: Vec<usize>,
}

impl Candidates {
    /// Patterns take turns, so that many matches of one leave room for the others. The lines that introduce a PDF page or
    /// a search result come along with a match.
    pub fn new(
        listing: &Listing,
        mut patterns: Vec<impl Iterator<Item = Match> + Clone>,
        heading_lines: usize,
        most_room: usize,
    ) -> Self {
        let rows = Rows::new(listing);
        let mut matched = vec![false; rows.total() + 1];
        for matches in &patterns {
            matches.clone().for_each(|m| matched[m.first..=m.last].fill(true));
        }
        let passage_starts = passage_starts(&rows, &matched);
        let mut begun = BTreeSet::new();
        let mut admits = |m: &Match| {
            let passage = passage_of(m.first, &passage_starts);
            begun.contains(&passage) || begun.len() < MAX_PASSAGES && begun.insert(passage)
        };
        let mut choice = Choice::new(listing, &rows, most_room);
        for m in patterns.iter().filter_map(|matches| matches.clone().next()) {
            if admits(&m) {
                choice.add(m.first..=m.last);
            }
        }
        while !choice.full && !patterns.is_empty() {
            patterns.retain_mut(|matches| {
                let Some(m) = matches.next() else { return false };
                if admits(&m) {
                    choice.add(m.first..=m.last);
                    choice.add_heading(rows.line(m.first), heading_lines);
                    choice.add(m.first.saturating_sub(CONTEXT_ROWS)..=m.last + CONTEXT_ROWS);
                }
                true
            });
        }
        let order = choice.order;
        Self { rows, matched, passage_starts, begun, order }
    }

    /// What fits in `room` bytes of a reply.
    pub fn within(&self, listing: &Listing, room: usize) -> Passages {
        let mut choice = Choice::new(listing, &self.rows, room);
        choice.add(self.order.iter().copied());
        choice.finish(&self.matched, &self.passage_starts, &self.begun)
    }
}

/// Chosen lines without context. The first ranges matter most.
pub fn of_lines(listing: &Listing, ranges: &[RangeInclusive<usize>], heading_lines: usize, room: usize) -> Passages {
    let rows = Rows::new(listing);
    let mut chosen = vec![false; rows.total() + 1];
    let mut choice = Choice::new(listing, &rows, room);
    let most_rows_per_line = (room / 2 / ROW_BYTES).max(1);
    for range in ranges {
        for row in range.clone().flat_map(|line| rows.of_line(line).take(most_rows_per_line)) {
            chosen[row] = true;
            choice.add([row]);
        }
        choice.add_heading(*range.start(), heading_lines);
    }
    let passage_starts: Vec<usize> = (1..chosen.len()).filter(|row| chosen[*row] && !chosen[row - 1]).collect();
    choice.finish(&chosen, &passage_starts, &(1..=passage_starts.len()).collect())
}

fn passage_starts(rows: &Rows, matched: &[bool]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut last = None;
    for line in rows.lines() {
        for row in line.clone().filter(|row| matched[*row]) {
            let contexts_touch = last.is_some_and(|last| row - last <= 2 * CONTEXT_ROWS + 1);
            let is_in_long_line_with_last = last.is_some_and(|last| line.contains(&last));
            let is_near_start = starts.last().is_some_and(|start| row - start <= CONTEXT_ROWS);
            if !contexts_touch || is_in_long_line_with_last && !is_near_start {
                starts.push(row);
            }
            last = Some(row);
        }
    }
    starts
}

/// The number of the passage, starting at one.
fn passage_of(row: usize, passage_starts: &[usize]) -> usize {
    passage_starts.partition_point(|start| *start <= row)
}

struct Choice<'a> {
    listing: &'a Listing,
    rows: &'a Rows,
    bytes_left: usize,
    chosen: BTreeSet<usize>,
    order: Vec<usize>,
    full: bool,
}

impl<'a> Choice<'a> {
    fn new(listing: &'a Listing, rows: &'a Rows, room: usize) -> Self {
        Self { listing, rows, bytes_left: room, chosen: BTreeSet::new(), order: Vec::new(), full: false }
    }

    fn add_heading(&mut self, line: usize, heading_lines: usize) {
        if let Some(start) = self.listing.part_of(line).and_then(|part| self.listing.part_start(part)) {
            self.add((start..start + heading_lines).map(|line| *self.rows.of_line(line).start()));
        }
    }

    fn add(&mut self, rows: impl IntoIterator<Item = usize>) {
        for row in rows {
            if self.chosen.contains(&row) {
                continue;
            }
            let Some(cost) = self.cost(row) else { continue };
            self.full |= cost > self.bytes_left;
            if self.full {
                return;
            }
            self.bytes_left -= cost;
            self.chosen.insert(row);
            self.order.push(row);
        }
    }

    fn cost(&self, row: usize) -> Option<usize> {
        let excerpt = self.rows.excerpt(self.listing, row..=row)?;
        let line = self.rows.of_line(excerpt.line);
        let mut neighbors = self.chosen.range(row - 1..=row + 1).peekable();
        let location = if neighbors.peek().is_none() { LOCATION_BYTES } else { 0 };
        let note = if line.start() == line.end() { 0 } else { CUT_LINE_NOTE_BYTES };
        let goes_on = neighbors.any(|neighbor| line.contains(neighbor));
        Some(excerpt.length + location + if goes_on { 0 } else { NUMBER_AND_MARK_BYTES + note })
    }

    fn finish(self, wanted: &[bool], passage_starts: &[usize], begun: &BTreeSet<usize>) -> Passages {
        let wanted_and_chosen = self.chosen.iter().filter(|row| wanted[**row]);
        let shown: BTreeSet<usize> = wanted_and_chosen.map(|row| passage_of(*row, passage_starts)).collect();
        let shown = shown.intersection(begun).count();
        let is_missing = |row: usize| wanted[row] && !self.chosen.contains(&row);
        let ends = passage_starts.iter().skip(1).copied().chain([wanted.len()]);
        let missing = passage_starts.iter().zip(ends).filter(|(start, end)| (**start..*end).any(is_missing)).count();
        let chosen: Vec<usize> = self.chosen.iter().copied().collect();
        let excerpts = chosen.chunk_by(|a, b| a + 1 == *b && self.rows.of_line(self.rows.line(*a)).contains(b));
        let lines = excerpts.filter_map(|rows| self.rows.excerpt(self.listing, rows[0]..=rows[rows.len() - 1]));
        Passages { lines: lines.collect(), shown, total: shown + missing }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Remote;
    use proptest::prelude::*;

    fn at(row: usize) -> Match {
        Match { first: row, last: row }
    }

    fn of_matches(listing: &Listing, patterns: &[Vec<usize>], heading_lines: usize, room: usize) -> Passages {
        let matches = patterns.iter().map(|rows| rows.iter().copied().map(at)).collect();
        Candidates::new(listing, matches, heading_lines, 32_768).within(listing, room)
    }

    fn lines(passages: &Passages) -> Vec<usize> {
        passages.lines.iter().map(|excerpt| excerpt.line).collect()
    }

    #[test]
    fn a_rare_pattern_is_among_the_first_twenty_passages() {
        let listing = Listing::site(&Remote::new(&"x\n".repeat(1_000)));
        let found = of_matches(&listing, &[(1..=100).map(|n| n * 9).collect(), vec![999]], 1, 30_000);
        assert_eq!((found.shown, found.total), (20, 101));
        assert_eq!((lines(&found)[0], lines(&found).last()), (7, Some(&1_000)));
    }

    #[test]
    fn a_long_line_full_of_matches_leaves_room_and_shows_the_rare_one() {
        let listing = Listing::site(&Remote::new(&"x".repeat(600 * 160)));
        let found = of_matches(&listing, &[(1..=600).collect(), vec![590]], 1, 32_768);
        assert_eq!(found.shown, 20);
        assert!(found.total > 100, "{}", found.total);
        assert!(found.lines.iter().any(|e| e.from <= 588 * 160 && e.from + e.length >= 591 * 160), "{:?}", found.lines);
        assert!(found.lines.iter().map(|e| e.length).sum::<usize>() < 16_384);
    }

    #[test]
    fn a_match_in_a_search_brings_the_title_and_address_of_its_result() {
        let mut listing = Listing::default();
        for _ in 0..2 {
            listing.start_part("Result");
            listing.push_site(&Remote::new("title\naddress\n1\n2\n3\n4\n5\n6"));
        }
        let found = of_matches(&listing, &[vec![17]], 3, 8_192);
        assert_eq!(lines(&found), [10, 11, 12, 15, 16, 17, 18]);
        assert_eq!((found.shown, found.total), (1, 1));
        let chosen = of_lines(&listing, &[17..=18, 5..=5], 3, 8_192);
        assert_eq!(lines(&chosen), [1, 2, 3, 5, 10, 11, 12, 17, 18]);
        assert_eq!((chosen.shown, chosen.total), (2, 2));
    }

    #[test]
    fn a_long_line_chosen_whole_leaves_room_for_the_next() {
        let listing = Listing::site(&Remote::new(&format!("{}\nshort\nlast", "x".repeat(50_000))));
        let chosen = of_lines(&listing, &[1..=1, 3..=3], 1, 8_192);
        let [Excerpt { line: 1, from: 0, length: 3_500..=4_096 }, last] = chosen.lines[..] else {
            panic!("{chosen:?}")
        };
        assert_eq!((last.line, chosen.shown, chosen.total), (3, 2, 2));
        let without_room = of_lines(&listing, &[1..=1, 3..=3], 1, 0);
        assert_eq!((without_room.shown, without_room.total), (0, 2));
    }

    proptest! {
        #[test]
        fn passages_keep_to_their_limits_and_say_what_is_missing(
            lengths in prop_oneof![
                prop::collection::vec(0..20usize, 1..400),
                prop::collection::vec(0..300usize, 1..400),
                prop::collection::vec(0..3_000usize, 1..100),
                prop::collection::vec(0..60_000usize, 1..4),
            ],
            patterns in prop::collection::vec(prop::collection::btree_set(1..400usize, 0..60), 1..=8),
            room in 7_000..32_768usize,
        ) {
            let text: String = lengths.iter().map(|length| "x".repeat(*length) + "\n").collect();
            let listing = Listing::site(&Remote::new(&text));
            let rows: Vec<Excerpt> = (1..).zip(&lengths).flat_map(|(line, length)| {
                let step = if *length > 800 { 160 } else { 800 };
                (0..(*length).max(1)).step_by(step).map(move |from| Excerpt { line, from, length: step.min(length - from) })
            }).collect();
            let patterns: Vec<Vec<usize>> =
                patterns.iter().map(|matches| matches.iter().copied().filter(|row| *row <= rows.len()).collect()).collect();
            let found = of_matches(&listing, &patterns, 1, room);

            let end = |excerpt: &Excerpt| excerpt.from + excerpt.length;
            prop_assert!(found.lines.windows(2).all(|pair| (pair[0].line, end(&pair[0])) < (pair[1].line, pair[1].from)));
            let is_shown = |row: &Excerpt| {
                found.lines.iter().any(|shown| shown.line == row.line && shown.from <= row.from && end(row) <= end(shown))
            };
            let shown: BTreeSet<usize> = (1..=rows.len()).filter(|row| is_shown(&rows[row - 1])).collect();
            let bytes = found.lines.iter().map(|excerpt| excerpt.length).sum::<usize>();
            prop_assert_eq!(bytes, shown.iter().map(|row| rows[row - 1].length).sum::<usize>());
            prop_assert!(bytes + 4 * found.lines.len() <= room);
            prop_assert!(found.shown <= 20);
            for matches in &patterns {
                prop_assert!(matches.first().is_none_or(|row| shown.contains(row)), "a pattern's first match is missing");
            }

            let matched: BTreeSet<usize> = patterns.into_iter().flatten().collect();
            let near: BTreeSet<usize> = matched.iter().flat_map(|row| row.saturating_sub(2)..=row + 2).collect();
            let windows: Vec<usize> = near.into_iter().filter(|row| (1..=rows.len()).contains(row)).collect();
            prop_assert!(shown.iter().all(|row| windows.contains(row)));
            prop_assert_eq!(found.total == found.shown, matched.is_subset(&shown));
            if lengths.len() == 1 {
                prop_assert!(rows.len() == 1 || bytes <= 20 * 7 * 160, "a long line fills the reply");
            }
            if rows.len() == lengths.len() {
                let passages: Vec<&[usize]> = windows.chunk_by(|a, b| a + 1 == *b).collect();
                let is_missing = |row: &usize| matched.contains(row) && !shown.contains(row);
                let unfinished = passages.iter().filter(|passage| passage.iter().any(is_missing)).count();
                prop_assert_eq!(found.total - found.shown, unfinished);
            }
            let number_location_and_note_bytes = 160;
            if lengths.iter().sum::<usize>() + number_location_and_note_bytes * rows.len() < room {
                prop_assert!(found.shown == 20 || shown.into_iter().eq(windows), "something is missing although it fits");
            }
        }
    }
}
