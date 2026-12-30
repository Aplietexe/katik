//! Finds plain text in a listing while ignoring how it was typed.
//!
//! The listing and the patterns are folded alike, and then compared byte by byte. Folding drops emphasis, escapes and
//! the brackets of links, turns every run of blanks and line breaks into one space, and unifies case, quotes and dashes.
//! The address of a link moves behind the text, so that a phrase can span a link and the address can still be found.

use crate::listing::{Line, Listing};
use memchr::memmem::{self, Finder};
use std::sync::LazyLock;

/// Where a pattern matches: its lines, and the byte of the first line from which to read on to see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Match {
    pub first: usize,
    pub last: usize,
    pub byte: usize,
}

/// Every match of some patterns in one listing.
#[derive(Debug)]
pub struct Matches {
    plain: Folded,
    as_written: Option<Folded>,
    patterns: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    folded: String,
    as_written: bool,
    count: usize,
}

impl Matches {
    pub fn new(listing: &Listing, patterns: &[String]) -> Self {
        let has_marks = |text: &String| pattern(text, true).contains(['_', ']']);
        let plain = Folded::listing(listing, false);
        let as_written = patterns.iter().any(has_marks).then(|| Folded::listing(listing, true));
        let patterns = patterns
            .iter()
            .map(|text| {
                // Names such as `__init__` and `a[0]` would match too much without their marks. These are ignored only if
                // the text has no match as written.
                let exact = as_written.as_ref().filter(|_| has_marks(text)).and_then(|listing| {
                    let folded = pattern(text, true);
                    let count = listing.count(&folded);
                    (count > 0).then_some(Pattern { folded, as_written: true, count })
                });
                exact.unwrap_or_else(|| {
                    let folded = pattern(text, false);
                    let count = plain.count(&folded);
                    Pattern { folded, as_written: false, count }
                })
            })
            .collect();
        Self { plain, as_written, patterns }
    }

    /// How often each pattern matches without overlap. None if folding leaves nothing of the pattern.
    pub fn counts(&self) -> impl Iterator<Item = Option<usize>> {
        self.patterns.iter().map(|pattern| (!pattern.folded.is_empty()).then_some(pattern.count))
    }

    /// The matches of each pattern in order. Those in addresses of links come last.
    pub fn by_pattern(&self) -> Vec<impl Iterator<Item = Match> + Clone> {
        let text = |pattern: &Pattern| self.as_written.as_ref().filter(|_| pattern.as_written).unwrap_or(&self.plain);
        self.patterns.iter().map(|pattern| text(pattern).matches(&pattern.folded)).collect()
    }
}

/// The text without everything that matching ignores. Two texts with the same essence say the same.
pub fn essence(text: &str) -> String {
    fold(text, false)
}

/// Folds one pattern. A blank before or after it counts, so that a caller can ask for a whole word.
fn pattern(text: &str, as_written: bool) -> String {
    let folded = fold(text, as_written);
    let blank = |outside: Option<char>, inside: Option<char>| {
        let counts = outside.is_some_and(char::is_whitespace) && inside.is_some_and(|c| !is_unspaced(c));
        if counts { " " } else { "" }
    };
    let before = blank(text.chars().next(), folded.chars().next());
    let after = blank(text.chars().next_back(), folded.chars().next_back());
    [before, &folded, after].concat()
}

/// The text of a link stands for the link, unless it's empty.
fn fold(text: &str, as_written: bool) -> String {
    let mut folder = Folder { as_written, ..Folder::default() };
    for line in text.lines() {
        folder.line(line, 0);
    }
    let folded = folder.finish().text;
    let mut parts = folded.split('\n');
    parts.find(|part| !part.is_empty()).unwrap_or_default().to_owned()
}

#[derive(Debug, Default)]
struct Folded {
    /// The folded text, then each address behind a line break. There's no other line break.
    text: String,
    /// Ascending by `at`.
    places: Vec<Place>,
}

/// The folded text from byte `at` on comes from this line, from this byte on.
#[derive(Clone, Copy, Debug)]
struct Place {
    at: usize,
    line: usize,
    byte: usize,
}

impl Folded {
    /// Leaves out Katik's own lines, so that a phrase can span two PDF pages.
    fn listing(listing: &Listing, as_written: bool) -> Self {
        let mut folder = Folder { as_written, ..Folder::default() };
        // Patterns that start or end with a blank match at both ends of the text too.
        folder.folded.text.push(' ');
        for number in 1..=listing.total() {
            if let Some(Line::Site(line)) = listing.line(number) {
                folder.line(line, number);
            }
        }
        folder.folded.text.push(' ');
        folder.finish()
    }

