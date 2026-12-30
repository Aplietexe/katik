//! Requests that look like Chrome's. One thread runs all transfers.

use super::{
    NoResponse, Purpose, Request, Response,
    curl::{self, Incoming, Multi, Outgoing, Transfer, Waker},
    names::Names,
};
use crate::cookies::same_site;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use katik_core::judge::{End, Silence};
use rustls::pki_types::CertificateDer;
use std::{
    ffi::{CStr, c_int},
    fmt,
    net::IpAddr,
    sync::{Arc, mpsc},
    thread,
};
use tokio::{
    sync::oneshot,
    time::{Instant, timeout_at},
};
use url::Url;

/// The network signature. Chrome 154 to 159 share it.
const PROFILE: &CStr = c"chrome154";
// What a page's scripts read has to agree with these.
pub(crate) const PLATFORM: &str = if cfg!(target_os = "macos") { r#""macOS""# } else { r#""Linux""# };
pub(crate) const BRANDS: &str = r#""Google Chrome";v="159", "Not/A)Brand";v="8", "Chromium";v="159""#;
pub(crate) const USER_AGENT: &str = if cfg!(target_os = "macos") {
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36"
} else {
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36"
};
const PAGES: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
/// How many connections Chrome opens to a host that doesn't speak HTTP/2.
const CONNECTIONS_PER_HOST: i64 = 6;

type Answer = Result<Response, NoResponse>;

pub struct Chrome {
    names: Arc<Names>,
    // The thread wakes up after this has closed, and ends.
    orders: mpsc::Sender<Order>,
    nudge: Nudge,
}

struct Order {
    request: Request,
    /// Of the host, if it's a name.
    addresses: Vec<IpAddr>,
    until: Instant,
    /// Closed once nobody waits for the answer.
    answer: oneshot::Sender<Answer>,
}

/// Wakes the thread when dropped, so that it notices what was dropped just before.
struct Nudge(Waker);

impl Drop for Nudge {
    fn drop(&mut self) {
        self.0.wake();
    }
}

impl Chrome {
    pub fn new(names: Arc<Names>, authorities: &[CertificateDer<'_>]) -> Result<Self, String> {
        let authorities: String = authorities.iter().map(|authority| pem(authority)).collect();
        let (multi, waker) = Multi::new(CONNECTIONS_PER_HOST)?;
        let (orders, inbox) = mpsc::channel();
        thread::Builder::new()
            .name("katik-chrome".into())
            .spawn(move || run(multi, authorities.as_bytes(), &inbox))
            .map_err(|e| format!("Katik's HTTP client didn't start: {e}."))?;
        Ok(Self { names, orders, nudge: Nudge(waker) })
    }

    pub async fn send(&self, request: Request, until: Instant) -> Answer {
        let mut addresses = Vec::new();
        if let Some(name) = request.url.domain() {
            addresses = timeout_at(until, self.names.addresses(name))
                .await
                .map_err(|_| NoResponse::Site(Silence::Timeout { connected: false }))?;
            if addresses.is_empty() {
                return Err(NoResponse::unknown_name());
            }
        }
        let stopped = || NoResponse::Katik("Katik's HTTP client stopped. Start a new session.".into());
        let (answer, response) = oneshot::channel();
        // If the caller drops this future, `response` goes first and then the thread stops the transfer.
        let _nudge = Nudge(self.nudge.0.clone());
        self.orders.send(Order { request, addresses, until, answer }).map_err(|_| stopped())?;
        self.nudge.0.wake();
        response.await.map_err(|_| stopped())?
    }
}

impl fmt::Debug for Chrome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Chrome")
    }
}

/// The text form of a certificate, the only one that curl reads.
fn pem(certificate: &[u8]) -> String {
    let lines: String = certificate.chunks(48).map(|bytes| BASE64_STANDARD.encode(bytes) + "\n").collect();
    format!("-----BEGIN CERTIFICATE-----\n{lines}-----END CERTIFICATE-----\n")
}

