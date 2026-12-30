//! One request and its answer, as Chrome or under Katik's own name.

mod body;
pub(crate) mod chrome;
mod curl;
pub(crate) mod katik;
mod names;

use crate::policy::is_public;
use katik_core::{
    judge::{End, Headers, Silence},
    listing::Remote,
    route::Identity,
};
use names::Names;
use percent_encoding::{AsciiSet, percent_encode};
use reqwest::Method;
use rustls::{RootCertStore, pki_types::CertificateDer};
use std::{net::IpAddr, sync::Arc};
use tokio::time::{Instant, timeout_at};
use url::{Host, Url};

/// The longest body that Katik keeps, before and after decompression.
const MAX_BODY: usize = 256 << 20;

#[derive(Debug)]
pub struct Http {
    names: Arc<Names>,
    chrome: chrome::Chrome,
    katik: katik::Katik,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: Method,
    pub url: Url,
    pub purpose: Purpose,
    /// The page that makes the request. None for an address that the caller asked for.
    pub page: Option<Url>,
    /// Sent along with the identity's own headers, or in place of them if the name is the same.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What the response is for. Chrome's headers depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Document,
    /// A document that a redirect led to.
    Redirected,
    Script,
    /// A worker's own file.
    Worker,
    /// `fetch`, `XMLHttpRequest` and `EventSource`.
    Data,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    /// Decompressed. The headers no longer give the compression and the length on the wire.
    pub body: Vec<u8>,
    pub end: End,
}

/// Why there's no response.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoResponse {
    Site(Silence),
    /// The destination isn't public. Holds the host and address that Katik refused.
    Blocked(Remote),
    /// Katik itself failed. The text contains no remote text.
    Katik(String),
}

impl NoResponse {
    fn bad_certificate() -> Self {
        Self::Site(Silence::Unreachable("The site's certificate isn't valid, so Katik ended the connection.".into()))
    }

    fn too_long() -> Self {
        Self::Katik(format!("The response is larger than {} MiB, the most that Katik keeps.", MAX_BODY >> 20))
    }
}

impl Response {
    /// Where the response sends the visitor.
    pub(crate) fn redirect(&self) -> Option<&str> {
        self.headers.get("location").filter(|_| matches!(self.status, 301..=303 | 307 | 308))
    }
}

impl Http {
    pub fn new() -> Result<Self, String> {
        let names = Arc::<Names>::default();
        let authorities = authorities();
        if authorities.is_empty() {
            return Err("Katik found no certificate authorities. On Linux, install the package ca-certificates.".into());
        }
        Ok(Self {
            chrome: chrome::Chrome::new(&authorities)?,
            katik: katik::Katik::new(names.clone(), &authorities)?,
            names,
        })
    }

    /// Sends one request and doesn't follow a redirect. At `until`, returns what arrived. Dropping the future stops the
    /// transfer.
    pub async fn send(&self, who: Identity, request: Request, until: Instant) -> Result<Response, NoResponse> {
        let addresses = timeout_at(until, self.addresses(&request.url))
            .await
            .map_err(|_| NoResponse::Site(Silence::Timeout { connected: false }))??;
        let response = match who {
            Identity::Chrome => self.chrome.send(&request, &addresses, until).await?,
            Identity::Katik => self.katik.send(request, until).await?,
        };
        body::decompress(response)
    }

    /// The public addresses of the host. Each client checks again when it connects, because a name can change its
    /// addresses in the meantime.
    async fn addresses(&self, url: &Url) -> Result<Vec<IpAddr>, NoResponse> {
        let addresses = match url.host() {
            Some(Host::Domain(name)) => self.names.addresses(name).await,
            Some(Host::Ipv4(address)) => vec![address.into()],
            Some(Host::Ipv6(address)) => vec![address.into()],
            None => Vec::new(),
        };
        let (public, private): (Vec<_>, Vec<_>) = addresses.into_iter().partition(|address| is_public(*address));
        if !public.is_empty() {
            return Ok(public);
        }
        let Some(address) = private.first().map(IpAddr::to_string) else {
            let why = "The name of the site couldn't be looked up. Check its spelling and this computer's connection.";
            return Err(NoResponse::Site(Silence::Unreachable(why.into())));
        };
        let host = url.host_str().unwrap_or_default().trim_matches(['[', ']']);
        Err(NoResponse::Blocked(Remote::new(&if host == address { address } else { format!("{host} ({address})") })))
    }
}

/// The certificate authorities that this computer trusts. Both clients check a site against this list themselves,
/// because the verifiers of some systems fetch more certificates from addresses that the site chooses.
fn authorities() -> Vec<CertificateDer<'static>> {
    let mut found = rustls_native_certs::load_native_certs().certs;
    // One that can't be read would make the clients refuse the whole list.
    found.retain(|authority| RootCertStore::empty().add(authority.clone()).is_ok());
    found
}

/// Whether nothing in the headers of an HTTP/1 response says where its body ends.
fn is_open_ended(headers: &Headers) -> bool {
    headers.get("content-length").is_none() && headers.get("transfer-encoding").is_none()
}

/// Reads a header as it arrived.
fn header(name: &[u8], value: &[u8]) -> (String, String) {
    let name = String::from_utf8_lossy(name).to_ascii_lowercase();
    let value = if name == "location" {
        // Addresses should be ASCII. Like Chrome, keep other bytes in the only form that's sure to reach the site
        // unchanged.
        percent_encode(value, &AsciiSet::EMPTY).to_string()
    } else {
        String::from_utf8_lossy(value).into_owned()
    };
    (name, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        net::{TcpListener, TcpStream},
        time::Duration,
    };

    /// `Http::send` stops such requests earlier, so no other check would notice a client that lets one through.
    #[tokio::test]
    async fn each_client_refuses_to_connect_to_this_computer() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let here = listener.local_addr().unwrap();
        let http = Http::new().unwrap();
        let until = Instant::now() + Duration::from_secs(1);
        let request = Request {
            method: Method::GET,
            url: Url::parse(&format!("http://localhost:{}/", here.port())).unwrap(),
            purpose: Purpose::Document,
            page: None,
            headers: Vec::new(),
            body: Vec::new(),
        };
        let chrome = http.chrome.send(&request, &[here.ip()], until).await;
        assert!(matches!(chrome, Err(NoResponse::Site(Silence::Unreachable(_)))), "{chrome:?}");
        let katik = http.katik.send(request, until).await;
        assert!(matches!(katik, Err(NoResponse::Site(Silence::Unreachable(_)))), "{katik:?}");
        assert!(listener.accept().is_err(), "a client connected");
        // Proves that the listener notices connections.
        let _visitor = TcpStream::connect(here).unwrap();
        assert!(listener.accept().is_ok());
    }
}
