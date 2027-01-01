use std::ops::Range;

/// Text from a site or provider. Only `Reply` shows it, and it marks every line.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Remote(String);

impl Remote {
    /// Lines end where the ones of a source file do, so only `\n` is left. What else could break a line or hide a mark on a
    /// terminal becomes a space or is dropped.
    pub fn new(text: &str) -> Self {
        let mut clean = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\r' => {
                    chars.next_if_eq(&'\n');
                    clean.push('\n');
                }
                '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => clean.push(' '),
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line<'a> {
    Site(&'a str),
    Katik(&'a str),
}

/// What the marks in a text are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Marks {
    /// Part of the text, as in source code.
    #[default]
    Text,
    /// Those of a site's own Markdown, which can hold HTML tags.
    Markdown,
    /// Those of the Markdown that Katik writes. Its only tag is `<br>`, and others are what a page shows.
    Page,
}

/// Numbered lines, starting at one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listing {
    text: String,
    line_starts: Vec<usize>,
    katik_lines: Vec<usize>,
    part_starts: Vec<usize>,
    marks: Marks,
}

impl Listing {
    pub fn site(text: &Remote) -> Self {
        let mut listing = Self::default();
        listing.push_site(text);
        listing
    }

    pub fn markdown(text: &Remote) -> Self {
        Self { marks: Marks::Markdown, ..Self::site(text) }
    }

    pub fn page(text: &Remote) -> Self {
        Self { marks: Marks::Page, ..Self::site(text) }
    }

    pub fn marks(&self) -> Marks {
        self.marks
    }

    pub fn push_site(&mut self, text: &Remote) {
        for line in text.0.lines() {
            self.push(line);
        }
    }

    pub fn push_site_on_one_line(&mut self, text: &Remote) {
        self.push(&text.0.split_whitespace().collect::<Vec<_>>().join(" "));
    }

    pub fn push_katik(&mut self, line: &str) {
        self.push(line);
        self.katik_lines.push(self.total());
    }

    /// Starts another PDF page or search result with a line of Katik's.
    pub fn start_part(&mut self, heading: &str) {
        self.push_katik(heading);
        self.part_starts.push(self.total());
    }

    pub fn total(&self) -> usize {
        self.line_starts.len()
    }

    /// Where a line is in the text, without its end.
    pub fn bytes_of(&self, line: usize) -> Option<Range<usize>> {
        let start = *self.line_starts.get(line.checked_sub(1)?)?;
        let end = self.line_starts.get(line).map_or(self.text.len(), |next| *next);
        Some(start..end - 1)
    }

    pub fn line(&self, number: usize) -> Option<Line<'_>> {
        let line = &self.text[self.bytes_of(number)?];
        Some(match self.katik_lines.binary_search(&number) {
            Ok(_) => Line::Katik(line),
            Err(_) => Line::Site(line),
        })
    }

    /// The text between Katik's lines, with the byte where each part of it starts.
    pub fn site_parts(&self) -> impl Iterator<Item = (usize, &str)> {
        let start_of = |line: usize| self.line_starts.get(line).copied().unwrap_or(self.text.len());
        let starts = [0].into_iter().chain(self.katik_lines.iter().map(move |line| start_of(*line)));
        let ends = self.katik_lines.iter().map(move |line| start_of(line - 1)).chain([self.text.len()]);
        starts.zip(ends).map(|(start, end)| (start, &self.text[start..end]))
    }

    pub fn is_blank(&self) -> bool {
        self.site_parts().all(|(_, text)| text.trim().is_empty())
    }

    pub fn part_start(&self, part: usize) -> Option<usize> {
        self.part_starts.get(part.checked_sub(1)?).copied()
    }

    pub fn part_of(&self, line: usize) -> Option<usize> {
        let part = self.part_starts.partition_point(|start| *start <= line);
        (part > 0 && line <= self.total()).then_some(part)
    }

    /// The lines as a file. Remote lines are marked if some lines are Katik's.
    pub fn file(&self) -> String {
        if self.katik_lines.is_empty() {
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
        self.line_starts.push(self.text.len());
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
        assert_eq!(remote.unmarked(), "a\nb\nc d e[2Kf\tg");
        assert_eq!(format!("{remote:?}"), "Remote(15 bytes)");
    }

    #[test]
    fn parts_and_katik_lines_keep_their_numbers() {
        let mut listing = Listing::default();
        for page in ["one\ntwo\n", "", "\nfour"] {
            listing.start_part("Page");
            listing.push_site(&Remote::new(page));
        }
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
