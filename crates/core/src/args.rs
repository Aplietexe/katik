//! `Err` from a `parse` rejects the whole call. An error inside `sources` or `queries` concerns that item alone.

use crate::reference::Reference;
use url::{Host, Url};

/// A source or a query as the caller wrote it, or what's wrong with it.
pub type Item = Result<String, String>;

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

    /// The page it leads to, without the name of a place on it.
    pub fn page(&self) -> Url {
        let mut url = self.0.clone();
        if !url.fragment().is_some_and(names_page) {
            url.set_fragment(None);
        }
        url
    }
}

/// Does what follows the `#` of an address name a page, as in `#/docs`, `#!docs` or `#gid=7` for a sheet on Google
/// Sheets, or only a place on one?
pub fn names_page(fragment: &str) -> bool {
    fragment.starts_with(['/', '!']) || fragment.starts_with("gid=")
}

pub const MAX_SOURCES: usize = 4;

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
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
    pub fn parse(sources: Vec<Item>, max_lines: Option<i64>, format: Format, refresh: bool) -> Result<Self, String> {
        Ok(Self {
            sources: parse_sources(sources)?,
            max_lines: match max_lines {
                None => 200,
                Some(n) => usize::try_from(n).ok().filter(|n| *n > 0).ok_or("max_lines must be a positive integer.")?,
            },
            format,
            refresh,
        })
    }
}

/// Lower-case host names. A name covers its subdomains.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sites {
    All,
    Only(Vec<String>),
    Except(Vec<String>),
}

pub const MAX_QUERIES: usize = 4;

#[derive(Debug, PartialEq, Eq)]
pub struct Search {
    pub queries: Vec<Result<String, String>>,
    pub sites: Sites,
    pub max_age_days: Option<u32>,
}

impl Search {
    pub fn parse(
        queries: Vec<Item>,
        domains: Option<Vec<String>>,
        exclude_domains: Option<Vec<String>>,
        max_age_days: Option<i64>,
    ) -> Result<Self, String> {
        count(&queries, MAX_QUERIES, "queries")?;
        Ok(Self {
            queries: queries.into_iter().map(|query| parse_query(query?)).collect(),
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

pub const MAX_PATTERNS: usize = 8;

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
    pub fn parse(sources: Vec<Item>, patterns: Option<Vec<String>>, question: Option<String>) -> Result<Self, String> {
        let what = match (patterns, question) {
            (Some(patterns), None) => {
                count(&patterns, MAX_PATTERNS, "patterns")?;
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

fn parse_sources(sources: Vec<Item>) -> Result<Vec<Result<Source, String>>, String> {
    count(&sources, MAX_SOURCES, "sources")?;
    Ok(sources.into_iter().map(|source| Source::parse(&source?)).collect())
}

fn count<T>(items: &[T], most: usize, name: &str) -> Result<(), String> {
    if (1..=most).contains(&items.len()) { Ok(()) } else { Err(format!("Pass one to {most} {name}.")) }
}

/// Brave refuses longer queries.
fn parse_query(query: String) -> Result<String, String> {
    let (characters, words) = (query.chars().count(), query.split_whitespace().count());
    if words == 0 {
        return Err("The query is empty.".into());
    }
    if characters > 600 || words > 75 {
        return Err(format!(
            "The query has {characters} characters and {words} words. The most Katik can send is 600 characters and 75 words."
        ));
    }
    Ok(query)
}

fn parse_domain(domain: &str) -> Result<String, String> {
    let is_label = |label: &str| {
        !label.is_empty() && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    };
    match Host::parse(domain.trim().trim_start_matches("*.").trim_end_matches('.')) {
        Ok(Host::Domain(name)) if name.split('.').all(is_label) => Ok(name),
        _ => Err("Write each domain as a host name, such as example.org.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn long_queries_fail_alone() {
        let search = Search::parse(
            [vec!["é"; 75].join(" "), vec!["a"; 76].join(" "), "é".repeat(600), "é".repeat(601)].map(Ok).into(),
            Some(strings(&["Example.ORG", "*.bücher.example"])),
            None,
            Some(30),
        )
        .expect("a valid call");
        assert_eq!(search.queries.iter().map(Result::is_ok).collect::<Vec<_>>(), [true, false, true, false]);
        assert_eq!(search.sites, Sites::Only(strings(&["example.org", "xn--bcher-kva.example"])));
    }
}
