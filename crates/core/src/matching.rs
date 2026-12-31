//! The listing and the patterns are folded alike, and then compared byte by byte. Folding turns every run of blanks and
//! line breaks into one space, and unifies case and the kinds of quotes and dashes.
//!
//! A pattern is plain text, while a listing can be Markdown. Then it's also folded without its Markdown. The address of a
//! link moves behind the text, so that a phrase can span a link and the address can still be found. Marks such as `*` can
//! be emphasis or a part of a name, which makes it two more ways to fold a listing. Both leave the code in it as written.
//! Only if a pattern is nowhere do both sides lose all their marks.

use crate::{
    listing::{Line, Listing},
    rows::{Rows, row_bytes},
};
use memchr::memmem::{self, Finder};
use std::{
    collections::{BTreeMap, HashSet},
    sync::LazyLock,
};

/// The rows where a pattern matches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub first: usize,
    pub last: usize,
}

/// How much folding drops. Each way includes the ones before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Way {
    #[default]
    AsWritten,
    /// Without links, escapes, the `>` of quotes, the `<br>` in tables, and the backticks around code.
    WithoutLinks,
    /// Without emphasis.
    WithoutEmphasis,
    /// Without the same marks in code.
    WithoutMarks,
}

/// Everything that folding can drop. A pattern without it is in the text without emphasis whenever it's in the others.
const MARKDOWN: [char; 12] = ['\\', '[', ']', '(', ')', '!', '<', '>', '*', '_', '`', '~'];

#[derive(Debug)]
pub struct Matches {
    /// The listing, folded in each way that a pattern needs.
    texts: BTreeMap<Way, Folded>,
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    way: Way,
    folded: String,
    count: Count,
}

/// How often a pattern matches without overlap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    pub matches: usize,
    /// The pattern itself is nowhere, but its words are.
    pub without_marks: bool,
}

impl Matches {
    pub fn new(listing: &Listing, patterns: &[String]) -> Self {
        let rows = Rows::new(listing);
        let mut texts = BTreeMap::new();
        let mut most = |folded: &str, ways: &[Way]| {
            let counted = ways.iter().map(|way| {
                let text = texts.entry(*way).or_insert_with(|| Folded::listing(listing, &rows, *way));
                (*way, text.count(folded))
            });
            counted.max_by_key(|(_, matches)| *matches).unwrap_or_default()
        };
        let find = |pattern: &String| {
            let as_written = with_outer_blanks(pattern, &fold(pattern, Way::AsWritten));
            let ways: &[Way] = match pattern.contains(MARKDOWN) {
                _ if !listing.is_markdown() => &[Way::AsWritten],
                true => &[Way::AsWritten, Way::WithoutLinks, Way::WithoutEmphasis],
                false => &[Way::WithoutEmphasis],
            };
            let (way, matches) = most(&as_written, ways);
            if matches > 0 || !pattern.contains(char::is_alphanumeric) {
                return Pattern { way, folded: as_written, count: Count { matches, without_marks: false } };
            }
            let folded = with_outer_blanks(pattern, &essence(pattern));
            let (way, matches) = most(&folded, &[Way::WithoutMarks]);
            Pattern { way, folded, count: Count { matches, without_marks: matches > 0 } }
        };
        let patterns = patterns.iter().map(find).collect();
        Self { texts, patterns }
    }

    pub fn counts(&self) -> impl Iterator<Item = Count> {
        self.patterns.iter().map(|pattern| pattern.count)
    }

    /// The matches of each pattern in order. Those in addresses of links come last. For words without their marks, one
    /// is enough. Half the sentences of a page can hold the "or" of `__or__`.
    pub fn by_pattern(&self) -> Vec<impl Iterator<Item = Match> + Clone> {
        let patterns = self.patterns.iter().map(|Pattern { way, folded, count }| {
            let matches = self.texts.get(way).map(|text| text.matches(folded));
            matches.into_iter().flatten().take(if count.without_marks { 1 } else { count.matches })
        });
        patterns.collect()
    }
}

