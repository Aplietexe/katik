//! Breaks running text at sentence ends.

use super::inline::Paragraph;
use std::ops::Range;

/// Lines rarely pass this many characters.
const LINE: usize = 240;
/// A sentence that ends within this many characters stays whole.
const SENTENCE: usize = 2 * LINE;

/// Joined again, the lines are the same text.
pub fn lines(paragraph: &Paragraph) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut solid = paragraph.solid.iter().peekable();
    let mut start = 0;
    for part in paragraph.text.split('\n') {
        let end = start + part.len();
        let mut within = Vec::new();
        while let Some(range) = solid.next_if(|range| range.start < end) {
            within.push(range.start - start..range.end - start);
        }
        break_line(part, &within, &mut lines);
        start = end + 1;
    }
    lines
}

fn break_line<'a>(text: &'a str, solid: &[Range<usize>], lines: &mut Vec<&'a str>) {
    let mut push = |line: &'a str| {
        let line = line.trim();
        if !line.is_empty() {
            lines.push(line);
        }
    };
    let (mut start, mut next_solid) = (0, 0);
    'line: while start < text.len() {
        while solid.get(next_solid).is_some_and(|range| range.end <= start) {
            next_solid += 1;
        }
        let mut ahead = next_solid;
        let (mut sentence, mut pause) = (None, None);
        for (count, (offset, c)) in text[start..].char_indices().enumerate() {
            let at = start + offset;
            let place = at + if c.is_whitespace() { 0 } else { c.len_utf8() };
            while solid.get(ahead).is_some_and(|range| range.end <= at) {
                ahead += 1;
            }
            let held = solid.get(ahead).is_some_and(|range| range.start < place);
            let stop = if held { None } else { stop(text, at, c, &solid[..ahead]) };
            let cut = match stop {
                _ if count > LINE && sentence.is_some() => sentence,
                Some(Stop::Sentence) if count > LINE => Some(place),
                _ if count > SENTENCE && pause.is_some() => pause,
                Some(Stop::Pause) if count > SENTENCE => Some(place),
                _ => None,
            };
            if let Some(cut) = cut {
                push(&text[start..cut]);
                start = text.len() - text[cut..].trim_start().len();
                continue 'line;
            }
            match stop {
                Some(Stop::Sentence) => sentence = Some(place),
                Some(Stop::Pause) if count <= LINE => pause = Some(place),
                _ => {}
            }
        }
        push(&text[start..]);
        break;
    }
}

enum Stop {
    Sentence,
    /// A space, or a comma where the script has no spaces.
    Pause,
}

/// Whether a line can end at this white space or right after this mark.
fn stop(text: &str, at: usize, c: char, solid: &[Range<usize>]) -> Option<Stop> {
    let after = &text[at + c.len_utf8()..];
    match c {
        '。' | '！' | '？' | '｡' | '．' | '」' | '』' | '”' | '’' | '）' => {
            let to_here = &text[..text.len() - after.len()];
            let ended =
                !after.starts_with(closes) && to_here.trim_end_matches(closes).ends_with(['。', '！', '？', '｡', '．']);
            ended.then_some(Stop::Sentence)
        }
        '，' | '、' | '；' | '：' => Some(Stop::Pause),
        c if c.is_whitespace() => {
            // French has a space after an opening quote.
            let next = after.trim_start_matches(|c: char| "\"'“‘«([*_~`¿¡".contains(c)).trim_start();
            let sentence = !next.starts_with(char::is_lowercase) && ends_sentence(&text[..at], solid, next);
            Some(if sentence { Stop::Sentence } else { Stop::Pause })
        }
        _ => None,
    }
}

fn closes(c: char) -> bool {
    matches!(c, '"' | '\'' | '”' | '’' | '»' | '」' | '』' | '）' | ')' | ']' | '*' | '_' | '~')
}

/// Looks past closing quotes and notes, such as the link in `The end.[1](https://example.org/note)`.
fn ends_sentence(mut before: &str, solid: &[Range<usize>], next: &str) -> bool {
    let number = next.starts_with(|c: char| c.is_ascii_digit());
    if number && next.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(']') {
        // A note after a space still belongs to the sentence.
        return false;
    }
    let mut solid = solid.iter().rev().peekable();
    let mut after_space = false;
    let text = loop {
        let text = before.trim_end_matches(|c| closes(c) || "⁰¹²³⁴⁵⁶⁷⁸⁹".contains(c));
        if let Some(range) = solid.next_if(|range| range.end == before.len() || range.end == text.len()) {
            before = &before[..range.start];
        } else if let Some(end) = before.strip_suffix(']').and_then(before_note)
            && !(after_space && end.ends_with(char::is_whitespace))
        {
            after_space |= end.ends_with(char::is_whitespace);
            before = end.trim_end();
        } else {
            break text;
        }
    };
    if text.ends_with(['!', '?', '…', '؟', '۔', '।', '॥', '։', '።']) {
        return true;
    }
    let Some(text) = text.strip_suffix('.') else { return false };
    let word = text.rsplit(|c: char| c.is_whitespace() || "([“\"".contains(c)).next().unwrap_or("");
    let short = ["Mr", "Mrs", "Ms", "Dr", "Prof", "St", "No", "vs", "Fig", "Eq", "Vol", "cf", "approx"].contains(&word);
    let letters = if word.chars().all(char::is_alphabetic) { word.chars().count() } else { 0 };
    // `J. Smith`, `Oct. 19` and `Sec. 107`.
    let cut = letters == 1 || number && (2..=4).contains(&letters) && word.starts_with(char::is_uppercase);
    !word.is_empty() && !short && !cut && !word.contains('.')
}

/// What comes before the `[12` at the end of a text.
fn before_note(text: &str) -> Option<&str> {
    const LONGEST: usize = 3;
    let note = text.char_indices().rev().take(LONGEST + 1).find(|(_, c)| !c.is_alphanumeric());
    note.filter(|(_, c)| *c == '[').map(|(at, _)| &text[..at])
}
