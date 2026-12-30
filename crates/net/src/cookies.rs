//! The cookies of one visit.

use katik_core::judge::Headers;
use url::Url;

#[derive(Clone, Debug, Default)]
pub struct Cookies {}

impl Cookies {
    /// The `Cookie` header for a request.
    pub fn header(&self, url: &Url) -> Option<String> {
        let _ = url;
        todo!()
    }

    /// Takes in the `Set-Cookie` headers of a response.
    pub fn store(&mut self, url: &Url, headers: &Headers) {
        let _ = (url, headers);
        todo!()
    }
}
