//! What an address says about the page behind it.

use super::{MAX_DOUBTFUL_LETTERS, Page};
use std::collections::HashSet;
use url::{Url, form_urlencoded};

fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

pub(super) fn is_login(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().split('.').next().unwrap_or_default();
    let words: Vec<String> = runs(host).chain(runs(url.path())).collect();
    words.iter().any(|word| matches!(&**word, "login" | "signin"))
        || words.windows(2).any(|pair| matches!((&*pair[0], &*pair[1]), ("sign" | "log", "in")))
}

/// Does an address keep the requested one for later? Those of checks and sign-in forms do, and those of the pages that
/// were asked for never do.
pub(super) fn is_detour(address: &Url, requested: &Url) -> bool {
    let path = |url: &Url| url.path().trim_end_matches('/').to_owned();
    address.query() != requested.query()
        && address.query_pairs().any(|(_, value)| {
            value.contains('/') && address.join(&value).is_ok_and(|later| path(&later) == path(requested))
        })
}

/// Is this the address of a check? The words of an article's address can sound like one unless it's a detour.
pub(super) fn is_check(address: &Url, requested: &Url, detour: bool) -> bool {
    let path = address.path().to_ascii_lowercase();
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    detour && ["challenge", "captcha", "verify", "robot"].iter().any(|word| path.contains(word))
        || matches!(last, "challenge" | "captcha" | "nocookies")
            && !requested.path().to_ascii_lowercase().contains(last)
}

/// The front page of a site, perhaps in one of its languages.
fn is_home(url: &Url) -> bool {
    match &segments(url)[..] {
        [] => true,
        [part] => part.len() == 2 || part.len() == 5 && part.as_bytes()[2] == b'-',
        _ => false,
    }
}

/// `/?p=1936` names an item that way.
fn numbered_parameters(url: &Url) -> Vec<String> {
    let is_number = |value: &str| value.len() >= 3 && value.bytes().all(|byte| byte.is_ascii_digit());
    let numbers = url.query_pairs().filter(|(name, value)| is_number(value) && !name.starts_with("utm_"));
    numbers.map(|(name, _)| name.into_owned()).collect()
}

/// After a redirect, is the final page about something other than what was asked for?
pub(super) fn leads_elsewhere(requested: &Url, address: &Url, page: &Page) -> bool {
    if address == requested {
        return false;
    }
    let (from, to) = (segments(requested), segments(address));
    let last = from.last().map_or("", String::as_str);
    let path = to.join(" ");
    let words = named(last, requested);
    let is_parent = from.starts_with(&to) && address.fragment().is_none();
    let is_shallower = to.len() < from.len() && (to.len() <= 1 || is_parent) && !is_home(requested);
    if is_shallower {
        // An opaque number can lead to an article with a longer name.
        let is_section = !words.is_empty() || to.first().is_none_or(|only| runs(only).count() <= 2);
        let near = Text::new([&path, &page.title]);
        let mut asked = words.iter().cloned().chain(codes(last)).chain(searched(requested));
        if is_section && !asked.any(|word| near.mentions(&word)) {
            return true;
        }
    }
    let top = Text::new([&path, &page.title, &page.headings]);
    let all = Text::new([&path, &page.title, &page.headings, &page.text, &page.text_elsewhere]);
    let mentioned_in = |text: &Text| words.iter().filter(|word| text.mentions(word)).count();
    // A long page uses many words, so its top counts by itself.
    words.len() >= 2
        && all.is_mostly_latin()
        && (2 * mentioned_in(&all) < words.len() || 4 * mentioned_in(&top) < words.len())
}

/// Does the page mention nothing of what was searched for, or of what its own address is about?
pub(super) fn is_unrelated(requested: &Url, page: &Page) -> bool {
    let searched = searched(requested);
    // The title and the search field repeat every search.
    let results = Text::new([&page.text]);
    if !searched.is_empty() {
        return !searched.iter().any(|word| results.mentions(word));
    }
    let path = segments(requested).join(" ");
    let words = named(&path, requested);
    let all = Text::new([&page.title, &page.headings, &page.text, &page.text_elsewhere]);
    // A sign-in form rarely names itself.
    page.unlinked_letters < MAX_DOUBTFUL_LETTERS
        && words.len() >= 3
        && !is_login(requested)
        && all.is_mostly_latin()
        && !words.iter().any(|word| all.mentions(word))
        && !codes(&path).any(|code| all.mentions(&code))
}