/// The text without everything that matching ignores. Two texts with the same essence say the same.
pub fn essence(text: &str) -> String {
    fold(text, Way::WithoutMarks)
}

/// A folded pattern with the blanks around it that count.
fn with_outer_blanks(pattern: &str, folded: &str) -> String {
    let blank_that_counts = |outside: Option<char>, inside: Option<char>| {
        let ends_a_word = outside.is_some_and(char::is_whitespace) && inside.is_some_and(|c| !is_unspaced(c));
        if ends_a_word { " " } else { "" }
    };
    let before = blank_that_counts(pattern.chars().next(), folded.chars().next());
    let after = blank_that_counts(pattern.chars().next_back(), folded.chars().next_back());
    [before, folded, after].concat()
}

fn fold(text: &str, way: Way) -> String {
    let mut folder = Folder { way, ..Folder::default() };
    for line in text.lines() {
        folder.line(line, 1);
    }
    let folded = folder.finish().text_then_addresses;
    let mut text_then_addresses = folded.split(ADDRESS_SEPARATOR);
    text_then_addresses.find(|part| !part.is_empty()).unwrap_or_default().to_owned()
}

#[derive(Debug, Default)]
struct Folded {
    text_then_addresses: String,
    places: Vec<Place>,
}

const ADDRESS_SEPARATOR: char = '\n';

/// Where the folded text goes on with another row.
#[derive(Clone, Copy, Debug)]
struct Place {
    folded_at: usize,
    row: usize,
}

impl Folded {
    fn listing(listing: &Listing, rows: &Rows, way: Way) -> Self {
        let mut folder = Folder { way, ..Folder::default() };
        let blank_at_edges = ' ';
        folder.folded.text_then_addresses.push(blank_at_edges);
        for number in 1..=listing.total() {
            match listing.line(number) {
                Some(Line::Site(line)) => folder.line(line, *rows.of_line(number).start()),
                // No code goes on from one search result to the next.
                Some(Line::Katik(_)) | None => folder.sample = None,
            }
        }
        folder.folded.text_then_addresses.push(blank_at_edges);
        folder.finish()
    }

    fn count(&self, pattern: &str) -> usize {
        if pattern.is_empty() { 0 } else { memmem::find_iter(self.text_then_addresses.as_bytes(), pattern).count() }
    }

    fn matches(&self, pattern: &str) -> impl Iterator<Item = Match> + Clone {
        let length = pattern.len();
        let last_nonblank_from_end = 1 + usize::from(pattern.ends_with(' '));
        let finder = (length > 0).then(|| Finder::new(pattern).into_owned());
        let (mut from, mut nearest_place) = (0, 0);
        std::iter::from_fn(move || {
            let start = from + finder.as_ref()?.find(&self.text_then_addresses.as_bytes()[from..])?;
            from = start + length;
            let first = self.row_after(&mut nearest_place, start);
            let last = self.row_after(&mut nearest_place, from - last_nonblank_from_end);
            Some(Match { first, last })
        })
    }

    fn row_after(&self, earlier_place: &mut usize, folded_at: usize) -> usize {
        while self.places.get(*earlier_place + 1).is_some_and(|next| next.folded_at <= folded_at) {
            *earlier_place += 1;
        }
        self.places[*earlier_place].row
    }
}

/// Drops the case. The way through upper case makes `ß` equal to `SS` and both small sigmas one.
fn caseless(character: char) -> impl Iterator<Item = char> {
    character.to_lowercase().flat_map(char::to_uppercase).flat_map(char::to_lowercase)
}

pub const FIRST_UNSPACED: char = '\u{2e80}';

/// Chinese and Japanese put no blanks between words.
fn is_unspaced(character: char) -> bool {
    matches!(
        character,
        FIRST_UNSPACED..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}'
    )
}

pub fn is_invisible(character: char) -> bool {
    const SOFT_HYPHEN: char = '\u{ad}';
    const ZERO_WIDTH_SPACE: char = '\u{200b}';
    const WORD_JOINER: char = '\u{2060}';
    const BYTE_ORDER_MARK: char = '\u{feff}';
    matches!(character, SOFT_HYPHEN | ZERO_WIDTH_SPACE | WORD_JOINER | BYTE_ORDER_MARK)
}

