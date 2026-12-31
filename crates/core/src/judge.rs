mod address;
mod provider;
mod wording;

use crate::{
    listing::Remote,
    verdict::{Evidence, Failure, Reason, Stage},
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

/// What the HTML reader learned about a document. Letters include digits.
#[derive(Clone, Default, PartialEq)]
pub struct Page {
    pub title: String,
    pub headings: String,
    /// The headings and the rest of the main part, one line for each block.
    pub text: String,
    /// The lines of `text` that are links or buttons as a whole.
    pub linked_lines: String,
    /// What stands in text fields.
    pub fields: String,
    /// Scripts, their addresses, and the ids of elements and names of places.
    pub code: String,
    /// Menus and footers aren't part of `text`.
    pub menu_letters: usize,
    /// The part of `text` outside links and buttons.
    pub unlinked_letters: usize,
    /// The part of `unlinked_letters` in headings.
    pub heading_letters: usize,
    pub paragraph_letters: usize,
    pub hidden_paragraph_letters: usize,
    /// The article as the site gives it to search engines.
    pub article_data_letters: usize,
    pub links: usize,
    pub frames: usize,
    pub scripts: usize,
    /// The document sends visitors on to another address within seconds.
    pub moves_on: bool,
}

impl Page {
    fn letters_not_shown(&self) -> usize {
        self.hidden_paragraph_letters + self.article_data_letters
    }

    fn lists_links(&self) -> bool {
        self.links >= 15 && letters(&self.text) >= 100
    }

    fn is_doubtful(&self) -> bool {
        self.unlinked_letters + self.letters_not_shown() < MAX_DOUBTFUL_LETTERS
    }

    /// The letters outside links, buttons and headings.
    fn body_letters(&self) -> usize {
        self.unlinked_letters - self.heading_letters
    }

    /// Is there so little that some of it may be missing?
    fn has_little(&self) -> bool {
        self.body_letters() + self.letters_not_shown() < MIN_CONTENT_LETTERS && !self.lists_links() && self.frames == 0
    }

    /// Is there so little that the rest must be missing?
    fn is_sparse(&self) -> bool {
        self.has_little() && (self.body_letters() < MIN_CAPTION_LETTERS || self.title.is_empty())
    }

    /// Text that the page hides doesn't tell whether scripts bring more, as the comments of an issue on GitLab. Links
    /// alone can be a menu, as on RTINGS, whose reviews come with scripts.
    fn scripts_could_add(&self) -> bool {
        let is_index = self.lists_links() && (self.heading_letters > 0 || self.unlinked_letters >= MIN_CONTENT_LETTERS);
        !is_index && self.unlinked_letters + self.article_data_letters < MAX_DOUBTFUL_LETTERS
    }
}

/// A shorter line is a caption, a label or the entry of a menu.
pub const MIN_PARAGRAPH_LETTERS: usize = 80;
/// With less, there's nothing to read unless a page is short by nature.
const MIN_CONTENT_LETTERS: usize = 200;
/// Once scripts have run, a page can be as short as a photo with its caption. With less than this it's empty.
const MIN_CAPTION_LETTERS: usize = 36;
const MIN_ARTICLE_LETTERS: usize = 1500;
/// A page that only tells why the content is missing has less than this.
const MAX_NOTICE_LETTERS: usize = 700;
const MAX_NOTICE_LINKS: usize = 100;
const MAX_LETTERS_BEFORE_A_NOTICE: usize = 200;
/// A longer page holds something to read, whatever its title and its address say.
const MAX_DOUBTFUL_LETTERS: usize = 1000;

pub fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

pub enum Body<'a> {
    Html(&'a Page),
    /// JSON and other text.
    Text(&'a str),
    /// Whatever it holds, only the status can say that it isn't what was asked for.
    File,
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
    /// The site already turned Katik away during this visit.
    pub was_blocked: bool,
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
    pub refused: Vec<Refusal>,
}

/// How a site turned down a page's request for data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub address: Url,
    pub status: u16,
    pub headers: Headers,
}

/// Why no document arrived at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Silence {
    /// No connection. The text says why and contains no remote text.
    Unreachable(String),
    /// The site closed the connection, perhaps during the TLS handshake.
    Cut,
    Timeout,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finding {
    /// This is what a person would get in Chrome at the address, such as the page, a sign-in form or the site's own
    /// error.
    Readable(Rest),
    Failed(Failure, Hope),
}

impl Finding {
    pub fn rest(&self) -> Rest {
        match self {
            Finding::Readable(rest) => *rest,
            Finding::Failed(_, hope) if hope.scripts => Rest::Content,
            Finding::Failed(..) => Rest::Nothing,
        }
    }
}

/// What scripts may still bring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Rest {
    Nothing,
    /// There's something to read, but so little that it may not be all.
    More,
    /// The page lacks what was asked for, such as the results of a search.
    #[default]
    Content,
}

