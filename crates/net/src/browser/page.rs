//! Follows one page until it's done.

use super::{
    Rendered,
    channel::{Commands, Paused, Resource, Said, parse},
    cookies::{from_browser, into_browser},
    identity,
    patience::{Look, MOMENT, Next, Reading},
};
use crate::{
    cookies::Cookies,
    document::Document,
    http::{Http, NoResponse, Purpose, Request, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{Stream, StreamExt, stream::FuturesUnordered};
use katik_core::{
    judge::{End, Scripts, Silence},
    route::Identity,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    hash::{BuildHasher, Hasher, RandomState},
    mem::take,
    pin::Pin,
};
use tokio::time::{Instant, sleep_until, timeout_at};
use tokio_tungstenite::tungstenite::{self, Message};
use url::Url;

const SCRIPT: &str = include_str!("page.js");
/// How often a page may leave for another one by itself. Checks that clear need one to three, and pages that reload
/// themselves never stop.
const DEPARTURES: usize = 5;

pub struct Visit<'a, F> {
    pub http: &'a Http,
    pub who: Identity,
    pub cookies: &'a mut Cookies,
    pub until: Instant,
    pub enough: F,
}

type Failure = (Url, NoResponse);
type Answer<'a> = Pin<Box<dyn Future<Output = (Paused, Result<Response, NoResponse>)> + Send + 'a>>;

/// What Katik has asked the browser and waits for.
#[derive(Debug)]
enum Question {
    Look,
    Read(Look),
    Cookies,
}

#[derive(Deserialize)]
struct Shown {
    html: String,
    address: Url,
}

struct Page<'a, F> {
    commands: Commands,
    /// What page.js goes by in the page. A page can't guess it.
    name: String,
    /// What the browser calls the page.
    frame: String,
    /// What it calls the page's workers. The first request of each is for its own file.
    workers: HashSet<String>,
    visit: Visit<'a, F>,
    rendered: Rendered,
    /// When the document arrived.
    since: Instant,
    reading: Reading,
    answers: FuturesUnordered<Answer<'a>>,
    /// How many of the requests in flight are for another document.
    leaving: usize,
    /// The last of those was answered with a redirect.
    redirected: bool,
    /// How often this visit has left for another document, apart from redirects.
    departures: usize,
    /// How many requests have been answered.
    answered: u64,
    asked: Option<(u32, Question)>,
    look_at: Option<Instant>,
}

/// Ends with the page as it was last read.
pub async fn run<F: FnMut(&Rendered) -> bool>(
    mut commands: Commands,
    mut said: impl Stream<Item = tungstenite::Result<Message>> + Unpin,
    document: Document,
    visit: Visit<'_, F>,
) -> Result<Rendered, Failure> {
    let (address, until) = (document.address.clone(), visit.until);
    let stopped = || {
        let why = "The browser stopped while it ran the page's scripts. Open the page again to retry.";
        (address.clone(), NoResponse::Katik(why.into()))
    };
    // A page can't guess it.
    let name = format!("_{:x}", RandomState::new().build_hasher().finish());
    let opened = open(&mut commands, &mut said, &document, &visit, &name);
    let frame = timeout_at(until, opened).await.ok().flatten().ok_or_else(stopped)?;

    let now = Instant::now();
    let mut page = Page {
        commands,
        name,
        frame,
        workers: HashSet::new(),
        visit,
        rendered: Rendered { document, html: String::new(), scripts: Scripts::default() },
        since: now,
        reading: Reading::default(),
        answers: FuturesUnordered::new(),
        leaving: 0,
        redirected: false,
        departures: 0,
        answered: 1,
        asked: None,
        look_at: Some(now),
    };
    loop {
        let look_at = page.look_at.filter(|_| page.asked.is_none());
        tokio::select! {
            message = next(&mut said) => match message.ok_or_else(stopped)? {
                Said::Paused(paused) => page.wants(paused),
                Said::Reply(id, value) => {
                    if page.hears(id, value) {
                        return Ok(page.rendered);
                    }
                }
                Said::Other => {}
            },
            Some((paused, response)) = page.answers.next() => page.answers(&paused, response)?,
            () = sleep_until(look_at.unwrap_or(until)), if look_at.is_some() => page.look(),
            () = sleep_until(until) => {
                let silent = NoResponse::Site(Silence::Timeout { connected: true });
                let read = !page.reading.is_empty();
                return if read { Ok(page.rendered) } else { Err((page.rendered.document.address, silent)) };
            }
        }
    }
}

