//! What an address says about the page behind it.

use super::Page;
use url::Url;

/// Do two addresses differ only in ways that don't change the page?
pub(super) fn same(one: &Url, other: &Url) -> bool {
    let path = |url: &Url| url.path().trim_end_matches('/').to_lowercase();
    host(one) == host(other) && path(one) == path(other) && one.query() == other.query()
}

fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

pub(super) fn is_login(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default().split('.').next().unwrap_or_default();
    let words: Vec<String> = runs(host).chain(runs(url.path())).collect();
    words.iter().any(|word| {
        ["login", "signin", "logon", "sso", "auth", "authwall", "cas", "oauth", "oauth2", "authorize"]
            .contains(&word.as_str())
    }) || words.windows(2).any(|pair| matches!((&*pair[0], &*pair[1]), ("sign" | "log", "in")))
}

pub(super) fn is_check(url: &Url) -> bool {
    runs(url.path()).any(|word| {
        ["challenge", "verify", "verification", "human", "robot", "sorry", "probe", "nocookies", "bot"]
            .contains(&word.as_str())
            || word.contains("captcha")
            || word.contains("checkrobot")
    })
}

/// The front page of a site, perhaps in one of its languages.
fn is_home(url: &Url) -> bool {
    match segments(url)[..] {
        [] => true,
        [part] => part.len() == 2 || part.len() == 5 && part.as_bytes()[2] == b'-',
        _ => false,
    }
}

/// Does a query name an item by its number, as `/?p=1936` does?
fn names_item(url: &Url) -> bool {
    let is_number = |value: &str| value.len() >= 3 && value.bytes().all(|byte| byte.is_ascii_digit());
    url.query_pairs().any(|(name, value)| is_number(&value) && !name.starts_with("utm_"))
}

/// After a redirect, is the final page about something other than what was asked for?
pub(super) fn leads_elsewhere(requested: &Url, address: &Url, page: &Page) -> bool {
    let (from, to) = (segments(requested), segments(address));
    let last = from.last().map(|part| decode(part)).unwrap_or_default();
    let words = words(&last, requested);
    if is_home(requested) && is_home(address) && names_item(requested) && !names_item(address) {
        return true;
    }
    let shallower = to.len() < from.len() && to.len() <= 1 && !is_home(requested);
    if shallower {
        // An opaque number can lead to an article with a longer name.
        let section = !words.is_empty() || to.first().is_none_or(|only| runs(only).count() <= 2);
        let near = Mentions::new([host(address), address.path(), &page.title]);
        if section && !words.iter().cloned().chain(codes(&last)).chain(searched(requested)).any(|word| near.of(&word)) {
            return true;
        }
    }
    let top = Mentions::new([address.path(), &page.title, &page.headings, &page.summary]);
    let all = Mentions::new([address.path(), &page.title, &page.headings, &page.summary, &page.text, &page.rest]);
    let named = |mentions: &Mentions| words.iter().filter(|word| mentions.of(word)).count();
    // A long page uses many words, so its top counts by itself.
    words.len() >= 2 && all.are_latin() && (2 * named(&all) < words.len() || 4 * named(&top) < words.len())
}

/// Does the page mention nothing of what its own address is about?
pub(super) fn is_unrelated(requested: &Url, page: &Page) -> bool {
    let words = words(&decode(requested.path()), requested);
    let searched = searched(requested);
    let all = Mentions::new([&page.title, &page.headings, &page.summary, &page.text, &page.rest]);
    let mentions_none = |words: &[String]| !words.iter().any(|word| all.of(word));
    let named = || [words.clone(), codes(requested.path()).collect()].concat();
    all.are_latin()
        && (!searched.is_empty() && mentions_none(&searched)
            || page.own < 1000 && words.len() >= 3 && mentions_none(&named()))
}

/// What a person typed into the search form of the site.
fn searched(url: &Url) -> Vec<String> {
    const FIELDS: [&str; 7] = ["q", "s", "query", "search", "keyword", "keywords", "term"];
    let host: String = runs(url.host_str().unwrap_or_default()).collect();
    let typed = url.query_pairs().filter(|(name, value)| {
        value.trim().contains(' ') && !name.starts_with("utm_") || FIELDS.contains(&&*name.to_ascii_lowercase())
    });
    let words: Vec<String> = typed
        .flat_map(|(_, value)| runs(&value).collect::<Vec<_>>())
        .filter(|run| {
            run.len() >= 2 && run.contains(|c: char| c.is_ascii_digit()) || is_word(run) && !host.contains(&**run)
        })
        .collect();
    if words.iter().any(|word| is_word(word)) { words } else { Vec::new() }
}

/// Does the page give its own address as another item of the same site, with another number and another name?
pub(super) fn names_another(requested: &Url, page: &Page) -> bool {
    let Some(canonical) = page.canonical.as_ref().filter(|canonical| host(canonical) == host(requested)) else {
        return false;
    };
    let numbers = |url: &Url| codes(url.path()).filter(|code| code.len() >= 4).collect::<Vec<_>>();
    let (asked, given) = (numbers(requested), numbers(canonical));
    let words = words(segments(requested).last().unwrap_or(&""), requested);
    let top = Mentions::new([canonical.path(), &page.title, &page.headings, &page.summary]);
    !asked.is_empty()
        && !given.is_empty()
        && !asked.iter().any(|number| given.contains(number))
        && !words.is_empty()
        && !words.iter().any(|word| top.of(word))
}