/// Which further attempts could still bring the content. None if there's strong evidence against all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hope {
    pub other_identity: bool,
    /// Scripts may still bring the content, or the check may clear by itself.
    pub scripts: bool,
}

/// Why this isn't what Chrome would show.
struct Obstacle {
    reason: Reason,
    stage: Stage,
    finding: &'static str,
    quote: Option<String>,
    by: Option<&'static str>,
    hope: Hope,
}

impl Obstacle {
    fn new(reason: Reason, stage: Stage, finding: &'static str) -> Self {
        let hope = Hope { other_identity: matches!(reason, Reason::Blocked | Reason::Cut), scripts: false };
        Self { reason, stage, finding, quote: None, by: None, hope }
    }

    /// From a notice in one of the page's lines.
    fn noticed((wording, line): (&Wording, &str)) -> Self {
        Self::new(wording.reason, Stage::Document, wording.finding).quote(line).scripts(wording.is_check)
    }

    fn quote(mut self, quote: impl AsRef<str>) -> Self {
        let quote: String = quote.as_ref().trim().chars().take(300).collect();
        self.quote = Some(quote).filter(|quote| !quote.is_empty());
        self
    }

    /// Could scripts bring the content?
    fn scripts(mut self, scripts: bool) -> Self {
        self.hope.scripts = scripts;
        self
    }

    fn other_identity(mut self, other_identity: bool) -> Self {
        self.hope.other_identity = other_identity;
        self
    }
}

pub fn judge(arrival: &Arrival<'_>) -> Finding {
    let obstacle = announced_by_a_header(arrival.headers).or_else(|| match &arrival.body {
        Body::Html(page) => obstacle(arrival, page),
        Body::Text(text) => text_obstacle(arrival, text),
        Body::File => by_status(arrival),
    });
    match (obstacle, &arrival.body) {
        (Some(found), _) => fail(found, arrival),
        (None, Body::Html(page)) => Finding::Readable(rest(page, arrival)),
        (None, _) => Finding::Readable(Rest::Nothing),
    }
}

/// Can the page still change? In the browser, scripts may have removed their own elements.
fn can_change(page: &Page, arrival: &Arrival<'_>) -> bool {
    arrival.browser.is_some() || page.scripts > 0 || page.moves_on
}

/// What may scripts still bring to a readable page?
fn rest(page: &Page, arrival: &Arrival<'_>) -> Rest {
    let (address, is_first_look) = (arrival.address, arrival.browser.is_none());
    if !can_change(page, arrival) || arrival.status >= 400 {
        return Rest::Nothing;
    }
    if is_first_look && page.scripts_could_add() {
        return Rest::More;
    }
    if says_missing(page, arrival.requested) {
        return Rest::Nothing;
    }
    let is_for_scripts = || address::ignores_search(address, page) || address::lacks_place(address, page);
    let is_shell = if is_first_look { is_for_scripts() } else { page.is_sparse() };
    if is_shell || address::lacks_results(address, page) {
        Rest::Content
    } else if !is_first_look && page.has_little() {
        Rest::More
    } else {
        Rest::Nothing
    }
}

