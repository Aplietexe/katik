use crate::{
    judge::Finding,
    verdict::{Failure, Reason},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Identity {
    Chrome,
    Katik,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Method {
    pub identity: Identity,
    /// False for tier 1, HTTP alone. True for tier 2, which runs the scripts of the document this identity fetched.
    pub browser: bool,
}

pub const USUAL: Method = Method { identity: Identity::Chrome, browser: false };

/// The next attempt after those in `tried`, or None if nothing could still help. A visit starts by fetching the page as
/// the identity in `known`, which is what opened this URL or host before.
pub fn next(known: Method, tried: &[(Method, &Finding)]) -> Option<Method> {
    let (last, finding) = tried.last()?;
    // Once a page is readable, only its own scripts can add to it.
    let readable = tried.iter().find_map(|(method, finding)| match finding {
        Finding::Readable { scripts, .. } => Some((method, *scripts)),
        Finding::Failed(..) => None,
    });
    if let Some((method, scripts)) = readable {
        return (scripts && method == last).then_some(Method { browser: true, ..*method });
    }
    let Finding::Failed(_, hope) = finding else { return None };
    let could_help = |method: &Method| {
        let is_new = tried.iter().all(|(tried, _)| tried != method);
        let needs_scripts = tried.iter().any(|(tried, finding)| {
            tried.identity == method.identity && matches!(finding, Finding::Failed(_, hope) if hope.scripts)
        });
        is_new
            && match (last.browser, method.browser) {
                (_, false) => hope.other_identity,
                // What one identity fetched says nothing about the check that the other met.
                (false, true) => needs_scripts,
                (true, true) => needs_scripts && hope.other_identity,
            }
    };
    let other = match last.identity {
        Identity::Chrome => Identity::Katik,
        Identity::Katik => Identity::Chrome,
    };
    let scripts = |identity| Method { identity, browser: true };
    let cheaper_fetch = Method { identity: other, browser: false };
    [known, cheaper_fetch, scripts(Identity::Chrome), scripts(Identity::Katik)].into_iter().find(could_help)
}

/// The attempt to report, counting from zero. It's the one that tells the caller most about the page, and the later one of
/// two that tell as much. Scripts can still ask for an account or a payment on a page that looked readable without them.
pub fn most_telling(tried: &[(Method, &Finding)]) -> usize {
    (0..tried.len()).max_by_key(|at| how_telling(tried[*at].1)).unwrap_or_default()
}

fn how_telling(finding: &Finding) -> u8 {
    match finding {
        Finding::Readable { .. } => 8,
        Finding::Failed(Failure::Site { reason, .. }, _) => match reason {
            Reason::Unreachable | Reason::Cut => 0,
            Reason::Empty => 1,
            Reason::Timeout => 2,
            Reason::SiteError => 4,
            Reason::Refused => 5,
            Reason::RateLimit => 6,
            Reason::Check => 7,
            Reason::Login | Reason::Payment | Reason::Country => 8,
        },
        Finding::Failed(Failure::Katik(_), _) => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        judge::Hope,
        verdict::{Cause, Evidence, Stage},
    };
    use proptest::prelude::*;

    const CHROME: Method = USUAL;
    const KATIK: Method = Method { identity: Identity::Katik, browser: false };
    const CHROME_SCRIPTS: Method = Method { identity: Identity::Chrome, browser: true };
    const KATIK_SCRIPTS: Method = Method { identity: Identity::Katik, browser: true };

    fn failed(reason: Reason, other_identity: bool, scripts: bool) -> Finding {
        let evidence = Evidence { stage: Stage::Document, finding: String::new(), quote: None };
        let failure =
            Failure::Site { reason, cause: Cause::Unclear, evidence, by: None, retry_after: None, open_from: None };
        Finding::Failed(failure, Hope { other_identity, scripts })
    }

    fn follow(known: Method, findings: &[&Finding]) -> (Vec<Method>, Method) {
        let mut tried = Vec::new();
        let mut method = Some(Method { browser: false, ..known });
        for finding in findings {
            tried.push((method.expect("another attempt"), *finding));
            method = next(known, &tried);
        }
        assert_eq!(method, None, "The visit goes on after {tried:?}.");
        (tried.iter().map(|(method, _)| *method).collect(), tried[most_telling(&tried)].0)
    }

    #[test]
    fn visits_take_the_expected_path() {
        let readable = Finding::Readable { paywall: false, scripts: false, neighbor: None };
        let shell = failed(Reason::Empty, false, true);
        let refused = failed(Reason::Refused, true, false);
        let anubis = failed(Reason::Check, true, true);
        let login = failed(Reason::Login, false, false);
        let error = failed(Reason::SiteError, false, false);

        let check_that_never_clears = failed(Reason::Check, true, false);
        let short = Finding::Readable { paywall: false, scripts: true, neighbor: None };

        let cases: [(&str, &[&Finding], &[Method], Method); 14] = [
            ("the page arrives at once", &[&readable], &[CHROME], CHROME),
            ("scripts may add to a short page", &[&short, &readable], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("a short page is better than none", &[&short, &refused], &[CHROME, CHROME_SCRIPTS], CHROME),
            ("scripts reveal a sign-in form", &[&short, &login], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            (
                "a short page leaves nothing to look for elsewhere",
                &[&anubis, &short, &readable],
                &[CHROME, KATIK, KATIK_SCRIPTS],
                KATIK_SCRIPTS,
            ),
            ("the page needs scripts", &[&shell, &readable], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("the site refuses Chrome alone", &[&refused, &readable], &[CHROME, KATIK], KATIK),
            ("the site wants an account", &[&login], &[CHROME], CHROME),
            ("Katik learns more than Chrome", &[&refused, &login], &[CHROME, KATIK], KATIK),
            (
                "a check may clear, but the other identity is cheaper to try",
                &[&anubis, &refused, &readable],
                &[CHROME, KATIK, CHROME_SCRIPTS],
                CHROME_SCRIPTS,
            ),
            (
                "whoever passes the check, the site wants an account",
                &[&anubis, &anubis, &login],
                &[CHROME, KATIK, CHROME_SCRIPTS],
                CHROME_SCRIPTS,
            ),
            (
                "an error under Katik's name says nothing about Chrome's check",
                &[&anubis, &error, &readable],
                &[CHROME, KATIK, CHROME_SCRIPTS],
                CHROME_SCRIPTS,
            ),
            (
                "the check says more than the refusal after it",
                &[&check_that_never_clears, &refused],
                &[CHROME, KATIK],
                CHROME,
            ),
            (
                "the page's own requests for data are refused as Chrome",
                &[&shell, &refused, &shell, &readable],
                &[CHROME, CHROME_SCRIPTS, KATIK, KATIK_SCRIPTS],
                KATIK_SCRIPTS,
            ),
        ];
        for (case, findings, attempts, reported) in cases {
            assert_eq!(follow(USUAL, findings), (attempts.to_vec(), reported), "{case}");
        }
    }

    #[test]
    fn what_worked_before_comes_first() {
        let readable = Finding::Readable { paywall: false, scripts: false, neighbor: None };
        let anubis = failed(Reason::Check, true, true);
        assert_eq!(follow(KATIK, &[&readable]), (vec![KATIK], KATIK));
        assert_eq!(follow(CHROME_SCRIPTS, &[&anubis, &readable]), (vec![CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS));
    }

    proptest! {
        #[test]
        fn every_visit_ends_without_repeating_itself(
            known in prop::sample::select(vec![CHROME, KATIK, CHROME_SCRIPTS, KATIK_SCRIPTS]),
            hopes in prop::collection::vec((any::<bool>(), any::<bool>()), 4),
        ) {
            let findings: Vec<_> = hopes.iter().map(|(other, scripts)| failed(Reason::Check, *other, *scripts)).collect();
            let mut tried = vec![(Method { browser: false, ..known }, &findings[0])];
            while let Some(method) = next(known, &tried) {
                prop_assert!(tried.len() < 4, "a fifth attempt");
                tried.push((method, &findings[tried.len()]));
            }
            let tried: Vec<_> = tried.into_iter().map(|(method, _)| method).collect();
            for (at, method) in tried.iter().enumerate() {
                prop_assert!(!tried[..at].contains(method));
                let fetch = Method { identity: method.identity, browser: false };
                prop_assert!(!method.browser || tried[..at].contains(&fetch));
            }
        }
    }
}
