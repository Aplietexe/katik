//! One request and its answer, as Chrome or under Katik's own name.

use katik_core::{
    judge::{End, Headers, Silence},
    listing::Remote,
    route::Identity,
};
use tokio::time::Instant;
use url::Url;

#[derive(Debug)]
pub struct Http {}

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    pub url: Url,
    pub purpose: Purpose,
    /// Sent along with the identity's own headers, or in place of them if the name is the same.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// What the response is for. Chrome's headers depend on it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Document,
    Frame,
    Script,
    Worker,
    Style,
    /// `fetch` and `XMLHttpRequest`.
    Data,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub headers: Headers,
    /// Decompressed.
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

impl Http {
    pub fn new() -> Result<Self, String> {
        todo!()
    }

    /// Sends one request and doesn't follow a redirect. At `until`, returns what arrived. Dropping the future stops the
    /// transfer.
    pub async fn send(&self, who: Identity, request: Request, until: Instant) -> Result<Response, NoResponse> {
        let _ = (who, request, until);
        todo!()
    }
}