fn fail(found: Obstacle, arrival: &Arrival<'_>) -> Finding {
    let provider = if found.reason == Reason::Blocked { provider::find(arrival) } else { None };
    let is_strict = provider.as_ref().is_some_and(|provider| provider.is_strict);
    let scripts = found.hope.scripts && !is_strict && matches!(arrival.body, Body::Html(_));
    let stage = match found.stage {
        Stage::Document if arrival.browser.is_some() => Stage::Rendered,
        stage => stage,
    };
    let evidence =
        Evidence { stage, finding: found.finding.to_owned(), quote: found.quote.as_deref().map(Remote::new) };
    let failure = Failure::Site {
        reason: found.reason,
        evidence,
        by: found.by.or(provider.map(|provider| provider.name)),
        retry_after: arrival.headers.get("retry-after").map(Remote::new),
    };
    Finding::Failed(failure, Hope { scripts, ..found.hope })
}

fn announced_by_a_header(headers: &Headers) -> Option<Obstacle> {
    for (name, start, by) in [
        ("cf-mitigated", "challenge", "Cloudflare"),
        ("x-vercel-mitigated", "challenge", "Vercel"),
        ("x-vercel-mitigated", "deny", "Vercel"),
        ("sg-captcha", "challenge", "SiteGround"),
        ("x-sucuri-block", "GEO", "Sucuri"),
    ] {
        if let Some(value) = headers.get(name).filter(|value| value.starts_with(start)) {
            let finding = "A response header says that this visit was stopped.";
            let found = Obstacle::new(Reason::Blocked, Stage::Headers, finding);
            return Some(Obstacle { by: Some(by), ..found.quote(format!("{name}: {value}")) });
        }
    }
    None
}

/// Everybody gets the site's own errors, unless one comes after a block. In doubt, any other status is about this visitor.
fn by_status(arrival: &Arrival<'_>) -> Option<Obstacle> {
    let status = arrival.status;
    if is_answer(status) || matches!(status, 400 | 500..=599) && !arrival.was_blocked {
        return None;
    }
    let finding =
        if status == NOT_YET { "The site says that the page isn't ready." } else { "The site refused the request." };
    let found = Obstacle::new(Reason::Blocked, Stage::Headers, finding);
    Some(found.quote(status.to_string()).scripts(status == NOT_YET))
}

fn text_obstacle(arrival: &Arrival<'_>, text: &str) -> Option<Obstacle> {
    // The strings of JSON count as lines.
    let end_of_line = if text.trim_start().starts_with(['{', '[']) { '"' } else { '\n' };
    let start = text[..text.floor_char_boundary(2000)].split(end_of_line);
    let lines: Vec<&str> = start.map(str::trim).filter(|line| line.contains(' ')).collect();
    let told = lines.iter().max_by_key(|line| line.len());
    // This is how an API asks everybody for a key.
    let asks_for_key = arrival.status == 401;
    if let Some(found) = explained(arrival, &lines, told.unwrap_or(&"")).filter(|_| !asks_for_key) {
        return Some(found);
    }
    if !text.trim().is_empty() {
        return None;
    }
    let (reason, finding) = shortfall(arrival.end).unwrap_or((Reason::Empty, "The response is empty."));
    Some(Obstacle::new(reason, Stage::Document, finding).other_identity(reason != Reason::Timeout))
}

/// Why a transfer brought nothing, if it ended early.
fn shortfall(end: End) -> Option<(Reason, &'static str)> {
    match end {
        End::Complete => None,
        End::Late => Some((Reason::Timeout, "Time ran out before any requested content arrived.")),
        End::Cut => Some((Reason::Cut, "The site closed the connection before any requested content arrived.")),
    }
}

/// Why a site sent an error or a refusal. Its words can explain more than the status.
fn explained(arrival: &Arrival<'_>, lines: &[&str], told: &str) -> Option<Obstacle> {
    if is_answer(arrival.status) {
        return None;
    }
    if let Some(found) = wording::notice(lines.iter().copied(), |_, _| true) {
        return Some(Obstacle::noticed(found));
    }
    let by_status = || by_status(arrival).map(|refusal| if told.is_empty() { refusal } else { refusal.quote(told) });
    holds_a_check(arrival, told).or_else(by_status)
}

