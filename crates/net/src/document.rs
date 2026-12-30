//! Follows redirects to a document.

use crate::{
    cookies::Cookies,
    http::{Http, NoResponse, Purpose, Request, Response},
};
use katik_core::route::Identity;
use tokio::time::Instant;
use url::Url;

/// As many as Chrome follows.
const REDIRECTS: usize = 20;

/// A redirect that leads nowhere is a document of its own: one to something other than HTTP, or the last of too many.
#[derive(Clone, Debug)]
pub struct Document {
    /// After redirects.
    pub address: Url,
    pub response: Response,
}

/// An error comes with the address that gave no response.
pub async fn fetch(
    http: &Http,
    who: Identity,
    url: &Url,
    cookies: &mut Cookies,
    until: Instant,
) -> Result<Document, (Url, NoResponse)> {
    let mut address = url.clone();
    let mut redirects = 0;
    loop {
        let request = Request {
            method: "GET".into(),
            url: address.clone(),
            purpose: if redirects == 0 { Purpose::Document } else { Purpose::Redirected },
            page: None,
            headers: cookies.header(&address).map(|cookies| ("Cookie".into(), cookies)).into_iter().collect(),
            body: Vec::new(),
        };
        let response = http.send(who, request, until).await.map_err(|problem| (address.clone(), problem))?;
        cookies.store(&address, &response.headers);
        match target(&address, &response).filter(|_| redirects < REDIRECTS) {
            Some(target) => address = target,
            None => return Ok(Document { address, response }),
        }
        redirects += 1;
    }
}

/// Where a redirect leads.
fn target(address: &Url, response: &Response) -> Option<Url> {
    let location = response.headers.get("location").filter(|_| matches!(response.status, 301..=303 | 307 | 308))?;
    let mut target = address.join(location).ok().filter(|target| matches!(target.scheme(), "http" | "https"))?;
    if target.fragment().is_none() {
        target.set_fragment(address.fragment());
    }
    Some(target)
}
