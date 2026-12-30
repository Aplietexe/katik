//! HTML to Markdown.

use super::Html;
use katik_core::listing::Remote;
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Markdown {
    pub text: Remote,
    /// Menus went to the end.
    pub menus_moved: bool,
}

impl Html {
    pub fn title(&self) -> Option<Remote> {
        todo!()
    }

    /// `address` turns relative links into full ones.
    pub fn markdown(&self, address: &Url) -> Markdown {
        let _ = address;
        todo!()
    }
}
