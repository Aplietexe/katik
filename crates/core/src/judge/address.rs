//! What an address says about the page behind it.

use super::{MAX_DOUBTFUL_LETTERS, Page};
use crate::args::names_page;
use std::collections::HashSet;
use url::{Url, form_urlencoded};

fn host(url: &Url) -> &str {
    let host = url.host_str().unwrap_or_default();
    host.strip_prefix("www.").unwrap_or(host)
}

fn subdomain(url: &Url) -> &str {
    url.host_str().unwrap_or_default().split('.').next().unwrap_or_default()
}

/// Does an address speak of signing in? Those of sign-in forms do, and so do those of the pages about them.
pub(super) fn mentions_login(url: &Url) -> bool {
    let words: Vec<String> = runs(subdomain(url)).chain(runs(url.path())).collect();
    words.iter().any(|word| matches!(&**word, "login" | "signin"))
        || words.windows(2).any(|pair| matches!((&*pair[0], &*pair[1]), ("sign" | "log", "in")))
}

/// Is a sign-in form all that an address names?
pub(super) fn is_login(url: &Url) -> bool {
    let is_form = |part: &str| {
        let name: String = runs(part.split('.').next().unwrap_or_default()).collect();
        matches!(&*name, "login" | "signin")
    };
    is_form(subdomain(url)) || segments(url).last().is_some_and(|last| is_form(last))
}

/// Does a redirect lead from a page to a sign-in form?
pub(super) fn leads_to_login(requested: &Url, address: &Url) -> bool {
    !is_login(requested) && (is_login(address) || mentions_login(address) && is_detour(address, requested))
}

/// Does an address keep the requested one for later? Those of checks and sign-in forms do, and those of the pages that
/// were asked for never do.
fn is_detour(address: &Url, requested: &Url) -> bool {
    let path = |url: &Url| url.path().trim_end_matches('/').to_owned();
    let hosts = [host(address), host(requested)];
    // Steam asks for the visitor's age at `/agecheck/app/220`.
    let asks_for_age = |url: &Url| url.path().starts_with("/agecheck/");
    asks_for_age(address) && !asks_for_age(requested)
        || address.query() != requested.query()
            && address.query_pairs().filter(|(_, value)| value.contains('/')).any(|(_, value)| {
                address.join(&value).is_ok_and(|later| path(&later) == path(requested) && hosts.contains(&host(&later)))
            })
}

/// Is this the address of a check? The words of an article's address can sound like one unless it's a detour.
pub(super) fn is_check(address: &Url, requested: &Url) -> bool {
    let path = address.path().to_ascii_lowercase();
    ["challenge", "robot", "verify"].iter().any(|word| path.contains(word)) && is_detour(address, requested)
        || ends_in(address, requested, &["challenge", "nocookies"])
}

/// Is this the address of a page that a site shows in place of all others?
pub(super) fn is_error(address: &Url, requested: &Url) -> bool {
    ends_in(address, requested, &["maintenance", "unsupported", "error", "errorpage"])
}

/// Is this where GoDaddy sends the visitors of a domain that has no site?
pub(super) fn is_parked(address: &Url, requested: &Url) -> bool {
    ends_in(address, requested, &["lander"])
}

/// Does a redirect lead to an address whose last part is one of these words?
fn ends_in(address: &Url, requested: &Url, words: &[&str]) -> bool {
    let path = address.path().to_ascii_lowercase();
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    let name = last.split('.').next().unwrap_or_default();
    words.contains(&name) && !requested.path().to_ascii_lowercase().contains(name)
}

/// The front page of a site or its documentation, perhaps in one of its languages, such as `en-US` or `en/latest`.
pub(super) fn is_home(url: &Url) -> bool {
    let is_language = |part: &str| part.len() == 2 || part.len() == 5 && matches!(part.as_bytes()[2], b'-' | b'_');
    match &segments(url)[..] {
        [] => true,
        [language] => is_language(language),
        [language, version] => is_language(language) && matches!(&**version, "latest" | "stable"),
        _ => false,
    }
}

/// Microsoft sends links such as `aka.ms/no-such-page` to the front page of Bing.
fn is_dead_microsoft_link(address: &Url) -> bool {
    host(address) == "bing.com"
        && is_home(address)
        && address.query_pairs().any(|(name, value)| name == "ref" && matches!(&*value, "aka" | "go"))
}

/// `/?p=1936` names an item that way.
fn numbered_parameters(url: &Url) -> Vec<String> {
    let is_number = |value: &str| value.len() >= 3 && value.bytes().all(|byte| byte.is_ascii_digit());
    let numbers = url.query_pairs().filter(|(name, value)| is_number(value) && !name.starts_with("utm_"));
    numbers.map(|(name, _)| name.into_owned()).collect()
}

/// Does somebody's short link, such as `aka.ms/vscode`, lead to another site? Its name can be anything.
fn follows_short_link(requested: &Url, address: &Url) -> bool {
    let is_single_name = matches!(&segments(requested)[..], [name] if runs(name).count() == 1);
    // The end of a host name. It can be the same for two sites, as in `co.uk`.
    let site = |url: &Url| host(url).rsplit('.').take(2).map(str::to_owned).collect::<Vec<_>>();
    is_single_name && site(requested) != site(address)
}

