//! One request and its answer, as Chrome or under Katik's own name.

mod body;
pub(crate) mod chrome;
mod curl;
pub(crate) mod katik;
mod names;

use katik_core::{
    judge::{End, Headers, Silence},
    listing::Remote,
    route::Identity,
};
use rustls::{RootCertStore, pki_types::CertificateDer};
use std::{fmt::Write, net::IpAddr, sync::Arc};
use tokio::time::Instant;
use url::Url;

/// The longest body that Katik keeps, before and after decompression.
const MAX_BODY: usize = 256 << 20;

#[derive(Debug)]
pub struct Http {
    chrome: chrome::Chrome,
    katik: katik::Katik,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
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
    Frame,
    /// With an `Origin` among the request's headers, a module or a script marked `crossorigin`.
    Script,
    Worker,
    Style,
    /// `fetch`, `XMLHttpRequest` and `EventSource`.
    Data,
    /// Anything a page sends without reading the answer, such as `sendBeacon`.
    Other,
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
    fn blocked(host: &str, address: IpAddr) -> Self {
        let address = address.to_string();
        let host = host.trim_matches(['[', ']']);
        Self::Blocked(Remote::new(&if host == address { address } else { format!("{host} ({address})") }))
    }

    fn unknown_name() -> Self {
        let why = "The name of the site couldn't be looked up. Check its spelling and this computer's connection.";
        Self::Site(Silence::Unreachable(why.into()))
    }

    fn bad_certificate() -> Self {
        Self::Site(Silence::Unreachable("The site's certificate isn't valid, so Katik ended the connection.".into()))
    }

    fn too_long() -> Self {
        Self::Katik(format!("The response is larger than {} MiB, the most that Katik keeps.", MAX_BODY >> 20))
    }

    fn bad_request() -> Self {
        Self::Katik("The method or a header of the request isn't valid.".into())
    }
}

impl Http {
    pub fn new() -> Result<Self, String> {
        let names = Arc::<names::Names>::default();
        let authorities = authorities();
        if authorities.is_empty() {
            return Err("Katik found no certificate authorities. On Linux, install the package ca-certificates.".into());
        }
        Ok(Self {
            chrome: chrome::Chrome::new(names.clone(), &authorities)?,
            katik: katik::Katik::new(names, &authorities)?,
        })
    }

    /// Sends one request and doesn't follow a redirect. At `until`, returns what arrived. Dropping the future stops the
    /// transfer.
    pub async fn send(&self, who: Identity, request: Request, until: Instant) -> Result<Response, NoResponse> {
        let response = match who {
            Identity::Chrome => self.chrome.send(request, until).await?,
            Identity::Katik => self.katik.send(request, until).await?,
        };
        body::decompress(response)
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
    if name != "location" {
        return (name, String::from_utf8_lossy(value).into_owned());
    }
    // Addresses should be ASCII. Like Chrome, keep other bytes in the only form that's sure to reach the site unchanged.
    let mut address = String::with_capacity(value.len());
    for byte in value {
        if byte.is_ascii() {
            address.push(char::from(*byte));
        } else {
            let _ = write!(address, "%{byte:02X}");
        }
    }
    (name, address)
}
