//! Exact values, numbers of list items and other small readings of attributes.

/// Text with single spaces instead of its white space.
pub fn flat(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a `datetime` or `title` adds to text that is relative or cut, such as the date behind "3 days ago".
pub fn exact(text: &str, datetime: Option<&str>, title: Option<&str>) -> Option<String> {
    let text = text.trim();
    let value = match (datetime, title) {
        (Some(datetime), _) if adds_date(text, datetime) => datetime,
        (_, Some(title)) if adds_moment(text, title) || adds_digits(text, title) || completes(text, title) => title,
        _ => return None,
    };
    Some(flat(value))
}

/// `2024-05-01T10:00Z` for text that lacks the year or the day.
fn adds_date(text: &str, datetime: &str) -> bool {
    let numbers = numbers(datetime);
    let [year, rest @ ..] = numbers.as_slice() else { return false };
    let day = rest.get(1).map(|day| day.trim_start_matches('0'));
    let shown = self::numbers(text);
    is_year(year)
        && datetime.trim_start().starts_with(year)
        && !(shown.contains(year) && day.is_none_or(|day| shown.iter().any(|n| n.trim_start_matches('0') == day)))
}

/// A title with a year and more numbers, on short text that has a number too, such as "3 hours ago".
fn adds_moment(text: &str, title: &str) -> bool {
    const LONGEST: usize = 40;
    let (shown, full) = (numbers(text), numbers(title));
    let year = full.iter().find(|number| is_year(number));
    text.len() <= LONGEST
        && title.len() <= LONGEST
        && !shown.is_empty()
        && full.len() >= 2
        && year.is_some_and(|year| !shown.contains(year))
}

/// `12,345` for `12.3k`.
fn adds_digits(text: &str, title: &str) -> bool {
    let digits = |s: &str| s.chars().filter(char::is_ascii_digit).count();
    title.chars().all(|c| c.is_ascii_digit() || " .,'\u{a0}\u{202f}".contains(c))
        && digits(title) > digits(text)
        && digits(text) > 0
        && text.chars().count() <= 10
}

/// The full title behind `The full ti…`.
fn completes(text: &str, title: &str) -> bool {
    let start = text.strip_suffix('…').or_else(|| text.strip_suffix("...")).map(str::trim_end);
    start.is_some_and(|start| !start.is_empty() && title.trim_start().starts_with(start))
}

fn numbers(text: &str) -> Vec<&str> {
    text.split(|c: char| !c.is_ascii_digit()).filter(|number| !number.is_empty()).collect()
}

fn is_year(number: &str) -> bool {
    number.len() == 4 && number.starts_with(['1', '2'])
}

/// The address that Cloudflare hides from scrapers and a script restores. The first byte is the key for the others.
pub fn protected_address(code: &str) -> Option<String> {
    let bytes: Vec<u8> = (0..code.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(code.get(at..at + 2)?, 16).ok())
        .collect::<Option<_>>()?;
    let (key, rest) = bytes.split_first()?;
    String::from_utf8(rest.iter().map(|byte| byte ^ key).collect()).ok()
}
