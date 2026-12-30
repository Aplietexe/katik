//! What sites say when they don't give a visitor the page.

use crate::verdict::{Cause, Reason};

/// Lists of words stand for a phrase. `|` separates alternatives, `..` skips up to six words and `^` is the start of a
/// line.
pub(super) struct Wording {
    pub reason: Reason,
    pub cause: Cause,
    pub finding: &'static str,
    phrases: &'static [&'static str],
}

/// Only a person can answer such a check.
pub(super) const CAPTCHA: &str = "The page asks for a CAPTCHA or a click.";

pub(super) const NOTICES: [Wording; 11] = [
    Wording {
        reason: Reason::Country,
        cause: Cause::Place,
        finding: "The site says it doesn't serve this country.",
        phrases: &[
            "not|isnt|arent|unavailable|block|blocks|blocked|restricted .. your country|region|location|area",
            "not|isnt|arent|unavailable .. your current country|region|location",
            "your country|region|location|area .. not|isnt|disabled|blocked|restricted|limited",
            "from outside the",
            "available to .. visitors|residents|users only",
        ],
    },
    Wording {
        reason: Reason::Check,
        cause: Cause::Client,
        finding: CAPTCHA,
        phrases: &[
            "complete|solve|enter|following .. captcha|challenge",
            "captcha .. required|below",
            "prove .. humanity",
            "press hold",
            "click|button .. continue shopping",
            "botão .. continuar comprando",
            "unusual traffic",
        ],
    },
    Wording {
        reason: Reason::Check,
        cause: Cause::Client,
        finding: "The page checks the visitor.",
        phrases: &[
            "verify|verifying|verification|confirm|confirming|prove|sure|show .. human|robot|robots|bot|bots|spambot|program",
            "verify|verifying|checking|validating|reviewing|ensuring|confirming .. browser|connection|request",
            "browser|connection|request .. being verified",
            "are you .. human|robot|bot",
            "^ security|bot|robot|browser|human|client|site|captcha check|checkpoint|verification|challenge",
            "quick browser check",
            "verification required",
            "aggressive bot activity",
            "just a moment",
            "one moment please",
            "pardon our interruption",
            "enable js|javascript .. ad blocker",
            "cookies .. must|not .. enabled",
            "ensure|enable .. cookies .. enabled|continue",
            "veiligheidscontrole",
            "sicherheitsüberprüfung",
            "vérification de la|sécurité",
        ],
    },
    Wording {
        reason: Reason::Login,
        cause: Cause::Page,
        finding: "The site asks for an account.",
        phrases: &[
            "must|need|required|please .. log|login|logged|sign|signed .. view|see|read|access|continue",
            "view|see|read|access|continue .. must|need|please .. log|login|logged|sign|signed",
            "private site|page|profile|blog",
            "only members|subscribers|users .. can",
            "members only",
            "login|authentication|registration required",
            "not authenticated",
            "missing|invalid|valid|provide|need|requires .. api key|token",
            "api key|token .. missing|invalid|required",
        ],
    },
    Wording {
        reason: Reason::RateLimit,
        cause: Cause::Page,
        finding: "The site says that a quota is used up.",
        phrases: &["quota .. exceeded|exhausted|reached|used", "exceeded|exhausted|reached .. quota"],
    },
    Wording {
        reason: Reason::RateLimit,
        cause: Cause::Client,
        finding: "The site says there were too many requests.",
        phrases: &["too many requests", "rate limit|limited|limits"],
    },
    Wording {
        reason: Reason::Refused,
        cause: Cause::Client,
        finding: "The site says it blocked this visitor.",
        phrases: &[
            "you|your|ihre .. blocked|banned|rejected|blockiert",
            "blocked|banned|restricted .. your ip|address|network|current",
            "blocked .. automated|bot|robot",
            "automated tool|tools|access|requests",
            "unusual activity",
            "not acceptable",
            "forbidden by administrative rules",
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
            "error has occurred",
            "something went wrong",
            "bad gateway",
            "service|site|page|currently|temporarily|blogs unavailable",
            "unavailable due to",
            "under|scheduled|for maintenance",
            "high demand",
            "cannot be displayed",
            "could not load resource",
            "temporarily paused",
        ],
    },
    Wording {
        reason: Reason::Refused,
        cause: Cause::Unclear,
        finding: "The site says it refused the request.",
        phrases: &["request|url|access .. blocked|rejected|denied|forbidden|restricted", "request unsuccessful"],
    },
    Wording {
        reason: Reason::Empty,
        cause: Cause::Page,
        finding: "The page is a placeholder.",
        phrases: &["coming soon", "domain expired", "domain .. for sale", "buy this domain", "my hosting"],
    },
];

