//! What sites say when they don't give a visitor the page.

use crate::verdict::{Cause, Reason};

/// In a phrase, `|` separates alternatives, `*` stands for any ending and `..` skips up to six words.
pub(super) struct Wording {
    pub reason: Reason,
    pub cause: Cause,
    pub finding: &'static str,
    phrases: &'static [&'static str],
}

/// Only a person can answer such a check.
pub(super) const CAPTCHA: &str = "The page asks for a CAPTCHA or a click.";

pub(super) const NOTICES: [Wording; 12] = [
    Wording {
        reason: Reason::Country,
        cause: Cause::Place,
        finding: "The site says it doesn't serve this country.",
        phrases: &[
            "not|isnt|arent|unavailable|block*|restrict* .. your .. country|region|location|area",
            "your country|region|location|area .. not|isnt|disabled|block*|restrict*|limited",
        ],
    },
    Wording {
        reason: Reason::Check,
        cause: Cause::Client,
        finding: CAPTCHA,
        phrases: &["complete|solve .. captcha|challenge", "click .. continue shopping", "unusual traffic"],
    },
    Wording {
        reason: Reason::Check,
        cause: Cause::Client,
        finding: "The page checks the visitor.",
        phrases: &[
            "verif*|confirm|prove|sure|show .. human*|robot*|bot|bots|program",
            "verify|verifying|checking|validating|ensuring .. browser|connection|request",
            "browser|connection|request .. being verified",
            "are you .. human|robot|bot",
            "security|bot|robot|browser|human|client check*|verification|challenge",
            "just a moment",
            "pardon our interruption",
            "cookies .. must|not .. enabled",
        ],
    },
    Wording {
        reason: Reason::Login,
        cause: Cause::Page,
        finding: "The site asks for an account.",
        phrases: &[
            "log|login|sign .. to continue",
            "log|login|logged|sign|signed .. to view|see|read|access this|the",
            "private site|page|profile|blog",
            "members only",
            "missing|invalid|valid|provide*|need*|requir* .. api key|token",
            "api key|token .. missing|invalid|required",
        ],
    },
    Wording {
        reason: Reason::RateLimit,
        cause: Cause::Page,
        finding: "The site says that a quota is used up.",
        phrases: &["quota .. exceeded|exhausted|reached|used"],
    },
    Wording {
        reason: Reason::RateLimit,
        cause: Cause::Client,
        finding: "The site says there were too many requests.",
        phrases: &["too many requests", "rate limit*"],
    },
    Wording {
        reason: Reason::Refused,
        cause: Cause::Client,
        finding: "The site says it blocked this visitor.",
        phrases: &[
            "you|your .. blocked|banned|rejected",
            "from your .. ip|network",
            "blocked .. automated|bot|robot",
            "automated tool*|access|request*",
            "unusual activity",
            "not acceptable",
        ],
    },
    Wording {
        reason: Reason::Refused,
        cause: Cause::Page,
        finding: "The site doesn't let visitors see this page.",
        phrases: &["not authorized|authorised|allowed|permitted to access|view"],
    },
    Wording {
        reason: Reason::SiteError,
        cause: Cause::Page,
        finding: "The site reports an error.",
        phrases: &[
            "sqlstate",
            "fatal|application|internal|server|database|unexpected|critical error",
            "something went wrong",
            "service|currently|temporarily unavailable",
            "under|scheduled|for maintenance",
            "temporarily paused",
        ],
    },
    Wording {
        reason: Reason::Refused,
        cause: Cause::Unclear,
        finding: "The site says it refused the request.",
        phrases: &["request|url|access .. blocked|rejected|denied|forbidden|restricted"],
    },
    Wording {
        reason: Reason::Empty,
        cause: Cause::Page,
        finding: "The page is a placeholder.",
        phrases: &[
            "domain|domein|domena|domaine|dominio|домена .. \
             expir*|sale|parked|verkauf*|koop|sprzeda*|vendre|vendita|venta|venda|истек|продается",
            "domain name is registered",
            "no forwarding set for",
        ],
    },
    Wording {
        reason: Reason::Empty,
        cause: Cause::Page,
        finding: "The page needs 3D graphics.",
        phrases: &["cannot|cant|couldnt|enable|needs|not|requires .. webgl|webgl2"],
    },
];

const MISSING: [&str; 5] = [
    "404",
    "doesnt|not exist",
    "couldnt|cant|cannot|not .. find|found",
    "has|been moved|removed|deleted",
    "no|nothing .. found|matched",
];

