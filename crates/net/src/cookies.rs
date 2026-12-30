//! The cookies of one visit, by the rules of RFC 6265 and its successor.

use jiff::civil;
use katik_core::judge::Headers;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    cmp::Reverse,
    time::{SystemTime, UNIX_EPOCH},
};
use url::{Host, Url};

/// In the order they were first set.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Cookies(Vec<Cookie>);

/// In the form that the browser reads and writes.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Cookie {
    name: String,
    value: String,
    /// Lower case. With a dot in front, the cookie also goes to subdomains.
    domain: String,
    path: String,
    secure: bool,
    http_only: bool,
    same_site: Option<SameSite>,
    /// Seconds since 1970. None if the cookie has no end of its own.
    expires: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum SameSite {
    Strict,
    Lax,
    None,
}

impl Cookies {
    /// The `Cookie` header for a document.
    pub fn header(&self, url: &Url) -> Option<String> {
        let host = url.host_str()?;
        let fits = |cookie: &&Cookie| {
            cookie.goes_to(host)
                && covers(&cookie.path, url.path())
                && (!cookie.secure || url.scheme() == "https")
                && cookie.expires.is_none_or(|end| end > now())
        };
        let mut cookies: Vec<_> = self.0.iter().filter(fits).collect();
        // The closest path comes first, and of equal ones the oldest cookie.
        cookies.sort_by_key(|cookie| Reverse(cookie.path.len()));
        let text = |cookie: &Cookie| match cookie.name.as_str() {
            "" => cookie.value.clone(),
            name => format!("{name}={}", cookie.value),
        };
        (!cookies.is_empty()).then(|| cookies.into_iter().map(text).collect::<Vec<_>>().join("; "))
    }

    /// Takes in the `Set-Cookie` headers of a response.
    pub fn store(&mut self, url: &Url, headers: &Headers) {
        for (_, text) in headers.0.iter().filter(|(name, _)| name == "set-cookie") {
            if let Some(cookie) = Cookie::parse(text, url) {
                self.put(cookie);
            }
        }
    }

    /// The cookies that a host gets, changed so that no other host gets them.
    pub fn only_for(&self, host: &str) -> Self {
        let own = |cookie: &Cookie| Cookie { domain: host.into(), ..cookie.clone() };
        Self(self.0.iter().filter(|cookie| cookie.goes_to(host)).map(own).collect())
    }

    pub fn extend(&mut self, others: &Self) {
        others.0.iter().for_each(|cookie| self.put(cookie.clone()));
    }

    pub(crate) fn each(&self) -> impl Iterator<Item = &impl Serialize> {
        self.0.iter()
    }

    /// None if the browser's answer isn't a list of cookies.
    pub(crate) fn from_browser(list: Value) -> Option<Self> {
        let mut cookies: Self = serde_json::from_value(list).ok()?;
        for cookie in &mut cookies.0 {
            cookie.expires = cookie.expires.filter(|end| *end >= 0.0);
        }
        Some(cookies)
    }

    /// Adds a cookie or replaces the one with the same name, domain and path.
    fn put(&mut self, cookie: Cookie) {
        let is_same =
            |old: &&mut Cookie| old.name == cookie.name && old.domain == cookie.domain && old.path == cookie.path;
        match self.0.iter_mut().find(is_same) {
            Some(old) => *old = cookie,
            None => self.0.push(cookie),
        }
    }
}

impl Cookie {
    fn goes_to(&self, host: &str) -> bool {
        match self.domain.strip_prefix('.') {
            Some(domain) => domain == host || is_below(host, domain),
            None => self.domain == host,
        }
    }