const MISSING: [&str; 9] = [
    "not found",
    "404",
    "no longer available|exists|active",
    "doesnt|not exist",
    "couldnt|cant|cannot|not .. find|found",
    "has|been moved|removed|deleted|decommissioned",
    "decommission",
    "lot unavailable",
    "nothing .. found|matched",
];

const SUBSCRIBING: &str = "subscribe|subscribing|subscriber|subscribers|subscription";
const WHOLE_ARTICLE: &str = "read|view|see|access|unlock|finish .. rest|full|entire|whole|complete|this .. article|story|post|essay|interview|piece";
const FOR_SUBSCRIBERS: [&str; 7] = [
    "keep|continue reading .. subscribe|subscription",
    "subscribe|subscription .. keep|continue reading",
    "only available|for|to .. subscribers",
    "exclusive|exclusively|reserved for|to .. subscribers",
    "available|exclusive|reserved .. subscribers only",
    "is for paid|paying subscribers",
    "purchase a paid subscription",
];
/// "Only for members", which Japanese sites put on articles that they show in part.
const FOR_MEMBERS: &str = "会員限定";

/// Does a line offer the rest of the page to readers who pay?
pub(super) fn sells(line: &str) -> bool {
    if line.len() > 300 {
        return false;
    }
    if !names_subscribers(line) {
        return line.contains(FOR_MEMBERS);
    }
    let words = words(line);
    let whole = || says(&words, SUBSCRIBING) && says(&words, WHOLE_ARTICLE);
    // The popup of every blog on WordPress.com asks to "keep reading and get access to the full archive".
    (whole() || FOR_SUBSCRIBERS.iter().any(|phrase| says(&words, phrase))) && !says(&words, "full archive")
}

/// Does a line ask readers who already have a subscription to sign in?
pub(super) fn asks_subscribers(line: &str) -> bool {
    names_subscribers(line) && says(&words(line), "already a|an|have .. subscriber|subscription")
}

/// All phrases about payments contain this. It spares long pages a comparison word by word.
fn names_subscribers(line: &str) -> bool {
    line.to_ascii_lowercase().contains("subscri")
}

/// The countries that a line names after "only in" or "outside".
pub(super) fn served(line: &str) -> Option<String> {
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
    let trails_off = line.ends_with('…') || line.ends_with("...");
    let words = words(line);
    let starts = matches!(words.first().map(String::as_str), Some("loading" | "opening" | "redirecting"));
    words.len() < 15 && (words == ["loading"] || trails_off && starts || says(&words, "please wait"))
}

/// Does the site say that what was asked for isn't there?
pub(super) fn says_missing<'a>(mut lines: impl Iterator<Item = &'a str>) -> bool {
    lines.any(|line| {
        let words = words(line);
        MISSING.iter().any(|phrase| says(&words, phrase))
    })
}

fn words(line: &str) -> Vec<String> {
    line.replace(['\'', '\u{2019}'], "")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

fn says(words: &[String], phrase: &str) -> bool {
    fn follows(words: &[String], steps: &[&str]) -> bool {
        match steps {
            [] => true,
            ["..", rest @ ..] => (0..=words.len().min(6)).any(|skipped| follows(&words[skipped..], rest)),
            [step, rest @ ..] => words
                .split_first()
                .is_some_and(|(word, after)| step.split('|').any(|one| one == word) && follows(after, rest)),
        }
    }
    let steps: Vec<&str> = phrase.split(' ').collect();
    match &*steps {
        ["^", steps @ ..] => follows(words, steps),
        steps => (0..words.len()).any(|start| follows(&words[start..], steps)),
    }
}