/// Looks for code that only checks leave in a short page.
fn holds_a_check(arrival: &Arrival<'_>, told: &str) -> Option<Obstacle> {
    provider::find(arrival).filter(|provider| provider.surely_checks).map(|_| {
        let finding = "The page holds the code of a check.";
        Obstacle::new(Reason::Blocked, Stage::Document, finding).quote(told).scripts(true)
    })
}

/// Sites send this status while they check a visitor or still prepare the page.
const NOT_YET: u16 = 202;

/// Is this the page, or the site's own page about an address that leads nowhere?
fn is_answer(status: u16) -> bool {
    matches!(status, 200..=299) && status != NOT_YET || is_absent(status)
}

fn is_absent(status: u16) -> bool {
    matches!(status, 404 | 410)
}

fn obstacle(arrival: &Arrival<'_>, page: &Page) -> Option<Obstacle> {
    let Arrival { requested, address, status, .. } = *arrival;
    let title = page.title.trim();

    if address::is_check(address, requested) {
        let found = Obstacle::new(Reason::Blocked, Stage::Redirect, "The site sent the visit to a check.");
        return Some(found.quote(address.as_str()).scripts(true));
    }
    if address::is_login_for_suspects(address, requested) {
        let finding = "The site sent the visit to its login, as it does with visitors it suspects.";
        let found = Obstacle::new(Reason::Blocked, Stage::Redirect, finding);
        return Some(Obstacle { by: Some("Meta"), ..found.quote(address.as_str()) });
    }
    if !is_absent(status)
        && let Some(found) = bare(page, arrival)
    {
        return Some(found);
    }
    let told = if title.is_empty() { page.text.lines().next().unwrap_or_default() } else { title };
    if let Some(found) = explained(arrival, &opening(page, MIN_ARTICLE_LETTERS), told) {
        return Some(found);
    }

    let is_missing = says_missing(page, requested);
    if is_missing && is_absent(status) {
        return None;
    }
    let is_short = page.unlinked_letters < MAX_NOTICE_LETTERS && page.links < MAX_NOTICE_LINKS;
    // The title of a notice doesn't name what was asked for.
    if is_short && !address::is_named_by(requested, title) {
        let is_among = |line: &str, lines: &str| lines.lines().any(|other| other == line);
        // Only a check can leave its name in the title alone. What the title or a link names is otherwise what the page
        // is about, as on Hacker News.
        let is_told = |wording: &Wording, line: &str| {
            wording.is_check || is_among(line, &page.text) && !is_among(line, &page.linked_lines)
        };
        let lines = opening(page, MAX_LETTERS_BEFORE_A_NOTICE);
        if let Some(found) = wording::notice(lines.into_iter(), is_told) {
            return Some(Obstacle::noticed(found));
        }
    }
    if page.is_doubtful()
        && !is_missing
        && let Some(found) = holds_a_check(arrival, title)
    {
        return Some(found);
    }
    if page.moves_on && !is_absent(status) {
        let finding = "The page only sends visitors on to another address.";
        return Some(Obstacle::new(Reason::Empty, Stage::Document, finding).scripts(true));
    }
    // Scripts can still replace a short text, unless they have run and it says that something is missing.
    let says_so = arrival.browser.is_some() && page.text.lines().any(wording::says_missing);
    let is_shell = page.unlinked_letters <= 15 && can_change(page, arrival) && !says_so;
    // If a check answers instead of the site, a page of Thingiverse says that the thing never existed.
    if says_so
        && !is_absent(status)
        && page.is_doubtful()
        && let Some(found) = checked_data(arrival)
    {
        return Some(found);
    }
    let is_error = status >= 400 && !told.is_empty();
    if (is_missing || is_error) && !is_shell {
        return None;
    }

    // The status is fine. Did all of the page arrive?
    if let Some(found) = unfinished(page, arrival.end) {
        return Some(found);
    }
    let template = opening(page, MAX_LETTERS_BEFORE_A_NOTICE).into_iter().find(|line| line.starts_with("{{"));
    if let Some(line) = template.filter(|_| arrival.browser.is_none() && can_change(page, arrival)) {
        let finding = "The page shows a template that its scripts fill in.";
        return Some(Obstacle::new(Reason::Empty, Stage::Document, finding).quote(line).scripts(true));
    }
    blank(page, arrival)
}

