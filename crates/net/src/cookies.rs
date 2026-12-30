//! The cookies of one visit, by the rules of RFC 6265 and its successor.

use katik_core::judge::Headers;
use std::{
    cmp::Reverse,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use url::{Host, Url};

/// In the order they were first set.
#[derive(Clone, Debug, Default)]
pub struct Cookies(Vec<Cookie>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// Lower case, without a dot in front.
    pub domain: String,
    /// The cookie also goes to subdomains.
    pub subdomains: bool,
    pub path: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
    /// None if the cookie has no end of its own.
    pub expires: Option<SystemTime>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SameSite {
    Strict,
    Lax,
    None,
}

impl Cookies {
    /// The `Cookie` header for a document.
    pub fn header(&self, url: &Url) -> Option<String> {
        let now = SystemTime::now();
        let host = url.host_str()?;
        let fits = |cookie: &&Cookie| {
            let domain = cookie.domain == host || cookie.subdomains && is_below(host, &cookie.domain);
            domain
                && covers(&cookie.path, url.path())
                && (!cookie.secure || url.scheme() == "https")
                && cookie.expires.is_none_or(|end| end > now)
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

    pub fn all(&self) -> &[Cookie] {
        &self.0
    }

    /// Adds a cookie or replaces the one with the same name, domain and path.
    pub fn put(&mut self, cookie: Cookie) {
        let key =
            |cookie: &Cookie| (cookie.name.clone(), cookie.domain.clone(), cookie.subdomains, cookie.path.clone());
        match self.0.iter_mut().find(|old| key(old) == key(&cookie)) {
            Some(old) => *old = cookie,
            None => self.0.push(cookie),
        }
    }
}

impl Cookie {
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
            subdomains: false,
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
                    cookie.subdomains = domain != host || !is_public_suffix(&domain);
                    cookie.domain = domain;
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
            let seconds = u64::try_from(seconds).unwrap_or(0).min(400 * 86_400);
            cookie.expires =
                Some(if seconds == 0 { UNIX_EPOCH } else { SystemTime::now() + Duration::from_secs(seconds) });
        }
        let own_domain = cookie.domain == host || is_below(host, &cookie.domain) && !is_public_suffix(&cookie.domain);
        let secure = if cookie.secure { url.scheme() == "https" } else { cookie.same_site != Some(SameSite::None) };
        (own_domain && secure && !(cookie.name.is_empty() && cookie.value.is_empty())).then_some(cookie)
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

/// Reads the many ways in which sites write a date, by the algorithm of RFC 6265.
fn date(text: &str) -> Option<SystemTime> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let (mut time, mut day, mut month, mut year) = (None, None, None, None);
    for word in text.split(|c: char| !c.is_ascii_alphanumeric() && c != ':') {
        let digits = word.len() - word.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let number = word[..digits].parse::<i64>().ok();
        if time.is_none() && word.contains(':') {
            let mut parts = word.split(':').map(str::parse::<i64>);
            time = Some((parts.next()?.ok()?, parts.next()?.ok()?, parts.next()?.ok()?));
        } else if day.is_none() && (1..=2).contains(&digits) {
            day = number;
        } else if let Some(at) = MONTHS.iter().position(|name| word.to_ascii_lowercase().starts_with(name)) {
            month = month.or(Some(at as i64 + 1));
        } else if year.is_none() && (2..=4).contains(&digits) {
            year = number.map(|year| match year {
                70..=99 => year + 1900,
                0..=69 => year + 2000,
                _ => year,
            });
        }
    }
    let ((hour, minute, second), day, month, year) = (time?, day?, month?, year?);
    if !(1..=31).contains(&day) || year < 1601 || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Counts days with years that start in March, so that a leap day comes last.
    let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
    let days = year * 365 + year / 4 - year / 100 + year / 400 + (month * 153 + 2) / 5 + day - 719_469;
    let seconds = days * 86_400 + hour * 3600 + minute * 60 + second;
    Some(UNIX_EPOCH + Duration::from_secs(u64::try_from(seconds).unwrap_or(0)))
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
            assert_eq!(date(text), Some(UNIX_EPOCH + Duration::from_secs(1_792_567_680)), "{text}");
        }
        assert_eq!(date("Thu, 29 Feb 2024 23:59:59 GMT"), Some(UNIX_EPOCH + Duration::from_secs(1_709_251_199)));
        assert_eq!(date("Mon, 01 Jan 1601 00:00:00 GMT"), Some(UNIX_EPOCH));
        for text in
            ["", "tomorrow", "Wed, 21 Oct 2026", "Wed, 32 Oct 2026 07:28:00 GMT", "Wed, 21 Oct 2026 24:28:00 GMT"]
        {
            assert_eq!(date(text), None, "{text}");
        }
    }
}
