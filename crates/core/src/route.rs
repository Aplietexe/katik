use crate::{
    judge::{Finding, Rest},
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
        Finding::Readable(rest) => Some((method, *rest)),
        Finding::Failed(..) => None,
    });
    if let Some((method, rest)) = readable {
        let may_grow = rest != Rest::Nothing && method == last && !last.browser;
        return may_grow.then_some(Method { browser: true, ..*method });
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

/// The attempt to report, counting from zero. It's the one that tells the caller most about the page. Of those that tell
/// as much, it's the last one as Chrome, since that's how a person would visit the site.
pub fn most_telling(tried: &[(Method, &Finding)]) -> usize {
    let rank = |(method, finding): (Method, &Finding)| (how_telling(finding), method.identity == Identity::Chrome);
    (0..tried.len()).max_by_key(|at| rank(tried[*at])).unwrap_or_default()
}

fn how_telling(finding: &Finding) -> u8 {
    match finding {
        Finding::Readable(_) => 5,
        Finding::Failed(Failure::Site { reason, .. }, _) => match reason {
            Reason::Unreachable | Reason::Cut => 0,
            Reason::Empty => 1,
            Reason::Timeout => 2,
            Reason::Blocked => 4,
        },
        Finding::Failed(Failure::Katik(_), _) => 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        judge::Hope,
        verdict::{Evidence, Stage},
    };
    use proptest::prelude::*;

    const CHROME: Method = USUAL;
    const KATIK: Method = Method { identity: Identity::Katik, browser: false };
    const CHROME_SCRIPTS: Method = Method { identity: Identity::Chrome, browser: true };
    const KATIK_SCRIPTS: Method = Method { identity: Identity::Katik, browser: true };

    fn failed(reason: Reason, other_identity: bool, scripts: bool) -> Finding {
        let evidence = Evidence { stage: Stage::Document, finding: String::new(), quote: None };
        let failure = Failure::Site { reason, evidence, by: None, retry_after: None };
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
        let readable = Finding::Readable(Rest::Nothing);
        let short = Finding::Readable(Rest::More);
        let shell = failed(Reason::Empty, false, true);
        let refused = failed(Reason::Blocked, true, false);
        let anubis = failed(Reason::Blocked, true, true);

        let cases: [(&str, &[&Finding], &[Method], Method); 11] = [
            ("the page arrives at once", &[&readable], &[CHROME], CHROME),
            ("scripts may add to a short page", &[&short, &readable], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("the page is short by nature", &[&short, &short], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("a short page is better than none", &[&short, &refused], &[CHROME, CHROME_SCRIPTS], CHROME),
            (
                "a short page leaves nothing to look for elsewhere",
                &[&anubis, &short, &readable],
                &[CHROME, KATIK, KATIK_SCRIPTS],
                KATIK_SCRIPTS,
            ),
            ("the page needs scripts", &[&shell, &readable], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("the site refuses Chrome alone", &[&refused, &readable], &[CHROME, KATIK], KATIK),
            ("the site refuses both", &[&refused, &refused], &[CHROME, KATIK], CHROME),
            (
                "a check may clear, but the other identity is cheaper to try",
                &[&anubis, &refused, &readable],
                &[CHROME, KATIK, CHROME_SCRIPTS],
                CHROME_SCRIPTS,
            ),
            ("the page stays empty", &[&shell, &shell], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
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
        let readable = Finding::Readable(Rest::Nothing);
        let anubis = failed(Reason::Blocked, true, true);
        assert_eq!(follow(KATIK, &[&readable]), (vec![KATIK], KATIK));
        assert_eq!(follow(CHROME_SCRIPTS, &[&anubis, &readable]), (vec![CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS));
    }

    proptest! {
        #[test]
        fn every_visit_ends_without_repeating_itself(
            known in prop::sample::select(vec![CHROME, KATIK, CHROME_SCRIPTS, KATIK_SCRIPTS]),
            outcomes in prop::collection::vec((any::<bool>(), any::<bool>(), any::<bool>()), 4),
        ) {
            let findings: Vec<_> = outcomes.into_iter().map(|(is_readable, other, scripts)| {
                let rest = if scripts { Rest::More } else { Rest::Nothing };
                if is_readable { Finding::Readable(rest) } else { failed(Reason::Blocked, other, scripts) }
            }).collect();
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