    fn count(&self, pattern: &str) -> usize {
        if pattern.is_empty() { 0 } else { memmem::find_iter(self.text.as_bytes(), pattern).count() }
    }

    fn matches(&self, pattern: &str) -> impl Iterator<Item = Match> + Clone {
        let length = pattern.len();
        // A blank comes from the line of the character after it.
        let end = 1 + usize::from(pattern.ends_with(' '));
        let finder = (length > 0).then(|| Finder::new(pattern).into_owned());
        let (mut from, mut place) = (0, 0);
        std::iter::from_fn(move || {
            let start = from + finder.as_ref()?.find(&self.text.as_bytes()[from..])?;
            from = start + length;
            let first = self.place(&mut place, start);
            let last = self.place(&mut place, from - end);
            Some(Match { first: first.line, last: last.line, byte: first.byte })
        })
    }

    /// Where the folded text at `at` comes from. `index` is a place at or before it and moves on to the right one.
    fn place(&self, index: &mut usize, at: usize) -> Place {
        while self.places.get(*index + 1).is_some_and(|next| next.at <= at) {
            *index += 1;
        }
        self.places[*index]
    }
}

/// Drops the case. The way through upper case makes `ß` equal to `SS` and both small sigmas one.
fn caseless(character: char) -> impl Iterator<Item = char> {
    character.to_lowercase().flat_map(char::to_uppercase).flat_map(char::to_lowercase)
}

/// Chinese and Japanese put no blanks between words.
fn is_unspaced(character: char) -> bool {
    matches!(
        character,
        '\u{2e80}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ffef}' | '\u{20000}'..='\u{3ffff}'
    )
}

/// The scripts with case, up to where Chinese starts, because looking up each character is slow. None if one character
/// becomes several.
static CASELESS: LazyLock<Vec<Option<char>>> = LazyLock::new(|| {
    let only = |character| {
        let mut caseless = caseless(character);
        caseless.next().filter(|_| caseless.next().is_none())
    };
    (0..0x2e80).map(|code| char::from_u32(code).and_then(only)).collect()
});

/// How far apart places in a long line are.
const STEP: usize = 256;

#[derive(Default)]
struct Folder {
    /// Keep underscores, and closing brackets that belong to no link.
    as_written: bool,
    folded: Folded,
    /// Where the next character of a line ends up needs a place from this byte on.
    next_place: usize,
    /// A blank is due before the next character.
    blank: bool,
    /// The last character is Chinese or Japanese.
    unspaced: bool,
    addresses: String,
    address_places: Vec<Place>,
}

impl Folder {
    fn line(&mut self, line: &str, number: usize) {
        let mut at = 0;
        while line[at..].starts_with("> ") {
            at += 2;
        }
        self.next_place = 0;
        while let Some(&byte) = line.as_bytes().get(at) {
            if at >= self.next_place {
                self.place(number, at);
            }
            let next = line.as_bytes().get(at + 1).copied().unwrap_or(b' ');
            match byte {
                b'\\' if next.is_ascii_punctuation() => {
                    self.ascii(next);
                    at += 2;
                }
                b'~' if next == b'~' => at += 2,
                // An image.
                b'!' if next == b'[' => at += 1,
                b']' if next == b'(' => match destination(&line[at + 2..]) {
                    Some((address, end)) => {
                        at += 2;
                        self.address_places.push(Place { at: self.addresses.len(), line: number, byte: at });
                        self.addresses.push_str(&line[at..at + address]);
                        self.addresses.push('\n');
                        at += end;
                    }
                    None => {
                        self.ascii(byte);
                        at += 1;
                    }
                },
                _ if byte.is_ascii() => {
                    self.ascii(byte);
                    at += 1;
                }
                _ => {
                    let character = line[at..].chars().next().unwrap_or_default();
                    self.character(character);
                    at += character.len_utf8().max(1);
                }
            }
        }
        self.blank = true;
    }

    fn place(&mut self, line: usize, byte: usize) {
        self.next_place = byte + STEP;
        let place = Place { at: self.folded.text.len(), line, byte };
        // A line that left nothing needs no place.
        match self.folded.places.last_mut() {
            Some(last) if last.at == place.at => *last = place,
            _ => self.folded.places.push(place),
        }
    }

