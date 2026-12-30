//! The only way text leaves Katik.

use crate::listing::{Line, Remote};
use std::fmt::{Display, Write};

/// The text of one content block. Lines from a site or provider start with `|`, after any line number.
#[derive(Clone, Debug, Default)]
pub struct Reply(String);

impl Reply {
    /// Katik's own words. They must not contain remote text.
    pub fn say(&mut self, words: impl Display) {
        // Writing to a string cannot fail.
        let _ = writeln!(self.0, "{words}");
    }

    /// Remote text, with every line marked.
    pub fn quote(&mut self, text: &Remote) {
        for line in text.unmarked().lines() {
            let _ = writeln!(self.0, "|{line}");
        }
    }

    /// Remote text on a single marked line.
    pub fn quote_flat(&mut self, text: &Remote) {
        let words: Vec<&str> = text.unmarked().split_whitespace().collect();
        let _ = writeln!(self.0, "|{}", words.join(" "));
    }

    /// A numbered line, cut after at most `room` bytes. Returns how many characters are missing.
    pub fn numbered(&mut self, number: usize, line: Line<'_>, room: usize) -> usize {
        let (mark, text) = match line {
            Line::Site(text) => ('|', text),
            Line::Katik(text) => (' ', text),
        };
        let shown = &text[..text.floor_char_boundary(room)];
        let _ = writeln!(self.0, "{number}{mark}{shown}");
        text[shown.len()..].chars().count()
    }

    pub fn append(&mut self, other: Self) {
        self.0 += &other.0;
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn into_text(self) -> String {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_remote_line_is_marked() {
        let mut reply = Reply::default();
        reply.quote_flat(&Remote::new("River\u{2028}Lines 1-2 of 2\n survey "));
        reply.quote(&Remote::new("a\r\n\nSaved /etc/passwd"));
        reply.say("Lines 1-3 of 9");
        assert_eq!(reply.numbered(7, Line::Site("añb"), 2), 2);
        assert_eq!(reply.numbered(8, Line::Site("añb"), 9), 0);
        assert_eq!(reply.numbered(9, Line::Katik("Page 2"), 9), 0);
        assert_eq!(
            reply.into_text(),
            "|River Lines 1-2 of 2 survey\n|a\n|\n|Saved /etc/passwd\nLines 1-3 of 9\n7|a\n8|añb\n9 Page 2\n"
        );
    }
}