/// After a redirect, is the final page about something other than what was asked for?
pub(super) fn leads_elsewhere(requested: &Url, address: &Url, page: &Page) -> bool {
    let is_login = mentions_login(requested) && mentions_login(address);
    if is_dead_microsoft_link(address) {
        return true;
    }
    if address == requested || is_login || follows_short_link(requested, address) {
        return false;
    }
    if is_detour(address, requested) {
        return true;
    }
    let (from, to) = (segments(requested), segments(address));
    let last = from.last().map_or("", String::as_str);
    let mut asked: Vec<String> = named(last, requested).into_iter().chain(codes(last)).collect();
    asked.extend(telling(searched(requested)));
    if asked.is_empty() {
        // Some names are as short as `fmt`.
        asked.extend(runs(last).filter(|run| !is_in_host(run, requested)));
    }
    let names_item = |part: &str| codes(part).next().is_some();
    let is_section = is_home(address) || to.last().is_some_and(|part| runs(part).count() <= 1 && !names_item(part));
    let is_parent = from.starts_with(&to) && address.fragment().is_none();
    let is_above = is_section && to.len() <= 1 || is_parent;
    let is_shallower = to.len() < from.len() && is_above && !is_home(requested);
    // Some sites give a name its own host, such as `ada.example.org` for `/@ada`.
    let inner = address.fragment().filter(|fragment| names_page(fragment)).unwrap_or_default();
    let place = [host(address), &to.join(" "), inner].join(" ");
    // The title of a front page speaks of the whole site.
    let is_front = is_home(address) && address.query().is_none();
    let near = Text::new([&place, if is_front { "" } else { &page.title }]);
    if is_shallower && !asked.iter().any(|word| near.mentions(word)) {
        return true;
    }
    let top = Text::new([&place, &page.title, &page.headings]);
    let query = decode(address.query().unwrap_or_default());
    let all = Text::new([&place, &query, &page.title, &page.headings, &page.text, &page.text_elsewhere, &page.fields]);
    if is_section && names_item(last) && !asked.iter().any(|word| all.mentions(word)) {
        return true;
    }
    // Some old addresses end in a word after the name, as in `/winter-crossings/story-1225924537066`.
    let longest = from.iter().map(|part| named(part, requested)).max_by_key(HashSet::len);
    let words = longest.unwrap_or_else(|| named("", requested));
    let mentioned_in = |text: &Text| words.iter().filter(|word| text.mentions(word)).count();
    // A long page uses many words, so its top counts by itself for a name of several words.
    all.is_mostly_latin()
        && (words.len() >= 2 && 2 * mentioned_in(&all) < words.len()
            || words.len() >= 4 && 4 * mentioned_in(&top) < words.len())
}

/// The requested address with a made-up name in it, unless a front page was asked for, or the final address or the title
/// still has the name at the end of the requested one or a number of it. It has no query, because `/?p=1936` finds the
/// same item under any name.
pub(super) fn made_up_neighbor(requested: &Url, address: &Url, title: &str) -> Option<Url> {
    let there = Text::new([&decode(address.as_str()), title]);
    let parts = segments(requested);
    let name = parts.last().and_then(|last| last.rsplitn(2, '.').last()).unwrap_or_default();
    let has_its_name = there.0.contains(&Text::new([name]).0);
    let has_its_number = codes(&parts.join(" ")).any(|code| there.holds(&code));
    if is_home(requested) || has_its_name || has_its_number {
        return None;
    }
    let path = requested.path().trim_end_matches('/');
    let (parents, last) = path.rsplit_once('/')?;
    let (name, ending) = last.split_at(last.rfind('.').unwrap_or(last.len()));
    let made_up = if name.bytes().all(|byte| byte.is_ascii_digit()) { "999999999" } else { "no-such-page" };
    let mut neighbor = requested.clone();
    neighbor.set_path(&format!("{parents}/{made_up}{ending}{}", &requested.path()[path.len()..]));
    neighbor.set_query(None);
    Some(neighbor)
}

/// Does an address hold a search that its page doesn't repeat? The server would have, so only scripts can still search.
pub(super) fn ignores_search(address: &Url, page: &Page) -> bool {
    let (path, fields) = (Text::new([&decode(address.path())]), Text::new([&page.fields]));
    let named = Text::new([&page.title, &page.headings]);
    // The page about `String` has the word in its title before anybody searches for it.
    searched(address).iter().any(|word| !fields.holds(word) && (path.holds(word) || !named.holds(word)))
}

/// Does the page miss most of what was searched for, or everything that its own address names?
pub(super) fn is_unrelated(requested: &Url, page: &Page) -> bool {
    let searched = telling(searched(requested));
    if !searched.is_empty() {
        // The title and the search field repeat every search.
        let results = Text::new([&page.text]);
        return 2 * searched.iter().filter(|word| results.mentions(word)).count() < searched.len();
    }
    let words = name(requested);
    // A sign-in form rarely names itself.
    if page.unlinked_letters >= MAX_DOUBTFUL_LETTERS || words.len() < 3 || mentions_login(requested) {
        return false;
    }
    let all = Text::new([&page.title, &page.headings, &page.text, &page.text_elsewhere, &page.fields]);
    all.is_mostly_latin()
        && !words.iter().any(|word| all.mentions(word))
        && !codes(&segments(requested).join(" ")).any(|code| all.mentions(&code))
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

/// Does the title name something, apart from the site, that the text never mentions? The title of a whole site can stand
/// above a text that its address names.
pub(super) fn ignores_title(requested: &Url, address: &Url, page: &Page) -> bool {
    let text = Text::new([&page.text]);
    let mentioned = |words: &HashSet<String>| words.iter().filter(|word| text.mentions(word)).count();
    let title = words(&page.title, address);
    !title.is_empty() && mentioned(&title) == 0 && mentioned(&name(requested)) < 2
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

    /// Addresses in Latin letters often transcribe other alphabets, which a comparison of letters can't see.
    fn is_mostly_latin(&self) -> bool {
        let letters = || self.0.chars().filter(|c| c.is_alphabetic());
        2 * letters().filter(char::is_ascii).count() > letters().count()
    }
}
