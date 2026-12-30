//! Reads an HTML document once, for the judge and for the caller.

mod facts;
mod markdown;

pub use markdown::Markdown;

pub struct Html {
    document: dom_query::Document,
}

impl Html {
    pub fn parse(html: &str) -> Self {
        Self { document: dom_query::Document::from(html) }
    }
}
