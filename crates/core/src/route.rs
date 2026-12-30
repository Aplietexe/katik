//! Which attempt comes next in a visit.

use crate::{
    judge::Finding,
    verdict::{Failure, Reason},
};

/// Who a request says it comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Identity {
    Chrome,
    Katik,
}

/// One way to open a page. Each is tried at most once in a visit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Method {
    pub identity: Identity,
    /// False for tier 1, HTTP alone. True for tier 2, which runs the scripts of the document this identity fetched.
    pub browser: bool,
}

/// How a visit starts unless something else worked before.
pub const USUAL: Method = Method { identity: Identity::Chrome, browser: false };

/// The next attempt after those in `tried`, or None if nothing could still help. A visit starts by fetching the page as
/// the identity in `known`, which is what opened this URL or host before.
pub fn next(known: Method, tried: &[(Method, &Finding)]) -> Option<Method> {
    let (last, Finding::Failed(_, hope)) = tried.last()? else { return None };
    let could_help = |method: &Method| {
        let needs_scripts = |(tried, finding): &(Method, &Finding)| {
            tried.identity == method.identity && matches!(finding, Finding::Failed(_, hope) if hope.scripts)
        };
        let is_new = tried.iter().all(|(tried, _)| tried != method);
        is_new && if method.browser { tried.iter().any(needs_scripts) } else { hope.other_identity }
    };
    let other = match last.identity {
        Identity::Chrome => Identity::Katik,
        Identity::Katik => Identity::Chrome,
    };
    let scripts = |identity| Method { identity, browser: true };
    // If scripts helped before, they come first. Otherwise a second fetch is cheaper.
    [known, Method { identity: other, browser: false }, scripts(Identity::Chrome), scripts(Identity::Katik)]
        .into_iter()
        .find(could_help)
}

/// The attempt to report, counting from zero. If all of them failed, it's the one that tells the caller most, and the
/// later one of two that say the same.
pub fn most_telling(tried: &[(Method, &Finding)]) -> usize {
    (0..tried.len()).max_by_key(|at| weight(tried[*at].1)).unwrap_or_default()
}

fn weight(finding: &Finding) -> u8 {
    match finding {
        Finding::Readable { .. } => 8,
        Finding::Failed(Failure::Site { reason, .. }, _) => match reason {
            Reason::Unreachable | Reason::Timeout | Reason::Cut => 0,
            Reason::Empty => 1,
            Reason::SiteError => 3,
            Reason::Refused => 4,
            Reason::RateLimit => 5,
            Reason::Check => 6,
            Reason::Login | Reason::Payment | Reason::Country => 7,
        },
        Finding::Failed(Failure::Katik(_), _) => 2,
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

    /// Follows a visit whose attempts end as listed, and returns the attempts and the one reported.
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
        let readable = Finding::Readable { paywall: false };
        let shell = failed(Reason::Empty, false, true);
        let refused = failed(Reason::Refused, true, false);
        let anubis = failed(Reason::Check, true, true);
        let login = failed(Reason::Login, false, false);
        let error = failed(Reason::SiteError, false, false);

        assert_eq!(follow(USUAL, &[&readable]), (vec![CHROME], CHROME));
        assert_eq!(follow(USUAL, &[&shell, &readable]), (vec![CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS));
        assert_eq!(follow(USUAL, &[&refused, &readable]), (vec![CHROME, KATIK], KATIK));
        assert_eq!(follow(USUAL, &[&login]), (vec![CHROME], CHROME));
        assert_eq!(follow(USUAL, &[&refused, &login]), (vec![CHROME, KATIK], KATIK));
        // The check may clear, but only after the cheaper second identity failed as well.
        assert_eq!(
            follow(USUAL, &[&anubis, &refused, &readable]),
            (vec![CHROME, KATIK, CHROME_SCRIPTS], CHROME_SCRIPTS)
        );
        // An error under Katik's own name says nothing about the check that Chrome got.
        assert_eq!(follow(USUAL, &[&anubis, &error, &readable]), (vec![CHROME, KATIK, CHROME_SCRIPTS], CHROME_SCRIPTS));
        // The first check says more than the refusal and the silence after it.
        assert_eq!(follow(USUAL, &[&failed(Reason::Check, true, false), &refused]), (vec![CHROME, KATIK], CHROME));
        // The page's own data requests were refused as Chrome.
        assert_eq!(
            follow(USUAL, &[&shell, &refused, &shell, &readable]),
            (vec![CHROME, CHROME_SCRIPTS, KATIK, KATIK_SCRIPTS], KATIK_SCRIPTS)
        );
    }

    #[test]
    fn what_worked_before_comes_first() {
        let readable = Finding::Readable { paywall: false };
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