    fn ascii(&mut self, byte: u8) {
        match byte {
            b'*' | b'`' | b'[' => {}
            b'_' | b']' if !self.as_written => {}
            b'-' => self.dash(),
            _ if byte.is_ascii_whitespace() => self.blank = true,
            _ => self.push(char::from(byte.to_ascii_lowercase()), false),
        }
    }

    fn character(&mut self, character: char) {
        match character {
            '\0'..='\x7f' => character.encode_utf8(&mut [0]).bytes().for_each(|byte| self.ascii(byte)),
            '\u{2018}'..='\u{201b}' | '\u{2032}' | '\u{b4}' | '\u{2039}' | '\u{203a}' => self.push('\'', false),
            '\u{201c}'..='\u{201f}' | '\u{2033}' | '\u{ab}' | '\u{bb}' => self.push('"', false),
            '\u{2010}'..='\u{2015}' | '\u{2212}' | '\u{fe58}' | '\u{fe63}' | '\u{ff0d}' => self.dash(),
            // Invisible: a soft hyphen, characters without width and the byte order mark.
            '\u{ad}' | '\u{200b}' | '\u{2060}' | '\u{feff}' => {}
            _ if character.is_whitespace() => self.blank = true,
            // These have no case either.
            _ if is_unspaced(character) => self.push(character, true),
            _ => match CASELESS.get(u32::from(character) as usize) {
                Some(Some(caseless)) => self.push(*caseless, false),
                _ => caseless(character).for_each(|c| self.push(c, false)),
            },
        }
    }

    /// Two or three hyphens in a row are how some people type a dash.
    fn dash(&mut self) {
        if self.blank || !self.folded.text.ends_with('-') {
            self.push('-', false);
        }
    }

    fn push(&mut self, character: char, unspaced: bool) {
        if self.blank && self.folded.text.ends_with(|last| last != ' ') && !self.unspaced && !unspaced {
            self.folded.text.push(' ');
        }
        self.blank = false;
        self.unspaced = unspaced;
        self.folded.text.push(character);
    }

    fn finish(mut self) -> Folded {
        let (addresses, places) = (std::mem::take(&mut self.addresses), std::mem::take(&mut self.address_places));
        for (address, place) in addresses.lines().zip(places) {
            self.folded.text.push('\n');
            self.blank = false;
            self.unspaced = true;
            self.place(place.line, place.byte);
            for (at, character) in address.char_indices() {
                if at >= self.next_place - place.byte {
                    self.place(place.line, place.byte + at);
                }
                self.character(character);
            }
        }
        self.folded
    }
}

