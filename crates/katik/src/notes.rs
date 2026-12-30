//! What opened a URL or host before, shared by every session on this computer. Holds only keyed hashes of addresses.

use katik_core::route::Method;
use std::{path::Path, time::SystemTime};
use url::Url;

#[derive(Debug)]
pub struct Notes {}

impl Notes {
    /// `directory` is `~/.local/share/katik`. A damaged database is replaced by an empty one.
    pub fn open(directory: &Path) -> Result<Self, String> {
        let _ = directory;
        todo!()
    }

    /// The method for this URL, or else for its host.
    pub fn known(&self, url: &Url, now: SystemTime) -> Option<Method> {
        let _ = (url, now);
        todo!()
    }

    /// Remembers what opened a page. The usual method clears what was remembered.
    pub fn learn(&self, url: &Url, method: Method, now: SystemTime) {
        let _ = (url, method, now);
        todo!()
    }

    /// Keeps a URL for 30 days to investigate a possible mistake.
    pub fn suspect(&self, url: &Url, why: Suspicion, now: SystemTime) {
        let _ = (url, why, now);
        todo!()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Suspicion {
    /// The caller read a blocked page with `raw`.
    CallerLookedCloser,
    /// The browser showed a block that looked like a page needing scripts.
    LateBlock,
}