/// What a person typed into the search form of the site.
fn searched(url: &Url) -> Vec<String> {
    const FIELDS: [&str; 7] = ["q", "s", "query", "search", "keyword", "keywords", "term"];
    let typed = url.query_pairs().filter(|(name, _)| FIELDS.contains(&&*name.to_ascii_lowercase()));
    typed.flat_map(|(_, value)| runs(&value).collect::<Vec<_>>()).filter(|run| is_word(run)).collect()
}

/// Does the page give its own address as another item of the same site, with another number and another name? Or as the
/// front page, although the request named an item?
pub(super) fn names_another(requested: &Url, address: &Url, page: &Page) -> bool {
    let is_front = |url: &Url| is_home(url) && numbered_parameters(url).is_empty();
    if is_home(requested) && !is_front(requested) {
        let names_front = match &page.canonical {
            Some(canonical) => is_front(canonical),
            // WordPress gives every post a canonical address, and answers with the front page if there is no such post.
            None => is_home(address) && numbered_parameters(address).iter().any(|name| name == "p"),
        };
        if is_front(address) || names_front {
            return true;
        }
    }
    let Some(canonical) = &page.canonical else { return false };
    let numbers = |path: &str| codes(path).filter(|code| code.len() >= 4).collect::<Vec<_>>();
    let (from, to) = (segments(requested), segments(canonical).join(" "));
    let (asked, given) = (numbers(&from.join(" ")), numbers(&to));
    let words = named(from.last().map_or("", String::as_str), requested);
    let top = Text::new([&to, &page.title, &page.headings]);
    !asked.is_empty()
        && !given.is_empty()
        && !asked.iter().any(|number| given.contains(number))
        && !words.is_empty()
        && !words.iter().any(|word| top.mentions(word))
}

/// Does the page name the thing its address names?
pub(super) fn is_named(requested: &Url, page: &Page) -> bool {
    let path = segments(requested).join(" ");
    let words = named(&path, requested);
    let top = Text::new([&page.title, &page.headings]);
    words.len() >= 2 && 2 * words.iter().filter(|word| top.mentions(word)).count() >= words.len()
}

/// Does the text say anything that the title says, apart from the name of the site?
pub(super) fn repeats_title(address: &Url, page: &Page) -> bool {
    let words = words(&page.title, address);
    let text = Text::new([&page.text]);
    match page.title.trim() {
        "" => !page.headings.is_empty(),
        _ => words.is_empty() || words.iter().any(|word| text.mentions(word)),
    }
}

/// The parts of a path in plain letters, such as "é" for "%C3%A9", without a last one that only names the program behind
/// it.
fn segments(url: &Url) -> Vec<String> {
    let decode = |part: &str| {
        let texts = form_urlencoded::parse(part.as_bytes()).flat_map(|(name, value)| [name, value]);
        texts.filter(|text| !text.is_empty()).collect::<Vec<_>>().join(" ")
    };
    let mut parts: Vec<String> = url.path().split('/').filter(|part| !part.is_empty()).map(decode).collect();
    if parts.last().is_some_and(|last| matches!(last.split('.').next(), Some("index" | "default" | "home"))) {
        parts.pop();
    }
    parts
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
    let host: String = runs(host(url)).collect();
    runs(text).filter(|run| is_word(run) && !host.contains(&**run) && run != "html").collect()
}

/// The words of a path, or of a part of it, and of a query such as `?1936-winter-crossings`.
fn named(path: &str, url: &Url) -> HashSet<String> {
    let bare = url.query_pairs().filter(|(_, value)| value.is_empty()).map(|(name, _)| name);
    let text = bare.fold(path.to_owned(), |text, name| text + " " + &name);
    words(&text, url)
}

/// Text to look words up in, in lower case, with a space before each word.
struct Text(String);

impl Text {
    fn new<const N: usize>(texts: [&str; N]) -> Self {
        let mut words = String::new();
        for run in texts.iter().flat_map(|text| text.split(|c: char| !c.is_alphanumeric())) {
            words.push(' ');
            words.extend(run.chars().flat_map(char::to_lowercase));
        }
        Self(words)
    }

    /// Finds the plural of a singular and the other way round.
    fn mentions(&self, word: &str) -> bool {
        let length = word.chars().count().saturating_sub(2).max(4);
        let stem: String = word.chars().take(length).collect();
        self.0.contains(&format!(" {stem}"))
    }

    /// Addresses in Latin letters often transcribe other alphabets, which a comparison of letters can't see.
    fn is_mostly_latin(&self) -> bool {
        let letters = || self.0.chars().filter(|c| *c != ' ');
        2 * letters().filter(char::is_ascii).count() > letters().count()
    }
}
