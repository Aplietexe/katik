use crate::listing::{Line, Listing};
use std::ops::RangeInclusive;

/// The first matches of eight patterns, whole lines among them, fit in the quarter of a reply that each of four sources
/// gets.
const LONG_LINE_BYTES: usize = 800;
/// Twenty passages, each a row of a long line with two more on both sides, fill half a reply.
pub const ROW_BYTES: usize = 160;

/// The rows of a listing, starting at one. A line is a row, and a long one is several, as if it were wrapped. That keeps
/// matches apart that are far from each other in the same line.
#[derive(Debug)]
pub struct Rows {
    last_of_line: Vec<usize>,
    /// The first byte of each in the text of the listing. It can be in the middle of a character.
    starts: Vec<usize>,
}

/// A line, or only `length` bytes of it from byte `from` on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub line: usize,
    pub from: usize,
    pub length: usize,
}

impl Rows {
    pub fn new(listing: &Listing) -> Self {
        let mut rows = Self { last_of_line: vec![0], starts: Vec::new() };
        for line in (1..=listing.total()).filter_map(|number| listing.bytes_of(number)) {
            rows.starts.extend((line.start..line.end.max(line.start + 1)).step_by(row_bytes(line.len())));
            rows.last_of_line.push(rows.starts.len());
        }
        rows
    }

    pub fn starts(&self) -> &[usize] {
        &self.starts
    }

    pub fn lines(&self) -> impl Iterator<Item = RangeInclusive<usize>> {
        self.last_of_line.windows(2).map(|lasts| lasts[0] + 1..=lasts[1])
    }

    pub fn total(&self) -> usize {
        self.last_of_line.last().copied().unwrap_or_default()
    }

    pub fn of_line(&self, line: usize) -> RangeInclusive<usize> {
        self.last_of_line[line - 1] + 1..=self.last_of_line[line]
    }

    pub fn line(&self, row: usize) -> usize {
        self.last_of_line.partition_point(|last| *last < row)
    }

    /// What rows of the same line show of it.
    pub fn excerpt(&self, listing: &Listing, rows: RangeInclusive<usize>) -> Option<Excerpt> {
        let line = self.line(*rows.start());
        let (Line::Site(text) | Line::Katik(text)) = listing.line(line)?;
        let first = *self.of_line(line).start();
        let start_of = |row: usize| text.ceil_char_boundary((row - first).saturating_mul(row_bytes(text.len())));
        let from = start_of(*rows.start());
        Some(Excerpt { line, from, length: start_of(rows.end() + 1) - from })
    }
}

/// How many bytes further on in a line of this length the next row starts.
fn row_bytes(line_bytes: usize) -> usize {
    if line_bytes > LONG_LINE_BYTES { ROW_BYTES } else { usize::MAX }
}
