//! Merges the hits of two providers and reads their dates.

use crate::{
    args::{Address, Sites},
    listing::Remote,
    matching,
};
use jiff::ToSpan;
pub use jiff::civil::Date;
use percent_encoding::percent_decode_str;
use std::{collections::HashMap, fmt};
use url::Url;

/// When a page was published or updated, give or take some days.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct When {
    pub day: Date,
    /// Zero if the day is exact.
    pub margin: u16,
}

#[derive(Clone, Debug)]
pub struct Hit {
    pub address: Address,
    pub title: Remote,
    /// At most two, publication and update. None if no provider knows.
    pub dates: Vec<When>,
    pub excerpts: Vec<Remote>,
}

/// One list of what both providers found, each page once. Hits alternate, starting with the first list. A hit outside
/// `sites` or known to be older than `oldest` is left out. With `oldest`, hits without a date come last.
pub fn merge(first: Vec<Hit>, second: Vec<Hit>, sites: &Sites, oldest: Option<Date>) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    let mut known: HashMap<String, usize> = HashMap::new();
    for hit in alternate(first, second).filter(|hit| allows(sites, &hit.address)) {
        let at = *known.entry(page(hit.address.url())).or_insert(hits.len());
        match hits.get_mut(at) {
            Some(same) => same.absorb(hit),
            None => hits.push(hit),
        }
    }
    for hit in &mut hits {
        hit.excerpts = distinct(std::mem::take(&mut hit.excerpts));
        hit.dates = settle(std::mem::take(&mut hit.dates));
    }
    if let Some(oldest) = oldest {
        hits.retain(|hit| hit.dates.iter().map(When::latest).max().is_none_or(|latest| latest >= oldest));
        hits.sort_by_key(|hit| hit.dates.is_empty());
    }
    hits
}

impl Hit {
    fn absorb(&mut self, other: Hit) {
        // Cut titles and stand-ins such as "Redirect" are shorter than the real one.
        if other.title.unmarked().len() > self.title.unmarked().len() {
            self.title = other.title;
        }
        self.dates.extend(other.dates);
        self.excerpts = alternate(std::mem::take(&mut self.excerpts), other.excerpts).collect();
    }
}

impl When {
    fn latest(&self) -> Date {
        self.day.saturating_add(i32::from(self.margin).days())
    }

    fn earliest(&self) -> Date {
        self.day.saturating_sub(i32::from(self.margin).days())
    }
}

impl fmt::Display for When {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}", if self.margin == 0 { "" } else { "about " }, self.day)
    }
}

fn alternate<T>(first: Vec<T>, second: Vec<T>) -> impl Iterator<Item = T> {
    let (mut first, mut second) = (first.into_iter(), second.into_iter());
    let mut turn = false;
    std::iter::from_fn(move || {
        turn = !turn;
        if turn { first.next().or_else(|| second.next()) } else { second.next().or_else(|| first.next()) }
    })
}

fn allows(sites: &Sites, address: &Address) -> bool {
    let host = address.url().host_str().unwrap_or_default().trim_end_matches('.');
    let within =
        |site: &String| host.strip_suffix(site.as_str()).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'));
    match sites {
        Sites::All => true,
        Sites::Only(only) => only.iter().any(within),
        Sites::Except(except) => !except.iter().any(within),
    }
}

/// The address without what rarely changes the page.
fn page(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default().trim_end_matches('.');
    let host = host.strip_prefix("www.").unwrap_or(host);
    let path = percent_decode_str(url.path()).decode_utf8_lossy();
    let path = path.strip_suffix(".html").unwrap_or(&path);
    let path = path.strip_suffix("/index").unwrap_or(path).trim_end_matches('/');
    // LinkedIn adds `trk`, AMP pages add `amp_ga`, and Medium adds `source=post_page-…`.
    let tracking = |name: &str, value: &str| {
        name.starts_with("utm_")
            || ["gclid", "fbclid", "msclkid", "srsltid", "mc_cid", "mc_eid", "trk", "amp_ga"].contains(&name)
            || name == "source" && value.starts_with("post_page-")
    };
    let query: Vec<_> = url.query_pairs().filter(|(name, value)| !tracking(name, value)).collect();
    // Some sites keep the page in a fragment such as `#/a`.
    let fragment = url.fragment().filter(|fragment| fragment.starts_with(['/', '!']));
    format!("{host} {:?} {path} {query:?} {fragment:?}", url.port())
}

