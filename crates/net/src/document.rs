//! Follows redirects to a document.

use crate::{
    cookies::Cookies,
    http::{Http, NoResponse, Response},
};
use katik_core::route::Identity;
use tokio::time::Instant;
use url::Url;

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
    let _ = (http, who, url, cookies, until);
    todo!()
}
