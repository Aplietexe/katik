//! The listing and the patterns are folded alike, and then compared byte by byte. Folding turns every run of blanks and
//! line breaks into one space, and unifies case and the kinds of quotes and dashes.
//!
//! A pattern is plain text, while a listing can be Markdown. Then it's also folded as its reader sees it, without the
//! marks of links, emphasis and quotes. The address of a link moves behind the text, so that a phrase can span a link and
//! the address can still be found. Code stays as written. Only if a pattern is nowhere do both sides lose all their marks.

use crate::{
    listing::{Listing, Marks},
    rows::Rows,
};
use memchr::memmem::{self, Finder};
use pulldown_cmark::{Event, Options, Parser, TagEnd};
use std::{collections::BTreeMap, sync::LazyLock};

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
    /// As a reader sees Markdown.
    Read,
    /// Without marks in code either.
    WithoutMarks,
}

/// What reading can drop. A pattern without it is in the text as read whenever it's in the text as written.
const MARKS: [char; 13] = ['\\', '[', ']', '(', ')', '!', '<', '>', '*', '_', '`', '~', '&'];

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
            let ways: &[Way] = match pattern.contains(MARKS) {
                _ if listing.marks() == Marks::Text => &[Way::AsWritten],
                true => &[Way::AsWritten, Way::Read],
                false => &[Way::Read],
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
    folder.piece(text, 0);
    folder.folded.text_then_addresses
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
        let mut folder = Folder { way, marks: listing.marks(), row_starts: rows.starts(), ..Folder::default() };
        let blank_at_edges = ' ';
        folder.folded.text_then_addresses.push(blank_at_edges);
        for (start, text) in listing.site_parts() {
            folder.document(text, start);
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

/// Whether it stands among the words of a block, and isn't a block itself.
fn is_inline(event: &Event<'_>) -> bool {
    use TagEnd::{Emphasis, Image, Link, Strikethrough, Strong};
    let tag = match event {
        Event::Start(tag) => tag.to_end(),
        Event::End(tag) => *tag,
        event => return *event != Event::Rule,
    };
    matches!(tag, Link | Image | Emphasis | Strong | Strikethrough)
}

#[derive(Default)]
struct Folder<'a> {
    way: Way,
    marks: Marks,
    /// The first byte of each row of a listing. A pattern has no rows.
    row_starts: &'a [usize],
    row: usize,
    folded: Folded,
    blank_due: bool,
    last_is_unspaced: bool,
    /// With the byte where each starts.
    addresses: Vec<(usize, &'a str)>,
}

impl<'a> Folder<'a> {
    /// Folds a text that starts at this byte of the listing.
    fn document(&mut self, text: &'a str, start: usize) {
        if self.way == Way::AsWritten || self.marks == Marks::Text {
            self.piece(text, start);
        } else {
            self.markdown(text, start);
        }
        self.blank_due = true;
    }

    fn markdown(&mut self, text: &'a str, start: usize) {
        let (mut done, mut follows_words) = (0, false);
        let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
        for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
            let is_among_words = is_inline(&event);
            // Between words there are only marks, such as the `[` of a link.
            if done < range.start && !(follows_words && is_among_words) {
                self.between_blocks(&text[done..range.start], start + done);
            }
            follows_words = is_among_words;
            done = done.max(range.start);
            // A list can end a byte before its last item does.
            let end = done.max(range.end);
            let source = &text[done..end];
            match event {
                Event::Start(_) => continue,
                _ if !is_among_words => continue,
                // Such as `](https://example.org/)` or `][label]`.
                Event::End(_) => {
                    let address = source.get(2..source.len().saturating_sub(1));
                    self.addresses.extend(address.map(|address| (start + done + 2, address)));
                }
                Event::Text(words) => self.piece(&words, start + done),
                Event::Code(code) => {
                    let backticks = source.len() - source.trim_start_matches('`').len();
                    self.piece(&code, start + done + backticks);
                }
                Event::SoftBreak | Event::HardBreak => self.blank_due = true,
                Event::InlineHtml(tag) if &*tag == "<br>" => self.blank_due = true,
                // A `<T>` can be part of a name.
                Event::InlineHtml(tag)
                    if self.marks == Marks::Markdown && !tag[1..].starts_with(char::is_uppercase) =>
                {
                    self.blank_due |= tag.starts_with("<br");
                    self.addresses.push((start + done, source));
                }
                _ => self.piece(source, start + done),
            }
            done = end;
        }
        self.between_blocks(&text[done..], start + done);
    }

    /// These marks can matter, such as the number of an item. Only the `>` of quotes drop out. A backslash belongs to the
    /// character after it.
    fn between_blocks(&mut self, marks: &str, mut start: usize) {
        for part in marks.trim_end_matches('\\').split('>') {
            self.piece(part, start);
            start += part.len() + 1;
        }
    }

    fn piece(&mut self, text: &str, start: usize) {
        for (offset, character) in text.char_indices() {
            if self.row_starts.get(self.row).is_some_and(|next| *next <= start + offset) {
                self.row += self.row_starts[self.row..].partition_point(|next| *next <= start + offset);
                self.go_on_in(self.row);
            }
            if self.way != Way::WithoutMarks || !matches!(character, '*' | '_' | '`' | '\\') {
                self.character(character);
            }
        }
    }

    fn go_on_in(&mut self, row: usize) {
        let place = Place { folded_at: self.folded.text_then_addresses.len(), row };
        match self.folded.places.last_mut() {
            Some(last) if last.row == row => {}
            Some(last) if last.folded_at == place.folded_at => last.row = row,
            _ => self.folded.places.push(place),
        }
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
        self.row = 0;
        for (start, address) in std::mem::take(&mut self.addresses) {
            self.folded.text_then_addresses.push(ADDRESS_SEPARATOR);
            self.blank_due = false;
            self.last_is_unspaced = true;
            self.piece(address, start);
        }
        self.folded
    }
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
            ("[river survey](https://example.org/survey_(2026)", (2, 2)),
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
    fn phrases_run_through_every_kind_of_link() {
        let readme = "Under the [MIT\nlicense](LICENSE-MIT), see [the *guide*][docs],\n\
            > [docs], [news][] or <b>our Q&amp;A</b>[](#top).\n\n[docs]: guide.md\n[news]: /news";
        for (pattern, expected) in [
            ("under the mit license, see the guide, docs, news or our Q&A.", (1, 3)),
            ("license-mit", (2, 2)),
            ("#top", (3, 3)),
            ("guide.md", (5, 5)),
        ] {
            assert_eq!(lines(readme, pattern), [expected], "{pattern}");
        }
    }

    #[test]
    fn marks_count_if_the_text_has_them() {
        let code = "`def __init__(self)`: init()\nself.a[0](x) = a0\n**init** \\_\\_init\\_\\_";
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
        let page = "**x2** and `x**2`, `f_ x` or `a|b`\n\n| `a\\|c` | ``a`d`` |\n|--|--|\n\
                    - > ```python\n  > [x**2 for x in y]\n  > >>> (x*2)[0](a.b)\n  > ```\n\
                    **x2**, `quotes' and *old* `ones'\n\
                    1.\t```\n\tx**2\n\t````\nan *old* backtick (`` ` ``), as in `` `x*2` ``";
        for (pattern, expected) in [
            ("x2", vec![(1, 1), (9, 9)]),
            ("**x2**", vec![(1, 1), (9, 9)]),
            ("x**2", vec![(1, 1), (6, 6), (11, 11)]),
            ("a|b", vec![(1, 1)]),
            ("a|c | a`d", vec![(3, 3)]),
            ("for x in y] >>> (x*2)[0](a.b)", vec![(6, 7)]),
            ("x*2 [0]", vec![]),
            ("quotes' and old `ones'", vec![(9, 9)]),
            ("an old backtick (`), as in `x*2`", vec![(13, 13)]),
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
             a Vec<u8> of `a\\|b`\n\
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
            ("NOCURL", (1, true)),
            ("a0", (0, false)),
            ("[1]", (0, false)),
            ("the <br> element", (1, false)),
            ("the __init__ method", (1, false)),
            ("sign on", (1, false)),
            ("sign off", (1, false)),
            ("by __name__", (1, true)),
            ("**python**", (1, true)),
            ("a\\[0\\]", (1, true)),
            ("a|b", (1, true)),
            ("Vec<i8>", (0, false)),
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
            ("a `Vec<u8>`", (1, true)),
            ("--force", (0, false)),
        ] {
            assert_eq!(count(&source, pattern), expected, "in a file that isn't Markdown: {pattern}");
        }
    }

    #[test]
    fn a_page_shows_tags_and_markdown_hides_them() {
        let page = Listing::page(&Remote::new("[Merge](a.md)<branch> or<br>none"));
        let markdown = Listing::markdown(&Remote::new("[Merge](a.md)<branch> or<br />none"));
        for (listing, pattern) in [(page, "merge<branch> or none"), (markdown, "merge or none")] {
            let found = Matches::new(&listing, &[pattern.to_owned()]);
            assert_eq!(found.counts().next(), Some(Count { matches: 1, without_marks: false }), "{pattern}");
        }
    }

    #[test]
    fn odd_lists_are_searched_too() {
        let table_of_numbers = "0.      ".repeat(10_000) + "last";
        let ends_a_byte_early = "- Shots\n\t* <img src=\"a.png\">\n\t- last";
        for text in [table_of_numbers.as_str(), ends_a_byte_early] {
            assert_eq!(lines(text, "last").len(), 1);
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
                let ways: Vec<_> = WORDS[*word].1.iter().filter(|way| !way.contains(MARKS)).collect();
                (*word, *ways[(choice + written.len()) % ways.len()], if blank.contains(MARKS) { " " } else { *blank })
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