/// Opens a page on the document and returns what the browser calls it. None if the browser stopped.
async fn open<F>(
    commands: &mut Commands,
    said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin),
    document: &Document,
    visit: &Visit<'_, F>,
    name: &str,
) -> Option<String> {
    let target = commands.send("Target.createTarget", json!({ "url": "about:blank" }));
    let target = reply(said, target, "targetId").await?;
    let session = commands.send("Target.attachToTarget", json!({ "targetId": target, "flatten": true }));
    commands.attach(reply(said, session, "sessionId").await?);

    let source = format!("{}({}, {})", SCRIPT.trim(), json!(name), identity(visit.who));
    commands.send("Page.addScriptToEvaluateOnNewDocument", json!({ "source": source }));
    // Bodies of any length.
    commands.send("Network.enable", json!({ "maxPostDataSize": 0 }));
    for cookie in visit.cookies.all() {
        commands.send("Network.setCookie", into_browser(cookie));
    }
    commands.send("Fetch.enable", json!({ "patterns": [{ "urlPattern": "*" }] }));
    commands.send("Page.navigate", json!({ "url": document.address.as_str() }));
    loop {
        if let Said::Paused(first) = next(said).await? {
            commands.send("Fetch.fulfillRequest", answer(&first, &document.response));
            return Some(first.frame_id);
        }
    }
}

impl<'a, F: FnMut(&Rendered) -> bool> Page<'a, F> {
    fn wants(&mut self, paused: Paused) {
        let navigates = paused.resource == Resource::Document;
        let redirected = navigates && take(&mut self.redirected);
        let starts_worker = paused.frame_id != self.frame && self.workers.insert(paused.frame_id.clone());
        let request = request(&paused, &self.rendered.document.address, starts_worker);
        if navigates && !redirected && request.is_some() {
            self.departures += 1;
        }
        match request {
            Some(mut request) if !navigates || self.departures <= DEPARTURES => {
                if redirected {
                    request.purpose = Purpose::Redirected;
                }
                let Visit { http, who, until, .. } = self.visit;
                self.leaving += usize::from(navigates);
                self.answers.push(Box::pin(async move { (paused, http.send(who, request, until).await) }));
            }
            // Without an answer, the browser stays on the page. So does Chrome if it doesn't know the scheme.
            _ if navigates => {}
            _ => self.refuse(&paused),
        }
    }

    fn answers(&mut self, paused: &Paused, response: Result<Response, NoResponse>) -> Result<(), Failure> {
        let address = Url::parse(&format!("{}{}", paused.request.url, paused.request.url_fragment));
        if paused.resource == Resource::Document {
            self.leaving -= 1;
            let address = address.unwrap_or_else(|_| self.rendered.document.address.clone());
            let response = response.map_err(|problem| (address.clone(), problem))?;
            if !stays(&response) {
                self.commands.send("Fetch.fulfillRequest", answer(paused, &response));
                self.answered += 1;
                self.redirected = redirects(&response);
                if !self.redirected {
                    self.arrives(Document { address, response });
                }
            }
        } else {
            match response {
                Ok(response) if response.end == End::Complete => {
                    if paused.resource == Resource::Data && matches!(response.status, 401 | 403 | 429 | 451) {
                        self.rendered.scripts.refused.extend(address.ok().map(|address| (address, response.status)));
                    }
                    self.commands.send("Fetch.fulfillRequest", answer(paused, &response));
                    self.answered += 1;
                }
                _ => self.refuse(paused),
            }
        }
        self.look_at = Some(Instant::now());
        Ok(())
    }

    fn refuse(&mut self, paused: &Paused) {
        self.commands
            .send("Fetch.failRequest", json!({ "requestId": paused.request_id, "errorReason": "ConnectionFailed" }));
        self.answered += 1;
    }

    /// The page is another one from now on.
    fn arrives(&mut self, document: Document) {
        self.rendered = Rendered { document, html: String::new(), scripts: Scripts::default() };
        self.since = Instant::now();
        self.reading = Reading::default();
        self.answers.clear();
        self.leaving = 0;
        self.asked = None;
    }

    fn look(&mut self) {
        self.look_at = None;
        self.evaluate(&format!("look({}, {})", self.answered, self.reading.is_good()), Question::Look);
    }

    fn evaluate(&mut self, call: &str, question: Question) {
        let expression = format!("{}.{call}", self.name);
        let parameters = json!({ "expression": expression, "awaitPromise": true, "returnByValue": true });
        self.asked = Some((self.commands.send("Runtime.evaluate", parameters), question));
    }

