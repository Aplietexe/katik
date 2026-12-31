use super::{
    NOT_READY, Rendered,
    channel::{CommandId, Commands, Paused, Resource, Said, parse},
    navigator_properties,
    patience::{Look, MOMENT, Next, Reading},
};
use crate::{
    cookies::Cookies,
    document::{Document, NoDocument},
    http::{Http, NoResponse, Purpose, Request, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{Stream, StreamExt, stream::FuturesUnordered};
use katik_core::{
    judge::{End, Finding, Refusal, Scripts},
    route::Identity,
};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    hash::{BuildHasher, Hasher, RandomState},
    mem::{replace, take},
    ops::ControlFlow,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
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
    pub judge: F,
}

type Answer<'a> = Pin<Box<dyn Future<Output = (Paused, Url, Result<Response, NoResponse>)> + Send + 'a>>;

#[derive(Debug)]
enum Question {
    Look,
    Read(Look),
    Accept,
    Cookies,
}

#[derive(Deserialize)]
struct Shown {
    html: String,
    address: Url,
}

#[derive(Deserialize)]
struct Place {
    x: f64,
    y: f64,
}

struct Page<'a, F> {
    commands: Commands,
    unguessable_global: String,
    frame: String,
    workers: HashSet<String>,
    visit: Visit<'a, F>,
    rendered: Rendered,
    arrived_at: Instant,
    reading: Reading,
    is_readable: bool,
    /// Did Katik already look for a button that accepts cookies or terms?
    accepted: bool,
    answers: FuturesUnordered<Answer<'a>>,
    /// Has more of an answer arrived since the last look?
    data_goes_on: Arc<AtomicBool>,
    /// The request for the next document. If a page asks again, the browser forgets the request before.
    leaving_by: Option<String>,
    redirected: bool,
    departures: usize,
    answered: u64,
    asked: Option<(CommandId, Question)>,
    look_at: Option<Instant>,
}

pub async fn run<F: FnMut(&Rendered) -> Finding>(
    mut commands: Commands,
    mut said: impl Stream<Item = tungstenite::Result<Message>> + Unpin,
    document: Document,
    visit: Visit<'_, F>,
) -> Result<Rendered, NoDocument> {
    let (final_url, until) = (document.final_url.clone(), visit.until);
    let stopped = || {
        let why = "The browser stopped while it ran the page's scripts. Try again.";
        NoDocument { final_url: final_url.clone(), why: NoResponse::Katik(why.into()) }
    };
    let not_ready = |_| NoDocument { final_url: final_url.clone(), why: NoResponse::Unrendered(NOT_READY) };
    let unguessable_global = format!("_{:x}", RandomState::new().build_hasher().finish());
    let opened = open(&mut commands, &mut said, &document, &visit, &unguessable_global);
    let frame = timeout_at(until, opened).await.map_err(not_ready)?.ok_or_else(stopped)?;

    let now = Instant::now();
    let mut page = Page {
        commands,
        unguessable_global,
        frame,
        workers: HashSet::new(),
        visit,
        rendered: Rendered { document, html: String::new(), scripts: Scripts::default(), is_late: false },
        arrived_at: now,
        reading: Reading::default(),
        is_readable: false,
        accepted: false,
        answers: FuturesUnordered::new(),
        data_goes_on: Arc::default(),
        leaving_by: None,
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
                    if page.hears(id, value).is_break() {
                        return Ok(page.rendered);
                    }
                }
                Said::Other => {}
            },
            Some((paused, address, response)) = page.answers.next() => page.answers(&paused, address, response)?,
            () = sleep_until(look_at.unwrap_or(until)), if look_at.is_some() => page.look(),
            () = sleep_until(until) => {
                if !page.reading.is_empty() {
                    return Ok(Rendered { is_late: !page.reading.is_good(), ..page.rendered });
                }
                let why = NoResponse::Unrendered("Time ran out while the browser ran the page's scripts.");
                return Err(NoDocument { final_url: page.rendered.document.final_url, why });
            }
        }
    }
}

