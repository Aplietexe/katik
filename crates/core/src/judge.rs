//! Did the requested page arrive?

mod address;
mod provider;
mod wording;

use crate::{
    listing::Remote,
    verdict::{Cause, Evidence, Failure, Reason, Stage},
};
use url::Url;
use wording::Wording;

/// Header names are lower case. A name can occur more than once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Headers(pub Vec<(String, String)>);

impl Headers {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == name).map(|(_, value)| value.as_str())
    }
}

/// What the HTML reader learned about a document.
#[derive(Clone, Default, PartialEq)]
pub struct Page {
    pub title: String,
    pub headings: String,
    pub summary: String,
    pub text: String,
    pub rest: String,
    pub code: String,
    pub ids: String,
    pub own: usize,
    pub prose: usize,
    pub hidden: usize,
    pub data: usize,
    pub links: usize,
    pub media: usize,
    pub frames: usize,
    pub scripts: usize,
    /// The document sends visitors on to another address within seconds.
    pub refresh: bool,
    /// The site says that readers pay for this page, or for a part of it.
    pub paid: bool,
    /// The weight of that part, if the site names it. 0 if it didn't send it.
    pub sold: Option<usize>,
    pub canonical: Option<Url>,
}

/// Roughly how much a text says, counted in Latin letters. Chinese and Japanese say more in fewer characters.
pub fn weight(text: &str) -> usize {
    let one = |c: char| if ('\u{2e80}'..='\u{d7ff}').contains(&c) { 2 } else { 1 };
    text.chars().filter(|c| c.is_alphanumeric()).map(one).sum()
}

pub enum Body<'a> {
    Html(&'a Page),
    /// JSON and other text.
    Text(&'a str),
    Binary,
}

pub struct Arrival<'a> {
    pub requested: &'a Url,
    /// After redirects.
    pub address: &'a Url,
    pub status: u16,
    pub headers: &'a Headers,
    pub end: End,
    /// Set if scripts have run in the browser. `status` and `headers` still belong to the last document.
    pub browser: Option<&'a Scripts>,
    pub body: Body<'a>,
}

/// How a transfer ended once a response had started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Complete,
    /// The site closed the connection early.
    Cut,
    /// Time ran out.
    Late,
}

/// What happened while a page's scripts ran.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scripts {
    /// Requests for data that a site refused, with the status.
    pub refused: Vec<(Url, u16)>,
}

/// Why no document arrived at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Silence {
    /// No connection. The text says why and contains no remote text.
    Unreachable(String),
    /// The site closed the connection, perhaps during the TLS handshake.
    Cut,
    Timeout {
        connected: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// The requested content is here. With `paywall`, the site sent it in full behind a payment notice.
    Readable { paywall: bool },
    /// For `Payment`, the document may still hold a free preview.
    Failed(Failure, Hope),
}

/// Which further attempts could still bring the content. None if there's strong evidence against all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hope {
    pub other_identity: bool,
    /// The page is empty until its scripts run, or its check may clear by itself.
    pub scripts: bool,
}

/// Why a page isn't what was asked for.
struct Obstacle {
    reason: Reason,
    cause: Cause,
    stage: Stage,
    finding: &'static str,
    quote: Option<String>,
    by: Option<&'static str>,
    open_from: Option<String>,
    /// Could scripts bring the content?
    scripts: bool,
}

impl Obstacle {
    fn new(reason: Reason, cause: Cause, stage: Stage, finding: &'static str) -> Self {
        Self { reason, cause, stage, finding, quote: None, by: None, open_from: None, scripts: false }
    }

    /// From a notice in one of the page's lines.
    fn noticed((wording, line): (&Wording, &str), lines: &[&str]) -> Self {
        let found = Self::new(wording.reason, wording.cause, Stage::Document, wording.finding).quote(line);
        let served = || lines.iter().find_map(|line| wording::served(line));
        let open_from = if wording.reason == Reason::Country { served() } else { None };
        let scripts = wording.reason == Reason::Check && wording.finding != wording::CAPTCHA;
        Self { open_from, scripts, ..found }
    }

