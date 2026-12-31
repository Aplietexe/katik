//! What an address says about the page behind it.

use super::Page;
use percent_encoding::percent_decode_str;
use std::collections::HashSet;
use url::{Url, form_urlencoded};

fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

/// Does an address keep the requested one for later? Those of checks do.
fn is_detour(address: &Url, requested: &Url) -> bool {
    let path = |url: &Url| url.path().trim_end_matches('/').to_owned();
    let hosts = [host(address), host(requested)];
    address.query() != requested.query()
        && address.query_pairs().filter(|(_, value)| value.contains('/')).any(|(_, value)| {
            address.join(&value).is_ok_and(|later| path(&later) == path(requested) && hosts.contains(&host(&later)))
        })
}

/// Is this the address of a check? The words of an article's address can sound like one unless it's a detour.
pub(super) fn is_check(address: &Url, requested: &Url) -> bool {
    let path = address.path().to_ascii_lowercase();
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let name = last.split('.').next().unwrap_or_default();
    matches!(name, "authwall" | "challenge" | "nocookies") && !requested.path().to_ascii_lowercase().contains(name)
        || ["challenge", "robot", "verify"].iter().any(|word| path.contains(word)) && is_detour(address, requested)
}

/// Is this the login that Instagram and Facebook show to visitors they suspect, in place of a page anybody can read?
pub(super) fn is_login_for_suspects(address: &Url, requested: &Url) -> bool {
    matches!(host(address), "instagram.com" | "facebook.com")
        && address.path().contains("/login")
        && is_detour(address, requested)
}

/// Does an address hold a search that its page doesn't repeat? The server would have, so only scripts can still search.
pub(super) fn ignores_search(address: &Url, page: &Page) -> bool {
    let (path, fields) = (Text::new([&decode(address.path())]), Text::new([&page.fields]));
    let named = Text::new([&page.title, &page.headings]);
    // The page about `String` has the word in its title before anybody searches for it.
    searched(address).iter().any(|word| !fields.holds(word) && (path.holds(word) || !named.holds(word)))
}

/// Does an address name a place that its page doesn't have, as in `#feat=flexbox`? No server learns of it, so only scripts
/// can make something of it. After `:~:` comes a text to look for.
pub(super) fn lacks_place(address: &Url, page: &Page) -> bool {
    let place = address.fragment().and_then(|fragment| fragment.split(":~:").next()).unwrap_or_default();
    !page.code.contains(&*percent_decode_str(place).decode_utf8_lossy())
}

/// Does the page miss most of what its address searches for? Its title and its search field repeat every search.
pub(super) fn lacks_results(address: &Url, page: &Page) -> bool {
    let (searched, results) = (telling(searched(address)), Text::new([&page.text]));
    2 * searched.iter().filter(|word| results.mentions(word)).count() < searched.len()
}

/// What a person typed into the search form of the site.
fn searched(url: &Url) -> Vec<String> {
    const FIELDS: [&str; 7] = ["q", "query", "search", "keyword", "keywords", "term", "terms"];
    let typed = url.query_pairs().filter(|(name, value)| {
        let name = name.to_ascii_lowercase();
        // WordPress searches with it. On other sites it says where a visitor comes from, as in Substack's `?s=r`, or
        // holds a session, as in `?s=823889b656928620d2e9aa37eb4e0940`.
        FIELDS.contains(&&*name) || name == "s" && runs(value).any(|run| is_word(&run))
    });
    let typed = typed.filter(|(_, value)| !value.trim().is_empty());
    let words = typed.flat_map(|(_, value)| match runs(&value).collect::<Vec<_>>() {
        // Signs such as `()` are never found among the words of a page.
        none if none.is_empty() => vec![value.into_owned()],
        words => words,
    });
    words.collect()
}

/// The words of a search that a page about it uses. Short ones such as "the" are everywhere, so they count only by
/// themselves, as in a search for `zip`. Numbers and words of one or two letters never do.
fn telling(searched: Vec<String>) -> Vec<String> {
    let words = searched.into_iter().filter(|run| run.contains(char::is_alphabetic));
    let (long, short): (Vec<_>, Vec<_>) = words.partition(|run| run.chars().count() >= 4);
    if long.is_empty() { short.into_iter().filter(|run| run.is_ascii() && run.len() == 3).collect() } else { long }
}