static SINGLE_CASELESS: LazyLock<Vec<Option<char>>> = LazyLock::new(|| {
    let single = |character| {
        let mut caseless = caseless(character);
        caseless.next().filter(|_| caseless.next().is_none())
    };
    (0..u32::from(FIRST_UNSPACED)).map(|code| char::from_u32(code).and_then(single)).collect()
});

#[derive(Default)]
struct Folder<'a> {
    way: Way,
    sample: Option<Sample<'a>>,
    folded: Folded,
    blank_due: bool,
    last_is_unspaced: bool,
    addresses: String,
    address_origins: Vec<AddressOrigin>,
}

/// Lines of code between two fences.
#[derive(Clone, Copy)]
struct Sample<'a> {
    fence: &'a str,
    /// The number of quotes around it. Each puts a `>` before every line.
    quotes: usize,
}

impl<'a> Sample<'a> {
    fn starting(line: &'a str) -> Option<Self> {
        let is_before_fence =
            |c: char| matches!(c, ' ' | '\t' | '>' | '-' | '*' | '+' | '.' | ')') || c.is_ascii_digit();
        let fence_and_language = line.trim_start_matches(is_before_fence);
        let language = fence_and_language.trim_start_matches('`');
        let before = &line[..line.len() - fence_and_language.len()];
        let fence = &fence_and_language[..fence_and_language.len() - language.len()];
        let is_fence = fence.len() >= 3 && !language.contains('`');
        is_fence.then(|| Self { fence, quotes: before.matches('>').count() })
    }

    fn ends_at(&self, line: &str) -> bool {
        let fence = line.trim_matches(['>', ' ', '\t']);
        fence.starts_with(self.fence) && fence.trim_start_matches('`').is_empty()
    }
}

struct AddressOrigin {
    first_row: usize,
    row_bytes: usize,
    line_byte: usize,
}

impl<'a> Folder<'a> {
    fn line(&mut self, line: &'a str, first_row: usize) {
        let (way, mut at) = self.start(line);
        let is_table = way != Way::AsWritten && line.trim_end().ends_with('|');
        let link_openings = if way == Way::AsWritten { HashSet::new() } else { link_openings(line) };
        let row_bytes = row_bytes(line);
        let mut next_row_at = 0;
        let mut backticks_after_code = 0..0;
        while let Some(&byte) = line.as_bytes().get(at) {
            if at >= next_row_at {
                let rows_before = at / row_bytes;
                self.go_on_in(first_row + rows_before);
                next_row_at = (rows_before + 1).saturating_mul(row_bytes);
            }
            let next = line.as_bytes().get(at + 1).copied().unwrap_or(b' ');
            let way = if at < backticks_after_code.start { Way::AsWritten } else { way };
            let is_markdown = way != Way::AsWritten;
            let drops_emphasis = way >= Way::WithoutEmphasis;
            match byte {
                _ if backticks_after_code.contains(&at) => at = backticks_after_code.end,
                b'`' if is_markdown => {
                    let (backticks, code) = code_span(&line[at..]);
                    at += backticks;
                    if let Some(length) = code.filter(|_| self.way != Way::WithoutMarks) {
                        backticks_after_code = at + length..at + length + backticks;
                    }
                }
                b'\\' if is_markdown && next.is_ascii_punctuation() || is_table && next == b'|' => {
                    self.push(char::from(next), false);
                    at += 2;
                }
                b'*' if drops_emphasis => at += 1,
                b'_' if drops_emphasis && !self.is_in_a_name(&line[at + 1..]) => at += 1,
                b'~' if drops_emphasis && next == b'~' => at += 2,
                b'<' if is_markdown && is_table && line[at..].starts_with("<br>") => {
                    self.blank_due = true;
                    at += 4;
                }
                b'!' if is_markdown && link_openings.contains(&(at + 1)) => at += 1,
                b'[' if is_markdown && link_openings.contains(&at) => at += 1,
                b']' if is_markdown
                    && next == b'('
                    && let Some(length) = link_destination(&line[at + 2..]) =>
                {
                    at += 2;
                    self.address_origins.push(AddressOrigin { first_row, row_bytes, line_byte: at });
                    self.addresses.push_str(&line[at..at + length]);
                    self.addresses.push('\n');
                    at += length + 1;
                }
                _ => {
                    let character = line[at..].chars().next().unwrap_or_default();
                    self.character(character);
                    at += character.len_utf8();
                }
            }
        }
        self.blank_due = true;
    }