async fn open<F>(
    commands: &mut Commands,
    said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin),
    document: &Document,
    visit: &Visit<'_, F>,
    unguessable_global: &str,
) -> Option<String> {
    let target = commands.send("Target.createTarget", json!({ "url": "about:blank" }));
    let target = reply(said, target, "targetId").await?;
    let session = commands.send("Target.attachToTarget", json!({ "targetId": target, "flatten": true }));
    commands.attach(reply(said, session, "sessionId").await?);

    let source = format!("{}({}, {})", SCRIPT.trim(), json!(unguessable_global), navigator_properties(visit.who));
    commands.send("Page.addScriptToEvaluateOnNewDocument", json!({ "source": source }));
    // Bodies of any length.
    commands.send("Network.enable", json!({ "maxPostDataSize": 0 }));
    for cookie in visit.cookies.each() {
        commands.send("Network.setCookie", json!(cookie));
    }
    commands.send("Fetch.enable", json!({ "patterns": [{ "urlPattern": "*" }] }));
    commands.send("Page.navigate", json!({ "url": document.final_url.as_str() }));
    loop {
        if let Said::Paused(first) = next(said).await? {
            commands.send("Fetch.fulfillRequest", answer(&first, &document.response));
            return Some(first.frame_id);
        }
    }
}

impl<'a, F: FnMut(&Rendered) -> Finding> Page<'a, F> {
    fn wants(&mut self, paused: Paused) {
        let mut starts_worker = || paused.frame_id != self.frame && self.workers.insert(paused.frame_id.clone());
        let purpose = match paused.resource {
            Resource::Document if take(&mut self.redirected) => Purpose::Redirected,
            Resource::Document => Purpose::Document,
            Resource::Script if starts_worker() => Purpose::WorkerScript,
            Resource::Script => Purpose::Script,
            Resource::Data => Purpose::Data,
        };
        let navigates = paused.resource == Resource::Document;
        let request = request(&paused, &self.rendered.document.final_url, purpose, self.data_goes_on.clone());
        if purpose == Purpose::Document && request.is_some() {
            self.departures += 1;
        }
        let request = request.filter(|_| !navigates || self.departures <= DEPARTURES);
        if navigates {
            self.leaving_by = request.is_some().then(|| paused.request_id.clone());
        }
        match request {
            Some(request) => {
                let Visit { http, who, until, .. } = self.visit;
                let address = request.url.clone();
                self.answers.push(Box::pin(async move { (paused, address, http.send(who, request, until).await) }));
            }
            // Without an answer, the browser stays on the page. So does Chrome if it doesn't know the scheme.
            None if navigates => {}
            None => self.refuse(&paused),
        }
    }

