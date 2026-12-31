//! What sites say when they turn a visitor away.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Notice {
    /// The site might show the page once it has checked the visitor.
    Check,
    Refusal,
}

/// In a phrase, `|` separates alternatives, `*` stands for any ending and `..` skips up to six words.
const CHECKS: [&str; 7] = [
    "verif*|confirm|prove|sure|show .. human*|robot*|bot|bots",
    "verify|verifying|checking|validating|ensuring|confirm .. browser|connection|request",
    "browser|connection|request .. being verified",
    "security|bot|robot|browser|human|client check*|verification|challenge",
    "just a moment",
    "pardon our interruption",
    "cookies .. must|not .. enabled",
];

const REFUSALS: [&str; 14] = [
    "not|isnt|arent|unavailable|block*|restrict* .. your .. country|region|location|area",
    "your country|region|location|area .. not|isnt|disabled|block*|restrict*|limited",
    "complete|solve .. captcha|challenge",
    "unusual traffic|activity",
    "too many requests",
    "rate limited",
    "rate limit* exceeded|reached",
    "exceeded .. rate limit*",
    "you|your .. blocked|banned|rejected",
    "your access .. limited",
    "from your .. ip|network",
    "blocked .. automated|bot|robot",
    "automated tool*",
    "request|url|access .. blocked|rejected|denied|forbidden|restricted",
];

/// Only a check can leave its name in the title alone. What the title says is otherwise what the page is about, as on
/// Hacker News.
pub(super) fn notice<'a>(title: &'a str, lines: impl Iterator<Item = &'a str>) -> Option<Notice> {
    let (title, lines) = (words(title), lines.map(words).collect::<Vec<_>>());
    let is_in = |phrases: &[&str], line: &Vec<String>| phrases.iter().any(|phrase| says(line, phrase));
    if lines.iter().any(|line| is_in(&REFUSALS, line)) {
        return Some(Notice::Refusal);
    }
    lines.iter().chain([&title]).any(|line| is_in(&CHECKS, line)).then_some(Notice::Check)
}

fn words(line: &str) -> Vec<String> {
    line.replace(['\'', '\u{2019}'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn says(words: &[String], phrase: &str) -> bool {
    fn is(one: &str, word: &str) -> bool {
        one.strip_suffix('*').map_or(one == word, |start| word.starts_with(start))
    }
    fn follows(words: &[String], steps: &[&str]) -> bool {
        match steps {
            [] => true,
            ["..", rest @ ..] => (0..=words.len().min(6)).any(|skipped| follows(&words[skipped..], rest)),
            [step, rest @ ..] => words
                .split_first()
                .is_some_and(|(word, after)| step.split('|').any(|one| is(one, word)) && follows(after, rest)),
        }
    }
    let steps: Vec<&str> = phrase.split(' ').collect();
    (0..words.len()).any(|start| follows(&words[start..], &steps))
}
