//! Requests under Katik's own name.

use super::{MAX_BODY, NoResponse, Request, Response, header, is_open_ended, names::Names};
use crate::policy::is_public;
use katik_core::judge::{End, Headers, Silence};
use reqwest::{
    Certificate, Client, Method,
    dns::{Name, Resolve, Resolving},
    header::{ACCEPT_ENCODING, HeaderMap, HeaderName, HeaderValue},
    redirect, retry,
};
use std::{
    cell::Cell,
    error::Error,
    fmt, io, iter,
    net::{IpAddr, SocketAddr},
    sync::Arc,
};
use tokio::{
    task_local,
    time::{Instant, timeout_at},
};
use tower::util::MapFutureLayer;
use url::Host;

task_local! {
    /// The request of this task is waiting for a new connection.
    static CONNECTING: Cell<bool>;
}

#[derive(Debug)]
pub struct Katik(Client);

impl Katik {
    pub fn new(names: Arc<Names>) -> Result<Self, String> {
        // The verifiers of some systems fetch more certificates from addresses that a site chooses. This one doesn't use
        // the network.
        let authorities = rustls_native_certs::load_native_certs().certs;
        let authorities = authorities.iter().filter_map(|authority| Certificate::from_der(authority).ok());
        let layer = MapFutureLayer::new(|connection| async move {
            // Fails if the request took another connection and this one is only being kept for later.
            let _ = CONNECTING.try_with(|connecting| connecting.set(true));
            let connection = connection.await;
            let _ = CONNECTING.try_with(|connecting| connecting.set(false));
            connection
        });
        Client::builder()
            .user_agent("Katik/0.1")
            .http1_only()
            .no_proxy()
            .no_gzip()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .referer(false)
            .tls_certs_only(authorities)
            .dns_resolver(Public(names))
            .connector_layer(layer)
            .build()
            .map(Self)
            .map_err(|_| "Katik's HTTP client didn't start. Check this computer's certificate authorities.".into())
    }

    pub async fn send(&self, request: Request, until: Instant) -> Result<Response, NoResponse> {
        // The resolver sees only names.
        let host = request.url.host_str().unwrap_or_default().to_owned();
        let literal = match request.url.host() {
            Some(Host::Ipv4(address)) => Some(IpAddr::V4(address)),
            Some(Host::Ipv6(address)) => Some(IpAddr::V6(address)),
            _ => None,
        };
        if let Some(address) = literal.filter(|address| !is_public(*address)) {
            return Err(NoResponse::blocked(&host, address));
        }

        let mut headers =
            HeaderMap::from_iter([(ACCEPT_ENCODING, HeaderValue::from_static("gzip, deflate, br, zstd"))]);
        for (name, value) in &request.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).ok();
            let (name, value) = name.zip(HeaderValue::from_str(value).ok()).ok_or_else(NoResponse::bad_request)?;
            headers.insert(name, value);
        }
        let method = Method::from_bytes(request.method.as_bytes()).map_err(|_| NoResponse::bad_request())?;
        let sent = self.0.request(method, request.url).headers(headers).body(request.body).send();
        let answer = CONNECTING
            .scope(Cell::new(false), async {
                timeout_at(until, sent).await.map_err(|_| Silence::Timeout { connected: !CONNECTING.with(Cell::get) })
            })
            .await;
        let mut answer = answer.map_err(NoResponse::Site)?.map_err(|error| no_response(&host, &error))?;

        let status = answer.status().as_u16();
        let headers =
            Headers(answer.headers().iter().map(|(name, value)| header(name.as_ref(), value.as_bytes())).collect());
        let open_ended = is_open_ended(&headers);
        let mut body = Vec::new();
        let end = loop {
            match timeout_at(until, answer.chunk()).await {
                Err(_) => break End::Late,
                // As in the other client, an end without a farewell counts as the end.
                Ok(Err(error)) if open_ended && broken(&error, &[io::ErrorKind::UnexpectedEof]) => break End::Complete,
                Ok(Err(_)) => break End::Cut,
                Ok(Ok(None)) => break End::Complete,
                Ok(Ok(Some(chunk))) if body.len() + chunk.len() > MAX_BODY => return Err(NoResponse::too_long()),
                Ok(Ok(Some(chunk))) => body.extend_from_slice(&chunk),
            }
        };
        Ok(Response { status, headers, body, end })
    }
}

fn no_response(host: &str, error: &reqwest::Error) -> NoResponse {
    for cause in causes(error) {
        if let Some(cause) = cause.downcast_ref::<NoAddress>() {
            return cause.0.map_or_else(NoResponse::unknown_name, |address| NoResponse::blocked(host, address));
        }
        if let Some(rustls::Error::InvalidCertificate(_)) = cause.downcast_ref() {
            return NoResponse::bad_certificate();
        }
    }
    let closed = [io::ErrorKind::ConnectionReset, io::ErrorKind::UnexpectedEof, io::ErrorKind::BrokenPipe];
    let in_handshake = causes(error).any(|cause| cause.is::<rustls::Error>());
    NoResponse::Site(if error.is_connect() && !in_handshake && !broken(error, &closed) {
        Silence::Unreachable("The site didn't accept a connection.".into())
    } else {
        Silence::Cut
    })
}

fn broken(error: &reqwest::Error, how: &[io::ErrorKind]) -> bool {
    causes(error).filter_map(|cause| cause.downcast_ref::<io::Error>()).any(|error| how.contains(&error.kind()))
}

/// The error and what's behind it. An `io::Error` hides the error it wraps from `source`.
fn causes<'a>(error: &'a (dyn Error + 'static)) -> impl Iterator<Item = &'a (dyn Error + 'static)> {
    iter::successors(Some(error), |&error| match error.downcast_ref::<io::Error>().and_then(io::Error::get_ref) {
        Some(inner) => Some(inner as &(dyn Error + 'static)),
        None => error.source(),
    })
}

/// Gives the client only the public addresses of a name.
struct Public(Arc<Names>);

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        let names = self.0.clone();
        Box::pin(async move {
            let (public, private): (Vec<_>, Vec<_>) =
                names.addresses(name.as_str()).await.into_iter().partition(|address| is_public(*address));
            if public.is_empty() {
                return Err(NoAddress(private.first().copied()).into());
            }
            Ok(Box::new(public.into_iter().map(|address| SocketAddr::new(address, 0))) as _)
        })
    }
}

/// Holds an address that isn't public, if the name has one.
#[derive(Debug)]
struct NoAddress(Option<IpAddr>);

impl fmt::Display for NoAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("no public address")
    }
}

impl Error for NoAddress {}
