mod facts;
mod late_parts;
mod markdown;

use html5ever::{ParseOpts, parse_document, tendril::TendrilSink, tree_builder::TreeBuilderOpts};

pub use markdown::Markdown;

pub struct Html {
    document: dom_query::Document,
}

impl Html {
    /// Reads `noscript` as a browser with scripts does: its content isn't part of the page.
    pub fn parse(html: &str) -> Self {
        let tree_builder = TreeBuilderOpts { scripting_enabled: true, ..Default::default() };
        let options = ParseOpts { tree_builder, ..Default::default() };
        let document = parse_document(dom_query::Document::default(), options).one(html);
        late_parts::put_in_place(document.root());
        Self { document }
    }
}