    fn quote(mut self, quote: impl AsRef<str>) -> Self {
        let quote: String = quote.as_ref().trim().chars().take(300).collect();
        self.quote = Some(quote).filter(|quote| !quote.is_empty());
        self
    }

    fn scripts(self, scripts: bool) -> Self {
        Self { scripts, ..self }
    }
}

pub fn judge(arrival: &Arrival<'_>) -> Finding {
    let obstacle = match &arrival.body {
        // An archive keeps pages as they were, checks and refusals included.
        Body::Html(page) if arrival.headers.get("memento-datetime").is_some() && page.own > 0 => None,
        body => announced(arrival).or_else(|| match body {
            Body::Html(page) => obstacle(arrival, page),
            Body::Text(text) => text_obstacle(arrival, text),
            Body::Binary => by_status(arrival.status),
        }),
    };
    match (obstacle, &arrival.body) {
        (Some(found), _) => fail(found, arrival),
        (None, Body::Html(page)) => Finding::Readable { paywall: page.paid || Offer::find(page).is_some() },
        (None, _) => Finding::Readable { paywall: false },
    }
}

fn fail(found: Obstacle, arrival: &Arrival<'_>) -> Finding {
    let turned_away = matches!(found.reason, Reason::Check | Reason::Refused | Reason::RateLimit | Reason::Country);
    let provider = if turned_away { provider::find(arrival) } else { None };
    let is_strict = found.reason == Reason::Check && provider.as_ref().is_some_and(|provider| provider.is_strict);
    let hope = Hope {
        other_identity: matches!(found.reason, Reason::Check | Reason::Refused | Reason::RateLimit | Reason::Cut)
            && matches!(found.cause, Cause::Client | Cause::Unclear),
        scripts: found.scripts && arrival.browser.is_none() && !is_strict,
    };
    let stage = match found.stage {
        Stage::Document if arrival.browser.is_some() => Stage::Rendered,
        stage => stage,
    };
    let evidence =
        Evidence { stage, finding: found.finding.to_owned(), quote: found.quote.as_deref().map(Remote::new) };
    let failure = Failure::Site {
        reason: found.reason,
        cause: found.cause,
        evidence,
        by: found.by.or(provider.map(|provider| provider.name)),
        retry_after: arrival.headers.get("retry-after").map(Remote::new),
        open_from: found.open_from.as_deref().map(Remote::new),
    };
    Finding::Failed(failure, hope)
}

/// A header that announces a check or a refusal.
fn announced(arrival: &Arrival<'_>) -> Option<Obstacle> {
    const CHECK: (Reason, Cause, &str) = (Reason::Check, Cause::Client, "A response header announces a check.");
    const REFUSAL: (Reason, Cause, &str) =
        (Reason::Refused, Cause::Client, "A response header says that the site blocked this visitor.");
    const BORDER: (Reason, Cause, &str) =
        (Reason::Country, Cause::Place, "A response header says that the site blocks this country.");
    for (name, start, by, (reason, cause, finding)) in [
        ("cf-mitigated", "challenge", "Cloudflare", CHECK),
        ("x-amzn-waf-action", "challenge", "AWS", CHECK),
        ("x-amzn-waf-action", "captcha", "AWS", CHECK),
        ("x-vercel-mitigated", "challenge", "Vercel", CHECK),
        ("x-vercel-mitigated", "deny", "Vercel", REFUSAL),
        ("sg-captcha", "challenge", "SiteGround", CHECK),
        ("cdn-challenge", "true", "Bunny", CHECK),
        ("x-sucuri-block", "GEO", "Sucuri", BORDER),
    ] {
        if let Some(value) = arrival.headers.get(name).filter(|value| value.starts_with(start)) {
            let found = Obstacle::new(reason, cause, Stage::Headers, finding);
            return Some(Obstacle { by: Some(by), ..found.quote(format!("{name}: {value}")) });
        }
    }
    None
}