/// Ends when `Chrome` is gone or curl can't go on. Whoever still waits then sees that the sender is gone.
fn run(mut multi: Multi<(String, oneshot::Sender<Answer>)>, authorities: &[u8], inbox: &mpsc::Receiver<Order>) {
    loop {
        multi.retain(|(_, answer)| !answer.is_closed());
        loop {
            let Order { request, addresses, until, answer } = match inbox.try_recv() {
                Ok(order) => order,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
            let tag = (request.url.host_str().unwrap_or_default().to_owned(), answer);
            let added = match transfer(&request, &addresses, authorities, until) {
                Ok(transfer) => multi.add(transfer, tag),
                Err(problem) => Err((problem, tag)),
            };
            if let Err((problem, (_, answer))) = added {
                // Sending fails only if nobody waits any more.
                drop(answer.send(Err(NoResponse::Katik(problem))));
            }
        }
        let Ok(ended) = multi.work() else { return };
        for (transfer, (host, answer), code) in ended {
            drop(answer.send(outcome(&host, transfer, code)));
        }
        if multi.wait().is_err() {
            return;
        }
    }
}

fn transfer(request: &Request, addresses: &[IpAddr], authorities: &[u8], until: Instant) -> Result<Transfer, String> {
    let port = request.url.port_or_known_default().unwrap_or_default();
    Transfer::new(&Outgoing {
        profile: PROFILE,
        url: request.url.as_str(),
        method: &request.method,
        headers: &headers(request),
        weight: priority(request.purpose).1,
        body: &request.body,
        host: request.url.domain().map(|name| (name, port, addresses)),
        authorities,
        time: until.saturating_duration_since(Instant::now()),
    })
}

fn outcome(host: &str, transfer: Transfer, code: c_int) -> Answer {
    let (connected, reset) = (transfer.sent(), transfer.reset());
    let Incoming { status, headers, begun, open_ended, body, too_long, refused } = transfer.take();
    if too_long {
        return Err(NoResponse::too_long());
    }
    if begun {
        let end = match code {
            curl::OK => End::Complete,
            // Many servers end the connection without the farewell that TLS asks for, and browsers accept that.
            curl::RECEIVE if open_ended && !reset => End::Complete,
            curl::TIMED_OUT => End::Late,
            _ => End::Cut,
        };
        return Ok(Response { status, headers, body, end });
    }
    Err(NoResponse::Site(match code {
        curl::COULDNT_CONNECT => match refused {
            Some(address) => return Err(NoResponse::blocked(host, address)),
            None if reset => Silence::Cut,
            None => Silence::Unreachable("The site didn't accept a connection.".into()),
        },
        curl::TIMED_OUT => Silence::Timeout { connected },
        curl::CERTIFICATE => return Err(NoResponse::bad_certificate()),
        curl::TLS_CONNECT | curl::GOT_NOTHING | curl::SEND | curl::RECEIVE | curl::HTTP2 | curl::HTTP2_STREAM => {
            Silence::Cut
        }
        _ => return Err(NoResponse::Katik(format!("Katik's HTTP client failed (code {code})."))),
    }))
}

/// The orders in which Chrome sends its headers. Each request has some of them.
const NAVIGATION: &str = "Connection Content-Length sec-ch-ua sec-ch-ua-mobile sec-ch-ua-platform Origin Content-Type \
    Upgrade-Insecure-Requests User-Agent Accept Sec-Fetch-Site Sec-Fetch-Mode Sec-Fetch-User Sec-Fetch-Dest \
    Sec-Fetch-Storage-Access Referer Accept-Encoding Accept-Language Cookie Priority";
const REDIRECTED: &str = "Connection Upgrade-Insecure-Requests User-Agent Accept Sec-Fetch-Site Sec-Fetch-Mode \
    Sec-Fetch-User Sec-Fetch-Dest Referer sec-ch-ua sec-ch-ua-mobile sec-ch-ua-platform Accept-Encoding \
    Accept-Language Cookie Priority";
const RESOURCE: &str = "Connection Content-Length sec-ch-ua-platform User-Agent sec-ch-ua Content-Type sec-ch-ua-mobile \
    Accept Origin Sec-Fetch-Site Sec-Fetch-Mode Sec-Fetch-Dest Sec-Fetch-Storage-Access Referer Accept-Encoding \
    Accept-Language Cookie Priority";
const WORKER: &str = "Connection Accept Sec-Fetch-Site Sec-Fetch-Mode Sec-Fetch-Dest Referer User-Agent Accept-Encoding \
    Accept-Language Cookie Priority";

/// Chrome's headers in Chrome's order.
fn headers(request: &Request) -> Vec<(String, String)> {
    // Chrome says who asks for a script only if it's a module or marked `crossorigin`.
    let shared_script = request.purpose == Purpose::Script
        && request.headers.iter().any(|(name, _)| name.eq_ignore_ascii_case("origin"));
    let (order, accept, mode, destination) = match request.purpose {
        Purpose::Document => (NAVIGATION, PAGES, "navigate", "document"),
        Purpose::Redirected => (REDIRECTED, PAGES, "navigate", "document"),
        Purpose::Frame => (NAVIGATION, PAGES, "navigate", "iframe"),
        Purpose::Script if shared_script => (RESOURCE, "*/*", "cors", "script"),
        Purpose::Script => (RESOURCE, "*/*", "no-cors", "script"),
        Purpose::Worker => (WORKER, "*/*", "same-origin", "worker"),
        Purpose::Style => (RESOURCE, "text/css,*/*;q=0.1", "no-cors", "style"),
        Purpose::Data => (RESOURCE, "*/*", "cors", "empty"),
        Purpose::Other => (RESOURCE, "*/*", "no-cors", "empty"),
    };
    let navigates = mode == "navigate";
    let secure = request.url.scheme() == "https";
    let site = site(request);

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, value: &str| headers.push((name.into(), value.into()));
    add("Connection", "keep-alive");
    add("User-Agent", USER_AGENT);
    add("Accept", accept);
    add("Accept-Encoding", if secure { "gzip, deflate, br, zstd" } else { "gzip, deflate" });
    add("Accept-Language", "en-US,en;q=0.9");
    if navigates {
        add("Upgrade-Insecure-Requests", "1");
    }
    if !request.body.is_empty() || matches!(request.method.as_str(), "POST" | "PUT" | "PATCH") {
        add("Content-Length", &request.body.len().to_string());
    }
    if let Some(page) = &request.page {
        if let Some(referrer) = referrer(page, &request.url) {
            add("Referer", &referrer);
        }
        let reads = matches!(request.method.as_str(), "GET" | "HEAD");
        if !reads || request.purpose == Purpose::Data && site != "same-origin" {
            add("Origin", &page.origin().ascii_serialization());
        }
    }
    // Chrome says less about itself without TLS.
    if secure {
        add("Priority", priority(request.purpose).0);
        add("Sec-Fetch-Site", site);
        add("Sec-Fetch-Mode", mode);
        add("Sec-Fetch-Dest", destination);
        if navigates && request.page.is_none() {
            add("Sec-Fetch-User", "?1");
        }
        if site == "cross-site" && mode != "cors" {
            add("Sec-Fetch-Storage-Access", "active");
        }
        if request.purpose != Purpose::Worker {
            add("sec-ch-ua", BRANDS);
            add("sec-ch-ua-mobile", "?0");
            add("sec-ch-ua-platform", PLATFORM);
        }
    }
    for (name, value) in &request.headers {
        match headers.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
            Some((_, old)) => old.clone_from(value),
            None => headers.push((name.clone(), value.clone())),
        }
    }

    let place = |name: &str| order.split_whitespace().position(|known| known.eq_ignore_ascii_case(name));
    // Where Chrome puts most headers that the page's own code adds.
    let early = place(if secure { "Content-Length" } else { "User-Agent" });
    headers.sort_by_key(|(name, _)| match name.as_str() {
        name if shared_script && name.eq_ignore_ascii_case("origin") => early,
        name => place(name).or(early),
    });
    headers
}

