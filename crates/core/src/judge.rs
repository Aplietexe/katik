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

/// What the HTML reader learned about a document. Letters include digits.
#[derive(Clone, Default, PartialEq)]
pub struct Page {
    pub title: String,
    pub headings: String,
    /// The headings and the rest of the main part, one line for each block.
    pub text: String,
    /// The lines of `text` that are links or buttons as a whole.
    pub linked_lines: String,
    /// Menus, footers, dialogs and hidden parts.
    pub text_elsewhere: String,
    /// What stands in text fields.
    pub fields: String,
    /// Scripts, their addresses, and the ids of elements.
    pub code: String,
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
    /// The site says that readers pay for this page, or for a part of it.
    pub is_paid: bool,
    /// The length of that part, if the site names it and sent it.
    pub paid_part_letters: usize,
    /// How many words the whole article has, if the site says so.
    pub stated_words: Option<usize>,
    pub canonical: Option<Url>,
}

impl Page {
    fn can_still_change(&self) -> bool {
        self.scripts > 0 || self.moves_on
    }

    fn letters_not_shown(&self) -> usize {
        self.hidden_paragraph_letters + self.article_data_letters
    }

    fn lists_links(&self) -> bool {
        self.links >= 15 && letters(&self.text) >= 100
    }

    fn is_doubtful(&self) -> bool {
        self.unlinked_letters + self.letters_not_shown() < MAX_DOUBTFUL_LETTERS
    }

    /// Text that the page hides doesn't tell whether scripts bring more, as the comments of an issue on GitLab. Links
    /// alone can be a menu, as on RTINGS, whose reviews come with scripts.
    fn scripts_could_add(&self) -> bool {
        let is_index = self.lists_links() && (self.heading_letters > 0 || self.unlinked_letters >= MIN_CONTENT_LETTERS);
        self.can_still_change() && !is_index && self.unlinked_letters + self.article_data_letters < MAX_DOUBTFUL_LETTERS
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
    /// The requested content is here. With `paywall`, the site sent it in full behind a payment notice. With `scripts`,
    /// there's so little of it that scripts may bring more. With `neighbor`, a redirect led to an address that tells
    /// nothing. If this made-up address leads there too, the page `stands_for_all`.
    Readable { paywall: bool, scripts: bool, neighbor: Option<Url> },
    /// For `Payment`, the document may still hold a free preview.
    Failed(Failure, Hope),
}

/// Which further attempts could still bring the content. None if there's strong evidence against all of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Hope {
    pub other_identity: bool,
    /// Scripts may still bring the content, or the check may clear by itself.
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
        let served = || lines.iter().find_map(|line| wording::countries_served(line));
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
    let obstacle = announced_by_a_header(arrival.headers).or_else(|| match &arrival.body {
        Body::Html(page) => obstacle(arrival, page),
        Body::Text(text) => text_obstacle(arrival, text),
        Body::File => by_status(arrival.status),
    });
    match (obstacle, &arrival.body) {
        (Some(found), _) => fail(found, arrival),
        (None, Body::Html(page)) => {
            let is_missing = is_absent(arrival.status) || says_missing(page, arrival.requested);
            let paywall = is_sold(page);
            let is_final = arrival.browser.is_some() || is_absent(arrival.status) || paywall;
            Finding::Readable {
                paywall,
                scripts: page.scripts_could_add() && !is_final,
                neighbor: address::made_up_neighbor(arrival.requested, arrival.address, &page.title)
                    .filter(|_| !is_missing),
            }
        }
        (None, _) => Finding::Readable { paywall: false, scripts: false, neighbor: None },
    }
}

/// The site sends visitors to this page whatever they ask for.
pub fn stands_for_all(address: &Url) -> Finding {
    let finding = "The site sends a made-up address next to this one to the same page.".to_owned();
    let evidence = Evidence { stage: Stage::Redirect, finding, quote: Some(Remote::new(address.as_str())) };
    let (by, retry_after, open_from) = (None, None, None);
    let (reason, cause) = (Reason::Empty, Cause::Page);
    Finding::Failed(Failure::Site { reason, cause, evidence, by, retry_after, open_from }, Hope::default())
}

