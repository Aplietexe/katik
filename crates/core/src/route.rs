use crate::judge::Judgment;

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

/// An attempt and what Katik takes its response for. None if nothing arrived.
pub type Tried = (Method, Option<Judgment>);

/// The next attempt after those in `tried`, or None if nothing could still help. A visit starts by fetching the page as
/// the identity in `known`, which is what opened this host before.
pub fn next(known: Method, tried: &[Tried]) -> Option<Method> {
    let (last, judged) = *tried.last()?;
    let scripts = |identity| Method { identity, browser: true };
    if judged.is_some_and(|judged| !judged.is_block) {
        return is_partial(&(last, judged)).then_some(scripts(last.identity));
    }
    let could_help = |method: &Method| {
        let is_new = tried.iter().all(|(tried, _)| tried != method);
        let has_scripts_to_run =
            |(tried, judged): &Tried| tried.identity == method.identity && judged.is_some_and(|it| it.needs_scripts);
        is_new && (!method.browser || tried.iter().any(has_scripts_to_run))
    };
    let other = match last.identity {
        Identity::Chrome => Identity::Katik,
        Identity::Katik => Identity::Chrome,
    };
    let cheaper = Method { identity: other, browser: false };
    [known, cheaper, scripts(Identity::Chrome), scripts(Identity::Katik)].into_iter().find(could_help)
}

/// Is this a page whose scripts Katik would still run?
pub fn is_partial((method, judged): &Tried) -> bool {
    !method.browser && judged.is_some_and(|judged| !judged.is_block && judged.needs_scripts)
}

/// The attempt to return, counting from zero. What the scripts made of a page replaces it. Of the attempts that brought as
/// much, it's the one as Chrome, since that's how a person would visit the site.
pub fn best(tried: &[Tried]) -> usize {
    let is_replaced = |(fetch, _): &Tried| {
        let scripts = Method { browser: true, ..*fetch };
        !fetch.browser && tried.iter().any(|(method, judged)| *method == scripts && judged.is_some())
    };
    let brought = |attempt: &Tried| match attempt.1 {
        None => 0,
        Some(judged) if judged.is_block => 1,
        Some(_) if is_partial(attempt) => 2,
        Some(_) => 3,
    };
    let rank = |at: &usize| {
        let attempt = &tried[*at];
        (!is_replaced(attempt), brought(attempt), attempt.0.identity == Identity::Chrome)
    };
    (0..tried.len()).max_by_key(rank).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const CHROME: Method = USUAL;
    const KATIK: Method = Method { identity: Identity::Katik, browser: false };
    const CHROME_SCRIPTS: Method = Method { identity: Identity::Chrome, browser: true };
    const KATIK_SCRIPTS: Method = Method { identity: Identity::Katik, browser: true };

    const PAGE: Option<Judgment> = Some(Judgment { is_block: false, needs_scripts: false });
    const SHORT: Option<Judgment> = Some(Judgment { is_block: false, needs_scripts: true });
    const REFUSED: Option<Judgment> = Some(Judgment { is_block: true, needs_scripts: false });
    const ANUBIS: Option<Judgment> = Some(Judgment { is_block: true, needs_scripts: true });

    fn follow(known: Method, outcomes: &[Option<Judgment>]) -> (Vec<Method>, Method) {
        let mut tried = Vec::new();
        let mut method = Some(Method { browser: false, ..known });
        for judged in outcomes {
            tried.push((method.expect("another attempt"), *judged));
            method = next(known, &tried);
        }
        assert_eq!(method, None, "The visit goes on after {tried:?}.");
        (tried.iter().map(|(method, _)| *method).collect(), tried[best(&tried)].0)
    }

    #[test]
    fn visits_take_the_expected_path() {
        let all = [CHROME, KATIK, CHROME_SCRIPTS, KATIK_SCRIPTS];
        for (case, known, outcomes, attempts, returned) in [
            ("the page arrives at once", CHROME, &[PAGE][..], &all[..1], CHROME),
            ("scripts may add to a short page", CHROME, &[SHORT, PAGE], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("the page is short by nature", CHROME, &[SHORT, SHORT], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
            ("the site refuses Chrome alone", CHROME, &[REFUSED, PAGE], &all[..2], KATIK),
            ("the site refuses both", CHROME, &[REFUSED, REFUSED], &all[..2], CHROME),
            ("nothing arrives", CHROME, &[None, None], &all[..2], CHROME),
            ("a block says more than nothing", CHROME, &[None, REFUSED], &all[..2], KATIK),
            ("the other identity is cheaper than a check", CHROME, &[ANUBIS, REFUSED, PAGE], &all[..3], CHROME_SCRIPTS),
            (
                "the other identity gets a short page",
                CHROME,
                &[ANUBIS, SHORT, PAGE],
                &[CHROME, KATIK, KATIK_SCRIPTS],
                KATIK_SCRIPTS,
            ),
            (
                "the page's own requests for data are refused as Chrome",
                CHROME,
                &[SHORT, REFUSED, SHORT, PAGE],
                &[CHROME, CHROME_SCRIPTS, KATIK, KATIK_SCRIPTS],
                KATIK_SCRIPTS,
            ),
            (
                "the page's own requests for data are refused every time",
                CHROME,
                &[SHORT, REFUSED, SHORT, REFUSED],
                &[CHROME, CHROME_SCRIPTS, KATIK, KATIK_SCRIPTS],
                CHROME_SCRIPTS,
            ),
            ("the browser breaks down", CHROME, &[SHORT, None, REFUSED], &[CHROME, CHROME_SCRIPTS, KATIK], CHROME),
            ("Katik's name worked before", KATIK, &[PAGE], &[KATIK], KATIK),
            ("the check cleared before", CHROME_SCRIPTS, &[ANUBIS, PAGE], &[CHROME, CHROME_SCRIPTS], CHROME_SCRIPTS),
        ] {
            assert_eq!(follow(known, outcomes), (attempts.to_vec(), returned), "{case}");
        }
    }

    proptest! {
        #[test]
        fn every_visit_ends_without_repeating_itself(
            known in prop::sample::select(vec![CHROME, KATIK, CHROME_SCRIPTS, KATIK_SCRIPTS]),
            outcomes in prop::collection::vec(prop::sample::select(vec![None, PAGE, SHORT, REFUSED, ANUBIS]), 4),
        ) {
            let mut tried = vec![(Method { browser: false, ..known }, outcomes[0])];
            while let Some(method) = next(known, &tried) {
                prop_assert!(tried.len() < 4, "a fifth attempt");
                tried.push((method, outcomes[tried.len()]));
            }
            for (at, (method, _)) in tried.iter().enumerate() {
                let before: Vec<Method> = tried[..at].iter().map(|(method, _)| *method).collect();
                prop_assert!(!before.contains(method));
                let fetch = Method { browser: false, ..*method };
                prop_assert!(!method.browser || before.contains(&fetch));
            }
            let is_page = |(_, judged): &Tried| judged.is_some_and(|judged| !judged.is_block);
            let is_whole_page = |attempt: &Tried| is_page(attempt) && !is_partial(attempt);
            let returned = &tried[best(&tried)];
            prop_assert_eq!(is_whole_page(returned), tried.iter().any(is_whole_page));
            prop_assert!(returned.1.is_some() || tried.iter().all(|(_, judged)| judged.is_none()));
        }
    }
}