/// The title and the lines that start within the first letters of a page.
fn opening(page: &Page, within: usize) -> Vec<&str> {
    let mut before = 0;
    let first = page.text.lines().take_while(|line| {
        let is_early = before < within;
        before += letters(line);
        is_early
    });
    std::iter::once(page.title.trim()).chain(first).collect()
}

/// Does the site say that what was asked for isn't there?
fn says_missing(page: &Page, requested: &Url) -> bool {
    let within = if page.unlinked_letters < MAX_NOTICE_LETTERS { MAX_LETTERS_BEFORE_A_NOTICE } else { 0 };
    let title = page.title.trim();
    // As in the report of a bug.
    let is_the_topic = wording::says_missing(title) && address::is_named_by(requested, title);
    opening(page, within).into_iter().any(wording::says_missing) && !is_the_topic
}

/// A page without text whose few scripts do one thing, such as a check.
fn bare(page: &Page, arrival: &Arrival<'_>) -> Option<Obstacle> {
    if letters(&page.text) >= 30 || page.scripts > 3 || page.code.len() > 20_000 {
        return None;
    }
    let added_by_cloudflare_to_ordinary_pages = "challenge-platform";
    let code = page.code.to_lowercase().replace(added_by_cloudflare_to_ordinary_pages, "");
    let signs = ["reload(", "submit(", "challenge", "verif", "captcha", "incapsula", "/tspd/"];
    signs.iter().any(|sign| code.contains(sign)).then(|| {
        let finding = "The page holds only the code of a check.";
        let found = Obstacle::new(Reason::Blocked, Stage::Document, finding);
        found.quote(page.title.trim()).scripts(can_change(page, arrival))
    })
}

/// The start of a page counts if it holds a paragraph, mostly text without links, or more than a menu.
fn unfinished(page: &Page, end: End) -> Option<Obstacle> {
    let (reason, finding) = shortfall(end)?;
    let all = letters(&page.text);
    let paragraphs = page.paragraph_letters + page.letters_not_shown();
    let is_mostly_unlinked = page.unlinked_letters >= MIN_CONTENT_LETTERS && 2 * page.unlinked_letters > all;
    let is_start = paragraphs >= MIN_CONTENT_LETTERS || is_mostly_unlinked || all >= 4000;
    (!is_start).then(|| Obstacle::new(reason, Stage::Document, finding))
}

/// Is there nothing to read, and why?
fn blank(page: &Page, arrival: &Arrival<'_>) -> Option<Obstacle> {
    if page.is_sparse()
        && let Some(found) = checked_data(arrival).or_else(|| refused_data(arrival))
    {
        return Some(found);
    }
    let can_change = can_change(page, arrival);
    let all = letters(&page.text) + page.menu_letters + page.letters_not_shown();
    let is_blank = match arrival.browser {
        None if can_change => page.is_sparse(),
        Some(_) => all < MIN_CAPTION_LETTERS && page.frames == 0,
        None => all == 0 && page.frames == 0,
    };
    if !is_blank {
        return None;
    }
    let title = page.title.trim();
    let text = page.text.lines().collect::<Vec<_>>().join(" ");
    let found = Obstacle::new(Reason::Empty, Stage::Document, "The page holds little or no text.");
    let found = found.quote(if text.is_empty() { title } else { &text }).scripts(can_change);
    // Some sites send nothing at all to visitors they don't want.
    Some(found.other_identity(title.is_empty() && !can_change))
}