fn by_status(status: u16) -> Option<Obstacle> {
    let (reason, cause, finding) = match status {
        200..=299 | 404 | 410 => return None,
        401 => (Reason::Login, Cause::Page, "The site asks for an account."),
        402 => (Reason::Payment, Cause::Page, "The site asks for a payment."),
        403 | 405 | 406 | 418 | 451 | 999 => (Reason::Refused, Cause::Unclear, "The site refused the request."),
        429 => (Reason::RateLimit, Cause::Client, "The site limits requests."),
        500.. => (Reason::SiteError, Cause::Page, "The site reported an error."),
        _ => (Reason::SiteError, Cause::Unclear, "The site couldn't answer the request."),
    };
    Some(Obstacle::new(reason, cause, Stage::Headers, finding).quote(status.to_string()))
}

fn text_obstacle(arrival: &Arrival<'_>, text: &str) -> Option<Obstacle> {
    let status = arrival.status;
    if let Some(refusal) = by_status(status) {
        let short = &text[..text.floor_char_boundary(2000)];
        // The strings of JSON count as lines.
        let lines: Vec<&str> =
            short.split(if short.trim_start().starts_with(['{', '[']) { '"' } else { '\n' }).collect();
        let told = lines.iter().filter(|line| line.trim().contains(' ')).max_by_key(|line| line.len());
        return Some(explained(refusal, arrival, lines.iter().copied(), told.unwrap_or(&"")));
    }
    let empty = text.trim().is_empty() && !is_absent(status);
    empty.then(|| Obstacle::new(Reason::Empty, Cause::Unclear, Stage::Document, "The response is empty."))
}

/// What a site says can explain more than the status it sent. Otherwise `told` goes with the status.
fn explained<'a>(
    refusal: Obstacle,
    arrival: &Arrival<'_>,
    lines: impl Iterator<Item = &'a str>,
    told: &str,
) -> Obstacle {
    let status = arrival.status;
    let lines: Vec<&str> = lines.collect();
    let outweighs = |reason| match reason {
        Reason::Check | Reason::Country | Reason::Login => true,
        Reason::RateLimit => status != 401,
        Reason::Refused => !matches!(status, 401 | 429),
        Reason::SiteError => !matches!(status, 401 | 403 | 429),
        _ => false,
    };
    if let Some(found) = wording::notice(lines.iter().copied(), |wording| outweighs(wording.reason)) {
        return Obstacle::noticed(found, &lines);
    }
    let turned_away = matches!(refusal.reason, Reason::Login | Reason::Refused | Reason::RateLimit);
    if turned_away && provider::find(arrival).is_some_and(|provider| provider.checks) {
        let finding = "The page holds the code of a check.";
        return Obstacle::new(Reason::Check, Cause::Client, Stage::Document, finding).quote(told).scripts(true);
    }
    if told.is_empty() { refusal } else { refusal.quote(told) }
}

/// The site's own page about an address that leads nowhere.
fn is_absent(status: u16) -> bool {
    matches!(status, 404 | 410)
}