    /// None if a browser would ignore the cookie.
    fn parse(text: &str, url: &Url) -> Option<Self> {
        if text.contains(|c: char| c.is_control() && c != '\t') {
            return None;
        }
        let (pair, attributes) = text.split_once(';').unwrap_or((text, ""));
        let (name, value) = pair.split_once('=').unwrap_or(("", pair));
        let host = url.host_str()?;
        let folder = url.path().rsplit_once('/').map_or("", |(folder, _)| folder);
        let mut cookie = Self {
            name: name.trim().into(),
            value: value.trim().into(),
            domain: host.into(),
            path: if folder.is_empty() { "/".into() } else { folder.into() },
            secure: false,
            http_only: false,
            same_site: None,
            expires: None,
        };
        let mut lifetime = None;
        for attribute in attributes.split(';') {
            let (name, value) = attribute.split_once('=').unwrap_or((attribute, ""));
            let value = value.trim();
            match name.trim().to_ascii_lowercase().as_str() {
                "expires" => cookie.expires = date(value).or(cookie.expires),
                "max-age" => lifetime = value.parse::<i64>().ok().or(lifetime),
                "domain" if !value.is_empty() => {
                    let domain = Host::parse(value.trim_start_matches('.')).ok()?.to_string();
                    let is_own_suffix = domain == host && is_public_suffix(&domain);
                    cookie.domain = if is_own_suffix { domain } else { format!(".{domain}") };
                }
                "path" if value.starts_with('/') => cookie.path = value.into(),
                "secure" => cookie.secure = true,
                "httponly" => cookie.http_only = true,
                "samesite" => {
                    cookie.same_site = match value.to_ascii_lowercase().as_str() {
                        "strict" => Some(SameSite::Strict),
                        "lax" => Some(SameSite::Lax),
                        "none" => Some(SameSite::None),
                        _ => None,
                    }
                }
                _ => {}
            }
        }
        if let Some(seconds) = lifetime {
            // Browsers keep no cookie for longer than 400 days.
            let seconds = u32::try_from(seconds.clamp(0, 400 * 86_400)).unwrap_or_default();
            cookie.expires = Some(now() + f64::from(seconds));
        }
        let above = cookie.domain.strip_prefix('.').filter(|domain| *domain != host);
        let is_own = above.is_none_or(|domain| is_below(host, domain) && !is_public_suffix(domain));
        let secure = if cookie.secure { url.scheme() == "https" } else { cookie.same_site != Some(SameSite::None) };
        (is_own && secure && !(cookie.name.is_empty() && cookie.value.is_empty())).then_some(cookie)
    }
}

/// Whether two addresses belong to the same site: the same scheme and the same registrable domain.
pub(crate) fn same_site(one: &Url, other: &Url) -> bool {
    let site = |url: &Url| url.domain().and_then(psl::domain_str).or(url.host_str()).map(str::to_owned);
    one.scheme() == other.scheme() && site(one) == site(other)
}

fn is_below(host: &str, domain: &str) -> bool {
    host.strip_suffix(domain).is_some_and(|rest| rest.ends_with('.')) && host.parse::<std::net::IpAddr>().is_err()
}

/// A domain under which anyone can get a name, such as `co.uk` or `github.io`.
fn is_public_suffix(domain: &str) -> bool {
    // A dot at the end changes nothing about who can get a name.
    let domain = domain.trim_end_matches('.');
    psl::suffix_str(domain) == Some(domain)
}

fn covers(folder: &str, path: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.is_empty() || folder.ends_with('/') || rest.starts_with('/'))
}

/// Seconds since 1970.
fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs_f64()
}