/// Drops excerpts that another one repeats.
fn distinct(excerpts: Vec<Remote>) -> Vec<Remote> {
    let texts: Vec<_> = excerpts.iter().map(|excerpt| matching::essence(excerpt.unmarked())).collect();
    let repeated = |at: usize| {
        let same = |(other, text): (usize, &String)| {
            other != at && text.contains(&texts[at]) && (text.len() > texts[at].len() || other < at)
        };
        texts.iter().enumerate().any(same)
    };
    let kept: Vec<_> = (0..texts.len()).map(|at| !repeated(at) && !texts[at].is_empty()).collect();
    excerpts.into_iter().zip(kept).filter_map(|(excerpt, kept)| kept.then_some(excerpt)).collect()
}

/// The first and the last of the dates. Two that agree within their margins are one, and the more exact one stays.
fn settle(mut dates: Vec<When>) -> Vec<When> {
    dates.sort();
    let mut settled: Vec<When> = Vec::new();
    for date in dates {
        match settled.last_mut() {
            Some(last) if last.latest() >= date.earliest() => *last = std::cmp::min_by_key(*last, date, |d| d.margin),
            _ => settled.push(date),
        }
    }
    if settled.len() > 2 {
        settled.drain(1..settled.len() - 1);
    }
    settled
}

/// Splits an excerpt from OpenAI into the page's publication date and its text. It starts with a marker such as
/// `【turn0search0】 [wordlim: 200] Published: 4.6 years ago; Crawled: 2 weeks ago; `, with characters for private use in
/// place of the brackets. OpenAI doesn't document it, so an unknown form stays as it is.
pub fn split_marker(excerpt: &str, today: Date) -> (Option<When>, &str) {
    let marker = excerpt.strip_prefix('\u{e200}').and_then(|rest| rest.split_once("\u{e201} [wordlim: "));
    let Some((_, mut rest)) = marker.and_then(|(_, rest)| rest.split_once(']')) else { return (None, excerpt) };
    let mut age = |name| {
        let (words, after) = rest.trim_start().strip_prefix(name)?.split_once(';')?;
        let when = approximate(words, today)?;
        rest = after;
        Some(when)
    };
    let published = age("Published: ");
    age("Crawled: ");
    (published, rest)
}