fn obstacle(arrival: &Arrival<'_>, page: &Page) -> Option<Obstacle> {
    let Arrival { requested, address, status, .. } = *arrival;
    let moved = !address::same(requested, address);
    let title = page.title.trim();
    let scripted = page.scripts > 0 || page.refresh;

    if moved && address::is_login(address) && !address::is_login(requested) {
        let finding = "The site sent the visit to a sign-in page.";
        return Some(Obstacle::new(Reason::Login, Cause::Page, Stage::Redirect, finding).quote(address.as_str()));
    }
    if moved && page.own < 2000 && address::is_check(address) && !address::is_check(requested) {
        let found = Obstacle::new(Reason::Check, Cause::Client, Stage::Redirect, "The site sent the visit to a check.");
        return Some(found.quote(address.as_str()).scripts(true));
    }
    if let Some(found) = bare(page).filter(|_| arrival.end == End::Complete) {
        return Some(found);
    }
    if let Some(refusal) = by_status(status) {
        let is_article = page.prose >= 1500 && address::is_named(requested, page);
        let told = if title.is_empty() { page.text.lines().next().unwrap_or_default() } else { title };
        return (!is_article).then(|| explained(refusal, arrival, opening(page, 1500), told));
    }

    let offer = Offer::find(page);
    // An article can say that somebody wasn't found.
    let missing = offer.is_none() && says_missing(page);
    if page.own < 600 && page.links < 100 {
        let fits = |wording: &Wording| match wording.reason {
            Reason::Check | Reason::Country | Reason::Login => true,
            Reason::Empty => !missing && page.own < 200 && page.links < 10,
            _ => !missing && page.own < 450,
        };
        // A notice opens the page.
        let lines: Vec<&str> = opening(page, 200).collect();
        if let Some(found) = wording::notice(lines.iter().copied(), fits) {
            let found = Obstacle::noticed(found, &lines);
            let scripts = found.scripts || found.reason == Reason::SiteError && scripted;
            return Some(found.scripts(scripts));
        }
        if !address::is_login(requested) && (wording::names_login(title) || wording::names_login(&page.headings)) {
            let found = Obstacle::new(Reason::Login, Cause::Page, Stage::Document, "The page is a sign-in form.");
            return Some(found.quote(title));
        }
    }
    if page.refresh && page.own < 600 && arrival.browser.is_none() && !is_absent(status) {
        let finding = "The page only sends visitors on to another address.";
        return Some(Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding).scripts(true));
    }
    if missing || is_absent(status) && (page.own > 15 || arrival.browser.is_some() || !scripted) {
        return None;
    }

    // The status is fine. Is it the page that was asked for, and all of it?
    if moved && address::leads_elsewhere(requested, address, page) || address::names_another(requested, page) {
        let finding = "The site answered with a page about something else.";
        let found = Obstacle::new(Reason::Empty, Cause::Page, Stage::Redirect, finding).quote(address.as_str());
        // Only scripts can load what the part after the # names.
        return Some(found.scripts(scripted && address.fragment().is_some()));
    }
    if arrival.end != End::Complete {
        return unfinished(page, arrival.end);
    }
    if let Some(offer) = offer.as_ref().filter(|offer| !offer.stands_beside_everything(page)) {
        let finding = "The site offers the rest of the page to readers who pay.";
        return Some(Obstacle::new(Reason::Payment, Cause::Page, Stage::Document, finding).quote(offer.line));
    }
    if let Some(found) = blank(page, arrival) {
        return Some(found);
    }
    // The article stands in the part that the site names, or else in the page, or in the data for search engines.
    let sent = page.sold.unwrap_or(page.prose + page.hidden).max(page.data);
    if page.paid && offer.is_none() && sent < 1500 {
        let finding = "The site marks the page as paid and shows only a part of it.";
        let found = Obstacle::new(Reason::Payment, Cause::Page, Stage::Document, finding);
        // Scripts never added to a preview.
        return Some(found.scripts(scripted && page.prose < 200));
    }
    let is_pdf = requested.path().to_ascii_lowercase().ends_with(".pdf");
    if is_pdf && !address::is_named(requested, page) {
        let finding = "The address names a PDF, but the site sent a web page.";
        return Some(Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding).quote(title));
    }
    if address::is_unrelated(requested, page) {
        let finding = "The page mentions none of the words in its address.";
        let found = Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding);
        return Some(found.quote(title).scripts(scripted));
    }
    None
}

/// The title and the lines that start within the first letters of a page.
fn opening(page: &Page, letters: usize) -> impl Iterator<Item = &str> {
    let mut said = 0;
    std::iter::once(page.title.trim()).chain(page.text.lines().take_while(move |line| {
        let before = said;
        said += weight(line);
        before < letters
    }))
}

fn says_missing(page: &Page) -> bool {
    let text = if page.own < 600 { page.text.as_str() } else { "" };
    wording::says_missing([&page.title, &page.headings, text].into_iter().flat_map(str::lines))
}

