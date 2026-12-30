//! What the judge needs to know about a document.

use super::Html;
use katik_core::judge::Page;
use url::Url;

impl Html {
    pub fn facts(&self, address: &Url) -> Page {
        let _ = (address, &self.document);
        todo!()
    }
}
