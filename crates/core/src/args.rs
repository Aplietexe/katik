//! Tool inputs, validated before anything is contacted.
//!
//! `Err` from a `parse` rejects the whole call. An error inside `sources` or `queries` concerns that item alone.

use crate::reference::Reference;
use std::num::NonZeroUsize;
use url::Url;

/// An HTTP or HTTPS address with a host and without a user name or password.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Address(Url);

impl Address {
    pub fn parse(text: &str) -> Result<Self, String> {
        let url = Url::parse(text.trim()).map_err(|e| format!("This URL isn't valid: {e}."))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err("Katik opens only HTTP and HTTPS URLs.".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("Katik doesn't log in. Remove the user name and password from the URL.".into());
        }
        Ok(Self(url))
    }

    pub fn url(&self) -> &Url {
        &self.0
    }

    /// The page it leads to. Servers never see a fragment, and most only name a place on the page. Some sites name
    /// their pages in one, such as `#/a`.
    pub fn page(&self) -> Url {
        let mut url = self.0.clone();
        if url.fragment().is_some_and(|fragment| !fragment.starts_with(['/', '!'])) {
            url.set_fragment(None);
        }
        url
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Address(Address),
    Reference(Reference),
}

impl Source {
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.contains("://") {
            return Address::parse(text).map(Self::Address);
        }
        text.trim().parse().map(Self::Reference)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Format {
    #[default]
    Auto,
    Raw,
    Image,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Open {
    pub sources: Vec<Result<Source, String>>,
    pub max_lines: usize,
    pub format: Format,
    pub refresh: bool,
}

impl Open {
    pub fn parse(
        sources: &[String],
        max_lines: Option<i64>,
        format: Option<Format>,
        refresh: Option<bool>,
    ) -> Result<Self, String> {
        Ok(Self {
            sources: parse_sources(sources)?,
            max_lines: match max_lines {
                None => 200,
                Some(n) => usize::try_from(n)
                    .ok()
                    .and_then(NonZeroUsize::new)
                    .ok_or("max_lines must be a positive integer.")?
                    .get(),
            },
            format: format.unwrap_or_default(),
            refresh: refresh.unwrap_or(false),
        })
    }
}

/// Lower-case host names. A name covers its subdomains.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum Sites {
    #[default]
    All,
    Only(Vec<String>),
    Except(Vec<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Search {
    pub queries: Vec<Result<String, String>>,
    pub sites: Sites,
    pub max_age_days: Option<u32>,
}

impl Search {
    pub fn parse(
        queries: &[String],
        domains: Option<Vec<String>>,
        exclude_domains: Option<Vec<String>>,
        max_age_days: Option<i64>,
    ) -> Result<Self, String> {
        count(queries, 4, "queries")?;
        Ok(Self {
            queries: queries.iter().map(|q| parse_query(q)).collect(),
            sites: match (domains.filter(|d| !d.is_empty()), exclude_domains.filter(|d| !d.is_empty())) {
                (None, None) => Sites::All,
                (Some(only), None) => Sites::Only(only.iter().map(|d| parse_domain(d)).collect::<Result<_, _>>()?),
                (None, Some(except)) => {
                    Sites::Except(except.iter().map(|d| parse_domain(d)).collect::<Result<_, _>>()?)
                }
                (Some(_), Some(_)) => return Err("Use either domains or exclude_domains, not both.".into()),
            },
            max_age_days: max_age_days
                .map(|n| u32::try_from(n).ok().filter(|n| *n > 0).ok_or("max_age_days must be a positive integer."))
                .transpose()?,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum What {
    Patterns(Vec<String>),
    Question(String),
}

#[derive(Debug, PartialEq, Eq)]
pub struct Find {
    pub sources: Vec<Result<Source, String>>,
    pub what: What,
}

impl Find {
    pub fn parse(sources: &[String], patterns: Option<Vec<String>>, question: Option<String>) -> Result<Self, String> {
        let what = match (patterns, question) {
            (Some(patterns), None) => {
                count(&patterns, 8, "patterns")?;
                if patterns.iter().any(|p| p.trim().is_empty()) {
                    return Err("Patterns can't be empty.".into());
                }
                What::Patterns(patterns)
            }
            (None, Some(question)) if !question.trim().is_empty() => What::Question(question),
            (None, Some(_)) => return Err("The question can't be empty.".into()),
            _ => return Err("Pass exactly one of patterns and question.".into()),
        };
        Ok(Self { sources: parse_sources(sources)?, what })
    }
}

fn parse_sources(sources: &[String]) -> Result<Vec<Result<Source, String>>, String> {
    count(sources, 4, "sources")?;
    Ok(sources.iter().map(|s| Source::parse(s)).collect())
}

fn count(items: &[String], most: usize, name: &str) -> Result<(), String> {
    if (1..=most).contains(&items.len()) { Ok(()) } else { Err(format!("Pass one to {most} {name}.")) }
}

/// Brave refuses longer queries.
fn parse_query(query: &str) -> Result<String, String> {
    let (characters, words) = (query.chars().count(), query.split_whitespace().count());
    if words == 0 {
        return Err("The query is empty.".into());
    }
    if characters > 600 || words > 75 {
        return Err(format!(
            "The query has {characters} characters and {words} words. The most Katik can send is 600 characters and 75 words."
        ));
    }
    Ok(query.to_owned())
}

fn parse_domain(domain: &str) -> Result<String, String> {
    let host = domain.trim().trim_start_matches("*.").trim_end_matches('.');
    let name = |url: Url| url.domain().filter(|name| url.as_str() == format!("https://{name}/")).map(str::to_owned);
    let found = Url::parse(&format!("https://{host}/")).ok().and_then(name);
    found.ok_or_else(|| "Write each domain as a host name, such as example.org.".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn one_bad_source_does_not_reject_the_call() {
        let open =
            Open::parse(&strings(&["https://example.org/a", "ftp://example.org", "p4-k7qm:L2"]), None, None, None)
                .expect("a valid call");
        assert_eq!(open.sources.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, false, true]);
        assert_eq!((open.max_lines, open.format, open.refresh), (200, Format::Auto, false));
    }

    #[test]
    fn shared_options_reject_the_call() {
        let one = strings(&["https://example.org"]);
        assert!(Open::parse(&[], None, None, None).is_err());
        assert!(Open::parse(&strings(&["a"; 5]), None, None, None).is_err());
        assert!(Open::parse(&one, Some(0), None, None).is_err());
        assert!(Search::parse(&strings(&["q"]), Some(strings(&["a.org"])), Some(strings(&["b.org"])), None).is_err());
        assert!(Search::parse(&strings(&["q"]), None, None, Some(-1)).is_err());
        for bad in ["a.org/path", "a.org:8080", "a.org?b=c", "a.org#b", "user@a.org", ":secret@a.org", "10.0.0.1", ""] {
            assert!(Search::parse(&strings(&["q"]), Some(strings(&[bad])), None, None).is_err(), "{bad}");
        }
        assert!(Find::parse(&one, None, None).is_err());
        assert!(Find::parse(&one, Some(strings(&["a"])), Some("b".into())).is_err());
        assert!(Find::parse(&one, Some(strings(&["a", " "])), None).is_err());
        assert!(Find::parse(&one, Some(strings(&["a"; 9])), None).is_err());
    }

    #[test]
    fn long_queries_fail_alone() {
        let search = Search::parse(
            &[vec!["é"; 75].join(" "), vec!["a"; 76].join(" "), "é".repeat(600), "é".repeat(601)],
            Some(strings(&["Example.ORG", "*.bücher.example"])),
            None,
            Some(30),
        )
        .expect("a valid call");
        assert_eq!(search.queries.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, false, true, false]);
        assert_eq!(search.sites, Sites::Only(strings(&["example.org", "xn--bcher-kva.example"])));
    }

    #[test]
    fn addresses_with_credentials_are_refused() {
        for bad in
            ["https://user@example.org", "https://u:p@example.org", "file:///etc/passwd", "https://", "http://[::1"]
        {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
    }
}
