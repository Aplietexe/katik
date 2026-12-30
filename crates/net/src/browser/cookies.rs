//! Cookies on their way into the browser and back.

use crate::cookies::{Cookie, Cookies, SameSite};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn into_browser(cookie: &Cookie) -> Value {
    let seconds = |end: SystemTime| end.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
    json!({
        "name": cookie.name,
        "value": cookie.value,
        // The dot stands for subdomains.
        "domain": format!("{}{}", if cookie.subdomains { "." } else { "" }, cookie.domain),
        "path": cookie.path,
        "secure": cookie.secure,
        "httpOnly": cookie.http_only,
        "sameSite": cookie.same_site,
        "expires": cookie.expires.map(seconds),
    })
}

/// None if the browser's answer isn't a list of cookies.
pub fn from_browser(mut answer: Value) -> Option<Cookies> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Held {
        name: String,
        value: String,
        domain: String,
        path: String,
        secure: bool,
        http_only: bool,
        same_site: Option<SameSite>,
        /// Seconds since 1970, or negative if the cookie has no end of its own.
        expires: f64,
    }
    let all: Vec<Held> = serde_json::from_value(answer["cookies"].take()).ok()?;
    let mut cookies = Cookies::default();
    for held in all {
        let domain = held.domain.strip_prefix('.');
        cookies.put(Cookie {
            subdomains: domain.is_some(),
            domain: domain.unwrap_or(&held.domain).into(),
            name: held.name,
            value: held.value,
            path: held.path,
            secure: held.secure,
            http_only: held.http_only,
            same_site: held.same_site,
            expires: Duration::try_from_secs_f64(held.expires).ok().map(|end| UNIX_EPOCH + end),
        });
    }
    Some(cookies)
}
