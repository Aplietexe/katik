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

/// Whether two addresses belong to the same site: the same scheme and the same registrable domain.
pub(crate) fn same_site(one: &Url, other: &Url) -> bool {
    let site = |url: &Url| url.domain().and_then(psl::domain_str).or(url.host_str()).map(str::to_owned);
    one.scheme() == other.scheme() && site(one) == site(other)
}
