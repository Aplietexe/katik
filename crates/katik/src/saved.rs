//! A saved page or search, with everything needed to show it again without the network.

use katik_core::{
    listing::{Listing, Remote},
    reference::{CopyId, Place, Reference, Session},
    reply::Reply,
    verdict::Failure,
};
use std::path::PathBuf;
use tokio::time::Instant;
use url::Url;

/// Dropping it deletes its files.
#[derive(Debug)]
pub struct Saved {
    pub session: Session,
    pub copy: CopyId,
    pub title: Option<Remote>,
    /// The final URL. None for a search.
    pub address: Option<Url>,
    /// None for a search.
    pub status: Option<u16>,
    pub outcome: Outcome,
    /// The `auto` text, or in Katik's words why there's nothing to search. After a failed visit, only a free preview.
    pub text: Result<Listing, String>,
    /// Katik's words about the text, such as menus that moved to the end.
    pub notes: Vec<String>,
    pub fetched: Instant,
    /// What the `Saved` line names with `auto`.
    pub file: PathBuf,
}

#[derive(Debug)]
pub enum Outcome {
    Complete,
    /// The transfer stopped partway through the content.
    Incomplete,
    Failed(Failed),
}

/// A failed visit, with or without a saved response.
#[derive(Debug)]
pub struct Failed {
    pub failure: Failure,
    /// 1 for HTTP, 2 for the browser.
    pub tier: Option<u8>,
    pub status: Option<u16>,
    pub address: Option<Url>,
    /// The page that the browser judged.
    pub rendered: Option<PathBuf>,
}

impl Saved {
    /// Everything that comes before the text or the passages, except the range of lines.
    pub fn heading(&self, reply: &mut Reply, reused: bool) {
        let _ = (reply, reused);
        todo!()
    }

    pub fn at(&self, place: Place) -> Reference {
        Reference { session: self.session, copy: self.copy, place }
    }
}

impl Failed {
    /// The failure fields.
    pub fn explain(&self, reply: &mut Reply) {
        let _ = reply;
        todo!()
    }
}