/// A page without text whose few scripts do one thing, such as a check.
fn bare(page: &Page) -> Option<Obstacle> {
    if page.own >= 30 || page.links >= 3 || page.scripts > 3 || page.code.len() > 20_000 {
        return None;
    }
    // Cloudflare adds this script to ordinary pages.
    let code = page.code.to_lowercase().replace("challenge-platform", "");
    if code.contains("authwall") {
        let finding = "The page only leads to a sign-in form.";
        return Some(Obstacle::new(Reason::Login, Cause::Page, Stage::Document, finding).quote("authwall"));
    }
    let signs = ["reload(", "submit(", "document.cookie", "challenge", "verif", "captcha", "incapsula", "/tspd/"];
    signs.iter().any(|sign| code.contains(sign)).then(|| {
        let finding = "The page holds only the code of a check.";
        Obstacle::new(Reason::Check, Cause::Client, Stage::Document, finding).quote(page.title.trim()).scripts(true)
    })
}

/// The start of a page counts if it holds a paragraph, mostly text without links, or more than a menu.
fn unfinished(page: &Page, end: End) -> Option<Obstacle> {
    let (reason, finding) = match end {
        End::Late => (Reason::Timeout, "Time ran out before any requested content arrived."),
        _ => (Reason::Cut, "The site closed the connection before any requested content arrived."),
    };
    let all = weight(&page.text);
    let is_start = page.prose + page.hidden + page.data >= 200 || page.own >= 150 && 2 * page.own > all || all >= 4000;
    (!is_start).then(|| Obstacle::new(reason, Cause::Unclear, Stage::Document, finding))
}

/// Is there nothing to read, and why?
fn blank(page: &Page, arrival: &Arrival<'_>) -> Option<Obstacle> {
    let scripted = page.scripts > 0 || page.refresh;
    let is_named = !page.title.trim().is_empty() || !page.headings.is_empty();
    let content = page.own.saturating_sub(weight(&page.headings)) + page.hidden + page.data;
    // A list of links is content.
    let is_list = page.links >= 15 && weight(&page.text) >= 100;
    let is_short = content < 200 && !is_list;
    let loading = page.text.lines().find(|line| wording::says_loading(line));
    let is_blank = match arrival.browser {
        // A page that is short by nature still says something about its title, and more than a menu or a button.
        Some(_) => is_short && (said(page) < 36 || !address::repeats_title(arrival.address, page)),
        // Scripts can still fill the page.
        None if scripted => is_short || content < 1000 && (!is_named || !is_list && loading.is_some()),
        None => page.own + page.hidden + page.data + page.links == 0 && (page.media == 0 || !is_named),
    };
    if !is_blank || page.frames > 0 {
        return None;
    }
    if let Some((refused, status)) = arrival.browser.and_then(|scripts| scripts.refused.first()) {
        let (reason, cause) = match status {
            429 => (Reason::RateLimit, Cause::Client),
            _ => (Reason::Refused, Cause::Unclear),
        };
        let finding = "The page stayed empty because the site refused its requests for data.";
        return Some(Obstacle::new(reason, cause, Stage::Rendered, finding).quote(format!("{status} {refused}")));
    }
    let cause = if !scripted && page.title.trim().is_empty() { Cause::Unclear } else { Cause::Page };
    let text = page.text.lines().collect::<Vec<_>>().join(" ");
    let (finding, told) = match loading {
        Some(line) => ("The page is still loading.", line),
        None => ("The page holds no content.", if text.is_empty() { page.title.trim() } else { &text }),
    };
    Some(Obstacle::new(Reason::Empty, cause, Stage::Document, finding).quote(told).scripts(scripted))
}

/// How much a page says apart from its headings and from signs that it's still loading.
fn said(page: &Page) -> usize {
    let is_heading = |line: &str| page.headings.lines().any(|heading| heading == line);
    page.text.lines().filter(|line| !is_heading(line) && !wording::says_loading(line)).map(weight).sum()
}

/// A line that offers the rest of the page to readers who pay, and how much stands above and below it.
struct Offer<'a> {
    line: &'a str,
    before: usize,
    after: usize,
}

impl<'a> Offer<'a> {
    fn find(page: &'a Page) -> Option<Self> {
        let (mut before, mut last) = (0, "");
        let mut lines = page.text.lines();
        while let Some(line) = lines.next() {
            let breaks_off = last.ends_with('…') || last.ends_with("...");
            if wording::sells(line) || breaks_off && wording::asks_subscribers(line) {
                return Some(Self { line, before, after: lines.map(weight).filter(|own| *own >= 80).sum() });
            }
            before += weight(line);
            if weight(line) >= 80 {
                last = line;
            }
        }
        None
    }

