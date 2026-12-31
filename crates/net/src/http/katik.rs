use super::{MAX_BODY, NoResponse, Request, Response, header, is_open_ended, names::Names};
use crate::policy::is_public;
use katik_core::judge::{End, Headers, Silence};
use reqwest::{
    Certificate, Client, Method,
    dns::{Name, Resolve, Resolving},
    header::ACCEPT_ENCODING,
    redirect, retry,
};
use rustls::pki_types::CertificateDer;
use std::{
    error::Error,
    io, iter,
    net::SocketAddr,
    sync::{Arc, atomic::Ordering},
};
use tokio::time::{Instant, timeout_at};

pub(crate) const USER_AGENT: &str = "Katik/0.1";

#[derive(Debug)]
pub struct Katik(Client);

impl Katik {
    pub fn new(names: Arc<Names>, authorities: &[CertificateDer<'_>]) -> Result<Self, String> {
        let authorities = authorities.iter().filter_map(|authority| Certificate::from_der(authority).ok());
        Client::builder()
            .user_agent(USER_AGENT)
            .http1_only()
            .no_proxy()
            .no_gzip()
            .redirect(redirect::Policy::none())
            .retry(retry::never())
            .referer(false)
            .tls_certs_only(authorities)
            .dns_resolver(Public(names))
            .build()
            .map(Self)
            .map_err(|_| "Katik's HTTP client didn't start.".into())
    }

    pub async fn send(&self, request: Request, until: Instant) -> Result<Response, NoResponse> {
        let only_reads = request.method == Method::GET;
        let mut order = self.0.request(request.method, request.url).body(request.body);
        order = order.header(ACCEPT_ENCODING, "gzip, deflate, br, zstd");
        for (name, value) in request.headers {
            order = order.header(name, value.into_bytes());
        }
        // A site can end a kept connection just as a request leaves on it. Chrome and curl send such a request again too.
        let again = order.try_clone();
        let answer = async {
            match (order.send().await, again) {
                (Err(error), Some(again)) if only_reads && !error.is_connect() => again.send().await,
                (answer, _) => answer,
            }
        };
        let answer = timeout_at(until, answer).await.map_err(|_| NoResponse::Site(Silence::Timeout))?;
        let mut answer = answer.map_err(|error| no_response(&error))?;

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
                Ok(Ok(Some(chunk))) => {
                    request.goes_on.fetch_or(!body.is_empty(), Ordering::Relaxed);
                    body.extend_from_slice(&chunk);
                }
            }
        };
        Ok(Response { status, headers, body, end })
    }
}

fn no_response(error: &reqwest::Error) -> NoResponse {
    if error.is_builder() {
        return NoResponse::Katik("The method or a header of the request isn't valid.".into());
    }
    if causes(error).any(|cause| matches!(cause.downcast_ref(), Some(rustls::Error::InvalidCertificate(_)))) {
        return NoResponse::bad_certificate();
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

struct Public(Arc<Names>);

impl Resolve for Public {
    fn resolve(&self, name: Name) -> Resolving {
        let names = self.0.clone();
        Box::pin(async move {
            let public = names.addresses(name.as_str()).await.into_iter().filter(|address| is_public(*address));
            Ok(Box::new(public.map(|address| SocketAddr::new(address, 0))) as _)
        })
    }
}
