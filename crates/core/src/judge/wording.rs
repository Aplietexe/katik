//! What sites say when they don't give a visitor the page.

use crate::verdict::Reason;

/// In a phrase, `|` separates alternatives, `*` stands for any ending and `..` skips up to six words.
pub(super) struct Wording {
    pub reason: Reason,
    pub finding: &'static str,
    /// Might the site show the page once it has checked the visitor?
    pub is_check: bool,
    phrases: &'static [&'static str],
}

const NOTICES: [Wording; 7] = [
    Wording {
        reason: Reason::Blocked,
        finding: "The site says it doesn't serve this country.",
        is_check: false,
        phrases: &[
            "not|isnt|arent|unavailable|block*|restrict* .. your .. country|region|location|area",
            "your country|region|location|area .. not|isnt|disabled|block*|restrict*|limited",
        ],
    },
    Wording {
        reason: Reason::Blocked,
        finding: "The page asks for a CAPTCHA or a click.",
        is_check: false,
        phrases: &["complete|solve .. captcha|challenge", "unusual traffic"],
    },
    Wording {
        reason: Reason::Blocked,
        finding: "The page checks the visitor.",
        is_check: true,
        phrases: &[
            "verif*|confirm|prove|sure|show .. human*|robot*|bot|bots",
            "verify|verifying|checking|validating|ensuring|confirm .. browser|connection|request",
            "browser|connection|request .. being verified",
            "security|bot|robot|browser|human|client check*|verification|challenge",
            "just a moment",
            "pardon our interruption",
            "cookies .. must|not .. enabled",
        ],
    },
    Wording {
        reason: Reason::Blocked,
        finding: "The site says there were too many requests.",
        is_check: false,
        phrases: &["too many requests", "rate limited", "rate limit* exceeded|reached", "exceeded .. rate limit*"],
    },
    Wording {
        reason: Reason::Blocked,
        finding: "The site says it blocked this visitor.",
        is_check: false,
        phrases: &[
            "you|your .. blocked|banned|rejected",
            "from your .. ip|network",
            "blocked .. automated|bot|robot",
            "automated tool*",
            "unusual activity",
        ],
    },
    Wording {
        reason: Reason::Blocked,
        finding: "The site says it refused the request.",
        is_check: false,
        phrases: &["request|url|access .. blocked|rejected|denied|forbidden|restricted"],
    },
    Wording {
        reason: Reason::Empty,
        finding: "The page needs 3D graphics.",
        is_check: false,
        phrases: &[
            "cannot|cant|couldnt|doesnt|enable|needs|not|requires .. webgl|webgl2",
            "browser that|which supports webgl|webgl2",
        ],
    },
];

const MISSING: [&str; 5] = [
    "404",
    "doesnt|not exist",
    "couldnt|cant|cannot|not .. find|found",
    "has|been moved|removed|deleted",
    "no|nothing .. found|matched",
];

/// Finds the first notice that occurs in a line and fits there, and that line.
pub(super) fn notice<'a>(
    lines: impl Iterator<Item = &'a str>,
    fits: impl Fn(&Wording, &str) -> bool,
) -> Option<(&'static Wording, &'a str)> {
    let lines: Vec<(&str, Vec<String>)> = lines.map(|line| (line, words(line))).collect();
    NOTICES.iter().find_map(|wording| {
        let occurs_in = |words: &[String]| wording.phrases.iter().any(|phrase| says(words, phrase));
        let (line, _) = lines.iter().find(|(line, words)| occurs_in(words) && fits(wording, line))?;
        Some((wording, *line))
    })
}

/// Does a line say that something isn't there?
pub(super) fn says_missing(line: &str) -> bool {
    let words = words(line);
    MISSING.iter().any(|phrase| says(&words, phrase))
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
