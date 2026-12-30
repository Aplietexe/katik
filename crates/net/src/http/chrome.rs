//! Requests that look like Chrome's. One thread runs all transfers.

use super::{
    NoResponse, Purpose, Request, Response,
    curl::{self, Incoming, Multi, Outgoing, Transfer, Waker},
    names::Names,
};
use crate::cookies::same_site;
use katik_core::judge::{End, Silence};
use std::{
    ffi::{CStr, c_int},
    fmt,
    net::IpAddr,
    path::Path,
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
const PLATFORM: &str = if cfg!(target_os = "macos") { r#""macOS""# } else { r#""Linux""# };
const BRANDS: &str = r#""Google Chrome";v="159", "Not/A)Brand";v="8", "Chromium";v="159""#;
const USER_AGENT: &str = if cfg!(target_os = "macos") {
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
    pub fn new(names: Arc<Names>) -> Result<Self, String> {
        // Where Debian, Fedora and macOS keep all authorities in one file.
        let certificates =
            [c"/etc/ssl/certs/ca-certificates.crt", c"/etc/pki/tls/certs/ca-bundle.crt", c"/etc/ssl/cert.pem"]
                .into_iter()
                .find(|file| file.to_str().is_ok_and(|file| Path::new(file).exists()))
                .ok_or("Katik found no list of certificate authorities. Install the package ca-certificates.")?;
        let (multi, waker) = Multi::new(CONNECTIONS_PER_HOST)?;
        let (orders, inbox) = mpsc::channel();
        thread::Builder::new()
            .name("katik-chrome".into())
            .spawn(move || run(multi, certificates, &inbox))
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

/// Ends when `Chrome` is gone or curl can't go on. Whoever still waits then sees that the sender is gone.
fn run(mut multi: Multi<(String, oneshot::Sender<Answer>)>, certificates: &CStr, inbox: &mpsc::Receiver<Order>) {
    loop {
        multi.retain(|(_, answer)| !answer.is_closed());
        loop {
            let Order { request, addresses, until, answer } = match inbox.try_recv() {
                Ok(order) => order,
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            };
            match transfer(&request, &addresses, certificates, until) {
                Ok(transfer) => {
                    let host = request.url.host_str().unwrap_or_default().to_owned();
                    multi.add(transfer, (host, answer));
                }
                // Sending fails only if nobody waits any more.
                Err(problem) => drop(answer.send(Err(NoResponse::Katik(problem)))),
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

fn transfer(request: &Request, addresses: &[IpAddr], certificates: &CStr, until: Instant) -> Result<Transfer, String> {
    let port = request.url.port_or_known_default().unwrap_or_default();
    Transfer::new(&Outgoing {
        profile: PROFILE,
        url: request.url.as_str(),
        method: &request.method,
        headers: &headers(request),
        body: &request.body,
        host: request.url.domain().map(|name| (name, port, addresses)),
        certificates,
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

/// Chrome's headers in Chrome's order. curl adds `Host` in front and turns the names into lower case for HTTP/2.
fn headers(request: &Request) -> Vec<(String, String)> {
    let (accept, mode, destination, priority) = match request.purpose {
        Purpose::Document => (PAGES, "navigate", "document", "u=0, i"),
        Purpose::Frame => (PAGES, "navigate", "iframe", "u=0, i"),
        Purpose::Script => ("*/*", "no-cors", "script", "u=1"),
        Purpose::Worker => ("*/*", "same-origin", "worker", "u=4, i"),
        Purpose::Style => ("text/css,*/*;q=0.1", "no-cors", "style", "u=0"),
        Purpose::Data => ("*/*", "cors", "empty", "u=1, i"),
        Purpose::Other => ("*/*", "no-cors", "empty", "u=4, i"),
    };
    let secure = request.url.scheme() == "https";
    let navigation = mode == "navigate";
    let mut all: Vec<(&str, String)> = vec![("Connection", "keep-alive".into())];
    let brands = [("sec-ch-ua", BRANDS), ("sec-ch-ua-mobile", "?0"), ("sec-ch-ua-platform", PLATFORM)];
    if secure && navigation {
        all.extend(brands.map(|(name, value)| (name, value.into())));
    }
    if navigation {
        all.push(("Upgrade-Insecure-Requests", "1".into()));
    }
    if secure && !navigation {
        all.push(("sec-ch-ua-platform", PLATFORM.into()));
    }
    all.push(("User-Agent", USER_AGENT.into()));
    if secure && !navigation {
        all.extend([("sec-ch-ua", BRANDS.into()), ("sec-ch-ua-mobile", "?0".into())]);
    }
    all.push(("Accept", accept.into()));
    if secure {
        all.push(("Sec-Fetch-Site", site(request).into()));
        all.push(("Sec-Fetch-Mode", mode.into()));
        if request.purpose == Purpose::Document && request.page.is_none() {
            all.push(("Sec-Fetch-User", "?1".into()));
        }
        all.push(("Sec-Fetch-Dest", destination.into()));
    }
    if let Some(referrer) = request.page.as_ref().and_then(|page| referrer(page, &request.url)) {
        all.push(("Referer", referrer));
    }
    all.push(("Accept-Encoding", if secure { "gzip, deflate, br, zstd" } else { "gzip, deflate" }.into()));
    all.push(("Accept-Language", "en-US,en;q=0.9".into()));
    if secure {
        all.push(("Priority", priority.into()));
    }

    let mut all: Vec<_> = all.into_iter().map(|(name, value)| (name.to_owned(), value)).collect();
    for (name, value) in &request.headers {
        match all.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
            Some((_, old)) => old.clone_from(value),
            None => all.push((name.clone(), value.clone())),
        }
    }
    all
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