    /// How to fold the line, and where its text starts. In a code sample only the marks of the quotes around it go.
    fn start(&mut self, line: &'a str) -> (Way, usize) {
        let is_first = self.folded.text_then_addresses.is_empty();
        let (way, quotes) = match self.sample {
            _ if self.way == Way::AsWritten => (Way::AsWritten, 0),
            Some(sample) if !sample.ends_at(line) => (Way::AsWritten, sample.quotes),
            sample => {
                let can_start = sample.is_none() && self.way != Way::WithoutMarks;
                self.sample = if can_start { Sample::starting(line) } else { None };
                // A pattern can start with `>=`.
                (self.way, if is_first { 0 } else { usize::MAX })
            }
        };
        let marks = line.bytes().enumerate().take_while(|(_, byte)| matches!(byte, b'>' | b' '));
        let last = marks.filter(|(_, byte)| *byte == b'>').take(quotes).last();
        (way, last.map_or(0, |(at, _)| at + 1))
    }

    fn go_on_in(&mut self, row: usize) {
        let place = Place { folded_at: self.folded.text_then_addresses.len(), row };
        match self.folded.places.last_mut() {
            Some(last) if last.row == row => {}
            Some(last) if last.folded_at == place.folded_at => last.row = row,
            _ => self.folded.places.push(place),
        }
    }

    /// Is the `_` before this rest of a line between letters? It's no mark there.
    fn is_in_a_name(&self, rest: &str) -> bool {
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        !self.blank_due
            && self.folded.text_then_addresses.ends_with(is_part)
            && rest.trim_start_matches('_').starts_with(char::is_alphanumeric)
    }

    fn character(&mut self, character: char) {
        match character {
            _ if character.is_whitespace() => self.blank_due = true,
            '\0'..='\x7f' => self.push(character.to_ascii_lowercase(), false),
            '\u{2018}'..='\u{201b}' | '\u{2032}' | '\u{b4}' | '\u{2039}' | '\u{203a}' => self.push('\'', false),
            '\u{201c}'..='\u{201f}' | '\u{2033}' | '\u{ab}' | '\u{bb}' => self.push('"', false),
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe58}' | '\u{fe63}' | '\u{ff0d}' => self.push('-', false),
            _ if is_invisible(character) => {}
            _ if is_unspaced(character) => self.push(character, true),
            _ => match SINGLE_CASELESS.get(u32::from(character) as usize) {
                Some(Some(caseless)) => self.push(*caseless, false),
                _ => caseless(character).for_each(|c| self.push(c, false)),
            },
        }
    }

    fn push(&mut self, character: char, unspaced: bool) {
        let folded = &mut self.folded.text_then_addresses;
        if self.blank_due && folded.ends_with(|last| last != ' ') && !self.last_is_unspaced && !unspaced {
            folded.push(' ');
        }
        self.blank_due = false;
        self.last_is_unspaced = unspaced;
        folded.push(character);
    }

    fn finish(mut self) -> Folded {
        let (addresses, origins) = (std::mem::take(&mut self.addresses), std::mem::take(&mut self.address_origins));
        for (address, AddressOrigin { first_row, row_bytes, line_byte }) in addresses.lines().zip(origins) {
            self.folded.text_then_addresses.push(ADDRESS_SEPARATOR);
            self.blank_due = false;
            self.last_is_unspaced = true;
            for (at, character) in address.char_indices() {
                self.go_on_in(first_row + (line_byte + at) / row_bytes);
                self.character(character);
            }
        }
        self.folded
    }
}