/// Does the page name the thing its address names?
pub(super) fn is_named(requested: &Url, page: &Page) -> bool {
    let words = words(&decode(requested.path()), requested);
    let top = Mentions::new([&page.title, &page.headings]);
    words.len() >= 2 && 2 * words.iter().filter(|word| top.of(word)).count() >= words.len()
}

/// Does the text say anything that the title says, apart from the name of the site?
pub(super) fn repeats_title(address: &Url, page: &Page) -> bool {
    let words = words(&page.title, address);
    let text = Mentions::new([&page.text]);
    !page.title.trim().is_empty() && page.own > 0 && (words.is_empty() || words.iter().any(|word| text.of(word)))
}

/// The parts of a path, without a last one that only names the program behind it.
fn segments(url: &Url) -> Vec<&str> {
    let mut parts: Vec<&str> = url.path().split('/').filter(|part| !part.is_empty()).collect();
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

/// The words of a path, and of a query typed by a person, that a page about them would mention.
fn words(path: &str, url: &Url) -> Vec<String> {
    let host: String = runs(url.host_str().unwrap_or_default()).collect();
    let stem = path.rsplit_once('.').filter(|(_, end)| end.len() <= 5).map_or(path, |(stem, _)| stem);
    let mut words: Vec<String> = runs(stem).collect();
    for (name, value) in url.query_pairs() {
        if value.is_empty() {
            words.extend(runs(&name));
        } else if value.contains(' ') {
            words.extend(runs(&value));
        }
    }
    words.retain(|word| is_word(word) && !host.contains(word.as_str()) && !COMMON.contains(&word.as_str()));
    words.sort();
    words.dedup();
    words
}

/// Words of addresses that say how a site is built.
const COMMON: &[&str] = &[
    "about",
    "account",
    "archive",
    "article",
    "articles",
    "assets",
    "blog",
    "blogs",
    "categories",
    "category",
    "collection",
    "collections",
    "content",
    "contents",
    "default",
    "detail",
    "details",
    "display",
    "document",
    "documents",
    "download",
    "file",
    "files",
    "form",
    "from",
    "full",
    "have",
    "home",
    "html",
    "index",
    "item",
    "items",
    "join",
    "lang",
    "language",
    "login",
    "media",
    "news",
    "node",
    "object",
    "objects",
    "order",
    "page",
    "pages",
    "popup",
    "post",
    "posts",
    "print",
    "product",
    "products",
    "public",
    "query",
    "record",
    "records",
    "register",
    "search",
    "show",
    "signin",
    "signup",
    "site",
    "sites",
    "sort",
    "static",
    "tags",
    "text",
    "that",
    "this",
    "uploads",
    "user",
    "view",
    "with",
];

fn decode(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        rest = tail;
        let escaped = (*first == b'%').then(|| tail.get(..2)).flatten();
        let byte = escaped.and_then(|hex| u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok());
        if let Some(byte) = byte {
            bytes.push(byte);
            rest = &tail[2..];
        } else {
            bytes.push(*first);
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Text to look words up in.
struct Mentions {
    /// Lower case, with a space before each word.
    words: String,
    letters: String,
}

impl Mentions {
    fn new<const N: usize>(texts: [&str; N]) -> Self {
        let mut words = String::new();
        for run in texts.iter().flat_map(|text| text.split(|c: char| !c.is_alphanumeric())) {
            words.push(' ');
            words.extend(run.chars().flat_map(plain));
        }
        Self { letters: words.chars().filter(|c| *c != ' ').collect(), words }
    }

    /// Finds the plural of a singular and the other way round.
    fn of(&self, word: &str) -> bool {
        let word: String = word.chars().flat_map(plain).collect();
        let length = word.chars().count();
        let stem: String = word.chars().take(length.saturating_sub(2).max(4)).collect();
        // An address can write "Greek prison" as "greekprison".
        self.words.contains(&format!(" {stem}")) || length >= 8 && self.letters.contains(&stem)
    }

    /// Addresses in Latin letters often transcribe other alphabets, which a comparison of letters can't see.
    fn are_latin(&self) -> bool {
        2 * self.letters.chars().filter(char::is_ascii).count() > self.letters.chars().count()
    }
}

/// Lower case, without the accents that addresses leave out.
fn plain(c: char) -> impl Iterator<Item = char> {
    const ACCENTED: &str = "àáâãäåąçćčďèéêëęěìíîïłñńňòóôõöøőřśšşťùúûüůűýÿźżžğı";
    const PLAIN: &str = "aaaaaaacccdeeeeeeiiiilnnnooooooorssstuuuuuuyyzzzgi";
    c.to_lowercase().map(|c| {
        if c.is_ascii() {
            c
        } else {
            ACCENTED.chars().zip(PLAIN.chars()).find(|(one, _)| *one == c).map_or(c, |(_, plain)| plain)
        }
    })
}