/// Reads the many ways in which sites write a date, by the algorithm of RFC 6265. Also in seconds since 1970.
fn date(text: &str) -> Option<f64> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != ':') {
        let number = &word[..word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len()];
        if time.is_none() && word.contains(':') {
            let mut parts = word.split(':').map(str::parse);
            time = Some((parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?));
        } else if day.is_none() && (1..=2).contains(&number.len()) {
            day = number.parse().ok();
        } else if let Some((at, _)) = (1..).zip(MONTHS).find(|(_, name)| word.to_ascii_lowercase().starts_with(name)) {
            month = month.or(Some(at));
        } else if year.is_none() && (2..=4).contains(&number.len()) {
            year = number.parse().ok().map(|year| match year {
                70..=99 => year + 1900,
                0..=69 => year + 2000,
                _ => year,
            });
        }
    }
    let (hour, minute, second) = time?;
    let date = civil::DateTime::new(year?, month?, day?, hour, minute, second, 0).ok()?;
    let since = date.duration_since(civil::date(1970, 1, 1).into());
    // Anything earlier is over just the same.
    Some(since.as_secs_f64().max(0.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn set(jar: &mut Cookies, from: &str, cookies: &[&str]) {
        let headers = cookies.iter().map(|cookie| ("set-cookie".to_owned(), (*cookie).to_owned()));
        jar.store(&url(from), &Headers(headers.collect()));
    }

    fn sent(jar: &Cookies, to: &str) -> String {
        jar.header(&url(to)).unwrap_or_default()
    }

    #[test]
    fn cookies_go_only_where_they_belong() {
        let mut jar = Cookies::default();
        set(
            &mut jar,
            "https://www.shop.co.uk/a/b/page",
            &[
                "here=1",
                "all=2; Domain=.Shop.co.uk; Path=/",
                "deep=3; path=/a/b/c",
                "safe=4; Secure; HttpOnly; Path=/; SameSite=None",
                "everyone=5; Domain=co.uk",
                "stranger=6; Domain=other.co.uk",
                "sibling=7; Domain=api.shop.co.uk",
                "third=8; SameSite=None; Path=/",
            ],
        );
        assert_eq!(sent(&jar, "https://www.shop.co.uk/a/b/"), "here=1; all=2; safe=4");
        assert_eq!(sent(&jar, "https://www.shop.co.uk/a/b/c?q"), "deep=3; here=1; all=2; safe=4");
        assert_eq!(sent(&jar, "https://www.shop.co.uk/a/bc"), "all=2; safe=4");
        assert_eq!(sent(&jar, "http://www.shop.co.uk/"), "all=2");
        assert_eq!(sent(&jar, "https://shop.co.uk/a/b/"), "all=2");
        assert_eq!(sent(&jar, "https://m.www.shop.co.uk/a/b/"), "all=2");
        assert_eq!(sent(&jar, "https://notshop.co.uk/"), "");

        // Anyone can get a name under github.io, so its cookies stay with the host that is one.
        let mut jar = Cookies::default();
        set(&mut jar, "https://someone.github.io/", &["x=1; Domain=github.io", "y=2; Domain=someone.github.io"]);
        assert_eq!(sent(&jar, "https://someone.github.io/"), "y=2");
        set(&mut jar, "https://shop.com./", &["dot=1; Domain=com."]);
        assert_eq!(sent(&jar, "https://bank.com./"), "");
        set(&mut jar, "http://93.184.216.34/", &["ip=1", "ip2=1; Domain=184.216.34"]);
        assert_eq!(sent(&jar, "http://93.184.216.34/"), "ip=1");
        set(&mut jar, "http://plain.example/", &["secure=1; Secure"]);
        assert_eq!(sent(&jar, "https://plain.example/"), "");
    }

    #[test]
    fn cookies_change_and_end() {
        let mut jar = Cookies::default();
        let site = "https://example.org/";
        set(
            &mut jar,
            site,
            &["a=1", "b=2", "c=3; Max-Age=60", "d=x=y; Max-Age=-1; Expires=Fri, 01 Jan 2100 00:00:00 GMT"],
        );
        set(&mut jar, site, &["a=4", "=lonely", "=", "; Path=/", "e=\u{1}"]);
        assert_eq!(sent(&jar, site), "a=4; b=2; c=3; lonely");
        set(&mut jar, site, &["a=; Expires=Thu, 01-Jan-1970 00:00:01 GMT", "b=; Max-Age=0", "=; Path=/"]);
        assert_eq!(sent(&jar, site), "c=3; lonely");
    }

    #[test]
    fn dates_are_read_in_every_common_form() {
        // Seconds from `date --date='2026-10-21 07:28:00 UTC' +%s`.
        for text in [
            "Wed, 21 Oct 2026 07:28:00 GMT",
            "Wed, 21-Oct-2026 07:28:00 GMT",
            "Wednesday, 21-Oct-26 07:28:00 GMT",
            "Wed Oct 21 07:28:00 2026",
            "21 oct 2026 7:28:00",
        ] {
            assert_eq!(date(text), Some(1_792_567_680.0), "{text}");
        }
        assert_eq!(date("Thu, 29 Feb 2024 23:59:59 GMT"), Some(1_709_251_199.0));
        assert_eq!(date("Mon, 01 Jan 1601 00:00:00 GMT"), Some(0.0));
        for text in
            ["", "tomorrow", "Wed, 21 Oct 2026", "Wed, 32 Oct 2026 07:28:00 GMT", "Wed, 21 Oct 2026 24:28:00 GMT"]
        {
            assert_eq!(date(text), None, "{text}");
        }
    }
}