/// The length of the backticks at the start of a text, and of the code between them and the next ones. A blank on both
/// sides of the code belongs to the backticks, as in "`` `a` ``".
fn code_span(text: &str) -> (usize, Option<usize>) {
    let after = text.trim_start_matches('`');
    let backticks = &text[..text.len() - after.len()];
    let inside = after.split_once(backticks).map_or("", |(inside, _)| inside);
    let code = inside.strip_prefix(' ').and_then(|inside| inside.strip_suffix(' ')).unwrap_or(inside);
    // In "`this' or `that'" they're quotes.
    let is_code = !code.is_empty() && code.trim() == code;
    let blanks = if is_code { (inside.len() - code.len()) / 2 } else { 0 };
    (backticks.len() + blanks, is_code.then_some(code.len()))
}

fn link_openings(line: &str) -> HashSet<usize> {
    let (mut open, mut openings) = (Vec::new(), HashSet::new());
    let mut bytes = line.bytes().enumerate();
    while let Some((at, byte)) = bytes.next() {
        match byte {
            b'\\' => drop(bytes.next()),
            b'[' => open.push(at),
            b']' => {
                let after = line[at + 1..].strip_prefix('(');
                openings.extend(open.pop().filter(|_| after.and_then(link_destination).is_some()));
            }
            _ => {}
        }
    }
    openings
}

