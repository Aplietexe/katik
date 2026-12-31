//! What an address says about the page behind it.

use percent_encoding::percent_decode_str;
use std::collections::HashSet;
use url::Url;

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

/// Does a title have a number or two words of the address? One word can be the name of a whole section, such as "forum".
pub(super) fn is_named_by(requested: &Url, title: &str) -> bool {
    let path = percent_decode_str(requested.path()).decode_utf8_lossy();
    let (path, host) = (runs(&path).collect::<HashSet<_>>(), runs(host(requested)).collect::<String>());
    let shared: HashSet<_> = runs(title).filter(|run| !host.contains(run) && path.contains(run)).collect();
    let has_number = shared.iter().any(|run| run.contains(|c: char| c.is_ascii_digit()));
    let is_word = |run: &&String| run.chars().count() >= 4 && run.chars().all(char::is_alphabetic);
    has_number || shared.iter().filter(is_word).count() > 1
}

fn runs(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric()).filter(|run| !run.is_empty()).map(str::to_lowercase)
}
