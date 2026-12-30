//! Breaks running text at sentence ends.

use super::inline::Paragraph;
use std::ops::Range;

/// Lines rarely pass this many characters.
const LINE: usize = 241;
/// A sentence that ends within this many characters stays whole.
const SENTENCE: usize = 481;

/// A place where a line can end.
struct Stop {
    byte: usize,
    /// How many characters of the text come before it.
    character: usize,
    end: End,
}

enum End {
    Sentence,
    /// A space, or a comma where the script has no spaces.
    Pause,
}

/// Joined again, the lines are the same text.
pub fn lines(paragraph: &Paragraph) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    for part in paragraph.text.split('\n') {
        let solid = paragraph.solid.iter().filter(|range| (start..start + part.len()).contains(&range.start));
        let solid: Vec<Range<usize>> = solid.map(|range| range.start - start..range.end - start).collect();
        lines.extend(break_line(part, &solid).into_iter().map(str::trim).filter(|line| !line.is_empty()));
        start += part.len() + 1;
    }
    lines
}

fn break_line<'a>(text: &'a str, solid: &[Range<usize>]) -> Vec<&'a str> {
    let mut left = text.chars().count();
    if left <= LINE {
        return vec![text];
    }
    let stops = stops(text, solid);
    let mut stops = stops.as_slice();
    let mut lines = Vec::new();
    let (mut start, mut passed) = (0, 0);
    while left > LINE
        && let Some(byte) = cut(stops, passed, left)
    {
        lines.push(&text[start..byte]);
        let next = text.len() - text[byte..].trim_start().len();
        let line = text[start..next].chars().count();
        (start, passed, left) = (next, passed + line, left - line);
        stops = &stops[stops.partition_point(|stop| stop.byte <= start)..];
    }
    lines.push(&text[start..]);
    lines
}

/// Where to end a line that starts after `passed` characters and could have `left` more: after the last sentence that
/// fits, or else after the first one, or else at a pause. `None` if all that's left stays together.
fn cut(stops: &[Stop], passed: usize, left: usize) -> Option<usize> {
    let length = |stop: &Stop| stop.character - passed;
    let is_sentence = |stop: &&Stop| matches!(stop.end, End::Sentence);
    let (within, beyond) = stops.split_at(stops.partition_point(|stop| length(stop) < LINE));
    let mut whole = beyond.iter().take_while(|stop| length(stop) <= SENTENCE);
    let sentence = within.iter().rfind(is_sentence).or_else(|| whole.find(is_sentence));
    let pause = || within.last().or_else(|| beyond.iter().find(|stop| length(stop) >= SENTENCE));
    let stop = sentence.or_else(|| if left > SENTENCE { pause() } else { None });
    stop.map(|stop| stop.byte)
}

fn stops(text: &str, solid: &[Range<usize>]) -> Vec<Stop> {
    let mut passed = 0;
    let stops = text.char_indices().enumerate().filter_map(|(character, (at, c))| {
        let byte = if c.is_whitespace() { at } else { at + c.len_utf8() };
        passed += solid[passed..].iter().take_while(|range| range.end <= at).count();
        let is_held = solid.get(passed).is_some_and(|range| range.start < byte);
        let end = if is_held { None } else { end(text, at, c, &solid[..passed]) };
        Some(Stop { byte, character, end: end? })
    });
    stops.collect()
}

/// Whether a line can end at this white space or right after this mark.
fn end(text: &str, at: usize, c: char, solid: &[Range<usize>]) -> Option<End> {
    let after = &text[at + c.len_utf8()..];
    match c {
        '。' | '！' | '？' | '｡' | '．' | '」' | '』' | '”' | '’' | '）' => {
            let to_here = &text[..text.len() - after.len()];
            let ended =
                !after.starts_with(closes) && to_here.trim_end_matches(closes).ends_with(['。', '！', '？', '｡', '．']);
            ended.then_some(End::Sentence)
        }
        '，' | '、' | '；' | '：' => Some(End::Pause),
        c if c.is_whitespace() => {
            // French has a space after an opening quote.
            let next = after.trim_start_matches(|c: char| "\"'“‘«([*_~`¿¡".contains(c)).trim_start();
            let sentence = !next.starts_with(char::is_lowercase) && ends_sentence(&text[..at], solid, next);
            Some(if sentence { End::Sentence } else { End::Pause })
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
