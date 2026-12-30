//! Which attempt comes next in a visit.

use crate::{
    judge::{Finding, Hope},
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Try(Method),
    /// Report the attempt made with this method.
    Finish(Method),
}

#[derive(Debug)]
pub struct Route {
    /// What opened this URL or host before.
    known: Method,
    now: Method,
    failed: Vec<(Method, u8, Hope)>,
}

impl Route {
    /// Starts with a fetch. `passed` means the session holds cookies from a check it passed as Chrome.
    pub fn start(known: Option<Method>, passed: bool) -> (Self, Method) {
        let known = known.filter(|_| !passed).unwrap_or(USUAL);
        let first = Method { identity: known.identity, browser: false };
        (Self { known, now: first, failed: Vec::new() }, first)
    }

    /// Takes what the last attempt found. Nothing more starts once time is up.
    pub fn next(&mut self, finding: &Finding, time_is_up: bool) -> Step {
        let Finding::Failed(failure, hope) = finding else {
            return Step::Finish(self.now);
        };
        self.failed.push((self.now, weight(failure), *hope));
        match self.another(*hope).filter(|_| !time_is_up) {
            Some(method) => {
                self.now = method;
                Step::Try(method)
            }
            None => {
                let telling = self.failed.iter().max_by_key(|(_, weight, _)| weight);
                Step::Finish(telling.map_or(self.now, |(method, ..)| *method))
            }
        }
    }

    fn another(&self, hope: Hope) -> Option<Method> {
        let new = |method: &Method| self.failed.iter().all(|(tried, ..)| tried != method);
        let scripts = |identity| {
            let hopeful = |(tried, _, hope): &(Method, u8, Hope)| tried.identity == identity && hope.scripts;
            Some(Method { identity, browser: true }).filter(|method| self.failed.iter().any(hopeful) && new(method))
        };
        let other = match self.now.identity {
            Identity::Chrome => Identity::Katik,
            Identity::Katik => Identity::Chrome,
        };
        // Go straight to the scripts if they helped before.
        scripts(self.known.identity)
            .filter(|method| *method == self.known)
            .or_else(|| Some(Method { identity: other, browser: false }).filter(|m| hope.other_identity && new(m)))
            .or_else(|| scripts(Identity::Chrome))
            .or_else(|| scripts(Identity::Katik))
    }
}

/// When every attempt failed, the heaviest failure tells the caller most. The later one wins a tie.
fn weight(failure: &Failure) -> u8 {
    match failure {
        Failure::Site { reason, .. } => match reason {
            Reason::Unreachable | Reason::Timeout | Reason::Cut => 0,
            Reason::Empty => 1,
            Reason::SiteError => 3,
            Reason::Refused => 4,
            Reason::RateLimit => 5,
            Reason::Check => 6,
            Reason::Login | Reason::Payment | Reason::Country => 7,
        },
        Failure::Katik(_) => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verdict::{Cause, Evidence, Stage};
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

    /// Follows a visit in which every attempt fails as listed, and returns the attempts and the one reported.
    fn follow(known: Option<Method>, passed: bool, findings: &[&Finding]) -> (Vec<Method>, Method) {
        let (mut route, first) = Route::start(known, passed);
        let mut tried = vec![first];
        for finding in findings {
            match route.next(finding, false) {
                Step::Try(method) => tried.push(method),
                Step::Finish(method) => return (tried, method),
            }
        }
        panic!("the visit went on after {tried:?}");
    }

    #[test]
    fn visits_take_the_expected_path() {
        let readable = Finding::Readable { paywall: false };
        let shell = failed(Reason::Empty, false, true);
        let refused = failed(Reason::Refused, true, false);
        let anubis = failed(Reason::Check, true, true);
        let login = failed(Reason::Login, false, false);
        let error = failed(Reason::SiteError, false, false);

        assert_eq!(follow(None, false, &[&readable]), (vec![CHROME], CHROME));
        assert_eq!(follow(None, false, &[&shell, &readable]), (vec![CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS));
        assert_eq!(follow(None, false, &[&refused, &readable]), (vec![CHROME, KATIK], KATIK));
        assert_eq!(follow(None, false, &[&login]), (vec![CHROME], CHROME));
        assert_eq!(follow(None, false, &[&refused, &login]), (vec![CHROME, KATIK], KATIK));
        // The check may clear, but only after the cheaper second identity failed as well.
        assert_eq!(
            follow(None, false, &[&anubis, &refused, &readable]),
            (vec![CHROME, KATIK, CHROME_SCRIPTS], CHROME_SCRIPTS)
        );
        // An error under Katik's own name says nothing about the check that Chrome got.
        assert_eq!(
            follow(None, false, &[&anubis, &error, &readable]),
            (vec![CHROME, KATIK, CHROME_SCRIPTS], CHROME_SCRIPTS)
        );
        // The first check says more than the refusal and the silence after it.
        assert_eq!(
            follow(None, false, &[&failed(Reason::Check, true, false), &refused]),
            (vec![CHROME, KATIK], CHROME)
        );
        // The page's own data requests were refused as Chrome.
        assert_eq!(
            follow(None, false, &[&shell, &refused, &shell, &readable]),
            (vec![CHROME, CHROME_SCRIPTS, KATIK, KATIK_SCRIPTS], KATIK_SCRIPTS)
        );
    }

    #[test]
    fn what_worked_before_comes_first() {
        let readable = Finding::Readable { paywall: false };
        let anubis = failed(Reason::Check, true, true);
        assert_eq!(follow(Some(KATIK), false, &[&readable]), (vec![KATIK], KATIK));
        assert_eq!(
            follow(Some(CHROME_SCRIPTS), false, &[&anubis, &readable]),
            (vec![CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS)
        );
        // Cookies from a passed check belong to Chrome.
        assert_eq!(follow(Some(KATIK), true, &[&readable]), (vec![CHROME], CHROME));
    }

    proptest! {
        #[test]
        fn every_visit_ends_without_repeating_itself(
            known in prop::option::of(prop::sample::select(vec![CHROME, KATIK, CHROME_SCRIPTS, KATIK_SCRIPTS])),
            passed: bool,
            hopes in prop::collection::vec((any::<bool>(), any::<bool>()), 4),
        ) {
            let findings: Vec<_> = hopes.iter().map(|(other, scripts)| failed(Reason::Check, *other, *scripts)).collect();
            let (tried, reported) = follow(known, passed, &findings.iter().collect::<Vec<_>>());
            prop_assert!(tried.contains(&reported));
            for (at, method) in tried.iter().enumerate() {
                prop_assert!(!tried[..at].contains(method));
                let fetch = Method { identity: method.identity, browser: false };
                prop_assert!(!method.browser || tried[..at].contains(&fetch));
            }
        }
    }
}
