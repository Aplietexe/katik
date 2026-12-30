//! Tier 2. Lightpanda runs a page's scripts without any network access of its own. Katik's HTTP client answers every
//! request the page makes.

use crate::{
    cookies::Cookies,
    document::Document,
    http::{Http, NoResponse},
};
use katik_core::{judge::Scripts, route::Identity};
use std::path::PathBuf;
use tokio::time::Instant;
use url::Url;

/// Starts one process when a page first needs it and stops it once it's idle.
#[derive(Debug)]
pub struct Browser {}

#[derive(Clone, Debug)]
pub struct Rendered {
    /// The last document the page loaded, as the site sent it.
    pub document: Document,
    /// The page after its scripts ran.
    pub html: String,
    pub scripts: Scripts,
}

impl Browser {
    /// `directory` belongs to the session and holds the socket.
    pub fn new(program: PathBuf, directory: PathBuf) -> Self {
        let _ = (program, directory);
        todo!()
    }

    /// Runs the scripts of a document that `who` fetched. Ends once `enough` accepts the page, the page has nothing
    /// left to do or time runs out. The cookies end up as the browser left them.
    pub async fn render(
        &self,
        http: &Http,
        who: Identity,
        document: Document,
        cookies: &mut Cookies,
        until: Instant,
        enough: impl FnMut(&Rendered) -> bool + Send,
    ) -> Result<Rendered, (Url, NoResponse)> {
        let _ = (http, who, document, cookies, until, enough);
        todo!()
    }
}
