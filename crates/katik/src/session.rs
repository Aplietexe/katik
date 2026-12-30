//! One MCP session: its saved copies, its downloads in progress and its directory.

use crate::saved::Saved;
use katik_core::{args::Source, listing::Listing, reference::Place, reply::Reply};
use std::sync::Arc;
use tokio::time::Instant;

#[derive(Debug)]
pub struct Session {}

/// A source that has a saved copy.
#[derive(Clone, Debug)]
pub struct Opened {
    pub saved: Arc<Saved>,
    /// Where the caller asked to start.
    pub place: Place,
    /// The copy was here before this call, and the caller named it by URL.
    pub reused: bool,
}

impl Session {
    /// Opens a URL or reference. Shares a download that another caller already started. The error is a complete reply
    /// for this source: a failed visit that saved nothing, a blocked destination or a mistake in the reference.
    /// Dropping the future stops work that nobody else needs.
    pub async fn open(&self, source: &Source, refresh: bool, until: Instant) -> Result<Opened, Reply> {
        let _ = (source, refresh, until);
        todo!()
    }

    pub async fn save_search(&self, listing: Listing) -> Result<Arc<Saved>, String> {
        let _ = listing;
        todo!()
    }
}