/// How urgent Chrome finds a response: as a header, and as a weight from the first version of HTTP/2.
fn priority(purpose: Purpose) -> (&'static str, u16) {
    match purpose {
        Purpose::Document | Purpose::Redirected | Purpose::Frame => ("u=0, i", 256),
        Purpose::Style => ("u=0", 256),
        Purpose::Script => ("u=1", 220),
        Purpose::Data => ("u=1, i", 220),
        Purpose::Worker | Purpose::Other => ("u=4, i", 110),
    }
}

/// Where the request comes from, seen from where it goes.
fn site(request: &Request) -> &'static str {
    match &request.page {
        None => "none",
        Some(page) if page.origin() == request.url.origin() => "same-origin",
        Some(page) if same_site(page, &request.url) => "same-site",
        Some(_) => "cross-site",
    }
}

/// Chrome's usual policy: the whole address within a site's origin, only the origin elsewhere, and nothing from HTTPS
/// to HTTP.
fn referrer(page: &Url, to: &Url) -> Option<String> {
    if page.scheme() == "https" && to.scheme() == "http" {
        return None;
    }
    let mut page = page.clone();
    page.set_fragment(None);
    if page.origin() != to.origin() {
        page.set_path("/");
        page.set_query(None);
    }
    Some(page.into())
}