    fn answers(
        &mut self,
        paused: &Paused,
        address: Url,
        response: Result<Response, NoResponse>,
    ) -> Result<(), NoDocument> {
        if paused.resource == Resource::Document {
            if self.leaving_by.take_if(|newest| *newest == paused.request_id).is_none() {
                return Ok(());
            }
            let response = response.map_err(|why| NoDocument { final_url: address.clone(), why })?;
            if !stays(&response) {
                self.commands.send("Fetch.fulfillRequest", answer(paused, &response));
                self.answered += 1;
                self.redirected = response.redirect().is_some();
                if !self.redirected {
                    self.arrives(Document { final_url: address, response });
                }
            }
        } else {
            match response {
                Ok(response) if response.end == End::Complete => {
                    if paused.resource == Resource::Data && matches!(response.status, 401 | 403 | 429 | 451) {
                        let Response { status, headers, .. } = &response;
                        let refusal = Refusal { address, status: *status, headers: headers.clone() };
                        self.rendered.scripts.refused.push(refusal);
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

    fn arrives(&mut self, document: Document) {
        self.rendered = Rendered { document, html: String::new(), scripts: Scripts::default(), is_late: false };
        self.arrived_at = Instant::now();
        self.reading = Reading::default();
        self.answers.clear();
        self.data_goes_on = Arc::default();
        self.leaving_by = None;
        self.asked = None;
    }

    fn look(&mut self) {
        self.look_at = None;
        self.evaluate(&format!("look({}, {})", self.answered, self.reading.is_good()), Question::Look);
    }

    fn evaluate(&mut self, call: &str, question: Question) {
        let expression = format!("{}.{call}", self.unguessable_global);
        let parameters = json!({ "expression": expression, "awaitPromise": true, "returnByValue": true });
        self.asked = Some((self.commands.send("Runtime.evaluate", parameters), question));
    }

    fn ask_for_cookies(&mut self) {
        self.asked = Some((self.commands.send("Network.getAllCookies", json!({})), Question::Cookies));
    }

    fn hears(&mut self, id: CommandId, value: Option<Value>) -> ControlFlow<()> {
        let Some((_, question)) = self.asked.take_if(|(asked, _)| *asked == id) else {
            return ControlFlow::Continue(());
        };
        let look = match question {
            Question::Look => evaluated(value),
            Question::Read(look) => evaluated::<Shown>(value).map(|shown| {
                self.rendered.html = shown.html;
                // Scripts can change the rest of a page's address but not its origin, whatever a hostile page reports.
                if shown.address.origin() == self.rendered.document.final_url.origin() {
                    self.rendered.document.final_url = shown.address;
                }
                let finding = (self.visit.judge)(&self.rendered);
                self.is_readable = matches!(finding, Finding::Readable { .. });
                let good = !finding.can_scripts_help();
                self.reading.read(&look, self.rendered.html.len(), good, self.arrived_at.elapsed());
                look
            }),
            Question::Accept => {
                if let Some(Place { x, y }) = evaluated(value) {
                    // Some pages ignore what a script presses.
                    for event in ["mousePressed", "mouseReleased"] {
                        let press = json!({ "type": event, "x": x, "y": y, "button": "left", "clickCount": 1 });
                        self.commands.send("Input.dispatchMouseEvent", press);
                    }
                    self.look_at = Some(Instant::now());
                } else {
                    self.ask_for_cookies();
                }
                return ControlFlow::Continue(());
            }
            Question::Cookies => {
                if let Some(cookies) = value.and_then(|mut answer| Cookies::from_browser(answer["cookies"].take())) {
                    *self.visit.cookies = cookies;
                }
                return ControlFlow::Break(());
            }
        };
        let nothing_arrived_since_asking = self.look_at.is_none();
        let is_settled = nothing_arrived_since_asking && self.leaving_by.is_none();
        let Some(look) = look.filter(|_| is_settled) else {
            self.look_at.get_or_insert(Instant::now() + MOMENT);
            return ControlFlow::Continue(());
        };
        let (loading, now) = (!self.answers.is_empty(), self.arrived_at.elapsed());
        if self.data_goes_on.swap(false, Ordering::Relaxed) {
            self.reading.receives(now);
        }
        match self.reading.next(&look, loading, now, self.visit.until - self.arrived_at) {
            Next::Read => self.evaluate("read()", Question::Read(look)),
            Next::End if !self.is_readable && !replace(&mut self.accepted, true) => {
                self.evaluate("accept()", Question::Accept);
            }
            Next::End => self.ask_for_cookies(),
            Next::Wait(time) => self.look_at = Some(Instant::now() + time),
        }
        ControlFlow::Continue(())
    }
}

async fn next(said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin)) -> Option<Said> {
    loop {
        if let Message::Text(text) = said.next().await?.ok()? {
            return parse(&text).ok();
        }
    }
}

async fn reply(
    said: &mut (impl Stream<Item = tungstenite::Result<Message>> + Unpin),
    id: CommandId,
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

fn evaluated<T: DeserializeOwned>(value: Option<Value>) -> Option<T> {
    serde_json::from_value(value?["result"]["value"].take()).ok()
}

/// Chrome keeps the page that asked for such a document.
fn stays(response: &Response) -> bool {
    let disposition = response.headers.get("content-disposition").unwrap_or_default();
    matches!(response.status, 204 | 205) || disposition.trim_start().to_ascii_lowercase().starts_with("attachment")
}

fn request(paused: &Paused, page: &Url, purpose: Purpose, goes_on: Arc<AtomicBool>) -> Option<Request> {
    let wanted = &paused.request;
    let url = Url::parse(&format!("{}{}", wanted.url, wanted.url_fragment)).ok();
    let url = url.filter(|url| matches!(url.scheme(), "http" | "https"))?;
    let mut page = page.clone();
    page.set_fragment(None);
    let client_writes = |name: &str| match name {
        "user-agent" | "accept-language" | "accept-encoding" => true,
        "accept" => paused.resource == Resource::Document,
        _ => name.starts_with("sec-ch-ua"),
    };
    let mut referrer = None;
    let mut headers = Vec::new();
    for (name, value) in &wanted.headers {
        let value = value.as_str()?;
        match name.to_ascii_lowercase().as_str() {
            name if client_writes(name) => {}
            "referer" => referrer = Some(value.to_owned()),
            _ => headers.push((name.clone(), value.to_owned())),
        }
    }
    // Unlike Chrome, the browser names none for a worker's own file and for an `XMLHttpRequest` to another origin. The
    // second has an `Origin` that says as much.
    let referrer = referrer.or_else(|| match purpose {
        Purpose::WorkerScript => Some(page.to_string()),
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
    // Events can go on for as long as the page is open, and the browser gets them only after the last one.
    let are_events =
        |(name, value): &(String, String)| name.eq_ignore_ascii_case("accept") && value == "text/event-stream";
    let goes_on = if headers.iter().any(are_events) { Arc::default() } else { goes_on };
    Some(Request { method: wanted.method.parse().ok()?, url, purpose, page: Some(page), headers, body, goes_on })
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