/// Reads an age such as `3.0 years ago` or `last month`.
fn approximate(words: &str, today: Date) -> Option<When> {
    let words: Vec<&str> = words.split_whitespace().collect();
    let (number, unit) = match words[..] {
        ["today"] => ("0", "day"),
        ["yesterday"] => ("1", "day"),
        ["last", unit] => ("1", unit),
        [number, unit, "ago"] => (number, unit.trim_end_matches('s')),
        _ => return None,
    };
    let (whole, tenth) = number.split_once('.').unwrap_or((number, "0"));
    let tenths = i32::from(whole.parse::<u16>().ok()?) * 10 + tenth.parse::<i32>().ok().filter(|_| tenth.len() == 1)?;
    // Years are rounded to a tenth. Months and weeks count whole ones, so half of one is missing on average.
    let (days, margin) = match unit {
        "year" => (tenths * 3_653 / 100, 22),
        "month" => ((tenths + 5) * 304 / 100, 20),
        "week" => ((tenths + 5) * 7 / 10, 5),
        "day" => (tenths / 10, 1),
        "hour" | "minute" => (0, 1),
        _ => return None,
    };
    Some(When { day: today.checked_sub(days.days()).ok()?, margin })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::{option, prelude::*, sample::select};
    use std::collections::BTreeSet;

    fn day(text: &str) -> Date {
        text.parse().expect("a date")
    }

    fn hit(address: &str, title: &str, dates: &[When], excerpts: &[&str]) -> Hit {
        Hit {
            address: Address::parse(address).expect("an address"),
            title: Remote::new(title),
            dates: dates.to_vec(),
            excerpts: excerpts.iter().map(|text| Remote::new(text)).collect(),
        }
    }

    fn exact(text: &str) -> When {
        When { day: day(text), margin: 0 }
    }

    #[test]
    fn a_page_both_found_keeps_what_each_knows() {
        let about = When { day: day("2023-12-26"), margin: 22 };
        let first = vec![
            hit("https://blog.example/a/", "Announcing async", &[about], &["`async fn` is stable.", "Only here."]),
            hit(
                "https://blog.example/a/index.html",
                "Announcing async",
                &[about],
                &["`async fn` is stable.", "Only here."],
            ),
            hit("https://store.example/rust", "Rust", &[When { day: day("2018-02-06"), margin: 22 }], &["A game"]),
        ];
        let second = vec![
            hit(
                "http://www.blog.example/a?utm_source=x#top",
                "Redirect",
                &[exact("2023-12-21")],
                &["Now async FN is stable. Really."],
            ),
            hit("https://store.example/rust#/reviews", "Reviews", &[], &[]),
            hit("https://store.example/rust", "Rust", &[exact("2026-12-25")], &["-50%", "50%"]),
        ];
        let hits = merge(first, second, &Sites::All, None);
        let told: Vec<_> = hits
            .iter()
            .map(|hit| {
                let excerpts: Vec<_> = hit.excerpts.iter().map(Remote::unmarked).collect();
                (
                    hit.address.url().as_str(),
                    hit.title.unmarked(),
                    hit.dates.iter().map(When::to_string).collect::<Vec<_>>().join(", "),
                    excerpts,
                )
            })
            .collect();
        assert_eq!(
            told,
            [
                (
                    "https://blog.example/a/",
                    "Announcing async",
                    "2023-12-21".into(),
                    vec!["Now async FN is stable. Really.", "Only here."]
                ),
                ("https://store.example/rust#/reviews", "Reviews", String::new(), vec![]),
                ("https://store.example/rust", "Rust", "about 2018-02-06, 2026-12-25".into(), vec!["A game", "-50%"]),
            ]
        );
    }

    #[test]
    fn markers_give_a_date_and_leave_the_text() {
        let today = day("2026-12-26");
        let mark = "\u{e200}cite\u{e202}turn96search2\u{e201} [wordlim: 200]";
        for (fields, exact) in [
            (" Published: 3.0 years ago; Crawled: 4 weeks ago;", Some("2023-12-21")),
            (" Published: 7 months ago; Crawled: last week;", Some("2026-05-04")),
            (" Published: last month;", Some("2026-10-29")),
            (" Published: 2 weeks ago; Crawled: today;", Some("2026-12-06")),
            (" Published: yesterday; Crawled: today;", Some("2026-12-26")),
            (" Crawled: 2.9 years ago;", None),
            ("", None),
        ] {
            let excerpt = format!("{mark}{fields} Published: by Penguin; 1998");
            let (when, text) = split_marker(&excerpt, today);
            assert_eq!(text, " Published: by Penguin; 1998", "{fields}");
            assert_eq!(when.is_some(), exact.is_some(), "{fields}");
            if let (Some(when), Some(exact)) = (when, exact.map(day)) {
                assert!(when.earliest() <= exact && exact <= when.latest(), "{fields} {when:?}");
            }
        }
        for unknown in ["Published: 3 days ago; x", "\u{e200}cite\u{e201} Published: today; x"] {
            assert_eq!(split_marker(unknown, today), (None, unknown));
        }
    }

    const PAGES: [(&str, &[&str]); 5] = [
        (
            "example.org",
            &[
                "https://example.org/a",
                "http://www.example.org/a/",
                "https://example.org/%61?fbclid=1#top",
                "https://example.org./a?source=post_page-----9db8#page=2",
            ],
        ),
        (
            "example.org",
            &[
                "https://example.org/a?b=1",
                "https://www.example.org/a/?b=1&utm_medium=y",
                "https://example.org/a?trk=public_post&b=1&amp_ga=1.5",
            ],
        ),
        (
            "docs.example.org",
            &[
                "https://docs.example.org/a",
                "https://docs.example.org/a/index.html#x",
                "https://docs.example.org/a.html",
            ],
        ),
        ("notexample.org", &["https://notexample.org/#/a", "https://notexample.org#/a"]),
        ("example.org.evil.test", &["https://example.org.evil.test/", "https://example.org.evil.test?gclid=z"]),
    ];

    /// A page, one of its addresses, and the days since its date and their margin.
    type Found = (usize, usize, Option<(i32, u16)>);

    fn found() -> impl Strategy<Value = Vec<Found>> {
        prop::collection::vec((0..PAGES.len(), 0..4usize, option::of((0..90i32, select(vec![0u16, 5, 20])))), 0..12)
    }

    proptest! {
        #[test]
        fn no_page_is_lost_repeated_or_let_through(
            lists in [found(), found()],
            sites in select(vec![
                Sites::All,
                Sites::Only(vec!["example.org".into()]),
                Sites::Except(vec!["docs.example.org".into(), "evil.test".into()]),
            ]),
            limit in option::of(1..60i32),
        ) {
            let today = day("2026-12-30");
            let [first, second] = lists.clone().map(|list| {
                list.iter().enumerate().map(|(at, (page, way, date))| {
                    let dates: Vec<_> = date.iter().map(|(age, margin)| When { day: today.saturating_sub(age.days()), margin: *margin }).collect();
                    hit(PAGES[*page].1[way % PAGES[*page].1.len()], "title", &dates, &[&format!("p{page} n{at} m{}", dates.len())])
                }).collect::<Vec<_>>()
            });
            let merged = merge(first, second, &sites, limit.map(|limit| today.saturating_sub(limit.days())));

            // Worked out from the ages: which pages may appear, in the order in which they were first found.
            let host_allowed = |page: usize| match (&sites, page) {
                (Sites::All, _) => true,
                (Sites::Only(_), page) => page <= 2,
                (Sites::Except(_), page) => page != 2 && page != 4,
            };
            let mut order = Vec::new();
            for at in 0..12 {
                order.extend(lists.iter().filter_map(|list| list.get(at)).map(|(page, ..)| *page));
            }
            let mut seen = BTreeSet::new();
            order.retain(|page| host_allowed(*page) && seen.insert(*page));
            let youngest = |page: &usize| {
                lists.iter().flatten().filter(|(p, ..)| p == page).filter_map(|(.., date)| *date).map(|(age, margin)| age - i32::from(margin)).min()
            };
            let dated = |page: &usize| youngest(page).is_some();
            if let Some(limit) = limit {
                // An exact date can settle a vague one, so a page near the limit may go either way.
                let shown: Vec<usize> = merged.iter().map(page_of).collect();
                prop_assert!(order.iter().all(|page| shown.contains(page) || youngest(page).is_some_and(|age| age > limit - 40)));
                prop_assert!(shown.iter().all(|page| youngest(page).is_none_or(|age| age <= limit)));
                order.retain(|page| shown.contains(page));
                order.sort_by_key(|page| !dated(page));
            }
            prop_assert_eq!(merged.iter().map(page_of).collect::<Vec<_>>(), order);
            for hit in &merged {
                let page = page_of(hit);
                let texts: BTreeSet<_> = hit.excerpts.iter().map(|e| e.unmarked().to_owned()).collect();
                let given: BTreeSet<_> = lists.iter().flat_map(|list| list.iter().enumerate()).filter(|(_, (p, ..))| *p == page)
                    .map(|(at, (_, _, date))| format!("p{page} n{at} m{}", usize::from(date.is_some()))).collect();
                prop_assert_eq!(hit.excerpts.len(), texts.len());
                prop_assert_eq!(texts, given);
                prop_assert_eq!(hit.dates.is_empty(), !dated(&page));
            }
        }
    }

    fn page_of(hit: &Hit) -> usize {
        let address = hit.address.url().as_str();
        let same = |ways: &&str| Address::parse(ways).is_ok_and(|way| way.url().as_str() == address);
        PAGES.iter().position(|(_, ways)| ways.iter().any(same)).expect("a known page")
    }
}