const REST: [&str; 2] = [
    "keep|continue reading",
    "read|view|see|access|unlock|finish .. rest|full|entire|whole|complete|this .. article|story|post|essay|interview|piece",
];
const FOR_READERS_WHO_PAY: [&str; 7] = [
    "only|exclusive*|reserved .. for|to .. subscribers",
    "is .. for|to .. subscribers|members only",
    "is for paid|paying|premium subscribers|members",
    "end|viewing of|a preview",
    "access to the full version|text|article",
    "unlock the|this|all full|entire|whole|complete article|story|solution|document|report",
    "unlock this|all article|story|solution|document|report|pages",
];
/// Every phrase above contains one of these. They spare long pages a comparison word by word.
const HINTS: [&str; 5] = ["subscri", "members", "preview", "unlock", "access to the full"];
/// "Article" and "only for members", which Japanese sites put on articles that they show in part.
const FOR_MEMBERS: [&str; 2] = ["記事", "会員限定"];

/// Does a line offer the rest of the page to readers who pay?
pub(super) fn sells(line: &str) -> bool {
    if line.len() > 300 {
        return false;
    }
    let plain = line.to_lowercase();
    if !HINTS.iter().any(|hint| plain.contains(hint)) {
        return FOR_MEMBERS.iter().all(|word| line.contains(word));
    }
    let words = words(line);
    let rest = || says(&words, "subscri*") && REST.iter().any(|phrase| says(&words, phrase));
    // The popup of every blog on WordPress.com.
    let popup = || says(&words, "keep reading and get access to the full archive");
    (rest() || FOR_READERS_WHO_PAY.iter().any(|phrase| says(&words, phrase))) && !popup()
}

/// Does a line ask readers who already have a subscription to sign in?
pub(super) fn asks_subscribers(line: &str) -> bool {
    says(&words(line), "already .. subscri*")
}

/// The countries that a line names after "only in" or "outside".
pub(super) fn countries_served(line: &str) -> Option<String> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let plain =
        |at: usize| tokens.get(at).map(|token| token.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase());
    let is = |at: usize, words: &str| plain(at).is_some_and(|token| words.split('|').any(|word| word == token));
    let is_name = |at: usize| tokens.get(at).is_some_and(|token| token.starts_with(char::is_uppercase));
    // "Canada." ends a sentence, but "U.S." doesn't.
    let is_end = |at: usize| tokens[at].strip_suffix('.').is_some_and(|token| !token.ends_with(char::is_uppercase));
    (0..tokens.len()).filter(|at| is(*at, "in|to|for|outside|within")).find_map(|at| {
        let start = (at + 1..at + 3).find(|start| !is(*start, "of|the"))?;
        let mut end = start;
        while (end == start || !is_end(end - 1))
            && (is_name(end) || is(end, "and|or|the|of") && end > start && (is_name(end + 1) || is_name(end + 2)))
        {
            end += 1;
        }
        let only = is(at, "outside") || (at.saturating_sub(5)..at).chain(end..end + 3).any(|near| is(near, "only"));
        let names = tokens.get(start..end).filter(|names| !names.is_empty() && only)?.join(" ");
        let names = names.trim_end_matches([',', ';', ':', '!', '?', ')']);
        Some(if is_end(end - 1) { names.trim_end_matches('.') } else { names }.to_owned())
    })
}

/// Finds the first notice that fits the case and occurs in a line, and that line.
pub(super) fn notice<'a>(
    lines: impl Iterator<Item = &'a str>,
    fits: impl Fn(&Wording) -> bool,
) -> Option<(&'static Wording, &'a str)> {
    let lines: Vec<(&str, Vec<String>)> = lines.map(|line| (line, words(line))).collect();
    NOTICES.iter().filter(|wording| fits(wording)).find_map(|wording| {
        let (line, _) = lines.iter().find(|(_, words)| wording.phrases.iter().any(|phrase| says(words, phrase)))?;
        Some((wording, *line))
    })
}

/// Does a title or a heading start or end with the name of a sign-in form?
pub(super) fn names_login(title: &str) -> bool {
    let title = format!(" {} ", words(title).join(" "));
    [" login ", " log in ", " sign in "].iter().any(|name| title.starts_with(name) || title.ends_with(name))
}

/// Is a line only a sign that something is still loading, such as "Opening the book…"?
pub(super) fn says_loading(line: &str) -> bool {
    let words = words(line);
    let trails_off = line.ends_with('…') || line.ends_with("...");
    trails_off && matches!(words.first().map(String::as_str), Some("loading" | "opening"))
        || says(&words, "please wait")
}

/// Does the site say that what was asked for isn't there? A question such as "Can't find what you need?" doesn't.
pub(super) fn says_missing<'a>(lines: impl Iterator<Item = &'a str>) -> bool {
    lines.flat_map(|line| line.split_inclusive(['.', '!', '?'])).filter(|sentence| !sentence.ends_with('?')).any(
        |sentence| {
            let words = words(sentence);
            MISSING.iter().any(|phrase| says(&words, phrase))
        },
    )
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