/// Does a title name what the address names? A single word of it can be the name of a whole section, such as "forum",
/// and a number needs another word, unlike in "[40076001] - Chromium".
pub(super) fn is_named_by(requested: &Url, title: &str) -> bool {
    let path = segments(requested).join(" ");
    let text = Text::new([title]);
    let (asked_words, asked_codes) = (name(requested), codes(&path).collect::<HashSet<_>>());
    let mentioned = |asked: &HashSet<String>| asked.iter().filter(|word| text.mentions(word)).count();
    let (named_words, named_codes) = (mentioned(&asked_words), mentioned(&asked_codes));
    let has_words = || !words(title, requested).is_empty();
    (named_codes > 0 && has_words() || named_words > 1)
        && 2 * (named_words + named_codes) >= asked_words.len() + asked_codes.len()
}

/// The parts of a path in plain letters, such as "é" for "%C3%A9", without those that name nothing, such as `-`, or a
/// last one such as `index.html`. MediaWiki's `/index.php?title=Lock_keeper` names a page as `/Lock_keeper` would.
fn segments(url: &Url) -> Vec<String> {
    let names_something = |part: &String| part.contains(char::is_alphanumeric);
    let mut parts: Vec<_> = url.path().split('/').map(decode).filter(names_something).collect();
    if parts.last().is_some_and(|last| matches!(last.split('.').next(), Some("index" | "default" | "home"))) {
        parts.pop();
        let title = url.query_pairs().find(|(name, _)| name == "title").map(|(_, title)| title.into_owned());
        parts.extend(title.filter(names_something));
    }
    parts
}

fn decode(part: &str) -> String {
    let texts = form_urlencoded::parse(part.as_bytes()).flat_map(|(name, value)| [name, value]);
    texts.filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
}

fn runs(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|run| !run.is_empty()).map(str::to_lowercase)
}

fn is_word(run: &str) -> bool {
    run.chars().count() >= 4 && run.chars().all(char::is_alphabetic)
}

/// Numbers and other codes that identify a thing.
fn codes(path: &str) -> impl Iterator<Item = String> + '_ {
    runs(path).filter(|run| run.contains(|c: char| c.is_ascii_digit()))
}

/// The words that a page about them would mention, apart from the name of the site.
fn words(text: &str, url: &Url) -> HashSet<String> {
    let is_ending = |run: &str| matches!(run, "html" | "shtml" | "xhtml" | "aspx");
    runs(text).filter(|run| is_word(run) && !is_in_host(run, url) && !is_ending(run)).collect()
}

fn is_in_host(run: &str, url: &Url) -> bool {
    runs(host(url)).collect::<String>().contains(run)
}

/// The words that name a page. A number often comes after the part of the address that holds them. The parts before it
/// name what the page belongs to, such as a repository on GitHub.
fn name(url: &Url) -> HashSet<String> {
    let parts = segments(url);
    let mut names = parts.iter().rev().map(|part| named(part, url));
    names.find(|words| !words.is_empty()).unwrap_or_else(|| named("", url))
}

/// The words of a path, or of a part of it, and of a query that's a single name, such as `?1936-winter-crossings`.
fn named(path: &str, url: &Url) -> HashSet<String> {
    let mut query = url.query_pairs();
    let name = match (query.next(), query.next()) {
        (Some((name, value)), None) if value.is_empty() => name,
        _ => "".into(),
    };
    words(&format!("{path} {name}"), url)
}

/// Text to look words up in, in lower case, with a space before and after each word.
struct Text(String);

impl Text {
    fn new<const N: usize>(texts: [&str; N]) -> Self {
        let mut words = String::new();
        let runs = texts.iter().flat_map(|text| text.split(|c: char| !c.is_alphanumeric()));
        for run in runs.filter(|run| !run.is_empty()) {
            words.push(' ');
            words.extend(run.chars().flat_map(char::to_lowercase));
        }
        words.push(' ');
        Self(words)
    }

    fn holds(&self, word: &str) -> bool {
        self.0.contains(&format!(" {word} "))
    }

    /// Finds the plural of a singular and the other way round, but only the same number or letter.
    fn mentions(&self, word: &str) -> bool {
        if word.len() < 3 || word.contains(|c: char| c.is_ascii_digit()) {
            return self.holds(word);
        }
        let length = word.chars().count().saturating_sub(2).max(4);
        let stem: String = word.chars().take(length).collect();
        self.0.contains(&format!(" {stem}"))
    }
}
