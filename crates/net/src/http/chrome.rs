//! Requests that look like Chrome's. One thread runs all transfers.

use super::{
    NoResponse, Purpose, Request, Response,
    curl::{self, Incoming, Multi, Transfer, Waker},
    is_open_ended,
};
use crate::cookies::same_site;
use base64::prelude::{BASE64_STANDARD, Engine as _};
use katik_core::judge::{End, Silence};
use reqwest::Method;
use rustls::pki_types::CertificateDer;
use std::{ffi::c_int, net::IpAddr, sync::mpsc, thread};
use tokio::{sync::oneshot, time::Instant};

const PLATFORM: &str = if cfg!(target_os = "macos") { r#""macOS""# } else { r#""Linux""# };
// What a page's scripts read has to agree with these.
pub(crate) const BRANDS: &str = r#""Google Chrome";v="159", "Not/A)Brand";v="8", "Chromium";v="159""#;
pub(crate) const USER_AGENT: &str = if cfg!(target_os = "macos") {
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36"
} else {
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36"
};
/// The full version, which Chrome only tells scripts that ask for it.
pub(crate) const BUILD: &str = "159.0.8154.112";
const PAGES: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,image/jxl,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.7";
/// How many connections Chrome opens to a host that doesn't speak HTTP/2.
const CONNECTIONS_PER_HOST: i64 = 6;

type Answer = Result<Response, NoResponse>;
/// The sender closes once nobody waits for the answer.
type Order = (Transfer, oneshot::Sender<Answer>);

#[derive(Debug)]
pub struct Chrome {
    /// In the only form that curl reads.
    authorities: String,
    // The thread wakes up after this has closed, and ends.
    orders: mpsc::Sender<Order>,
    waker: Waker,
}

impl Chrome {
    pub fn new(authorities: &[CertificateDer<'_>]) -> Result<Self, String> {
        let authorities = authorities.iter().map(|authority| pem(authority)).collect();
        let (multi, waker) = Multi::new(CONNECTIONS_PER_HOST)?;
        let (orders, inbox) = mpsc::channel();
        thread::Builder::new()
            .name("katik-chrome".into())
            .spawn(move || run(multi, &inbox))
            .map_err(|e| format!("Katik's HTTP client didn't start: {e}."))?;
        Ok(Self { authorities, orders, waker })
    }

    pub async fn send(&self, request: &Request, addresses: &[IpAddr], until: Instant) -> Answer {
        let weight = priority(request.purpose).1;
        let transfer = Transfer::new(request, &headers(request), weight, addresses, &self.authorities, until)
            .map_err(NoResponse::Katik)?;
        let stopped = || NoResponse::Katik("Katik's HTTP client stopped. Start a new session.".into());
        let (answer, response) = oneshot::channel();
        // If the caller drops this future, `response` goes first. Then this wakes the thread, which stops the transfer.
        let waker = self.waker.clone();
        self.orders.send((transfer, answer)).map_err(|_| stopped())?;
        waker.wake();
        response.await.map_err(|_| stopped())?
    }
}

/// The text form of a certificate.
fn pem(certificate: &[u8]) -> String {
    let lines: String = certificate.chunks(48).map(|bytes| BASE64_STANDARD.encode(bytes) + "\n").collect();
    format!("-----BEGIN CERTIFICATE-----\n{lines}-----END CERTIFICATE-----\n")
}

/// Ends when `Chrome` is gone or curl can't go on. Whoever still waits then sees that the sender is gone.
fn run(mut multi: Multi<oneshot::Sender<Answer>>, inbox: &mpsc::Receiver<Order>) {
    loop {
        multi.retain(|answer| !answer.is_closed());
        loop {
            match inbox.try_recv() {
                Ok((transfer, answer)) => multi.add(transfer, answer),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => return,
            }
        }
        let Ok(ended) = multi.work() else { return };
        for (transfer, answer, code) in ended {
            // Fails only if nobody waits any more.
            drop(answer.send(outcome(transfer, code)));
        }
        if multi.wait().is_err() {
            return;
        }
    }
}

fn outcome(transfer: Transfer, code: c_int) -> Answer {
    let (connected, reset) = (transfer.sent(), transfer.reset());
    let Incoming { status, headers, begun, http1, body, too_long } = transfer.take();
    if too_long {
        return Err(NoResponse::too_long());
    }
    if begun {
        let end = match code {
            curl::OK => End::Complete,
            // Many servers end the connection without the farewell that TLS asks for, and browsers accept that.
            curl::RECEIVE if http1 && is_open_ended(&headers) && !reset => End::Complete,
            curl::TIMED_OUT => End::Late,
            _ => End::Cut,
        };
        return Ok(Response { status, headers, body, end });
    }
    Err(NoResponse::Site(match code {
        curl::COULDNT_CONNECT if !reset => Silence::Unreachable("The site didn't accept a connection.".into()),
        curl::TIMED_OUT => Silence::Timeout { connected },
        curl::CERTIFICATE => return Err(NoResponse::bad_certificate()),
        curl::COULDNT_CONNECT
        | curl::TLS_CONNECT
        | curl::GOT_NOTHING
        | curl::SEND
        | curl::RECEIVE
        | curl::HTTP2
        | curl::HTTP2_STREAM => Silence::Cut,
        _ => return Err(NoResponse::Katik(format!("Katik's HTTP client failed (code {code})."))),
    }))
}

/// The orders in which Chrome sends its headers. Each request has some of them.
const NAVIGATION: &str = "Connection Content-Length sec-ch-ua sec-ch-ua-mobile sec-ch-ua-platform Origin Content-Type \
    Upgrade-Insecure-Requests User-Agent Accept Sec-Fetch-Site Sec-Fetch-Mode Sec-Fetch-User Sec-Fetch-Dest Referer \
    Accept-Encoding Accept-Language Cookie Priority";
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
    let (order, mode, destination) = match request.purpose {
        Purpose::Document => (NAVIGATION, "navigate", "document"),
        Purpose::Redirected => (REDIRECTED, "navigate", "document"),
        Purpose::Script => (RESOURCE, "no-cors", "script"),
        Purpose::Worker => (WORKER, "same-origin", "worker"),
        Purpose::Data => (RESOURCE, "cors", "empty"),
    };
    let navigates = mode == "navigate";
    let secure = request.url.scheme() == "https";
    let site = site(request);

    let mut headers: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, value: &str| headers.push((name.into(), value.into()));
    add("Connection", "keep-alive");
    add("User-Agent", USER_AGENT);
    add("Accept", if navigates { PAGES } else { "*/*" });
    add("Accept-Encoding", if secure { "gzip, deflate, br, zstd" } else { "gzip, deflate" });
    add("Accept-Language", "en-US,en;q=0.9");
    if navigates {
        add("Upgrade-Insecure-Requests", "1");
    }
    if sends_body(request) {
        add("Content-Length", &request.body.len().to_string());
    }
    if let Some(page) = &request.page {
        let reads = matches!(request.method, Method::GET | Method::HEAD);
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
        if site == "cross-site" && mode == "no-cors" {
            add("Sec-Fetch-Storage-Access", "active");
        }
        if request.purpose != Purpose::Worker {
            add("sec-ch-ua", BRANDS);
            add("sec-ch-ua-mobile", "?0");
            add("sec-ch-ua-platform", PLATFORM);
        }
    }
    let place = |name: &str| order.split_whitespace().position(|known| known.eq_ignore_ascii_case(name));
    for (name, value) in &request.headers {
        match headers.iter_mut().find(|(known, _)| known.eq_ignore_ascii_case(name)) {
            Some((_, old)) => old.clone_from(value),
            None => {
                let known = order.split_whitespace().find(|known| known.eq_ignore_ascii_case(name));
                headers.push((known.unwrap_or(name).into(), value.clone()));
            }
        }
    }

    // Where Chrome puts most headers that the page's own code adds.
    let early = place(if secure { "Content-Length" } else { "User-Agent" });
    headers.sort_by_key(|(name, _)| place(name).or(early));
    headers
}

/// Whether Chrome gives the length of the body, even if that's zero.
pub fn sends_body(request: &Request) -> bool {
    !request.body.is_empty() || matches!(request.method, Method::POST | Method::PUT | Method::PATCH)
}

/// How urgent Chrome finds a response: as a header, and as a weight from the first version of HTTP/2.
fn priority(purpose: Purpose) -> (&'static str, u16) {
    match purpose {
        Purpose::Document | Purpose::Redirected => ("u=0, i", 256),
        Purpose::Script => ("u=1", 220),
        Purpose::Data => ("u=1, i", 220),
        Purpose::Worker => ("u=4, i", 110),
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