    /// Returns whether the page is done.
    fn hears(&mut self, id: u32, value: Option<Value>) -> bool {
        let Some((_, question)) = self.asked.take_if(|(asked, _)| *asked == id) else { return false };
        let look = match question {
            Question::Look => evaluated(value),
            Question::Read(look) => evaluated::<Shown>(value).map(|shown| {
                self.rendered.html = shown.html;
                self.rendered.document.address = shown.address;
                let good = (self.visit.enough)(&self.rendered);
                self.reading.read(&look, self.rendered.html.len(), good, self.since.elapsed());
                look
            }),
            Question::Cookies => {
                if let Some(cookies) = value.and_then(from_browser) {
                    *self.visit.cookies = cookies;
                }
                return true;
            }
        };
        let now = self.since.elapsed();
        let next = match &look {
            // The page was leaving.
            None => Next::Wait(MOMENT),
            // Something arrived in the meantime, or another document is about to.
            Some(_) if self.look_at.is_some() || self.leaving > 0 => Next::Wait(MOMENT),
            Some(look) => self.reading.next(look, !self.answers.is_empty(), now, self.visit.until - self.since),
        };
        match (next, look) {
            (Next::Read, Some(look)) => self.evaluate("read()", Question::Read(look)),
            (Next::End, _) => {
                self.asked = Some((self.commands.send("Network.getAllCookies", json!({})), Question::Cookies));
            }
            (Next::Wait(time), _) => {
                self.look_at.get_or_insert(Instant::now() + time);
            }
            (Next::Read, None) => {}
        }
        false
    }
}

/// None once the browser is gone.
async fn next(said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin)) -> Option<Said> {
    loop {
        if let Message::Text(text) = said.next().await?.ok()? {
            return parse(&text).ok();
        }
    }
}

/// None if the browser refused the command.
async fn reply(
    said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin),
    id: u32,
    field: &str,
) -> Option<String> {
    loop {
        if let Said::Reply(reply, value) = next(said).await?
            && reply == id
        {
            return Some(value?[field].as_str()?.to_owned());
        }
    }
}

/// None if the page left before it was done.
fn evaluated<T: DeserializeOwned>(value: Option<Value>) -> Option<T> {
    serde_json::from_value(value?["result"]["value"].take()).ok()
}

fn redirects(response: &Response) -> bool {
    matches!(response.status, 301..=303 | 307 | 308) && response.headers.get("location").is_some()
}

/// Chrome keeps the page that asked for such a document.
fn stays(response: &Response) -> bool {
    let disposition = response.headers.get("content-disposition").unwrap_or_default();
    matches!(response.status, 204 | 205) || disposition.trim_start().to_ascii_lowercase().starts_with("attachment")
}

/// The page's own request, or None if its address isn't one of the web.
fn request(paused: &Paused, page: &Url, starts_worker: bool) -> Option<Request> {
    let wanted = &paused.request;
    let url = Url::parse(&wanted.url).ok().filter(|url| matches!(url.scheme(), "http" | "https"))?;
    let mut page = page.clone();
    page.set_fragment(None);
    let mut referrer = None;
    let mut headers = Vec::new();
    for (name, value) in &wanted.headers {
        let value = value.as_str()?;
        match name.to_ascii_lowercase().as_str() {
            // The client writes these itself.
            "user-agent" | "accept-language" | "accept-encoding" => {}
            "accept" if paused.resource == Resource::Document => {}
            name if name.starts_with("sec-ch-ua") => {}
            "referer" => referrer = Some(value.to_owned()),
            _ => headers.push((name.clone(), value.to_owned())),
        }
    }
    let purpose = match paused.resource {
        Resource::Document => Purpose::Document,
        Resource::Script if starts_worker => Purpose::Worker,
        Resource::Script => Purpose::Script,
        Resource::Data => Purpose::Data,
    };
    // Unlike Chrome, the browser names none for a worker's own file and for an `XMLHttpRequest` to another origin. The
    // second has an `Origin` that says as much.
    let referrer = referrer.or_else(|| match purpose {
        Purpose::Worker => Some(page.to_string()),
        Purpose::Data if page.origin() != url.origin() => Some(page.origin().ascii_serialization() + "/"),
        _ => None,
    });
    if let Some(referrer) = referrer {
        // A worker's requests come from its own address.
        page = Url::parse(&referrer).unwrap_or(page);
        headers.push(("Referer".into(), referrer));
    }
    let mut body = Vec::new();
    for part in &wanted.post_data_entries {
        body.extend(STANDARD.decode(&part.bytes).ok()?);
    }
    Some(Request { method: wanted.method.clone(), url, purpose, page: Some(page), headers, body })
}

fn answer(paused: &Paused, response: &Response) -> Value {
    let headers: Vec<_> =
        response.headers.0.iter().map(|(name, value)| json!({ "name": name, "value": value })).collect();
    json!({
        "requestId": paused.request_id,
        "responseCode": response.status,
        "responseHeaders": headers,
        "body": STANDARD.encode(&response.body),
    })
}