/// The length of an address, perhaps with a title, up to the closing parenthesis.
fn link_destination(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let starts_another_link = |at: usize| at > 0 && bytes[at - 1] == b']';
    let (mut depth, mut is_title) = (0, false);
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            b'(' if starts_another_link(at) => return None,
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b')' => return text[..at].contains([':', '/', '#', '.']).then_some(at),
            // Only a title in quotes can follow the address.
            b' ' if !is_title && !matches!(bytes.get(at + 1), Some(b'"' | b'\'')) => return None,
            b' ' => is_title = true,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{listing::Remote, rows::Excerpt};
    use proptest::{prelude::*, sample::select};

    fn lines(text: &str, pattern: &str) -> Vec<(usize, usize)> {
        let found = Matches::new(&Listing::markdown(&Remote::new(text)), &[pattern.to_owned()]);
        let lines: Vec<_> = found.by_pattern().remove(0).map(|m| (m.first, m.last)).collect();
        assert_eq!(found.counts().next().map(|count| count.matches), Some(lines.len()));
        lines
    }

    #[test]
    fn phrases_are_found_however_they_are_written() {
        let page = "# The **R**iver\n\
            See the [river survey](https://example.org/Survey_(2026) \"Title\") for\n\
            > details. It\u{2019}s 10\u{2013}12\u{a0}km,\n\
            > up to `1_000` m\\*. Caf\u{e9} STRASSE \u{130}stanbul.\n\
            **\u{6c34}**\u{4f4d}\u{306f}\n\u{9ad8}\u{3044} example.org/survey";
        for (pattern, expected) in [
            ("the river see the", (1, 2)),
            ("see the river survey for details", (2, 3)),
            ("[river survey](https://example.org/)", (2, 2)),
            ("survey](https://example.org/", (2, 2)),
            ("https://example.org/survey_(2026)", (2, 2)),
            ("\"title\"", (2, 2)),
            ("it's 10-12 KM, up to", (3, 4)),
            ("1_000 m*. caf\u{e9}", (4, 4)),
            ("stra\u{df}e i\u{307}stanbul", (4, 4)),
            ("\u{6c34}\u{4f4d}\u{306f}\u{9ad8}\u{3044}", (5, 6)),
            ("\u{9ad8}\u{3044}example", (6, 6)),
        ] {
            assert_eq!(lines(page, pattern), [expected], "{pattern}");
        }
        assert_eq!(lines(page, "cafe"), [], "accents count");
        assert_eq!(lines(page, "example.org/survey"), [(6, 6), (2, 2)], "addresses come last");
        assert_eq!(lines("Part 1\nPart 12. 3 parts", "part 1 "), [(1, 1)], "a blank at the end counts");
        assert_eq!(lines("a part\npart apart", " part"), [(1, 1), (2, 2)], "and one at the start");
        assert_eq!(lines("part\n\nsmall part", " part "), [(1, 1), (3, 3)]);
    }

    #[test]
    fn marks_count_if_the_text_has_them() {
        let code = "def __init__(self): init()\nself.a[0](x) = a0\n**init** \\_\\_init\\_\\_";
        assert_eq!(lines(code, "__init__"), [(1, 1), (3, 3)]);
        assert_eq!(lines(code, "init").len(), 4);
        assert_eq!(lines(code, "a[0](x)"), [(2, 2)]);
        assert_eq!(lines(code, "_init_()"), [(1, 1)], "emphasis in the pattern");

        let request = "Accept: */*\nAccept: text/* \\*\nhttps://example.org/a/b and `a/b`\n\
                       a = [[10], []]; ~~b~~\nsee [the_a [0]](https://example.org/) and ![1]\n\
                       -all, --all, 5 -- 6";
        for (pattern, expected) in [
            ("*/*", vec![(1, 1)]),
            ("*", vec![(1, 1), (1, 1), (2, 2), (2, 2)]),
            ("`a/b`", vec![(3, 3)]),
            ("[]", vec![(4, 4)]),
            ("[0]", vec![(5, 5)]),
            ("![", vec![(5, 5)]),
            ("~~", vec![(4, 4), (4, 4)]),
            ("see the_a", vec![(5, 5)]),
            ("**accept**: *text*", vec![(2, 2)]),
            ("-all", vec![(6, 6), (6, 6)]),
            ("--all", vec![(6, 6)]),
            ("5 \u{2014} 6", vec![]),
            ("**", vec![]),
            ("`/`", vec![]),
        ] {
            assert_eq!(lines(request, pattern), expected, "{pattern}");
        }

        let parser = "if this == \"[\":\n    find(r\"\\[a\\]\")\nset[a].b(c)";
        assert_eq!(lines(parser, "\\["), [(2, 2)]);
        assert_eq!(lines(parser, "\\"), [(2, 2), (2, 2)]);
        assert_eq!(lines(parser, "\\."), []);
        assert_eq!(lines(parser, "set\\[a\\]\\.b"), [(3, 3)], "escapes that only a regular expression needs");
    }

    #[test]
    fn every_mark_in_code_counts() {
        let page = "**x2** and `x**2`, `f_ x` or `a|b`\n| `a\\|c` | ``a`d`` |\n- > ```python\n  > [x**2 for x in y]\n\
                    \u{20} > >>> (x*2)[0](a.b)\n  > ```\n**x2**, `quotes' and *old* `ones'\n\
                    1.\t```\n\tx**2\n\t````\nan *old* backtick (`` ` ``), as in `` `x*2` ``";
        for (pattern, expected) in [
            ("x2", vec![(1, 1), (7, 7)]),
            ("**x2**", vec![(1, 1), (7, 7)]),
            ("x**2", vec![(1, 1), (4, 4), (9, 9)]),
            ("a|b", vec![(1, 1)]),
            ("a|c | a`d", vec![(2, 2)]),
            ("for x in y] >>> (x*2)[0](a.b)", vec![(4, 5)]),
            ("x*2 [0]", vec![]),
            ("quotes' and old `ones'", vec![(7, 7)]),
            ("an old backtick (`), as in `x*2`", vec![(11, 11)]),
        ] {
            assert_eq!(lines(page, pattern), expected, "{pattern}");
        }
        let near = Matches::new(&Listing::markdown(&Remote::new(page)), &["[x*2 for".into(), "f x".into()]);
        assert_eq!(near.counts().collect::<Vec<_>>(), [Count { matches: 1, without_marks: true }; 2]);
    }

    #[test]
    fn a_pattern_is_plain_text() {
        let text = Remote::new(
            "python=3.9 in NO_CURL or a[0], brute-force\nthe `<br>` element of the `__init__` method\n\
             - | sign<br>on | `>=4` |\n> to sign\n> off by name",
        );
        let count = |listing: &Listing, pattern: &str| {
            let count = Matches::new(listing, &[pattern.to_owned()]).counts().next().expect("a count");
            (count.matches, count.without_marks)
        };
        let page = Listing::markdown(&text);
        for (pattern, expected) in [
            (">=3.9", (0, false)),
            (">=4", (1, false)),
            ("NOCURL", (0, false)),
            ("a0", (0, false)),
            ("[1]", (0, false)),
            ("the <br> element", (1, false)),
            ("the __init__ method", (1, false)),
            ("sign on", (1, false)),
            ("sign off", (1, false)),
            ("by __name__", (1, true)),
            ("**python**", (1, true)),
            ("a\\[0\\]", (1, true)),
            ("--force", (0, false)),
        ] {
            assert_eq!(count(&page, pattern), expected, "{pattern}");
        }
        let twice = Matches::new(&page, &["__on__".into()]);
        assert_eq!(twice.counts().next(), Some(Count { matches: 2, without_marks: true }));
        assert_eq!(twice.by_pattern().remove(0).count(), 1, "one place is enough");
        let source = Listing::site(&text);
        for (pattern, expected) in [
            ("`>=4` | > to", (1, false)),
            ("the __init__ method", (1, true)),
            ("a\\[0\\]", (1, true)),
            ("sign off", (1, true)),
            ("--force", (0, false)),
        ] {
            assert_eq!(count(&source, pattern), expected, "in a file that isn't Markdown: {pattern}");
        }
    }

    #[test]
    fn katik_lines_are_no_text_and_split_no_phrase() {
        let mut listing = Listing::default();
        for page in ["first half", "second half"] {
            listing.start_part("Page");
            listing.push_site(&Remote::new(page));
        }
        let found = Matches::new(&listing, &["half second".into(), "page".into()]);
        assert_eq!(found.counts().map(|count| count.matches).collect::<Vec<_>>(), [1, 0]);
        assert_eq!(found.by_pattern().remove(0).next(), Some(Match { first: 2, last: 4 }));
    }

    #[test]
    fn a_match_in_a_long_line_is_in_the_rows_that_show_it() {
        let filler = |length| "\u{e9}*".repeat(length);
        for length in 280..340 {
            let (before, after) = (filler(length), filler(3_000));
            let text = format!("x\n{before} needle {after} [link](https://example.org/{after}NEEDLE)");
            let listing = Listing::markdown(&Remote::new(&text));
            let line = text.lines().nth(1).expect("the long line");
            let shown = |m: Match| {
                let Excerpt { from, length, .. } = Rows::new(&listing).excerpt(&listing, m.first..=m.last)?;
                (length <= 330).then_some(&line[from..from + length])
            };
            let found = Matches::new(&listing, &["needle".into()]);
            let places: Vec<_> = found.by_pattern().remove(0).map(|m| shown(m).unwrap_or_default()).collect();
            let as_written = [places[0].contains("needle"), places[1].contains("NEEDLE")];
            assert_eq!((places.len(), as_written), (2, [true, true]), "{length}: {places:?}");
        }
    }

    const WORDS: [(&str, &[&str]); 8] = [
        ("ab", &["ab", "AB", "*a*b", "`ab`", "a\u{ad}b", "[ab](https://e.org/ab/ba)", "[A**B**](<https://e.org/x>)"]),
        ("ba", &["ba", "**Ba**", "~~ba~~", "[![b](/ab.png)a](#ba)"]),
        ("strasse", &["stra\u{df}e", "STRA\u{1e9e}E", "_strasse_"]),
        ("don't", &["don't", "Don\u{2019}t", "don\u{b4}t"]),
        ("\"a", &["\"a", "\u{201c}A", "\u{ab}a", "\\\"a"]),
        ("1-2", &["1-2", "1\u{2013}2", "1\u{2212}2", "1\\-2"]),
        ("\u{3c3}", &["\u{3c3}", "\u{3a3}", "\u{3c2}"]),
        ("\u{6c34}", &["\u{6c34}"]),
    ];
    const ADDRESSES: [(&str, &str); 4] = [
        ("(https://e.org/ab/ba)", "https://e.org/ab/ba"),
        ("(<https://e.org/x>)", "<https://e.org/x>"),
        ("(/ab.png)", "/ab.png"),
        ("(#ba)", "#ba"),
    ];

    fn words() -> impl Strategy<Value = Vec<(usize, &'static str, &'static str)>> {
        let word = (0..WORDS.len()).prop_flat_map(|word| (Just(word), select(WORDS[word].1)));
        let blank = select(vec![" ", "\u{a0}", " \t ", "\n", "\n\n", "\n> ", "\n  >\n  > > "]);
        prop::collection::vec((word, blank).prop_map(|((word, written), blank)| (word, written, blank)), 1..40)
    }

    fn meaning(words: &[(usize, &str, &str)]) -> Vec<Vec<(char, usize)>> {
        let (mut text, mut addresses, mut line, mut after) = (Vec::new(), Vec::new(), 1, false);
        for (word, written, blank) in words {
            let unspaced = WORDS[*word].0 == "\u{6c34}";
            if !text.is_empty() && !after && !unspaced {
                text.push((' ', line));
            }
            after = unspaced;
            text.extend(WORDS[*word].0.chars().map(|c| (c, line)));
            let mut inside: Vec<_> =
                ADDRESSES.iter().filter_map(|(link, address)| Some((written.find(link)?, address))).collect();
            inside.sort();
            addresses.extend(inside.iter().map(|(_, address)| address.chars().map(|c| (c, line)).collect::<Vec<_>>()));
            line += blank.matches('\n').count();
        }
        [vec![text], addresses].concat()
    }

    proptest! {
        #[test]
        fn every_match_is_counted_in_its_place(words in words(), start: prop::sample::Index, length in 1..4usize, other in words(), edges: [bool; 2]) {
            let start = start.index(words.len());
            let mut phrase: Vec<_> = words[start..].iter().take(length).zip(&other).map(|((word, ..), (choice, written, blank))| {
                let ways: Vec<_> = WORDS[*word].1.iter().filter(|way| !way.contains(MARKDOWN)).collect();
                (*word, *ways[(choice + written.len()) % ways.len()], if blank.contains(MARKDOWN) { " " } else { *blank })
            }).collect();
            let edge = |at: usize| if edges[at] { " \n" } else { "" };
            let write = |words: &[(usize, &str, &str)]| -> String { words.iter().flat_map(|(_, w, b)| [*w, *b]).collect() };
            if let Some((_, _, blank)) = phrase.last_mut() {
                *blank = "";
            }
            let mut wanted: Vec<char> = meaning(&phrase)[0].iter().map(|(c, _)| *c).collect();
            let spaced = |c: Option<&char>| c.is_some_and(|c| *c != '\u{6c34}');
            if edges[0] && spaced(wanted.first()) {
                wanted.insert(0, ' ');
            }
            if edges[1] && spaced(wanted.last()) {
                wanted.push(' ');
            }

            let mut expected = Vec::new();
            let mut texts = meaning(&words);
            texts[0].insert(0, (' ', 0));
            texts[0].push((' ', 0));
            for text in texts {
                let mut at = 0;
                while at + wanted.len() <= text.len() {
                    if text[at..].iter().zip(&wanted).all(|((a, _), b)| a == b) {
                        let mut found = text[at..at + wanted.len()].iter().filter(|(c, _)| *c != ' ').map(|(_, line)| *line);
                        let first = found.next().expect("a character");
                        expected.push((first, found.next_back().unwrap_or(first)));
                        at += wanted.len();
                    } else {
                        at += 1;
                    }
                }
            }
            let pattern = format!("{}{}{}", edge(0), write(&phrase), edge(1));
            prop_assert_eq!(lines(&write(&words), &pattern), expected, "{:?} in {:?}", pattern, write(&words));
        }
    }
}