/// The length of the address of a link that starts here, and of everything up to and including the closing parenthesis.
/// None if this is no link, as in `f[i](x)`.
fn destination(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let (mut depth, mut address) = (0, None);
    for (at, byte) in bytes.iter().enumerate() {
        match byte {
            // Another link starts, so this one never ended. Stopping here keeps the time linear.
            b'(' if at > 0 && bytes[at - 1] == b']' => return None,
            b'(' => depth += 1,
            b')' if depth > 0 => depth -= 1,
            b')' => {
                let length = address.unwrap_or(at);
                return text[..length].contains([':', '/', '#', '.']).then_some((length, at + 1));
            }
            // Only a title in quotes can follow the address.
            b' ' if address.is_none() && matches!(bytes.get(at + 1), Some(b'"' | b'\'')) => address = Some(at),
            b' ' if address.is_none() => return None,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::Remote;
    use proptest::{prelude::*, sample::select};

    fn lines(text: &str, pattern: &str) -> Vec<(usize, usize)> {
        let found = Matches::new(&Listing::site(&Remote::new(text)), &[pattern.to_owned()]);
        let lines: Vec<_> = found.by_pattern().remove(0).map(|m| (m.first, m.last)).collect();
        assert_eq!(found.counts().next().flatten().unwrap_or(0), lines.len());
        lines
    }

    #[test]
    fn phrases_are_found_however_they_are_written() {
        let page = "# The **R**iver\n\
            See the [river survey](https://example.org/Survey_(2026) \"Title\") for\n\
            > details. It\u{2019}s 10\u{2013}12\u{a0}km,\n\
            > up to `1\\_000` m\\*. Caf\u{e9} STRASSE \u{130}stanbul.\n\
            \u{6c34}\u{4f4d}\u{306f}\n\u{9ad8}\u{3044} example.org/survey";
        for (pattern, expected) in [
            ("the river see the", (1, 2)),
            ("see the river survey for details", (2, 3)),
            ("[river survey](https://example.org/)", (2, 2)),
            ("https://example.org/survey_(2026)", (2, 2)),
            ("it's 10-12 KM, up to", (3, 4)),
            ("_1_000_ m.", (4, 4)),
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
        assert_eq!(lines(page, "**"), []);
        assert_eq!(Matches::new(&Listing::default(), &["`*`".into()]).counts().collect::<Vec<_>>(), [None]);
    }

    #[test]
    fn marks_in_names_count_if_the_text_has_them() {
        let code = "def __init__(self): init()\nself.a[0](x) = a0\n**init** \\_\\_init\\_\\_";
        assert_eq!(lines(code, "__init__"), [(1, 1), (3, 3)]);
        assert_eq!(lines(code, "init").len(), 4);
        assert_eq!(lines(code, "a[0](x)"), [(2, 2)]);
        assert_eq!(lines(code, "_init_()"), [(1, 1)], "emphasis in the pattern");
    }

    #[test]
    fn katik_lines_are_no_text_and_split_no_phrase() {
        let mut listing = Listing::default();
        for page in ["first half", "second half"] {
            listing.start_part();
            listing.push_katik("Page");
            listing.push_site(&Remote::new(page));
        }
        let found = Matches::new(&listing, &["half second".into(), "page".into()]);
        assert_eq!(found.counts().collect::<Vec<_>>(), [Some(1), Some(0)]);
        assert_eq!(found.by_pattern().remove(0).next(), Some(Match { first: 2, last: 4, byte: 0 }));
    }

    #[test]
    fn a_match_in_a_long_line_comes_with_its_place() {
        let filler = "\u{e9}*".repeat(3_000);
        let text = format!("x\n{filler} needle {filler} [link](https://example.org/{filler}NEEDLE)");
        let found = Matches::new(&Listing::site(&Remote::new(&text)), &["needle".into()]);
        let line = text.lines().nth(1).expect("the long line");
        let places: Vec<_> = found.by_pattern().remove(0).collect();
        for (place, at) in places.iter().zip([line.find("needle"), line.find("NEEDLE")]) {
            let distance = at.expect("a needle").checked_sub(place.byte);
            assert!(place.first == 2 && distance.is_some_and(|d| d < 300), "{distance:?}");
        }
        assert_eq!(places.len(), 2);
    }

    /// A word as matching must see it, and ways to write it.
    const WORDS: [(&str, &[&str]); 8] = [
        ("ab", &["ab", "AB", "*a*b", "`ab`", "a\u{ad}b", "[ab](https://e.org/ab/ba)", "[A**B**](<https://e.org/x>)"]),
        ("ba", &["ba", "**Ba**", "~~ba~~", "[![b](/ab.png)a](#ba)"]),
        ("strasse", &["stra\u{df}e", "STRA\u{1e9e}E", "_strasse_"]),
        ("don't", &["don't", "Don\u{2019}t", "don\u{b4}t"]),
        ("\"a", &["\"a", "\u{201c}A", "\u{ab}a", "\\\"a"]),
        ("1-2", &["1-2", "1\u{2013}2", "1\u{2212}2", "1--2", "1\\-2"]),
        ("\u{3c3}", &["\u{3c3}", "\u{3a3}", "\u{3c2}"]),
        ("\u{6c34}", &["\u{6c34}", "**\u{6c34}**"]),
    ];
    const ADDRESSES: [(&str, &str); 4] = [
        ("(https://e.org/ab/ba)", "https://e.org/ab/ba"),
        ("(<https://e.org/x>)", "<https://e.org/x>"),
        ("(/ab.png)", "/ab.png"),
        ("(#ba)", "#ba"),
    ];

    fn words() -> impl Strategy<Value = Vec<(usize, &'static str, &'static str)>> {
        let word = (0..WORDS.len()).prop_flat_map(|word| (Just(word), select(WORDS[word].1)));
        let blank = select(vec![" ", "\u{a0}", " \t ", "\n", "\n\n", "\n> ", " \n  "]);
        prop::collection::vec((word, blank).prop_map(|((word, written), blank)| (word, written, blank)), 1..40)
    }

    /// The characters that matter, each with its line, as someone would write them down by hand.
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
            // A phrase of the text, written in another way. Underscores in a pattern can belong to a name.
            let mut phrase: Vec<_> = words[start..].iter().take(length).zip(&other).map(|((word, ..), (choice, written, blank))| {
                let ways: Vec<_> = WORDS[*word].1.iter().filter(|way| !way.contains('_')).collect();
                (*word, *ways[(choice + written.len()) % ways.len()], *blank)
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