/// Did a check answer what the scripts of a page asked for? They can't tell its answer from one of the site's. Other
/// requests may still bring the content.
fn checked_data(arrival: &Arrival<'_>) -> Option<Obstacle> {
    let found = arrival.browser?.refused.iter().find_map(|refusal| announced_by_a_header(&refusal.headers))?;
    Some(Obstacle { stage: Stage::Rendered, ..found.scripts(true) })
}

/// Did the site turn down what the scripts of a page asked for?
fn refused_data(arrival: &Arrival<'_>) -> Option<Obstacle> {
    let Refusal { address, status, .. } = arrival.browser?.refused.first()?;
    let finding = "The page lacks its content because the site refused its requests for data.";
    Some(Obstacle::new(Reason::Blocked, Stage::Rendered, finding).quote(format!("{status} {address}")).scripts(true))
}

/// Judges a visit that brought no document at all.
pub fn judge_silence(silence: &Silence) -> Finding {
    let (reason, finding, other_identity) = match silence {
        Silence::Unreachable(why) => (Reason::Unreachable, why.as_str(), false),
        Silence::Cut => (Reason::Cut, "The site closed the connection without an answer.", true),
        Silence::Timeout => (Reason::Timeout, "Time ran out before the site answered.", false),
    };
    let failure = Failure::Site {
        reason,
        evidence: Evidence { stage: Stage::Connection, finding: finding.to_owned(), quote: None },
        by: None,
        retry_after: None,
    };
    Finding::Failed(failure, Hope { other_identity, scripts: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Such as "Blocked, other identity: Too many requests".
    fn told(finding: Finding) -> String {
        match finding {
            Finding::Readable(_) => "readable".to_owned(),
            Finding::Failed(Failure::Site { reason, evidence, .. }, hope) => {
                let other = if hope.other_identity { ", other identity" } else { "" };
                let quote = evidence.quote.map_or(String::new(), |quote| quote.unmarked().to_owned());
                format!("{reason:?}{other}: {quote}")
            }
            Finding::Failed(Failure::Katik(problem), _) => problem,
        }
    }

    fn visit(status: u16, end: End, body: Body<'_>) -> String {
        let address = Url::parse("https://api.example.org/v1/tides?port=north").unwrap();
        let headers = Headers::default();
        told(judge(&Arrival {
            requested: &address,
            address: &address,
            status,
            headers: &headers,
            end,
            browser: None,
            was_blocked: false,
            body,
        }))
    }

    #[test]
    fn answers_without_html() {
        for (status, body, expected) in [
            (200, r#"{"tides": [1.2, 0.4]}"#, "readable"),
            // Everybody gets these.
            (200, r#"{"Error": "A valid API key is required."}"#, "readable"),
            (401, r#"{"code": 7, "message": "An API key is required."}"#, "readable"),
            (404, r#"{"message": "No such port."}"#, "readable"),
            (502, "upstream timed out", "readable"),
            (200, " \n", "Empty, other identity: "),
            (403, "", "Blocked, other identity: 403"),
            (
                403,
                r#"{"error": "The request needs an API key."}"#,
                "Blocked, other identity: The request needs an API key.",
            ),
            (403, "Access denied.\nVerify that you are human.", "Blocked, other identity: Verify that you are human."),
            (429, "Too many requests", "Blocked, other identity: Too many requests"),
        ] {
            assert_eq!(visit(status, End::Complete, Body::Text(body)), expected);
        }
        assert_eq!(visit(200, End::Cut, Body::Text("")), "Cut, other identity: ");
        assert_eq!(visit(200, End::Late, Body::Text("")), "Timeout: ");
        assert_eq!(visit(200, End::Complete, Body::File), "readable");
        assert_eq!(visit(403, End::Complete, Body::File), "Blocked, other identity: 403");
    }

    #[test]
    fn no_answer_at_all() {
        for (silence, expected) in [
            (Silence::Unreachable("No such host.".into()), "Unreachable: "),
            (Silence::Cut, "Cut, other identity: "),
            (Silence::Timeout, "Timeout: "),
        ] {
            assert_eq!(told(judge_silence(&silence)), expected);
        }
    }
}