fn fail(found: Obstacle, arrival: &Arrival<'_>) -> Finding {
    let turned_away = matches!(found.reason, Reason::Check | Reason::Refused | Reason::RateLimit | Reason::Country);
    let provider = if turned_away { provider::find(arrival) } else { None };
    let is_strict = found.reason == Reason::Check && provider.as_ref().is_some_and(|provider| provider.is_strict);
    let hope = Hope {
        other_identity: matches!(
            found.reason,
            Reason::Check | Reason::Refused | Reason::RateLimit | Reason::Cut | Reason::Empty
        ) && matches!(found.cause, Cause::Client | Cause::Unclear),
        scripts: found.scripts && !is_strict,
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

fn announced_by_a_header(headers: &Headers) -> Option<Obstacle> {
    const CHECK: (Reason, Cause, &str) = (Reason::Check, Cause::Client, "A response header announces a check.");
    const REFUSAL: (Reason, Cause, &str) =
        (Reason::Refused, Cause::Client, "A response header says that the site blocked this visitor.");
    const BORDER: (Reason, Cause, &str) =
        (Reason::Country, Cause::Place, "A response header says that the site blocks this country.");
    for (name, start, by, (reason, cause, finding)) in [
        ("cf-mitigated", "challenge", "Cloudflare", CHECK),
        ("x-vercel-mitigated", "challenge", "Vercel", CHECK),
        ("x-vercel-mitigated", "deny", "Vercel", REFUSAL),
        ("sg-captcha", "challenge", "SiteGround", CHECK),
        ("cdn-challenge", "true", "Bunny", CHECK),
        ("x-sucuri-block", "GEO", "Sucuri", BORDER),
    ] {
        if let Some(value) = headers.get(name).filter(|value| value.starts_with(start)) {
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
    let is_json = text.trim_start().starts_with(['{', '[']);
    // The strings of JSON count as lines.
    let lines: Vec<&str> = text[..text.floor_char_boundary(2000)].split(if is_json { '"' } else { '\n' }).collect();
    if let Some(refusal) = by_status(status) {
        let told = lines.iter().filter(|line| line.trim().contains(' ')).max_by_key(|line| line.len());
        return Some(explained(refusal, arrival, &lines, told.unwrap_or(&"")));
    }
    // Some APIs send their errors with a status that says all is well.
    let is_error = |field: &&[&str]| {
        let name = field[0].to_lowercase();
        field[1].trim_start().starts_with(':')
            && ["error", "message", "info", "note", "detail"].iter().any(|word| name.contains(word))
    };
    let errors = lines.windows(3).filter(is_error).map(|field| field[2]);
    let fits = |wording: &Wording, _: &str| matches!(wording.reason, Reason::Login | Reason::RateLimit);
    if is_json
        && letters(text) < MAX_NOTICE_LETTERS
        && let Some(found) = wording::notice(errors, fits)
    {
        return Some(Obstacle::noticed(found, &lines));
    }
    if !text.trim().is_empty() || is_absent(status) {
        return None;
    }
    let (reason, finding) = shortfall(arrival.end).unwrap_or((Reason::Empty, "The response is empty."));
    Some(Obstacle::new(reason, Cause::Unclear, Stage::Document, finding))
}

/// Why a transfer brought nothing, if it ended early.
fn shortfall(end: End) -> Option<(Reason, &'static str)> {
    match end {
        End::Complete => None,
        End::Late => Some((Reason::Timeout, "Time ran out before any requested content arrived.")),
        End::Cut => Some((Reason::Cut, "The site closed the connection before any requested content arrived.")),
    }
}

/// What a site says can explain more than the status it sent. Otherwise `told` goes with the status.
fn explained(refusal: Obstacle, arrival: &Arrival<'_>, lines: &[&str], told: &str) -> Obstacle {
    let status = arrival.status;
    let outweighs = |reason| match reason {
        Reason::Check | Reason::Country | Reason::Login | Reason::RateLimit => true,
        Reason::Refused => !matches!(status, 401 | 429),
        Reason::SiteError => !matches!(status, 401 | 403 | 429),
        _ => false,
    };
    if let Some(found) = wording::notice(lines.iter().copied(), |wording, _| outweighs(wording.reason)) {
        return Obstacle::noticed(found, lines);
    }
    holds_a_check(arrival, told).unwrap_or_else(|| if told.is_empty() { refusal } else { refusal.quote(told) })
}

/// Looks for code that only checks leave in a short page.
fn holds_a_check(arrival: &Arrival<'_>, told: &str) -> Option<Obstacle> {
    provider::find(arrival).filter(|provider| provider.surely_checks).map(|_| {
        let finding = "The page holds the code of a check.";
        Obstacle::new(Reason::Check, Cause::Client, Stage::Document, finding).quote(told).scripts(true)
    })
}

/// The site's own page about an address that leads nowhere.
fn is_absent(status: u16) -> bool {
    matches!(status, 404 | 410)
}

fn obstacle(arrival: &Arrival<'_>, page: &Page) -> Option<Obstacle> {
    let Arrival { requested, address, status, .. } = *arrival;
    let title = page.title.trim();

    if address::leads_to_login(requested, address) {
        let finding = "The site sent the visit to a sign-in page.";
        return Some(Obstacle::new(Reason::Login, Cause::Page, Stage::Redirect, finding).quote(address.as_str()));
    }
    if address::is_check(address, requested) {
        let found = Obstacle::new(Reason::Check, Cause::Client, Stage::Redirect, "The site sent the visit to a check.");
        return Some(found.quote(address.as_str()).scripts(true));
    }
    if address::is_error(address, requested) {
        let finding = "The site sent the visit to an error page.";
        let found = Obstacle::new(Reason::SiteError, Cause::Page, Stage::Redirect, finding);
        return Some(found.quote(if title.is_empty() { address.as_str() } else { title }));
    }
    if address::is_parked(address, requested) {
        let found = Obstacle::new(Reason::Empty, Cause::Page, Stage::Redirect, "The domain is parked and has no site.");
        return Some(found.quote(address.as_str()));
    }
    if !is_absent(status)
        && let Some(found) = bare(page)
    {
        return Some(found);
    }
    if let Some(refusal) = by_status(status) {
        let told = if title.is_empty() { page.text.lines().next().unwrap_or_default() } else { title };
        return Some(explained(refusal, arrival, &opening(page, MIN_ARTICLE_LETTERS), told));
    }

    let is_missing = says_missing(page, requested);
    if is_missing && is_absent(status) {
        return None;
    }
    let is_short = page.unlinked_letters < MAX_NOTICE_LETTERS && page.links < MAX_NOTICE_LINKS;
    // The title of a notice doesn't name what was asked for.
    if is_short && !address::is_named_by(requested, title) {
        let asks_for_login = address::mentions_login(requested);
        let is_among = |line: &str, lines: &str| lines.lines().any(|other| other == line);
        let fits = |wording: &Wording, line: &str| match wording.reason {
            Reason::Login => !asks_for_login,
            Reason::Check | Reason::Country => true,
            Reason::Empty => !is_missing,
            // An error that only the title or a link names is what the page is about, as on Hacker News.
            _ => !is_missing && is_among(line, &page.text) && !is_among(line, &page.linked_lines),
        };
        let mut lines = opening(page, MAX_LETTERS_BEFORE_A_NOTICE);
        // A dialog can have a heading too, but its text isn't part of the page's.
        lines.extend(page.headings.lines().filter(|heading| is_among(heading, &page.text)));
        if let Some(found) = wording::notice(lines.iter().copied(), fits) {
            let found = Obstacle::noticed(found, &lines);
            let may_pass = matches!(found.reason, Reason::SiteError | Reason::Empty);
            let scripts = found.scripts || may_pass && page.can_still_change();
            return Some(found.scripts(scripts));
        }
        if !asks_for_login && wording::names_login(title) {
            let found = Obstacle::new(Reason::Login, Cause::Page, Stage::Document, "The page is a sign-in form.");
            return Some(found.quote(title));
        }
        // Best Buy asks visitors from abroad this way. A front page may have nothing else to say.
        if !address::is_home(requested)
            && let Some(line) = lines.iter().find(|line| wording::asks_for_country(line))
        {
            let finding = "The site first asks for a country.";
            let found = Obstacle::new(Reason::Country, Cause::Place, Stage::Document, finding);
            return Some(found.quote(line).scripts(arrival.browser.is_none() && page.can_still_change()));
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
        return Some(Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding).scripts(true));
    }
    // Scripts can still replace a short text, unless they have run and it says that something is missing.
    let says_so = arrival.browser.is_some() && page.text.lines().any(wording::says_missing);
    let is_shell = page.unlinked_letters <= 15 && page.can_still_change() && !says_so;
    // If a check answers instead of the site, a page of Thingiverse says that the thing never existed.
    if says_so
        && !is_absent(status)
        && page.is_doubtful()
        && let Some(found) = checked_data(arrival)
    {
        return Some(found.scripts(page.can_still_change()));
    }
    if (is_missing || is_absent(status)) && !is_shell {
        return None;
    }

    // The status is fine. Is it the page that was asked for, and all of it?
    if address::leads_elsewhere(requested, address, page) || address::names_another(requested, address, page) {
        let found = "The site answered with a page about something else.";
        let found = Obstacle::new(Reason::Empty, Cause::Page, Stage::Redirect, found);
        return Some(found.quote(address.as_str()).scripts(is_shell));
    }
    // The form itself consists of labels and buttons, which don't count as text below.
    if arrival.browser.is_some() && address::is_login(requested) && page.text.lines().any(wording::names_login) {
        return None;
    }
    if let Some(found) = unfinished(page, arrival.end) {
        return Some(found);
    }
    let offer = Offer::find(page);
    let is_marked = page.is_paid || offer.is_some();
    if (is_marked || is_excerpt(page)) && !is_whole(page, offer.as_ref()) {
        let (finding, line) = match &offer {
            Some(offer) => ("The site offers the rest of the page to readers who pay.", offer.line),
            None if page.is_paid => ("The site marks the page as paid, and nothing shows that all of it arrived.", ""),
            None => ("The site counts far more words than it sent.", ""),
        };
        let found = Obstacle::new(Reason::Payment, Cause::Page, Stage::Document, finding).quote(line);
        // Scripts never add to the preview of a page that says it's paid.
        let has_preview = is_marked && page.paragraph_letters >= MIN_CONTENT_LETTERS;
        return Some(found.scripts(page.can_still_change() && !has_preview));
    }
    let template = opening(page, MAX_LETTERS_BEFORE_A_NOTICE).into_iter().find(|line| line.starts_with("{{"));
    if let Some(line) = template.filter(|_| arrival.browser.is_none() && page.can_still_change()) {
        let finding = "The page shows a template that its scripts fill in.";
        return Some(Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding).quote(line).scripts(true));
    }
    if let Some(found) = blank(page, arrival) {
        return Some(found);
    }
    if address::is_unrelated(requested, page) {
        let finding = "The page hardly mentions what its address asks for.";
        let found = Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding);
        return Some(found.quote(title).scripts(page.can_still_change()));
    }
    if arrival.browser.is_none() && page.can_still_change() && address::ignores_search(address, page) {
        let finding = "The page doesn't show what was searched for.";
        return Some(Obstacle::new(Reason::Empty, Cause::Page, Stage::Document, finding).quote(title).scripts(true));
    }
    None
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

/// Does the site say that what was asked for isn't there? It doesn't sell what's missing.
fn says_missing(page: &Page, requested: &Url) -> bool {
    let within = if page.unlinked_letters < MAX_NOTICE_LETTERS { MAX_LETTERS_BEFORE_A_NOTICE } else { 0 };
    let title = page.title.trim();
    // As in the report of a bug.
    let is_the_topic = wording::says_missing(title) && address::is_named_by(requested, title);
    opening(page, within).into_iter().any(wording::says_missing) && !is_the_topic && !is_sold(page)
}

/// A page without text whose few scripts do one thing, such as a check.
fn bare(page: &Page) -> Option<Obstacle> {
    if page.unlinked_letters >= 30 || page.scripts > 3 || page.code.len() > 20_000 {
        return None;
    }
    let added_by_cloudflare_to_ordinary_pages = "challenge-platform";
    let code = page.code.to_lowercase().replace(added_by_cloudflare_to_ordinary_pages, "");
    if code.contains("authwall") {
        let finding = "The page only leads to a sign-in form.";
        return Some(Obstacle::new(Reason::Login, Cause::Page, Stage::Document, finding).quote("authwall"));
    }
    let signs = ["reload(", "submit(", "challenge", "verif", "captcha", "incapsula", "/tspd/"];
    signs.iter().any(|sign| code.contains(sign)).then(|| {
        let finding = "The page holds only the code of a check.";
        let found = Obstacle::new(Reason::Check, Cause::Client, Stage::Document, finding);
        found.quote(page.title.trim()).scripts(page.can_still_change())
    })
}

/// The start of a page counts if it holds a paragraph, mostly text without links, or more than a menu.
fn unfinished(page: &Page, end: End) -> Option<Obstacle> {
    let (reason, finding) = shortfall(end)?;
    let all = letters(&page.text);
    let paragraphs = page.paragraph_letters + page.letters_not_shown();
    let is_mostly_unlinked = page.unlinked_letters >= MIN_CONTENT_LETTERS && 2 * page.unlinked_letters > all;
    let is_start = paragraphs >= MIN_CONTENT_LETTERS || is_mostly_unlinked || all >= 4000;
    (!is_start).then(|| Obstacle::new(reason, Cause::Unclear, Stage::Document, finding))
}

/// Is there nothing to read, and why?
fn blank(page: &Page, arrival: &Arrival<'_>) -> Option<Obstacle> {
    let shown = page.unlinked_letters - page.heading_letters;
    let is_short = shown + page.letters_not_shown() < MIN_CONTENT_LETTERS && !page.lists_links();
    let lacks_text = if arrival.browser.is_some() || page.can_still_change() {
        shown < MIN_CAPTION_LETTERS || page.title.is_empty()
    } else {
        letters(&page.text) + page.letters_not_shown() == 0
    };
    let is_blank = is_short && (lacks_text || address::ignores_title(arrival.requested, arrival.address, page));
    if !is_blank || page.frames > 0 {
        return None;
    }
    // Other requests may still bring the content.
    if let Some(found) = checked_data(arrival).or_else(|| refused_data(arrival)) {
        return Some(found.scripts(page.can_still_change()));
    }
    let title = page.title.trim();
    let cause = if title.is_empty() && !page.can_still_change() { Cause::Unclear } else { Cause::Page };
    let text = page.text.lines().collect::<Vec<_>>().join(" ");
    let told = if text.is_empty() { title } else { &text };
    let found = Obstacle::new(Reason::Empty, cause, Stage::Document, "The page holds no content.").quote(told);
    Some(found.scripts(page.can_still_change()))
}

/// Did a check answer what the scripts of a page asked for? They can't tell its answer from one of the site's.
fn checked_data(arrival: &Arrival<'_>) -> Option<Obstacle> {
    let found = arrival.browser?.refused.iter().find_map(|refusal| announced_by_a_header(&refusal.headers))?;
    Some(Obstacle { stage: Stage::Rendered, ..found })
}

/// Did the site turn down what the scripts of a page asked for?
fn refused_data(arrival: &Arrival<'_>) -> Option<Obstacle> {
    let Refusal { address, status, .. } = arrival.browser?.refused.first()?;
    let (reason, cause) = match status {
        429 => (Reason::RateLimit, Cause::Client),
        _ => (Reason::Refused, Cause::Unclear),
    };
    let finding = "The page lacks its content because the site refused its requests for data.";
    Some(Obstacle::new(reason, cause, Stage::Rendered, finding).quote(format!("{status} {address}")))
}

/// Do readers pay for this page, or for the rest of it?
fn is_sold(page: &Page) -> bool {
    page.is_paid || Offer::find(page).is_some()
}

/// A line that offers the rest of the page to readers who pay.
struct Offer<'a> {
    line: &'a str,
    letters_before: usize,
    paragraph_letters_after: usize,
}

impl<'a> Offer<'a> {
    fn find(page: &'a Page) -> Option<Self> {
        let (mut letters_before, mut last_paragraph) = (0, "");
        let mut lines = page.text.lines();
        while let Some(line) = lines.next() {
            let breaks_off = last_paragraph.ends_with('…') || last_paragraph.ends_with("...");
            if wording::sells(line) || breaks_off && wording::asks_subscribers(line) {
                let paragraph_letters_after = lines.map(letters).filter(|long| *long >= MIN_PARAGRAPH_LETTERS).sum();
                return Some(Self { line, letters_before, paragraph_letters_after });
            }
            letters_before += letters(line);
            if letters(line) >= MIN_PARAGRAPH_LETTERS {
                last_paragraph = line;
            }
        }
        None
    }
}

/// Is a page that doesn't say it's paid far shorter than the article it counts?
fn is_excerpt(page: &Page) -> bool {
    let arrived = (page.unlinked_letters + page.hidden_paragraph_letters).max(page.article_data_letters);
    page.unlinked_letters < MAX_DOUBTFUL_LETTERS && page.stated_words.is_some_and(|words| 2 * arrived < 3 * words)
}

/// Did all of an article arrive although readers pay for it? In doubt it didn't.
fn is_whole(page: &Page, offer: Option<&Offer<'_>>) -> bool {
    match (page.stated_words, offer) {
        // Words have more than four letters on average.
        (Some(words), _) => {
            page.article_data_letters.max(page.paragraph_letters + page.hidden_paragraph_letters) >= words * 7 / 2
        }
        // The article can stand below the offer, in hidden parts or in the data for search engines.
        (None, Some(offer)) => {
            offer.paragraph_letters_after > 10_000
                || page.letters_not_shown() > MIN_ARTICLE_LETTERS.max(offer.letters_before)
        }
        (None, None) => page.paid_part_letters.max(page.article_data_letters) >= MIN_ARTICLE_LETTERS,
    }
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
            body,
        }))
    }

    #[test]
    fn answers_without_html() {
        for (status, body, expected) in [
            (200, r#"{"error": "none", "tides": [1.2, 0.4]}"#, "readable"),
            (200, r#"{"Error": "A valid API key is required."}"#, "Login Page: A valid API key is required."),
            (200, " \n", "Empty Unclear, other identity: "),
            (404, r#"{"message": "No such port."}"#, "readable"),
            (401, r#"{"code": 7, "message": "An API key is required."}"#, "Login Page: An API key is required."),
            (403, "", "Refused Unclear, other identity: 403"),
            (403, r#"{"error": "The request needs an API key."}"#, "Login Page: The request needs an API key."),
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
            assert_eq!(visit(status, End::Complete, Body::Text(body)), expected);
        }
        assert_eq!(visit(200, End::Cut, Body::Text("")), "Cut Unclear, other identity: ");
        assert_eq!(visit(200, End::Complete, Body::File), "readable");
        assert_eq!(visit(403, End::Complete, Body::File), "Refused Unclear, other identity: 403");
    }

    #[test]
    fn no_answer_at_all() {
        for (silence, expected) in [
            (Silence::Unreachable("No such host.".into()), "Unreachable Unclear: "),
            (Silence::Cut, "Cut Unclear, other identity: "),
            (Silence::Timeout, "Timeout Unclear: "),
        ] {
            assert_eq!(told(judge_silence(&silence)), expected);
        }
    }
}
