use crate::{
    cookies::Cookies,
    http::{Http, NoResponse, Purpose, Request, Response},
};
use katik_core::route::Identity;
use reqwest::Method;
use std::sync::Arc;
use tokio::time::Instant;
use url::Url;

/// As many as Chrome follows.
const REDIRECTS: usize = 20;

/// A redirect that leads nowhere is a document of its own: one to something other than HTTP, or the last of too many.
#[derive(Clone, Debug)]
pub struct Document {
    pub final_url: Url,
    pub response: Response,
}

#[derive(Clone, Debug)]
pub struct NoDocument {
    pub final_url: Url,
    pub why: NoResponse,
}

pub async fn fetch(
    http: &Http,
    who: Identity,
    url: &Url,
    cookies: &mut Cookies,
    until: Instant,
) -> Result<Document, NoDocument> {
    follow(http, who, Method::GET, url, cookies, until).await
}

/// Where the redirects from an address lead, even if nothing comes from there. Doesn't ask for the page.
pub async fn destination(http: &Http, who: Identity, url: &Url, until: Instant) -> Url {
    let found = follow(http, who, Method::HEAD, url, &mut Cookies::default(), until).await;
    found.map_or_else(|nothing| nothing.final_url, |document| document.final_url)
}

async fn follow(
    http: &Http,
    who: Identity,
    method: Method,
    url: &Url,
    cookies: &mut Cookies,
    until: Instant,
) -> Result<Document, NoDocument> {
    let mut address = url.clone();
    let mut redirects = 0;
    loop {
        let request = Request {
            method: method.clone(),
            url: address.clone(),
            purpose: if redirects == 0 { Purpose::Document } else { Purpose::Redirected },
            page: None,
            headers: cookies.header(&address).map(|cookies| ("Cookie".into(), cookies)).into_iter().collect(),
            body: Vec::new(),
            goes_on: Arc::default(),
        };
        let response =
            http.send(who, request, until).await.map_err(|why| NoDocument { final_url: address.clone(), why })?;
        cookies.store(&address, &response.headers);
        match target(&address, &response).filter(|_| redirects < REDIRECTS) {
            Some(target) => address = target,
            None => return Ok(Document { final_url: address, response }),
        }
        redirects += 1;
    }
}

fn target(address: &Url, response: &Response) -> Option<Url> {
    let mut target =
        address.join(response.redirect()?).ok().filter(|target| matches!(target.scheme(), "http" | "https"))?;
    if target.fragment().is_none() {
        target.set_fragment(address.fragment());
    }
    Some(target)
}
