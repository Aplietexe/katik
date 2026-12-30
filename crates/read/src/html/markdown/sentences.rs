use super::inline::Paragraph;
use std::ops::Range;

const LINE_CHARACTERS: usize = 241;
const WHOLE_SENTENCE_CHARACTERS: usize = 481;

struct Stop {
    byte: usize,
    characters_before: usize,
    end: End,
}

enum End {
    Sentence,
    Pause,
}

pub fn lines(paragraph: &Paragraph) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut start = 0;
    for part in paragraph.text.split('\n') {
        let unbreakable =
            paragraph.unbreakable.iter().filter(|range| (start..start + part.len()).contains(&range.start));
        let unbreakable: Vec<Range<usize>> = unbreakable.map(|range| range.start - start..range.end - start).collect();
        lines.extend(break_line(part, &unbreakable).into_iter().map(str::trim).filter(|line| !line.is_empty()));
        start += part.len() + 1;
    }
    lines
}

fn break_line<'a>(text: &'a str, unbreakable: &[Range<usize>]) -> Vec<&'a str> {
    let mut left = text.chars().count();
    if left <= LINE_CHARACTERS {
        return vec![text];
    }
    let stops = stops(text, unbreakable);
    let mut stops = stops.as_slice();
    let mut lines = Vec::new();
    let (mut start, mut passed) = (0, 0);
    while left > LINE_CHARACTERS
        && let Some(byte) = best_stop(stops, passed, left)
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

fn best_stop(stops: &[Stop], passed: usize, left: usize) -> Option<usize> {
    let length = |stop: &Stop| stop.characters_before - passed;
    let is_sentence = |stop: &&Stop| matches!(stop.end, End::Sentence);
    let (fitting, beyond) = stops.split_at(stops.partition_point(|stop| length(stop) < LINE_CHARACTERS));
    let mut ending_soon = beyond.iter().take_while(|stop| length(stop) <= WHOLE_SENTENCE_CHARACTERS);
    let sentence = fitting.iter().rfind(is_sentence).or_else(|| ending_soon.find(is_sentence));
    let pause = || fitting.last().or_else(|| beyond.iter().find(|stop| length(stop) >= WHOLE_SENTENCE_CHARACTERS));
    let stop = sentence.or_else(|| if left > WHOLE_SENTENCE_CHARACTERS { pause() } else { None });
    stop.map(|stop| stop.byte)
}

fn stops(text: &str, unbreakable: &[Range<usize>]) -> Vec<Stop> {
    let mut ranges_passed = 0;
    let stops = text.char_indices().enumerate().filter_map(|(characters_before, (at, c))| {
        let byte = if c.is_whitespace() { at } else { at + c.len_utf8() };
        ranges_passed += unbreakable[ranges_passed..].iter().take_while(|range| range.end <= at).count();
        let is_unbreakable = unbreakable.get(ranges_passed).is_some_and(|range| range.start < byte);
        let end = if is_unbreakable { None } else { end(text, at, c, &unbreakable[..ranges_passed]) };
        Some(Stop { byte, characters_before, end: end? })
    });
    stops.collect()
}

fn end(text: &str, at: usize, c: char, unbreakable_before: &[Range<usize>]) -> Option<End> {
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
            let sentence =
                !next.starts_with(char::is_lowercase) && ends_sentence(&text[..at], unbreakable_before, next);
            Some(if sentence { End::Sentence } else { End::Pause })
        }
        _ => None,
    }
}

fn closes(c: char) -> bool {
    matches!(c, '"' | '\'' | '”' | '’' | '»' | '」' | '』' | '）' | ')' | ']' | '*' | '_' | '~')
}

fn ends_sentence(mut before: &str, unbreakable_before: &[Range<usize>], next: &str) -> bool {
    if starts_with_rest_of_note(next) {
        return false;
    }
    let mut unbreakable = unbreakable_before.iter().rev().peekable();
    let mut after_space = false;
    let text = loop {
        let text = before.trim_end_matches(|c| closes(c) || "⁰¹²³⁴⁵⁶⁷⁸⁹".contains(c));
        if let Some(range) = unbreakable.next_if(|range| range.end == before.len() || range.end == text.len()) {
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
    let letters = if word.chars().all(char::is_alphabetic) { word.chars().count() } else { 0 };
    let is_initial = letters == 1;
    let is_month_or_section = next.starts_with(|c: char| c.is_ascii_digit())
        && (2..=4).contains(&letters)
        && word.starts_with(char::is_uppercase);
    let is_abbreviation = is_initial || is_month_or_section || ABBREVIATIONS.contains(&word);
    !word.is_empty() && !is_abbreviation && !word.contains('.')
}

const ABBREVIATIONS: [&str; 13] =
    ["Mr", "Mrs", "Ms", "Dr", "Prof", "St", "No", "vs", "Fig", "Eq", "Vol", "cf", "approx"];

fn starts_with_rest_of_note(text: &str) -> bool {
    let after_number = text.trim_start_matches(|c: char| c.is_ascii_digit());
    after_number.len() < text.len() && after_number.starts_with(']')
}

fn before_note(text: &str) -> Option<&str> {
    const LONGEST_NOTE: usize = 3;
    let bracket = text.char_indices().rev().take(LONGEST_NOTE + 1).find(|(_, c)| !c.is_alphanumeric());
    bracket.filter(|(_, c)| *c == '[').map(|(at, _)| &text[..at])
}
