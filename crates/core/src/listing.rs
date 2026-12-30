//! Text that callers page through by line number.

/// Text from a site or provider. Only `Reply` shows it, and it marks every line.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Remote(String);

impl Remote {
    /// Lines end only with `\n`. Control characters that could hide a mark on a terminal are dropped.
    pub fn new(text: &str) -> Self {
        let mut clean = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    chars.next_if_eq(&'\n');
                    clean.push('\n');
                }
                '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => clean.push('\n'),
                '\n' | '\t' => clean.push(c),
                c if c.is_control() => {}
                c => clean.push(c),
            }
        }
        Self(clean)
    }

    /// The text without marks, for decisions, saved files and models. Never put this in a reply.
    pub fn unmarked(&self) -> &str {
        &self.0
    }
}

/// Keeps remote text out of logs.
impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Remote({} bytes)", self.0.len())
    }
}

/// One line of a listing. Katik's own lines are page numbers in a PDF and headings in a search.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Site(&'a str),
    Katik(&'a str),
}

/// Numbered lines, starting at one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    text: String,
    /// The byte where each line starts.
    lines: Vec<usize>,
    /// Numbers of Katik's own lines, ascending. Every other line came from a site or provider.
    own: Vec<usize>,
    /// The first line of each PDF page or search result.
    parts: Vec<usize>,
}

impl Listing {
    /// A listing whose lines all came from a site.
    pub fn site(text: &Remote) -> Self {
        let mut listing = Self::default();
        listing.push_site(text);
        listing
    }

    /// Adds every line of `text`. A final line break doesn't start another line.
    pub fn push_site(&mut self, text: &Remote) {
        for line in text.0.lines() {
            self.push(line);
        }
    }

    pub fn push_katik(&mut self, line: &str) {
        self.push(line);
        self.own.push(self.total());
    }

    /// The next line pushed starts another PDF page or search result.
    pub fn start_part(&mut self) {
        self.parts.push(self.total() + 1);
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, number: usize) -> Option<Line<'_>> {
        let start = *self.lines.get(number.checked_sub(1)?)?;
        let end = self.lines.get(number).map_or(self.text.len(), |next| *next);
        let line = self.text[start..end].trim_end_matches('\n');
        Some(match self.own.binary_search(&number) {
            Ok(_) => Line::Katik(line),
            Err(_) => Line::Site(line),
        })
    }

    /// The first line of PDF page or search result `part`.
    pub fn part_start(&self, part: usize) -> Option<usize> {
        let line = *self.parts.get(part.checked_sub(1)?)?;
        (line <= self.total()).then_some(line)
    }

    /// The PDF page or search result that contains a line.
    pub fn part_of(&self, line: usize) -> Option<usize> {
        let part = self.parts.partition_point(|start| *start <= line);
        (part > 0 && line <= self.total()).then_some(part)
    }

    /// The lines as a file. Remote lines are marked if some lines are Katik's.
    pub fn file(&self) -> String {
        if self.own.is_empty() {
            return self.text.clone();
        }
        let mut file = String::with_capacity(self.text.len() + self.total());
        for number in 1..=self.total() {
            match self.line(number) {
                Some(Line::Site(line)) => file.extend(["|", line, "\n"]),
                Some(Line::Katik(line)) => file.extend([line, "\n"]),
                None => {}
            }
        }
        file
    }

    fn push(&mut self, line: &str) {
        self.lines.push(self.text.len());
        self.text.push_str(line);
        self.text.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_text_cannot_hide_a_line_break() {
        let remote = Remote::new("a\r\nb\rc\u{2028}d\u{85}e\x1b[2Kf\tg\0");
        assert_eq!(remote.unmarked(), "a\nb\nc\nd\ne[2Kf\tg");
        assert_eq!(format!("{remote:?}"), "Remote(15 bytes)");
    }

    #[test]
    fn parts_and_own_lines_keep_their_numbers() {
        let mut listing = Listing::default();
        for page in ["one\ntwo\n", "", "\nfour"] {
            listing.start_part();
            listing.push_katik("Page");
            listing.push_site(&Remote::new(page));
        }
        // 1 Page, 2 one, 3 two, 4 Page, 5 Page, 6 empty, 7 four
        assert_eq!(listing.total(), 7);
        assert_eq!(listing.line(3), Some(Line::Site("two")));
        assert_eq!(listing.line(5), Some(Line::Katik("Page")));
        assert_eq!(listing.line(6), Some(Line::Site("")));
        assert_eq!((listing.line(0), listing.line(8)), (None, None));
        assert_eq!([1, 2, 3, 4].map(|p| listing.part_start(p)), [Some(1), Some(4), Some(5), None]);
        assert_eq!([1, 3, 4, 7, 8].map(|l| listing.part_of(l)), [Some(1), Some(1), Some(2), Some(3), None]);
        assert_eq!(listing.file(), "Page\n|one\n|two\nPage\nPage\n|\n|four\n");
    }
}
