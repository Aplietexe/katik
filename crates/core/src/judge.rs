mod address;
mod wording;

use url::Url;

/// Header names are lower case. A name can occur more than once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers(pub Vec<(String, String)>);

impl Headers {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }
}

/// What the HTML reader learned about a document. Letters include digits.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Page {
    pub title: String,
    /// One line for each block outside menus and notices, unless it's a link or a button as a whole.
    pub text: String,
    /// Scripts, their addresses, those of forms, and the ids of elements.
    pub code: String,
    /// Those of `text` outside links and buttons, and those of the article as the site gives it to search engines.
    pub letters: usize,
    /// How many scripts and refreshes could change the page.
    pub scripts: usize,
}

pub struct Arrival<'a> {
    pub requested: &'a Url,
    /// After redirects.
    pub address: &'a Url,
    pub status: u16,
    pub headers: &'a Headers,
    /// None if it isn't HTML.
    pub page: Option<&'a Page>,
    /// Set if the page's scripts have run. `status` and `headers` still belong to the document.
    pub scripts: Option<Scripts>,
    /// The site already turned Katik away during this visit.
    pub was_blocked: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Scripts {
    /// A check stopped a request of the page for data.
    pub refused: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Judgment {
    /// The site turned Katik away. Somebody else may still get the page.
    pub is_block: bool,
    /// Scripts may still bring more, such as the text of the page or the end of a check.
    pub needs_scripts: bool,
}

/// With less text, the rest of a page may come with its scripts.
const LITTLE: usize = 1000;
/// With more text than this, a page whose scripts have run isn't worth waiting for until it stops loading.
const HARDLY_ANY: usize = 200;
/// A page that only turns a visitor away has less text than this.
const MAX_NOTICE_LETTERS: usize = 700;

/// Sites send this status while they check a visitor or still prepare the page.
const NOT_YET: u16 = 202;

/// What only checks leave in a page, in lower case. The others show in the status or the words.
const CHECKS: [&str; 2] = ["/validatecaptcha", "anubis_challenge"];
/// These checks never let a browser through without a person's help. Some of them occur on ordinary pages too.
const NEED_A_PERSON: [&str; 13] = [
    "/authwall?",
    "/validatecaptcha",
    "_cf_chl",
    "_fs-ch-",
    "altcha",
    "captcha-delivery.com",
    "challenges.cloudflare.com",
    "cloudflare ray id",
    "friendlycaptcha",
    "gokuprops",
    "kpsdk.start",
    "px-captcha",
    "recaptcha",
];

/// Headers that announce a block, with how their values start.
const HEADERS: [(&str, &str); 5] = [
    ("cf-mitigated", "challenge"),
    ("sg-captcha", "challenge"),
    ("x-sucuri-block", "GEO"),
    ("x-vercel-mitigated", "challenge"),
    ("x-vercel-mitigated", "deny"),
];

/// The button that accepts the cookies of a site which asks about them in place of its pages. Each was tried by hand.
pub fn accept_button(address: &Url) -> Option<&'static str> {
    // Newspapers of DPG Media, such as ad.nl and hln.be.
    matches!(address.host_str(), Some("myprivacy.dpgmedia.nl" | "myprivacy.dpgmedia.be")).then_some("#pg-accept-btn")
}

pub fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

pub fn announces_block(headers: &Headers) -> bool {
    HEADERS.iter().any(|(name, start)| headers.get(name).is_some_and(|value| value.starts_with(start)))
}

pub fn judge(arrival: &Arrival<'_>) -> Judgment {
    let Arrival { requested, address, status, .. } = *arrival;
    let is_refused = announces_block(arrival.headers)
        || match status {
            NOT_YET => true,
            200..=299 | 404 | 410 => false,
            // This is how an API asks everybody for a key.
            401 => arrival.page.is_some(),
            // Everybody gets the site's own errors, unless one comes after a block.
            400 | 500..=599 => arrival.was_blocked,
            // In doubt, the status is about this visitor.
            _ => true,
        };
    let page = arrival.page.filter(|_| !matches!(status, 404 | 410));
    let Some(page) = page else {
        let needs_scripts = arrival.page.is_some_and(|page| page.letters == 0 && page.scripts > 0);
        return Judgment { is_block: is_refused, needs_scripts };
    };

    let code = [&*page.code, &page.text].concat().to_lowercase();
    let holds = |marks: &[&str]| marks.iter().any(|mark| code.contains(mark));
    let notice = notice(page, status, requested);
    let is_check = status == NOT_YET
        || notice == Some(wording::Notice::Check)
        || address::is_check(address, requested)
        || page.letters < LITTLE && holds(&CHECKS)
        || is_only_a_check(page);
    let is_block = is_refused
        || is_check
        || notice.is_some()
        || address::is_login_for_suspects(address, requested)
        || page.letters < LITTLE && arrival.scripts.is_some_and(|scripts| scripts.refused);

    let has_little = page.letters
        < match arrival.scripts {
            // Errors are short by nature.
            _ if status >= 400 => 1,
            None => LITTLE,
            Some(_) => HARDLY_ANY,
        };
    // Vercel's check never lets the browser through either.
    let needs_a_person = holds(&NEED_A_PERSON) || arrival.headers.get("x-vercel-mitigated").is_some();
    // Scripts may have removed their own elements.
    let can_change = page.scripts > 0 || arrival.scripts.is_some();
    let needs_scripts = can_change
        && if is_block { is_check && !needs_a_person } else { has_little || accept_button(address).is_some() };
    Judgment { is_block, needs_scripts }
}

fn notice(page: &Page, status: u16, requested: &Url) -> Option<wording::Notice> {
    let title = page.title.trim();
    let is_long = status < 400 && page.letters >= MAX_NOTICE_LETTERS;
    // The title of a notice doesn't name what was asked for.
    let is_ordinary = is_long || address::is_named_by(requested, title);
    if is_ordinary { None } else { wording::notice(title, page.text.lines()) }
}

/// A page without text whose few scripts do one thing.
fn is_only_a_check(page: &Page) -> bool {
    if letters(&page.text) >= 30 || page.scripts > 3 || page.code.len() > 20_000 {
        return false;
    }
    let code = page.code.to_lowercase();
    let signs = ["reload(", "submit(", "challenge", "verif", "captcha", "incapsula", "/tspd/"];
    signs.iter().any(|sign| code.contains(sign))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responses_without_html_are_judged_by_their_status() {
        let address = Url::parse("https://api.example.org/v1/tides?port=north").unwrap();
        let is_block = |status, headers: &[(&str, &str)], was_blocked| {
            let headers = Headers(headers.iter().map(|(name, value)| ((*name).into(), (*value).into())).collect());
            let (requested, headers) = (&address, &headers);
            judge(&Arrival { requested, address: requested, status, headers, page: None, scripts: None, was_blocked })
                .is_block
        };
        for (status, expected) in
            [(200, false), (202, true), (401, false), (403, true), (404, false), (429, true), (502, false)]
        {
            assert_eq!(is_block(status, &[], false), expected, "{status}");
        }
        // The site may turn away Katik's own name this way, after a check turned away Chrome.
        assert!(is_block(502, &[], true) && !is_block(404, &[], true));
        assert!(is_block(200, &[("cf-mitigated", "challenge")], false));
    }
}