    /// Did the site send everything anyway? The article can stand below the offer, in hidden parts or in the data for
    /// search engines.
    fn stands_beside_everything(&self, page: &Page) -> bool {
        self.after > 10_000 || page.hidden + page.data > 1000.max(self.before + self.before / 4)
    }
}

/// Judges a visit that brought no document at all.
pub fn judge_silence(silence: &Silence) -> Finding {
    let (reason, finding, other_identity) = match silence {
        Silence::Unreachable(why) => (Reason::Unreachable, why.as_str(), false),
        Silence::Cut => (Reason::Cut, "The site closed the connection without an answer.", true),
        Silence::Timeout { connected: true } => {
            (Reason::Timeout, "The site accepted the connection but didn't answer in time.", false)
        }
        Silence::Timeout { connected: false } => {
            (Reason::Timeout, "Time ran out before the site accepted a connection.", false)
        }
    };
    let failure = Failure::Site {
        reason,
        cause: Cause::Unclear,
        evidence: Evidence { stage: Stage::Connection, finding: finding.to_owned(), quote: None },
        by: None,
        retry_after: None,
        open_from: None,
    };
    Finding::Failed(failure, Hope { other_identity, scripts: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Such as "Login Page, other identity: An API key is required."
    fn told(finding: Finding) -> String {
        match finding {
            Finding::Readable { .. } => "readable".to_owned(),
            Finding::Failed(Failure::Site { reason, cause, evidence, .. }, hope) => {
                let other = if hope.other_identity { ", other identity" } else { "" };
                let quote = evidence.quote.map_or(String::new(), |quote| quote.unmarked().to_owned());
                format!("{reason:?} {cause:?}{other}: {quote}")
            }
            Finding::Failed(Failure::Katik(problem), _) => problem,
        }
    }

    fn visit(status: u16, body: Body<'_>) -> String {
        let address = Url::parse("https://api.example.org/v1/tides?port=north").unwrap();
        let headers = Headers::default();
        let end = End::Complete;
        told(judge(&Arrival {
            requested: &address,
            address: &address,
            status,
            headers: &headers,
            end,
            browser: None,
            body,
        }))
    }

    #[test]
    fn answers_without_html() {
        for (status, body, expected) in [
            (200, r#"{"error": "none", "tides": [1.2, 0.4]}"#, "readable"),
            (200, " \n", "Empty Unclear: "),
            (404, r#"{"message": "No such port."}"#, "readable"),
            (401, r#"{"code": 7, "message": "An API key is required."}"#, "Login Page: An API key is required."),
            (403, "", "Refused Unclear, other identity: 403"),
            (403, r#"{"error": "Members only"}"#, "Login Page: Members only"),
            (
                403,
                "Access denied.\nVerify that you are human.",
                "Check Client, other identity: Verify that you are human.",
            ),
            (429, "Too many requests", "RateLimit Client, other identity: Too many requests"),
            (
                429,
                r#"{"error": "The daily quota of this API is used up."}"#,
                "RateLimit Page: The daily quota of this API is used up.",
            ),
            (502, "upstream timed out", "SiteError Page: upstream timed out"),
        ] {
            assert_eq!(visit(status, Body::Text(body)), expected);
        }
        assert_eq!(visit(200, Body::Binary), "readable");
        assert_eq!(visit(403, Body::Binary), "Refused Unclear, other identity: 403");
    }

    #[test]
    fn no_answer_at_all() {
        for (silence, expected) in [
            (Silence::Unreachable("No such host.".into()), "Unreachable Unclear: "),
            (Silence::Cut, "Cut Unclear, other identity: "),
            (Silence::Timeout { connected: true }, "Timeout Unclear: "),
            (Silence::Timeout { connected: false }, "Timeout Unclear: "),
        ] {
            assert_eq!(told(judge_silence(&silence)), expected);
        }
    }
}
